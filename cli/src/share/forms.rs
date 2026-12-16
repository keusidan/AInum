//! Approval forms: what an owner types to approve or edit a grant, turned into a [`Scope`] and checked
//! by the library's scope validation against the owner's own ceilings. A value above a ceiling is
//! REJECTED with the reason, never lowered to fit; only models the owner has ENABLED can be offered.

use arce_base::collab::scope::{self, APPROVAL_DEFAULT_TTL_SECS, Budget, Scope, ScopeError, ScopeLimits};

use crate::settings::ShareSettings;

/// What was typed. Everything that was left out stays as it is in the base (the template, or the
/// grant being edited).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApprovalForm {
    pub models: Option<Vec<String>>,
    pub budget_tokens: Option<u64>,
    /// `Some(None)`: one budget for the whole lifetime of the grant.
    pub period_secs: Option<Option<u64>>,
    pub requests_per_minute: Option<u32>,
    pub max_concurrency: Option<u32>,
    pub ttl_secs: Option<u64>,
    pub allow_tools: Option<bool>,
    pub require_signature: Option<bool>,
}

impl ApprovalForm {
    /// The base with the typed values on top.
    pub fn apply(&self, base: &Scope, base_ttl: u64) -> (Scope, u64) {
        let mut s = base.clone();
        if let Some(m) = &self.models {
            s.models = m.clone();
        }
        if let Some(t) = self.budget_tokens {
            s.budget.tokens = t;
        }
        if let Some(p) = self.period_secs {
            s.budget.period_secs = p;
        }
        if let Some(r) = self.requests_per_minute {
            s.requests_per_minute = r;
        }
        if let Some(c) = self.max_concurrency {
            s.max_concurrency = c;
        }
        if let Some(t) = self.allow_tools {
            s.allow_tools = t;
        }
        if let Some(t) = self.require_signature {
            s.require_signature = t;
        }
        (s, self.ttl_secs.unwrap_or(base_ttl))
    }

    /// `models=a,b budget=50000/1d rpm=10 conc=1 ttl=24h tools=off sig=off`. Used by the full screen's
    /// "edit limits" line; every part is optional.
    pub fn parse_line(text: &str) -> Result<ApprovalForm, String> {
        let mut f = ApprovalForm::default();
        for part in text.split_whitespace() {
            let (k, v) = part.split_once('=').ok_or_else(|| format!("\"{part}\" must be in the form name=value"))?;
            match k {
                "models" | "model" => f.models = Some(parse_list(v)),
                "budget" | "tokens" => {
                    let (t, p) = v.split_once('/').map_or((v, None), |(t, p)| (t, Some(p)));
                    f.budget_tokens = Some(parse_count(t)?);
                    if let Some(p) = p {
                        f.period_secs = Some(parse_period(p)?);
                    }
                }
                "period" => f.period_secs = Some(parse_period(v)?),
                "rpm" => f.requests_per_minute = Some(parse_count(v)?.try_into().map_err(|_| "rpm is too large".to_string())?),
                "conc" | "concurrency" => {
                    f.max_concurrency = Some(parse_count(v)?.try_into().map_err(|_| "conc is too large".to_string())?)
                }
                "ttl" => f.ttl_secs = Some(parse_duration(v)?),
                "tools" => f.allow_tools = Some(parse_switch(v)?),
                "sig" | "signature" => f.require_signature = Some(parse_switch(v)?),
                other => return Err(format!("\"{other}\" is not allowed (models budget rpm conc ttl tools sig)")),
            }
        }
        Ok(f)
    }
}

/// The line the "edit limits" input starts with: the form that would approve exactly [scope].
pub fn form_line(scope: &Scope, ttl_secs: u64) -> String {
    let period = scope.budget.period_secs.map_or("none".to_string(), short_duration);
    format!(
        "models={} budget={}/{} rpm={} conc={} ttl={} tools={} sig={}",
        scope.models.join(","),
        scope.budget.tokens,
        period,
        scope.requests_per_minute,
        scope.max_concurrency,
        short_duration(ttl_secs),
        if scope.allow_tools { "on" } else { "off" },
        if scope.require_signature { "on" } else { "off" },
    )
}

