//! Owner agent core against attacker-style cases. The upstream and the key store are fakes; the real key
//! must reach the upstream call and nothing else.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use arce_base::collab::client::GuestClient;
use arce_base::collab::clock::{Clock, ManualClock};
use arce_base::collab::crypto::{self, KeyPair, SigParts};
use arce_base::collab::grant::Grant;
use arce_base::collab::owner_agent::*;
use arce_base::collab::protocol::{GrantUpdate, JobFrame, OwnerFrame, PATH_CHAT};
use arce_base::collab::scope::{Budget, Scope, ScopeError};
use base64::Engine;
use futures_util::future::BoxFuture;
use futures_util::{StreamExt, stream};
use tokio::sync::mpsc;

const FAKE_KEY: &str = "sk-FAKE-owner-key-0123456789abcdef";
const T0: u64 = 1_800_000_000;

struct Keys;
impl KeyLookup for Keys {
    fn lookup(&self, upstream_id: &str) -> Option<SecretString> {
        (upstream_id == "prov").then(|| SecretString::new(FAKE_KEY))
    }
}

#[derive(Clone, Default)]
struct Script {
    status: u16,
    content_type: Option<String>,
    chunks: Vec<String>,
    fail_connect: bool,
    /// Put the key into the response body (a provider that echoes it).
    echo_key: bool,
    /// After the first chunk the provider waits for this notify (a slow answer).
    gate: Option<Arc<tokio::sync::Notify>>,
}

struct FakeUpstream {
    script: Mutex<Script>,
    calls: Mutex<Vec<(String, Vec<u8>)>>,
    keys_seen: Mutex<Vec<String>>,
    /// Set when the body of the provider's answer was dropped (the provider connection was closed).
    body_dropped: Arc<std::sync::atomic::AtomicBool>,
}

impl FakeUpstream {
    fn new(script: Script) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script),
            calls: Mutex::new(vec![]),
            keys_seen: Mutex::new(vec![]),
            body_dropped: Arc::new(false.into()),
        })
    }
}

/// Reports when the answer body is dropped.
struct DropFlag(Arc<std::sync::atomic::AtomicBool>);
impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Upstream for FakeUpstream {
    fn chat(&self, req: UpstreamRequest) -> BoxFuture<'_, Result<UpstreamResponse, UpstreamError>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push((req.model.clone(), req.body.clone()));
            self.keys_seen.lock().unwrap().push(req.api_key.expose().to_string());
            let s = self.script.lock().unwrap().clone();
            if s.fail_connect {
                return Err(UpstreamError("connect".into()));
            }
            let mut chunks = s.chunks.clone();
            if s.echo_key {
                chunks.push(format!("Incorrect API key provided: {FAKE_KEY}"));
                chunks.push(format!(" (b64 {})", base64::engine::general_purpose::STANDARD.encode(FAKE_KEY)));
            }
            let flag = DropFlag(Arc::clone(&self.body_dropped));
            let first: Vec<_> = chunks.iter().take(1).cloned().map(|c| Ok(c.into_bytes())).collect();
            let rest: Vec<_> = chunks.iter().skip(1).cloned().map(|c| Ok(c.into_bytes())).collect();
            let gate = s.gate.clone();
            let tail = stream::once(async move {
                let _keep = flag;
                if let Some(g) = gate {
                    g.notified().await;
                }
                stream::iter(rest)
            })
            .flatten();
            let body: ByteStream = Box::pin(stream::iter(first).chain(tail));
            Ok(UpstreamResponse { status: s.status, content_type: s.content_type.clone(), body })
        })
    }
}

fn sse_ok() -> Script {
    Script {
        status: 200,
        content_type: Some("text/event-stream".into()),
        chunks: vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"he\"}}]}\n\n".into(),
            "data: {\"choices\":[{\"delta\":{\"content\":\"llo\"}}]}\n\n".into(),
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":5}}\n\ndata: [DONE]\n\n".into(),
        ],
        ..Script::default()
    }
}

struct Rig {
    agent: Arc<OwnerAgent>,
    clock: Arc<ManualClock>,
    upstream: Arc<FakeUpstream>,
    guest: GuestClient,
    grant_id: String,
}

fn scope() -> Scope {
    Scope {
        models: vec!["m1".into()],
        budget: Budget { tokens: 10_000, period_secs: Some(3600) },
        requests_per_minute: 5,
        max_concurrency: 2,
        routes: vec!["chat".into()],
        allow_tools: false,
        require_signature: false,
    }
}

