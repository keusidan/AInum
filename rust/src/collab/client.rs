//! Helpers that build the requests of the two clients (owner and guest) and read the answers. They do no
//! network I/O: the caller sends the [`SignedRequest`] with its own HTTP client.

use serde_json::to_vec;

use super::clock::Clock;
use super::crypto::{self, HEADER_NONCE, HEADER_OWNER, HEADER_SIGNATURE, HEADER_TIMESTAMP, KeyPair, SigParts};
use super::protocol::{AccessRequestCreate, Decision, GrantUpdate, GuestRequestStatus, PATH_CHAT, PATH_MODELS, RegisterOwnerRequest};
use super::scope::Scope;

/// An HTTP request ready to be sent (`target` is the path and query; the base URL is the caller's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedRequest {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

fn signed(
    key: &KeyPair,
    clock: &dyn Clock,
    subject: &str,
    method: &str,
    target: &str,
    body: Vec<u8>,
    mut headers: Vec<(String, String)>,
) -> SignedRequest {
    let parts =
        crypto::sign_request(key, subject, method, target, clock.now(), &crypto::new_nonce(), &body).expect("fields without newlines");
    headers.extend(signature_headers(&parts));
    SignedRequest { method: method.to_ascii_uppercase(), target: target.to_string(), headers, body }
}

pub fn signature_headers(parts: &SigParts) -> Vec<(String, String)> {
    vec![
        (HEADER_TIMESTAMP.to_string(), parts.timestamp.to_string()),
        (HEADER_NONCE.to_string(), parts.nonce.clone()),
        (HEADER_SIGNATURE.to_string(), parts.signature.clone()),
    ]
}

pub fn bearer_header(token: &str) -> (String, String) {
    ("Authorization".to_string(), format!("Bearer {token}"))
}

fn json_headers() -> Vec<(String, String)> {
    vec![("Content-Type".to_string(), "application/json".to_string())]
}

/// Requests of the owner side. Every call but registration names the owner in `X-Ainum-Owner` and is signed
/// with subject `owner:<owner_id>`.
pub struct OwnerClient {
    key: KeyPair,
    owner_id: String,
}

impl OwnerClient {
    pub fn new(key: KeyPair, owner_id: &str) -> Self {
        Self { key, owner_id: owner_id.to_string() }
    }

    pub fn key(&self) -> &KeyPair {
        &self.key
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    /// The first call of a new owner: not yet known to the relay, so it is signed with subject
    /// `register:<public key>` to prove that the key is held. `registration_code` is only needed when the relay asks for one.
    pub fn register(key: &KeyPair, clock: &dyn Clock, display_name: &str, registration_code: Option<&str>) -> SignedRequest {
        let body = to_vec(&RegisterOwnerRequest { public_key: key.public_key(), display_name: display_name.to_string() }).unwrap();
        let mut headers = json_headers();
        if let Some(c) = registration_code {
            headers.push(("X-Ainum-Registration".to_string(), c.to_string()));
        }
        signed(key, clock, &format!("register:{}", key.public_key()), "POST", "/v1/collab/owners", body, headers)
    }

    fn call(&self, clock: &dyn Clock, method: &str, target: &str, body: Vec<u8>) -> SignedRequest {
        let mut headers = vec![(HEADER_OWNER.to_string(), self.owner_id.clone())];
        if !body.is_empty() {
            headers.extend(json_headers());
        }
        signed(&self.key, clock, &format!("owner:{}", self.owner_id), method, target, body, headers)
    }

    /// The WebSocket upgrade request of the owner socket.
    pub fn socket(&self, clock: &dyn Clock) -> SignedRequest {
        self.call(clock, "GET", "/v1/collab/owner/ws", Vec::new())
    }

    pub fn list_requests(&self, clock: &dyn Clock) -> SignedRequest {
        self.call(clock, "GET", "/v1/collab/owner/requests", Vec::new())
    }

    pub fn decide(&self, clock: &dyn Clock, request_id: &str, decision: &Decision) -> SignedRequest {
        self.call(clock, "POST", &format!("/v1/collab/owner/requests/{request_id}/decision"), to_vec(decision).unwrap())
    }

    pub fn list_grants(&self, clock: &dyn Clock) -> SignedRequest {
        self.call(clock, "GET", "/v1/collab/owner/grants", Vec::new())
    }

    pub fn update_grant(&self, clock: &dyn Clock, grant_id: &str, update: &GrantUpdate) -> SignedRequest {
        self.call(clock, "POST", &format!("/v1/collab/owner/grants/{grant_id}/update"), to_vec(update).unwrap())
    }

    pub fn revoke_grant(&self, clock: &dyn Clock, grant_id: &str) -> SignedRequest {
        self.call(clock, "POST", &format!("/v1/collab/owner/grants/{grant_id}/revoke"), b"{}".to_vec())
    }

    pub fn usage(&self, clock: &dyn Clock, grant_id: &str, limit: u32) -> SignedRequest {
        self.call(clock, "GET", &format!("/v1/collab/owner/grants/{grant_id}/usage?limit={limit}"), Vec::new())
    }

    pub fn rotate_pairing_code(&self, clock: &dyn Clock) -> SignedRequest {
        self.call(clock, "POST", "/v1/collab/owner/pairing-code", b"{}".to_vec())
    }

    pub fn deregister(&self, clock: &dyn Clock) -> SignedRequest {
        self.call(clock, "DELETE", "/v1/collab/owner", Vec::new())
    }
}

/// Requests of the guest side.
pub struct GuestClient {
    key: KeyPair,
    name: String,
}

impl GuestClient {
    /// A guest with a fresh key pair. Keep [`KeyPair::seed`] in the device's secret store.
    pub fn new(name: &str) -> Self {
        Self { key: KeyPair::generate(), name: name.to_string() }
    }

