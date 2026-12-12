//! The Owner Agent core: runs on the owner's side, holds no key itself, and serves guest requests for the
//! owner. The real API key stays in the caller's secret store ([`KeyLookup`]); the agent asks for it for the
//! duration of one upstream call, and never puts it into a frame sent to the relay.
//!
//! The agent is transport-agnostic: the caller feeds it [`JobFrame`]s from the relay socket and forwards the
//! [`OwnerFrame`]s it emits. The agent keeps its own copy of the grants the owner approved and enforces
//! them again, so a relay that lies about a grant gets nothing from the owner's key.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine;
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::BoxStream;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::chat::{ChatInfo, UsageTracker, estimated_cost, parse_chat_request};
use super::clock::Clock;
use super::crypto::{self, ReplayGuard, RequestRef};
use super::grant::{Grant, GrantRuntime, GrantState, UseRequest};
use super::meter::UseError;
use super::protocol::{GrantUpdate, GrantView, JobFrame, OwnerFrame, PATH_CHAT, Usage};
use super::scope::{self, ROUTE_CHAT, ScopeError, ScopeLimits};
use crate::secrets::redaction;

/// A secret value that never prints itself.
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretString(***)")
    }
}

/// The owner's secret store, seen from the agent: the key for an upstream provider id, on demand.
pub trait KeyLookup: Send + Sync {
    fn lookup(&self, upstream_id: &str) -> Option<SecretString>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamError(pub String);

pub type ByteStream = BoxStream<'static, Result<Vec<u8>, UpstreamError>>;

/// One call to the owner's provider. The implementation puts `api_key` into the provider's auth header.
pub struct UpstreamRequest {
    pub upstream_id: String,
    pub model: String,
    /// The guest's JSON body (possibly with `stream_options` added by the agent).
    pub body: Vec<u8>,
    pub stream: bool,
    pub api_key: SecretString,
}

impl std::fmt::Debug for UpstreamRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpstreamRequest")
            .field("upstream_id", &self.upstream_id)
            .field("model", &self.model)
            .field("api_key", &"***")
            .finish()
    }
}

pub struct UpstreamResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: ByteStream,
}

/// The upstream HTTP call (the caller's HTTP client): `POST <provider>/chat/completions`.
pub trait Upstream: Send + Sync {
    fn chat(&self, req: UpstreamRequest) -> BoxFuture<'_, Result<UpstreamResponse, UpstreamError>>;
}

#[derive(Debug, Clone)]
pub struct OwnerAgentConfig {
    pub owner_id: String,
    pub owner_name: String,
    /// The models the owner has ENABLED: model id -> upstream (provider) id used to look up the key.
    pub models: BTreeMap<String, String>,
    /// Ceilings for grants; `allowed_models` is always replaced by the keys of `models`.
    pub limits: ScopeLimits,
    pub skew_secs: u64,
    pub assumed_max_tokens: u64,
    /// Ask the upstream for token usage in streams (`stream_options.include_usage`) when the guest did not.
    pub request_stream_usage: bool,
    /// How much of an upstream error body is passed on (after redaction).
    pub max_error_body_bytes: usize,
    pub max_body_bytes: usize,
}

impl OwnerAgentConfig {
    pub fn new(owner_id: &str, owner_name: &str, models: BTreeMap<String, String>) -> Self {
        Self {
            owner_id: owner_id.to_string(),
            owner_name: owner_name.to_string(),
            models,
            limits: ScopeLimits::default(),
            skew_secs: 300,
            assumed_max_tokens: 4096,
            request_stream_usage: false,
            max_error_body_bytes: 16 * 1024,
            max_body_bytes: 1 << 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantError {
    WrongOwner,
    BadGuestKey,
    Scope(ScopeError),
    Unknown,
    NotAllowed,
}

impl std::fmt::Display for GrantError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GrantError::WrongOwner => f.write_str("grant belongs to another owner"),
            GrantError::BadGuestKey => f.write_str("grant has an invalid guest key"),
            GrantError::Scope(e) => write!(f, "scope rejected: {e}"),
            GrantError::Unknown => f.write_str("unknown grant"),
            GrantError::NotAllowed => f.write_str("grant is final"),
        }
    }
}