fn rig_with(script: Script, scope: Scope, tweak: impl FnOnce(&mut OwnerAgentConfig)) -> Rig {
    let clock = Arc::new(ManualClock::new(T0));
    let upstream = FakeUpstream::new(script);
    let models = BTreeMap::from([("m1".to_string(), "prov".to_string()), ("m2".to_string(), "prov".to_string())]);
    let mut cfg = OwnerAgentConfig::new("own_1", "Owner", models);
    tweak(&mut cfg);
    let agent = Arc::new(OwnerAgent::new(cfg, Arc::new(Keys), upstream.clone(), clock.clone()));
    let guest = GuestClient::new("guest");
    let grant = Grant {
        grant_id: "grt_1".into(),
        owner_id: "own_1".into(),
        guest_public_key: guest.key().public_key(),
        guest_fingerprint: guest.key().fingerprint(),
        guest_name: "guest".into(),
        scope,
        created_at: T0,
        expires_at: T0 + 3600,
        paused: false,
        revoked_at: None,
    };
    agent.add_grant(grant).unwrap();
    Rig { agent, clock, upstream, guest, grant_id: "grt_1".into() }
}

fn rig() -> Rig {
    rig_with(sse_ok(), scope(), |_| {})
}

fn body(model: &str) -> Vec<u8> {
    format!(r#"{{"model":"{model}","stream":true,"max_tokens":100,"messages":[{{"role":"user","content":"hi"}}]}}"#).into_bytes()
}

fn job(grant_id: &str, body: &[u8], sig: Option<SigParts>) -> JobFrame {
    JobFrame {
        job_id: crypto::new_id("job_"),
        grant_id: grant_id.into(),
        method: "POST".into(),
        path: PATH_CHAT.into(),
        body_b64: base64::engine::general_purpose::STANDARD.encode(body),
        sig,
    }
}

async fn run(agent: &Arc<OwnerAgent>, j: JobFrame) -> Vec<OwnerFrame> {
    let (tx, mut rx) = mpsc::channel(64);
    agent.handle_job(j, &tx).await;
    drop(tx);
    let mut v = vec![];
    while let Some(f) = rx.recv().await {
        v.push(f);
    }
    v
}

fn error_of(frames: &[OwnerFrame]) -> (u16, String) {
    match frames {
        [OwnerFrame::JobError { status, code, .. }] => (*status, code.clone()),
        other => panic!("expected one JobError, got {other:?}"),
    }
}

fn all_text(frames: &[OwnerFrame]) -> String {
    serde_json::to_string(frames).unwrap()
}

#[tokio::test]
async fn streams_answer_meters_actual_usage_and_never_emits_the_key() {
    let r = rig();
    let frames = run(&r.agent, job(&r.grant_id, &body("m1"), None)).await;
    assert!(matches!(&frames[0], OwnerFrame::JobHead { status: 200, content_type: Some(c), .. } if c == "text/event-stream"));
    assert!(
        matches!(frames.last().unwrap(), OwnerFrame::JobEnd { usage, .. } if usage.prompt_tokens == 11 && usage.completion_tokens == 5)
    );
    assert_eq!(frames.iter().filter(|f| matches!(f, OwnerFrame::JobChunk { .. })).count(), 3);
    assert_eq!(r.upstream.keys_seen.lock().unwrap().as_slice(), [FAKE_KEY]);
    let text = all_text(&frames);
    assert!(!text.contains(FAKE_KEY) && !text.contains(&base64::engine::general_purpose::STANDARD.encode(FAKE_KEY)));
    let g = &r.agent.grants()[0];
    assert_eq!((g.usage.used_tokens, g.usage.total_requests, g.usage.inflight), (16, 1, 0));
}

#[tokio::test]
async fn unknown_grant_never_reaches_the_upstream() {
    let r = rig();
    assert_eq!(error_of(&run(&r.agent, job("grt_nope", &body("m1"), None)).await), (403, "unknown_grant".into()));
    assert!(r.upstream.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn revoked_paused_expired_are_refused() {
    let r = rig();
    r.agent.apply_update(&r.grant_id, &GrantUpdate { paused: Some(true), ..Default::default() }).unwrap();
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &body("m1"), None)).await), (403, "grant_paused".into()));
    r.agent.apply_update(&r.grant_id, &GrantUpdate { paused: Some(false), ..Default::default() }).unwrap();
    assert_eq!(run(&r.agent, job(&r.grant_id, &body("m1"), None)).await.len(), 5);
    r.clock.advance(3600);
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &body("m1"), None)).await), (401, "grant_expired".into()));
    // extending revives an expired-by-time grant only before it ended; after the end it is final
    assert_eq!(r.agent.apply_update(&r.grant_id, &GrantUpdate { ttl_secs: Some(100), ..Default::default() }), Err(GrantError::NotAllowed));

    let r = rig();
    r.agent.revoke(&r.grant_id).unwrap();
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &body("m1"), None)).await), (401, "grant_revoked".into()));
    assert!(r.upstream.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn model_not_granted_or_not_enabled_and_tools() {
    let r = rig();
    // m2 is enabled by the owner but not part of the grant
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &body("m2"), None)).await), (403, "model_not_granted".into()));
    // not an enabled model at all
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &body("zzz"), None)).await), (403, "model_not_enabled".into()));
    let with_tools = br#"{"model":"m1","tools":[{"type":"function","function":{"name":"x"}}],"messages":[]}"#;
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, with_tools, None)).await), (403, "tools_not_allowed".into()));
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, b"not json", None)).await), (400, "invalid_body".into()));
    assert!(r.upstream.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn over_budget_is_rejected_not_clamped() {
    let mut s = scope();
    s.budget.tokens = 300;
    s.requests_per_minute = 100;
    let r = rig_with(sse_ok(), s, |_| {});
    // estimate = ceil(len/3) + max_tokens(100) > 300 only once the body is large; use max_tokens to exceed
    let big = br#"{"model":"m1","max_tokens":301,"messages":[]}"#;
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, big, None)).await), (429, "budget_exceeded".into()));
    assert!(r.upstream.calls.lock().unwrap().is_empty(), "the request must not be forwarded with a smaller max_tokens");
    // the actual usage (16) leaves room; keep going until the budget is really used up
    let ok = br#"{"model":"m1","stream":true,"max_tokens":100,"messages":[]}"#;
    let mut n = 0;
    loop {
        let frames = run(&r.agent, job(&r.grant_id, ok, None)).await;
        if frames.len() == 1 {
            assert_eq!(error_of(&frames).1, "budget_exceeded");
            break;
        }
        n += 1;
        assert!(n < 50);
    }
    assert!(n >= 2);
}

