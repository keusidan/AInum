#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arce_base::collab::client::{GuestClient, OwnerClient, SignedRequest};
use arce_base::collab::clock::ManualClock;
use arce_base::collab::crypto::KeyPair;
use arce_base::collab::owner_agent::*;
use arce_base::collab::protocol::*;
use arce_base::collab::scope::{Budget, Scope};
use base64::Engine;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt, stream};
use relay::{RelayConfig, RunningRelay};
use serde_json::Value;
use tokio::sync::{Notify, mpsc};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_util::sync::CancellationToken;

/// The fake API key of the owner. It must never show up on the relay's side.
pub const FAKE_KEY: &str = "sk-FAKE-owner-key-0123456789abcdef-NOT-REAL";
pub const T0: u64 = 1_800_000_000;

pub struct Env {
    pub run: RunningRelay,
    pub base: String,
    pub clock: Arc<ManualClock>,
    pub logs: Arc<Mutex<Vec<String>>>,
    pub http: reqwest::Client,
}

pub async fn env(tweak: impl FnOnce(&mut RelayConfig)) -> Env {
    let clock = Arc::new(ManualClock::new(T0));
    let logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink_logs = Arc::clone(&logs);
    let mut cfg = RelayConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        log_sink: Some(Arc::new(move |l: &str| sink_logs.lock().unwrap().push(l.to_string()))),
        ..RelayConfig::default()
    };
    cfg.limits.min_ttl_secs = 1;
    tweak(&mut cfg);
    start(cfg, clock, logs).await
}

pub async fn start(cfg: RelayConfig, clock: Arc<ManualClock>, logs: Arc<Mutex<Vec<String>>>) -> Env {
    let run = relay::start(cfg, clock.clone()).await.unwrap();
    let base = format!("http://{}", run.addr);
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    Env { run, base, clock, logs, http }
}

impl Env {
    pub async fn send(&self, r: &SignedRequest) -> reqwest::Response {
        let mut b = self.http.request(r.method.parse().unwrap(), format!("{}{}", self.base, r.target)).body(r.body.clone());
        for (k, v) in &r.headers {
            b = b.header(k, v);
        }
        b.send().await.unwrap()
    }

    pub async fn raw(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> reqwest::Response {
        let mut b = self.http.request(method.parse().unwrap(), format!("{}{path}", self.base)).body(body.to_vec());
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        b.send().await.unwrap()
    }

    pub fn log_text(&self) -> String {
        self.logs.lock().unwrap().join("\n")
    }
}

pub async fn json(resp: reqwest::Response) -> (u16, Value) {
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

pub async fn wait_until<F: FnMut() -> bool>(what: &str, mut f: F) {
    for _ in 0..250 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

// ---- fake upstream and key store of the owner ----

pub struct Keys;
impl KeyLookup for Keys {
    fn lookup(&self, upstream_id: &str) -> Option<SecretString> {
        (upstream_id == "prov").then(|| SecretString::new(FAKE_KEY))
    }
}

#[derive(Clone, Default)]
pub struct Script {
    pub status: u16,
    pub chunks: Vec<String>,
    /// When set, the stream stops after the first chunk until the notify fires.
    pub gate: Option<Arc<Notify>>,
    pub echo_key: bool,
    /// When set, the provider does not answer at all (not even the status line) until the notify fires.
    pub head_gate: Option<Arc<Notify>>,
    /// Overrides the content type of a 200 answer (default `text/event-stream`).
    pub content_type: Option<String>,
}

pub struct FakeUpstream {
    pub script: Mutex<Script>,
    pub calls: Mutex<Vec<Vec<u8>>>,
    pub keys_seen: Mutex<Vec<String>>,
}

pub fn sse_script() -> Script {
    Script {
        status: 200,
        chunks: vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\n".into(),
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n".into(),
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":5}}\n\ndata: [DONE]\n\n".into(),
        ],
        ..Script::default()
    }
}

impl Upstream for FakeUpstream {
    fn chat(&self, req: UpstreamRequest) -> BoxFuture<'_, Result<UpstreamResponse, UpstreamError>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(req.body.clone());
            self.keys_seen.lock().unwrap().push(req.api_key.expose().to_string());
            let s = self.script.lock().unwrap().clone();
            if let Some(h) = s.head_gate.clone() {
                h.notified().await;
            }
            let mut chunks = s.chunks.clone();
            if s.echo_key {
                chunks.push(format!("bad key {FAKE_KEY} / {}", base64::engine::general_purpose::STANDARD.encode(FAKE_KEY)));
            }
            let first: Vec<Result<Vec<u8>, UpstreamError>> = chunks.first().cloned().into_iter().map(|c| Ok(c.into_bytes())).collect();
            let rest: Vec<Result<Vec<u8>, UpstreamError>> = chunks.iter().skip(1).cloned().map(|c| Ok(c.into_bytes())).collect();
            let gate = s.gate.clone();
            let tail = stream::once(async move {
                if let Some(g) = gate {
                    g.notified().await;
                }
                stream::iter(rest)
            })
            .flatten();
            Ok(UpstreamResponse {
                status: s.status,
                content_type: Some(match (&s.content_type, s.status) {
                    (Some(c), 200) => c.clone(),
                    (_, 200) => "text/event-stream".into(),
                    _ => "application/json".into(),
                }),
                body: Box::pin(stream::iter(first).chain(tail)),
            })
        })
    }
}

