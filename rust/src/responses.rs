//! The OpenAI Responses API (`POST /responses`) as a second wire format, behind the same events and result
//! as [`crate::llm::stream_chat`] (which comes here for a provider set to it).
//!
//! As the app sends it: the conversation goes as `input` items (messages, `function_call` and
//! `function_call_output`), tools as flat `function` tools, the reply limit as `max_output_tokens`. A
//! provider with `background` on, or a model on the `flex` tier, sends `background: true` (a flex model also
//! `metadata.completion_window: flex`), gets the response's id at once (HTTP 200, 201 or 202 with the status
//! `queued` or `in_progress`), and polls `GET /responses/{id}` until it is done; when the user stops, or the
//! time runs out, `POST /responses/{id}/cancel` is sent (best effort). Up to three polls in a row may fail
//! with 429 or 5xx before the failure counts.
//!
//! The app waits for the whole answer in the foreground too; here a foreground request asks for a stream
//! (`stream: true`) so the text shows as it is written, and a server that answers with one JSON object
//! instead is read the same way as a finished background response.

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::llm::{
    CallAssembler, ChatRequest, Completion, ProviderError, StreamEvent, ToolCall, ToolSpec, Usage, http_failure, parse_text_call, send,
    text_tool_section, wire_messages, with_headers,
};
use crate::segmenter::{Piece, Segmenter};

/// How often a background response is asked for.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// How long a background (or flex) response may take in all, as the app's default flex wait.
pub const BACKGROUND_TIMEOUT: Duration = Duration::from_secs(900);

static BACKGROUND_SECS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(900);

/// Sets how long a background (or flex) response may take in all, for every later request of this program
/// (the app's `flexTimeoutSeconds`; 60 s to an hour).
pub fn set_background_timeout(limit: Duration) {
    BACKGROUND_SECS.store(limit.as_secs().clamp(60, 3600), std::sync::atomic::Ordering::Relaxed);
}

/// How long a background (or flex) response may take in all (see [`set_background_timeout`]).
pub fn background_timeout() -> Duration {
    Duration::from_secs(BACKGROUND_SECS.load(std::sync::atomic::Ordering::Relaxed))
}

/// Polls in a row that may fail with 429 or 5xx before the failure counts.
const MAX_TRANSIENT_POLL_ERRORS: u32 = 3;

/// How long the cancel request may take.
const CANCEL_TIMEOUT: Duration = Duration::from_secs(5);

pub fn responses_url(base: &str) -> String {
    let b = base.trim_end_matches('/');
    let b = b.strip_suffix("/responses").unwrap_or(b);
    format!("{b}/responses")
}

/// Whether a request of `[req]` runs in the background: the provider's switch, or a model on the flex tier.
pub fn uses_background(req: &ChatRequest) -> bool {
    req.provider.background || req.provider.model(req.model).is_some_and(|m| m.is_flex())
}

/// The conversation as Responses `input` items. The messages are first put in the shape of Chat Completions
/// ([`wire_messages`]: tool calls without an answer go as text, user messages in a row are joined), then
/// each becomes its item: text stays a message, a picture an `input_image` part, a call a `function_call`
/// and its result a `function_call_output`. Earlier thinking is not sent back.
pub fn input_items(system: &str, messages: &[crate::llm::Message], native: bool) -> Vec<Value> {
    let mut out = vec![];
    for m in wire_messages(system, messages, native, false) {
        let role = m["role"].as_str().unwrap_or("user").to_string();
        if role == "tool" {
            out.push(json!({
                "type": "function_call_output",
                "call_id": m["tool_call_id"],
                "output": m["content"].as_str().unwrap_or(""),
            }));
            continue;
        }
        match &m["content"] {
            Value::String(text) => {
                if role != "assistant" || !text.trim().is_empty() {
                    out.push(json!({ "role": role, "content": text }));
                }
            }
            Value::Array(parts) => {
                let content: Vec<Value> = parts
                    .iter()
                    .filter_map(|p| match p["type"].as_str() {
                        Some("text") => {
                            let t = p["text"].as_str().unwrap_or("");
                            (!t.is_empty()).then(|| json!({ "type": "input_text", "text": t }))
                        }
                        Some("image_url") => Some(json!({ "type": "input_image", "image_url": p["image_url"]["url"] })),
                        _ => None,
                    })
                    .collect();
                out.push(json!({ "role": role, "content": content }));
            }
            _ => {}
        }
        if let Some(Value::Array(calls)) = m.get("tool_calls") {
            for c in calls {
                let name = c["function"]["name"].as_str().unwrap_or("").trim();
                if name.is_empty() {
                    continue;
                }
                out.push(json!({
                    "type": "function_call",
                    "call_id": c["id"],
                    "name": name,
                    "arguments": c["function"]["arguments"],
                }));
            }
        }
    }
    out
}

fn tool_json(t: &ToolSpec) -> Value {
    json!({ "type": "function", "name": t.name, "description": t.description, "parameters": t.parameters })
}

