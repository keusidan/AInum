//! The guest's side: join with an invite, wait for the owner's answer, keep the grant token in the secret
//! store, add a read-only provider that uses it, show what is left, and leave.
//!
//! The grant token is shown by the relay exactly once (on the first signed poll after approval), so it
//! is written to the secret store before anything else is done with it. The provider that is added has
//! no key field: its key is the stored token (secret id = provider id), so the normal chat path works
//! unchanged and `arce secrets` shows only that a value exists.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use arce_base::collab::client::GuestClient;
use arce_base::collab::clock::SystemClock;
use arce_base::collab::crypto::{self, KeyPair, normalize_pairing_code};
use arce_base::collab::protocol::{GrantView, GuestRequestStatus, RequestStatus, TokenState};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::relay_http::{RelayError, RelayHttp};
use super::{SHARED_PROVIDER_PREFIX, SharePaths, default_display_name, normalize_relay_url, now_secs, read_json, write_private_json};
use crate::provider::{ModelConfig, ProviderConfig, ToolMode};
use crate::secrets::{SecretStore, StoredSecret};
use crate::settings::{Paths, ShareSettings};

/// What an invite says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub relay_url: String,
    pub owner_id: String,
    pub code: String,
}

/// `ainum-collab://invite?relay=https://…&owner=own_…&code=ABCDE-FGHJK`
pub fn parse_invite(text: &str) -> Result<Invite> {
    let text = text.trim();
    let u = url::Url::parse(text).map_err(|_| anyhow::anyhow!("Can't read the invite text (it looks like ainum-collab://invite?...)"))?;
    if u.scheme() != "ainum-collab" || u.host_str() != Some("invite") {
        bail!("This is not invite text (it looks like ainum-collab://invite?...)");
    }
    let get = |k: &str| u.query_pairs().find(|(name, _)| name == k).map(|(_, v)| v.into_owned());
    let relay_url = normalize_relay_url(&get("relay").context("The invite has no relay address (relay)")?)?;
    let owner_id = get("owner").context("The invite has no owner (owner)")?;
    if !owner_id.starts_with("own_") || owner_id.len() > 64 || !owner_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("The invite's owner id is invalid");
    }
    let code = normalize_pairing_code(&get("code").context("The invite has no code (code)")?);
    if code.len() != 10 || !code.chars().all(|c| crypto::PAIRING_ALPHABET.contains(c)) {
        bail!("The invite code is invalid (it looks like ABCDE-FGHJK)");
    }
    Ok(Invite { relay_url, owner_id, code })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestState {
    /// the request is sent; the owner has not answered
    Pending,
    Active,
}

/// What the guest keeps about one owner. No token and no key: those are in the secret store.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GuestRecord {
    pub owner_id: String,
    pub relay_url: String,
    #[serde(default)]
    pub owner_name: String,
    pub guest_name: String,
    pub public_key: String,
    pub fingerprint: String,
    pub request_id: String,
    pub state: GuestState,
    #[serde(default)]
    pub provider_id: String,
    #[serde(default)]
    pub grant_id: String,
    #[serde(default)]
    pub require_signature: bool,
    pub started_at: u64,
}

pub fn seed_secret_id(owner_id: &str) -> String {
    format!("share-seed-{owner_id}")
}

impl GuestRecord {
    fn save(&self, share: &SharePaths) -> Result<()> {
        write_private_json(&share.guest_file(&self.owner_id), self)
    }

    fn client(&self, store: &SecretStore) -> Result<GuestClient> {
        let seed = store.value(&seed_secret_id(&self.owner_id)).context("The guest key is not in the key store")?;
        let key = KeyPair::from_seed_b64(&seed).context("The guest key is corrupt")?;
        Ok(GuestClient::with_key(&self.guest_name, key))
    }

    fn http(&self, s: &ShareSettings) -> RelayHttp {
        RelayHttp::new(&self.relay_url, Duration::from_secs(s.connect_timeout_secs), Duration::from_secs(s.http_timeout_secs))
    }
}