fn parse_switch(v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Ok(true),
        "off" | "false" | "no" | "0" => Ok(false),
        _ => Err(format!("\"{v}\" must be on or off")),
    }
}

pub fn parse_list(v: &str) -> Vec<String> {
    v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect()
}

fn parse_count(v: &str) -> Result<u64, String> {
    v.replace('_', "").parse::<u64>().map_err(|_| format!("\"{v}\" must be an integer"))
}

/// `90s`, `15m`, `24h`, `7d`, `2w`, or plain seconds.
pub fn parse_duration(v: &str) -> Result<u64, String> {
    let v = v.trim();
    let (num, mult) = match v.chars().last() {
        Some('s') => (&v[..v.len() - 1], 1),
        Some('m') => (&v[..v.len() - 1], 60),
        Some('h') => (&v[..v.len() - 1], 3600),
        Some('d') => (&v[..v.len() - 1], 86_400),
        Some('w') => (&v[..v.len() - 1], 604_800),
        _ => (v, 1),
    };
    let n: u64 = num.parse().map_err(|_| format!("\"{v}\" must be a duration (90s, 15m, 24h, 7d)"))?;
    n.checked_mul(mult).ok_or_else(|| format!("\"{v}\" is too large"))
}

/// A budget period: a duration, or `none` / `lifetime` for one budget over the whole grant.
pub fn parse_period(v: &str) -> Result<Option<u64>, String> {
    match v.to_ascii_lowercase().as_str() {
        "none" | "lifetime" | "total" => Ok(None),
        _ => parse_duration(v).map(Some),
    }
}

/// 86400 -> `1d`, 5400 -> `90m`.
pub fn short_duration(secs: u64) -> String {
    for (unit, size) in [("w", 604_800), ("d", 86_400), ("h", 3600), ("m", 60)] {
        if secs >= size && secs.is_multiple_of(size) {
            return format!("{}{unit}", secs / size);
        }
    }
    format!("{secs}s")
}

/// 86400 -> `1d` (the wording shown to people).
pub fn jp_duration(secs: u64) -> String {
    for (unit, size) in [("w", 604_800), ("d", 86_400), ("h", 3600), ("m", 60)] {
        if secs >= size && secs.is_multiple_of(size) {
            return format!("{}{unit}", secs / size);
        }
    }
    format!("{secs}s")
}

/// The ceilings of this owner, with `allowed_models` = the models the owner has enabled.
pub fn limits_for(settings: &ShareSettings, enabled: &[String]) -> ScopeLimits {
    ScopeLimits {
        allowed_models: Some(enabled.to_vec()),
        max_budget_tokens: settings.cap_budget_tokens,
        max_requests_per_minute: settings.cap_requests_per_minute,
        max_concurrency: settings.cap_concurrency,
        max_ttl_secs: settings.cap_ttl_secs,
        allow_tools: settings.cap_allow_tools,
        ..ScopeLimits::default()
    }
}

/// The starting point offered to an owner on an approval: the library's approval default (one model, 400 000
/// tokens over the grant's whole lifetime, 60 requests a minute, concurrency 4, tools off, 7 days), lowered to
/// the owner's own ceilings so that the template itself is always acceptable. This is the only place a value is lowered:
/// it is a suggestion that is shown, not something a guest or the relay asked for. With the shipped ceilings
/// (1 000 000 tokens, 60, 4, 7 days) nothing is lowered.
pub fn template(settings: &ShareSettings, enabled: &[String], first_model: Option<&str>) -> (Scope, u64) {
    let models: Vec<String> = first_model
        .filter(|m| enabled.iter().any(|e| e == m))
        .or_else(|| enabled.first().map(String::as_str))
        .into_iter()
        .map(String::from)
        .collect();
    let mut s = Scope::approval_default(models);
    s.budget = Budget { tokens: s.budget.tokens.min(settings.cap_budget_tokens), period_secs: s.budget.period_secs };
    s.requests_per_minute = s.requests_per_minute.min(settings.cap_requests_per_minute);
    s.max_concurrency = s.max_concurrency.min(settings.cap_concurrency);
    (s, APPROVAL_DEFAULT_TTL_SECS.min(settings.cap_ttl_secs))
}