/// One generated field in the shape the Responses API takes: `reasoning_effort` becomes `reasoning.effort`
/// and a Chat Completions `response_format` with a JSON schema becomes `text.format`. Anything else is
/// sent as it is.
fn put_generated(body: &mut Value, key: &str, value: &Value) {
    match key {
        "reasoning_effort" if body.get("reasoning").is_none() => {
            body["reasoning"] = json!({ "effort": value });
        }
        "response_format" => {
            if value["type"] == "json_schema" {
                let mut format = Map::new();
                format.insert("type".into(), json!("json_schema"));
                if let Some(schema) = value["json_schema"].as_object() {
                    for (k, v) in schema {
                        format.insert(k.clone(), v.clone());
                    }
                }
                body["text"] = json!({ "format": format });
            } else {
                body["text"] = json!({ "format": value });
            }
        }
        _ => {
            body[key] = value.clone();
        }
    }
}

/// The body of `[req]`; `[background]` asks for a background response, else a stream.
pub fn request_body(req: &ChatRequest, native: bool, background: bool) -> Value {
    let mut system = req.system.clone();
    if !native && !req.tools.is_empty() {
        system.push_str(&text_tool_section(req.tools));
    }
    let mut body = json!({
        "model": req.provider.wire_model(req.model),
        "input": input_items(&system, req.messages, native),
    });
    if let Some(m) = req.max_tokens {
        body["max_output_tokens"] = json!(m);
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(p) = req.top_p {
        body["top_p"] = json!(p);
    }
    if native && !req.tools.is_empty() {
        body["tools"] = Value::Array(req.tools.iter().map(tool_json).collect());
    }
    if let Some(key) = &req.cache_key {
        body[req.provider.prompt_cache_field.as_str()] = json!(key);
    }
    if background {
        body["background"] = json!(true);
    } else {
        body["stream"] = json!(true);
    }
    let mut metadata = Map::new();
    for (k, v) in &req.extra {
        if k == "metadata" {
            if let Some(m) = v.as_object() {
                metadata.extend(m.clone());
            }
            continue;
        }
        put_generated(&mut body, k, v);
    }
    for (k, v) in &req.provider.extra_body {
        if k == "metadata" {
            if let Some(m) = v.as_object() {
                metadata.extend(m.clone());
            }
            continue;
        }
        body[k.as_str()] = v.clone();
    }
    if req.provider.model(req.model).is_some_and(|m| m.is_flex()) {
        metadata.entry("completion_window").or_insert(json!("flex"));
    }
    if !metadata.is_empty() {
        body["metadata"] = Value::Object(metadata);
    }
    body
}

/// The usage of a Responses `usage` object (Chat Completions names are read too).
pub fn usage_of(u: &Value) -> Option<Usage> {
    if !u.is_object() {
        return None;
    }
    let n = |k: &str| u.get(k).and_then(Value::as_u64);
    let input = n("input_tokens").or_else(|| n("prompt_tokens"));
    let output = n("output_tokens").or_else(|| n("completion_tokens"));
    let cached = u
        .get("input_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| u.get("prompt_tokens_details").and_then(|d| d.get("cached_tokens")).and_then(Value::as_u64))
        .or_else(|| n("prompt_cache_hit_tokens"));
    if input.is_none() && output.is_none() && cached.is_none() {
        return None;
    }
    Some(Usage { input: input.unwrap_or(0), output: output.unwrap_or(0), cached })
}

/// The thinking of a `reasoning` output item: its summary parts and content parts, joined by line breaks.
fn reasoning_text(item: &Value) -> String {
    let mut parts: Vec<&str> = vec![];
    if let Some(summary) = item["summary"].as_array() {
        parts.extend(summary.iter().filter_map(|s| s["text"].as_str()).filter(|t| !t.is_empty()));
    }
    match &item["content"] {
        Value::Array(content) => parts.extend(content.iter().filter_map(|c| c["text"].as_str()).filter(|t| !t.is_empty())),
        Value::String(s) if !s.is_empty() => parts.push(s),
        _ => {}
    }
    if parts.is_empty() {
        return item["text"].as_str().unwrap_or("").to_string();
    }
    parts.join("\n")
}

/// The text of a `message` output item.
fn message_text(item: &Value) -> String {
    match &item["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            parts.iter().filter(|p| matches!(p["type"].as_str(), Some("output_text" | "text"))).filter_map(|p| p["text"].as_str()).collect()
        }
        _ => item["text"].as_str().unwrap_or("").to_string(),
    }
}

/// The message of a failed response.
fn response_error(data: &Value) -> String {
    match &data["error"] {
        Value::Object(e) => match e.get("message").and_then(Value::as_str) {
            Some(m) => format!("The provider failed: {m}"),
            None => "The provider failed".into(),
        },
        Value::String(s) if !s.trim().is_empty() => format!("The provider failed: {s}"),
        _ => "The provider failed".into(),
    }
}

/// The answer as it comes in: text through the segmenter (thinking tags, tool calls in the text form),
/// thinking, and tool calls.
struct Collect {
    seg: Segmenter,
    out: Completion,
    text_calls: Vec<String>,
    any: bool,
    /// an output item or a delta arrived in the stream (the final object then only adds the usage)
    streamed: bool,
    /// reasoning summary parts begun in the stream (the next one starts on a new line)
    reasoning_parts: usize,
    /// the output items whose call was already announced
    announced: std::collections::HashSet<String>,
}

impl Collect {
    fn new(native: bool) -> Collect {
        Collect {
            seg: Segmenter::new(!native),
            out: Completion::default(),
            text_calls: vec![],
            any: false,
            streamed: false,
            reasoning_parts: 0,
            announced: Default::default(),
        }
    }

    fn text(&mut self, t: &str, on_event: &mut (dyn FnMut(StreamEvent) + Send)) {
        if t.is_empty() {
            return;
        }
        self.any = true;
        for piece in self.seg.push(t) {
            self.piece(piece, on_event);
        }
    }

    fn piece(&mut self, piece: Piece, on_event: &mut (dyn FnMut(StreamEvent) + Send)) {
        match piece {
            Piece::Text(s) => {
                self.out.text.push_str(&s);
                on_event(StreamEvent::Text(s));
            }
            Piece::Thinking(s) => {
                self.out.reasoning.push_str(&s);
                on_event(StreamEvent::Reasoning(s));
            }
            Piece::ToolCall(j) => self.text_calls.push(j),
        }
    }

    fn reasoning(&mut self, r: &str, on_event: &mut (dyn FnMut(StreamEvent) + Send)) {
        if r.is_empty() {
            return;
        }
        self.any = true;
        self.out.reasoning.push_str(r);
        on_event(StreamEvent::Reasoning(r.to_string()));
    }

    fn call(&mut self, item: &Value, on_event: &mut (dyn FnMut(StreamEvent) + Send), announce: bool) {
        let name = item["name"].as_str().unwrap_or("").trim().to_string();
        if name.is_empty() {
            return;
        }
        self.any = true;
        let id = item["call_id"].as_str().filter(|s| !s.is_empty()).or_else(|| item["id"].as_str()).unwrap_or("").to_string();
        let arguments = match &item["arguments"] {
            Value::String(s) if !s.trim().is_empty() => s.clone(),
            Value::Object(_) => item["arguments"].to_string(),
            _ => "{}".into(),
        };
        if announce {
            on_event(StreamEvent::ToolCallStarted(name.clone()));
        }
        let n = self.out.tool_calls.len();
        self.out.tool_calls.push(ToolCall { id: if id.is_empty() { format!("call_{n}") } else { id }, name, arguments, extra: None });
    }

    /// A finished response object: its usage, its status, and (when nothing came in the stream) its output.
    fn finished(&mut self, data: &Value, on_event: &mut (dyn FnMut(StreamEvent) + Send)) -> Result<(), ProviderError> {
        if let Some(u) = usage_of(&data["usage"]) {
            self.out.usage = Some(u);
        }
        let status = data["status"].as_str().unwrap_or("");
        if status == "failed" {
            let mut e = ProviderError::new(None, data.to_string(), response_error(data));
            e.before_output = !self.any;
            return Err(e);
        }
        if status == "cancelled" {
            let mut e = ProviderError::aborted();
            e.before_output = !self.any;
            return Err(e);
        }
        if !self.streamed {
            let mut wrote_text = false;
            if let Some(output) = data["output"].as_array() {
                for item in output {
                    match item["type"].as_str() {
                        Some("reasoning") => {
                            let r = reasoning_text(item);
                            self.reasoning(&r, on_event);
                        }
                        Some("message") => {
                            let t = message_text(item);
                            if !t.is_empty() {
                                wrote_text = true;
                                self.text(&t, on_event);
                            }
                        }
                        Some("function_call") => self.call(item, on_event, true),
                        _ => {}
                    }
                }
            }
            if !wrote_text && let Some(t) = data["output_text"].as_str() {
                self.text(t, on_event);
            }
        }
        self.out.finish_reason = Some(
            if status == "incomplete" {
                "length"
            } else if self.out.tool_calls.is_empty() {
                "stop"
            } else {
                "tool_calls"
            }
            .into(),
        );
        Ok(())
    }

    /// One event of the stream. Returns true when the response is finished.
    fn event(&mut self, v: &Value, on_event: &mut (dyn FnMut(StreamEvent) + Send)) -> Result<bool, ProviderError> {
        let kind = v["type"].as_str().unwrap_or("");
        match kind {
            "response.output_text.delta" => {
                self.streamed = true;
                let d = v["delta"].as_str().unwrap_or("").to_string();
                self.text(&d, on_event);
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                self.streamed = true;
                let d = v["delta"].as_str().unwrap_or("").to_string();
                self.reasoning(&d, on_event);
            }
            "response.reasoning_summary_part.added" => {
                // summary parts are joined by a line break, as the finished object's are
                if self.reasoning_parts > 0 && !self.out.reasoning.is_empty() {
                    self.reasoning("\n", on_event);
                }
                self.reasoning_parts += 1;
            }
            "response.output_item.added" => {
                self.streamed = true;
                let item = &v["item"];
                if item["type"] == "function_call"
                    && let Some(name) = item["name"].as_str().filter(|n| !n.trim().is_empty())
                {
                    self.any = true;
                    self.announced.insert(item["id"].as_str().unwrap_or("").to_string());
                    on_event(StreamEvent::ToolCallStarted(name.trim().to_string()));
                }
            }
            "response.output_item.done" => {
                self.streamed = true;
                if v["item"]["type"] == "function_call" {
                    let announce = !self.announced.contains(v["item"]["id"].as_str().unwrap_or(""));
                    self.call(&v["item"], on_event, announce);
                }
            }
            "response.completed" | "response.incomplete" | "response.done" | "response.failed" | "response.cancelled" => {
                let data = if v["response"].is_object() { &v["response"] } else { v };
                let mut data = data.clone();
                if data["status"].as_str().is_none() {
                    data["status"] = json!(match kind {
                        "response.incomplete" => "incomplete",
                        "response.failed" => "failed",
                        "response.cancelled" => "cancelled",
                        _ => "completed",
                    });
                }
                self.finished(&data, on_event)?;
                return Ok(true);
            }
            "error" => {
                let msg = v["message"].as_str().or_else(|| v["error"]["message"].as_str()).unwrap_or("The provider returned an error");
                let mut e = ProviderError::new(None, v.to_string(), format!("The provider failed: {msg}"));
                e.before_output = !self.any;
                return Err(e);
            }
            _ => {}
        }
        Ok(false)
    }

    fn finish(mut self, on_event: &mut (dyn FnMut(StreamEvent) + Send)) -> Completion {
        for piece in self.seg.finish() {
            match piece {
                Piece::Text(s) => {
                    self.out.text.push_str(&s);
                    on_event(StreamEvent::Text(s));
                }
                Piece::Thinking(s) => {
                    self.out.reasoning.push_str(&s);
                    on_event(StreamEvent::Reasoning(s));
                }
                Piece::ToolCall(j) => self.text_calls.push(j),
            }
        }
        // calls sent back to back in one item (`{…}{…}`) become separate calls
        if self.out.tool_calls.iter().any(|c| crate::llm::split_objects(&c.arguments).len() > 1) {
            let mut a = CallAssembler::default();
            for (i, c) in self.out.tool_calls.iter().enumerate() {
                a.push(&json!({ "index": i, "id": c.id, "function": { "name": c.name, "arguments": c.arguments } }));
            }
            self.out.tool_calls = a.finish();
        }
        for (n, j) in self.text_calls.into_iter().enumerate() {
            match parse_text_call(&j, n) {
                Some(c) => self.out.tool_calls.push(c),
                None => self.out.unreadable_calls.push(j),
            }
        }
        self.out
    }
}

/// Sends `[req]` to the provider's `/responses` and streams the answer to `[on_event]`, as
/// [`crate::llm::stream_chat`] does for Chat Completions.
pub async fn stream_responses(
    client: &reqwest::Client,
    req: &ChatRequest<'_>,
    on_event: &mut (dyn FnMut(StreamEvent) + Send),
    cancel: &CancellationToken,
    idle_timeout: Duration,
) -> Result<Completion, ProviderError> {
    stream_responses_with(client, req, on_event, cancel, idle_timeout, POLL_INTERVAL, background_timeout()).await
}

fn timed_out() -> ProviderError {
    ProviderError::new(Some(408), String::new(), "No response (timed out)".into())
}

/// [`stream_responses`] with the poll interval and the background time limit given (tests use short ones).
pub async fn stream_responses_with(
    client: &reqwest::Client,
    req: &ChatRequest<'_>,
    on_event: &mut (dyn FnMut(StreamEvent) + Send),
    cancel: &CancellationToken,
    idle_timeout: Duration,
    poll_interval: Duration,
    background_timeout: Duration,
) -> Result<Completion, ProviderError> {
    let native = req.provider.uses_native_tools_for(req.model);
    let background = uses_background(req);
    let started = Instant::now();
    let url = responses_url(&req.provider.base_url);
    let body = request_body(req, native, background);
    let accept = if background { "application/json" } else { "text/event-stream" };
    let builder = with_headers(client.post(&url).json(&body), req, accept);
    let first_wait = if background { background_timeout } else { idle_timeout };
    let resp = send(builder, cancel, first_wait).await?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let text = resp.text().await.unwrap_or_default();
        return Err(http_failure(req.provider, status, &text));
    }
    let is_json =
        resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.contains("application/json"));
    let mut c = Collect::new(native);

    if !is_json {
        read_stream(resp, &mut c, on_event, cancel, idle_timeout).await?;
        return Ok(c.finish(on_event));
    }

    let read_json = |text: &str| -> Result<Value, ProviderError> {
        serde_json::from_str::<Value>(text).ok().filter(Value::is_object).ok_or_else(|| {
            ProviderError::new(None, text.to_string(), format!("The response is not JSON: {}", text.chars().take(120).collect::<String>()))
        })
    };
    let text = tokio::select! {
        _ = cancel.cancelled() => return Err(ProviderError::aborted()),
        t = tokio::time::timeout(first_wait, resp.text()) => match t {
            Err(_) => return Err(timed_out()),
            Ok(Err(e)) => return Err(ProviderError::new(None, String::new(), format!("Cannot read the response: {e}"))),
            Ok(Ok(t)) => t,
        }
    };
    let mut data = read_json(&text)?;
    let id = data["id"].as_str().unwrap_or("").trim().to_string();
    let deadline = started + if background { background_timeout } else { background_timeout.max(idle_timeout) };
    let mut transient = 0;
    while matches!(data["status"].as_str(), Some("queued" | "in_progress")) {
        if id.is_empty() {
            return Err(ProviderError::new(None, data.to_string(), "The background response came without an id".into()));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            cancel_remote(client, req, &id).await;
            return Err(timed_out());
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                cancel_remote(client, req, &id).await;
                return Err(ProviderError::aborted());
            }
            _ = tokio::time::sleep(poll_interval.min(left)) => {}
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            cancel_remote(client, req, &id).await;
            return Err(timed_out());
        }
        let poll = with_headers(client.get(format!("{url}/{id}")), req, "application/json");
        let resp = match send(poll, cancel, left).await {
            Ok(r) => r,
            Err(e) if e.aborted => {
                cancel_remote(client, req, &id).await;
                return Err(e);
            }
            Err(e) if e.message.contains("timed out") => {
                cancel_remote(client, req, &id).await;
                return Err(timed_out());
            }
            Err(e) => {
                transient += 1;
                if transient > MAX_TRANSIENT_POLL_ERRORS {
                    cancel_remote(client, req, &id).await;
                    return Err(e);
                }
                continue;
            }
        };
        let code = resp.status().as_u16();
        let text = tokio::select! {
            _ = cancel.cancelled() => {
                cancel_remote(client, req, &id).await;
                return Err(ProviderError::aborted());
            }
            t = tokio::time::timeout(left, resp.text()) => match t {
                Ok(Ok(t)) => t,
                _ => {
                    cancel_remote(client, req, &id).await;
                    return Err(timed_out());
                }
            }
        };
        if code == 429 || (500..600).contains(&code) {
            transient += 1;
            if transient > MAX_TRANSIENT_POLL_ERRORS {
                return Err(http_failure(req.provider, code, &text));
            }
            continue;
        }
        if !(200..300).contains(&code) {
            return Err(http_failure(req.provider, code, &text));
        }
        transient = 0;
        data = read_json(&text)?;
    }
    if data["status"].as_str().is_none() {
        data["status"] = json!("completed");
    }
    c.finished(&data, on_event)?;
    Ok(c.finish(on_event))
}

