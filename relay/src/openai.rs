//! The guest-facing OpenAI-compatible endpoints: `POST /v1/chat/completions`, `GET /v1/models`, and the
//! grant introspection `GET /v1/collab/grant`.

use std::sync::Arc;
use std::time::Duration;

use arce_base::collab::chat::{UsageTracker, estimated_cost, is_stream_stop_code, parse_chat_request, sse_complete_prefix, sse_error_tail};
use arce_base::collab::crypto::{self, token_hash};
use arce_base::collab::grant::UseRequest;
use arce_base::collab::meter::{Ticket, UseError};
use arce_base::collab::protocol::{JobFrame, PATH_CHAT, RelayFrame, Usage, UsageEntry};
use arce_base::collab::scope::ROUTE_CHAT;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::Response;
use base64::Engine;
use serde_json::json;
use tokio::sync::{mpsc, watch};

use crate::api::{App, Ctx, Peer, reply};
use crate::error::ApiError;
use crate::state::{JobEvent, JobSlot, Relay};

/// Finds the grant of a bearer token and, when the grant requires it, checks the request signature.
fn guest_auth(app: &Relay, ctx: &Ctx) -> Result<String, ApiError> {
    app.ip_check_failures(&ctx.ip)?;
    let result = (|| {
        let token = ctx
            .header("authorization")
            .and_then(|v| v.get(..7).filter(|p| p.eq_ignore_ascii_case("bearer ")).map(|_| v[7..].trim()))
            .filter(|t| !t.is_empty())
            .ok_or_else(|| ApiError::unauthorized("missing_token", "send the grant token as 'Authorization: Bearer <token>'"))?;
        let hash = token_hash(token);
        let (grant_id, require, key) = {
            let st = app.st();
            let id = st.token_index.get(&hash).ok_or_else(|| ApiError::unauthorized("invalid_token", "this token is not valid"))?;
            let g = st.grants.get(id).ok_or_else(|| ApiError::unauthorized("invalid_token", "this token is not valid"))?;
            (id.clone(), g.runtime.grant.scope.require_signature, g.runtime.grant.guest_public_key.clone())
        };
        if require {
            ctx.verify(app, &key, &format!("grant:{grant_id}"))?;
        }
        Ok(grant_id)
    })();
    if result.is_err() {
        app.ip_record_failure(&ctx.ip);
    }
    result
}

pub async fn models(
    State(app): App,
    ConnectInfo(peer): Peer,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let grant_id = guest_auth(&app, &ctx)?;
    let now = app.now();
    let st = app.st();
    let g = st.grants.get(&grant_id).ok_or_else(|| ApiError::unauthorized("invalid_token", "this token is not valid"))?;
    if let Some(e) = g.runtime.grant.state_error(now) {
        return Err(e.into());
    }
    let data: Vec<_> = g
        .runtime
        .grant
        .scope
        .models
        .iter()
        .map(|m| json!({"id": m, "object": "model", "created": g.runtime.grant.created_at, "owned_by": g.owner_name}))
        .collect();
    Ok(reply(200, &json!({"object": "list", "data": data})))
}

pub async fn grant_info(
    State(app): App,
    ConnectInfo(peer): Peer,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let grant_id = guest_auth(&app, &ctx)?;
    let now = app.now();
    let view = app
        .st()
        .grants
        .get(&grant_id)
        .map(|g| g.view(now))
        .ok_or_else(|| ApiError::unauthorized("invalid_token", "this token is not valid"))?;
    Ok(reply(200, &view))
}

/// Everything that must be undone or booked when a job ends, however it ends.
struct JobGuard {
    app: Arc<Relay>,
    job_id: String,
    grant_id: String,
    ticket: Ticket,
    model: String,
    prompt_bytes: usize,
    tracker: Option<UsageTracker>,
    got_head: bool,
    status: u16,
    done: bool,
}

impl JobGuard {
    /// Books the job: with `Some(usage)` the tokens are charged, with `None` the reservation is only released.
    fn settle(&mut self, usage: Option<Usage>, status: u16) {
        if self.done {
            return;
        }
        self.done = true;
        let now = self.app.now();
        let mut st = self.app.st();
        st.jobs.remove(&self.job_id);
        if let Some(g) = st.grants.get_mut(&self.grant_id) {
            match &usage {
                Some(u) => g.runtime.finish(now, self.ticket, u.total()),
                None => g.runtime.abort(self.ticket),
            }
            let u = usage.unwrap_or_default();
            g.usage_log.push_back(UsageEntry {
                time: now,
                model: self.model.clone(),
                prompt_tokens: u.prompt_tokens,
                completion_tokens: u.completion_tokens,
                status,
            });
            while g.usage_log.len() > self.app.cfg.max_usage_log_entries {
                g.usage_log.pop_front();
            }
        }
    }

    fn feed(&mut self, chunk: &[u8]) {
        if let Some(t) = &mut self.tracker {
            t.feed(chunk);
        }
    }

