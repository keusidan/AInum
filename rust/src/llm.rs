//! The conversation and the wire: messages, request bodies, tool-call assembly, and a streaming
//! client for OpenAI-compatible chat-completions endpoints.

use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::provider::{ModelConfig, ProviderConfig};
use crate::segmenter::{Piece, Segmenter};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// the arguments as the model wrote them (JSON text)
    pub arguments: String,
    /// provider data that must be sent back with the call (a thought signature)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

impl ToolCall {
    pub fn args(&self) -> Result<Map<String, Value>, String> {
        let text = self.arguments.trim();
        if text.is_empty() {
            return Ok(Map::new());
        }
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(m)) => Ok(m),
            Ok(_) => Err("the arguments are not a JSON object".into()),
            Err(e) => Err(format!("cannot parse the arguments as JSON: {e}")),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    User {
        content: String,
        /// `data:` URLs (base64) attached to this message, sent as `image_url` parts
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<String>,
    },
    Assistant {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        tool_call_id: String,
        name: String,
        content: String,
    },
}

impl Message {
    pub fn user(text: impl Into<String>) -> Message {
        Message::User { content: text.into(), images: vec![] }
    }

    /// A user message with attached images (`data:` URLs).
    pub fn user_with_images(text: impl Into<String>, images: Vec<String>) -> Message {
        Message::User { content: text.into(), images }
    }
    pub fn text(&self) -> &str {
        match self {
            Message::User { content, .. } | Message::Assistant { content, .. } | Message::Tool { content, .. } => content,
        }
    }
    /// Everything that is sent of it, for counting.
    pub fn wire_len(&self) -> usize {
        match self {
            Message::Assistant { content, tool_calls, .. } => {
                content.len() + tool_calls.iter().map(|c| c.name.len() + c.arguments.len() + 16).sum::<usize>()
            }
            Message::User { content, images } => content.len() + images.iter().map(|i| i.len()).sum::<usize>(),
            other => other.text().len(),
        }
    }
}

/// A tool as the model is told about it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl ToolSpec {
    pub fn to_openai(&self) -> Value {
        json!({ "type": "function", "function": { "name": self.name, "description": self.description, "parameters": self.parameters } })
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    /// None: the provider did not say (not the same as 0)
    pub cached: Option<u64>,
}

impl Usage {
    pub fn add(&mut self, o: &Usage) {
        self.input += o.input;
        self.output += o.output;
        if let Some(c) = o.cached {
            self.cached = Some(self.cached.unwrap_or(0) + c);
        }
    }
}

#[derive(Clone, Debug)]
pub enum StreamEvent {
    Text(String),
    Reasoning(String),
    /// a tool call started being written (its name when known)
    ToolCallStarted(String),
}