#[tokio::test]
async fn a_budget_without_a_period_stays_spent_for_the_whole_grant() {
    let mut s = scope();
    s.budget = Budget { tokens: 300, period_secs: None };
    s.requests_per_minute = 100;
    let r = rig_with(sse_ok(), s, |_| {});
    let ok = br#"{"model":"m1","stream":true,"max_tokens":100,"messages":[]}"#;
    let mut n = 0;
    loop {
        let frames = run(&r.agent, job(&r.grant_id, ok, None)).await;
        if frames.len() == 1 {
            assert_eq!(error_of(&frames).1, "budget_exceeded");
            break;
        }
        n += 1;
        assert!(n < 50);
    }
    assert!(n >= 2);
    // much later in the same grant nothing has been given back
    for _ in 0..3 {
        r.clock.advance(1000);
        assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, ok, None)).await), (429, "budget_exceeded".into()));
    }
}

#[tokio::test]
async fn rate_limit_at_the_owner_too() {
    let mut s = scope();
    s.requests_per_minute = 2;
    let r = rig_with(sse_ok(), s, |_| {});
    for _ in 0..2 {
        assert_eq!(run(&r.agent, job(&r.grant_id, &body("m1"), None)).await.len(), 5);
    }
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &body("m1"), None)).await), (429, "rate_limited".into()));
    r.clock.advance(61);
    assert_eq!(run(&r.agent, job(&r.grant_id, &body("m1"), None)).await.len(), 5);
}

fn signed_scope() -> Scope {
    Scope { require_signature: true, ..scope() }
}

fn sign(r: &Rig, body: &[u8], ts: u64, nonce: &str) -> SigParts {
    crypto::sign_request(r.guest.key(), &format!("grant:{}", r.grant_id), "POST", PATH_CHAT, ts, nonce, body).unwrap()
}