/// Asks the provider to stop a background response; a failure is ignored (the user already stopped).
async fn cancel_remote(client: &reqwest::Client, req: &ChatRequest<'_>, id: &str) {
    if id.trim().is_empty() {
        return;
    }
    let url = format!("{}/{id}/cancel", responses_url(&req.provider.base_url));
    let builder = with_headers(client.post(url), req, "application/json");
    let _ = tokio::time::timeout(CANCEL_TIMEOUT, builder.send()).await;
}

/// Reads a `text/event-stream` answer into `[c]` until the response is finished or the stream ends.
async fn read_stream(
    resp: reqwest::Response,
    c: &mut Collect,
    on_event: &mut (dyn FnMut(StreamEvent) + Send),
    cancel: &CancellationToken,
    idle_timeout: Duration,
) -> Result<(), ProviderError> {
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = vec![];
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => {
                let mut e = ProviderError::aborted();
                e.before_output = !c.any;
                return Err(e);
            }
            n = tokio::time::timeout(idle_timeout, stream.next()) => n,
        };
        let chunk = match next {
            Err(_) => {
                let mut e = ProviderError::new(None, String::new(), "The provider response stalled (timed out)".into());
                e.before_output = !c.any;
                return Err(e);
            }
            Ok(None) => break,
            Ok(Some(Err(e))) => {
                let mut e = ProviderError::new(None, String::new(), format!("Connection lost: {e}"));
                e.before_output = !c.any;
                return Err(e);
            }
            Ok(Some(Ok(chunk))) => chunk,
        };
        buf.extend_from_slice(&chunk);
        while let Some(nl) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=nl).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            let Some(data) = line.strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                return Ok(());
            }
            if data.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(data)
                && c.event(&v, on_event)?
            {
                return Ok(());
            }
        }
    }
    // the stream ended without saying the response was finished
    if c.out.finish_reason.is_none() {
        c.out.finish_reason = Some(if c.out.tool_calls.is_empty() { "stop" } else { "tool_calls" }.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{Message, stream_chat};
    use crate::provider::{ModelConfig, ProviderApi, ProviderConfig, ThinkingConfig, ThinkingFormat};
    use crate::test_server::{Reply, Server};

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    fn provider(base: &str) -> ProviderConfig {
        ProviderConfig {
            id: "oa".into(),
            base_url: base.into(),
            api: ProviderApi::Responses,
            models: vec![ModelConfig {
                id: "gpt-x".into(),
                thinking: ThinkingConfig { format: ThinkingFormat::Openai, manual: true, ..Default::default() },
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn tools() -> Vec<ToolSpec> {
        vec![ToolSpec { name: "read_file".into(), description: "Read".into(), parameters: json!({"type": "object"}) }]
    }

    struct Run {
        events: Vec<String>,
        result: Result<Completion, ProviderError>,
    }

    async fn run(p: &ProviderConfig, messages: &[Message], cancel: &CancellationToken, poll: Duration, limit: Duration) -> Run {
        let tools = tools();
        let model = p.models[0].clone();
        let req = ChatRequest {
            provider: p,
            model: &model.id,
            api_key: Some("sk-test".into()),
            system: "Be brief.".into(),
            messages,
            tools: &tools,
            temperature: Some(0.5),
            top_p: None,
            max_tokens: Some(256),
            extra: model.thinking.body_fields(true, 0.6),
            cache_key: None,
            pass_reasoning: false,
        };
        let mut events = vec![];
        let mut on_event = |e: StreamEvent| {
            events.push(match e {
                StreamEvent::Text(t) => format!("text:{t}"),
                StreamEvent::Reasoning(r) => format!("think:{r}"),
                StreamEvent::ToolCallStarted(n) => format!("call:{n}"),
            })
        };
        let result = stream_responses_with(&client(), &req, &mut on_event, cancel, Duration::from_secs(10), poll, limit).await;
        Run { events, result }
    }

    fn conversation() -> Vec<Message> {
        vec![
            Message::user("look"),
            Message::Assistant {
                content: String::new(),
                reasoning: None,
                tool_calls: vec![ToolCall { id: "c1".into(), name: "read_file".into(), arguments: "{\"path\":\"a\"}".into(), extra: None }],
            },
            Message::Tool { tool_call_id: "c1".into(), name: "read_file".into(), content: "hello".into() },
            Message::user_with_images("and this", vec!["data:image/png;base64,AAAA".into()]),
        ]
    }

    #[tokio::test]
    async fn a_stream_brings_reasoning_text_a_tool_call_and_the_usage() {
        let server = Server::start(|_, _| {
            Reply::sse(&[
                json!({"type": "response.created", "response": {"id": "r1", "status": "in_progress"}}),
                json!({"type": "response.reasoning_summary_part.added", "summary_index": 0}),
                json!({"type": "response.reasoning_summary_text.delta", "delta": "Think"}),
                json!({"type": "response.reasoning_summary_text.delta", "delta": "ing."}),
                json!({"type": "response.reasoning_summary_part.added", "summary_index": 1}),
                json!({"type": "response.reasoning_summary_text.delta", "delta": "More."}),
                json!({"type": "response.output_text.delta", "delta": "Hel"}),
                json!({"type": "response.output_text.delta", "delta": "lo"}),
                json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": "fc1", "call_id": "call_9", "name": "read_file", "arguments": ""}}),
                json!({"type": "response.function_call_arguments.delta", "item_id": "fc1", "delta": "{\"path\":"}),
                json!({"type": "response.output_item.done", "item": {"type": "function_call", "id": "fc1", "call_id": "call_9", "name": "read_file", "arguments": "{\"path\":\"b\"}"}}),
                json!({"type": "response.completed", "response": {"id": "r1", "status": "completed", "usage": {"input_tokens": 120, "output_tokens": 30, "input_tokens_details": {"cached_tokens": 100}}}}),
            ])
        });
        let p = provider(&server.base);
        let r = run(&p, &conversation(), &CancellationToken::new(), POLL_INTERVAL, BACKGROUND_TIMEOUT).await;
        let c = r.result.expect("answer");
        assert_eq!(c.reasoning, "Thinking.\nMore.");
        assert_eq!(c.text, "Hello");
        assert_eq!(c.tool_calls.len(), 1);
        assert_eq!(c.tool_calls[0].id, "call_9");
        assert_eq!(c.tool_calls[0].arguments, "{\"path\":\"b\"}");
        assert_eq!(c.usage, Some(Usage { input: 120, output: 30, cached: Some(100) }));
        assert_eq!(c.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(r.events.iter().filter(|e| *e == "call:read_file").count(), 1);
        assert_eq!(r.events.first().map(String::as_str), Some("think:Think"));

        let sent = server.requests();
        assert_eq!(sent.len(), 1);
        let req = &sent[0];
        assert_eq!((req.method.as_str(), req.path.as_str()), ("POST", "/v1/responses"));
        assert_eq!(req.header("authorization"), Some("Bearer sk-test"));
        assert_eq!(req.header("accept"), Some("text/event-stream"));
        let body = req.json();
        assert_eq!(body["stream"], true);
        assert!(body.get("background").is_none());
        assert_eq!(body["max_output_tokens"], 256);
        assert_eq!(body["reasoning"]["effort"], "high");
        assert!(body.get("reasoning_effort").is_none());
        assert_eq!(
            body["tools"][0],
            json!({"type": "function", "name": "read_file", "description": "Read", "parameters": {"type": "object"}})
        );
        let input = body["input"].as_array().unwrap();
        assert_eq!(input[0], json!({"role": "system", "content": "Be brief."}));
        assert_eq!(input[1], json!({"role": "user", "content": "look"}));
        assert_eq!(input[2], json!({"type": "function_call", "call_id": "c1", "name": "read_file", "arguments": "{\"path\":\"a\"}"}));
        assert_eq!(input[3], json!({"type": "function_call_output", "call_id": "c1", "output": "hello"}));
        assert_eq!(input[4]["content"][1], json!({"type": "input_image", "image_url": "data:image/png;base64,AAAA"}));
    }

    #[tokio::test]
    async fn a_json_answer_is_read_like_a_finished_response() {
        let server = Server::start(|_, _| {
            Reply::json(
                200,
                json!({"id": "r2", "status": "incomplete", "output": [
                    {"type": "reasoning", "summary": [{"type": "summary_text", "text": "Plan."}]},
                    {"type": "message", "content": [{"type": "output_text", "text": "Partial"}]},
                ], "usage": {"input_tokens": 5, "output_tokens": 7}}),
            )
        });
        let p = provider(&server.base);
        let c = run(&p, &[Message::user("hi")], &CancellationToken::new(), POLL_INTERVAL, BACKGROUND_TIMEOUT).await.result.unwrap();
        assert_eq!((c.reasoning.as_str(), c.text.as_str()), ("Plan.", "Partial"));
        assert_eq!(c.finish_reason.as_deref(), Some("length"));
        assert_eq!(c.usage, Some(Usage { input: 5, output: 7, cached: None }));
    }

    #[tokio::test]
    async fn the_chat_entry_point_chooses_the_responses_api_by_the_provider() {
        let server = Server::start(|_, _| {
            Reply::sse(&[
                json!({"type": "response.output_text.delta", "delta": "ok"}),
                json!({"type": "response.completed", "response": {"status": "completed"}}),
            ])
        });
        let p = provider(&server.base);
        let msgs = [Message::user("hi")];
        let req = ChatRequest {
            provider: &p,
            model: "gpt-x",
            api_key: None,
            system: String::new(),
            messages: &msgs,
            tools: &[],
            temperature: None,
            top_p: None,
            max_tokens: None,
            extra: Map::new(),
            cache_key: None,
            pass_reasoning: false,
        };
        let mut ignore = |_e: StreamEvent| {};
        let c = stream_chat(&client(), &req, &mut ignore, &CancellationToken::new(), Duration::from_secs(5)).await.unwrap();
        assert_eq!(c.text, "ok");
        assert_eq!(server.requests()[0].path, "/v1/responses");
    }

    fn background_server(finish_after: usize) -> Server {
        Server::start(move |req, n| {
            if req.method == "POST" && req.path == "/v1/responses" {
                return Reply::json(202, json!({"id": "resp_1", "status": "queued"}));
            }
            if req.path.ends_with("/cancel") {
                return Reply::json(200, json!({"id": "resp_1", "status": "cancelled"}));
            }
            if n < finish_after {
                return Reply::json(200, json!({"id": "resp_1", "status": "in_progress"}));
            }
            Reply::json(
                200,
                json!({"id": "resp_1", "status": "completed", "output": [
                    {"type": "function_call", "call_id": "call_a", "name": "read_file", "arguments": "{\"path\":\"x\"}"},
                ], "output_text": "Done", "usage": {"input_tokens": 9, "output_tokens": 3}}),
            )
        })
    }

    #[tokio::test]
    async fn a_background_response_is_polled_until_it_is_done() {
        let server = background_server(3);
        let mut p = provider(&server.base);
        p.background = true;
        let r = run(&p, &[Message::user("hi")], &CancellationToken::new(), Duration::from_millis(20), Duration::from_secs(10)).await;
        let c = r.result.unwrap();
        assert_eq!(c.text, "Done");
        assert_eq!(c.tool_calls[0].id, "call_a");
        assert_eq!(c.usage.map(|u| u.input), Some(9));
        assert!(r.events.contains(&"call:read_file".to_string()));
        let sent = server.requests();
        let body = sent[0].json();
        assert_eq!(body["background"], true);
        assert!(body.get("stream").is_none());
        assert_eq!(sent[0].header("accept"), Some("application/json"));
        let polls: Vec<_> = sent.iter().filter(|r| r.method == "GET").collect();
        assert_eq!(polls.len(), 3);
        assert!(polls.iter().all(|r| r.path == "/v1/responses/resp_1" && r.header("authorization") == Some("Bearer sk-test")));
        assert!(!sent.iter().any(|r| r.path.ends_with("/cancel")));
    }

    #[tokio::test]
    async fn a_flex_model_goes_in_the_background_with_its_completion_window() {
        let server = background_server(1);
        let mut p = provider(&server.base);
        p.models[0].service_tier = "flex".into();
        p.extra_body.insert("metadata".into(), json!({"team": "a"}));
        run(&p, &[Message::user("hi")], &CancellationToken::new(), Duration::from_millis(10), Duration::from_secs(10))
            .await
            .result
            .unwrap();
        let body = server.requests()[0].json();
        assert_eq!(body["background"], true);
        assert_eq!(body["metadata"], json!({"team": "a", "completion_window": "flex"}));
        assert!(body.get("service_tier").is_none());
    }

    #[tokio::test]
    async fn stopping_a_background_response_cancels_it_on_the_server() {
        let server = background_server(usize::MAX);
        let mut p = provider(&server.base);
        p.background = true;
        let cancel = CancellationToken::new();
        let stopper = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            stopper.cancel();
        });
        let r = run(&p, &[Message::user("hi")], &cancel, Duration::from_millis(30), Duration::from_secs(10)).await;
        let e = r.result.unwrap_err();
        assert!(e.aborted);
        let sent = server.requests();
        let last = sent.last().unwrap();
        assert_eq!((last.method.as_str(), last.path.as_str()), ("POST", "/v1/responses/resp_1/cancel"));
        assert!(sent.iter().filter(|r| r.method == "GET").count() >= 1);
    }

    #[tokio::test]
    async fn running_out_of_time_cancels_too() {
        let server = background_server(usize::MAX);
        let mut p = provider(&server.base);
        p.background = true;
        let started = Instant::now();
        let r = run(&p, &[Message::user("hi")], &CancellationToken::new(), Duration::from_millis(20), Duration::from_millis(150)).await;
        let e = r.result.unwrap_err();
        assert_eq!(e.status, Some(408));
        assert!(started.elapsed() < Duration::from_secs(5));
        let sent = server.requests();
        assert!(sent.iter().any(|r| r.path.ends_with("/cancel")));
    }

    #[tokio::test]
    async fn a_few_failed_polls_are_waited_out_but_not_more() {
        let flaky = Server::start(|req, n| {
            if req.method == "POST" {
                return Reply::json(202, json!({"id": "r", "status": "queued"}));
            }
            if n <= 3 {
                return Reply::json(503, json!({"error": {"message": "busy"}}));
            }
            Reply::json(200, json!({"id": "r", "status": "completed", "output_text": "fine"}))
        });
        let mut p = provider(&flaky.base);
        p.background = true;
        let c = run(&p, &[Message::user("hi")], &CancellationToken::new(), Duration::from_millis(5), Duration::from_secs(10))
            .await
            .result
            .unwrap();
        assert_eq!(c.text, "fine");

        let broken = Server::start(|req, _| {
            if req.method == "POST" {
                return Reply::json(202, json!({"id": "r", "status": "queued"}));
            }
            Reply::json(503, json!({"error": {"message": "busy"}}))
        });
        let mut p = provider(&broken.base);
        p.background = true;
        let e = run(&p, &[Message::user("hi")], &CancellationToken::new(), Duration::from_millis(5), Duration::from_secs(10))
            .await
            .result
            .unwrap_err();
        assert_eq!(e.status, Some(503));
        assert_eq!(broken.requests().iter().filter(|r| r.method == "GET").count(), 4);
    }

    #[tokio::test]
    async fn a_failed_response_says_why() {
        let server =
            Server::start(|_, _| Reply::json(200, json!({"id": "r", "status": "failed", "error": {"message": "model overloaded"}})));
        let p = provider(&server.base);
        let e = run(&p, &[Message::user("hi")], &CancellationToken::new(), POLL_INTERVAL, BACKGROUND_TIMEOUT).await.result.unwrap_err();
        assert!(e.message.contains("model overloaded"), "{}", e.message);
        let refused = Server::start(|_, _| Reply::json(401, json!({"error": {"message": "bad key"}})));
        let p = provider(&refused.base);
        let e = run(&p, &[Message::user("hi")], &CancellationToken::new(), POLL_INTERVAL, BACKGROUND_TIMEOUT).await.result.unwrap_err();
        assert_eq!(e.status, Some(401));
        assert!(e.message.contains("bad key"));
    }

    #[test]
    fn text_form_tools_go_in_the_instructions_and_calls_as_text() {
        let mut p =
            ProviderConfig { base_url: "http://x/v1".into(), api: ProviderApi::Responses, supports_tools: false, ..Default::default() };
        p.models.push(ModelConfig { id: "m".into(), ..Default::default() });
        let msgs = conversation();
        let tools = tools();
        let req = ChatRequest {
            provider: &p,
            model: "m",
            api_key: None,
            system: "S".into(),
            messages: &msgs,
            tools: &tools,
            temperature: None,
            top_p: None,
            max_tokens: None,
            extra: Map::new(),
            cache_key: Some("k".into()),
            pass_reasoning: false,
        };
        let body = request_body(&req, false, false);
        assert!(body.get("tools").is_none());
        assert_eq!(body["prompt_cache_key"], "k");
        let input = body["input"].as_array().unwrap();
        assert!(input[0]["content"].as_str().unwrap().contains("<tool_call>"));
        assert!(input.iter().all(|i| i.get("type").is_none() || i["type"] != "function_call"));
        assert!(input.iter().any(|i| i["content"].as_str().is_some_and(|c| c.contains("<tool_response>"))));
    }

    #[test]
    fn a_json_schema_format_becomes_the_text_format() {
        let p = ProviderConfig { base_url: "http://x/v1".into(), api: ProviderApi::Responses, ..Default::default() };
        let mut extra = Map::new();
        extra.insert(
            "response_format".into(),
            json!({"type": "json_schema", "json_schema": {"name": "agent", "strict": true, "schema": {"type": "object"}}}),
        );
        let msgs = [Message::user("x")];
        let req = ChatRequest {
            provider: &p,
            model: "m",
            api_key: None,
            system: String::new(),
            messages: &msgs,
            tools: &[],
            temperature: None,
            top_p: None,
            max_tokens: None,
            extra,
            cache_key: None,
            pass_reasoning: false,
        };
        let body = request_body(&req, true, false);
        assert_eq!(body["text"]["format"], json!({"type": "json_schema", "name": "agent", "strict": true, "schema": {"type": "object"}}));
        assert!(body.get("response_format").is_none());
    }
}