#[derive(Clone, Debug, Default)]
pub struct Completion {
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: Option<String>,
    pub usage: Option<Usage>,
    /// tool calls written in the text form that could not be read
    pub unreadable_calls: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ProviderError {
    pub status: Option<u16>,
    pub body: String,
    pub message: String,
    /// nothing of the reply had arrived yet (a fallback may still switch)
    pub before_output: bool,
    pub aborted: bool,
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderError {}

impl ProviderError {
    pub fn new(status: Option<u16>, body: String, message: String) -> ProviderError {
        ProviderError { status, body, message, before_output: true, aborted: false }
    }
    pub fn aborted() -> ProviderError {
        ProviderError { status: None, body: String::new(), message: "Stopped".into(), before_output: true, aborted: true }
    }
}

pub struct ChatRequest<'a> {
    pub provider: &'a ProviderConfig,
    pub model: &'a str,
    pub api_key: Option<String>,
    pub system: String,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub max_tokens: Option<u32>,
    /// generated fields (thinking) laid under the provider's own `extra_body`
    pub extra: Map<String, Value>,
    pub cache_key: Option<String>,
    pub pass_reasoning: bool,
}

/// The system prompt's tool section for the text form.
pub fn text_tool_section(tools: &[ToolSpec]) -> String {
    let mut b = String::from(
        "\n\n# Tools\nYou may call one or more tools. Write each call on its own as\n<tool_call>\n{\"name\": \"<tool>\", \"arguments\": {…}}\n</tool_call>\nThe result comes back as <tool_response>…</tool_response>. The tools:\n",
    );
    for t in tools {
        b.push_str(&json!({ "name": t.name, "description": t.description, "parameters": t.parameters }).to_string());
        b.push('\n');
    }
    b
}

/// The messages for the wire. With native tools, calls and results keep their roles; in the text form
/// they become tags inside assistant and user messages, and user messages in a row are joined.
pub fn wire_messages(system: &str, messages: &[Message], native: bool, pass_reasoning: bool) -> Vec<Value> {
    let mut out: Vec<Value> = vec![json!({ "role": "system", "content": system })];
    // results that were given, so that a call without one is sent as text
    let answered: std::collections::HashSet<&str> = messages
        .iter()
        .filter_map(|m| if let Message::Tool { tool_call_id, .. } = m { Some(tool_call_id.as_str()) } else { None })
        .collect();
    let push_user = |out: &mut Vec<Value>, text: String| {
        if let Some(last) = out.last_mut()
            && last["role"] == "user"
            && let Some(prev) = last["content"].as_str()
        {
            last["content"] = Value::String(format!("{prev}\n\n{text}"));
            return;
        }
        out.push(json!({ "role": "user", "content": text }));
    };
    for m in messages {
        match m {
            Message::User { content, images } => {
                if images.is_empty() {
                    push_user(&mut out, content.clone());
                } else {
                    let mut parts = vec![json!({ "type": "text", "text": content })];
                    for i in images {
                        parts.push(json!({ "type": "image_url", "image_url": { "url": i } }));
                    }
                    out.push(json!({ "role": "user", "content": parts }));
                }
            }
            Message::Assistant { content, reasoning, tool_calls } => {
                let native_calls: Vec<&ToolCall> =
                    if native { tool_calls.iter().filter(|c| answered.contains(c.id.as_str())).collect() } else { vec![] };
                let mut text = content.clone();
                for c in tool_calls {
                    if !native_calls.iter().any(|n| n.id == c.id) {
                        let args: Value = serde_json::from_str(&c.arguments).unwrap_or(Value::String(c.arguments.clone()));
                        text.push_str(&format!("\n<tool_call>\n{}\n</tool_call>", json!({ "name": c.name, "arguments": args })));
                    }
                }
                let mut msg = json!({ "role": "assistant", "content": text });
                if !native_calls.is_empty() {
                    if text.is_empty() {
                        msg["content"] = Value::Null;
                    }
                    msg["tool_calls"] = Value::Array(
                        native_calls
                            .iter()
                            .map(|c| {
                                let mut v = json!({ "id": c.id, "type": "function", "function": { "name": c.name, "arguments": if c.arguments.trim().is_empty() { "{}" } else { c.arguments.as_str() } } });
                                if let Some(extra) = &c.extra {
                                    v["extra_content"] = extra.clone();
                                }
                                v
                            })
                            .collect(),
                    );
                }
                if pass_reasoning && let Some(r) = reasoning.as_ref().filter(|r| !r.is_empty()) {
                    msg["reasoning_content"] = Value::String(r.clone());
                }
                out.push(msg);
            }
            Message::Tool { tool_call_id, content, .. } => {
                if native {
                    out.push(json!({ "role": "tool", "tool_call_id": tool_call_id, "content": content }));
                } else {
                    push_user(&mut out, format!("<tool_response>\n{content}\n</tool_response>"));
                }
            }
        }
    }
    out
}

pub fn request_body(req: &ChatRequest, native: bool) -> Value {
    let mut system = req.system.clone();
    if !native && !req.tools.is_empty() {
        system.push_str(&text_tool_section(req.tools));
    }
    let mut body = json!({
        "model": req.provider.wire_model(req.model),
        "messages": wire_messages(&system, req.messages, native, req.pass_reasoning),
        "stream": true,
    });
    if req.provider.stream_usage {
        body["stream_options"] = json!({ "include_usage": true });
    }
    if native && !req.tools.is_empty() {
        body["tools"] = Value::Array(req.tools.iter().map(ToolSpec::to_openai).collect());
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(p) = req.top_p {
        body["top_p"] = json!(p);
    }
    if let Some(m) = req.max_tokens {
        body["max_tokens"] = json!(m);
    }
    if let Some(key) = &req.cache_key {
        body[req.provider.prompt_cache_field.as_str()] = json!(key);
    }
    // the processing tier chosen for this model (flex: cheaper and slower)
    if let Some(tier) = req.provider.model(req.model).map(|m| ModelConfig::clean_tier(&m.service_tier)).filter(|t| !t.is_empty()) {
        body["service_tier"] = json!(tier);
    }
    for (k, v) in &req.extra {
        body[k.as_str()] = v.clone();
    }
    for (k, v) in &req.provider.extra_body {
        body[k.as_str()] = v.clone();
    }
    body
}

/// A tool call being put together from pieces.
#[derive(Default, Debug)]
struct Partial {
    index: i64,
    id: String,
    name: String,
    args: String,
    extra: Option<Value>,
}

#[derive(Default)]
pub struct CallAssembler {
    calls: Vec<Partial>,
}

impl CallAssembler {
    /// One element of `delta.tool_calls`. A piece with the index of an earlier call but another id is a
    /// new call (one provider numbers every call of a reply 0 and tells them apart by id only).
    pub fn push(&mut self, piece: &Value) -> Option<String> {
        let index = piece.get("index").and_then(Value::as_i64).unwrap_or(0);
        let id = piece.get("id").and_then(Value::as_str).unwrap_or("");
        let f = piece.get("function");
        let name = f.and_then(|f| f.get("name")).and_then(Value::as_str).unwrap_or("");
        let args = f.and_then(|f| f.get("arguments")).and_then(Value::as_str).unwrap_or("");
        let extra = piece.get("extra_content").filter(|v| !v.is_null()).cloned();
        let pos = self.calls.iter().rposition(|c| c.index == index);
        let starts_new = match pos {
            None => true,
            Some(p) => {
                let cur = &self.calls[p];
                let cur_complete = || serde_json::from_str::<Value>(&cur.args).is_ok();
                if !id.is_empty() {
                    (!cur.id.is_empty() && cur.id != id)
                        || (cur.id.is_empty()
                            && ((!name.is_empty() && !cur.name.is_empty() && cur.name != name)
                                || (cur_complete() && (!name.is_empty() || !args.is_empty()))))
                } else {
                    !name.is_empty() && !cur.name.is_empty() && (cur.name != name || cur_complete())
                }
            }
        };
        let mut started = None;
        let at = if starts_new {
            self.calls.push(Partial { index, ..Default::default() });
            if !name.is_empty() {
                started = Some(name.to_string());
            }
            self.calls.len() - 1
        } else {
            pos.unwrap_or(0)
        };
        let call = &mut self.calls[at];
        if !id.is_empty() && call.id.is_empty() {
            call.id = id.to_string();
        }
        if !name.is_empty() && call.name.is_empty() {
            call.name = name.to_string();
            if started.is_none() {
                started = Some(name.to_string());
            }
        }
        call.args.push_str(args);
        if extra.is_some() {
            call.extra = extra;
        }
        started
    }

    pub fn finish(self) -> Vec<ToolCall> {
        let mut out = vec![];
        for (n, c) in self.calls.into_iter().enumerate() {
            let objects = split_objects(&c.args);
            let pieces = if objects.len() > 1 { objects } else { vec![c.args.clone()] };
            let many = pieces.len() > 1;
            for (k, args) in pieces.into_iter().enumerate() {
                let id = if c.id.is_empty() || many { format!("call_{n}_{k}") } else { c.id.clone() };
                out.push(ToolCall { id, name: c.name.clone(), arguments: args, extra: c.extra.clone() });
            }
        }
        out
    }
}

/// `{…}{…}` (calls sent back to back as one) split into validated JSON objects; returns
/// `[text]` when there are fewer than two objects, unclosed/stray braces, non-whitespace garbage
/// between objects, or any segment that does not parse as a JSON object.
pub fn split_objects(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut depth = 0i32;
    let mut start = None;
    let mut in_str = false;
    let mut escaped = false;
    for (i, ch) in text.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        if depth == 0 {
            if ch == '{' {
                start = Some(i);
                depth = 1;
            } else if !ch.is_whitespace() {
                return vec![text.to_string()];
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return vec![text.to_string()];
                }
                if depth == 0
                    && let Some(s) = start.take()
                {
                    out.push(text[s..=i].to_string());
                }
            }
            _ => {}
        }
    }
    if depth != 0 || in_str || out.len() < 2 {
        return vec![text.to_string()];
    }
    for candidate in &out {
        if !matches!(serde_json::from_str::<Value>(candidate), Ok(Value::Object(_))) {
            return vec![text.to_string()];
        }
    }
    out
}

