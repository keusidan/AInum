//! What a grant allows (`Scope`) and the limits a scope is checked against (`ScopeLimits`).
//!
//! Validation REJECTS a scope that goes beyond the limits; it never clamps it to fit.

use serde::{Deserialize, Serialize};

/// Default lifetime of a grant when the owner does not choose one: 24 hours.
pub const DEFAULT_TTL_SECS: u64 = 86_400;
/// What an approval is pre-filled with (the owner's decision): 400 000 tokens over the whole lifetime of the
/// grant (no budget period, so nothing resets), 60 requests per minute, concurrency 4, a lifetime of 7 days,
/// tools off, one model. These are suggestions the owner can change; the
/// owner's own ceilings still decide what is accepted (a template is lowered to them, see the CLI).
pub const APPROVAL_DEFAULT_BUDGET_TOKENS: u64 = 400_000;
/// The budget period of the approval default: none, one budget for the grant's whole lifetime.
pub const APPROVAL_DEFAULT_PERIOD_SECS: Option<u64> = None;
pub const APPROVAL_DEFAULT_RPM: u32 = 60;
pub const APPROVAL_DEFAULT_CONCURRENCY: u32 = 4;
pub const APPROVAL_DEFAULT_TTL_SECS: u64 = 7 * 86_400;
/// The only route in protocol version 1: `POST /v1/chat/completions`.
pub const ROUTE_CHAT: &str = "chat";
pub const KNOWN_ROUTES: &[&str] = &[ROUTE_CHAT];
pub const MAX_MODEL_ID_CHARS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    /// Prompt + completion tokens allowed per window.
    pub tokens: u64,
    /// Window length in seconds, counted from the grant's creation; `null` = one budget for the whole lifetime.
    pub period_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    /// Model ids the guest may use (never empty, no duplicates).
    pub models: Vec<String>,
    pub budget: Budget,
    pub requests_per_minute: u32,
    pub max_concurrency: u32,
    /// Allowed routes; only `"chat"` exists.
    #[serde(default = "default_routes")]
    pub routes: Vec<String>,
    /// Whether the request may carry `tools` / `functions`. Off by default.
    #[serde(default)]
    pub allow_tools: bool,
    /// Whether every guest request must carry a valid Ed25519 signature in addition to the token.
    #[serde(default)]
    pub require_signature: bool,
}

fn default_routes() -> Vec<String> {
    vec![ROUTE_CHAT.to_string()]
}

impl Scope {
    /// The conservative starting point offered to an owner: chat only, tools off, no signature requirement.
    pub fn conservative(models: Vec<String>) -> Self {
        Self {
            models,
            budget: Budget { tokens: 50_000, period_secs: Some(DEFAULT_TTL_SECS) },
            requests_per_minute: 10,
            max_concurrency: 1,
            routes: default_routes(),
            allow_tools: false,
            require_signature: false,
        }
    }

    /// The scope an approval starts from: [`APPROVAL_DEFAULT_BUDGET_TOKENS`] over the grant's whole lifetime (no
    /// budget period), [`APPROVAL_DEFAULT_RPM`] requests per minute, concurrency [`APPROVAL_DEFAULT_CONCURRENCY`],
    /// chat only, tools off, no signature requirement, on the given models (the owner passes the one the guest asked for, or none).
    pub fn approval_default(models: Vec<String>) -> Self {
        Self {
            budget: Budget { tokens: APPROVAL_DEFAULT_BUDGET_TOKENS, period_secs: APPROVAL_DEFAULT_PERIOD_SECS },
            requests_per_minute: APPROVAL_DEFAULT_RPM,
            max_concurrency: APPROVAL_DEFAULT_CONCURRENCY,
            ..Self::conservative(models)
        }
    }

    pub fn allows_model(&self, model: &str) -> bool {
        self.models.iter().any(|m| m == model)
    }

    pub fn allows_route(&self, route: &str) -> bool {
        self.routes.iter().any(|r| r == route)
    }
}

