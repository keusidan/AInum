//! The long-running owner agent (`arce share owner serve`, or inside the full screen): holds the
//! owner's grants and meters, keeps the socket to the relay open and serves guest requests with the
//! owner's own provider.
//!
//! What it persists is the grant table with its counters (no key, no token). The key is looked up in
//! the secret store for each upstream call only.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use arce_base::collab::clock::SystemClock;
use arce_base::collab::owner_agent::{AgentState, OwnerAgent, OwnerAgentConfig};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::owner::OwnerCtx;
use super::owner_socket::{self, SocketConfig, SocketEvent};
use super::spool::{self, SpoolOp};
use super::{SharePaths, forms, now_secs, read_json, upstream, write_private_json};
use crate::settings::{Paths, ShareSettings};

/// What the agent tells whoever started it (the terminal or the screen). Ids and counts only: never a
/// prompt, an answer, a key or a token.
#[derive(Clone, Debug)]
pub enum ServeEvent {
    Started {
        owner_id: String,
        relay: String,
        models: Vec<String>,
    },
    Socket(SocketEvent),
    /// An op from a command was applied (or refused): a line to show.
    Note(String),
    Warning(String),
    Stopped,
}

#[derive(Serialize, Deserialize)]
struct Lock {
    pid: u32,
    at: u64,
}

/// Whether a live agent holds the lock (its heartbeat is recent).
pub fn lock_is_live(share: &SharePaths, settings: &ShareSettings) -> bool {
    match read_json::<Lock>(&share.lock_file()) {
        Ok(Some(l)) => now_secs().saturating_sub(l.at) <= stale_after(settings),
        _ => false,
    }
}

fn stale_after(settings: &ShareSettings) -> u64 {
    settings.heartbeat_secs.saturating_mul(3).max(3)
}

struct LockGuard {
    path: std::path::PathBuf,
}

impl LockGuard {
    fn acquire(share: &SharePaths, settings: &ShareSettings) -> Result<LockGuard> {
        if let Ok(Some(l)) = read_json::<Lock>(&share.lock_file())
            && l.pid != std::process::id()
            && now_secs().saturating_sub(l.at) <= stale_after(settings)
        {
            bail!("The sharing agent is already running (pid {}). The same owner can't run twice", l.pid);
        }
        let g = LockGuard { path: share.lock_file() };
        g.beat()?;
        Ok(g)
    }

