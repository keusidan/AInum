//! The owner's commands: register with a relay, look at requests, approve (with limits), deny, block,
//! pause, edit, revoke, usage, rotate the pairing code.
//!
//! The relay decides nothing the owner did not ask for: an approval is checked against the owner's own
//! ceilings (the library's scope validation, which rejects and never clamps) BEFORE it is sent, and the
//! relay's answer is checked against what was asked (same guest key, same scope) before the agent is
//! told about the grant.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use arce_base::collab::client::OwnerClient;
use arce_base::collab::clock::SystemClock;
use arce_base::collab::crypto::KeyPair;
use arce_base::collab::protocol::{
    AccessRequestList, AccessRequestView, Decision, DecisionKind, GrantList, GrantUpdate, GrantView, PairingCodeResponse,
    RegisterOwnerResponse, UsageEntry, UsageList,
};
use arce_base::collab::scope::ScopeLimits;

use super::forms::{self, ApprovalForm};
use super::relay_http::RelayHttp;
use super::spool::{self, SpoolOp};
use super::upstream::{self, EnabledModels};
use super::{OWNER_SEED_SECRET, OwnerIdentity, SharePaths, default_display_name, normalize_relay_url, now_secs};
use crate::secrets::{SecretStore, StoredSecret};
use crate::settings::{Paths, ShareSettings};

/// The invite text an owner gives to a guest.
pub fn invite_text(relay_url: &str, owner_id: &str, code: &str) -> String {
    let mut u = url::Url::parse("ainum-collab://invite").expect("static url");
    u.query_pairs_mut().append_pair("relay", relay_url).append_pair("owner", owner_id).append_pair("code", code);
    u.to_string()
}

pub struct Registered {
    pub identity: OwnerIdentity,
    pub pairing_code: String,
    pub invite: String,
}

/// Creates the owner's key, registers it and stores the seed (only the seed) in the secret store.
/// The pairing code is returned once; the relay keeps only a hash and nothing here stores it.
pub async fn register(paths: &Paths, relay: Option<&str>, name: Option<&str>, registration_code: Option<&str>) -> Result<Registered> {
    let settings = ShareSettings::load(paths);
    let share = SharePaths::new(paths, &settings);
    if let Some(id) = OwnerIdentity::load(&share)? {
        bail!("Already registered (owner {}). To start over: ainum share owner unregister", id.owner_id);
    }
    let relay = relay.map(str::to_string).filter(|r| !r.trim().is_empty()).unwrap_or_else(|| settings.relay_url.clone());
    if relay.trim().is_empty() {
        bail!("A relay address is needed (--relay URL, or ainum config set share.relay_url URL)");
    }
    let relay = normalize_relay_url(&relay)?;
    let name = name
        .map(str::to_string)
        .filter(|n| !n.trim().is_empty())
        .or_else(|| Some(settings.owner_name.clone()).filter(|n| !n.is_empty()))
        .unwrap_or_else(default_display_name);
    let name: String = name.trim().chars().take(arce_base::collab::protocol::MAX_OWNER_NAME_CHARS).collect();

    let key = KeyPair::generate();
    // the seed is stored before the relay hears of the key, so a registered owner is never keyless
    let mut store = SecretStore::load(paths.secrets_file());
    store.items.insert(OWNER_SEED_SECRET.into(), StoredSecret { value: key.seed(), hosts: vec![] });
    store.save()?;
    let http = RelayHttp::new(&relay, Duration::from_secs(settings.connect_timeout_secs), Duration::from_secs(settings.http_timeout_secs));
    let req = OwnerClient::register(&key, &SystemClock, &name, registration_code);
    let answered: Result<RegisterOwnerResponse> = http.send_typed(&req).await.map_err(Into::into);
    let resp = match answered {
        Ok(r) => r,
        Err(e) => {
            store.items.remove(OWNER_SEED_SECRET);
            let _ = store.save();
            return Err(e);
        }
    };
    let identity = OwnerIdentity {
        relay_url: relay.clone(),
        owner_id: resp.owner_id.clone(),
        name,
        public_key: key.public_key(),
        created_at: now_secs(),
    };
    identity.save(&share)?;
    let invite = invite_text(&relay, &resp.owner_id, &resp.pairing_code);
    Ok(Registered { identity, pairing_code: resp.pairing_code, invite })
}