/// The ceiling a scope is checked against: the owner's own limits in the owner agent, the operator's in the relay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeLimits {
    /// The models that may be granted (the owner's ENABLED models). `None` = any (relay side).
    pub allowed_models: Option<Vec<String>>,
    pub max_models: usize,
    pub max_budget_tokens: u64,
    pub max_requests_per_minute: u32,
    pub max_concurrency: u32,
    pub min_ttl_secs: u64,
    pub max_ttl_secs: u64,
    pub allow_tools: bool,
}

impl Default for ScopeLimits {
    fn default() -> Self {
        Self {
            allowed_models: None,
            max_models: 64,
            max_budget_tokens: 10_000_000,
            max_requests_per_minute: 600,
            max_concurrency: 16,
            min_ttl_secs: 60,
            max_ttl_secs: 30 * 86_400,
            allow_tools: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeError {
    ModelsEmpty,
    ModelsTooMany,
    ModelInvalid,
    ModelDuplicate,
    ModelNotEnabled,
    BudgetZero,
    BudgetOverLimit,
    PeriodInvalid,
    RpmZero,
    RpmOverLimit,
    ConcurrencyZero,
    ConcurrencyOverLimit,
    RoutesEmpty,
    RouteUnknown,
    ToolsNotPermitted,
    TtlTooShort,
    TtlOverLimit,
}

impl ScopeError {
    pub fn code(self) -> &'static str {
        match self {
            ScopeError::ModelsEmpty => "models_empty",
            ScopeError::ModelsTooMany => "models_too_many",
            ScopeError::ModelInvalid => "model_invalid",
            ScopeError::ModelDuplicate => "model_duplicate",
            ScopeError::ModelNotEnabled => "model_not_enabled",
            ScopeError::BudgetZero => "budget_zero",
            ScopeError::BudgetOverLimit => "budget_over_limit",
            ScopeError::PeriodInvalid => "period_invalid",
            ScopeError::RpmZero => "rpm_zero",
            ScopeError::RpmOverLimit => "rpm_over_limit",
            ScopeError::ConcurrencyZero => "concurrency_zero",
            ScopeError::ConcurrencyOverLimit => "concurrency_over_limit",
            ScopeError::RoutesEmpty => "routes_empty",
            ScopeError::RouteUnknown => "route_unknown",
            ScopeError::ToolsNotPermitted => "tools_not_permitted",
            ScopeError::TtlTooShort => "ttl_too_short",
            ScopeError::TtlOverLimit => "ttl_over_limit",
        }
    }
}

impl std::fmt::Display for ScopeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ScopeError {}

fn model_id_ok(id: &str) -> bool {
    !id.is_empty() && id.chars().count() <= MAX_MODEL_ID_CHARS && id.chars().all(|c| !c.is_control() && !c.is_whitespace())
}

/// Checks `scope` and its lifetime `ttl_secs` against `limits`. The checks run in this order and the first
/// failure is returned: models, budget, period, requests per minute, concurrency, routes, tools, ttl.
pub fn validate(scope: &Scope, ttl_secs: u64, limits: &ScopeLimits) -> Result<(), ScopeError> {
    if scope.models.is_empty() {
        return Err(ScopeError::ModelsEmpty);
    }
    if scope.models.len() > limits.max_models {
        return Err(ScopeError::ModelsTooMany);
    }
    for (i, m) in scope.models.iter().enumerate() {
        if !model_id_ok(m) {
            return Err(ScopeError::ModelInvalid);
        }
        if scope.models[..i].contains(m) {
            return Err(ScopeError::ModelDuplicate);
        }
        if let Some(allowed) = &limits.allowed_models
            && !allowed.contains(m)
        {
            return Err(ScopeError::ModelNotEnabled);
        }
    }
    if scope.budget.tokens == 0 {
        return Err(ScopeError::BudgetZero);
    }
    if scope.budget.tokens > limits.max_budget_tokens {
        return Err(ScopeError::BudgetOverLimit);
    }
    if scope.budget.period_secs == Some(0) {
        return Err(ScopeError::PeriodInvalid);
    }
    if scope.requests_per_minute == 0 {
        return Err(ScopeError::RpmZero);
    }
    if scope.requests_per_minute > limits.max_requests_per_minute {
        return Err(ScopeError::RpmOverLimit);
    }
    if scope.max_concurrency == 0 {
        return Err(ScopeError::ConcurrencyZero);
    }
    if scope.max_concurrency > limits.max_concurrency {
        return Err(ScopeError::ConcurrencyOverLimit);
    }
    if scope.routes.is_empty() {
        return Err(ScopeError::RoutesEmpty);
    }
    if scope.routes.iter().any(|r| !KNOWN_ROUTES.contains(&r.as_str())) {
        return Err(ScopeError::RouteUnknown);
    }
    if scope.allow_tools && !limits.allow_tools {
        return Err(ScopeError::ToolsNotPermitted);
    }
    if ttl_secs < limits.min_ttl_secs {
        return Err(ScopeError::TtlTooShort);
    }
    if ttl_secs > limits.max_ttl_secs {
        return Err(ScopeError::TtlOverLimit);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ScopeLimits {
        ScopeLimits { allowed_models: Some(vec!["m1".into(), "m2".into()]), ..ScopeLimits::default() }
    }

    #[test]
    fn the_approval_default_is_what_the_owner_decided_and_is_within_the_default_limits() {
        let s = Scope::approval_default(vec!["m1".into()]);
        assert_eq!(
            (s.budget.tokens, s.budget.period_secs, s.requests_per_minute, s.max_concurrency, s.allow_tools, s.models.len()),
            (400_000, None, 60, 4, false, 1)
        );
        assert_eq!(APPROVAL_DEFAULT_TTL_SECS, 7 * 86_400);
        let limits = ScopeLimits { allowed_models: Some(vec!["m1".into()]), ..ScopeLimits::default() };
        assert_eq!(validate(&s, APPROVAL_DEFAULT_TTL_SECS, &limits), Ok(()));
    }

    #[test]
    fn conservative_scope_is_valid() {
        let s = Scope::conservative(vec!["m1".into()]);
        assert_eq!(validate(&s, DEFAULT_TTL_SECS, &limits()), Ok(()));
        assert!(!s.allow_tools && !s.require_signature);
        assert_eq!(s.routes, vec!["chat"]);
    }

    #[test]
    fn reject_not_clamp() {
        let mut s = Scope::conservative(vec!["m1".into()]);
        s.budget.tokens = limits().max_budget_tokens + 1;
        assert_eq!(validate(&s, 100, &limits()), Err(ScopeError::BudgetOverLimit));
        // the scope is untouched
        assert_eq!(s.budget.tokens, limits().max_budget_tokens + 1);
    }

    #[test]
    fn model_not_enabled_and_duplicates() {
        let s = Scope::conservative(vec!["m1".into(), "zzz".into()]);
        assert_eq!(validate(&s, 100, &limits()), Err(ScopeError::ModelNotEnabled));
        let d = Scope::conservative(vec!["m1".into(), "m1".into()]);
        assert_eq!(validate(&d, 100, &limits()), Err(ScopeError::ModelDuplicate));
        let b = Scope::conservative(vec!["m 1".into()]);
        assert_eq!(validate(&b, 100, &limits()), Err(ScopeError::ModelInvalid));
    }

    #[test]
    fn serde_defaults() {
        let s: Scope = serde_json::from_str(
            r#"{"models":["a"],"budget":{"tokens":5,"period_secs":null},"requests_per_minute":1,"max_concurrency":1}"#,
        )
        .unwrap();
        assert_eq!(s.routes, vec!["chat"]);
        assert!(!s.allow_tools && !s.require_signature);
        assert!(
            serde_json::from_str::<Scope>(
                r#"{"models":["a"],"budget":{"tokens":5,"period_secs":null},"requests_per_minute":1,"max_concurrency":1,"x":1}"#
            )
            .is_ok()
        );
    }
}