#[tokio::test]
async fn signed_grant_attacks() {
    let r = rig_with(sse_ok(), signed_scope(), |_| {});
    let b = body("m1");
    // no signature at all (a stolen token alone is useless)
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &b, None)).await), (401, "signature_required".into()));
    // signed by another key
    let attacker = KeyPair::generate();
    let forged =
        crypto::sign_request(&attacker, &format!("grant:{}", r.grant_id), "POST", PATH_CHAT, T0, &crypto::new_nonce(), &b).unwrap();
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &b, Some(forged))).await), (401, "signature_invalid".into()));
    // tampered body: signature of another body
    let sig = sign(&r, &b, T0, &crypto::new_nonce());
    let tampered = body("m1").iter().chain(b" ").copied().collect::<Vec<u8>>();
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &tampered, Some(sig))).await), (401, "signature_invalid".into()));
    // stale timestamp
    let old = sign(&r, &b, T0 - 301, &crypto::new_nonce());
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &b, Some(old))).await), (401, "signature_timestamp".into()));
    // signature made for another grant
    let other = crypto::sign_request(r.guest.key(), "grant:grt_other", "POST", PATH_CHAT, T0, &crypto::new_nonce(), &b).unwrap();
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &b, Some(other))).await), (401, "signature_invalid".into()));
    assert!(r.upstream.calls.lock().unwrap().is_empty());
    // the good one works once, and a replay of the very same request does not
    let good = sign(&r, &b, T0, "abcdefghijklmnop");
    assert_eq!(run(&r.agent, job(&r.grant_id, &b, Some(good.clone()))).await.len(), 5);
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &b, Some(good))).await), (401, "signature_replayed".into()));
    assert_eq!(r.upstream.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn provider_that_echoes_the_key_is_scrubbed() {
    let script = Script {
        status: 400,
        content_type: Some("application/json".into()),
        chunks: vec!["{\"error\":\"bad request\"}".into()],
        echo_key: true,
        ..Script::default()
    };
    let r = rig_with(script, scope(), |_| {});
    let frames = run(&r.agent, job(&r.grant_id, &body("m1"), None)).await;
    assert!(matches!(&frames[0], OwnerFrame::JobHead { status: 400, .. }));
    let text = all_text(&frames);
    assert!(!text.contains(FAKE_KEY), "{text}");
    assert!(!text.contains(&base64::engine::general_purpose::STANDARD.encode(FAKE_KEY)), "{text}");
    // the reservation is released and nothing was charged for the failure
    assert_eq!(r.agent.grants()[0].usage.total_tokens, 0);
}

#[tokio::test]
async fn provider_auth_failure_is_not_shown_as_guest_auth_failure() {
    for status in [401, 403] {
        let r = rig_with(Script { status, echo_key: true, ..Script::default() }, scope(), |_| {});
        let frames = run(&r.agent, job(&r.grant_id, &body("m1"), None)).await;
        assert_eq!(error_of(&frames), (502, "upstream_auth_failed".into()));
        assert!(!all_text(&frames).contains(FAKE_KEY));
    }
}

#[tokio::test]
async fn upstream_down_and_missing_key() {
    let r = rig_with(Script { fail_connect: true, ..Script::default() }, scope(), |_| {});
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &body("m1"), None)).await), (502, "upstream_unreachable".into()));
    assert_eq!(r.agent.grants()[0].usage.inflight, 0);
    // a model whose provider has no key in the store
    let r = rig_with(sse_ok(), scope(), |c| {
        c.models.insert("m1".into(), "nokey".into());
    });
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &body("m1"), None)).await), (503, "owner_key_missing".into()));
    assert_eq!(r.agent.grants()[0].usage.inflight, 0);
}

#[tokio::test]
async fn add_grant_refuses_what_the_owner_would_not_approve() {
    let r = rig();
    let mk = |f: &dyn Fn(&mut Grant)| {
        let mut g = Grant {
            grant_id: "grt_x".into(),
            owner_id: "own_1".into(),
            guest_public_key: r.guest.key().public_key(),
            guest_fingerprint: "f".into(),
            guest_name: "g".into(),
            scope: scope(),
            created_at: T0,
            expires_at: T0 + 3600,
            paused: false,
            revoked_at: None,
        };
        f(&mut g);
        g
    };
    assert_eq!(r.agent.add_grant(mk(&|g| g.owner_id = "own_2".into())), Err(GrantError::WrongOwner));
    assert_eq!(r.agent.add_grant(mk(&|g| g.guest_public_key = "zzz".into())), Err(GrantError::BadGuestKey));
    assert_eq!(
        r.agent.add_grant(mk(&|g| g.scope.models = vec!["not-enabled".into()])),
        Err(GrantError::Scope(ScopeError::ModelNotEnabled))
    );
    assert_eq!(r.agent.add_grant(mk(&|g| g.scope.budget.tokens = u64::MAX)), Err(GrantError::Scope(ScopeError::BudgetOverLimit)));
    assert_eq!(
        r.agent.add_grant(mk(&|g| g.expires_at = g.created_at + 10 * 365 * 86400)),
        Err(GrantError::Scope(ScopeError::TtlOverLimit))
    );
    assert_eq!(r.agent.grants().len(), 1);
}