/// Every owner this device has joined or is waiting on.
pub fn records(share: &SharePaths) -> Vec<GuestRecord> {
    let Ok(rd) = std::fs::read_dir(share.guests_dir()) else { return vec![] };
    let mut v: Vec<GuestRecord> =
        rd.flatten().filter_map(|e| std::fs::read_to_string(e.path()).ok()).filter_map(|t| serde_json::from_str(&t).ok()).collect();
    v.sort_by(|a, b| a.started_at.cmp(&b.started_at).then_with(|| a.owner_id.cmp(&b.owner_id)));
    v
}

/// `shared-<owner name>`; a second owner with the same name gets the tail of its id.
pub fn provider_id_for(owner_name: &str, owner_id: &str, taken: &[GuestRecord]) -> String {
    let slug: String = crate::secrets::slug(owner_name).chars().take(24).collect();
    let slug = slug.trim_matches('-');
    let base = format!("{SHARED_PROVIDER_PREFIX}{}", if slug.is_empty() { "owner" } else { slug });
    if taken.iter().any(|r| r.provider_id == base && r.owner_id != owner_id) {
        let tail: String = owner_id.chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
        return format!("{base}-{tail}");
    }
    base
}

pub struct JoinOptions {
    pub note: String,
    pub intended_use: String,
    pub guest_name: Option<String>,
}

#[derive(Clone, Debug)]
pub enum JoinProgress {
    /// the request was sent; waiting for the owner
    Sent { request_id: String, resumed: bool },
}

/// The result of looking at a request once.
#[derive(Debug)]
pub enum Poll {
    Pending,
    /// approved; the token is stored and the provider is added
    Joined(Box<Joined>),
    /// the owner (or time, or the guest) ended the request
    Ended(RequestStatus),
    /// approved, but the token was not handed to this device (it is shown only once)
    TokenLost,
}

#[derive(Debug)]
pub struct Joined {
    pub provider_id: String,
    pub owner_name: String,
    pub grant: GrantView,
    pub models: Vec<String>,
}

/// Sends the access request (or resumes waiting for one already sent) and waits for the answer.
pub async fn join(paths: &Paths, invite_text: &str, opts: &JoinOptions, mut progress: impl FnMut(JoinProgress)) -> Result<Poll> {
    let invite = parse_invite(invite_text)?;
    let settings = ShareSettings::load(paths);
    let share = SharePaths::new(paths, &settings);
    let mut record = match read_json::<GuestRecord>(&share.guest_file(&invite.owner_id))? {
        Some(r) if r.state == GuestState::Active => {
            bail!("You already joined this owner ({}). See ainum share status", r.provider_id)
        }
        Some(r) if !r.request_id.is_empty() => {
            progress(JoinProgress::Sent { request_id: r.request_id.clone(), resumed: true });
            r
        }
        _ => {
            let r = send_request(paths, &settings, &share, &invite, opts).await?;
            progress(JoinProgress::Sent { request_id: r.request_id.clone(), resumed: false });
            r
        }
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(settings.guest_poll_timeout_secs);
    loop {
        match check_once(paths, &settings, &share, &mut record).await {
            Ok(Poll::Pending) => {}
            Ok(done) => return Ok(done),
            // a flaky network must not lose a request that is waiting; try again until the deadline
            Err(e) if e.downcast_ref::<RelayError>().is_some_and(RelayError::is_network) => {}
            Err(e) => return Err(e),
        }
        if tokio::time::Instant::now() >= deadline {
            bail!("Timed out waiting for a reply. The request is still there; check later with ainum share status");
        }
        tokio::time::sleep(Duration::from_secs(settings.guest_poll_secs)).await;
    }
}

async fn send_request(
    paths: &Paths,
    settings: &ShareSettings,
    share: &SharePaths,
    invite: &Invite,
    opts: &JoinOptions,
) -> Result<GuestRecord> {
    let name = opts
        .guest_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| Some(settings.guest_name.clone()).filter(|n| !n.is_empty()))
        .unwrap_or_else(default_display_name);
    let name: String = name.trim().chars().take(arce_base::collab::protocol::MAX_GUEST_NAME_CHARS).collect();
    let client = GuestClient::new(&name);
    // the key is stored before the relay hears of it
    let mut store = SecretStore::load(paths.secrets_file());
    let seed_id = seed_secret_id(&invite.owner_id);
    store.items.insert(seed_id.clone(), StoredSecret { value: client.key().seed(), hosts: vec![] });
    store.save()?;
    let http = RelayHttp::new(
        &invite.relay_url,
        Duration::from_secs(settings.connect_timeout_secs),
        Duration::from_secs(settings.http_timeout_secs),
    );
    let note: String = opts.note.chars().take(arce_base::collab::protocol::MAX_NOTE_CHARS).collect();
    let used: String = opts.intended_use.chars().take(arce_base::collab::protocol::MAX_INTENDED_USE_CHARS).collect();
    let req = client.access_request(&invite.owner_id, &invite.code, &note, &used, None);
    let created: Result<arce_base::collab::protocol::AccessRequestCreated, RelayError> = http.send_typed(&req).await;
    let created = match created {
        Ok(c) => c,
        Err(e) => {
            store.items.remove(&seed_id);
            let _ = store.save();
            return Err(e.into());
        }
    };
    let record = GuestRecord {
        owner_id: invite.owner_id.clone(),
        relay_url: invite.relay_url.clone(),
        owner_name: String::new(),
        guest_name: name,
        public_key: client.key().public_key(),
        fingerprint: client.key().fingerprint(),
        request_id: created.request_id,
        state: GuestState::Pending,
        provider_id: String::new(),
        grant_id: String::new(),
        require_signature: false,
        started_at: now_secs(),
    };
    record.save(share)?;
    Ok(record)
}

