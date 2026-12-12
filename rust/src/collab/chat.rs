//! The parts of an OpenAI-compatible chat request and response the collaboration layer needs:
//! which model, streaming or not, tools or not, the estimated cost, and the usage actually spent.

use serde_json::Value;

use super::meter::estimate_tokens;
use super::protocol::Usage;

/// What the grant checks look at in a chat request body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatInfo {
    pub model: String,
    pub stream: bool,
    pub uses_tools: bool,
    /// `max_completion_tokens` or `max_tokens`, if given.
    pub max_tokens: Option<u64>,
    /// Number of choices asked for (`n`, default 1).
    pub choices: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatParseError {
    NotJson,
    NotAnObject,
    ModelMissing,
}

impl ChatParseError {
    pub fn code(self) -> &'static str {
        match self {
            ChatParseError::NotJson => "invalid_body",
            ChatParseError::NotAnObject => "invalid_body",
            ChatParseError::ModelMissing => "model_missing",
        }
    }
}

pub fn parse_chat_request(body: &[u8]) -> Result<ChatInfo, ChatParseError> {
    let v: Value = serde_json::from_slice(body).map_err(|_| ChatParseError::NotJson)?;
    let obj = v.as_object().ok_or(ChatParseError::NotAnObject)?;
    let model = obj.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()).ok_or(ChatParseError::ModelMissing)?.to_string();
    let non_empty = |k: &str| obj.get(k).is_some_and(|x| x.as_array().is_some_and(|a| !a.is_empty()) || (!x.is_array() && !x.is_null()));
    let max_tokens = obj.get("max_completion_tokens").and_then(Value::as_u64).or_else(|| obj.get("max_tokens").and_then(Value::as_u64));
    Ok(ChatInfo {
        model,
        stream: obj.get("stream").and_then(Value::as_bool).unwrap_or(false),
        uses_tools: non_empty("tools") || non_empty("functions"),
        max_tokens,
        choices: obj.get("n").and_then(Value::as_u64).unwrap_or(1).max(1),
    })
}

/// Estimated cost reserved at admission: the prompt (estimated from the body size) plus the completion
/// (`max_tokens` times the number of choices, or `assumed_max_tokens` when the request names no limit).
pub fn estimated_cost(body_len: usize, info: &ChatInfo, assumed_max_tokens: u64) -> u64 {
    let completion = info.max_tokens.unwrap_or(assumed_max_tokens).saturating_mul(info.choices);
    estimate_tokens(body_len).saturating_add(completion)
}

/// The `job_error` codes that mean "the grant (or its budget) ended while the answer was running". After a
/// `job_head` such an error ends the guest's stream in an orderly way (see [`sse_error_tail`]) instead of
/// aborting the connection. Same strings as the refusals of [`super::meter::UseError`].
pub fn is_stream_stop_code(code: &str) -> bool {
    matches!(code, "grant_revoked" | "grant_paused" | "grant_expired" | "budget_exceeded")
}

/// What the guest of a server-sent-events answer is sent when the answer is cut for a reason the owner
/// chose: an OpenAI-style error event, then the usual `[DONE]`, so that a stream reader ends cleanly and
/// can show the reason. `code` and `message` are put into a JSON string, never into the framing.
pub fn sse_error_tail(code: &str, message: &str) -> Vec<u8> {
    format!("data: {}\n\ndata: [DONE]\n\n", super::protocol::error_json(code, message)).into_bytes()
}

/// Length of the longest prefix of an SSE byte stream that ends on an event boundary (an empty line), 0 if
/// there is none. Bytes after it are the start of an event that is not complete yet.
pub fn sse_complete_prefix(buf: &[u8]) -> usize {
    let mut end = 0;
    let mut i = 0;
    while i < buf.len() {
        if buf[i..].starts_with(b"\r\n\r\n") {
            i += 4;
            end = i;
        } else if buf[i..].starts_with(b"\n\n") || buf[i..].starts_with(b"\r\r") {
            i += 2;
            end = i;
        } else {
            i += 1;
        }
    }
    end
}