// ---- the owner side: client, agent and socket ----

pub struct OwnerRig {
    pub client: OwnerClient,
    pub agent: Arc<OwnerAgent>,
    pub upstream: Arc<FakeUpstream>,
    pub pairing_code: String,
    pub owner_id: String,
    /// Every text frame the agent sent to the relay.
    pub frames_out: Arc<Mutex<Vec<String>>>,
    /// Every request body the owner client sent to the relay over HTTP.
    pub http_out: Arc<Mutex<Vec<String>>>,
    pub inbox: mpsc::UnboundedReceiver<AccessRequestView>,
    inbox_tx: mpsc::UnboundedSender<AccessRequestView>,
    stop: Option<CancellationToken>,
}

pub fn enabled_models() -> BTreeMap<String, String> {
    BTreeMap::from([("m1".to_string(), "prov".to_string()), ("m2".to_string(), "prov".to_string())])
}

pub async fn register_owner(env: &Env, name: &str) -> OwnerRig {
    let key = KeyPair::generate();
    let (status, v) = json(env.send(&OwnerClient::register(&key, &*env.clock, name, None)).await).await;
    assert_eq!(status, 201, "{v}");
    let owner_id = v["owner_id"].as_str().unwrap().to_string();
    let upstream = Arc::new(FakeUpstream { script: Mutex::new(sse_script()), calls: Mutex::new(vec![]), keys_seen: Mutex::new(vec![]) });
    let cfg = OwnerAgentConfig::new(&owner_id, name, enabled_models());
    let agent = Arc::new(OwnerAgent::new(cfg, Arc::new(Keys), upstream.clone(), env.clock.clone()));
    let (inbox_tx, inbox) = mpsc::unbounded_channel();
    OwnerRig {
        client: OwnerClient::new(key, &owner_id),
        agent,
        upstream,
        pairing_code: v["pairing_code"].as_str().unwrap().to_string(),
        owner_id,
        frames_out: Arc::new(Mutex::new(vec![])),
        http_out: Arc::new(Mutex::new(vec![])),
        inbox,
        inbox_tx,
        stop: None,
    }
}

impl OwnerRig {
    /// Sends a request of the owner client and remembers the body.
    pub async fn call(&self, env: &Env, r: SignedRequest) -> (u16, Value) {
        self.http_out.lock().unwrap().push(String::from_utf8_lossy(&r.body).into_owned());
        json(env.send(&r).await).await
    }

    /// Opens the owner socket and starts serving jobs with the agent.
    pub async fn connect(&mut self, env: &Env) {
        let req = self.client.socket(&*env.clock);
        let mut wsreq = format!("ws://{}{}", env.run.addr, req.target).into_client_request().unwrap();
        for (k, v) in &req.headers {
            wsreq.headers_mut().insert(k.parse::<tokio_tungstenite::tungstenite::http::HeaderName>().unwrap(), v.parse().unwrap());
        }
        let (ws, _) = tokio_tungstenite::connect_async(wsreq).await.expect("owner socket");
        let (mut sink, mut stream) = ws.split();
        let hello = stream.next().await.unwrap().unwrap();
        let Message::Text(t) = hello else { panic!("no hello") };
        assert!(matches!(serde_json::from_str::<RelayFrame>(t.as_str()).unwrap(), RelayFrame::Hello { .. }));
        let stop = CancellationToken::new();
        self.stop = Some(stop.clone());
        let agent = Arc::clone(&self.agent);
        let frames_out = Arc::clone(&self.frames_out);
        let inbox_tx = self.inbox_tx.clone();
        tokio::spawn(async move {
            let (out_tx, mut out_rx) = mpsc::channel::<OwnerFrame>(256);
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    Some(f) = out_rx.recv() => {
                        let text = serde_json::to_string(&f).unwrap();
                        frames_out.lock().unwrap().push(text.clone());
                        if sink.send(Message::text(text)).await.is_err() { break; }
                    }
                    msg = stream.next() => match msg {
                        Some(Ok(Message::Text(t))) => match serde_json::from_str::<RelayFrame>(t.as_str()).unwrap() {
                            RelayFrame::Job(j) => {
                                let (agent, tx) = (Arc::clone(&agent), out_tx.clone());
                                tokio::spawn(async move { agent.handle_job(j, &tx).await });
                            }
                            RelayFrame::JobCancel { job_id } => agent.cancel_job(&job_id),
                            RelayFrame::RequestPending { request } => { let _ = inbox_tx.send(request); }
                            _ => {}
                        },
                        Some(Ok(_)) => {}
                        _ => break,
                    }
                }
            }
        });
    }

    pub fn disconnect(&mut self) {
        if let Some(s) = self.stop.take() {
            s.cancel();
        }
    }

    pub async fn next_request(&mut self) -> AccessRequestView {
        tokio::time::timeout(Duration::from_secs(5), self.inbox.recv()).await.expect("no access request arrived").unwrap()
    }

    /// Approves like the owner UI would: validate against the owner's limits first, post the decision, record the grant.
    pub async fn approve(&self, env: &Env, request_id: &str, scope: Scope, ttl: u64) -> GrantView {
        arce_base::collab::scope::validate(&scope, ttl, &self.agent.limits()).expect("owner limits");
        let d = Decision { decision: DecisionKind::Approve, scope: Some(scope), ttl_secs: Some(ttl) };
        let (status, v) = self.call(env, self.client.decide(&*env.clock, request_id, &d)).await;
        assert_eq!(status, 200, "{v}");
        let view: GrantView = serde_json::from_value(v).unwrap();
        self.agent.add_grant(view.to_grant()).unwrap();
        view
    }
}