/// Looks at the request once. On approval the token goes into the secret store FIRST.
pub async fn check_once(paths: &Paths, settings: &ShareSettings, share: &SharePaths, record: &mut GuestRecord) -> Result<Poll> {
    let mut store = SecretStore::load(paths.secrets_file());
    let client = record.client(&store)?;
    let http = record.http(settings);
    let status: GuestRequestStatus = http.send_typed(&client.poll_status(&SystemClock, &record.request_id)).await?;
    match status.status {
        RequestStatus::Pending => Ok(Poll::Pending),
        RequestStatus::Approved => {
            let Some(token) = status.token.clone().filter(|_| status.token_state == TokenState::Issued) else {
                forget(paths, share, record)?;
                return Ok(Poll::TokenLost);
            };
            let Some(grant) = status.grant.clone() else { bail!("The relay's answer has no grant") };
            let taken = records(share);
            let provider_id = provider_id_for(&grant.owner_name, &record.owner_id, &taken);
            // 1. the token, immediately: it is never shown again
            store.items.insert(provider_id.clone(), StoredSecret { value: token.clone(), hosts: vec![] });
            store.save().context("Couldn't save the token. Join again (this token is never shown again)")?;
            // 2. the rest
            let models = models_of(&http, &client, &grant, &token).await;
            install_provider(paths, &provider_id, &grant, &record.relay_url, &models)?;
            record.state = GuestState::Active;
            record.owner_name = grant.owner_name.clone();
            record.provider_id = provider_id.clone();
            record.grant_id = grant.grant_id.clone();
            record.require_signature = grant.scope.require_signature;
            record.save(share)?;
            Ok(Poll::Joined(Box::new(Joined { provider_id, owner_name: grant.owner_name.clone(), grant, models })))
        }
        other => {
            forget(paths, share, record)?;
            Ok(Poll::Ended(other))
        }
    }
}

/// The models the grant offers, from `GET /v1/models` (the grant's own list when that fails).
async fn models_of(http: &RelayHttp, client: &GuestClient, grant: &GrantView, token: &str) -> Vec<String> {
    let extra = if grant.scope.require_signature { client.models_headers(&SystemClock, &grant.grant_id) } else { vec![] };
    let listed: Vec<String> = http
        .get_bearer("/v1/models", token, &extra)
        .await
        .ok()
        .and_then(|v| {
            v.get("data")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from)).collect())
        })
        .unwrap_or_default();
    if listed.is_empty() { grant.scope.models.clone() } else { listed }
}