/// Validates with the library; the first failing check is the answer, in Japanese.
pub fn validate(scope: &Scope, ttl_secs: u64, limits: &ScopeLimits, settings: &ShareSettings) -> Result<(), String> {
    scope::validate(scope, ttl_secs, limits).map_err(|e| scope_error_message(e, scope, limits, settings))
}

pub fn scope_error_message(e: ScopeError, scope: &Scope, limits: &ScopeLimits, settings: &ShareSettings) -> String {
    let enabled = limits.allowed_models.as_deref().unwrap_or_default();
    let hint = |cap: String| format!("The limit is {cap} (change it with the share.* settings)");
    match e {
        ScopeError::ModelsEmpty => "Pick at least one model".into(),
        ScopeError::ModelsTooMany => format!("Too many models (max {})", limits.max_models),
        ScopeError::ModelInvalid => "Invalid model name".into(),
        ScopeError::ModelDuplicate => "The same model is listed twice".into(),
        ScopeError::ModelNotEnabled => {
            let bad = scope.models.iter().find(|m| !enabled.contains(m)).cloned().unwrap_or_default();
            if enabled.is_empty() {
                format!("{bad} is not shared (no models are shared; ainum share owner enable <provider|model>)")
            } else {
                format!("{bad} is not shared (shared: {})", enabled.join(", "))
            }
        }
        ScopeError::BudgetZero => "The budget (tokens) must be at least 1".into(),
        ScopeError::BudgetOverLimit => format!("The budget is over the limit. {}", hint(format!("{} tokens", settings.cap_budget_tokens))),
        ScopeError::PeriodInvalid => "The budget period must be at least 1s (none for no period)".into(),
        ScopeError::RpmZero => "Requests per minute must be at least 1".into(),
        ScopeError::RpmOverLimit => {
            format!("Requests per minute are over the limit. {}", hint(format!("{} requests", settings.cap_requests_per_minute)))
        }
        ScopeError::ConcurrencyZero => "Concurrent requests must be at least 1".into(),
        ScopeError::ConcurrencyOverLimit => {
            format!("Concurrent requests are over the limit. {}", hint(settings.cap_concurrency.to_string()))
        }
        ScopeError::RoutesEmpty | ScopeError::RouteUnknown => "Invalid route (only chat)".into(),
        ScopeError::ToolsNotPermitted => "Tools are not allowed (set share.cap_allow_tools to true to allow them)".into(),
        ScopeError::TtlTooShort => format!("The grant length is too short (min {})", jp_duration(limits.min_ttl_secs)),
        ScopeError::TtlOverLimit => format!("The grant length is over the limit. {}", hint(jp_duration(settings.cap_ttl_secs))),
    }
}

/// One line for lists: `m1 · 50,000 tokens/1d · 10 req/min · 1 concurrent`.
pub fn describe_scope(s: &Scope) -> String {
    let period = s.budget.period_secs.map_or("whole grant".to_string(), jp_duration);
    let mut out = format!(
        "{} · {} tokens/{} · {} req/min · {} concurrent",
        s.models.join(","),
        group(s.budget.tokens),
        period,
        s.requests_per_minute,
        s.max_concurrency
    );
    if s.allow_tools {
        out.push_str(" · tools");
    }
    if s.require_signature {
        out.push_str(" · signed");
    }
    out
}

