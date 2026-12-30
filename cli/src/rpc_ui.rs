//! A turn of the app-server as the client sees it: every [Ui] call becomes a JSON-RPC notification
//! (with the session and the turn it belongs to), and an approval or a question becomes a request
//! from the server to the client, waited on without holding a thread.
//!
//! [Peer] is one client (a line on standard input and output, or one WebSocket of `ainum web`): what
//! the server sends it, and the server's own requests still waiting for its answer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::controller::Outcome;
use crate::permissions::ToolKind;
use crate::ui::{Approval, ApprovalRequest, Level, PlanItem, Question, RunMeter, Ui, Waiting};

/// Every peer gets its own number, so a turn knows which connection started it.
static NEXT_PEER: AtomicU64 = AtomicU64::new(1);

/// One client of the server.
pub struct Peer {
    pub id: u64,
    out: mpsc::UnboundedSender<String>,
    /// the server's requests still waiting for an answer: id → where the answer goes (None: an error
    /// or a malformed answer)
    pending: Mutex<HashMap<String, oneshot::Sender<Option<Value>>>>,
    next: AtomicU64,
    closed: CancellationToken,
}

impl Peer {
    /// A client; every message the server sends it goes to [out], one JSON text each.
    pub fn new(out: mpsc::UnboundedSender<String>) -> Arc<Peer> {
        Arc::new(Peer {
            id: NEXT_PEER.fetch_add(1, Ordering::Relaxed),
            out,
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(0),
            closed: CancellationToken::new(),
        })
    }

    /// Sends one message (dropped when the client is gone).
    pub fn send(&self, message: &Value) {
        self.send_text(message.to_string());
    }

