//! Usage metering for one grant: token budget per window, requests per minute and concurrency.
//!
//! All times are unix seconds. A request is admitted with an estimated cost that is reserved until it is
//! finished with the real cost (or aborted). Requests that are refused are not counted.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use super::scope::Scope;

/// Length of the requests-per-minute window.
pub const RPM_WINDOW_SECS: u64 = 60;

/// Conservative token estimate for `bytes` bytes of text: `ceil(bytes / 3)`. For English this over-counts
/// (about 4 bytes per token); for Japanese (3 bytes per character, about one token per character) it is close.
pub fn estimate_tokens(bytes: usize) -> u64 {
    (bytes as u64).div_ceil(3)
}

/// Why a request is refused. The code strings and HTTP statuses are part of the protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UseError {
    GrantRevoked,
    GrantExpired,
    GrantPaused,
    ModelNotGranted,
    RouteNotGranted,
    ToolsNotAllowed,
    TooManyConcurrent,
    RateLimited { retry_after_secs: u64 },
    BudgetExceeded { retry_after_secs: Option<u64> },
}

impl UseError {
    pub fn code(&self) -> &'static str {
        match self {
            UseError::GrantRevoked => "grant_revoked",
            UseError::GrantExpired => "grant_expired",
            UseError::GrantPaused => "grant_paused",
            UseError::ModelNotGranted => "model_not_granted",
            UseError::RouteNotGranted => "route_not_granted",
            UseError::ToolsNotAllowed => "tools_not_allowed",
            UseError::TooManyConcurrent => "too_many_concurrent",
            UseError::RateLimited { .. } => "rate_limited",
            UseError::BudgetExceeded { .. } => "budget_exceeded",
        }
    }

    pub fn http_status(&self) -> u16 {
        match self {
            UseError::GrantRevoked | UseError::GrantExpired => 401,
            UseError::GrantPaused | UseError::ModelNotGranted | UseError::RouteNotGranted | UseError::ToolsNotAllowed => 403,
            UseError::TooManyConcurrent | UseError::RateLimited { .. } | UseError::BudgetExceeded { .. } => 429,
        }
    }

    pub fn retry_after_secs(&self) -> Option<u64> {
        match self {
            UseError::RateLimited { retry_after_secs } => Some(*retry_after_secs),
            UseError::BudgetExceeded { retry_after_secs } => *retry_after_secs,
            _ => None,
        }
    }

    /// A message that is safe to show to the guest (never contains secrets or owner details).
    pub fn message(&self) -> &'static str {
        match self {
            UseError::GrantRevoked => "this access was revoked by the owner",
            UseError::GrantExpired => "this access has expired",
            UseError::GrantPaused => "this access is paused by the owner",
            UseError::ModelNotGranted => "this model is not part of the granted access",
            UseError::RouteNotGranted => "this endpoint is not part of the granted access",
            UseError::ToolsNotAllowed => "tools and functions are not part of the granted access",
            UseError::TooManyConcurrent => "too many requests are running at the same time",
            UseError::RateLimited { .. } => "too many requests per minute",
            UseError::BudgetExceeded { .. } => "the token budget of this access is used up",
        }
    }
}

impl std::fmt::Display for UseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code(), self.message())
    }
}

impl std::error::Error for UseError {}

/// A reservation handed out by [`Meter::admit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ticket(pub u64);

/// What the owner and the guest see of the meter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeterView {
    /// Tokens used in the current window.
    pub used_tokens: u64,
    /// Tokens left in the current window (reservations of running requests included as used).
    pub remaining_tokens: u64,
    /// End of the current window, `null` for a lifetime budget.
    pub window_ends_at: Option<u64>,
    pub total_tokens: u64,
    pub total_requests: u64,
    pub inflight: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Meter {
    window_index: u64,
    used_tokens: u64,
    total_tokens: u64,
    total_requests: u64,
    recent: VecDeque<u64>,
    #[serde(skip)]
    reserved: BTreeMap<u64, u64>,
    #[serde(skip)]
    next_ticket: u64,
}