/// Collects the token usage of a response while its bytes stream by (without keeping the text).
#[derive(Debug)]
pub struct UsageTracker {
    stream: bool,
    line: Vec<u8>,
    skipping_long_line: bool,
    body: Vec<u8>,
    body_overflow: bool,
    reported: Option<Usage>,
    content_bytes: u64,
}

const MAX_LINE: usize = 1 << 20;
const MAX_BODY: usize = 8 << 20;

impl UsageTracker {
    pub fn new(stream: bool) -> Self {
        Self {
            stream,
            line: Vec::new(),
            skipping_long_line: false,
            body: Vec::new(),
            body_overflow: false,
            reported: None,
            content_bytes: 0,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        if !self.stream {
            if self.body.len() + chunk.len() <= MAX_BODY {
                self.body.extend_from_slice(chunk);
            } else {
                self.body_overflow = true;
                self.content_bytes += chunk.len() as u64;
            }
            return;
        }
        for &b in chunk {
            if b == b'\n' {
                if !self.skipping_long_line {
                    let line = std::mem::take(&mut self.line);
                    self.sse_line(&line);
                }
                self.line.clear();
                self.skipping_long_line = false;
            } else if !self.skipping_long_line {
                if self.line.len() >= MAX_LINE {
                    self.skipping_long_line = true;
                    self.content_bytes += self.line.len() as u64;
                    self.line.clear();
                } else {
                    self.line.push(b);
                }
            }
        }
    }

    fn sse_line(&mut self, line: &[u8]) {
        let Ok(text) = std::str::from_utf8(line) else { return };
        let Some(data) = text.trim_end_matches('\r').strip_prefix("data:") else { return };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return;
        }
        if let Ok(v) = serde_json::from_str::<Value>(data) {
            self.observe(&v, true);
        }
    }