    pub fn send_text(&self, text: String) {
        if !self.closed.is_cancelled() {
            let _ = self.out.send(text);
        }
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<Option<Value>>>> {
        self.pending.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Asks the client and waits for its `result` (None: an error reply, the client closed, or
    /// [cancel] fired first; then the client is told with `serverRequest/resolved` that the request
    /// no longer waits).
    pub async fn request(&self, method: &str, params: Value, cancel: &CancellationToken) -> Option<Value> {
        let id = format!("s{}", self.next.fetch_add(1, Ordering::Relaxed) + 1);
        let (tx, rx) = oneshot::channel();
        self.pending().insert(id.clone(), tx);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        tokio::select! {
            answer = rx => answer.ok().flatten(),
            _ = cancel.cancelled() => {
                if self.pending().remove(&id).is_some() {
                    self.notify("serverRequest/resolved", json!({"id": id}));
                }
                None
            }
            _ = self.closed.cancelled() => {
                self.pending().remove(&id);
                None
            }
        }
    }

    /// Takes the client's answer to one of the server's requests; false when no request waits under
    /// its id (the answer is then ignored).
    pub fn answer(&self, message: &Value) -> bool {
        let Some(id) = message.get("id").and_then(Value::as_str) else { return false };
        let Some(tx) = self.pending().remove(id) else { return false };
        let result = if message.get("error").is_some() { None } else { message.get("result").cloned() };
        let _ = tx.send(result);
        true
    }

    /// The client is gone: every request waiting for it ends unanswered, and nothing more is sent.
    pub fn close(&self) {
        self.closed.cancel();
        self.pending().clear();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.is_cancelled()
    }

    /// How many of the server's requests wait for this client's answer.
    pub fn waiting(&self) -> usize {
        self.pending().len()
    }
}

/// The name of a tool kind as the protocol sends it.
pub fn kind_name(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "read",
        ToolKind::Write => "write",
        ToolKind::Command => "command",
        ToolKind::Network => "network",
        ToolKind::Interaction => "interaction",
        ToolKind::Settings => "settings",
        ToolKind::Mcp => "mcp",
    }
}

/// `{requests, developerRequests, tools, inputTokens, outputTokens, cachedTokens?, ms}`
pub fn meter_json(meter: &RunMeter) -> Value {
    let mut m = json!({
        "requests": meter.requests,
        "developerRequests": meter.developer_requests,
        "tools": meter.tools,
        "inputTokens": meter.usage.input,
        "outputTokens": meter.usage.output,
        "ms": meter.started.elapsed().as_millis() as u64,
    });
    if let Some(c) = meter.usage.cached {
        m["cachedTokens"] = json!(c);
    }
    m
}

#[derive(Default)]
struct Started {
    /// `turn/started` went out
    sent: bool,
    /// the last `turn/status` sent, so the same line is not sent again
    status: Option<Option<String>>,
}

/// The [Ui] of one turn: notifications to the peer that started it.
pub struct RpcUi {
    peer: Arc<Peer>,
    session: String,
    turn: String,
    /// fires when the turn is interrupted; a question waiting then ends unanswered
    cancel: CancellationToken,
    /// the model `turn/started` names when the reply ends before it chose one; None: this is not a
    /// reply (a compaction) and no `turn/started` is sent
    model: Option<String>,
    started: Mutex<Started>,
}

impl RpcUi {
    pub fn new(peer: Arc<Peer>, session: &str, turn: &str, cancel: CancellationToken, model: Option<String>) -> RpcUi {
        RpcUi { peer, session: session.into(), turn: turn.into(), cancel, model, started: Mutex::new(Started::default()) }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Started> {
        self.started.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn emit(&self, method: &str, mut params: Value) {
        self.flush_start();
        params["sessionId"] = json!(self.session);
        params["turnId"] = json!(self.turn);
        self.peer.notify(method, params);
    }

    fn send_start(&self, model: &str, agent: Option<&str>) {
        let mut st = self.state();
        if st.sent || self.model.is_none() {
            return;
        }
        st.sent = true;
        drop(st);
        self.peer.notify("turn/started", json!({"sessionId": self.session, "turnId": self.turn, "model": model, "agent": agent}));
    }

    /// `turn/started` before anything else of the turn, when the reply has not said which model and
    /// agent it uses yet (it failed early, or warned before choosing).
    fn flush_start(&self) {
        if let Some(model) = &self.model {
            self.send_start(model, None);
        }
    }

    /// The last notification of a turn: `turn/completed` with how it ended.
    pub fn completed(&self, outcome: &Outcome, meter: &RunMeter) {
        let (status, error) = match outcome {
            Outcome::Done => ("completed", None),
            Outcome::Cancelled => ("interrupted", None),
            Outcome::Failed(e) => ("failed", Some(e.clone())),
        };
        let mut params = json!({"status": status, "meter": meter_json(meter)});
        if let Some(e) = error {
            params["error"] = json!(e);
        }
        self.emit("turn/completed", params);
    }

    /// The approval request's params.
    fn approve_params(&self, req: &ApprovalRequest) -> Value {
        json!({
            "sessionId": self.session,
            "turnId": self.turn,
            "tool": req.tool,
            "title": req.title,
            "detail": req.detail,
            "reason": req.reason,
            "canRemember": req.can_remember,
            "kind": kind_name(req.kind),
            "outside": req.outside,
            "secret": req.secret,
            "canSave": req.always.is_some(),
        })
    }
}

/// The client's answer to `turn/approve` (anything else than a known decision is a no).
pub fn read_decision(result: Option<&Value>, can_remember: bool) -> Approval {
    read_decision_saving(result, can_remember, false)
}

/// [read_decision] where `acceptAlways` (saved, never asked again) is taken when [can_save].
pub fn read_decision_saving(result: Option<&Value>, can_remember: bool, can_save: bool) -> Approval {
    let Some(r) = result else { return Approval::No(None) };
    let reason = r.get("reason").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    match r.get("decision").and_then(Value::as_str) {
        Some("accept") => Approval::Yes,
        // a card that cannot be remembered (a command) is a plain yes
        Some("acceptForSession") if can_remember => Approval::Always,
        Some("acceptForSession") => Approval::Yes,
        Some("acceptAlways") if can_save => Approval::Saved,
        Some("acceptAlways") => Approval::Yes,
        Some("decline") => Approval::No(reason),
        _ => Approval::No(None),
    }
}

impl Ui for RpcUi {
    fn interactive(&self) -> bool {
        true
    }
    fn reply_start(&self) {}
    fn reply_info(&self, model: &str, agent: &str) {
        self.send_start(model, Some(agent));
    }
    fn title(&self, title: &str) {
        self.flush_start();
        self.peer.notify("session/title", json!({"sessionId": self.session, "title": title}));
    }
    fn page(&self, title: &str, path: &str, url: Option<&str>) {
        let mut params = json!({"title": title, "path": path});
        if let Some(u) = url {
            params["url"] = json!(u);
        }
        self.emit("turn/page", params);
    }
    fn text(&self, s: &str) {
        self.emit("turn/text", json!({"delta": s}));
    }
    fn reasoning(&self, s: &str) {
        self.emit("turn/reasoning", json!({"delta": s}));
    }
    fn reasoning_end(&self, secs: f64) {
        self.emit("turn/reasoningEnd", json!({"secs": secs}));
    }
    fn tool_start(&self, name: &str, summary: &str) {
        self.emit("turn/toolStart", json!({"name": name, "summary": summary}));
    }
    fn tool_output(&self, name: &str, line: &str) {
        self.emit("turn/toolOutput", json!({"name": name, "line": line}));
    }
    fn tool_end(&self, name: &str, ok: bool, summary: &str) {
        self.emit("turn/toolEnd", json!({"name": name, "ok": ok, "summary": summary}));
    }
    fn tool_diff(&self, name: &str, diff: &str) {
        self.emit("turn/toolDiff", json!({"name": name, "diff": diff}));
    }
    fn notice(&self, level: Level, msg: &str) {
        let level = match level {
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        };
        self.emit("turn/notice", json!({"level": level, "message": msg}));
    }
    fn status(&self, msg: Option<&str>) {
        {
            // the waiting line is set four times a second; only a change goes out
            let mut st = self.state();
            let now = msg.map(str::to_string);
            if st.status.as_ref() == Some(&now) {
                return;
            }
            st.status = Some(now);
        }
        self.emit("turn/status", json!({"message": msg}));
    }
    fn approve(&self, _req: &ApprovalRequest) -> Approval {
        // the controller asks through approve_async; nothing blocks on a client
        Approval::No(None)
    }
    fn ask(&self, _q: &Question) -> Option<String> {
        None
    }
    fn approve_async(self: Arc<Self>, req: ApprovalRequest) -> Waiting<Approval> {
        Box::pin(async move {
            self.flush_start();
            let params = self.approve_params(&req);
            let result = self.peer.request("turn/approve", params, &self.cancel).await;
            read_decision_saving(result.as_ref(), req.can_remember, req.always.is_some())
        })
    }
    fn ask_async(self: Arc<Self>, q: Question) -> Waiting<Option<String>> {
        Box::pin(async move {
            self.flush_start();
            let params = json!({
                "sessionId": self.session,
                "turnId": self.turn,
                "question": q.question,
                "options": q.options,
                "multiSelect": q.multi_select,
                "allowFreeInput": q.free(),
            });
            let result = self.peer.request("turn/ask", params, &self.cancel).await;
            result.and_then(|r| r.get("answer").and_then(Value::as_str).map(str::to_string))
        })
    }
    fn plan(&self, items: &[PlanItem]) {
        let items: Vec<Value> = items.iter().map(|i| json!({"step": i.step, "status": i.status})).collect();
        self.emit("turn/plan", json!({"items": items}));
    }
    fn shown(&self, markdown: &str) {
        self.emit("turn/shown", json!({"markdown": markdown}));
    }
    fn reply_end(&self, _meter: &RunMeter, _ok: bool) {
        // turn/completed goes out once the turn has let go of its session (see [completed])
    }
}

/// The [Ui] of a loaded session between turns: nothing is shown and nobody answers.
pub struct QuietUi;

impl Ui for QuietUi {
    fn interactive(&self) -> bool {
        false
    }
    fn text(&self, _s: &str) {}
    fn reasoning(&self, _s: &str) {}
    fn reasoning_end(&self, _secs: f64) {}
    fn tool_start(&self, _name: &str, _summary: &str) {}
    fn tool_end(&self, _name: &str, _ok: bool, _summary: &str) {}
    fn notice(&self, _level: Level, _msg: &str) {}
    fn status(&self, _msg: Option<&str>) {}
    fn approve(&self, _req: &ApprovalRequest) -> Approval {
        Approval::No(None)
    }
    fn ask(&self, _q: &Question) -> Option<String> {
        None
    }
    fn plan(&self, _items: &[PlanItem]) {}
    fn shown(&self, _markdown: &str) {}
    fn reply_end(&self, _meter: &RunMeter, _ok: bool) {}
}