    pub fn with_key(name: &str, key: KeyPair) -> Self {
        Self { key, name: name.to_string() }
    }

    pub fn key(&self) -> &KeyPair {
        &self.key
    }

    /// `POST /v1/collab/owners/<owner_id>/requests`: asks the owner for access. Not signed (the key is not known
    /// to the relay yet); protected by the pairing code.
    pub fn access_request(
        &self,
        owner_id: &str,
        pairing_code: &str,
        note: &str,
        intended_use: &str,
        requested: Option<Scope>,
    ) -> SignedRequest {
        let body = AccessRequestCreate {
            pairing_code: pairing_code.to_string(),
            guest_public_key: self.key.public_key(),
            guest_name: self.name.clone(),
            note: note.to_string(),
            intended_use: intended_use.to_string(),
            requested,
        };
        SignedRequest {
            method: "POST".into(),
            target: format!("/v1/collab/owners/{owner_id}/requests"),
            headers: json_headers(),
            body: to_vec(&body).unwrap(),
        }
    }

    /// `GET /v1/collab/requests/<id>`: signed with the guest key; the token is returned once, on approval.
    pub fn poll_status(&self, clock: &dyn Clock, request_id: &str) -> SignedRequest {
        signed(&self.key, clock, &format!("request:{request_id}"), "GET", &format!("/v1/collab/requests/{request_id}"), Vec::new(), vec![])
    }

    pub fn cancel_request(&self, clock: &dyn Clock, request_id: &str) -> SignedRequest {
        signed(
            &self.key,
            clock,
            &format!("request:{request_id}"),
            "DELETE",
            &format!("/v1/collab/requests/{request_id}"),
            Vec::new(),
            vec![],
        )
    }

    pub fn parse_status(body: &[u8]) -> Result<GuestRequestStatus, serde_json::Error> {
        serde_json::from_slice(body)
    }

    /// The extra headers of a chat call for a grant that requires signatures. Add them to the usual
    /// `Authorization: Bearer <token>` of the OpenAI-compatible request; `body` is the exact JSON that is sent.
    pub fn chat_headers(&self, clock: &dyn Clock, grant_id: &str, body: &[u8]) -> Vec<(String, String)> {
        self.endpoint_headers(clock, grant_id, "POST", PATH_CHAT, body)
    }

    pub fn models_headers(&self, clock: &dyn Clock, grant_id: &str) -> Vec<(String, String)> {
        self.endpoint_headers(clock, grant_id, "GET", PATH_MODELS, b"")
    }

    pub fn endpoint_headers(&self, clock: &dyn Clock, grant_id: &str, method: &str, target: &str, body: &[u8]) -> Vec<(String, String)> {
        let parts = crypto::sign_request(&self.key, &format!("grant:{grant_id}"), method, target, clock.now(), &crypto::new_nonce(), body)
            .expect("fields without newlines");
        signature_headers(&parts)
    }
}