#[tokio::test]
async fn edit_to_exceed_limits_is_rejected() {
    let r = rig();
    let mut s = scope();
    s.models = vec!["m1".into(), "nope".into()];
    assert_eq!(
        r.agent.apply_update(&r.grant_id, &GrantUpdate { scope: Some(s), ..Default::default() }),
        Err(GrantError::Scope(ScopeError::ModelNotEnabled))
    );
    // the narrowed scope takes effect on the next request
    let mut narrow = scope();
    narrow.requests_per_minute = 1;
    r.agent.apply_update(&r.grant_id, &GrantUpdate { scope: Some(narrow), ..Default::default() }).unwrap();
    assert_eq!(run(&r.agent, job(&r.grant_id, &body("m1"), None)).await.len(), 5);
    assert_eq!(error_of(&run(&r.agent, job(&r.grant_id, &body("m1"), None)).await).1, "rate_limited");
}

#[tokio::test]
async fn state_round_trips_without_reservations() {
    let r = rig();
    run(&r.agent, job(&r.grant_id, &body("m1"), None)).await;
    let state = serde_json::to_string(&r.agent.export_state()).unwrap();
    assert!(!state.contains(FAKE_KEY));
    let fresh = rig();
    fresh.agent.import_state(serde_json::from_str(&state).unwrap());
    assert_eq!(fresh.agent.grants()[0].usage.total_tokens, 16);
}

#[tokio::test]
async fn stream_usage_is_requested_only_when_configured() {
    let r = rig_with(sse_ok(), scope(), |c| c.request_stream_usage = true);
    run(&r.agent, job(&r.grant_id, &body("m1"), None)).await;
    let sent: serde_json::Value = serde_json::from_slice(&r.upstream.calls.lock().unwrap()[0].1).unwrap();
    assert_eq!(sent["stream_options"]["include_usage"], true);
    let r = rig();
    run(&r.agent, job(&r.grant_id, &body("m1"), None)).await;
    let sent: serde_json::Value = serde_json::from_slice(&r.upstream.calls.lock().unwrap()[0].1).unwrap();
    assert!(sent.get("stream_options").is_none());
}

#[tokio::test]
async fn wrong_route_and_method_and_clock_sanity() {
    let r = rig();
    let mut j = job(&r.grant_id, &body("m1"), None);
    j.path = "/v1/embeddings".into();
    assert_eq!(error_of(&run(&r.agent, j).await).0, 404);
    let mut j = job(&r.grant_id, &body("m1"), None);
    j.method = "GET".into();
    assert_eq!(error_of(&run(&r.agent, j).await).0, 404);
    assert_eq!(r.clock.now(), T0);
}

// ---- D21: a grant that ends stops the answer that is running ----

/// Starts a job against a provider that sends one chunk and then waits; returns the frames receiver once the
/// first chunk has been passed on.
async fn start_slow(r: &Rig, gate: &Arc<tokio::sync::Notify>) -> (tokio::task::JoinHandle<()>, mpsc::Receiver<OwnerFrame>, String) {
    r.upstream.script.lock().unwrap().gate = Some(Arc::clone(gate));
    let (tx, mut rx) = mpsc::channel(64);
    let j = job(&r.grant_id, &body("m1"), None);
    let job_id = j.job_id.clone();
    let agent = Arc::clone(&r.agent);
    let handle = tokio::spawn(async move { agent.handle_job(j, &tx).await });
    assert!(matches!(rx.recv().await, Some(OwnerFrame::JobHead { .. })));
    assert!(matches!(rx.recv().await, Some(OwnerFrame::JobChunk { .. })));
    (handle, rx, job_id)
}

