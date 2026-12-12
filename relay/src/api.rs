//! The collaboration endpoints: owner registration, access requests, decisions, grants.

use std::net::SocketAddr;
use std::sync::Arc;

use arce_base::collab::crypto::{self, HEADER_NONCE, HEADER_OWNER, HEADER_SIGNATURE, HEADER_TIMESTAMP, RequestRef, SigParts};
use arce_base::collab::grant::GrantState;
use arce_base::collab::protocol::*;
use arce_base::collab::scope::{self, DEFAULT_TTL_SECS};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::ApiError;
use crate::state::{GrantRec, Owner, Relay, RequestRec};

pub type App = State<Arc<Relay>>;
pub type Peer = ConnectInfo<SocketAddr>;

/// One incoming request, in the form the signature covers.
pub struct Ctx {
    pub method: Method,
    pub uri: Uri,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub ip: String,
}

impl Ctx {
    pub fn new(app: &Relay, peer: SocketAddr, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Self {
        let ip = app.client_ip(&headers, peer);
        Self { method, uri, headers, body, ip }
    }

    pub fn target(&self) -> String {
        self.uri.path_and_query().map_or_else(|| self.uri.path().to_string(), |p| p.as_str().to_string())
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    pub fn sig_parts(&self) -> Option<SigParts> {
        Some(SigParts {
            timestamp: self.header(HEADER_TIMESTAMP)?.trim().parse().ok()?,
            nonce: self.header(HEADER_NONCE)?.trim().to_string(),
            signature: self.header(HEADER_SIGNATURE)?.trim().to_string(),
        })
    }

    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ApiError> {
        serde_json::from_slice(&self.body)
            .map_err(|_| ApiError::bad_request("invalid_body", "the request body is not valid JSON of the expected shape"))
    }

    /// Verifies the signature headers against `public_key` for `subject`.
    pub fn verify(&self, app: &Relay, public_key: &str, subject: &str) -> Result<(), ApiError> {
        let parts = self.sig_parts().ok_or_else(|| ApiError::unauthorized("signature_required", "this endpoint needs a signed request"))?;
        let target = self.target();
        let req = RequestRef { subject, method: self.method.as_str(), target: &target, body: &self.body };
        let now = app.now();
        app.replay()
            .verify(now, public_key, &req, &parts)
            .map_err(|e| ApiError::unauthorized(e.code(), "the request signature was not accepted"))
    }
}

pub fn reply<T: Serialize>(status: u16, v: &T) -> Response {
    (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), axum::Json(v)).into_response()
}

/// Authenticates an owner call: `X-Ainum-Owner` plus a signature with the owner's key.
pub fn owner_auth(app: &Relay, ctx: &Ctx) -> Result<Owner, ApiError> {
    app.ip_check_failures(&ctx.ip)?;
    let result = (|| {
        let id = ctx.header(HEADER_OWNER).ok_or_else(|| ApiError::unauthorized("owner_missing", "X-Ainum-Owner is missing"))?;
        let owner = app.st().owners.get(id).cloned().ok_or_else(|| ApiError::unauthorized("unknown_owner", "unknown owner"))?;
        ctx.verify(app, &owner.public_key, &format!("owner:{}", owner.owner_id))?;
        Ok(owner)
    })();
    if result.is_err() {
        app.ip_record_failure(&ctx.ip);
    }
    result
}

fn clip(text: &str, max: usize) -> Result<String, ApiError> {
    let t = text.trim();
    if t.chars().count() > max || t.chars().any(char::is_control) {
        return Err(ApiError::bad_request("field_invalid", "a text field is too long or contains control characters"));
    }
    Ok(t.to_string())
}

fn scope_error(e: scope::ScopeError) -> ApiError {
    ApiError::new(422, "scope_invalid", &format!("scope rejected: {}", e.code()))
}

// ---- health ----

pub async fn health(State(app): App) -> Response {
    reply(200, &serde_json::json!({"ok": true, "protocol": PROTOCOL_VERSION, "public_url": app.cfg.public_url}))
}

// ---- owner registration and profile ----

pub async fn register_owner(
    State(app): App,
    ConnectInfo(peer): Peer,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    app.ip_hit(&ctx.ip)?;
    if let Some(code) = &app.cfg.registration_code {
        let given = ctx.header("X-Ainum-Registration").unwrap_or("");
        if !crypto::constant_time_eq(given.as_bytes(), code.as_bytes()) {
            app.ip_record_failure(&ctx.ip);
            return Err(ApiError::new(403, "registration_code_invalid", "this relay needs a registration code"));
        }
    }
    let req: RegisterOwnerRequest = ctx.json()?;
    let name = clip(&req.display_name, MAX_OWNER_NAME_CHARS)?;
    if name.is_empty() {
        return Err(ApiError::bad_request("field_invalid", "display_name is empty"));
    }
    if crypto::parse_public_key(&req.public_key).is_none() {
        return Err(ApiError::bad_request("bad_public_key", "public_key is not a valid Ed25519 key"));
    }
    ctx.verify(&app, &req.public_key, &format!("register:{}", req.public_key))?;
    let owner_id = crypto::new_id("own_");
    let code = crypto::new_pairing_code();
    {
        let mut st = app.st();
        if st.owners.len() >= app.cfg.max_owners {
            return Err(ApiError::new(403, "owners_full", "this relay accepts no more owners"));
        }
        if st.owners.values().any(|o| o.public_key == req.public_key) {
            return Err(ApiError::new(409, "already_registered", "this key is already registered"));
        }
        st.owners.insert(
            owner_id.clone(),
            Owner {
                owner_id: owner_id.clone(),
                display_name: name,
                public_key: req.public_key,
                pairing_hash: crypto::pairing_code_hash(&owner_id, &code),
                created_at: app.now(),
                blocked_keys: vec![],
            },
        );
    }
    app.log(&format!("owner registered id={owner_id}"));
    Ok(reply(201, &RegisterOwnerResponse { owner_id, pairing_code: code, protocol: PROTOCOL_VERSION }))
}

pub async fn rotate_pairing_code(
    State(app): App,
    ConnectInfo(peer): Peer,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let owner = owner_auth(&app, &ctx)?;
    let code = crypto::new_pairing_code();
    if let Some(o) = app.st().owners.get_mut(&owner.owner_id) {
        o.pairing_hash = crypto::pairing_code_hash(&owner.owner_id, &code);
    }
    Ok(reply(200, &PairingCodeResponse { pairing_code: code }))
}

pub async fn deregister_owner(
    State(app): App,
    ConnectInfo(peer): Peer,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let owner = owner_auth(&app, &ctx)?;
    let now = app.now();
    let mut st = app.st();
    for g in st.grants.values_mut().filter(|g| g.runtime.grant.owner_id == owner.owner_id) {
        g.runtime.grant.revoked_at.get_or_insert(now);
    }
    let ids: Vec<String> =
        st.grants.values().filter(|g| g.runtime.grant.owner_id == owner.owner_id).map(|g| g.runtime.grant.grant_id.clone()).collect();
    for id in ids {
        Relay::enforce_grant_locked(&st, &id, now);
    }
    for r in st.requests.values_mut().filter(|r| r.owner_id == owner.owner_id && r.status == RequestStatus::Pending) {
        r.status = RequestStatus::Cancelled;
    }
    st.owners.remove(&owner.owner_id);
    if let Some(c) = st.conns.remove(&owner.owner_id) {
        c.close.cancel();
    }
    drop(st);
    app.log(&format!("owner removed id={}", owner.owner_id));
    Ok(reply(200, &serde_json::json!({"ok": true})))
}

// ---- guest: access requests ----

pub async fn create_request(
    State(app): App,
    ConnectInfo(peer): Peer,
    Path(owner_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    app.ip_hit(&ctx.ip)?;
    let req: AccessRequestCreate = ctx.json()?;
    let guest_name = clip(&req.guest_name, MAX_GUEST_NAME_CHARS)?;
    if guest_name.is_empty() {
        return Err(ApiError::bad_request("field_invalid", "guest_name is empty"));
    }
    let note = clip(&req.note, MAX_NOTE_CHARS)?;
    let intended_use = clip(&req.intended_use, MAX_INTENDED_USE_CHARS)?;
    let fingerprint = crypto::fingerprint(&req.guest_public_key)
        .ok_or_else(|| ApiError::bad_request("bad_public_key", "guest_public_key is not a valid Ed25519 key"))?;
    if let Some(s) = &req.requested {
        scope::validate(s, app.cfg.limits.min_ttl_secs, &app.cfg.limits).map_err(scope_error)?;
    }
    let now = app.now();
    let invalid = || ApiError::new(403, "invalid_invite", "unknown owner or wrong pairing code");
    let mut st = app.st();
    let Some(owner) = st.owners.get(&owner_id).cloned() else {
        drop(st);
        app.ip_record_failure(&ctx.ip);
        return Err(invalid());
    };
    let failures = st.pairing_failures.entry(owner_id.clone()).or_default();
    while failures.front().is_some_and(|t| t + 60 <= now) {
        failures.pop_front();
    }
    if failures.len() >= app.cfg.pairing_failures_per_minute as usize {
        return Err(ApiError::new(429, "pairing_rate_limited", "too many wrong pairing codes for this owner; wait a minute"));
    }
    if !crypto::constant_time_eq(crypto::pairing_code_hash(&owner_id, &req.pairing_code).as_bytes(), owner.pairing_hash.as_bytes()) {
        failures.push_back(now);
        drop(st);
        app.ip_record_failure(&ctx.ip);
        return Err(invalid());
    }
    let blocked = owner.blocked_keys.contains(&req.guest_public_key);
    let mut inbox = 0;
    for r in st.requests.values().filter(|r| r.owner_id == owner_id && r.status == RequestStatus::Pending && now < r.expires_at) {
        inbox += 1;
        if r.guest_public_key == req.guest_public_key {
            return Err(ApiError::new(409, "already_pending", "this key already has a pending request"));
        }
    }
    if !blocked && inbox >= app.cfg.max_pending_per_owner {
        return Err(ApiError::new(429, "owner_inbox_full", "the owner has too many open requests"));
    }
    let rec = RequestRec {
        request_id: crypto::new_id("req_"),
        owner_id: owner_id.clone(),
        status: if blocked { RequestStatus::Denied } else { RequestStatus::Pending },
        created_at: now,
        expires_at: now.saturating_add(app.cfg.pending_request_ttl_secs),
        guest_name,
        guest_public_key: req.guest_public_key,
        guest_fingerprint: fingerprint,
        note,
        intended_use,
        requested: req.requested,
        grant_id: None,
        token_delivered: false,
    };
    let created = AccessRequestCreated { request_id: rec.request_id.clone(), status: rec.status, expires_at: rec.expires_at };
    if !blocked && let Some(conn) = st.conns.get(&owner_id) {
        let frame = serde_json::to_string(&RelayFrame::RequestPending { request: rec.view() }).expect("serializable");
        let _ = conn.tx.try_send(frame);
    }
    st.requests.insert(rec.request_id.clone(), rec);
    drop(st);
    app.log(&format!("access request created id={} owner={owner_id} blocked={blocked}", created.request_id));
    Ok(reply(202, &created))
}

/// Looks up a request for the guest that holds its key.
fn guest_request(app: &Relay, ctx: &Ctx, id: &str) -> Result<RequestRec, ApiError> {
    app.ip_check_failures(&ctx.ip)?;
    let r = (|| {
        let rec = app.st().requests.get(id).cloned().ok_or_else(|| ApiError::not_found("unknown_request", "unknown request"))?;
        ctx.verify(app, &rec.guest_public_key, &format!("request:{id}"))?;
        Ok(rec)
    })();
    if r.is_err() {
        app.ip_record_failure(&ctx.ip);
    }
    r
}

pub async fn poll_request(
    State(app): App,
    ConnectInfo(peer): Peer,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    guest_request(&app, &ctx, &id)?;
    let now = app.now();
    let mut st = app.st();
    let Some(rec) = st.requests.get_mut(&id) else { return Err(ApiError::not_found("unknown_request", "unknown request")) };
    if rec.status == RequestStatus::Pending && now >= rec.expires_at {
        rec.status = RequestStatus::Expired;
    }
    let status = rec.status;
    let grant_id = rec.grant_id.clone();
    let delivered = rec.token_delivered;
    let mut token = None;
    let mut token_state = TokenState::NotIssued;
    if status == RequestStatus::Approved {
        if delivered {
            token_state = TokenState::AlreadyDelivered;
        } else if let Some(t) = st.pending_tokens.remove(&id) {
            token = Some(t);
            token_state = TokenState::Issued;
            if let Some(r) = st.requests.get_mut(&id) {
                r.token_delivered = true;
            }
        } else {
            token_state = TokenState::Lost;
        }
    }
    let grant = grant_id.and_then(|g| st.grants.get(&g).map(|g| g.view(now)));
    drop(st);
    Ok(reply(200, &GuestRequestStatus { request_id: id, status, grant, token, token_state }))
}

pub async fn cancel_request(
    State(app): App,
    ConnectInfo(peer): Peer,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let rec = guest_request(&app, &ctx, &id)?;
    let mut st = app.st();
    let Some(r) = st.requests.get_mut(&id) else { return Err(ApiError::not_found("unknown_request", "unknown request")) };
    if r.status != RequestStatus::Pending {
        return Err(ApiError::new(409, "request_not_pending", "the request is no longer pending"));
    }
    r.status = RequestStatus::Cancelled;
    if let Some(conn) = st.conns.get(&rec.owner_id) {
        let frame = serde_json::to_string(&RelayFrame::RequestUpdated { request_id: id.clone(), status: RequestStatus::Cancelled })
            .expect("serializable");
        let _ = conn.tx.try_send(frame);
    }
    Ok(reply(200, &serde_json::json!({"request_id": id, "status": "cancelled"})))
}

// ---- owner: inbox and decisions ----

pub async fn list_requests(
    State(app): App,
    ConnectInfo(peer): Peer,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let owner = owner_auth(&app, &ctx)?;
    Ok(reply(200, &AccessRequestList { requests: pending_requests(&app, &owner.owner_id) }))
}

pub fn pending_requests(app: &Relay, owner_id: &str) -> Vec<AccessRequestView> {
    let now = app.now();
    let st = app.st();
    let mut v: Vec<&RequestRec> =
        st.requests.values().filter(|r| r.owner_id == owner_id && r.status == RequestStatus::Pending && now < r.expires_at).collect();
    v.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.request_id.cmp(&b.request_id)));
    v.into_iter().map(RequestRec::view).collect()
}