/// A tool call written in the text form: `{"name": …, "arguments": {…}}`.
pub fn parse_text_call(json_text: &str, n: usize) -> Option<ToolCall> {
    let v: Value = serde_json::from_str(json_text.trim()).ok()?;
    let name = v.get("name")?.as_str()?.to_string();
    let args = v.get("arguments").or_else(|| v.get("parameters")).cloned().unwrap_or(json!({}));
    let arguments = match args {
        Value::String(s) => s,
        other => other.to_string(),
    };
    Some(ToolCall { id: format!("call_t{n}"), name, arguments, extra: None })
}

pub fn usage_of(v: &Value) -> Option<Usage> {
    let u = v.get("usage").filter(|u| u.is_object())?;
    let n = |k: &str| u.get(k).and_then(Value::as_u64);
    let cached = u
        .get("prompt_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| n("prompt_cache_hit_tokens"));
    Some(Usage { input: n("prompt_tokens").unwrap_or(0), output: n("completion_tokens").unwrap_or(0), cached })
}

pub fn http_client(connect_timeout: Duration, user_agent: &str) -> reqwest::Client {
    crate::http::client_builder().connect_timeout(connect_timeout).user_agent(user_agent).build().expect("http client")
}

pub fn chat_url(base: &str) -> String {
    let b = base.trim_end_matches('/');
    let b = b.strip_suffix("/chat/completions").unwrap_or(b);
    format!("{b}/chat/completions")
}

/// The same request with other messages (a retry that sends the conversation in another shape).
pub(crate) fn with_messages<'b>(req: &ChatRequest<'b>, messages: &'b [Message]) -> ChatRequest<'b> {
    ChatRequest {
        provider: req.provider,
        model: req.model,
        api_key: req.api_key.clone(),
        system: req.system.clone(),
        messages,
        tools: req.tools,
        temperature: req.temperature,
        top_p: req.top_p,
        max_tokens: req.max_tokens,
        extra: req.extra.clone(),
        cache_key: req.cache_key.clone(),
        pass_reasoning: req.pass_reasoning,
    }
}

/// `[builder]` with the key, the provider's headers (with Cloudflare's gateway header where it is needed)
/// and `Accept: [accept]` unless the provider's headers name one.
pub(crate) fn with_headers(mut builder: reqwest::RequestBuilder, req: &ChatRequest, accept: &str) -> reqwest::RequestBuilder {
    if let Some(key) = &req.api_key {
        // a provider the Cloudflare gateway reaches with its own stored key: the key here is the Cloudflare token
        builder = if req.provider.key_header.is_empty() {
            builder.bearer_auth(key)
        } else {
            builder.header(req.provider.key_header.as_str(), format!("Bearer {key}"))
        };
    }
    let headers = crate::cloudflare::request_headers(&req.provider.base_url, &req.provider.headers);
    if !headers.keys().any(|k| k.eq_ignore_ascii_case("accept")) {
        builder = builder.header(reqwest::header::ACCEPT, accept);
    }
    for (k, v) in &headers {
        builder = builder.header(k, v);
    }
    builder
}

/// Sends `[builder]`; gives up when `[cancel]` fires or no answer comes within `[timeout]`.
pub(crate) async fn send(
    builder: reqwest::RequestBuilder,
    cancel: &CancellationToken,
    timeout: Duration,
) -> Result<reqwest::Response, ProviderError> {
    tokio::select! {
        _ = cancel.cancelled() => Err(ProviderError::aborted()),
        r = tokio::time::timeout(timeout, builder.send()) => match r {
            Err(_) => Err(ProviderError::new(None, String::new(), "No response (timed out)".into())),
            Ok(Err(e)) => Err(ProviderError::new(None, String::new(), format!("Could not connect: {}", without_url(&e)))),
            Ok(Ok(r)) => Ok(r),
        }
    }
}

/// The error for a request the provider refused with `[status]`: the reason, the status and the provider's
/// own words (and, for Cloudflare's gateway, what its token needs).
pub(crate) fn http_failure(provider: &ProviderConfig, status: u16, text: &str) -> ProviderError {
    let body: String = text.chars().take(4000).collect();
    let (_, reason) = crate::provider::classify(Some(status), &body);
    let said = crate::provider::provider_message(&body, 300).map(|m| format!(". Provider said: {m}")).unwrap_or_else(|| {
        if body.trim().is_empty() { String::new() } else { format!(". Body: {}", body.chars().take(120).collect::<String>()) }
    });
    let hint = if provider.is_cloudflare_gateway() {
        crate::cloudflare::refused_hint(status, &body)
    } else if !provider.key_header.is_empty() {
        // through the gateway with the key stored in it: a refusal is about the token or about that key
        match crate::cloudflare::refused_hint(status, &body) {
            "" if matches!(status, 401 | 403) => crate::cloudflare::STORED_KEY_REFUSED,
            h => h,
        }
    } else {
        ""
    };
    let hint = if hint.is_empty() { String::new() } else { format!(". {hint}") };
    ProviderError::new(Some(status), body, format!("{reason} (HTTP {status}){said}{hint}"))
}

/// Providers that refused another provider's `extra_content` (a tool call's signature): it is left out of
/// their requests from then on, for as long as the program runs.
static EXTRA_REFUSED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);