fn install_provider(paths: &Paths, provider_id: &str, grant: &GrantView, relay_url: &str, models: &[String]) -> Result<()> {
    let mut list = crate::cli::user_providers(paths)?;
    list.retain(|p| p.id != provider_id);
    list.push(ProviderConfig {
        id: provider_id.to_string(),
        name: format!("Shared: {}", grant.owner_name),
        base_url: format!("{relay_url}/v1"),
        models: models.iter().map(|m| ModelConfig { id: m.clone(), ..Default::default() }).collect(),
        // a grant without tools would answer a request with `tools` in it with 403: use the text form
        tool_mode: if grant.scope.allow_tools { ToolMode::Auto } else { ToolMode::Text },
        supports_tools: grant.scope.allow_tools,
        ..Default::default()
    });
    crate::cli::save_providers(paths, &list)
}

/// Removes a request that ended: the record and the guest's key.
fn forget(paths: &Paths, share: &SharePaths, record: &GuestRecord) -> Result<()> {
    let _ = std::fs::remove_file(share.guest_file(&record.owner_id));
    let mut store = SecretStore::load(paths.secrets_file());
    if store.items.remove(&seed_secret_id(&record.owner_id)).is_some() {
        store.save()?;
    }
    Ok(())
}

/// One owner as `share status` shows it.
pub struct GuestStatus {
    pub record: GuestRecord,
    /// the grant as the relay sees it now, or why it could not be read
    pub grant: Result<Option<GrantView>, String>,
}

/// Looks at every owner: a waiting request is asked again (and finished if it was approved), an active
/// grant is read from the relay (remaining budget, window end, expiry).
pub async fn status(paths: &Paths) -> Vec<GuestStatus> {
    let settings = ShareSettings::load(paths);
    let share = SharePaths::new(paths, &settings);
    let mut out = vec![];
    for mut record in records(&share) {
        let grant = match record.state {
            GuestState::Pending => match check_once(paths, &settings, &share, &mut record).await {
                Ok(Poll::Joined(j)) => Ok(Some(j.grant)),
                Ok(_) => Ok(None),
                Err(e) => Err(format!("{e:#}")),
            },
            GuestState::Active => grant_of(paths, &settings, &record).await.map(Some).map_err(|e| e.to_string()),
        };
        // a request that ended has no record any more
        let record = read_json::<GuestRecord>(&share.guest_file(&record.owner_id)).ok().flatten().unwrap_or(record);
        out.push(GuestStatus { record, grant });
    }
    out
}

async fn grant_of(paths: &Paths, settings: &ShareSettings, record: &GuestRecord) -> Result<GrantView, RelayError> {
    let store = SecretStore::load(paths.secrets_file());
    let Some(token) = store.value(&record.provider_id) else {
        return Err(RelayError { status: 401, code: "missing_token".into(), message: "no token".into() });
    };
    let extra = match (record.require_signature, record.client(&store)) {
        (true, Ok(c)) => c.endpoint_headers(&SystemClock, &record.grant_id, "GET", "/v1/collab/grant", b""),
        _ => vec![],
    };
    let v = record.http(settings).get_bearer("/v1/collab/grant", &token, &extra).await?;
    serde_json::from_value(v).map_err(|_| RelayError { status: 502, code: "bad_answer".into(), message: "unexpected shape".into() })
}

