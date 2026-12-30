//! The turn methods through a [Connection], against a fake OpenAI-compatible server on 127.0.0.1.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use crate::app_server::{BUSY, Connection, Handler, PROTOCOL_VERSION};
use crate::llm::Message;
use crate::session::{Record, ReplyRecord, Session};
use crate::settings::Paths;
use crate::turns::{Registry, model_reference, outer_workspace};

/// One scripted answer of the fake model.
#[derive(Clone)]
enum Reply {
    /// these SSE chunks, then the end
    Sse(Vec<Value>),
    /// these chunks, then the connection stays open without a word more
    Hang(Vec<Value>),
}

fn text_reply(t: &str) -> Reply {
    Reply::Sse(vec![
        json!({"choices":[{"delta":{"content": t}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":3}}),
    ])
}

fn tool_reply(name: &str, args: Value) -> Reply {
    Reply::Sse(vec![
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":name,"arguments":""}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":args.to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ])
}

struct Model {
    url: String,
    bodies: Arc<Mutex<Vec<Value>>>,
}

impl Model {
    fn bodies(&self) -> Vec<Value> {
        self.bodies.lock().unwrap().clone()
    }
}

/// Serves [replies] in order (the last one again when they run out).
async fn model(replies: Vec<Reply>) -> Model {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let bodies = Arc::new(Mutex::new(vec![]));
    let seen = bodies.clone();
    tokio::spawn(async move {
        let mut n = 0usize;
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let reply = replies[n.min(replies.len() - 1)].clone();
            n += 1;
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut tmp = [0u8; 8192];
                let body_start;
                loop {
                    let k = sock.read(&mut tmp).await.unwrap_or(0);
                    if k == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..k]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        body_start = p + 4;
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf[..body_start]).to_lowercase();
                let len: usize =
                    head.lines().find_map(|l| l.strip_prefix("content-length:")).map(|v| v.trim().parse().unwrap()).unwrap_or(0);
                while buf.len() < body_start + len {
                    let k = sock.read(&mut tmp).await.unwrap_or(0);
                    if k == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..k]);
                }
                let body: Value = serde_json::from_slice(&buf[body_start..body_start + len]).unwrap_or(Value::Null);
                seen.lock().unwrap().push(body);
                let mut out = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n".to_string();
                let (chunks, hang) = match &reply {
                    Reply::Sse(c) => (c, false),
                    Reply::Hang(c) => (c, true),
                };
                for c in chunks {
                    out.push_str(&format!("data: {c}\n\n"));
                }
                if hang {
                    let _ = sock.write_all(out.as_bytes()).await;
                    let _ = sock.flush().await;
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    return;
                }
                out.push_str("data: [DONE]\n\n");
                let _ = sock.write_all(out.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    Model { url, bodies }
}

/// A home folder (settings pointing at [url]) and a working folder.
struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    /// The app's model-written titles and model-based agent choice are off here, so every request the
    /// fake model answers is one of the reply's own.
    fn new(url: &str) -> Home {
        Home::with_gui(url, "autoTitle = false\naiAgentSelection = false\n")
    }

    /// With the app's `[gui]` table [gui].
    fn with_gui(url: &str, gui: &str) -> Home {
        Home::with_settings(url, "", gui)
    }

    /// With the top-level settings [top] besides the model, and the app's `[gui]` table [gui].
    fn with_settings(url: &str, top: &str, gui: &str) -> Home {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("config")).unwrap();
        std::fs::create_dir_all(dir.path().join("work")).unwrap();
        let settings = format!(
            "model = \"fake|m1\"\n{top}[[providers]]\nid = \"fake\"\nbase_url = \"{url}\"\n[[providers.models]]\nid = \"m1\"\ncontext_tokens = 100000\n[gui]\n{gui}"
        );
        std::fs::write(dir.path().join("config/settings.toml"), settings).unwrap();
        Home { dir }
    }
    fn paths(&self) -> Paths {
        Paths { config_dir: self.dir.path().join("config"), data_dir: self.dir.path().join("data") }
    }
    fn work(&self) -> std::path::PathBuf {
        self.dir.path().join("work").canonicalize().unwrap()
    }
    fn session(&self, id: &str) -> Session {
        Session::open(&self.paths().sessions_dir(), id).unwrap()
    }
    /// The lines of session [id]'s file, as JSON.
    fn lines(&self, id: &str) -> Vec<Value> {
        let text = std::fs::read_to_string(self.paths().sessions_dir().join(format!("{id}.jsonl"))).unwrap();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
    /// The reply records of session [id], in the order written.
    fn replies(&self, id: &str) -> Vec<ReplyRecord> {
        self.lines(id)
            .into_iter()
            .filter_map(|l| match serde_json::from_value::<Record>(l) {
                Ok(Record::Reply(r)) => Some(*r),
                _ => None,
            })
            .collect()
    }
}

/// A client of the server.
struct Client {
    conn: Arc<Connection>,
    rx: mpsc::UnboundedReceiver<String>,
    next: u64,
    /// messages read while waiting for another
    kept: Vec<Value>,
}

impl Client {
    fn new(registry: Arc<Registry>, paths: Paths) -> Client {
        let (tx, rx) = mpsc::unbounded_channel();
        Client { conn: Connection::new(registry, Handler::new(paths), tx), rx, next: 0, kept: vec![] }
    }

    async fn send(&mut self, message: Value) {
        self.conn.receive(message.to_string()).await;
    }

    /// Sends a request; its id.
    async fn request(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        let id = self.next;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await;
        id
    }

    async fn read(&mut self) -> Value {
        let Ok(line) = tokio::time::timeout(Duration::from_secs(10), self.rx.recv()).await else {
            panic!("nothing came; read so far: {:#?}", self.kept);
        };
        let line = line.expect("closed");
        serde_json::from_str(&line).unwrap()
    }

    /// Reads until a message [pred] takes, keeping the others; that message.
    async fn until(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        if let Some(i) = self.kept.iter().position(&pred) {
            return self.kept.remove(i);
        }
        loop {
            let m = self.read().await;
            if pred(&m) {
                return m;
            }
            self.kept.push(m);
        }
    }

    /// The reply to request [id].
    async fn reply(&mut self, id: u64) -> Value {
        self.until(|m| m["id"] == json!(id) && m.get("method").is_none()).await
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.request(method, params).await;
        self.reply(id).await
    }

    async fn note(&mut self, method: &str) -> Value {
        self.until(|m| m["method"] == method && m.get("id").is_none()).await
    }

    /// A request from the server.
    async fn asked(&mut self, method: &str) -> Value {
        self.until(|m| m["method"] == method && m["id"].is_string()).await
    }

    async fn answer(&mut self, request: &Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": request["id"], "result": result})).await;
    }

    /// Everything a turn sent up to its `turn/completed` (which is last); what other turns sent stays
    /// to be read.
    async fn turn(&mut self, turn_id: &Value) -> Vec<Value> {
        let other = |m: &Value| m["params"]["turnId"].is_string() && m["params"]["turnId"] != *turn_id;
        let (mut out, rest): (Vec<Value>, Vec<Value>) = std::mem::take(&mut self.kept).into_iter().partition(|m| !other(m));
        self.kept = rest;
        let is_end = |m: &Value| m["method"] == "turn/completed" && m["params"]["turnId"] == *turn_id;
        if out.iter().any(is_end) {
            return out;
        }
        loop {
            let m = self.read().await;
            if other(&m) {
                self.kept.push(m);
                continue;
            }
            let end = is_end(&m);
            out.push(m);
            if end {
                return out;
            }
        }
    }

    async fn start(&mut self, params: Value) -> Value {
        let r = self.call("turn/start", params).await;
        assert!(r["result"]["turnId"].is_string(), "{r}");
        r["result"]["turnId"].clone()
    }
}

fn methods(notes: &[Value]) -> Vec<String> {
    notes.iter().filter_map(|m| m["method"].as_str().map(str::to_string)).collect()
}

fn completed(notes: &[Value]) -> &Value {
    notes.iter().rev().find(|m| m["method"] == "turn/completed").expect("no turn/completed")
}

fn last_message_text(body: &Value) -> String {
    let msgs = body["messages"].as_array().unwrap();
    let last = msgs.last().unwrap();
    match &last["content"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_streams_its_notifications_and_saves_the_session() {
    let m = model(vec![text_reply("Hello there")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let init = c.call("initialize", json!({})).await;
    assert_eq!(init["result"]["protocolVersion"], PROTOCOL_VERSION);
    assert_eq!(PROTOCOL_VERSION, 3);
    let turn = c.start(json!({"sessionId": "chat-1", "input": "hi", "cwd": home.work()})).await;
    let notes = c.turn(&turn).await;
    let ms = methods(&notes);
    assert_eq!(ms.first().map(String::as_str), Some("turn/started"), "{ms:?}");
    let started = &notes[0]["params"];
    assert_eq!(started["sessionId"], "chat-1");
    assert_eq!(started["turnId"], turn);
    assert_eq!(started["model"], "fake|m1");
    assert!(started["agent"].is_string());
    assert!(ms.contains(&"session/title".to_string()));
    let text: String = notes.iter().filter(|n| n["method"] == "turn/text").map(|n| n["params"]["delta"].as_str().unwrap()).collect();
    assert_eq!(text, "Hello there");
    let done = completed(&notes);
    assert_eq!(done["params"]["status"], "completed");
    assert_eq!(done["params"]["meter"]["requests"], 1);
    assert_eq!(done["params"]["meter"]["inputTokens"], 10);
    assert_eq!(ms.last().map(String::as_str), Some("turn/completed"));
    // every notification names the session and the turn
    for n in notes.iter().filter(|n| n["method"].as_str().is_some_and(|m| m.starts_with("turn/"))) {
        assert_eq!(n["params"]["sessionId"], "chat-1", "{n}");
        assert_eq!(n["params"]["turnId"], turn, "{n}");
    }
    // the file was made with its meta record, as the command line makes one
    let file = std::fs::read_to_string(home.paths().sessions_dir().join("chat-1.jsonl")).unwrap();
    assert!(file.lines().next().unwrap().contains("\"t\":\"meta\""), "{file}");
    assert_eq!(Session::meta_cwd(&home.paths().sessions_dir(), "chat-1").unwrap(), home.work().display().to_string());
    let s = home.session("chat-1");
    assert_eq!(s.history.len(), 2);
    assert_eq!(s.history[1].text(), "Hello there");
    // the turn's own writes are not announced to this connection, but to another one
    assert!(c.conn.changes().await.iter().all(|n| n["method"] != "sessions/changed"));
    let active = c.call("turns/active", json!({})).await;
    assert_eq!(active["result"]["turns"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_connection_hears_of_a_turns_writes() {
    let m = model(vec![text_reply("ok")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let other = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "s1", "input": "hi", "cwd": home.work()})).await;
    c.turn(&turn).await;
    assert!(c.conn.changes().await.iter().all(|n| n["method"] != "sessions/changed"));
    let notes = other.conn.changes().await;
    let changed = notes.iter().find(|n| n["method"] == "sessions/changed").expect("not announced");
    assert_eq!(changed["params"]["changed"][0]["id"], "s1");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_is_asked_of_the_client_and_its_answer_used() {
    let m = model(vec![
        tool_reply("write_file", json!({"path": "a.txt", "content": "one\n"})),
        text_reply("wrote a"),
        tool_reply("write_file", json!({"path": "b.txt", "content": "two\n"})),
        text_reply("wrote b"),
        tool_reply("write_file", json!({"path": "c.txt", "content": "three\n"})),
        text_reply("did not write c"),
    ])
    .await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());

    // accept
    let turn = c.start(json!({"sessionId": "w", "input": "write a", "cwd": home.work()})).await;
    let ask = c.asked("turn/approve").await;
    assert!(ask["id"].as_str().unwrap().starts_with('s'));
    let p = &ask["params"];
    assert_eq!(p["sessionId"], "w");
    assert_eq!(p["turnId"], turn);
    assert_eq!(p["tool"], "write_file");
    assert_eq!(p["kind"], "write");
    assert_eq!(p["canRemember"], true);
    assert_eq!(p["outside"], false);
    assert_eq!(p["secret"], false);
    assert!(p["title"].as_str().unwrap().contains("a.txt"), "{p}");
    c.answer(&ask, json!({"decision": "acceptForSession"})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    assert!(notes.iter().any(|n| n["method"] == "turn/toolEnd" && n["params"]["ok"] == true));
    assert!(notes.iter().any(|n| n["method"] == "turn/toolDiff"));
    assert_eq!(std::fs::read_to_string(home.work().join("a.txt")).unwrap(), "one\n");

    // remembered for the session: no question this time
    let turn = c.start(json!({"sessionId": "w", "input": "write b"})).await;
    let notes = c.turn(&turn).await;
    assert!(!notes.iter().any(|n| n["method"] == "turn/approve"), "{notes:?}");
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    assert_eq!(std::fs::read_to_string(home.work().join("b.txt")).unwrap(), "two\n");

    // a new session asks again; declined with a reason the model is told
    let turn = c.start(json!({"sessionId": "w2", "input": "write c", "cwd": home.work()})).await;
    let ask = c.asked("turn/approve").await;
    c.answer(&ask, json!({"decision": "decline", "reason": "not now"})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    assert!(!home.work().join("c.txt").exists());
    let bodies = m.bodies();
    assert!(last_message_text(bodies.last().unwrap()).contains("The user declined. Reason: not now"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_error_answer_or_a_malformed_one_is_a_no() {
    let m = model(vec![tool_reply("write_file", json!({"path": "a.txt", "content": "x"})), text_reply("ok")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "e", "input": "go", "cwd": home.work()})).await;
    let ask = c.asked("turn/approve").await;
    // an answer to an id nobody waits for is ignored
    c.send(json!({"jsonrpc": "2.0", "id": "s999", "result": {"decision": "accept"}})).await;
    c.send(json!({"jsonrpc": "2.0", "id": ask["id"], "error": {"code": -1, "message": "no"}})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    assert!(!home.work().join("a.txt").exists());
    assert_eq!(crate::rpc_ui::read_decision(Some(&json!({"decision": "maybe"})), true), crate::ui::Approval::No(None));
    // "always" is saved only where the card offered it
    let always = json!({"decision": "acceptAlways"});
    assert_eq!(crate::rpc_ui::read_decision_saving(Some(&always), false, true), crate::ui::Approval::Saved);
    assert_eq!(crate::rpc_ui::read_decision_saving(Some(&always), false, false), crate::ui::Approval::Yes);
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_user_is_a_question_to_the_client() {
    let m = model(vec![tool_reply("ask_user", json!({"question": "Which colour?", "options": ["red", "blue"]})), text_reply("blue it is")])
        .await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    let turn = c.start(json!({"sessionId": "q", "input": "pick", "cwd": home.work()})).await;
    let ask = c.asked("turn/ask").await;
    assert_eq!(ask["params"]["question"], "Which colour?");
    assert_eq!(ask["params"]["options"], json!(["red", "blue"]));
    assert_eq!((ask["params"]["multiSelect"].clone(), ask["params"]["allowFreeInput"].clone()), (json!(false), json!(true)));
    assert_eq!(ask["params"]["turnId"], turn);
    c.answer(&ask, json!({"answer": "blue"})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    assert!(last_message_text(m.bodies().last().unwrap()).contains("The user answered: blue"));
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_user_with_several_choices_says_so_to_the_client() {
    let call = json!({"title": "Which?", "options": ["a", "b", "c"], "multi_select": true, "allow_free_input": false});
    let m = model(vec![tool_reply("ask_user", call), text_reply("ok")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    let turn = c.start(json!({"sessionId": "q2", "input": "pick", "cwd": home.work()})).await;
    let ask = c.asked("turn/ask").await;
    assert_eq!(ask["params"]["question"], "Which?", "the app's name for the question is read too");
    assert_eq!((ask["params"]["multiSelect"].clone(), ask["params"]["allowFreeInput"].clone()), (json!(true), json!(false)));
    c.answer(&ask, json!({"answer": "a, c"})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    assert!(last_message_text(m.bodies().last().unwrap()).contains("The user answered: a, c"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_while_streaming_keeps_the_partial_text() {
    let m = model(vec![Reply::Hang(vec![json!({"choices":[{"delta":{"content": "partial words"}}]})])]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "i", "input": "go", "cwd": home.work()})).await;
    c.note("turn/text").await;
    let r = c.call("turn/interrupt", json!({"sessionId": "i"})).await;
    assert_eq!(r["result"]["interrupted"], true);
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "interrupted");
    let s = home.session("i");
    assert!(s.history.last().unwrap().text().ends_with("(stopped here)"), "{:?}", s.history);
    assert_eq!(home.replies("i").last().unwrap().status, "interrupted");
    // nothing runs now
    let r = c.call("turn/interrupt", json!({"sessionId": "i"})).await;
    assert_eq!(r["result"]["interrupted"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_while_waiting_for_an_approval_resolves_the_request() {
    let m = model(vec![tool_reply("write_file", json!({"path": "a.txt", "content": "x"})), text_reply("ok")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "ia", "input": "go", "cwd": home.work()})).await;
    let ask = c.asked("turn/approve").await;
    // a second turn in the same session is refused while this one runs
    let busy = c.call("turn/start", json!({"sessionId": "ia", "input": "again"})).await;
    assert_eq!(busy["error"]["code"], BUSY);
    let busy = c.call("session/compact", json!({"sessionId": "ia"})).await;
    assert_eq!(busy["error"]["code"], BUSY);
    let active = c.call("turns/active", json!({})).await;
    assert_eq!(active["result"]["turns"], json!([{"sessionId": "ia", "turnId": turn}]));
    let r = c.call("turn/interrupt", json!({"sessionId": "ia"})).await;
    assert_eq!(r["result"]["interrupted"], true);
    let resolved = c.note("serverRequest/resolved").await;
    assert_eq!(resolved["params"]["id"], ask["id"]);
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "interrupted");
    assert!(!home.work().join("a.txt").exists());
    assert_eq!(c.conn.waiting(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_connection_interrupts_its_turns() {
    let m = model(vec![tool_reply("write_file", json!({"path": "a.txt", "content": "x"})), text_reply("ok")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    c.start(json!({"sessionId": "cl", "input": "go", "cwd": home.work()})).await;
    c.asked("turn/approve").await;
    assert_eq!(reg.active().len(), 1);
    c.conn.close();
    assert!(reg.wait_idle(Duration::from_secs(10)).await);
    assert!(!home.work().join("a.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn steered_text_is_read_between_tool_rounds() {
    let m = model(vec![tool_reply("write_file", json!({"path": "a.txt", "content": "x"})), text_reply("ok, also that")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    // nothing runs: not queued
    let r = c.call("turn/steer", json!({"sessionId": "st", "text": "hello"})).await;
    assert_eq!(r["result"]["queued"], false);
    let turn = c.start(json!({"sessionId": "st", "input": "write a", "cwd": home.work()})).await;
    let ask = c.asked("turn/approve").await;
    let r = c.call("turn/steer", json!({"sessionId": "st", "text": "and say hi"})).await;
    assert_eq!(r["result"]["queued"], true);
    c.answer(&ask, json!({"decision": "accept"})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    let bodies = m.bodies();
    assert_eq!(bodies.len(), 2);
    // the second request: the tool result, then the steered text as the user's message
    let msgs = bodies[1]["messages"].as_array().unwrap();
    assert_eq!(msgs[msgs.len() - 2]["role"], "tool");
    assert_eq!(msgs[msgs.len() - 1]["role"], "user");
    assert_eq!(msgs[msgs.len() - 1]["content"], "and say hi");
}

#[tokio::test(flavor = "multi_thread")]
async fn steered_text_before_the_end_gets_its_own_answer() {
    let m =
        model(vec![tool_reply("write_file", json!({"path": "a.txt", "content": "x"})), text_reply("first"), text_reply("second")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    let turn = c.start(json!({"sessionId": "st2", "input": "go", "cwd": home.work()})).await;
    let ask = c.asked("turn/approve").await;
    c.answer(&ask, json!({"decision": "decline"})).await;
    // queued while the tool round ends: read after it, or before the reply ends; either way in this turn
    let _ = c.call("turn/steer", json!({"sessionId": "st2", "text": "one more thing"})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    let bodies = m.bodies();
    assert!(bodies.iter().any(|b| last_message_text(b) == "one more thing"), "{bodies:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_sessions_run_at_once() {
    let write = tool_reply("write_file", json!({"path": "x.txt", "content": "x"}));
    let m = model(vec![write.clone(), write, text_reply("done")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let t1 = c.start(json!({"sessionId": "p1", "input": "go", "cwd": home.work()})).await;
    let t2 = c.start(json!({"sessionId": "p2", "input": "go", "cwd": home.work()})).await;
    // both wait for an answer at the same time
    let a1 = c.asked("turn/approve").await;
    let a2 = c.asked("turn/approve").await;
    assert_ne!(a1["id"], a2["id"]);
    let sessions: Vec<&Value> = vec![&a1["params"]["sessionId"], &a2["params"]["sessionId"]];
    assert!(sessions.contains(&&json!("p1")) && sessions.contains(&&json!("p2")));
    assert_eq!(reg.active().len(), 2);
    c.answer(&a2, json!({"decision": "decline"})).await;
    c.answer(&a1, json!({"decision": "decline"})).await;
    let n1 = c.turn(&t1).await;
    assert_eq!(completed(&n1)["params"]["status"], "completed");
    let n2 = c.turn(&t2).await;
    assert_eq!(completed(&n2)["params"]["status"], "completed");
    // one set of MCP servers for the process
    assert_eq!(reg.mcp.sets().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn regenerate_replaces_the_last_reply_and_continue_goes_on() {
    let m = model(vec![text_reply("first answer"), text_reply("second answer"), text_reply(" and the rest")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    let turn = c.start(json!({"sessionId": "rg", "input": "question", "cwd": home.work()})).await;
    c.turn(&turn).await;
    let turn = c.start(json!({"sessionId": "rg", "mode": "regenerate"})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    let s = home.session("rg");
    assert_eq!(s.history.len(), 2, "{:?}", s.history);
    assert_eq!(s.history[0].text(), "question");
    assert_eq!(s.history[1].text(), "second answer");
    // the request for it ended with the user's message
    let bodies = m.bodies();
    assert_eq!(last_message_text(&bodies[1]), "question");

    let turn = c.start(json!({"sessionId": "rg", "mode": "continue"})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    let s = home.session("rg");
    assert_eq!(s.history.last().unwrap().text(), " and the rest");
    assert!(last_message_text(&m.bodies()[2]).contains("Continue your previous reply"));
    // regenerating after a continue goes back to the user's own message
    let turn = c.start(json!({"sessionId": "rg", "mode": "regenerate"})).await;
    c.turn(&turn).await;
    let s = home.session("rg");
    assert_eq!(s.history.len(), 2);
    assert!(matches!(&s.history[0], Message::User { content, .. } if content == "question"));
}

#[tokio::test(flavor = "multi_thread")]
async fn turn_start_checks_its_params() {
    let m = model(vec![text_reply("x")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let bad = |r: &Value| r["error"]["code"] == json!(-32602);
    assert!(bad(&c.call("turn/start", json!({"sessionId": "Bad Id", "input": "x"})).await));
    assert!(bad(&c.call("turn/start", json!({"sessionId": "ok", "input": "  "})).await));
    assert!(bad(&c.call("turn/start", json!({"sessionId": "ok", "input": "x", "model": "nope/m"})).await));
    assert!(bad(&c.call("turn/start", json!({"sessionId": "ok", "input": "x", "model": "no-slash"})).await));
    assert!(bad(&c.call("turn/start", json!({"sessionId": "ok", "input": "x", "agent": "nobody"})).await));
    assert!(bad(&c.call("turn/start", json!({"sessionId": "ok", "input": "x", "mode": "again"})).await));
    assert!(bad(&c.call("turn/start", json!({"sessionId": "ok", "input": "x", "keepModel": "no"})).await));
    assert!(bad(&c.call("turn/start", json!({"sessionId": "ok", "input": "x", "thinking": "yes"})).await));
    assert!(bad(&c.call("turn/start", json!({"sessionId": "ok", "input": "x", "images": ["http://a/b.png"]})).await));
    assert!(bad(&c.call("turn/start", json!({"sessionId": "ok", "input": "x", "cwd": "/no/such/folder"})).await));
    assert!(bad(&c.call("session/compact", json!({"sessionId": "missing"})).await));
    assert!(reg.sessions().is_empty());
    assert_eq!(model_reference("fake/org/model"), Some("fake|org/model".into()));
    assert_eq!(model_reference("fake|m1"), Some("fake|m1".into()));
    assert_eq!(model_reference("/m"), None);
    // a model override and an image go into the request
    let png = "data:image/png;base64,iVBORw0KGgo=";
    let turn = c
        .start(json!({"sessionId": "ok", "input": "look", "images": [png], "model": "fake/m2", "agent": "general", "cwd": home.work()}))
        .await;
    let notes = c.turn(&turn).await;
    assert_eq!(notes[0]["params"]["model"], "fake|m2");
    assert_eq!(notes[0]["params"]["agent"], "general");
    let body = &m.bodies()[0];
    assert_eq!(body["model"], "m2");
    assert!(body.to_string().contains(png));
    // the override was for that turn only
    let turn = c.start(json!({"sessionId": "ok", "input": "again"})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(notes[0]["params"]["model"], "fake|m1");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_session_is_dropped() {
    let m = model(vec![text_reply("x")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::with_idle(home.paths(), Duration::from_millis(100));
    let mut c = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "idle", "input": "x", "cwd": home.work()})).await;
    c.turn(&turn).await;
    assert_eq!(reg.sessions(), vec!["idle".to_string()]);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(reg.sessions().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_is_compacted_on_request() {
    let m = model(vec![text_reply("a"), text_reply("b"), text_reply("SUMMARY OF EARLIER")]).await;
    let home = Home::new(&m.url);
    let mut settings = std::fs::read_to_string(home.paths().settings_file()).unwrap();
    settings = settings.replacen("[[providers]]", "[compaction]\nkeep_turns = 1\n\n[[providers]]", 1);
    std::fs::write(home.paths().settings_file(), settings).unwrap();
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    for input in ["one", "two"] {
        let turn = c.start(json!({"sessionId": "cp", "input": input, "cwd": home.work()})).await;
        c.turn(&turn).await;
    }
    let r = c.call("session/compact", json!({"sessionId": "cp"})).await;
    assert_eq!(r["result"], json!({}), "{r}");
    let s = home.session("cp");
    assert!(s.history.iter().any(|m| m.text().contains("SUMMARY OF EARLIER")), "{:?}", s.history);
    assert_eq!(s.history.last().unwrap().text(), "b");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_demo_model_answers_without_a_network() {
    let home = Home::new("http://127.0.0.1:9/v1");
    std::fs::write(home.paths().settings_file(), "model = \"demo|arce-demo\"\n").unwrap();
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    let turn = c.start(json!({"sessionId": "demo", "input": "hi", "cwd": home.work()})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    assert!(notes.iter().any(|n| n["method"] == "turn/text" && n["params"]["delta"].as_str().unwrap().contains("demo model")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shown_page_and_a_model_written_title_reach_the_client() {
    let m = model(vec![
        tool_reply("show", json!({"html": "<p>hello</p>", "title": "Greeting"})),
        text_reply("It is on the screen."),
        text_reply("Greeting page"),
    ])
    .await;
    let home = Home::with_gui(&m.url, "aiAgentSelection = false\n");
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "p1", "input": "show me a greeting page", "cwd": home.work()})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed", "{notes:#?}");
    let page = notes.iter().find(|n| n["method"] == "turn/page").expect("no turn/page");
    assert_eq!(page["params"]["title"], "Greeting");
    assert_eq!(page["params"]["turnId"], turn);
    let path = std::path::PathBuf::from(page["params"]["path"].as_str().unwrap());
    assert!(path.starts_with(home.paths().sessions_dir().join("p1").join("pages")), "{path:?}");
    assert!(std::fs::read_to_string(&path).unwrap().contains("<p>hello</p>"));
    // the reply's record keeps the page and the tool run, for a reader that opens the session later
    let reply = &home.replies("p1")[0];
    assert_eq!(reply.blocks.len(), 1, "{reply:?}");
    let shown = reply.blocks[0].page.as_ref().unwrap();
    assert_eq!((shown.title.as_str(), shown.path.as_str()), ("Greeting", path.to_str().unwrap()));
    assert_eq!(reply.blocks[0].after_chars, 0);
    assert_eq!(reply.tools.len(), 1);
    assert_eq!(reply.tools[0].name, "show");
    assert!(reply.tools[0].ok);
    // the placeholder title comes during the turn, the model's after its end
    let placeholder = notes.iter().find(|n| n["method"] == "session/title").expect("no placeholder title");
    assert_eq!(placeholder["params"]["title"], "show me a greeting page");
    let titled = c.until(|n| n["method"] == "session/title" && n["params"]["title"] == "Greeting page").await;
    assert_eq!(titled["params"]["sessionId"], "p1");
    assert!(titled["params"].get("turnId").is_none());
    assert_eq!(m.bodies().len(), 3);
    assert_eq!(home.session("p1").title, "Greeting page");
    // the title is written once: the next reply asks for none
    let turn = c.start(json!({"sessionId": "p1", "input": "thanks", "cwd": home.work()})).await;
    c.turn(&turn).await;
    assert_eq!(m.bodies().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_picks_the_agent_when_the_words_leave_it_open() {
    let m = model(vec![text_reply(r#"{"agent": "research"}"#), text_reply("Tea came from China.")]).await;
    let home = Home::with_gui(&m.url, "autoTitle = false\n");
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let input = "I would like to know more about the history of tea";
    assert!(crate::agents::is_ambiguous(input, false));
    let turn = c.start(json!({"sessionId": "a1", "input": input, "cwd": home.work()})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    let started = notes.iter().find(|n| n["method"] == "turn/started").unwrap();
    assert_eq!(started["params"]["agent"], "research");
    let bodies = m.bodies();
    assert_eq!(bodies.len(), 2);
    // the router's request has no tools and asks for the answer's shape
    assert!(bodies[0].get("tools").is_none());
    assert_eq!(bodies[0]["response_format"]["type"], "json_schema");
    assert_eq!(home.session("a1").history[1].text(), "Tea came from China.");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_turn_records_who_answered_and_what_it_used() {
    let m = model(vec![text_reply("Hello there"), text_reply("Again"), text_reply("Third")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "r1", "input": "hi", "cwd": home.work()})).await;
    let notes = c.turn(&turn).await;
    let agent = notes[0]["params"]["agent"].as_str().unwrap().to_string();
    let turn = c.start(json!({"sessionId": "r1", "input": "more", "model": "fake/m1"})).await;
    c.turn(&turn).await;
    // a model for this turn only: the conversation keeps none
    let turn = c.start(json!({"sessionId": "r1", "input": "once", "model": "fake/m1", "keepModel": false})).await;
    c.turn(&turn).await;
    let replies = home.replies("r1");
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[2].model_ref, Some(None));
    let first = &replies[0];
    assert_eq!((first.turn, first.status.as_str(), first.error.as_deref()), (1, "completed", None));
    assert_eq!((first.provider.as_str(), first.model.as_str()), ("fake", "m1"));
    assert_eq!(first.agent, agent, "the agent turn/started named");
    assert_eq!(first.agent_name, crate::agents::by_id(&agent).unwrap().name);
    assert_eq!(first.model_ref, Some(None), "no model asked for: the conversation follows the model in use");
    assert_eq!((first.usage.requests, first.usage.tools, first.usage.input_tokens, first.usage.output_tokens), (1, 0, 10, 3));
    assert_eq!(first.usage.cached_tokens, None);
    assert!(first.thinking_secs >= 0.0);
    let started = chrono::DateTime::parse_from_rfc3339(&first.started).unwrap();
    assert!(chrono::DateTime::parse_from_rfc3339(&first.ended).unwrap() >= started);
    assert_eq!(replies[1].turn, 2);
    assert_eq!(replies[1].model_ref, Some(Some("fake|m1".into())));
    // each comes after its turn's messages, and says `ref` even when it is null
    let lines = home.lines("r1");
    let kinds: Vec<&str> = lines.iter().map(|l| l["t"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["meta", "turn", "title", "msg", "msg", "reply", "turn", "msg", "msg", "reply", "turn", "msg", "msg", "reply"]);
    assert!(lines[5].as_object().unwrap().contains_key("ref") && lines[5]["ref"].is_null(), "{}", lines[5]);
    assert_eq!(lines[5]["usage"]["input_tokens"], 10);
    // the session reads as before
    assert_eq!(home.session("r1").history.len(), 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_reply_is_recorded_with_its_error() {
    let home = Home::new("http://127.0.0.1:1/v1");
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "f1", "input": "hi", "cwd": home.work()})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "failed");
    let reply = home.replies("f1").pop().unwrap();
    assert_eq!(reply.status, "failed");
    assert_eq!(reply.error.as_deref(), completed(&notes)["params"]["error"].as_str());
    assert_eq!((reply.provider.as_str(), reply.model.as_str()), ("fake", "m1"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_written_title_follows_title_max_chars() {
    let m = model(vec![text_reply("Hello there"), text_reply("Greeting")]).await;
    // the app's own length is not read for titles any more
    let home = Home::with_settings(&m.url, "title_max_chars = 25\n", "aiAgentSelection = false\ntitleMaxChars = 9\n");
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "t1", "input": "a question that is longer than the limit", "cwd": home.work()})).await;
    let notes = c.turn(&turn).await;
    let placeholder = notes.iter().find(|n| n["method"] == "session/title").expect("no placeholder title");
    assert_eq!(placeholder["params"]["title"], "a question that is longer…");
    c.until(|n| n["method"] == "session/title" && n["params"]["title"] == "Greeting").await;
    let bodies = m.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[1].to_string().contains("At most 25 characters"), "{}", bodies[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_can_say_whether_the_model_thinks() {
    let m = model(vec![text_reply("ok")]).await;
    let home = Home::new(&m.url);
    let settings = format!(
        "model = \"fake|m1\"\nthinking = false\neffort = 0.5\n[[providers]]\nid = \"fake\"\nbase_url = \"{}\"\n[[providers.models]]\nid = \"m1\"\ncontext_tokens = 100000\n[providers.models.thinking]\nformat = \"deepseek\"\nmanual = true\n[gui]\nautoTitle = false\naiAgentSelection = false\n",
        m.url
    );
    std::fs::write(home.paths().config_dir.join("settings.toml"), settings).unwrap();
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let turn = c.start(json!({"sessionId": "t", "input": "hi", "cwd": home.work(), "thinking": true})).await;
    c.turn(&turn).await;
    // the next turn says nothing, so the settings decide again
    let turn = c.start(json!({"sessionId": "t", "input": "again", "cwd": home.work()})).await;
    c.turn(&turn).await;
    let bodies = m.bodies();
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0]["thinking"]["type"], "enabled", "{}", bodies[0]);
    assert_eq!(bodies[1]["thinking"]["type"], "disabled", "{}", bodies[1]);
}

#[test]
fn the_linux_view_of_the_workspace_is_the_apps_real_folder() {
    let ws = std::path::Path::new("/data/user/0/ai.arce.app/files/workspace");
    assert_eq!(outer_workspace("/workspace", ws).as_deref(), Some(ws));
    assert_eq!(outer_workspace("/workspace/proj/a", ws), Some(ws.join("proj/a")));
    assert_eq!(outer_workspace("/workspaces", ws), None);
    assert_eq!(outer_workspace("/home/me", ws), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_puts_back_the_files_of_the_last_turn_and_tells_the_model() {
    let m = model(vec![tool_reply("write_file", json!({"path": "a.txt", "content": "new\n"})), text_reply("wrote it")]).await;
    let home = Home::with_settings(&m.url, "mode = \"yolo\"\n", "autoTitle = false\naiAgentSelection = false\n");
    std::fs::write(home.work().join("a.txt"), "old\n").unwrap();
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    // a session without a file has nothing to undo
    assert_eq!(c.call("session/undo", json!({"sessionId": "u"})).await["error"]["code"], crate::app_server::INVALID_PARAMS);
    let turn = c.start(json!({"sessionId": "u", "input": "change a", "cwd": home.work()})).await;
    c.turn(&turn).await;
    assert_eq!(std::fs::read_to_string(home.work().join("a.txt")).unwrap(), "new\n");
    let r = c.call("session/undo", json!({"sessionId": "u"})).await;
    assert_eq!(r["result"]["undone"], true, "{r}");
    assert_eq!(r["result"]["turn"], 1);
    assert_eq!(r["result"]["files"], json!(["a.txt"]));
    assert_eq!(std::fs::read_to_string(home.work().join("a.txt")).unwrap(), "old\n");
    // the model is told in the session
    let s = home.session("u");
    assert!(s.history.last().unwrap().text().contains("undid the file changes of turn 1"), "{:?}", s.history);
    // once undone, nothing is left
    let again = c.call("session/undo", json!({"sessionId": "u"})).await;
    assert_eq!(again["result"], json!({"undone": false, "turn": null, "files": []}));
    // its own write is not announced to the connection that asked
    assert!(c.conn.changes().await.iter().all(|n| n["method"] != "sessions/changed"));
    assert_eq!(c.call("turns/active", json!({})).await["result"]["turns"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_context_of_a_session_is_counted_as_context_counts_it() {
    let m = model(vec![text_reply("Hello there, a reply of some length")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    // a new conversation: counted, and no file is made
    let fresh = c.call("session/context", json!({"sessionId": "cx", "input": "hello", "cwd": home.work()})).await;
    let r = &fresh["result"];
    assert_eq!(r["model"], "fake|m1", "{fresh}");
    assert_eq!(r["context"], 100000);
    assert_eq!(r["conversation"], 0);
    assert!(r["instructions"].as_u64().unwrap() > 0);
    assert!(r["tools"].as_u64().unwrap() > 0);
    assert!(r["input"].as_u64().unwrap() > 0);
    let sum: u64 = ["instructions", "tools", "conversation", "input"].iter().map(|k| r[k].as_u64().unwrap()).sum();
    assert_eq!(r["total"].as_u64().unwrap(), sum);
    assert!(r["line"].as_str().unwrap().starts_with('~'), "{r}");
    assert!(!home.paths().sessions_dir().join("cx.jsonl").exists());
    // after a turn the conversation counts (the loaded controller is asked)
    let turn = c.start(json!({"sessionId": "cx", "input": "hello", "cwd": home.work()})).await;
    c.turn(&turn).await;
    let after = c.call("session/context", json!({"sessionId": "cx"})).await;
    assert!(after["result"]["conversation"].as_u64().unwrap() > 0, "{after}");
    assert_eq!(after["result"]["input"], 0);
    // without a session, and with a model that does not exist
    let none = c.call("session/context", json!({"cwd": home.work(), "model": "nope/x"})).await;
    assert!(none["result"]["error"].is_string(), "{none}");
    assert_eq!(c.call("session/context", json!({"sessionId": "Bad"})).await["error"]["code"], crate::app_server::INVALID_PARAMS);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_can_say_what_the_tools_may_do_without_asking() {
    let m = model(vec![
        tool_reply("write_file", json!({"path": "a.txt", "content": "x"})),
        text_reply("wrote it"),
        tool_reply("write_file", json!({"path": "b.txt", "content": "y"})),
        text_reply("asked first"),
    ])
    .await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    assert_eq!(
        c.call("turn/start", json!({"sessionId": "pm", "input": "x", "permissionMode": "careful"})).await["error"]["code"],
        crate::app_server::INVALID_PARAMS
    );
    // auto-edit: the file is written without a question
    let turn = c.start(json!({"sessionId": "pm", "input": "write a", "cwd": home.work(), "permissionMode": "auto-edit"})).await;
    let notes = c.turn(&turn).await;
    assert!(!notes.iter().any(|n| n["method"] == "turn/approve"), "{notes:?}");
    assert_eq!(std::fs::read_to_string(home.work().join("a.txt")).unwrap(), "x");
    // the next turn without it asks again (the settings say ask)
    let turn = c.start(json!({"sessionId": "pm", "input": "write b"})).await;
    let ask = c.asked("turn/approve").await;
    c.answer(&ask, json!({"decision": "decline"})).await;
    c.turn(&turn).await;
    assert!(!home.work().join("b.txt").exists());
    // plan: the writing tools are not offered at all
    let turn = c.start(json!({"sessionId": "pm", "input": "plan it", "permissionMode": "plan"})).await;
    c.turn(&turn).await;
    let bodies = m.bodies();
    let names = |b: &Value| -> Vec<String> {
        b["tools"]
            .as_array()
            .map(|t| t.iter().filter_map(|t| t["function"]["name"].as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    };
    assert!(names(&bodies[0]).contains(&"write_file".to_string()), "{:?}", names(&bodies[0]));
    assert!(!names(bodies.last().unwrap()).contains(&"write_file".to_string()), "plan mode offers no write_file");
}

#[tokio::test(flavor = "multi_thread")]
async fn approvals_for_a_session_are_listed_and_taken_back() {
    let m = model(vec![
        tool_reply("write_file", json!({"path": "a.txt", "content": "x"})),
        text_reply("wrote a"),
        tool_reply("write_file", json!({"path": "b.txt", "content": "y"})),
        text_reply("asked again"),
    ])
    .await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    // nothing loaded yet
    assert_eq!(c.call("session/approvals", json!({"sessionId": "ap"})).await["result"], json!({"tools": []}));
    let turn = c.start(json!({"sessionId": "ap", "input": "write a", "cwd": home.work()})).await;
    let ask = c.asked("turn/approve").await;
    c.answer(&ask, json!({"decision": "acceptForSession"})).await;
    c.turn(&turn).await;
    assert_eq!(c.call("session/approvals", json!({"sessionId": "ap"})).await["result"], json!({"tools": ["write_file"]}));
    assert_eq!(c.call("session/revoke", json!({"sessionId": "ap", "tools": ["run_command"]})).await["result"], json!({"revoked": []}));
    assert_eq!(c.call("session/revoke", json!({"sessionId": "ap"})).await["result"], json!({"revoked": ["write_file"]}));
    assert_eq!(c.call("session/approvals", json!({"sessionId": "ap"})).await["result"], json!({"tools": []}));
    // taken back: the next write asks again
    let turn = c.start(json!({"sessionId": "ap", "input": "write b"})).await;
    let ask = c.asked("turn/approve").await;
    assert_eq!(ask["params"]["tool"], "write_file");
    c.answer(&ask, json!({"decision": "decline"})).await;
    c.turn(&turn).await;
    assert_eq!(
        c.call("session/revoke", json!({"sessionId": "ap", "tools": "x"})).await["error"]["code"],
        crate::app_server::INVALID_PARAMS
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn doctor_says_what_ainum_doctor_says() {
    let m = model(vec![text_reply("x")]).await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    let r = c.call("doctor", json!({"cwd": home.work()})).await;
    let checks = r["result"]["checks"].as_array().unwrap_or_else(|| panic!("{r}")).clone();
    let has = |level: &str, text: &str| checks.iter().any(|c| c["level"] == level && c["text"].as_str().unwrap().contains(text));
    assert!(has("ok", "Settings loaded"), "{checks:?}");
    assert!(has("info", "Model fake|m1"), "{checks:?}");
    assert!(has("warn", "fake: no key"), "{checks:?}");
    assert!(has("info", "Sessions 0"), "{checks:?}");
    assert!(!checks.iter().any(|c| c["text"].as_str().unwrap().contains("/models")), "no ping: nothing is asked of the providers");
    // with ping, each provider's model list is asked for (the fake answers no list)
    let r = c.call("doctor", json!({"cwd": home.work(), "ping": true})).await;
    let checks = r["result"]["checks"].as_array().unwrap().clone();
    assert!(
        checks.iter().any(|c| c["text"].as_str().unwrap().starts_with("fake: ") && c["text"] != "fake: no key (ainum secrets set fake)"),
        "{checks:?}"
    );
    // a settings file that is not TOML is an error, and nothing else is said
    std::fs::write(home.paths().settings_file(), "model = ").unwrap();
    let r = c.call("doctor", json!({"cwd": home.work()})).await;
    let checks = r["result"]["checks"].as_array().unwrap().clone();
    assert_eq!(checks.last().unwrap()["level"], "error", "{checks:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_can_add_working_folders_for_that_turn() {
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("notes.txt"), "notes").unwrap();
    let folder = other.path().canonicalize().unwrap();
    let file = folder.join("notes.txt").display().to_string();
    let m = model(vec![
        tool_reply("read_file", json!({"path": file})),
        text_reply("read it"),
        tool_reply("read_file", json!({"path": file})),
        text_reply("asked first"),
    ])
    .await;
    let home = Home::new(&m.url);
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg.clone(), home.paths());
    assert_eq!(
        c.call("turn/start", json!({"sessionId": "ad", "input": "x", "addDirs": ["/no/such/folder"]})).await["error"]["code"],
        crate::app_server::INVALID_PARAMS
    );
    // with the folder added, reading in it does not ask
    let turn = c.start(json!({"sessionId": "ad", "input": "read", "cwd": home.work(), "addDirs": [folder.display().to_string()]})).await;
    let notes = c.turn(&turn).await;
    assert!(!notes.iter().any(|n| n["method"] == "turn/approve"), "{notes:?}");
    assert_eq!(completed(&notes)["params"]["status"], "completed");
    // the next turn without it asks again: the folder was for that turn
    let turn = c.start(json!({"sessionId": "ad", "input": "read again"})).await;
    let ask = c.asked("turn/approve").await;
    assert_eq!(ask["params"]["outside"], true);
    c.answer(&ask, json!({"decision": "decline"})).await;
    c.turn(&turn).await;
}

/// A stdio MCP server `t` with one tool, `echo`, that answers `pong`: the settings lines that start it
/// (trusted, so a call does not ask), with [extra] added to its table. The folder holds its script.
#[cfg(unix)]
fn echo_server(extra: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("server.sh");
    std::fs::write(
        &script,
        r#"while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"capabilities":{}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","description":"Echo text back","inputSchema":{"type":"object","properties":{"text":{"type":"string"}}}}]}}\n' "$id" ;;
    *'"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"pong"}]}}\n' "$id" ;;
  esac
done
"#,
    )
    .unwrap();
    let lines = format!(
        "[[mcp.servers]]\nid = \"t\"\ncommand = \"sh\"\nargs = [\"{}\"]\nenabled = true\ntrusted_tools = [\"echo\"]\n{extra}\n",
        script.display()
    );
    (dir, lines)
}

/// The names of the tools a request sent.
#[cfg(unix)] // used by the tests that run an MCP server through sh
fn tool_names(body: &Value) -> Vec<String> {
    body["tools"].as_array().into_iter().flatten().filter_map(|t| t["function"]["name"].as_str().map(str::to_string)).collect()
}

/// The system message of a request.
#[cfg(unix)] // used by the tests that run an MCP server through sh
fn system_text(body: &Value) -> String {
    body["messages"][0]["content"].as_str().unwrap_or("").to_string()
}

/// The answers of the tools in the last request, in order.
#[cfg(unix)] // used by the tests that run an MCP server through sh
fn tool_answers(body: &Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .collect()
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_held_back_tool_is_named_in_the_instructions_and_sent_in_full_once_tool_search_loads_it() {
    let m = model(vec![
        tool_reply("tool_search", json!({"query": "echo"})),
        tool_reply("mcp_t__echo", json!({"text": "hi"})),
        text_reply("done"),
        text_reply("again"),
        text_reply("SUMMARY OF EARLIER"),
    ])
    .await;
    let (_server, mcp) = echo_server("");
    let home =
        Home::with_settings(&m.url, &format!("[compaction]\nkeep_turns = 1\n\n{mcp}"), "autoTitle = false\naiAgentSelection = false\n");
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    let turn = c.start(json!({"sessionId": "od", "input": "echo something", "cwd": home.work()})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed", "{notes:#?}");
    let bodies = m.bodies();
    // the first request names it only, and offers the search
    let first = tool_names(&bodies[0]);
    assert!(first.contains(&"tool_search".to_string()) && first.contains(&"mcp_call".to_string()), "{first:?}");
    assert!(!first.contains(&"mcp_t__echo".to_string()) && !first.contains(&"show".to_string()), "{first:?}");
    assert!(first.contains(&"read_file".to_string()), "{first:?}");
    let system = system_text(&bodies[0]);
    assert!(system.contains("# Tools to load first") && system.contains("\n- mcp_t__echo: Echo text back"), "{system}");
    // the search answers with the tool, and the next request sends it in full
    let answer = &tool_answers(&bodies[1])[0];
    assert!(answer.contains("- mcp_t__echo — Echo text back\n  parameters: text (string)"), "{answer}");
    assert!(tool_names(&bodies[1]).contains(&"mcp_t__echo".to_string()));
    assert_eq!(system_text(&bodies[1]), system, "the instructions stay the same");
    assert_eq!(tool_answers(&bodies[2]).last().unwrap(), "pong");
    // kept with the session: the next turn (and a resumed conversation) still sends it
    assert_eq!(home.session("od").loaded, ["mcp_t__echo"]);
    let turn = c.start(json!({"sessionId": "od", "input": "more"})).await;
    c.turn(&turn).await;
    assert!(tool_names(&m.bodies()[3]).contains(&"mcp_t__echo".to_string()));
    // a compaction forgets it: the model searches again
    let r = c.call("session/compact", json!({"sessionId": "od"})).await;
    assert_eq!(r["result"], json!({}), "{r}");
    let s = home.session("od");
    assert!(s.history.iter().any(|m| m.text().contains("SUMMARY OF EARLIER")));
    assert!(s.loaded.is_empty(), "{:?}", s.loaded);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_held_back_tool_called_by_its_name_runs_and_is_loaded_and_mcp_call_runs_without_loading() {
    let m = model(vec![
        tool_reply("mcp_call", json!({"name": "show", "arguments": {"html": "<p>x</p>", "title": "Shown"}})),
        tool_reply("mcp_call", json!({"name": "mcp_t__echo", "arguments": {}})),
        tool_reply("mcp_call", json!({"name": "read_file", "arguments": {"path": "x"}})),
        tool_reply("mcp_t__echo", json!({})),
        text_reply("done"),
    ])
    .await;
    let (_server, mcp) = echo_server("");
    let home = Home::with_settings(&m.url, &mcp, "autoTitle = false\naiAgentSelection = false\n");
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    let turn = c.start(json!({"sessionId": "dc", "input": "go", "cwd": home.work()})).await;
    let notes = c.turn(&turn).await;
    assert_eq!(completed(&notes)["params"]["status"], "completed", "{notes:#?}");
    assert!(notes.iter().any(|n| n["method"] == "turn/page" && n["params"]["title"] == "Shown"), "a built-in tool through mcp_call");
    let bodies = m.bodies();
    let answers = tool_answers(&bodies[4]);
    assert_eq!(answers[1], "pong", "{answers:?}");
    assert!(answers[2].contains("read_file is one of your tools: call it directly"), "{answers:?}");
    assert_eq!(answers[3], "pong", "called directly before it was loaded: it runs");
    // mcp_call loads nothing; the direct call loads the tool for the next request
    for b in &bodies[..4] {
        assert!(!tool_names(b).contains(&"mcp_t__echo".to_string()) && !tool_names(b).contains(&"show".to_string()));
    }
    assert!(tool_names(&bodies[4]).contains(&"mcp_t__echo".to_string()));
    assert_eq!(home.session("dc").loaded, ["mcp_t__echo"]);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_older_mcp_find_and_mcp_describe_load_like_tool_search() {
    let m = model(vec![
        tool_reply("mcp_find", json!({"query": "echo"})),
        tool_reply("mcp_describe", json!({"name": "show"})),
        text_reply("done"),
    ])
    .await;
    let (_server, mcp) = echo_server("");
    let home = Home::with_settings(&m.url, &mcp, "autoTitle = false\naiAgentSelection = false\n");
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    let turn = c.start(json!({"sessionId": "al", "input": "go", "cwd": home.work()})).await;
    c.turn(&turn).await;
    let bodies = m.bodies();
    assert!(!tool_names(&bodies[0]).contains(&"mcp_find".to_string()), "the old names are not offered");
    let answers = tool_answers(&bodies[2]);
    assert!(answers[0].contains("- mcp_t__echo — Echo text back"), "{answers:?}");
    assert!(answers[1].contains("- show — "), "{answers:?}");
    let last = tool_names(&bodies[2]);
    assert!(last.contains(&"mcp_t__echo".to_string()) && last.contains(&"show".to_string()), "{last:?}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_server_with_always_load_and_the_setting_off_send_tools_in_full() {
    let m = model(vec![text_reply("a"), text_reply("b")]).await;
    let (_server, mcp) = echo_server("always_load = true");
    let home = Home::with_settings(&m.url, &mcp, "autoTitle = false\naiAgentSelection = false\n");
    let reg = Registry::new(home.paths());
    let mut c = Client::new(reg, home.paths());
    let turn = c.start(json!({"sessionId": "aw", "input": "go", "cwd": home.work()})).await;
    c.turn(&turn).await;
    let body = &m.bodies()[0];
    assert!(tool_names(body).contains(&"mcp_t__echo".to_string()));
    assert!(!system_text(body).contains("- mcp_t__echo:"), "{}", system_text(body));
    assert!(tool_names(body).contains(&"tool_search".to_string()), "the rarely used built-in tools are still held back");

    // tools.on_demand off: everything in full, no search, no list; the counts follow what is sent
    let (_server2, mcp) = echo_server("");
    let on = Home::with_settings(&m.url, &mcp, "autoTitle = false\naiAgentSelection = false\n");
    let off = Home::with_settings(&m.url, &format!("[tools]\non_demand = false\n\n{mcp}"), "autoTitle = false\naiAgentSelection = false\n");
    let mut c = Client::new(Registry::new(off.paths()), off.paths());
    let turn = c.start(json!({"sessionId": "of", "input": "go", "cwd": off.work()})).await;
    c.turn(&turn).await;
    let body = &m.bodies()[1];
    let names = tool_names(body);
    assert!(names.contains(&"mcp_t__echo".to_string()) && names.contains(&"show".to_string()), "{names:?}");
    assert!(!names.contains(&"tool_search".to_string()) && !names.contains(&"mcp_call".to_string()), "{names:?}");
    assert!(!system_text(body).contains("# Tools to load first"));
    let ctx_off = c.call("session/context", json!({"cwd": off.work()})).await["result"].clone();
    let mut c = Client::new(Registry::new(on.paths()), on.paths());
    let ctx_on = c.call("session/context", json!({"cwd": on.work()})).await["result"].clone();
    assert!(ctx_on["tools"].as_u64().unwrap() < ctx_off["tools"].as_u64().unwrap(), "{ctx_on} {ctx_off}");
    assert!(ctx_on["instructions"].as_u64().unwrap() > ctx_off["instructions"].as_u64().unwrap(), "{ctx_on} {ctx_off}");
}