/// Leaves the relay (every grant is revoked there) and forgets the key and the local state.
pub async fn unregister(paths: &Paths) -> Result<()> {
    let ctx = OwnerCtx::load(paths)?;
    ctx.http.send(&ctx.client.deregister(&SystemClock)).await?;
    let mut store = SecretStore::load(paths.secrets_file());
    store.items.remove(OWNER_SEED_SECRET);
    store.save()?;
    for f in [ctx.share.owner_file(), ctx.share.agent_state_file()] {
        let _ = std::fs::remove_file(f);
    }
    let _ = std::fs::remove_dir_all(ctx.share.spool_dir());
    Ok(())
}

/// A request or grant id typed by a person: the whole id or a prefix that names exactly one.
pub fn resolve_id<'a>(typed: &str, ids: impl Iterator<Item = &'a str>, what: &str) -> Result<String> {
    let typed = typed.trim();
    let all: Vec<&str> = ids.collect();
    if let Some(exact) = all.iter().find(|i| **i == typed) {
        return Ok((*exact).to_string());
    }
    let hits: Vec<&&str> = all.iter().filter(|i| !typed.is_empty() && i.starts_with(typed)).collect();
    match hits.as_slice() {
        [one] => Ok((**one).to_string()),
        [] => bail!("No {what} {typed}"),
        _ => bail!("The {what} id {typed} matches more than one. Type more of it"),
    }
}

pub struct OwnerCtx {
    pub paths: Paths,
    pub share: SharePaths,
    pub settings: ShareSettings,
    pub identity: OwnerIdentity,
    pub client: OwnerClient,
    pub http: RelayHttp,
}

impl OwnerCtx {
    pub fn load(paths: &Paths) -> Result<OwnerCtx> {
        let settings = ShareSettings::load(paths);
        let share = SharePaths::new(paths, &settings);
        let identity = OwnerIdentity::load(&share)?.context("Not registered as an owner yet (ainum share owner register --relay URL)")?;
        let seed = SecretStore::load(paths.secrets_file()).value(OWNER_SEED_SECRET).context(
            "The owner key is not in the key store (registered on another device? Start over with ainum share owner unregister)",
        )?;
        let key = KeyPair::from_seed_b64(&seed).context("The owner key is corrupt")?;
        if key.public_key() != identity.public_key {
            bail!("The owner key doesn't match the registration (check {OWNER_SEED_SECRET} in the key store)");
        }
        let http = RelayHttp::new(
            &identity.relay_url,
            Duration::from_secs(settings.connect_timeout_secs),
            Duration::from_secs(settings.http_timeout_secs),
        );
        let client = OwnerClient::new(key, &identity.owner_id);
        Ok(OwnerCtx { paths: paths.clone(), share, settings, identity, client, http })
    }

    /// The models the owner has enabled for sharing, resolved against the providers.
    pub fn enabled(&self) -> EnabledModels {
        upstream::enabled_models(&self.settings, &upstream::owner_providers(&self.paths))
    }

    pub fn limits(&self) -> ScopeLimits {
        forms::limits_for(&self.settings, &self.enabled().models.keys().cloned().collect::<Vec<_>>())
    }

    pub async fn pending(&self) -> Result<Vec<AccessRequestView>> {
        let list: AccessRequestList = self.http.send_typed(&self.client.list_requests(&SystemClock)).await?;
        Ok(list.requests)
    }

    pub async fn grants(&self) -> Result<Vec<GrantView>> {
        let list: GrantList = self.http.send_typed(&self.client.list_grants(&SystemClock)).await?;
        Ok(list.grants)
    }

