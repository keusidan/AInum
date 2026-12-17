//! The HTTP calls to the relay. The requests are built and signed by `arce_base::collab::client`; this
//! sends them and reads the answers. Nothing here can see the owner's API key (it is never given to
//! this module), and every text that may reach the screen has tokens scrubbed.

use std::time::Duration;

use arce_base::collab::client::SignedRequest;
use arce_base::collab::crypto::redact_tokens;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// A failed call: an HTTP status and the relay's error code, or a network failure (`status == 0`).
#[derive(Debug, Clone)]
pub struct RelayError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl RelayError {
    pub fn network(message: impl Into<String>) -> RelayError {
        RelayError { status: 0, code: "network".into(), message: message.into() }
    }

    pub fn is_network(&self) -> bool {
        self.status == 0
    }
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_network() {
            return write!(f, "Can't connect to the relay ({})", self.message);
        }
        match explain(&self.code) {
            Some(why) => write!(f, "{why} ({} · HTTP {})", self.code, self.status),
            None => write!(f, "The relay refused: {} ({} · HTTP {})", self.message, self.code, self.status),
        }
    }
}

impl std::error::Error for RelayError {}

/// What a relay error code means to a person.
pub fn explain(code: &str) -> Option<&'static str> {
    Some(match code {
        "invalid_invite" => "Invalid invite (wrong code, or the owner was not found)",
        "pairing_rate_limited" => "Too many wrong invite codes. Wait a while",
        "already_pending" => "A request to this owner is already waiting for approval",
        "owner_inbox_full" => "The owner's inbox is full. Try again later",
        "scope_invalid" => "This is over the relay's limits",
        "unknown_owner" | "owner_missing" => "This relay doesn't know you (you may need to register again)",
        "signature_invalid" | "signature_malformed" | "signature_bad_key" => "The signature was not accepted (wrong key)",
        "signature_timestamp" => "The signature time is off (this device's clock is wrong)",
        "signature_replayed" | "signature_nonce_invalid" => "The signature was not accepted",
        "registration_code_invalid" => "Wrong registration code for this relay (--registration-code)",
        "owners_full" => "This relay no longer accepts owners",
        "already_registered" => "This key is already registered",
        "request_not_pending" => "That request has already been decided",
        "grant_final" => "That grant has ended and can't be changed",
        "unknown_request" | "unknown_grant" => "The relay has no such request or grant",
        "too_many_grants" => "Too many grants. Revoke the ones you don't use",
        "ip_rate_limited" | "rate_limited" => "Too many requests. Wait a while",
        "grant_revoked" => "This share was revoked",
        "grant_expired" => "This share has expired",
        "grant_paused" => "This share is paused",
        "invalid_token" | "missing_token" => "The share token can't be used (revoked or expired)",
        "owner_unavailable" => "The owner is offline. Try again in a while",
        _ => return None,
    })
}

#[derive(Clone)]
pub struct RelayHttp {
    base: String,
    client: reqwest::Client,
}

impl RelayHttp {
    pub fn new(base: &str, connect_timeout: Duration, timeout: Duration) -> RelayHttp {
        let client = arce_base::http::client_builder()
            .connect_timeout(connect_timeout)
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("arce-ai-cli/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        RelayHttp { base: base.trim_end_matches('/').to_string(), client }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Sends a prepared request and returns the JSON answer of a 2xx, or the relay's error.
    pub async fn send(&self, req: &SignedRequest) -> Result<Value, RelayError> {
        let method = reqwest::Method::from_bytes(req.method.as_bytes()).map_err(|e| RelayError::network(e.to_string()))?;
        let mut b = self.client.request(method, format!("{}{}", self.base, req.target)).body(req.body.clone());
        for (k, v) in &req.headers {
            b = b.header(k, v);
        }
        read(b).await
    }

    /// `GET <path>` with a bearer token (and extra headers, such as signatures).
    pub async fn get_bearer(&self, path: &str, token: &str, extra: &[(String, String)]) -> Result<Value, RelayError> {
        let mut b = self.client.get(format!("{}{path}", self.base)).bearer_auth(token);
        for (k, v) in extra {
            b = b.header(k, v);
        }
        read(b).await
    }

    pub async fn send_typed<T: DeserializeOwned>(&self, req: &SignedRequest) -> Result<T, RelayError> {
        let v = self.send(req).await?;
        serde_json::from_value(v).map_err(|_| RelayError {
            status: 502,
            code: "bad_answer".into(),
            message: "the relay's answer has an unexpected shape".into(),
        })
    }
}

async fn read(b: reqwest::RequestBuilder) -> Result<Value, RelayError> {
    let resp = b.send().await.map_err(|e| RelayError::network(redact_tokens(&e.without_url().to_string())))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.map_err(|e| RelayError::network(redact_tokens(&e.without_url().to_string())))?;
    let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        return Ok(json);
    }
    let code = json.pointer("/error/code").and_then(Value::as_str).unwrap_or("error").to_string();
    let message = json.pointer("/error/message").and_then(Value::as_str).unwrap_or("").chars().take(300).collect::<String>();
    Err(RelayError { status, code, message: redact_tokens(&message) })
}

/// `http://host` -> `ws://host`, `https://host` -> `wss://host`.
pub fn websocket_base(http_base: &str) -> String {
    if let Some(rest) = http_base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = http_base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        http_base.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_addresses() {
        assert_eq!(websocket_base("https://r.example.com"), "wss://r.example.com");
        assert_eq!(websocket_base("http://127.0.0.1:1"), "ws://127.0.0.1:1");
    }

    #[test]
    fn errors_read_plainly_and_keep_the_code() {
        let e = RelayError { status: 403, code: "invalid_invite".into(), message: "x".into() };
        let s = e.to_string();
        assert!(s.contains("invite") && s.contains("invalid_invite"), "{s}");
        let e = RelayError { status: 418, code: "odd".into(), message: "tea".into() };
        assert!(e.to_string().contains("tea"));
        assert!(RelayError::network("refused").to_string().contains("Can't connect"));
    }
}