pub async fn decide(
    State(app): App,
    ConnectInfo(peer): Peer,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let owner = owner_auth(&app, &ctx)?;
    let dec: Decision = ctx.json()?;
    let now = app.now();
    let mut st = app.st();
    let mut rec = st
        .requests
        .get(&id)
        .filter(|r| r.owner_id == owner.owner_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("unknown_request", "unknown request"))?;
    if rec.status == RequestStatus::Pending && now >= rec.expires_at {
        rec.status = RequestStatus::Expired;
    }
    if rec.status != RequestStatus::Pending {
        st.requests.insert(id.clone(), rec.clone());
        return Err(ApiError::new(409, "request_not_pending", "the request is no longer pending"));
    }
    match dec.decision {
        DecisionKind::Deny | DecisionKind::Block => {
            rec.status = RequestStatus::Denied;
            if dec.decision == DecisionKind::Block
                && let Some(o) = st.owners.get_mut(&owner.owner_id)
                && !o.blocked_keys.contains(&rec.guest_public_key)
            {
                o.blocked_keys.push(rec.guest_public_key.clone());
            }
            st.requests.insert(id.clone(), rec);
            drop(st);
            app.log(&format!("request {id} {:?}", dec.decision));
            Ok(reply(200, &serde_json::json!({"request_id": id, "status": "denied"})))
        }
        DecisionKind::Approve => {
            let scope = dec.scope.ok_or_else(|| ApiError::bad_request("scope_missing", "approve needs a scope"))?;
            let ttl = dec.ttl_secs.unwrap_or(DEFAULT_TTL_SECS);
            scope::validate(&scope, ttl, &app.cfg.limits).map_err(scope_error)?;
            let live = st
                .grants
                .values()
                .filter(|g| g.runtime.grant.owner_id == owner.owner_id && g.runtime.grant.state(now) == GrantState::Active)
                .count();
            if live >= app.cfg.max_grants_per_owner {
                return Err(ApiError::new(409, "too_many_grants", "the owner has too many active grants"));
            }
            let token = crypto::new_token();
            let grant = app.new_grant(&mut st, &owner, &rec, scope, ttl, &token);
            rec.status = RequestStatus::Approved;
            rec.grant_id = Some(grant.grant_id.clone());
            st.requests.insert(id.clone(), rec);
            st.pending_tokens.insert(id.clone(), token);
            let view = st.grants.get(&grant.grant_id).map(|g| g.view(now)).expect("just inserted");
            drop(st);
            app.log(&format!("request {id} approved grant={} owner={}", grant.grant_id, owner.owner_id));
            Ok(reply(200, &view))
        }
    }
}