impl Meter {
    pub fn new() -> Self {
        Self::default()
    }

    fn roll(&mut self, now: u64, scope: &Scope, created_at: u64) {
        let idx = Self::index(now, scope, created_at);
        if idx != self.window_index {
            self.window_index = idx;
            self.used_tokens = 0;
        }
    }

    fn index(now: u64, scope: &Scope, created_at: u64) -> u64 {
        match scope.budget.period_secs {
            Some(p) if p > 0 => now.saturating_sub(created_at) / p,
            _ => 0,
        }
    }

    fn window_end(idx: u64, scope: &Scope, created_at: u64) -> Option<u64> {
        scope.budget.period_secs.filter(|p| *p > 0).map(|p| created_at.saturating_add(idx.saturating_add(1).saturating_mul(p)))
    }

    fn reserved_sum(&self) -> u64 {
        self.reserved.values().fold(0u64, |a, b| a.saturating_add(*b))
    }

    /// Checks concurrency, requests per minute and budget (in this order) and reserves `estimated_tokens`.
    pub fn admit(&mut self, now: u64, scope: &Scope, created_at: u64, estimated_tokens: u64) -> Result<Ticket, UseError> {
        self.roll(now, scope, created_at);
        if self.reserved.len() as u64 >= u64::from(scope.max_concurrency) {
            return Err(UseError::TooManyConcurrent);
        }
        while self.recent.front().is_some_and(|t| t.saturating_add(RPM_WINDOW_SECS) <= now) {
            self.recent.pop_front();
        }
        if self.recent.len() as u64 >= u64::from(scope.requests_per_minute) {
            let oldest = *self.recent.front().expect("non-empty when the limit is reached");
            return Err(UseError::RateLimited { retry_after_secs: oldest.saturating_add(RPM_WINDOW_SECS).saturating_sub(now).max(1) });
        }
        let committed = self.used_tokens.saturating_add(self.reserved_sum());
        if committed.saturating_add(estimated_tokens) > scope.budget.tokens {
            let retry = Self::window_end(self.window_index, scope, created_at).map(|end| end.saturating_sub(now).max(1));
            return Err(UseError::BudgetExceeded { retry_after_secs: retry });
        }
        self.recent.push_back(now);
        self.next_ticket += 1;
        self.reserved.insert(self.next_ticket, estimated_tokens);
        Ok(Ticket(self.next_ticket))
    }

    /// Releases the reservation and books the real cost.
    pub fn finish(&mut self, now: u64, scope: &Scope, created_at: u64, ticket: Ticket, actual_tokens: u64) {
        self.reserved.remove(&ticket.0);
        self.roll(now, scope, created_at);
        self.used_tokens = self.used_tokens.saturating_add(actual_tokens);
        self.total_tokens = self.total_tokens.saturating_add(actual_tokens);
        self.total_requests += 1;
    }

    /// Releases the reservation without booking tokens (the request never reached the upstream).
    pub fn abort(&mut self, ticket: Ticket) {
        self.reserved.remove(&ticket.0);
    }

    pub fn view(&self, now: u64, scope: &Scope, created_at: u64) -> MeterView {
        let idx = Self::index(now, scope, created_at);
        let used = if idx == self.window_index { self.used_tokens } else { 0 };
        let committed = used.saturating_add(self.reserved_sum());
        MeterView {
            used_tokens: used,
            remaining_tokens: scope.budget.tokens.saturating_sub(committed),
            window_ends_at: Self::window_end(idx, scope, created_at),
            total_tokens: self.total_tokens,
            total_requests: self.total_requests,
            inflight: self.reserved.len() as u32,
        }
    }