async fn rest_of(handle: tokio::task::JoinHandle<()>, mut rx: mpsc::Receiver<OwnerFrame>) -> Vec<OwnerFrame> {
    tokio::time::timeout(std::time::Duration::from_secs(5), handle).await.expect("the job hangs").unwrap();
    let mut v = vec![];
    while let Some(f) = rx.recv().await {
        v.push(f);
    }
    v
}

fn first_chunk_tokens() -> u64 {
    arce_base::collab::meter::estimate_tokens(body("m1").len()) + arce_base::collab::meter::estimate_tokens(2)
}

#[tokio::test]
async fn revoke_stops_a_running_answer_closes_the_provider_call_and_charges_the_part_served() {
    let r = rig();
    let gate = Arc::new(tokio::sync::Notify::new());
    let (handle, rx, _) = start_slow(&r, &gate).await;
    assert_eq!(r.agent.grants()[0].usage.inflight, 1);
    r.agent.revoke(&r.grant_id).unwrap();
    let frames = rest_of(handle, rx).await;
    assert_eq!(error_of(&frames), (401, "grant_revoked".to_string()), "no job_end, one clear error: {frames:?}");
    assert!(r.upstream.body_dropped.load(std::sync::atomic::Ordering::SeqCst), "the provider call must be closed");
    let v = &r.agent.grants()[0];
    assert_eq!((v.usage.inflight, v.usage.used_tokens), (0, first_chunk_tokens()));
    assert_eq!(r.agent.running_jobs(), 0);
}

#[tokio::test]
async fn pause_stops_a_running_answer_and_resume_does_not_bring_it_back() {
    let r = rig();
    let gate = Arc::new(tokio::sync::Notify::new());
    let (handle, rx, _) = start_slow(&r, &gate).await;
    r.agent.apply_update(&r.grant_id, &GrantUpdate { paused: Some(true), ..Default::default() }).unwrap();
    r.agent.apply_update(&r.grant_id, &GrantUpdate { paused: Some(false), ..Default::default() }).unwrap();
    gate.notify_one();
    let frames = rest_of(handle, rx).await;
    assert_eq!(error_of(&frames), (403, "grant_paused".to_string()), "{frames:?}");
    assert_eq!(r.agent.grants()[0].usage.used_tokens, first_chunk_tokens());
    // later requests are fine
    r.upstream.script.lock().unwrap().gate = None;
    let ok = run(&r.agent, job(&r.grant_id, &body("m1"), None)).await;
    assert!(matches!(ok.last(), Some(OwnerFrame::JobEnd { .. })), "{ok:?}");
}

#[tokio::test]
async fn expiry_stops_a_running_answer() {
    let r = rig();
    let gate = Arc::new(tokio::sync::Notify::new());
    let (handle, rx, _) = start_slow(&r, &gate).await;
    r.clock.advance(3601);
    let frames = rest_of(handle, rx).await;
    assert_eq!(error_of(&frames), (401, "grant_expired".to_string()), "{frames:?}");
    assert_eq!(r.agent.grants()[0].usage.inflight, 0);
}

#[tokio::test]
async fn a_cancel_from_the_relay_stops_silently_and_other_grants_are_not_touched() {
    let r = rig();
    let gate = Arc::new(tokio::sync::Notify::new());
    let (handle, rx, job_id) = start_slow(&r, &gate).await;
    r.agent.cancel_job(&job_id);
    let frames = rest_of(handle, rx).await;
    assert!(frames.is_empty(), "the guest is gone, nobody to tell: {frames:?}");
    assert_eq!(r.agent.grants()[0].usage.used_tokens, first_chunk_tokens());

    // a revoke of another grant does not cut this one
    let g2 = Grant {
        grant_id: "grt_2".into(),
        owner_id: "own_1".into(),
        guest_public_key: r.guest.key().public_key(),
        guest_fingerprint: r.guest.key().fingerprint(),
        guest_name: "g2".into(),
        scope: scope(),
        created_at: T0,
        expires_at: T0 + 3600,
        paused: false,
        revoked_at: None,
    };
    r.agent.add_grant(g2).unwrap();
    let (handle, rx, _) = start_slow(&r, &gate).await;
    r.agent.revoke("grt_2").unwrap();
    assert_eq!(r.agent.running_jobs(), 1);
    gate.notify_one();
    let frames = rest_of(handle, rx).await;
    assert!(matches!(frames.last(), Some(OwnerFrame::JobEnd { .. })), "{frames:?}");
}