// ---- owner: grants ----

pub async fn list_grants(
    State(app): App,
    ConnectInfo(peer): Peer,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let owner = owner_auth(&app, &ctx)?;
    let now = app.now();
    let st = app.st();
    let mut grants: Vec<&GrantRec> = st.grants.values().filter(|g| g.runtime.grant.owner_id == owner.owner_id).collect();
    grants.sort_by(|a, b| {
        a.runtime.grant.created_at.cmp(&b.runtime.grant.created_at).then_with(|| a.runtime.grant.grant_id.cmp(&b.runtime.grant.grant_id))
    });
    Ok(reply(200, &GrantList { grants: grants.into_iter().map(|g| g.view(now)).collect() }))
}

pub async fn update_grant(
    State(app): App,
    ConnectInfo(peer): Peer,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let owner = owner_auth(&app, &ctx)?;
    let upd: GrantUpdate = ctx.json()?;
    let now = app.now();
    let mut st = app.st();
    let g = st
        .grants
        .get_mut(&id)
        .filter(|g| g.runtime.grant.owner_id == owner.owner_id)
        .ok_or_else(|| ApiError::not_found("unknown_grant", "unknown grant"))?;
    if matches!(g.runtime.grant.state(now), GrantState::Revoked | GrantState::Expired) {
        return Err(ApiError::new(409, "grant_final", "the grant has ended"));
    }
    let limits = &app.cfg.limits;
    let new_scope = upd.scope.clone().unwrap_or_else(|| g.runtime.grant.scope.clone());
    let remaining = g.runtime.grant.expires_at.saturating_sub(now).clamp(limits.min_ttl_secs, limits.max_ttl_secs);
    scope::validate(&new_scope, upd.ttl_secs.unwrap_or(remaining), limits).map_err(scope_error)?;
    g.runtime.grant.scope = new_scope;
    if let Some(t) = upd.ttl_secs {
        g.runtime.grant.expires_at = now.saturating_add(t);
    }
    if let Some(p) = upd.paused {
        g.runtime.grant.paused = p;
    }
    let view = g.view(now);
    // pausing (or an expiry set to the past by a short ttl) cuts the answers that are running for the grant
    Relay::enforce_grant_locked(&st, &id, now);
    drop(st);
    app.log(&format!("grant {id} updated"));
    Ok(reply(200, &view))
}