    /// Forgets the reservations of requests that were running when the process stopped.
    pub fn clear_inflight(&mut self) {
        self.reserved.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collab::scope::Budget;

    fn scope(tokens: u64, period: Option<u64>, rpm: u32, conc: u32) -> Scope {
        Scope {
            models: vec!["m".into()],
            budget: Budget { tokens, period_secs: period },
            requests_per_minute: rpm,
            max_concurrency: conc,
            routes: vec!["chat".into()],
            allow_tools: false,
            require_signature: false,
        }
    }

    #[test]
    fn estimate() {
        assert_eq!(estimate_tokens(0), 0);
        assert_eq!(estimate_tokens(1), 1);
        assert_eq!(estimate_tokens(3), 1);
        assert_eq!(estimate_tokens(4), 2);
    }

    #[test]
    fn budget_is_reserved_and_over_budget_is_refused_not_clamped() {
        let s = scope(1000, None, 100, 10);
        let mut m = Meter::new();
        let t1 = m.admit(0, &s, 0, 600).unwrap();
        assert_eq!(m.admit(0, &s, 0, 401), Err(UseError::BudgetExceeded { retry_after_secs: None }));
        let t2 = m.admit(0, &s, 0, 400).unwrap();
        m.finish(1, &s, 0, t1, 100);
        m.finish(1, &s, 0, t2, 400);
        let v = m.view(2, &s, 0);
        assert_eq!((v.used_tokens, v.remaining_tokens, v.total_requests), (500, 500, 2));
        assert!(m.admit(2, &s, 0, 501).is_err());
        assert!(m.admit(2, &s, 0, 500).is_ok());
    }

    #[test]
    fn rpm_sliding_window() {
        let s = scope(1_000_000, None, 2, 10);
        let mut m = Meter::new();
        m.admit(100, &s, 0, 1).unwrap();
        m.admit(130, &s, 0, 1).unwrap();
        assert_eq!(m.admit(159, &s, 0, 1), Err(UseError::RateLimited { retry_after_secs: 1 }));
        assert!(m.admit(160, &s, 0, 1).is_ok());
        assert_eq!(m.admit(161, &s, 0, 1), Err(UseError::RateLimited { retry_after_secs: 29 }));
    }

    #[test]
    fn concurrency_and_abort() {
        let s = scope(1_000_000, None, 100, 1);
        let mut m = Meter::new();
        let t = m.admit(0, &s, 0, 1).unwrap();
        assert_eq!(m.admit(0, &s, 0, 1), Err(UseError::TooManyConcurrent));
        m.abort(t);
        assert!(m.admit(0, &s, 0, 1).is_ok());
    }

    #[test]
    fn a_budget_without_a_period_is_never_reset() {
        let s = scope(100, None, 100, 10);
        let mut m = Meter::new();
        let t = m.admit(1000, &s, 1000, 100).unwrap();
        m.finish(1001, &s, 1000, t, 100);
        // days and weeks later the same lifetime budget is still spent, and there is no window to wait for
        for now in [1002, 1000 + 86_400, 1000 + 7 * 86_400, 1000 + 400 * 86_400] {
            assert_eq!(m.admit(now, &s, 1000, 1), Err(UseError::BudgetExceeded { retry_after_secs: None }));
            let v = m.view(now, &s, 1000);
            assert_eq!((v.used_tokens, v.remaining_tokens, v.window_ends_at), (100, 0, None));
        }
    }

    #[test]
    fn periodic_window_resets() {
        let s = scope(100, Some(3600), 100, 10);
        let mut m = Meter::new();
        let t = m.admit(1000, &s, 1000, 100).unwrap();
        m.finish(1001, &s, 1000, t, 100);
        assert_eq!(m.admit(1002, &s, 1000, 1), Err(UseError::BudgetExceeded { retry_after_secs: Some(3598) }));
        assert!(m.admit(4600, &s, 1000, 100).is_ok());
        assert_eq!(m.view(4600, &s, 1000).window_ends_at, Some(8200));
    }
}