fn extra_refused(provider: &ProviderConfig) -> bool {
    EXTRA_REFUSED.lock().map(|s| s.contains(&format!("{}|{}", provider.id, provider.base_url))).unwrap_or(false)
}

fn mark_extra_refused(provider: &ProviderConfig) {
    if let Ok(mut s) = EXTRA_REFUSED.lock() {
        s.insert(format!("{}|{}", provider.id, provider.base_url));
    }
}

fn has_extra(messages: &[Message]) -> bool {
    messages.iter().any(|m| matches!(m, Message::Assistant { tool_calls, .. } if tool_calls.iter().any(|c| c.extra.is_some())))
}

fn has_unsigned_calls(messages: &[Message]) -> bool {
    messages.iter().any(|m| matches!(m, Message::Assistant { tool_calls, .. } if tool_calls.iter().any(|c| c.extra.is_none())))
}

fn has_tool_parts(messages: &[Message]) -> bool {
    messages
        .iter()
        .any(|m| matches!(m, Message::Tool { .. }) || matches!(m, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty()))
}

fn strip_extra(messages: &mut [Message]) {
    for m in messages {
        if let Message::Assistant { tool_calls, .. } = m {
            for c in tool_calls {
                c.extra = None;
            }
        }
    }
}

/// `[messages]` with tool calls written as `<tool_call>` text and their results as `<tool_response>` user
/// text. With `[only_unsigned]`, only the replies that have a call without a signature (and their results):
/// Gemini refuses a function call of its own history that carries none.
pub fn calls_as_text(messages: &[Message], only_unsigned: bool) -> Vec<Message> {
    let mut out = Vec::with_capacity(messages.len());
    let mut converted: std::collections::HashSet<String> = Default::default();
    for m in messages {
        match m {
            Message::Assistant { content, reasoning, tool_calls } if !tool_calls.is_empty() => {
                let convert = !only_unsigned || tool_calls.iter().any(|c| c.extra.is_none() || c.name.trim().is_empty());
                if !convert {
                    out.push(m.clone());
                    continue;
                }
                let mut parts: Vec<String> = vec![];
                if !content.trim().is_empty() {
                    parts.push(content.trim().to_string());
                }
                for c in tool_calls {
                    if !c.id.is_empty() {
                        converted.insert(c.id.clone());
                    }
                    let args = if c.arguments.trim().is_empty() { "{}" } else { c.arguments.as_str() };
                    parts.push(format!("<tool_call>{{\"name\": {}, \"arguments\": {args}}}</tool_call>", json!(c.name)));
                }
                out.push(Message::Assistant { content: parts.join("\n"), reasoning: reasoning.clone(), tool_calls: vec![] });
            }
            Message::Tool { tool_call_id, content, .. }
                if !only_unsigned || tool_call_id.trim().is_empty() || converted.contains(tool_call_id) =>
            {
                out.push(Message::user(format!("<tool_response>\n{content}\n</tool_response>")));
            }
            other => out.push(other.clone()),
        }
    }
    out
}