pub async fn revoke_grant(
    State(app): App,
    ConnectInfo(peer): Peer,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let owner = owner_auth(&app, &ctx)?;
    let now = app.now();
    let mut st = app.st();
    let g = st
        .grants
        .get_mut(&id)
        .filter(|g| g.runtime.grant.owner_id == owner.owner_id)
        .ok_or_else(|| ApiError::not_found("unknown_grant", "unknown grant"))?;
    g.runtime.grant.revoked_at.get_or_insert(now);
    let view = g.view(now);
    Relay::enforce_grant_locked(&st, &id, now);
    drop(st);
    app.log(&format!("grant {id} revoked"));
    Ok(reply(200, &view))
}

pub async fn grant_usage(
    State(app): App,
    ConnectInfo(peer): Peer,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let owner = owner_auth(&app, &ctx)?;
    let limit = ctx
        .uri
        .query()
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("limit=")))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(100)
        .min(app.cfg.max_usage_log_entries);
    let st = app.st();
    let g = st
        .grants
        .get(&id)
        .filter(|g| g.runtime.grant.owner_id == owner.owner_id)
        .ok_or_else(|| ApiError::not_found("unknown_grant", "unknown grant"))?;
    let entries: Vec<UsageEntry> = g.usage_log.iter().rev().take(limit).cloned().collect();
    Ok(reply(200, &UsageList { entries }))
}