    /// The job stops without the owner's final word: charge what was seen, tell the owner to stop.
    fn abandon(&mut self, status: u16) {
        if self.done {
            return;
        }
        self.cancel_at_owner();
        let usage = if self.got_head { self.tracker.take().map(|t| t.finish(self.prompt_bytes)) } else { None };
        self.settle(usage, status);
    }

    fn cancel_at_owner(&self) {
        let st = self.app.st();
        if let Some(slot) = st.jobs.get(&self.job_id)
            && let Some(conn) = st.conns.get(&slot.owner_id)
        {
            let frame = serde_json::to_string(&RelayFrame::JobCancel { job_id: self.job_id.clone() }).expect("serializable");
            let _ = conn.tx.try_send(frame);
        }
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        let status = if self.got_head { self.status } else { 499 };
        self.abandon(status);
    }
}

/// How often a running stream makes the relay look at its grant (expiry is time, and no call announces it).
const GRANT_WATCH: Duration = Duration::from_millis(500);
/// The most that is held back while waiting for the end of one SSE event.
const MAX_PENDING_EVENT: usize = 1 << 20;

/// Resolves when the grant of the job ended. Never resolves if the job's slot is gone.
async fn stopped(rx: &mut watch::Receiver<Option<UseError>>) -> UseError {
    loop {
        if let Some(e) = *rx.borrow_and_update() {
            return e;
        }
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

enum Step {
    /// Bytes for the guest, more may follow.
    Data(Bytes),
    /// Final bytes for the guest, then the answer ends in an orderly way.
    Last(Bytes),
    /// The answer is complete.
    End,
    /// The answer is broken: the connection is aborted so that it cannot look complete.
    Abort,
}

/// The guest-facing body of a running job.
struct GuestStream {
    rx: mpsc::Receiver<JobEvent>,
    stop: watch::Receiver<Option<UseError>>,
    guard: JobGuard,
    grant_id: String,
    idle: Duration,
    sse: bool,
    /// Bytes of an SSE event that is not complete yet. They are only sent when the event is finished, so that
    /// a cut never leaves half an event in front of the closing error event.
    pending: Vec<u8>,
    tick: tokio::time::Interval,
    app: Arc<Relay>,
}

impl GuestStream {
    /// The owner ended the answer for a reason of its own (D21): charge what was seen, tell the owner agent to
    /// stop, and end the guest's answer with an error event when it is a stream (otherwise abort).
    fn cut(&mut self, status: u16, code: &str, message: &str) -> Step {
        self.pending.clear();
        self.guard.abandon(status);
        if self.sse {
            let message: String = crypto::redact_tokens(message).chars().filter(|c| !c.is_control()).take(200).collect();
            Step::Last(Bytes::from(sse_error_tail(code, &message)))
        } else {
            Step::Abort
        }
    }

    async fn step(&mut self) -> Step {
        let mut deadline = tokio::time::Instant::now() + self.idle;
        loop {
            tokio::select! {
                biased;
                why = stopped(&mut self.stop) => return self.cut(why.http_status(), why.code(), why.message()),
                _ = self.tick.tick() => self.app.enforce_grant(&self.grant_id),
                _ = tokio::time::sleep_until(deadline) => {
                    self.guard.abandon(502);
                    return Step::Abort;
                }
                ev = self.rx.recv() => match ev {
                    Some(JobEvent::Chunk(b)) => {
                        self.guard.feed(&b);
                        if !self.sse {
                            return Step::Data(Bytes::from(b));
                        }
                        self.pending.extend_from_slice(&b);
                        let n = if self.pending.len() > MAX_PENDING_EVENT { self.pending.len() } else { sse_complete_prefix(&self.pending) };
                        if n > 0 {
                            return Step::Data(Bytes::from(self.pending.drain(..n).collect::<Vec<u8>>()));
                        }
                        deadline = tokio::time::Instant::now() + self.idle;
                    }
                    Some(JobEvent::End(usage)) => {
                        let status = self.guard.status;
                        self.guard.settle(Some(usage), status);
                        let rest = std::mem::take(&mut self.pending);
                        return if rest.is_empty() { Step::End } else { Step::Last(Bytes::from(rest)) };
                    }
                    Some(JobEvent::Error { status, code, message }) if self.sse && is_stream_stop_code(&code) => {
                        return self.cut(status, &code, &message);
                    }
                    _ => {
                        self.guard.abandon(502);
                        return Step::Abort;
                    }
                },
            }
        }
    }
}

fn owner_error(status: u16, code: &str, message: &str) -> ApiError {
    let status = if (400..600).contains(&status) { status } else { 502 };
    let message: String = crypto::redact_tokens(message).chars().filter(|c| !c.is_control()).take(200).collect();
    ApiError::new(status, code, &message)
}

pub async fn chat(
    State(app): App,
    ConnectInfo(peer): Peer,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ctx = Ctx::new(&app, peer, method, uri, headers, body);
    let grant_id = guest_auth(&app, &ctx)?;
    let info =
        parse_chat_request(&ctx.body).map_err(|e| ApiError::bad_request(e.code(), "the request body is not a valid chat request"))?;
    let req = UseRequest {
        model: &info.model,
        route: ROUTE_CHAT,
        uses_tools: info.uses_tools,
        estimated_tokens: estimated_cost(ctx.body.len(), &info, app.cfg.assumed_max_tokens),
    };
    let now = app.now();
    let (job_id, mut rx, conn_tx, mut guard, mut stop_rx) = {
        let mut st = app.st();
        let rt = &st.grants.get(&grant_id).ok_or_else(|| ApiError::unauthorized("invalid_token", "this token is not valid"))?.runtime;
        rt.check(now, &req)?;
        let owner_id = rt.grant.owner_id.clone();
        let conn_tx = st
            .conns
            .get(&owner_id)
            .map(|c| c.tx.clone())
            .ok_or_else(|| ApiError::new(503, "owner_unavailable", "the owner is not online"))?;
        let ticket = st.grants.get_mut(&grant_id).expect("checked above").runtime.admit(now, &req)?;
        let job_id = crypto::new_id("job_");
        let (tx, rx) = mpsc::channel::<JobEvent>(256);
        let (stop, stop_rx) = watch::channel(None);
        st.jobs.insert(job_id.clone(), JobSlot { owner_id, grant_id: grant_id.clone(), tx, stop });
        let guard = JobGuard {
            app: Arc::clone(&app),
            job_id: job_id.clone(),
            grant_id: grant_id.clone(),
            ticket,
            model: info.model.clone(),
            prompt_bytes: ctx.body.len(),
            tracker: Some(UsageTracker::new(info.stream)),
            got_head: false,
            status: 0,
            done: false,
        };
        (job_id, rx, conn_tx, guard, stop_rx)
    };
    let frame = RelayFrame::Job(JobFrame {
        job_id: job_id.clone(),
        grant_id,
        method: "POST".into(),
        path: PATH_CHAT.into(),
        body_b64: base64::engine::general_purpose::STANDARD.encode(&ctx.body),
        sig: ctx.sig_parts(),
    });
    if conn_tx.try_send(serde_json::to_string(&frame).expect("serializable")).is_err() {
        guard.settle(None, 503);
        return Err(ApiError::new(503, "owner_unavailable", "the owner is not reachable right now"));
    }
    let first = tokio::select! {
        biased;
        why = stopped(&mut stop_rx) => {
            // revoked, paused or expired while the owner had not answered yet: nothing was delivered
            guard.abandon(why.http_status());
            return Err(why.into());
        }
        first = tokio::time::timeout(Duration::from_secs(app.cfg.job_first_byte_timeout_secs), rx.recv()) => first,
    };
    let (status, content_type) = match first {
        Err(_) => {
            guard.abandon(504);
            return Err(ApiError::new(504, "owner_timeout", "the owner did not answer in time"));
        }
        Ok(None) => {
            guard.settle(None, 503);
            return Err(ApiError::new(503, "owner_unavailable", "the owner went offline"));
        }
        Ok(Some(JobEvent::Error { status, code, message })) => {
            guard.settle(None, status);
            return Err(owner_error(status, &code, &message));
        }
        Ok(Some(JobEvent::Head { status, content_type })) => (if (200..600).contains(&status) { status } else { 502 }, content_type),
        Ok(Some(_)) => {
            guard.abandon(502);
            return Err(ApiError::new(502, "owner_protocol_error", "the owner answered out of order"));
        }
    };
    guard.got_head = true;
    guard.status = status;
    let sse = content_type.as_deref().is_some_and(|c| c.trim_start().to_ascii_lowercase().starts_with("text/event-stream"));
    let grant_id = guard.grant_id.clone();
    let state = GuestStream {
        rx,
        stop: stop_rx,
        guard,
        grant_id,
        idle: Duration::from_secs(app.cfg.job_idle_timeout_secs),
        sse,
        pending: Vec::new(),
        tick: tokio::time::interval_at(tokio::time::Instant::now() + GRANT_WATCH, GRANT_WATCH),
        app: Arc::clone(&app),
    };
    let stream = futures_util::stream::unfold(Some(state), |state| async move {
        let mut state = state?;
        match state.step().await {
            Step::Data(b) => Some((Ok(b), Some(state))),
            Step::Last(b) => Some((Ok(b), None)),
            Step::End => None,
            Step::Abort => Some((Err(std::io::Error::other("the owner's stream was interrupted")), None)),
        }
    });
    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    let ct = content_type.and_then(|c| HeaderValue::from_str(&c).ok()).unwrap_or(HeaderValue::from_static("application/octet-stream"));
    resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(resp)
}
