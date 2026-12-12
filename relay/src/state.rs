//! The relay's state and the operations on it. Everything here is synchronous: locks are never held across
//! an await point.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use arce_base::collab::clock::Clock;
use arce_base::collab::crypto::{self, ReplayGuard};
use arce_base::collab::grant::{Grant, GrantRuntime, GrantState};
use arce_base::collab::meter::UseError;
use arce_base::collab::protocol::{AccessRequestView, GrantView, RelayFrame, RequestStatus, Usage, UsageEntry};
use arce_base::collab::scope::Scope;
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::config::RelayConfig;
use crate::error::ApiError;

pub const SNAPSHOT_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Owner {
    pub owner_id: String,
    pub display_name: String,
    pub public_key: String,
    pub pairing_hash: String,
    pub created_at: u64,
    /// Guest keys the owner blocked.
    #[serde(default)]
    pub blocked_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestRec {
    pub request_id: String,
    pub owner_id: String,
    pub status: RequestStatus,
    pub created_at: u64,
    pub expires_at: u64,
    pub guest_name: String,
    pub guest_public_key: String,
    pub guest_fingerprint: String,
    pub note: String,
    pub intended_use: String,
    pub requested: Option<Scope>,
    pub grant_id: Option<String>,
    #[serde(default)]
    pub token_delivered: bool,
}

impl RequestRec {
    pub fn view(&self) -> AccessRequestView {
        AccessRequestView {
            request_id: self.request_id.clone(),
            status: self.status,
            created_at: self.created_at,
            expires_at: self.expires_at,
            guest_name: self.guest_name.clone(),
            guest_fingerprint: self.guest_fingerprint.clone(),
            guest_public_key: self.guest_public_key.clone(),
            note: self.note.clone(),
            intended_use: self.intended_use.clone(),
            requested: self.requested.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantRec {
    pub runtime: GrantRuntime,
    pub owner_name: String,
    /// The only form of the token the relay keeps: SHA-256 hex.
    pub token_hash: String,
    pub request_id: String,
    #[serde(default)]
    pub usage_log: VecDeque<UsageEntry>,
}

impl GrantRec {
    pub fn view(&self, now: u64) -> GrantView {
        GrantView::build(&self.runtime, &self.owner_name, now)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub owners: Vec<Owner>,
    pub requests: Vec<RequestRec>,
    pub grants: Vec<GrantRec>,
}

/// What a running job reports back to the HTTP handler that waits for it.
#[derive(Debug)]
pub enum JobEvent {
    Head { status: u16, content_type: Option<String> },
    Chunk(Vec<u8>),
    End(Usage),
    Error { status: u16, code: String, message: String },
}

pub struct JobSlot {
    pub owner_id: String,
    pub grant_id: String,
    pub tx: mpsc::Sender<JobEvent>,
    /// Set when the grant ended (revoked, paused, expired) while the job runs; the HTTP handler of the job
    /// watches it and ends the guest's answer. It is a separate channel because `tx` can be full.
    pub stop: watch::Sender<Option<UseError>>,
}

pub struct OwnerConn {
    pub conn_id: u64,
    pub tx: mpsc::Sender<String>,
    pub close: CancellationToken,
}

#[derive(Default)]
pub struct State {
    pub owners: HashMap<String, Owner>,
    pub requests: HashMap<String, RequestRec>,
    pub grants: HashMap<String, GrantRec>,
    /// token hash -> grant id
    pub token_index: HashMap<String, String>,
    /// request id -> token, until the guest fetches it. Memory only, never written to the snapshot.
    pub pending_tokens: HashMap<String, String>,
    pub conns: HashMap<String, OwnerConn>,
    pub jobs: HashMap<String, JobSlot>,
    pub pairing_failures: HashMap<String, VecDeque<u64>>,
}

#[derive(Default)]
struct IpLimiter {
    hits: HashMap<String, VecDeque<u64>>,
}

impl IpLimiter {
    fn count(&mut self, key: &str, now: u64) -> usize {
        match self.hits.get_mut(key) {
            Some(q) => {
                while q.front().is_some_and(|t| t + 60 <= now) {
                    q.pop_front();
                }
                q.len()
            }
            None => 0,
        }
    }

    fn hit(&mut self, key: &str, now: u64) {
        self.count(key, now);
        self.hits.entry(key.to_string()).or_default().push_back(now);
    }

    fn prune(&mut self, now: u64) {
        self.hits.retain(|_, q| q.back().is_some_and(|t| t + 60 > now));
    }
}

pub struct Relay {
    pub cfg: RelayConfig,
    pub clock: Arc<dyn Clock>,
    state: Mutex<State>,
    limiter: Mutex<IpLimiter>,
    replay: Mutex<ReplayGuard>,
    next_conn: AtomicU64,
    pub shutdown: CancellationToken,
}

impl Relay {
    pub fn new(cfg: RelayConfig, clock: Arc<dyn Clock>) -> Arc<Self> {
        let replay = ReplayGuard::new(cfg.signature_skew_secs);
        Arc::new(Self {
            cfg,
            clock,
            state: Mutex::new(State::default()),
            limiter: Mutex::new(IpLimiter::default()),
            replay: Mutex::new(replay),
            next_conn: AtomicU64::new(1),
            shutdown: CancellationToken::new(),
        })
    }

    pub fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn replay(&self) -> MutexGuard<'_, ReplayGuard> {
        self.replay.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn now(&self) -> u64 {
        self.clock.now()
    }

    pub fn next_conn_id(&self) -> u64 {
        self.next_conn.fetch_add(1, Ordering::SeqCst)
    }

    /// One log line. Tokens are scrubbed as a last line of defence; call sites only pass ids and counts.
    pub fn log(&self, msg: &str) {
        let line = crypto::redact_tokens(msg);
        match &self.cfg.log_sink {
            Some(sink) => sink(&line),
            None => {
                if self.cfg.verbose {
                    eprintln!("[ainum-relay] {line}");
                }
            }
        }
    }

    /// Client address for rate limits: the socket peer, or the last entry of the trusted proxy header.
    pub fn client_ip(&self, headers: &HeaderMap, peer: SocketAddr) -> String {
        if let Some(name) = &self.cfg.trusted_proxy_header
            && let Some(v) = headers.get(name).and_then(|v| v.to_str().ok())
            && let Some(last) = v.rsplit(',').next().map(str::trim).filter(|s| !s.is_empty())
        {
            return last.to_string();
        }
        peer.ip().to_string()
    }

    fn limiter(&self) -> MutexGuard<'_, IpLimiter> {
        self.limiter.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts one request of `ip` against the per-address limit; refuses when it is over.
    pub fn ip_hit(&self, ip: &str) -> Result<(), ApiError> {
        let now = self.now();
        let key = format!("req:{ip}");
        let mut l = self.limiter();
        if l.count(&key, now) >= self.cfg.ip_rate_per_minute as usize {
            return Err(ApiError::too_many());
        }
        l.hit(&key, now);
        Ok(())
    }

    /// Refuses addresses that failed authentication too often.
    pub fn ip_check_failures(&self, ip: &str) -> Result<(), ApiError> {
        let now = self.now();
        if self.limiter().count(&format!("fail:{ip}"), now) >= self.cfg.ip_rate_per_minute as usize {
            return Err(ApiError::too_many());
        }
        Ok(())
    }

    pub fn ip_record_failure(&self, ip: &str) {
        let now = self.now();
        self.limiter().hit(&format!("fail:{ip}"), now);
    }

    pub fn sweep_limiter(&self) {
        let now = self.now();
        self.limiter().prune(now);
    }

    // ---- snapshot ----

    pub fn snapshot(&self) -> Snapshot {
        let st = self.st();
        Snapshot {
            version: SNAPSHOT_VERSION,
            owners: st.owners.values().cloned().collect(),
            requests: st.requests.values().cloned().collect(),
            grants: st.grants.values().cloned().collect(),
        }
    }

    pub fn restore(&self, snap: Snapshot) {
        let mut st = self.st();
        st.owners = snap.owners.into_iter().map(|o| (o.owner_id.clone(), o)).collect();
        st.requests = snap.requests.into_iter().map(|r| (r.request_id.clone(), r)).collect();
        st.token_index.clear();
        st.grants.clear();
        for mut g in snap.grants {
            g.runtime.meter.clear_inflight();
            st.token_index.insert(g.token_hash.clone(), g.runtime.grant.grant_id.clone());
            st.grants.insert(g.runtime.grant.grant_id.clone(), g);
        }
    }

    /// Writes the snapshot atomically (temporary file, then rename), readable by the owner of the file only.
    pub fn save_snapshot(&self) -> std::io::Result<()> {
        let Some(path) = &self.cfg.state_file else { return Ok(()) };
        let json = serde_json::to_vec_pretty(&self.snapshot()).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("tmp");
        {
            use std::io::Write;
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)
    }

    pub fn load_snapshot(&self) -> std::io::Result<bool> {
        let Some(path) = &self.cfg.state_file else { return Ok(false) };
        match std::fs::read(path) {
            Ok(bytes) => {
                let snap: Snapshot = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
                if snap.version != SNAPSHOT_VERSION {
                    return Err(std::io::Error::other(format!("unsupported snapshot version {}", snap.version)));
                }
                self.restore(snap);
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    // ---- periodic cleanup ----

    pub fn sweep(&self) {
        let now = self.now();
        let mut st = self.st();
        for r in st.requests.values_mut() {
            if r.status == RequestStatus::Pending && now >= r.expires_at {
                r.status = RequestStatus::Expired;
            }
        }
        let running: std::collections::HashSet<String> = st.jobs.values().map(|j| j.grant_id.clone()).collect();
        for id in &running {
            Self::enforce_grant_locked(&st, id, now);
        }
        let retention = self.cfg.ended_grant_retention_secs;
        let dead: Vec<String> = st
            .grants
            .values()
            .filter(|g| {
                let end = match g.runtime.grant.state(now) {
                    GrantState::Revoked => g.runtime.grant.revoked_at.unwrap_or(now),
                    GrantState::Expired => g.runtime.grant.expires_at,
                    _ => return false,
                };
                now.saturating_sub(end) >= retention
            })
            .map(|g| g.runtime.grant.grant_id.clone())
            .collect();
        for id in dead {
            if let Some(g) = st.grants.remove(&id) {
                st.token_index.remove(&g.token_hash);
            }
        }
        let live: std::collections::HashSet<String> = st.grants.keys().cloned().collect();
        st.requests.retain(|_, r| {
            let done = !matches!(r.status, RequestStatus::Pending);
            !(done && now.saturating_sub(r.expires_at) >= retention && r.grant_id.as_ref().is_none_or(|g| !live.contains(g)))
        });
        st.pairing_failures.retain(|_, q| q.back().is_some_and(|t| t + 60 > now));
        drop(st);
        self.sweep_limiter();
    }

    // ---- grant bookkeeping used by several endpoints ----

    /// D21: when [grant_id] cannot be used any more (revoked, expired, paused), the answers that are being
    /// produced for it stop now. Each running job is told to stop (its HTTP handler ends the guest's answer)
    /// and the owner agent gets a `job_cancel`, which makes it drop the provider call. Idempotent.
    pub fn enforce_grant(&self, grant_id: &str) {
        let now = self.now();
        let st = self.st();
        Self::enforce_grant_locked(&st, grant_id, now);
    }

    pub fn enforce_grant_locked(st: &State, grant_id: &str, now: u64) {
        let Some(err) = st.grants.get(grant_id).and_then(|g| g.runtime.grant.state_error(now)) else { return };
        for (job_id, slot) in st.jobs.iter().filter(|(_, s)| s.grant_id == grant_id) {
            if slot.stop.borrow().is_some() {
                continue;
            }
            slot.stop.send_replace(Some(err));
            if let Some(conn) = st.conns.get(&slot.owner_id) {
                let frame = serde_json::to_string(&RelayFrame::JobCancel { job_id: job_id.clone() }).expect("serializable");
                let _ = conn.tx.try_send(frame);
            }
        }
    }

    pub fn record_usage(&self, grant_id: &str, entry: UsageEntry) {
        let mut st = self.st();
        if let Some(g) = st.grants.get_mut(grant_id) {
            g.usage_log.push_back(entry);
            while g.usage_log.len() > self.cfg.max_usage_log_entries {
                g.usage_log.pop_front();
            }
        }
    }

    pub fn new_grant(&self, st: &mut State, owner: &Owner, req: &RequestRec, scope: Scope, ttl_secs: u64, token: &str) -> Grant {
        let now = self.now();
        let grant = Grant {
            grant_id: crypto::new_id("grt_"),
            owner_id: owner.owner_id.clone(),
            guest_public_key: req.guest_public_key.clone(),
            guest_fingerprint: req.guest_fingerprint.clone(),
            guest_name: req.guest_name.clone(),
            scope,
            created_at: now,
            expires_at: now.saturating_add(ttl_secs),
            paused: false,
            revoked_at: None,
        };
        let rec = GrantRec {
            runtime: GrantRuntime::new(grant.clone()),
            owner_name: owner.display_name.clone(),
            token_hash: crypto::token_hash(token),
            request_id: req.request_id.clone(),
            usage_log: VecDeque::new(),
        };
        st.token_index.insert(rec.token_hash.clone(), grant.grant_id.clone());
        st.grants.insert(grant.grant_id.clone(), rec);
        grant
    }
}
