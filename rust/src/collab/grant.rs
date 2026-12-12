//! A grant: what a guest may do with an owner's models, its lifecycle, and the checks made on every request.

use serde::{Deserialize, Serialize};

use super::meter::{Meter, MeterView, Ticket, UseError};
use super::scope::Scope;

/// Lifecycle of a grant. `Revoked` and `Expired` are final; `Paused` can be resumed.
///
/// ```text
/// (approved) -> Active <-> Paused
///                 |          |
///                 +-> Expired (time) / Revoked (owner), from any state
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantState {
    Active,
    Paused,
    Expired,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub grant_id: String,
    pub owner_id: String,
    /// The guest's Ed25519 public key (base64url) the grant is bound to.
    pub guest_public_key: String,
    pub guest_fingerprint: String,
    pub guest_name: String,
    pub scope: Scope,
    pub created_at: u64,
    pub expires_at: u64,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub revoked_at: Option<u64>,
}

impl Grant {
    /// Revoked beats expired beats paused.
    pub fn state(&self, now: u64) -> GrantState {
        if self.revoked_at.is_some() {
            GrantState::Revoked
        } else if now >= self.expires_at {
            GrantState::Expired
        } else if self.paused {
            GrantState::Paused
        } else {
            GrantState::Active
        }
    }

    /// Why the grant cannot be used right now, if it cannot.
    pub fn state_error(&self, now: u64) -> Option<UseError> {
        match self.state(now) {
            GrantState::Revoked => Some(UseError::GrantRevoked),
            GrantState::Expired => Some(UseError::GrantExpired),
            GrantState::Paused => Some(UseError::GrantPaused),
            GrantState::Active => None,
        }
    }
}

/// What a request asks for, as far as the grant is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseRequest<'a> {
    pub model: &'a str,
    pub route: &'a str,
    pub uses_tools: bool,
    /// Estimated cost in tokens that is reserved until the request finishes.
    pub estimated_tokens: u64,
}

/// A grant together with its meter: the unit both the relay and the owner agent keep per grant.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantRuntime {
    pub grant: Grant,
    #[serde(default)]
    pub meter: Meter,
}

impl GrantRuntime {
    pub fn new(grant: Grant) -> Self {
        Self { grant, meter: Meter::new() }
    }

    /// State checks, then scope checks (no metering, nothing reserved).
    pub fn check(&self, now: u64, req: &UseRequest<'_>) -> Result<(), UseError> {
        self.grant.state_error(now).map_or(Ok(()), Err)?;
        if !self.grant.scope.allows_route(req.route) {
            return Err(UseError::RouteNotGranted);
        }
        if !self.grant.scope.allows_model(req.model) {
            return Err(UseError::ModelNotGranted);
        }
        if req.uses_tools && !self.grant.scope.allow_tools {
            return Err(UseError::ToolsNotAllowed);
        }
        Ok(())
    }

    /// [`GrantRuntime::check`], then the meter. Nothing is reserved on failure.
    pub fn admit(&mut self, now: u64, req: &UseRequest<'_>) -> Result<Ticket, UseError> {
        self.check(now, req)?;
        self.meter.admit(now, &self.grant.scope, self.grant.created_at, req.estimated_tokens)
    }

    pub fn finish(&mut self, now: u64, ticket: Ticket, actual_tokens: u64) {
        self.meter.finish(now, &self.grant.scope, self.grant.created_at, ticket, actual_tokens);
    }

    pub fn abort(&mut self, ticket: Ticket) {
        self.meter.abort(ticket);
    }

    pub fn view(&self, now: u64) -> MeterView {
        self.meter.view(now, &self.grant.scope, self.grant.created_at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant() -> Grant {
        Grant {
            grant_id: "grt_1".into(),
            owner_id: "own_1".into(),
            guest_public_key: "k".into(),
            guest_fingerprint: "f".into(),
            guest_name: "g".into(),
            scope: Scope::conservative(vec!["m1".into()]),
            created_at: 100,
            expires_at: 200,
            paused: false,
            revoked_at: None,
        }
    }

    fn req(model: &str) -> UseRequest<'_> {
        UseRequest { model, route: "chat", uses_tools: false, estimated_tokens: 10 }
    }

    #[test]
    fn state_precedence() {
        let mut g = grant();
        assert_eq!(g.state(150), GrantState::Active);
        g.paused = true;
        assert_eq!(g.state(150), GrantState::Paused);
        assert_eq!(g.state(200), GrantState::Expired);
        g.revoked_at = Some(120);
        assert_eq!(g.state(150), GrantState::Revoked);
    }

    #[test]
    fn admit_checks_in_order() {
        let mut rt = GrantRuntime::new(grant());
        assert!(rt.admit(150, &req("m1")).is_ok());
        assert_eq!(rt.admit(150, &req("m2")), Err(UseError::ModelNotGranted));
        assert_eq!(rt.admit(150, &UseRequest { uses_tools: true, ..req("m1") }), Err(UseError::ToolsNotAllowed));
        assert_eq!(rt.admit(150, &UseRequest { route: "files", ..req("m1") }), Err(UseError::RouteNotGranted));
        assert_eq!(rt.admit(200, &req("m1")), Err(UseError::GrantExpired));
        rt.grant.paused = true;
        assert_eq!(rt.admit(150, &req("m1")), Err(UseError::GrantPaused));
        rt.grant.revoked_at = Some(1);
        assert_eq!(rt.admit(150, &req("m1")), Err(UseError::GrantRevoked));
    }

    #[test]
    fn runtime_serializes_without_reservations() {
        let mut rt = GrantRuntime::new(grant());
        let t = rt.admit(150, &req("m1")).unwrap();
        let json = serde_json::to_string(&rt).unwrap();
        let mut back: GrantRuntime = serde_json::from_str(&json).unwrap();
        assert_eq!(back.view(150).inflight, 0);
        rt.finish(151, t, 5);
        assert_eq!(rt.view(151).total_tokens, 5);
        back.meter.clear_inflight();
    }
}