    fn beat(&self) -> Result<()> {
        write_private_json(&self.path, &Lock { pid: std::process::id(), at: now_secs() })
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn save_state(share: &SharePaths, agent: &OwnerAgent) -> Result<()> {
    write_private_json(&share.agent_state_file(), &agent.export_state())
}

/// Applies one op from a command to the agent; the text says what happened.
fn apply(agent: &OwnerAgent, op: SpoolOp) -> std::result::Result<String, String> {
    match op {
        SpoolOp::AddGrant { grant } => {
            let id = grant.grant_id.clone();
            agent.add_grant(grant).map(|_| format!("Recorded grant {id}")).map_err(|e| format!("Can't record grant {id} ({e})"))
        }
        SpoolOp::Update { grant_id, update } => agent
            .apply_update(&grant_id, &update)
            .map(|_| format!("Updated grant {grant_id}"))
            .map_err(|e| format!("Can't update grant {grant_id} ({e})")),
        SpoolOp::Revoke { grant_id } => {
            agent.revoke(&grant_id).map(|_| format!("Revoked grant {grant_id}")).map_err(|e| format!("Can't revoke grant {grant_id} ({e})"))
        }
    }
}

fn drain_spool(share: &SharePaths, agent: &OwnerAgent, events: &mpsc::UnboundedSender<ServeEvent>) -> bool {
    let (ops, bad) = spool::take_all(&share.spool_dir());
    for name in bad {
        let _ = events.send(ServeEvent::Warning(format!("Discarded an unreadable instruction file: {name}")));
    }
    let changed = !ops.is_empty();
    for op in ops {
        match apply(agent, op) {
            Ok(t) => {
                let _ = events.send(ServeEvent::Note(t));
            }
            Err(t) => {
                let _ = events.send(ServeEvent::Warning(t));
            }
        }
    }
    changed
}

/// Builds the agent for the owner of [ctx]: the enabled models, the owner's ceilings, the key lookup
/// and the upstream.
pub fn build_agent(ctx: &OwnerCtx, models: std::collections::BTreeMap<String, String>) -> Arc<OwnerAgent> {
    let providers = upstream::owner_providers(&ctx.paths);
    let (keys, up) = upstream::agent_io(&ctx.paths, &providers, &ctx.settings);
    let enabled: Vec<String> = models.keys().cloned().collect();
    let mut cfg = OwnerAgentConfig::new(&ctx.identity.owner_id, &ctx.identity.name, models);
    cfg.limits = forms::limits_for(&ctx.settings, &enabled);
    cfg.assumed_max_tokens = ctx.settings.assumed_max_tokens;
    cfg.request_stream_usage = ctx.settings.request_stream_usage;
    Arc::new(OwnerAgent::new(cfg, keys, up, Arc::new(SystemClock)))
}

/// Runs the agent until [stop] is cancelled.
pub async fn run(paths: &Paths, events: mpsc::UnboundedSender<ServeEvent>, stop: CancellationToken) -> Result<()> {
    let ctx = OwnerCtx::load(paths)?;
    let enabled = ctx.enabled();
    for p in &enabled.problems {
        let _ = events.send(ServeEvent::Warning(p.clone()));
    }
    if enabled.models.is_empty() {
        bail!("No models are shared (ainum share owner enable <provider|model>)");
    }
    let _lock = LockGuard::acquire(&ctx.share, &ctx.settings)?;
    let agent = build_agent(&ctx, enabled.models.clone());
    if let Some(state) = read_json::<AgentState>(&ctx.share.agent_state_file())? {
        agent.import_state(state);
    }
    // what the owner decided while no agent was running
    drain_spool(&ctx.share, &agent, &events);
    save_state(&ctx.share, &agent).context("Can't save the state")?;
    let _ = events.send(ServeEvent::Started {
        owner_id: ctx.identity.owner_id.clone(),
        relay: ctx.identity.relay_url.clone(),
        models: enabled.models.keys().cloned().collect(),
    });

    let (sock_tx, mut sock_rx) = mpsc::unbounded_channel::<SocketEvent>();
    let socket_stop = CancellationToken::new();
    let socket = tokio::spawn(owner_socket::run(
        SocketConfig::from_settings(&ctx.identity.relay_url, &ctx.settings),
        arce_base::collab::client::OwnerClient::new(
            arce_base::collab::crypto::KeyPair::from_seed_b64(&ctx.client.key().seed()).context("The owner key is corrupt")?,
            &ctx.identity.owner_id,
        ),
        Arc::clone(&agent),
        Arc::new(SystemClock),
        sock_tx,
        socket_stop.clone(),
    ));

    let mut spool_tick = tokio::time::interval(Duration::from_millis(ctx.settings.spool_poll_ms.max(1)));
    let mut save_tick = tokio::time::interval(Duration::from_secs(ctx.settings.state_save_secs.max(1)));
    let mut beat_tick = tokio::time::interval(Duration::from_secs(ctx.settings.heartbeat_secs.max(1)));
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            Some(e) = sock_rx.recv() => { let _ = events.send(ServeEvent::Socket(e)); }
            _ = spool_tick.tick() => {
                if drain_spool(&ctx.share, &agent, &events)
                    && let Err(e) = save_state(&ctx.share, &agent)
                {
                    let _ = events.send(ServeEvent::Warning(format!("Can't save the state: {e:#}")));
                }
            }
            _ = save_tick.tick() => {
                // the counters change with every request, so the state is also written on a timer
                if let Err(e) = save_state(&ctx.share, &agent) {
                    let _ = events.send(ServeEvent::Warning(format!("Can't save the state: {e:#}")));
                }
            }
            _ = beat_tick.tick() => { let _ = _lock.beat(); }
        }
    }
    socket_stop.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(5), socket).await;
    let saved = save_state(&ctx.share, &agent);
    let _ = events.send(ServeEvent::Stopped);
    saved.context("Can't save the state")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_lock_keeps_a_second_agent_out_and_a_stale_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let share = SharePaths { dir: dir.path().to_path_buf() };
        let settings = ShareSettings { heartbeat_secs: 5, ..Default::default() };
        assert!(!lock_is_live(&share, &settings));
        write_private_json(&share.lock_file(), &Lock { pid: std::process::id().wrapping_add(1), at: now_secs() }).unwrap();
        assert!(lock_is_live(&share, &settings));
        assert!(LockGuard::acquire(&share, &settings).is_err());
        write_private_json(&share.lock_file(), &Lock { pid: std::process::id().wrapping_add(1), at: now_secs() - 100 }).unwrap();
        assert!(!lock_is_live(&share, &settings));
        let g = LockGuard::acquire(&share, &settings).unwrap();
        assert!(lock_is_live(&share, &settings));
        drop(g);
        assert!(!share.lock_file().exists(), "the lock goes away with the agent");
    }
}