    /// Hands [op] to the running agent and, when one runs, waits (briefly) until it has taken it, so
    /// that "resumed" or "approved" is true for the next request, not only after the next look.
    async fn spool(&self, op: &SpoolOp) -> Result<()> {
        let dir = self.share.spool_dir();
        spool::push(&dir, op)?;
        if self.agent_running() {
            let patience = Duration::from_millis((self.settings.spool_poll_ms * 8).max(2000));
            let started = std::time::Instant::now();
            while spool::waiting(&dir) > 0 && started.elapsed() < patience {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            // the agent removes a file just before it applies it
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        Ok(())
    }

    /// Whether an agent (`share owner serve`) is running now.
    pub fn agent_running(&self) -> bool {
        super::serve::lock_is_live(&self.share, &self.settings)
    }

    /// The form an approval starts from for [request]: the template, on the model the guest asked for.
    pub fn template_for(&self, request: Option<&AccessRequestView>) -> (arce_base::collab::scope::Scope, u64) {
        let enabled: Vec<String> = self.enabled().models.keys().cloned().collect();
        let first = request.and_then(|r| r.requested.as_ref()).and_then(|s| s.models.first()).map(String::as_str);
        forms::template(&self.settings, &enabled, first)
    }

    /// Approves [request_id] with [form] on top of the template. Rejected (nothing is sent) when the
    /// result is above the owner's ceilings or names a model that is not enabled.
    pub async fn approve(&self, request_id: &str, form: &ApprovalForm) -> Result<GrantView> {
        let pending = self.pending().await?;
        let id = resolve_id(request_id, pending.iter().map(|r| r.request_id.as_str()), "request")?;
        let req = pending.iter().find(|r| r.request_id == id).context("No such request")?;
        let (base, base_ttl) = self.template_for(Some(req));
        let (scope, ttl) = form.apply(&base, base_ttl);
        let limits = self.limits();
        forms::validate(&scope, ttl, &limits, &self.settings).map_err(anyhow::Error::msg)?;

        let decision = Decision { decision: DecisionKind::Approve, scope: Some(scope.clone()), ttl_secs: Some(ttl) };
        let view: GrantView = self.http.send_typed(&self.client.decide(&SystemClock, &id, &decision)).await?;
        // The relay answered. Believe it only if it is what was asked: the same guest, the same scope.
        if view.owner_id != self.identity.owner_id || view.guest_public_key != req.guest_public_key || view.scope != scope {
            let _ = self.http.send(&self.client.revoke_grant(&SystemClock, &view.grant_id)).await;
            bail!("The relay's answer didn't match what you approved (another guest or other limits). That grant was revoked");
        }
        self.spool(&SpoolOp::AddGrant { grant: view.to_grant() }).await?;
        Ok(view)
    }

    pub async fn deny(&self, request_id: &str, block: bool) -> Result<()> {
        let pending = self.pending().await?;
        let id = resolve_id(request_id, pending.iter().map(|r| r.request_id.as_str()), "request")?;
        let d = Decision { decision: if block { DecisionKind::Block } else { DecisionKind::Deny }, scope: None, ttl_secs: None };
        self.http.send(&self.client.decide(&SystemClock, &id, &d)).await?;
        Ok(())
    }

    async fn resolve_grant(&self, typed: &str) -> Result<GrantView> {
        let grants = self.grants().await?;
        let id = resolve_id(typed, grants.iter().map(|g| g.grant_id.as_str()), "grant")?;
        grants.into_iter().find(|g| g.grant_id == id).context("No such grant")
    }

    /// Pause (the safe direction: the agent is told first) or resume (the relay first).
    pub async fn set_paused(&self, grant: &str, paused: bool) -> Result<GrantView> {
        let g = self.resolve_grant(grant).await?;
        let update = GrantUpdate { paused: Some(paused), scope: None, ttl_secs: None };
        if paused {
            self.spool(&SpoolOp::Update { grant_id: g.grant_id.clone(), update: update.clone() }).await?;
        }
        let view: GrantView = self.http.send_typed(&self.client.update_grant(&SystemClock, &g.grant_id, &update)).await?;
        if !paused {
            self.spool(&SpoolOp::Update { grant_id: g.grant_id, update }).await?;
        }
        Ok(view)
    }

    /// Edits the scope and/or the lifetime (counted from now) of a grant. The whole new scope is
    /// validated like an approval.
    pub async fn edit(&self, grant: &str, form: &ApprovalForm) -> Result<GrantView> {
        let g = self.resolve_grant(grant).await?;
        let (scope, _) = form.apply(&g.scope, 0);
        let remaining = g.expires_at.saturating_sub(now_secs());
        let ttl_for_check = form.ttl_secs.unwrap_or(remaining).max(self.limits().min_ttl_secs);
        forms::validate(&scope, ttl_for_check, &self.limits(), &self.settings).map_err(anyhow::Error::msg)?;
        let update = GrantUpdate { paused: None, scope: Some(scope.clone()), ttl_secs: form.ttl_secs };
        let view: GrantView = self.http.send_typed(&self.client.update_grant(&SystemClock, &g.grant_id, &update)).await?;
        if view.scope != scope {
            bail!("The relay's answer didn't match your edit. Check with ainum share owner grants");
        }
        self.spool(&SpoolOp::Update { grant_id: g.grant_id, update }).await?;
        Ok(view)
    }

    /// Revokes. The agent is told first: even if the relay cannot be reached, the next request is refused.
    pub async fn revoke(&self, grant: &str) -> Result<GrantView> {
        let g = self.resolve_grant(grant).await?;
        self.spool(&SpoolOp::Revoke { grant_id: g.grant_id.clone() }).await?;
        let view: GrantView = self.http.send_typed(&self.client.revoke_grant(&SystemClock, &g.grant_id)).await?;
        Ok(view)
    }

    pub async fn usage(&self, grant: &str, limit: u32) -> Result<Vec<UsageEntry>> {
        let g = self.resolve_grant(grant).await?;
        let list: UsageList = self.http.send_typed(&self.client.usage(&SystemClock, &g.grant_id, limit)).await?;
        Ok(list.entries)
    }

    /// A new pairing code; the old one stops working. Returns the invite (shown once).
    pub async fn rotate_code(&self) -> Result<String> {
        let r: PairingCodeResponse = self.http.send_typed(&self.client.rotate_pairing_code(&SystemClock)).await?;
        Ok(invite_text(&self.identity.relay_url, &self.identity.owner_id, &r.pairing_code))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_invite_text_round_trips_through_a_url() {
        let t = invite_text("https://relay.example.com", "own_abc", "ABCDE-FGHJK");
        assert!(t.starts_with("ainum-collab://invite?"), "{t}");
        let u = url::Url::parse(&t).unwrap();
        let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!(q["relay"], "https://relay.example.com");
        assert_eq!(q["owner"], "own_abc");
        assert_eq!(q["code"], "ABCDE-FGHJK");
    }

    #[test]
    fn ids_resolve_by_prefix_only_when_unambiguous() {
        let ids = ["req_aaa1", "req_aaa2", "req_bbb"];
        assert_eq!(resolve_id("req_bbb", ids.iter().copied(), "x").unwrap(), "req_bbb");
        assert_eq!(resolve_id("req_b", ids.iter().copied(), "x").unwrap(), "req_bbb");
        assert!(resolve_id("req_aaa", ids.iter().copied(), "x").is_err());
        assert!(resolve_id("req_zzz", ids.iter().copied(), "x").is_err());
        assert!(resolve_id("", ids.iter().copied(), "x").is_err());
        assert_eq!(resolve_id("req_aaa1", ids.iter().copied(), "x").unwrap(), "req_aaa1", "exact beats prefix");
    }
}