/// Sends `[req]` and streams the answer to `[on_event]`. Thinking (`reasoning_content`, `reasoning` or
/// `<think>`), text and tool calls are told apart; the usage is read when the provider sends it.
///
/// A provider set to the Responses API ([`crate::provider::ProviderApi::Responses`]) is asked through
/// [`crate::responses`] instead, with the same events and the same result, so a caller never chooses.
///
/// A request refused with 400 or 422 for the shape of the conversation's tool calls is sent once more in a
/// shape that provider takes, as the app does: without another provider's `extra_content` (remembered for
/// the provider), with unsigned calls as text (Gemini's `thought_signature`), or with every call as text
/// (`function_response`).
pub async fn stream_chat(
    client: &reqwest::Client,
    req: &ChatRequest<'_>,
    on_event: &mut (dyn FnMut(StreamEvent) + Send),
    cancel: &CancellationToken,
    idle_timeout: Duration,
) -> Result<Completion, ProviderError> {
    if req.provider.api == crate::provider::ProviderApi::Responses {
        return crate::responses::stream_responses(client, req, on_event, cancel, idle_timeout).await;
    }
    let native = req.provider.uses_native_tools_for(req.model);
    let mut messages: Vec<Message> = req.messages.to_vec();
    let mut without_extra = extra_refused(req.provider);
    if without_extra {
        strip_extra(&mut messages);
    }
    let (mut unsigned_done, mut all_done) = (false, false);
    let resp = loop {
        let body = request_body(&with_messages(req, &messages), native);
        let builder = with_headers(client.post(chat_url(&req.provider.base_url)).json(&body), req, "text/event-stream");
        let resp = send(builder, cancel, idle_timeout).await?;
        let status = resp.status();
        if status.is_success() {
            break resp;
        }
        let text = resp.text().await.unwrap_or_default();
        let code = status.as_u16();
        if native && (code == 400 || code == 422) {
            let lower = text.to_lowercase();
            if !without_extra && has_extra(&messages) && lower.contains("extra_content") {
                mark_extra_refused(req.provider);
                strip_extra(&mut messages);
                without_extra = true;
                continue;
            }
            if !unsigned_done && has_unsigned_calls(&messages) && lower.contains("thought_signature") {
                messages = calls_as_text(&messages, true);
                unsigned_done = true;
                continue;
            }
            if !all_done && has_tool_parts(&messages) && lower.contains("function_response") {
                messages = calls_as_text(&messages, false);
                all_done = true;
                continue;
            }
        }
        return Err(http_failure(req.provider, code, &text));
    };
    let is_json =
        resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.contains("application/json"));

    let mut seg = Segmenter::new(!native);
    let mut out = Completion::default();
    let mut calls = CallAssembler::default();
    let mut text_calls: Vec<String> = vec![];
    let mut any_output = false;

    let mut handle =
        |v: &Value, out: &mut Completion, any: &mut bool, on_event: &mut (dyn FnMut(StreamEvent) + Send)| -> Result<(), ProviderError> {
            if let Some(err) = v.get("error") {
                let msg = err.get("message").and_then(Value::as_str).unwrap_or("The provider returned an error").to_string();
                let mut e = ProviderError::new(err.get("code").and_then(Value::as_u64).map(|c| c as u16), v.to_string(), msg);
                e.before_output = !*any;
                return Err(e);
            }
            if let Some(u) = usage_of(v) {
                out.usage = Some(u);
            }
            let Some(choice) = v.get("choices").and_then(|c| c.get(0)) else { return Ok(()) };
            let delta = choice.get("delta").or_else(|| choice.get("message")).cloned().unwrap_or(Value::Null);
            for key in ["reasoning_content", "reasoning"] {
                if let Some(r) = delta.get(key).and_then(Value::as_str).filter(|r| !r.is_empty()) {
                    *any = true;
                    out.reasoning.push_str(r);
                    on_event(StreamEvent::Reasoning(r.to_string()));
                    break;
                }
            }
            if let Some(t) = delta.get("content").and_then(Value::as_str).filter(|t| !t.is_empty()) {
                *any = true;
                for piece in seg.push(t) {
                    match piece {
                        Piece::Text(s) => {
                            out.text.push_str(&s);
                            on_event(StreamEvent::Text(s));
                        }
                        Piece::Thinking(s) => {
                            out.reasoning.push_str(&s);
                            on_event(StreamEvent::Reasoning(s));
                        }
                        Piece::ToolCall(j) => text_calls.push(j),
                    }
                }
            }
            if let Some(Value::Array(tc)) = delta.get("tool_calls") {
                *any = true;
                for piece in tc {
                    if let Some(name) = calls.push(piece) {
                        on_event(StreamEvent::ToolCallStarted(name));
                    }
                }
            }
            if let Some(r) = choice.get("finish_reason").and_then(Value::as_str) {
                out.finish_reason = Some(r.to_string());
            }
            Ok(())
        };

    if is_json {
        let text = resp
            .text()
            .await
            .map_err(|e| ProviderError::new(None, String::new(), format!("Cannot read the response: {}", without_url(&e))))?;
        let v: Value = serde_json::from_str(&text).map_err(|_| {
            ProviderError::new(None, text.clone(), format!("The response is not JSON: {}", text.chars().take(120).collect::<String>()))
        })?;
        handle(&v, &mut out, &mut any_output, on_event)?;
    } else {
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = vec![];
        'read: loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => {
                    let mut e = ProviderError::aborted();
                    e.before_output = !any_output;
                    return Err(e);
                }
                n = tokio::time::timeout(idle_timeout, stream.next()) => n,
            };
            let chunk = match next {
                Err(_) => {
                    let mut e = ProviderError::new(None, String::new(), "The provider response stalled (timed out)".into());
                    e.before_output = !any_output;
                    return Err(e);
                }
                Ok(None) => break,
                Ok(Some(Err(e))) => {
                    let mut e = ProviderError::new(None, String::new(), format!("Connection lost: {}", without_url(&e)));
                    e.before_output = !any_output;
                    return Err(e);
                }
                Ok(Some(Ok(c))) => c,
            };
            buf.extend_from_slice(&chunk);
            while let Some(nl) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=nl).collect();
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end_matches(['\n', '\r']);
                let Some(data) = line.strip_prefix("data:") else { continue };
                let data = data.trim();
                if data == "[DONE]" {
                    break 'read;
                }
                if data.is_empty() {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(data) {
                    handle(&v, &mut out, &mut any_output, on_event)?;
                }
            }
        }
    }
    for piece in seg.finish() {
        match piece {
            Piece::Text(s) => {
                out.text.push_str(&s);
                on_event(StreamEvent::Text(s));
            }
            Piece::Thinking(s) => {
                out.reasoning.push_str(&s);
                on_event(StreamEvent::Reasoning(s));
            }
            Piece::ToolCall(j) => text_calls.push(j),
        }
    }
    out.tool_calls = calls.finish();
    for (n, j) in text_calls.into_iter().enumerate() {
        match parse_text_call(&j, n) {
            Some(c) => out.tool_calls.push(c),
            None => out.unreadable_calls.push(j),
        }
    }
    Ok(out)
}

