//! Wire shapes of the collaboration protocol (JSON). See `spec/collab/README.md` for the endpoints.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::crypto::SigParts;
use super::grant::{Grant, GrantRuntime, GrantState};
use super::meter::MeterView;
use super::scope::Scope;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_GUEST_NAME_CHARS: usize = 64;
pub const MAX_NOTE_CHARS: usize = 500;
pub const MAX_INTENDED_USE_CHARS: usize = 200;
pub const MAX_OWNER_NAME_CHARS: usize = 64;
/// The path of the chat route (the target string of its signature).
pub const PATH_CHAT: &str = "/v1/chat/completions";
pub const PATH_MODELS: &str = "/v1/models";

/// OpenAI-compatible error body: `{"error":{"message":"…","type":"ainum_error","code":"…"}}`.
pub fn error_json(code: &str, message: &str) -> Value {
    json!({"error": {"message": message, "type": "ainum_error", "code": code}})
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.prompt_tokens.saturating_add(self.completion_tokens)
    }
}

// ---- owner registration ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterOwnerRequest {
    pub public_key: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterOwnerResponse {
    pub owner_id: String,
    /// Shown once; the relay keeps only a hash.
    pub pairing_code: String,
    pub protocol: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingCodeResponse {
    pub pairing_code: String,
}

// ---- access requests ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    Pending,
    Approved,
    Denied,
    Cancelled,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessRequestCreate {
    pub pairing_code: String,
    pub guest_public_key: String,
    pub guest_name: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub intended_use: String,
    /// What the guest would like; the owner decides. Checked against the relay's limits and rejected if over.
    #[serde(default)]
    pub requested: Option<Scope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessRequestCreated {
    pub request_id: String,
    pub status: RequestStatus,
    pub expires_at: u64,
}

/// A request as the owner sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccessRequestView {
    pub request_id: String,
    pub status: RequestStatus,
    pub created_at: u64,
    pub expires_at: u64,
    pub guest_name: String,
    pub guest_fingerprint: String,
    pub guest_public_key: String,
    pub note: String,
    pub intended_use: String,
    pub requested: Option<Scope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessRequestList {
    pub requests: Vec<AccessRequestView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenState {
    /// Not approved (yet).
    NotIssued,
    /// The token is in this response; it is never shown again.
    Issued,
    AlreadyDelivered,
    /// The relay restarted before the guest fetched the token; ask for access again.
    Lost,
}

/// What the guest sees when it polls its request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestRequestStatus {
    pub request_id: String,
    pub status: RequestStatus,
    pub grant: Option<GrantView>,
    pub token: Option<String>,
    pub token_state: TokenState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    Approve,
    Deny,
    /// Deny and refuse every later request from the same guest key.
    Block,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Decision {
    pub decision: DecisionKind,
    /// Required for `approve`.
    #[serde(default)]
    pub scope: Option<Scope>,
    /// Lifetime of the grant in seconds; default 86400.
    #[serde(default)]
    pub ttl_secs: Option<u64>,
}

// ---- grants ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GrantView {
    pub grant_id: String,
    pub owner_id: String,
    pub owner_name: String,
    pub guest_name: String,
    pub guest_fingerprint: String,
    pub guest_public_key: String,
    pub scope: Scope,
    pub created_at: u64,
    pub expires_at: u64,
    pub state: GrantState,
    pub usage: MeterView,
}

impl GrantView {
    pub fn build(rt: &GrantRuntime, owner_name: &str, now: u64) -> Self {
        let g = &rt.grant;
        Self {
            grant_id: g.grant_id.clone(),
            owner_id: g.owner_id.clone(),
            owner_name: owner_name.to_string(),
            guest_name: g.guest_name.clone(),
            guest_fingerprint: g.guest_fingerprint.clone(),
            guest_public_key: g.guest_public_key.clone(),
            scope: g.scope.clone(),
            created_at: g.created_at,
            expires_at: g.expires_at,
            state: g.state(now),
            usage: rt.view(now),
        }
    }
}

impl GrantView {
    /// The grant record the owner agent keeps (`OwnerAgent::add_grant`) for an approved view.
    pub fn to_grant(&self) -> Grant {
        Grant {
            grant_id: self.grant_id.clone(),
            owner_id: self.owner_id.clone(),
            guest_public_key: self.guest_public_key.clone(),
            guest_fingerprint: self.guest_fingerprint.clone(),
            guest_name: self.guest_name.clone(),
            scope: self.scope.clone(),
            created_at: self.created_at,
            expires_at: self.expires_at,
            paused: self.state == GrantState::Paused,
            revoked_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantList {
    pub grants: Vec<GrantView>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GrantUpdate {
    #[serde(default)]
    pub paused: Option<bool>,
    /// Replaces the whole scope; validated like an approval.
    #[serde(default)]
    pub scope: Option<Scope>,
    /// New lifetime counted from now (extends or shortens).
    #[serde(default)]
    pub ttl_secs: Option<u64>,
}

/// One line of a grant's usage log. Never contains prompt or response text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageEntry {
    pub time: u64,
    pub model: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub status: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageList {
    pub entries: Vec<UsageEntry>,
}

// ---- owner socket frames ----

/// Relay -> owner agent, as JSON text frames of the WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RelayFrame {
    Hello { protocol: u32, owner_id: String },
    RequestPending { request: AccessRequestView },
    RequestUpdated { request_id: String, status: RequestStatus },
    Job(JobFrame),
    JobCancel { job_id: String },
}

/// A guest request handed to the owner agent. `body_b64` is the exact body the guest sent (standard base64).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobFrame {
    pub job_id: String,
    pub grant_id: String,
    pub method: String,
    /// Path and query exactly as the guest sent them (the target of the signature).
    pub path: String,
    pub body_b64: String,
    /// The guest's signature headers, if it sent them.
    pub sig: Option<SigParts>,
}

/// Owner agent -> relay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OwnerFrame {
    JobHead { job_id: String, status: u16, content_type: Option<String> },
    JobChunk { job_id: String, data_b64: String },
    JobEnd { job_id: String, usage: Usage },
    JobError { job_id: String, status: u16, code: String, message: String },
}

impl OwnerFrame {
    pub fn job_id(&self) -> &str {
        match self {
            OwnerFrame::JobHead { job_id, .. }
            | OwnerFrame::JobChunk { job_id, .. }
            | OwnerFrame::JobEnd { job_id, .. }
            | OwnerFrame::JobError { job_id, .. } => job_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_flat_json() {
        let f = RelayFrame::Job(JobFrame {
            job_id: "j".into(),
            grant_id: "g".into(),
            method: "POST".into(),
            path: "/v1/chat/completions".into(),
            body_b64: "e30=".into(),
            sig: None,
        });
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["type"], "job");
        assert_eq!(v["job_id"], "j");
        let back: RelayFrame = serde_json::from_value(v).unwrap();
        assert!(matches!(back, RelayFrame::Job(_)));
        let o = OwnerFrame::JobEnd { job_id: "j".into(), usage: Usage { prompt_tokens: 1, completion_tokens: 2 } };
        assert_eq!(serde_json::to_value(&o).unwrap()["usage"]["completion_tokens"], 2);
    }

    #[test]
    fn error_json_shape() {
        let v = error_json("x", "y");
        assert_eq!(v["error"]["code"], "x");
        assert_eq!(v["error"]["message"], "y");
    }
}