    fn observe(&mut self, v: &Value, delta: bool) {
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            let p = u.get("prompt_tokens").and_then(Value::as_u64);
            let c = u.get("completion_tokens").and_then(Value::as_u64);
            if p.is_some() || c.is_some() {
                self.reported = Some(Usage { prompt_tokens: p.unwrap_or(0), completion_tokens: c.unwrap_or(0) });
            }
        }
        let key = if delta { "delta" } else { "message" };
        if let Some(choices) = v.get("choices").and_then(Value::as_array) {
            for c in choices {
                let Some(d) = c.get(key) else { continue };
                for f in ["content", "reasoning_content", "reasoning"] {
                    if let Some(s) = d.get(f).and_then(Value::as_str) {
                        self.content_bytes += s.len() as u64;
                    }
                }
                if let Some(calls) = d.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        if let Some(s) = call.pointer("/function/arguments").and_then(Value::as_str) {
                            self.content_bytes += s.len() as u64;
                        }
                    }
                }
            }
        }
    }

    /// The usage reported by the upstream if there was one, else an estimate from `prompt_bytes` and the
    /// text that was received.
    pub fn finish(mut self, prompt_bytes: usize) -> Usage {
        if !self.stream && !self.body_overflow {
            let body = std::mem::take(&mut self.body);
            if let Ok(v) = serde_json::from_slice::<Value>(&body) {
                self.observe(&v, false);
            } else {
                self.content_bytes += body.len() as u64;
            }
        }
        if self.stream && !self.line.is_empty() && !self.skipping_long_line {
            let line = std::mem::take(&mut self.line);
            self.sse_line(&line);
        }
        match self.reported {
            Some(u) => u,
            None => Usage { prompt_tokens: estimate_tokens(prompt_bytes), completion_tokens: estimate_tokens(self.content_bytes as usize) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_request() {
        let i = parse_chat_request(br#"{"model":"m","stream":true,"max_tokens":50,"n":2,"tools":[{"type":"function"}]}"#).unwrap();
        assert_eq!((i.model.as_str(), i.stream, i.uses_tools, i.max_tokens, i.choices), ("m", true, true, Some(50), 2));
        let i = parse_chat_request(br#"{"model":"m","tools":[],"functions":null}"#).unwrap();
        assert!(!i.uses_tools && !i.stream && i.max_tokens.is_none() && i.choices == 1);
        assert_eq!(parse_chat_request(b"nope"), Err(ChatParseError::NotJson));
        assert_eq!(parse_chat_request(b"[]"), Err(ChatParseError::NotAnObject));
        assert_eq!(parse_chat_request(br#"{"messages":[]}"#), Err(ChatParseError::ModelMissing));
    }

    #[test]
    fn cost_estimate() {
        let i = parse_chat_request(br#"{"model":"m","max_tokens":100,"n":2}"#).unwrap();
        assert_eq!(estimated_cost(30, &i, 4096), 10 + 200);
        let j = parse_chat_request(br#"{"model":"m"}"#).unwrap();
        assert_eq!(estimated_cost(30, &j, 4096), 10 + 4096);
    }

    #[test]
    fn stream_usage_reported_and_split_across_chunks() {
        let mut t = UsageTracker::new(true);
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3}}\n\ndata: [DONE]\n\n";
        for part in sse.as_bytes().chunks(5) {
            t.feed(part);
        }
        assert_eq!(t.finish(1000), Usage { prompt_tokens: 7, completion_tokens: 3 });
    }

    #[test]
    fn stream_usage_estimated_without_report() {
        let mut t = UsageTracker::new(true);
        t.feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"abcdef\"}}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"abc\"}}]}\n\n");
        assert_eq!(t.finish(9), Usage { prompt_tokens: 3, completion_tokens: 3 });
    }

    #[test]
    fn stream_stop_tail_is_a_complete_event_pair() {
        let t = String::from_utf8(sse_error_tail("grant_revoked", "this access was \"revoked\"\ndata: x")).unwrap();
        assert!(t.ends_with("\n\ndata: [DONE]\n\n"), "{t}");
        let first = t.split("\n\n").next().unwrap();
        let json: Value = serde_json::from_str(first.strip_prefix("data: ").unwrap()).unwrap();
        assert_eq!((json["error"]["code"].as_str(), json["error"]["type"].as_str()), (Some("grant_revoked"), Some("ainum_error")));
        assert_eq!(t.matches("\n\n").count(), 2, "a newline in the message must not add an event");
        assert!(is_stream_stop_code("grant_paused") && !is_stream_stop_code("upstream_interrupted"));
    }

    #[test]
    fn complete_prefix_stops_at_the_last_event_boundary() {
        assert_eq!(sse_complete_prefix(b""), 0);
        assert_eq!(sse_complete_prefix(b"data: {\"a\"}"), 0);
        assert_eq!(sse_complete_prefix(b"data: 1\n\ndata: 2"), 9);
        assert_eq!(sse_complete_prefix(b"data: 1\n\ndata: 2\n\n"), 18);
        assert_eq!(sse_complete_prefix(b"data: 1\r\n\r\ndata: 2\r\n"), 11);
        assert_eq!(sse_complete_prefix(b"data: 1\n"), 0);
    }

    #[test]
    fn plain_body_usage() {
        let mut t = UsageTracker::new(false);
        t.feed(br#"{"choices":[{"message":{"content":"x"}}],"usage":{"prompt_tokens":4,"completion_tokens":5,"total_tokens":9}}"#);
        assert_eq!(t.finish(0).total(), 9);
        let mut t = UsageTracker::new(false);
        t.feed(br#"{"choices":[{"message":{"content":"123456"}}]}"#);
        assert_eq!(t.finish(3), Usage { prompt_tokens: 1, completion_tokens: 2 });
    }
}