/// 50000 -> `50,000`.
pub fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> Vec<String> {
        vec!["m1".into(), "m2".into()]
    }

    #[test]
    fn durations_read_and_print() {
        assert_eq!(parse_duration("24h").unwrap(), 86_400);
        assert_eq!(parse_duration("90").unwrap(), 90);
        assert_eq!(parse_duration("2w").unwrap(), 1_209_600);
        assert!(parse_duration("x").is_err());
        assert!(parse_duration("99999999999999999999d").is_err());
        assert_eq!(parse_period("none").unwrap(), None);
        assert_eq!(parse_period("1d").unwrap(), Some(86_400));
        assert_eq!(short_duration(86_400), "1d");
        assert_eq!(short_duration(5400), "90m");
        assert_eq!(jp_duration(7200), "2h");
        assert_eq!(group(1234567), "1,234,567");
    }

    #[test]
    fn the_line_round_trips() {
        let s = ShareSettings::default();
        let (scope, ttl) = template(&s, &enabled(), Some("m2"));
        assert_eq!(scope.models, vec!["m2"]);
        let line = form_line(&scope, ttl);
        let form = ApprovalForm::parse_line(&line).unwrap();
        assert_eq!(form.apply(&Scope::conservative(vec!["x".into()]), 5), (scope, ttl));
        assert!(ApprovalForm::parse_line("rpm").is_err());
        assert!(ApprovalForm::parse_line("nope=1").is_err());
        assert!(ApprovalForm::parse_line("tools=maybe").is_err());
    }

    #[test]
    fn the_template_with_the_shipped_ceilings_is_the_owners_default_and_not_lowered() {
        let s = ShareSettings::default();
        let (scope, ttl) = template(&s, &enabled(), None);
        assert_eq!(
            (scope.budget.tokens, scope.budget.period_secs, scope.requests_per_minute, scope.max_concurrency, scope.allow_tools, ttl),
            (400_000, None, 60, 4, false, 7 * 86_400)
        );
        assert!(scope.budget.tokens <= s.cap_budget_tokens && s.cap_budget_tokens == 1_000_000, "the ceiling stays where it was");
        validate(&scope, ttl, &limits_for(&s, &enabled()), &s).unwrap();
        // the line shown to the owner says so too
        assert!(form_line(&scope, ttl).contains("budget=400000/none"), "{}", form_line(&scope, ttl));
        assert!(describe_scope(&scope).contains("400,000 tokens/whole grant"), "{}", describe_scope(&scope));
        // and the line parses back to the same scope: `none` is a budget over the whole grant, not "unset"
        let form = ApprovalForm::parse_line(&form_line(&scope, ttl)).unwrap();
        assert_eq!(form.period_secs, Some(None));
    }

    #[test]
    fn the_template_is_lowered_to_the_owners_ceilings_and_is_acceptable() {
        let s = ShareSettings {
            cap_budget_tokens: 1000,
            cap_requests_per_minute: 2,
            cap_concurrency: 1,
            cap_ttl_secs: 600,
            ..Default::default()
        };
        let (scope, ttl) = template(&s, &enabled(), None);
        assert_eq!((scope.budget.tokens, scope.requests_per_minute, ttl), (1000, 2, 600));
        validate(&scope, ttl, &limits_for(&s, &enabled()), &s).unwrap();
    }

    #[test]
    fn over_the_ceiling_is_rejected_not_clamped() {
        let s = ShareSettings::default();
        let limits = limits_for(&s, &enabled());
        let (base, ttl) = template(&s, &enabled(), None);
        let over = |f: &str| {
            let (scope, ttl) = ApprovalForm::parse_line(f).unwrap().apply(&base, ttl);
            validate(&scope, ttl, &limits, &s)
        };
        assert!(over("budget=1000001/1d").unwrap_err().contains("The budget is over the limit"));
        assert!(over("rpm=61").unwrap_err().contains("limit"));
        assert!(over("conc=5").unwrap_err().contains("limit"));
        assert!(over("ttl=8d").unwrap_err().contains("limit"));
        assert!(over("tools=on").unwrap_err().contains("Tools"));
        assert!(over("models=zzz").unwrap_err().contains("is not shared"));
        assert!(over("models=m1,m1").unwrap_err().contains("twice"));
        assert!(over("models=").unwrap_err().contains("model"));
        assert!(over("budget=0").is_err());
        assert!(over("budget=1000000/1d rpm=60 conc=4 ttl=7d models=m1,m2").is_ok(), "exactly at the ceiling is fine");
    }

    #[test]
    fn nothing_is_offered_when_nothing_is_enabled() {
        let s = ShareSettings::default();
        let (scope, ttl) = template(&s, &[], None);
        assert!(scope.models.is_empty());
        let e = validate(&scope, ttl, &limits_for(&s, &[]), &s).unwrap_err();
        assert!(e.contains("model"), "{e}");
    }
}