pub fn scope() -> Scope {
    Scope {
        models: vec!["m1".into()],
        budget: Budget { tokens: 10_000, period_secs: Some(3600) },
        requests_per_minute: 20,
        max_concurrency: 2,
        routes: vec!["chat".into()],
        allow_tools: false,
        require_signature: false,
    }
}

// ---- the guest side ----

pub struct GuestRig {
    pub client: GuestClient,
    pub request_id: String,
    pub token: Option<String>,
    pub grant: Option<GrantView>,
}

pub async fn ask(env: &Env, owner: &mut OwnerRig, name: &str) -> GuestRig {
    let client = GuestClient::new(name);
    let req = client.access_request(&owner.owner_id, &owner.pairing_code, "please", "coding", None);
    let (status, v) = json(env.send(&req).await).await;
    assert_eq!(status, 202, "{v}");
    let request_id = v["request_id"].as_str().unwrap().to_string();
    let seen = owner.next_request().await;
    assert_eq!(seen.request_id, request_id);
    GuestRig { client, request_id, token: None, grant: None }
}

impl GuestRig {
    pub async fn poll(&mut self, env: &Env) -> GuestRequestStatus {
        let resp = env.send(&self.client.poll_status(&*env.clock, &self.request_id)).await;
        let text = resp.text().await.unwrap();
        let s: GuestRequestStatus = GuestClient::parse_status(text.as_bytes()).unwrap_or_else(|e| panic!("{e}: {text}"));
        if let Some(t) = &s.token {
            self.token = Some(t.clone());
        }
        if s.grant.is_some() {
            self.grant = s.grant.clone();
        }
        s
    }

    pub fn chat_body(model: &str, stream: bool) -> Vec<u8> {
        format!(r#"{{"model":"{model}","stream":{stream},"max_tokens":100,"messages":[{{"role":"user","content":"SECRET-PROMPT-TEXT hello"}}]}}"#).into_bytes()
    }

    pub async fn chat_raw(&self, env: &Env, body: &[u8], extra: Vec<(String, String)>) -> reqwest::Response {
        let mut b =
            env.http.post(format!("{}/v1/chat/completions", env.base)).bearer_auth(self.token.as_ref().unwrap()).body(body.to_vec());
        for (k, v) in extra {
            b = b.header(k, v);
        }
        b.send().await.unwrap()
    }

    pub async fn chat(&self, env: &Env, model: &str, stream: bool) -> reqwest::Response {
        self.chat_raw(env, &Self::chat_body(model, stream), vec![]).await
    }

    pub async fn chat_signed(&self, env: &Env, body: &[u8]) -> reqwest::Response {
        let grant_id = &self.grant.as_ref().unwrap().grant_id;
        let headers = self.client.chat_headers(&*env.clock, grant_id, body);
        self.chat_raw(env, body, headers).await
    }

    pub async fn info(&self, env: &Env) -> (u16, Value) {
        json(env.http.get(format!("{}/v1/collab/grant", env.base)).bearer_auth(self.token.as_ref().unwrap()).send().await.unwrap()).await
    }
}

/// Reads a whole streamed body.
pub async fn read_all(resp: reqwest::Response) -> String {
    let mut s = resp.bytes_stream();
    let mut out = Vec::new();
    while let Some(c) = s.next().await {
        out.extend_from_slice(&c.unwrap());
    }
    String::from_utf8(out).unwrap()
}

/// Request approval and collect the token: the whole happy path up to a usable grant.
pub async fn onboard(env: &Env, owner: &mut OwnerRig, name: &str, scope: Scope, ttl: u64) -> GuestRig {
    let mut guest = ask(env, owner, name).await;
    let pending = guest.poll(env).await;
    assert_eq!(pending.status, RequestStatus::Pending);
    owner.approve(env, &guest.request_id, scope, ttl).await;
    let approved = guest.poll(env).await;
    assert_eq!(approved.token_state, TokenState::Issued);
    assert!(guest.token.is_some());
    guest
}