/// The error without the request's URL (it may carry a query the user put there).
fn without_url(e: &reqwest::Error) -> String {
    let mut s = e.to_string();
    if let Some(u) = e.url() {
        s = s.replace(u.as_str(), "(URL)");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{Reply, Server};

    #[test]
    fn assembler_joins_pieces_and_splits_same_index_ids() {
        let mut a = CallAssembler::default();
        a.push(&json!({"index":0,"id":"a","function":{"name":"read_file","arguments":"{\"pa"}}));
        a.push(&json!({"index":0,"function":{"arguments":"th\":\"x\"}"}}));
        a.push(&json!({"index":0,"id":"b","function":{"name":"glob","arguments":"{}"}}));
        let calls = a.finish();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].arguments, "{\"path\":\"x\"}");
        assert_eq!(calls[0].id, "a");
        assert_eq!(calls[1].name, "glob");
    }

    #[test]
    fn assembler_splits_on_new_id_after_empty_id_and_ignores_null_extra() {
        let mut a = CallAssembler::default();
        a.push(&json!({"index":0,"function":{"name":"foo","arguments":"{\"a\":1}"}}));
        a.push(&json!({"index":0,"id":"call_2","function":{"name":"bar","arguments":"{\"b\":2}"}}));
        let calls = a.finish();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].name, "foo");
        assert_eq!(calls[1].id, "call_2");
        assert_eq!(calls[1].name, "bar");

        let mut b = CallAssembler::default();
        b.push(&json!({"index":0,"id":"c1","function":{"name":"foo"},"extra_content":{"google":{"thought_signature":"sig123"}}}));
        b.push(&json!({"index":0,"function":{"arguments":"{}"},"extra_content":null}));
        let calls_b = b.finish();
        assert_eq!(calls_b.len(), 1);
        assert_eq!(calls_b[0].extra, Some(json!({"google":{"thought_signature":"sig123"}})));
    }

    #[test]
    fn assembler_handles_empty_id_new_name_delayed_id_and_repeated_name() {
        // 1. Non-empty id followed by empty id carrying a new tool name starts a new call
        let mut a = CallAssembler::default();
        assert_eq!(a.push(&json!({"index":0,"id":"c1","function":{"name":"foo","arguments":"{\"a\":1}"}})), Some("foo".into()));
        assert_eq!(a.push(&json!({"index":0,"function":{"name":"bar","arguments":"{\"b\":2}"}})), Some("bar".into()));
        let calls_a = a.finish();
        assert_eq!(calls_a.len(), 2);
        assert_eq!(calls_a[0].id, "c1");
        assert_eq!(calls_a[0].name, "foo");
        assert_eq!(calls_a[0].arguments, "{\"a\":1}");
        assert_eq!(calls_a[1].id, "call_1_0");
        assert_eq!(calls_a[1].name, "bar");
        assert_eq!(calls_a[1].arguments, "{\"b\":2}");

        // 2. Delayed id (chunk 1 has name only, chunk 2 has id + args) attaches to same call
        let mut b = CallAssembler::default();
        assert_eq!(b.push(&json!({"index":0,"function":{"name":"foo"}})), Some("foo".into()));
        assert_eq!(b.push(&json!({"index":0,"id":"c1","function":{"arguments":"{\"a\":1}"}})), None);
        let calls_b = b.finish();
        assert_eq!(calls_b.len(), 1);
        assert_eq!(calls_b[0].id, "c1");
        assert_eq!(calls_b[0].name, "foo");
        assert_eq!(calls_b[0].arguments, "{\"a\":1}");

        // 2b. Delayed id arriving mid-stream with partial args in chunk 1
        let mut b2 = CallAssembler::default();
        assert_eq!(b2.push(&json!({"index":0,"function":{"name":"foo","arguments":"{\"a\":"}})), Some("foo".into()));
        assert_eq!(b2.push(&json!({"index":0,"id":"c1","function":{"arguments":"1}"}})), None);
        let calls_b2 = b2.finish();
        assert_eq!(calls_b2.len(), 1);
        assert_eq!(calls_b2[0].id, "c1");
        assert_eq!(calls_b2[0].name, "foo");
        assert_eq!(calls_b2[0].arguments, "{\"a\":1}");

        // 3. Repeated name with empty id accumulates incomplete args into the same call
        let mut c = CallAssembler::default();
        assert_eq!(c.push(&json!({"index":0,"function":{"name":"foo","arguments":"{\"a\":"}})), Some("foo".into()));
        assert_eq!(c.push(&json!({"index":0,"function":{"name":"foo","arguments":"1}"}})), None);
        let calls_c = c.finish();
        assert_eq!(calls_c.len(), 1);
        assert_eq!(calls_c[0].name, "foo");
        assert_eq!(calls_c[0].arguments, "{\"a\":1}");

        // 3b. Repeated same name with empty id AFTER complete JSON starts a second call
        let mut d = CallAssembler::default();
        assert_eq!(d.push(&json!({"index":0,"id":"c1","function":{"name":"foo","arguments":"{\"a\":1}"}})), Some("foo".into()));
        assert_eq!(d.push(&json!({"index":0,"function":{"name":"foo","arguments":"{\"b\":2}"}})), Some("foo".into()));
        let calls_d = d.finish();
        assert_eq!(calls_d.len(), 2);
        assert_eq!(calls_d[0].id, "c1");
        assert_eq!(calls_d[0].arguments, "{\"a\":1}");
        assert_eq!(calls_d[1].id, "call_1_0");
        assert_eq!(calls_d[1].arguments, "{\"b\":2}");
    }

    #[test]
    fn back_to_back_objects_become_calls() {
        let mut a = CallAssembler::default();
        a.push(&json!({"index":0,"function":{"name":"grep","arguments":"{\"p\":\"}{\"}{\"p\":2}"}}));
        let calls = a.finish();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].arguments, "{\"p\":\"}{\"}");
    }

    #[test]
    fn user_message_with_images_sends_image_url_parts() {
        let m = Message::user_with_images("what is this?", vec!["data:image/png;base64,AAAA".into()]);
        let w = wire_messages("sys", &[m], true, false);
        let user = &w[1];
        assert_eq!(user["role"], "user");
        let parts = user["content"].as_array().unwrap();
        assert_eq!(parts[0], json!({ "type": "text", "text": "what is this?" }));
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,AAAA");
    }

    #[test]
    fn plain_user_message_stays_a_string() {
        let m = Message::user("hello");
        let w = wire_messages("sys", &[m], true, false);
        assert_eq!(w[1]["content"], "hello");
    }

    #[test]
    fn text_form_puts_calls_in_tags_and_joins_users() {
        let msgs = vec![
            Message::user("hi"),
            Message::Assistant {
                content: "ok".into(),
                reasoning: None,
                tool_calls: vec![ToolCall { id: "1".into(), name: "x".into(), arguments: "{\"a\":1}".into(), extra: None }],
            },
            Message::Tool { tool_call_id: "1".into(), name: "x".into(), content: "done".into() },
            Message::user("next"),
        ];
        let w = wire_messages("sys", &msgs, false, false);
        assert_eq!(w.len(), 4);
        assert!(w[2]["content"].as_str().unwrap().contains("<tool_call>"));
        assert_eq!(w[3]["role"], "user");
        assert!(w[3]["content"].as_str().unwrap().contains("<tool_response>\ndone"));
        assert!(w[3]["content"].as_str().unwrap().ends_with("next"));
    }

    #[test]
    fn native_form_keeps_roles_and_unanswered_calls_become_text() {
        let msgs = vec![
            Message::user("hi"),
            Message::Assistant {
                content: String::new(),
                reasoning: Some("r".into()),
                tool_calls: vec![
                    ToolCall { id: "1".into(), name: "x".into(), arguments: "".into(), extra: Some(json!({"g":1})) },
                    ToolCall { id: "2".into(), name: "y".into(), arguments: "{}".into(), extra: None },
                ],
            },
            Message::Tool { tool_call_id: "1".into(), name: "x".into(), content: "done".into() },
        ];
        let w = wire_messages("sys", &msgs, true, true);
        assert_eq!(w[2]["tool_calls"].as_array().unwrap().len(), 1);
        assert_eq!(w[2]["tool_calls"][0]["function"]["arguments"], "{}");
        assert_eq!(w[2]["tool_calls"][0]["extra_content"]["g"], 1);
        assert!(w[2]["content"].as_str().unwrap().contains("\"y\""));
        assert_eq!(w[2]["reasoning_content"], "r");
        assert_eq!(w[3]["role"], "tool");
    }

    #[test]
    fn body_layers_extra_fields_and_cache_key() {
        let mut p = ProviderConfig { id: "p".into(), base_url: "https://x.test/v1".into(), prompt_cache: true, ..Default::default() };
        p.extra_body.insert("temperature".into(), json!(0.1));
        let mut extra = Map::new();
        extra.insert("reasoning_effort".into(), json!("high"));
        let req = ChatRequest {
            provider: &p,
            model: "m",
            api_key: None,
            system: "s".into(),
            messages: &[],
            tools: &[],
            temperature: Some(0.7),
            top_p: None,
            max_tokens: Some(100),
            extra,
            cache_key: Some("arce-abc".into()),
            pass_reasoning: false,
        };
        let b = request_body(&req, true);
        assert_eq!(b["temperature"], 0.1);
        assert_eq!(b["reasoning_effort"], "high");
        assert_eq!(b["prompt_cache_key"], "arce-abc");
        assert_eq!(b["max_tokens"], 100);
    }

    #[test]
    fn chat_url_accepts_a_pasted_full_path() {
        assert_eq!(chat_url("https://a.test/v1/"), "https://a.test/v1/chat/completions");
        assert_eq!(chat_url("https://a.test/v1/chat/completions"), "https://a.test/v1/chat/completions");
    }

    #[test]
    fn usage_reads_both_cache_fields() {
        let u = usage_of(&json!({"usage":{"prompt_tokens":10,"completion_tokens":2,"prompt_tokens_details":{"cached_tokens":8}}})).unwrap();
        assert_eq!(u.cached, Some(8));
        let u = usage_of(&json!({"usage":{"prompt_tokens":10,"completion_tokens":2,"prompt_cache_hit_tokens":4}})).unwrap();
        assert_eq!(u.cached, Some(4));
        let u = usage_of(&json!({"usage":{"prompt_tokens":10,"completion_tokens":2}})).unwrap();
        assert_eq!(u.cached, None);
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    fn chat_req<'a>(p: &'a ProviderConfig, model: &'a str, messages: &'a [Message]) -> ChatRequest<'a> {
        ChatRequest {
            provider: p,
            model,
            api_key: Some("k".into()),
            system: "S".into(),
            messages,
            tools: &[],
            temperature: None,
            top_p: None,
            max_tokens: None,
            extra: Map::new(),
            cache_key: None,
            pass_reasoning: false,
        }
    }

    fn with_calls(signed: bool) -> Vec<Message> {
        vec![
            Message::user("go"),
            Message::Assistant {
                content: "Looking.".into(),
                reasoning: None,
                tool_calls: vec![ToolCall {
                    id: "c1".into(),
                    name: "glob".into(),
                    arguments: "{\"p\":\"*\"}".into(),
                    extra: signed.then(|| json!({"google": {"thought_signature": "sig"}})),
                }],
            },
            Message::Tool { tool_call_id: "c1".into(), name: "glob".into(), content: "a.rs".into() },
        ]
    }

    #[test]
    fn calls_become_text_for_a_provider_that_refuses_them() {
        let m = calls_as_text(&with_calls(false), true);
        assert!(
            matches!(&m[1], Message::Assistant { content, tool_calls, .. } if tool_calls.is_empty() && content == "Looking.\n<tool_call>{\"name\": \"glob\", \"arguments\": {\"p\":\"*\"}}</tool_call>")
        );
        assert!(matches!(&m[2], Message::User { content, .. } if content == "<tool_response>\na.rs\n</tool_response>"));
        // signed calls stay as they are unless every call is to become text
        assert_eq!(calls_as_text(&with_calls(true), true), with_calls(true));
        assert!(matches!(&calls_as_text(&with_calls(true), false)[2], Message::User { .. }));
    }

    #[tokio::test]
    async fn an_unsigned_call_that_gemini_refuses_is_sent_again_as_text() {
        let server = Server::start(|_, n| {
            if n == 0 {
                Reply::json(400, json!({"error": {"message": "Function call is missing a thought_signature in functionCall parts."}}))
            } else {
                Reply::sse(&[json!({"choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]})])
            }
        });
        let p = ProviderConfig { id: "g".into(), base_url: server.base.clone(), ..Default::default() };
        let msgs = with_calls(false);
        let mut ignore = |_e: StreamEvent| {};
        let c = stream_chat(&client(), &chat_req(&p, "gemini-x", &msgs), &mut ignore, &CancellationToken::new(), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(c.text, "ok");
        let sent = server.requests();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].json()["messages"][2].get("tool_calls").is_some());
        let second = sent[1].json();
        assert!(second["messages"][2].get("tool_calls").is_none());
        assert!(second["messages"][2]["content"].as_str().unwrap().contains("<tool_call>"));
        assert_eq!(second["messages"][3]["role"], "user");
        assert_eq!(sent[0].header("accept"), Some("text/event-stream"));
    }

    #[tokio::test]
    async fn another_providers_signature_is_left_out_once_refused() {
        let server = Server::start(|req, _| {
            if req.body.contains("extra_content") {
                Reply::json(400, json!({"error": {"message": "Unknown field: extra_content"}}))
            } else {
                Reply::sse(&[json!({"choices": [{"delta": {"content": "ok"}}]})])
            }
        });
        let p = ProviderConfig { id: "cb-test-extra".into(), base_url: server.base.clone(), ..Default::default() };
        let msgs = with_calls(true);
        let mut ignore = |_e: StreamEvent| {};
        for _ in 0..2 {
            stream_chat(&client(), &chat_req(&p, "m", &msgs), &mut ignore, &CancellationToken::new(), Duration::from_secs(5))
                .await
                .unwrap();
        }
        // refused once, then left out from the start
        assert_eq!(server.requests().len(), 3);
    }

    #[tokio::test]
    async fn the_model_tier_and_a_refusal_hint_reach_the_wire() {
        let server = Server::start(|_, _| Reply::json(401, json!({"error": {"message": "no"}})));
        let mut p = ProviderConfig { id: "o".into(), base_url: server.base.clone(), ..Default::default() };
        p.models.push(ModelConfig { id: "m".into(), service_tier: "flex".into(), ..Default::default() });
        let msgs = [Message::user("x")];
        let mut ignore = |_e: StreamEvent| {};
        let e = stream_chat(&client(), &chat_req(&p, "m", &msgs), &mut ignore, &CancellationToken::new(), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert_eq!(e.status, Some(401));
        assert_eq!(server.requests()[0].json()["service_tier"], "flex");
        // Cloudflare's gateway adds what its token needs
        let gw = ProviderConfig { base_url: crate::cloudflare::base_url("abc"), ..Default::default() };
        assert!(http_failure(&gw, 401, "{}").message.contains("Workers AI > Read"));
        assert!(!http_failure(&p, 401, "{}").message.contains("Workers AI"));
    }

    #[test]
    fn a_gateway_request_carries_the_gateway_header() {
        let mut p = ProviderConfig { base_url: crate::cloudflare::base_url("abc123"), ..Default::default() };
        p.headers.insert("X-Title".into(), "AInum".into());
        let msgs = [Message::user("x")];
        let req = chat_req(&p, "openai/gpt-4.1", &msgs);
        let built = with_headers(client().post(chat_url(&p.base_url)), &req, "text/event-stream").build().unwrap();
        assert_eq!(built.url().as_str(), "https://api.cloudflare.com/client/v4/accounts/abc123/ai/v1/chat/completions");
        assert_eq!(built.headers()["cf-aig-gateway-id"], "default");
        assert_eq!(built.headers()["authorization"], "Bearer k");
        assert_eq!(built.headers()["x-title"], "AInum");
        p.headers.insert("cf-aig-gateway-id".into(), "team".into());
        p.headers.insert("Accept".into(), "application/x-ndjson".into());
        let req = chat_req(&p, "m", &msgs);
        let built = with_headers(client().post(chat_url(&p.base_url)), &req, "text/event-stream").build().unwrap();
        assert_eq!(built.headers()["cf-aig-gateway-id"], "team");
        assert_eq!(built.headers().get_all("accept").iter().count(), 1);
        assert_eq!(built.headers()["accept"], "application/x-ndjson");
    }
}