/// Leaves one owner: asks the relay to cancel a waiting request, then removes the provider, the token,
/// the key and the record. The owner's grant is only the owner's to revoke; this says so.
pub async fn leave(paths: &Paths, which: Option<&str>) -> Result<String> {
    let settings = ShareSettings::load(paths);
    let share = SharePaths::new(paths, &settings);
    let all = records(&share);
    let record = match which.map(str::trim).filter(|w| !w.is_empty()) {
        Some(w) => all
            .iter()
            .find(|r| {
                r.provider_id == w || r.owner_id == w || r.owner_name == w || r.provider_id.strip_prefix(SHARED_PROVIDER_PREFIX) == Some(w)
            })
            .or_else(|| all.iter().find(|r| r.owner_id.starts_with(w) && w.len() >= 6))
            .with_context(|| format!("You haven't joined {w} (ainum share status)"))?,
        None => match all.as_slice() {
            [one] => one,
            [] => bail!("You haven't joined any owner"),
            _ => bail!("You joined more than one owner. Pick one (ainum share status)"),
        },
    }
    .clone();
    let mut store = SecretStore::load(paths.secrets_file());
    if record.state == GuestState::Pending
        && !record.request_id.is_empty()
        && let Ok(c) = record.client(&store)
    {
        // best effort: the relay forgets the request even if it cannot be reached later
        let _ = record.http(&settings).send(&c.cancel_request(&SystemClock, &record.request_id)).await;
    }
    if !record.provider_id.is_empty() {
        let mut list = crate::cli::user_providers(paths)?;
        list.retain(|p| p.id != record.provider_id);
        crate::cli::save_providers(paths, &list)?;
        store.items.remove(&record.provider_id);
    }
    store.items.remove(&seed_secret_id(&record.owner_id));
    store.save()?;
    let _ = std::fs::remove_file(share.guest_file(&record.owner_id));
    let who = if record.owner_name.is_empty() { record.owner_id.clone() } else { record.owner_name.clone() };
    Ok(who)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invites_are_read_strictly() {
        let ok = parse_invite(
            " ainum-collab://invite?relay=https%3A%2F%2Frelay.example.com%2F&owner=own_0123456789abcdef01234567&code=abcde-fghjk\n",
        )
        .unwrap();
        assert_eq!(ok.relay_url, "https://relay.example.com");
        assert_eq!(ok.owner_id, "own_0123456789abcdef01234567");
        assert_eq!(ok.code, "ABCDEFGHJK");
        for bad in [
            "https://relay.example.com",
            "ainum-collab://other?relay=https://r.test&owner=own_a&code=ABCDE-FGHJK",
            "ainum-collab://invite?owner=own_a&code=ABCDE-FGHJK",
            "ainum-collab://invite?relay=https://r.test&code=ABCDE-FGHJK",
            "ainum-collab://invite?relay=https://r.test&owner=own_a",
            "ainum-collab://invite?relay=https://r.test&owner=xxx&code=ABCDE-FGHJK",
            "ainum-collab://invite?relay=https://r.test&owner=own_a&code=ABCDE",
            "ainum-collab://invite?relay=https://r.test&owner=own_a&code=ABCDE-FGHJ0",
            "ainum-collab://invite?relay=ftp://r.test&owner=own_a&code=ABCDE-FGHJK",
            "",
        ] {
            assert!(parse_invite(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn provider_ids_are_valid_ids_and_do_not_collide() {
        let rec = |pid: &str, oid: &str| GuestRecord {
            owner_id: oid.into(),
            relay_url: "https://r.test".into(),
            owner_name: String::new(),
            guest_name: "g".into(),
            public_key: String::new(),
            fingerprint: String::new(),
            request_id: String::new(),
            state: GuestState::Active,
            provider_id: pid.into(),
            grant_id: String::new(),
            require_signature: false,
            started_at: 0,
        };
        let a = provider_id_for("Taro's Mac", "own_aaa111", &[]);
        assert_eq!(a, "shared-taro-s-mac");
        assert!(crate::secrets::valid_id(&a));
        assert_eq!(provider_id_for("たろう", "own_aaa111", &[]), "shared-owner");
        let b = provider_id_for("Taro's Mac", "own_bbb222", &[rec(&a, "own_aaa111")]);
        assert_eq!(b, "shared-taro-s-mac-bbb222");
        assert_eq!(provider_id_for("Taro's Mac", "own_aaa111", &[rec(&a, "own_aaa111")]), a, "the same owner keeps its id");
        assert!(crate::secrets::valid_id(&provider_id_for(&"x".repeat(200), "own_1", &[])));
    }
}