impl std::error::Error for GrantError {}

/// The agent's persistent state (grants with their meters). The caller stores it wherever it keeps settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentState {
    pub grants: Vec<GrantRuntime>,
}

/// A running job. `stop` is set when the job is cut because of its grant (not because the guest left).
struct JobEntry {
    grant_id: String,
    cancel: CancellationToken,
    stop: Option<UseError>,
}

struct Inner {
    grants: HashMap<String, GrantRuntime>,
    replay: ReplayGuard,
    jobs: HashMap<String, JobEntry>,
}

/// How often a running stream looks at its grant (time based expiry has no event that could wake it).
const GRANT_WATCH_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

pub struct OwnerAgent {
    cfg: OwnerAgentConfig,
    keys: Arc<dyn KeyLookup>,
    upstream: Arc<dyn Upstream>,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
}

impl OwnerAgent {
    pub fn new(cfg: OwnerAgentConfig, keys: Arc<dyn KeyLookup>, upstream: Arc<dyn Upstream>, clock: Arc<dyn Clock>) -> Self {
        let replay = ReplayGuard::new(cfg.skew_secs);
        Self { cfg, keys, upstream, clock, inner: Mutex::new(Inner { grants: HashMap::new(), replay, jobs: HashMap::new() }) }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The limits grants are checked against: the configured ceilings, restricted to the enabled models.
    pub fn limits(&self) -> ScopeLimits {
        ScopeLimits { allowed_models: Some(self.cfg.models.keys().cloned().collect()), ..self.cfg.limits.clone() }
    }

    /// Records a grant the owner approved (the relay's reply to the approval). Refuses a grant that is not
    /// within the owner's limits, so a relay cannot widen what the owner agreed to.
    pub fn add_grant(&self, grant: Grant) -> Result<(), GrantError> {
        if grant.owner_id != self.cfg.owner_id {
            return Err(GrantError::WrongOwner);
        }
        if crypto::parse_public_key(&grant.guest_public_key).is_none() {
            return Err(GrantError::BadGuestKey);
        }
        scope::validate(&grant.scope, grant.expires_at.saturating_sub(grant.created_at), &self.limits()).map_err(GrantError::Scope)?;
        self.lock().grants.insert(grant.grant_id.clone(), GrantRuntime::new(grant));
        Ok(())
    }

    pub fn apply_update(&self, grant_id: &str, update: &GrantUpdate) -> Result<(), GrantError> {
        let now = self.clock.now();
        let limits = self.limits();
        let mut inner = self.lock();
        let rt = inner.grants.get_mut(grant_id).ok_or(GrantError::Unknown)?;
        if matches!(rt.grant.state(now), GrantState::Revoked | GrantState::Expired) {
            return Err(GrantError::NotAllowed);
        }
        let new_scope = update.scope.as_ref().unwrap_or(&rt.grant.scope);
        let new_expiry = update.ttl_secs.map_or(rt.grant.expires_at, |t| now.saturating_add(t));
        scope::validate(new_scope, new_expiry.saturating_sub(now).max(limits.min_ttl_secs), &limits).map_err(GrantError::Scope)?;
        if let Some(s) = &update.scope {
            rt.grant.scope = s.clone();
        }
        rt.grant.expires_at = new_expiry;
        if let Some(p) = update.paused {
            rt.grant.paused = p;
        }
        // D21: a grant that is not usable any more stops the answers that are being produced for it
        Self::stop_unusable_jobs(&mut inner, grant_id, now);
        Ok(())
    }

    pub fn revoke(&self, grant_id: &str) -> Result<(), GrantError> {
        let now = self.clock.now();
        let mut inner = self.lock();
        let rt = inner.grants.get_mut(grant_id).ok_or(GrantError::Unknown)?;
        rt.grant.revoked_at.get_or_insert(now);
        Self::stop_unusable_jobs(&mut inner, grant_id, now);
        Ok(())
    }

    /// Cuts every running job of [grant_id] if the grant cannot be used right now (revoked, expired, paused).
    /// The upstream calls are dropped at once; each job then reports a `job_error` with the reason and books
    /// what it had used. A job that was cut is never revived: resuming only affects later requests.
    fn stop_unusable_jobs(inner: &mut Inner, grant_id: &str, now: u64) {
        let Some(err) = inner.grants.get(grant_id).and_then(|rt| rt.grant.state_error(now)) else { return };
        for job in inner.jobs.values_mut().filter(|j| j.grant_id == grant_id) {
            job.stop.get_or_insert(err);
            job.cancel.cancel();
        }
    }

    pub fn grants(&self) -> Vec<GrantView> {
        let now = self.clock.now();
        let inner = self.lock();
        let mut v: Vec<GrantView> = inner.grants.values().map(|rt| GrantView::build(rt, &self.cfg.owner_name, now)).collect();
        v.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.grant_id.cmp(&b.grant_id)));
        v
    }

    pub fn export_state(&self) -> AgentState {
        AgentState { grants: self.lock().grants.values().cloned().collect() }
    }

    pub fn import_state(&self, state: AgentState) {
        let mut inner = self.lock();
        inner.grants.clear();
        for mut rt in state.grants {
            rt.meter.clear_inflight();
            inner.grants.insert(rt.grant.grant_id.clone(), rt);
        }
    }

    /// Stops a running job (the guest went away or the relay asked to cancel).
    pub fn cancel_job(&self, job_id: &str) {
        if let Some(j) = self.lock().jobs.get(job_id) {
            j.cancel.cancel();
        }
    }

    /// Checks the grants of the running jobs now and cuts those whose grant ended (expiry has no other
    /// trigger). Running streams also do this themselves a few times a second.
    pub fn enforce_grants(&self) {
        let now = self.clock.now();
        let mut inner = self.lock();
        let ids: Vec<String> = inner.jobs.values().map(|j| j.grant_id.clone()).collect();
        for id in ids {
            Self::stop_unusable_jobs(&mut inner, &id, now);
        }
    }

    /// Number of jobs that are running (for tests and status displays).
    pub fn running_jobs(&self) -> usize {
        self.lock().jobs.len()
    }

    fn fail(&self, job_id: &str, status: u16, code: &str, message: &str) -> OwnerFrame {
        OwnerFrame::JobError { job_id: job_id.to_string(), status, code: code.to_string(), message: message.to_string() }
    }

    /// Serves one job. Emits `JobHead`, `JobChunk`s and `JobEnd`, or a single `JobError`.
    pub async fn handle_job(&self, job: JobFrame, out: &mpsc::Sender<OwnerFrame>) {
        let cancel = CancellationToken::new();
        self.lock().jobs.insert(job.job_id.clone(), JobEntry { grant_id: job.grant_id.clone(), cancel: cancel.clone(), stop: None });
        let result = self.run_job(&job, out, &cancel).await;
        self.lock().jobs.remove(&job.job_id);
        if let Err(frame) = result {
            let _ = out.send(frame).await;
        }
    }

    /// Checks everything that decides whether the key may be used; on success returns what the upstream
    /// call needs and the reservation.
    fn authorize(&self, job: &JobFrame, body: &[u8]) -> Result<(ChatInfo, crate::collab::meter::Ticket), OwnerFrame> {
        let now = self.clock.now();
        let id = job.job_id.as_str();
        if !job.method.eq_ignore_ascii_case("POST") || job.path != PATH_CHAT {
            return Err(self.fail(id, 404, "route_not_granted", "unknown route"));
        }
        if body.len() > self.cfg.max_body_bytes {
            return Err(self.fail(id, 413, "body_too_large", "request body is too large"));
        }
        let info = parse_chat_request(body).map_err(|e| self.fail(id, 400, e.code(), "the request body is not a valid chat request"))?;
        let mut inner = self.lock();
        let Inner { grants, replay, .. } = &mut *inner;
        let Some(rt) = grants.get_mut(&job.grant_id) else {
            return Err(self.fail(id, 403, "unknown_grant", "no such grant for this owner"));
        };
        if rt.grant.scope.require_signature {
            let Some(sig) = &job.sig else {
                return Err(self.fail(id, 401, "signature_required", "this access requires a signed request"));
            };
            let subject = format!("grant:{}", job.grant_id);
            let req = RequestRef { subject: &subject, method: &job.method, target: &job.path, body };
            replay
                .verify(now, &rt.grant.guest_public_key, &req, sig)
                .map_err(|e| self.fail(id, 401, e.code(), "the request signature was not accepted"))?;
        }
        if !self.cfg.models.contains_key(&info.model) {
            return Err(self.fail(id, 403, "model_not_enabled", "the owner no longer offers this model"));
        }
        let req = UseRequest {
            model: &info.model,
            route: ROUTE_CHAT,
            uses_tools: info.uses_tools,
            estimated_tokens: estimated_cost(body.len(), &info, self.cfg.assumed_max_tokens),
        };
        let ticket = rt.admit(now, &req).map_err(|e: UseError| self.fail(id, e.http_status(), e.code(), e.message()))?;
        Ok((info, ticket))
    }

    fn settle(&self, grant_id: &str, ticket: crate::collab::meter::Ticket, usage: Option<&Usage>) {
        let now = self.clock.now();
        if let Some(rt) = self.lock().grants.get_mut(grant_id) {
            match usage {
                Some(u) => rt.finish(now, ticket, u.total()),
                None => rt.abort(ticket),
            }
        }
    }

    async fn run_job(&self, job: &JobFrame, out: &mpsc::Sender<OwnerFrame>, cancel: &CancellationToken) -> Result<(), OwnerFrame> {
        let id = job.job_id.as_str();
        let body = base64::engine::general_purpose::STANDARD
            .decode(&job.body_b64)
            .map_err(|_| self.fail(id, 400, "invalid_body", "the request body is not valid base64"))?;
        let (info, ticket) = self.authorize(job, &body)?;
        let upstream_id = self.cfg.models.get(&info.model).cloned().unwrap_or_default();
        let Some(api_key) = self.keys.lookup(&upstream_id) else {
            self.settle(&job.grant_id, ticket, None);
            return Err(self.fail(id, 503, "owner_key_missing", "the owner has no key configured for this model"));
        };
        let upstream_body = self.prepare_body(&body, &info);
        let key_text = api_key.expose().to_string();
        let call = self.upstream.chat(UpstreamRequest {
            upstream_id,
            model: info.model.clone(),
            body: upstream_body,
            stream: info.stream,
            api_key,
        });
        let mut watch = tokio::time::interval(GRANT_WATCH_INTERVAL);
        tokio::pin!(call);
        let sent = loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break None,
                _ = watch.tick() => self.enforce_grants(),
                r = &mut call => break Some(r),
            }
        };
        let Some(sent) = sent else {
            // cut before the provider answered (a long wait before the first byte is the normal case for
            // answers that are not streamed): nothing was delivered, so nothing is charged
            self.settle(&job.grant_id, ticket, None);
            let stopped = self.lock().jobs.get(id).and_then(|j| j.stop);
            return Err(match stopped {
                Some(why) => self.fail(id, why.http_status(), why.code(), why.message()),
                None => self.fail(id, 499, "job_cancelled", "the request was cancelled"),
            });
        };
        let resp = match sent {
            Ok(r) => r,
            Err(_) => {
                self.settle(&job.grant_id, ticket, None);
                return Err(self.fail(id, 502, "upstream_unreachable", "the owner's provider could not be reached"));
            }
        };
        if matches!(resp.status, 401 | 403 | 407) {
            self.settle(&job.grant_id, ticket, None);
            return Err(self.fail(id, 502, "upstream_auth_failed", "the owner's provider did not accept the request"));
        }
        if !(200..300).contains(&resp.status) {
            let frames = self.error_passthrough(id, resp, &key_text).await;
            self.settle(&job.grant_id, ticket, None);
            for f in frames {
                let _ = out.send(f).await;
            }
            return Ok(());
        }
        let mut tracker = UsageTracker::new(info.stream);
        let mut body_stream = resp.body;
        let b64 = base64::engine::general_purpose::STANDARD;
        let mut ok =
            out.send(OwnerFrame::JobHead { job_id: id.to_string(), status: resp.status, content_type: resp.content_type }).await.is_ok();
        let mut failed = false;
        let mut watch = tokio::time::interval(GRANT_WATCH_INTERVAL);
        while ok {
            // `biased`: once a job was cut nothing more of the provider's answer is passed on
            tokio::select! {
                biased;
                _ = cancel.cancelled() => { ok = false; }
                _ = watch.tick() => self.enforce_grants(),
                next = body_stream.next() => match next {
                    Some(Ok(chunk)) => {
                        tracker.feed(&chunk);
                        ok = out.send(OwnerFrame::JobChunk { job_id: id.to_string(), data_b64: b64.encode(&chunk) }).await.is_ok();
                    }
                    Some(Err(_)) => { failed = true; break; }
                    None => break,
                }
            }
        }
        // the upstream call ends here, whatever the reason (dropping the body closes the provider connection)
        drop(body_stream);
        let usage = tracker.finish(body.len());
        self.settle(&job.grant_id, ticket, Some(&usage));
        let stopped = self.lock().jobs.get(id).and_then(|j| j.stop);
        if let Some(why) = stopped {
            // The grant ended while the answer was running: the guest side gets a clear end, not silence.
            let _ = out.send(self.fail(id, why.http_status(), why.code(), why.message())).await;
        } else if failed {
            let _ = out.send(self.fail(id, 502, "upstream_interrupted", "the owner's provider stopped answering")).await;
        } else if ok {
            let _ = out.send(OwnerFrame::JobEnd { job_id: id.to_string(), usage }).await;
        }
        Ok(())
    }

    fn prepare_body(&self, body: &[u8], info: &ChatInfo) -> Vec<u8> {
        if !(self.cfg.request_stream_usage && info.stream) {
            return body.to_vec();
        }
        let Ok(mut v) = serde_json::from_slice::<Value>(body) else { return body.to_vec() };
        let Some(obj) = v.as_object_mut() else { return body.to_vec() };
        let so = obj.entry("stream_options").or_insert_with(|| json!({}));
        if let Some(o) = so.as_object_mut() {
            o.entry("include_usage").or_insert(json!(true));
        }
        serde_json::to_vec(&v).unwrap_or_else(|_| body.to_vec())
    }

    /// A provider error (other than an auth failure): status passes, the body is cut and scrubbed of the key.
    async fn error_passthrough(&self, id: &str, resp: UpstreamResponse, key: &str) -> Vec<OwnerFrame> {
        let status = if (400..600).contains(&resp.status) { resp.status } else { 502 };
        let mut collected: Vec<u8> = Vec::new();
        let mut body = resp.body;
        while let Some(Ok(chunk)) = body.next().await {
            let room = self.cfg.max_error_body_bytes.saturating_sub(collected.len());
            collected.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if room <= chunk.len() {
                break;
            }
        }
        let text = String::from_utf8_lossy(&collected).into_owned();
        let secrets = BTreeMap::from([("owner_key".to_string(), key.to_string())]);
        let clean = redaction::redact(&text, &secrets, false);
        vec![
            OwnerFrame::JobHead { job_id: id.to_string(), status, content_type: resp.content_type },
            OwnerFrame::JobChunk { job_id: id.to_string(), data_b64: base64::engine::general_purpose::STANDARD.encode(clean.as_bytes()) },
            OwnerFrame::JobEnd { job_id: id.to_string(), usage: Usage::default() },
        ]
    }
}
