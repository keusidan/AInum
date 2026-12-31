//! The rows of the settings screen: the same six categories as the app, each row one setting of the
//! shared schema (or one terminal-only `ui.*` setting), with what kind of value it takes.

use serde_json::{Value, json};

pub const CATEGORIES: [(&str, &str); 6] = [
    ("Models", "Which models, and how to use them"),
    ("Chat & Coding", "Replies, tools and approval"),
    ("Appearance", "Look and display"),
    ("Data & Privacy", "History, storage and search"),
    ("Sharing", "Lend and borrow models without sharing keys"),
    ("Advanced & About", "Timeouts, limits, paths and version"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoKind {
    Version,
    UserFile,
    ProjectFile,
    Trust,
    DataDir,
    SecretsFile,
    ShareConnection,
    SharePending,
    ShareGrants,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool,
    Choice(&'static [&'static str]),
    Whole(u64, u64),
    Decimal(f64, f64),
    OptWhole,
    OptDecimal(f64, f64),
    Text,
    /// opens the model picker
    OpenModel,
    OpenProviders,
    OpenPermissions,
    /// shows a computed line; cannot be edited
    Info(InfoKind),
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub category: usize,
    /// the dotted key (empty for rows that open a screen or show information)
    pub key: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    /// takes effect the next time the program starts
    pub restart: bool,
}

const fn row(category: usize, key: &'static str, label: &'static str, kind: Kind) -> Row {
    Row { category, key, label, kind, restart: false }
}

const fn restart(mut r: Row) -> Row {
    r.restart = true;
    r
}

const MODES: &[&str] = &["ask", "auto-edit", "plan", "yolo"];
const AGENTS: &[&str] = &["auto", "general", "coding", "research", "artifact", "file-analysis"];
const HTTP: &[&str] = &["always", "with_secrets", "never"];
const THEMES: &[&str] = &["auto", "dark", "light", "none"];
/// The ids of `arce_base::tokens::THEMES`, in its order (a test keeps the two the same).
const THEME_NAMES: &[&str] =
    &["ainum", "universal", "contrast", "soft", "tokyonight", "catppuccin", "nord", "gruvbox", "dracula", "solarized"];
const THINK: &[&str] = &["full", "summary", "hidden"];
const NOTIFY: &[&str] = &["off", "bell", "osc9", "osc777"];

pub const ROWS: &[Row] = &[
    // Models
    row(0, "model", "Model", Kind::OpenModel),
    row(0, "", "Providers (endpoints and keys)", Kind::OpenProviders),
    row(0, "thinking", "Thinking", Kind::Bool),
    row(0, "effort", "Speed <-> accuracy", Kind::Decimal(0.0, 1.0)),
    row(0, "online.temperature", "temperature", Kind::OptDecimal(0.0, 2.0)),
    row(0, "online.top_p", "top_p", Kind::OptDecimal(0.0, 1.0)),
    row(0, "online.max_tokens", "Max reply tokens", Kind::OptWhole),
    row(0, "online.use_model_max", "Use the model's max output", Kind::Bool),
    row(0, "limits.default_max_tokens", "Default reply length", Kind::Whole(1, 1_000_000)),
    row(0, "limits.connect_timeout_secs", "Connect timeout (s)", Kind::Whole(1, 3600)),
    row(0, "limits.idle_timeout_secs", "Idle timeout (s)", Kind::Whole(1, 86_400)),
    row(0, "limits.retry_limit", "Retry count", Kind::Whole(0, 20)),
    row(0, "fallback_enabled", "Fall back to another model on failure", Kind::Bool),
    row(0, "coding.enabled", "Coding mode (split into tasks)", Kind::Bool),
    row(0, "coding.max_tasks", "Max tasks", Kind::Whole(1, 64)),
    row(0, "coding.parallel", "Tasks run at once", Kind::Whole(1, 64)),
    row(0, "coding.investigate_first", "Coding mode: investigate before building", Kind::Bool),
    row(0, "coding.max_workers", "Coding mode: most parts at once", Kind::Whole(1, 16)),
    // Chat & Coding
    row(1, "mode", "Approval mode", Kind::Choice(MODES)),
    row(1, "", "View approval mode and rules", Kind::OpenPermissions),
    row(1, "agent", "Agent", Kind::Choice(AGENTS)),
    row(1, "agent_auto", "Let a model pick the agent (agent auto)", Kind::Bool),
    row(1, "tone", "Tone", Kind::Text),
    row(1, "extra_prompt", "Extra instructions", Kind::Text),
    row(1, "max_reply_chars", "Max reply length in characters (0: no limit)", Kind::Whole(0, 1_000_000)),
    row(1, "limits.max_tool_rounds", "Tool call limit", Kind::Whole(1, 1000)),
    row(1, "limits.repeat_limit", "Stop after this many identical calls", Kind::Whole(2, 100)),
    row(1, "limits.command_timeout_secs", "Command timeout (s)", Kind::Whole(1, 86_400)),
    row(1, "limits.command_max_output_chars", "Max command output chars", Kind::Whole(100, 10_000_000)),
    row(1, "permissions.http_confirm", "HTTP confirmation", Kind::Choice(HTTP)),
    row(1, "permissions.confirm_after_external", "Confirm after reading external content", Kind::Bool),
    row(1, "compaction.enabled", "Auto-summarize the conversation", Kind::Bool),
    row(1, "compaction.at_percent", "Summarize at context usage (%)", Kind::Whole(30, 95)),
    row(1, "token_precheck.enabled", "Check tokens before sending", Kind::Bool),
    // Appearance
    restart(row(2, "ui.theme_name", "Color theme", Kind::Choice(THEME_NAMES))),
    restart(row(2, "ui.theme", "Colors (auto / dark / light / none)", Kind::Choice(THEMES))),
    restart(row(2, "ui.tui", "Full-screen view", Kind::Bool)),
    row(2, "ui.mouse", "Mouse (scroll with the wheel)", Kind::Bool),
    row(2, "ui.markdown", "Render Markdown", Kind::Bool),
    row(2, "ui.show_thinking", "Show thinking", Kind::Choice(THINK)),
    row(2, "ui.run_summary", "Summary line after each reply", Kind::Bool),
    row(2, "ui.code_fold_lines", "Fold code after N lines (0: never)", Kind::Whole(0, 10_000)),
    row(2, "ui.token_line", "Token count line before sending", Kind::Bool),
    row(2, "ui.notify", "Notify (off / bell / osc9 / osc777)", Kind::Choice(NOTIFY)),
    row(2, "ui.notify_needs_you", "Notify: approval or an answer is needed", Kind::Bool),
    row(2, "ui.notify_done", "Notify: a reply ended", Kind::Bool),
    row(2, "ui.notify_failed", "Notify: a reply failed", Kind::Bool),
    row(2, "ui.open_pages", "Open shown pages in the browser", Kind::Bool),
    // Data & Privacy
    row(3, "title_max_chars", "Max session name chars", Kind::Whole(8, 200)),
    row(3, "title.auto", "Model-written session names", Kind::Bool),
    row(3, "title.model", "Model that writes names (empty: the one in use)", Kind::Text),
    row(3, "limits.attach_max_chars", "Max attachment chars", Kind::Whole(1000, 100_000_000)),
    row(3, "limits.attach_max_files", "Max attachments per message", Kind::Whole(1, 20)),
    row(3, "limits.attach_total_chars", "Max chars of all attachments", Kind::Whole(1000, 100_000_000)),
    row(3, "limits.attach_image_mb", "Max picture size (MB)", Kind::Whole(1, 20)),
    row(3, "limits.read_max_chars", "Max chars read from a file", Kind::Whole(1000, 100_000_000)),
    row(3, "search.enabled", "Use web search", Kind::Bool),
    row(3, "search.searxng_url", "Search destination (SearXNG)", Kind::Text),
    row(3, "", "Session storage", Kind::Info(InfoKind::DataDir)),
    row(3, "", "Key storage (values are not shown)", Kind::Info(InfoKind::SecretsFile)),
    // Sharing
    row(4, "", "Connection", Kind::Info(InfoKind::ShareConnection)),
    row(4, "", "Waiting for approval", Kind::Info(InfoKind::SharePending)),
    row(4, "", "Sharing now", Kind::Info(InfoKind::ShareGrants)),
    row(4, "share.relay_url", "Relay address (sharing endpoint)", Kind::Text),
    row(4, "share.owner_name", "Display name as owner", Kind::Text),
    row(4, "share.guest_name", "Name as guest", Kind::Text),
    row(4, "share.serve_in_tui", "Run the sharing agent inside the full-screen view", Kind::Bool),
    row(4, "share.models", "Shared models (list of provider|model)", Kind::Text),
    row(4, "share.state_dir", "Sharing state dir (empty: share in the data dir)", Kind::Text),
    row(4, "share.cap_budget_tokens", "Limit: budget per grant (tokens)", Kind::Whole(1, 1_000_000_000_000)),
    row(4, "share.cap_requests_per_minute", "Limit: requests per minute", Kind::Whole(1, 100_000)),
    row(4, "share.cap_concurrency", "Limit: concurrent requests", Kind::Whole(1, 1000)),
    row(4, "share.cap_ttl_secs", "Limit: grant lifetime (s)", Kind::Whole(60, 31_536_000)),
    row(4, "share.cap_allow_tools", "Grants may allow tools", Kind::Bool),
    row(4, "share.assumed_max_tokens", "Estimate for requests without max_tokens", Kind::Whole(1, 10_000_000)),
    row(4, "share.request_stream_usage", "Ask the upstream for stream usage", Kind::Bool),
    row(4, "share.reconnect_initial_ms", "Initial reconnect delay (ms)", Kind::Whole(10, 3_600_000)),
    row(4, "share.reconnect_max_ms", "Max reconnect delay (ms)", Kind::Whole(10, 86_400_000)),
    row(4, "share.reconnect_jitter_percent", "Reconnect delay jitter (%)", Kind::Whole(0, 100)),
    row(4, "share.connect_timeout_secs", "Connect timeout (s)", Kind::Whole(1, 600)),
    row(4, "share.socket_idle_secs", "Reconnect after socket silence (s)", Kind::Whole(5, 86_400)),
    row(4, "share.http_timeout_secs", "Relay API timeout (s)", Kind::Whole(1, 600)),
    row(4, "share.upstream_connect_timeout_secs", "Upstream connect timeout (s)", Kind::Whole(1, 600)),
    row(4, "share.upstream_idle_timeout_secs", "Upstream idle timeout (s)", Kind::Whole(1, 86_400)),
    row(4, "share.guest_poll_secs", "Join reply poll interval (s)", Kind::Whole(1, 3600)),
    row(4, "share.guest_poll_timeout_secs", "Join reply wait time (s)", Kind::Whole(1, 604_800)),
    row(4, "share.spool_poll_ms", "Command spool poll interval (ms)", Kind::Whole(20, 60_000)),
    row(4, "share.state_save_secs", "Agent state save interval (s)", Kind::Whole(1, 3600)),
    row(4, "share.heartbeat_secs", "Agent heartbeat interval (s)", Kind::Whole(1, 600)),
    // Advanced & About
    row(5, "limits.hook_timeout_secs", "Hook timeout (s)", Kind::Whole(1, 3600)),
    row(5, "limits.mcp_timeout_secs", "MCP timeout (s)", Kind::Whole(1, 3600)),
    row(5, "tools.on_demand", "Send tool details only when the model loads them", Kind::Bool),
    row(5, "tools.on_demand_tokens", "Hold tool details back above this many tokens (0: always)", Kind::Whole(0, 10_000_000)),
    row(5, "limits.parallel_reads", "Parallel reads", Kind::Whole(1, 64)),
    row(5, "ui.update_check", "Check for updates at start", Kind::Bool),
    row(5, "ui.update_check_hours", "Hours between update checks", Kind::Whole(1, 720)),
    row(5, "", "Version", Kind::Info(InfoKind::Version)),
    row(5, "", "Settings file (user)", Kind::Info(InfoKind::UserFile)),
    row(5, "", "Settings file (project)", Kind::Info(InfoKind::ProjectFile)),
    row(5, "", "Project trust", Kind::Info(InfoKind::Trust)),
];

/// The rows of category [cat], as indices into [`ROWS`].
pub fn rows_of(cat: usize) -> Vec<usize> {
    ROWS.iter().enumerate().filter(|(_, r)| r.category == cat).map(|(i, _)| i).collect()
}

/// The value typed by the user, as the setting wants it. An empty text clears an optional setting.
pub fn parse(kind: Kind, text: &str) -> Result<Value, String> {
    let t = text.trim();
    match kind {
        Kind::Text => Ok(json!(text)),
        Kind::Whole(lo, hi) => {
            let n: u64 = t.parse().map_err(|_| "Enter a whole number".to_string())?;
            if n < lo || n > hi { Err(format!("Enter a value from {lo} to {hi}")) } else { Ok(json!(n)) }
        }
        Kind::Decimal(lo, hi) => {
            let n: f64 = t.parse().map_err(|_| "Enter a number".to_string())?;
            if !(lo..=hi).contains(&n) { Err(format!("Enter a value from {lo} to {hi}")) } else { Ok(json!(n)) }
        }
        Kind::OptWhole => {
            if t.is_empty() {
                return Ok(Value::Null);
            }
            t.parse::<u64>().map(|n| json!(n)).map_err(|_| "Enter a whole number (empty for the default)".to_string())
        }
        Kind::OptDecimal(lo, hi) => {
            if t.is_empty() {
                return Ok(Value::Null);
            }
            let n: f64 = t.parse().map_err(|_| "Enter a number (empty for the default)".to_string())?;
            if !(lo..=hi).contains(&n) { Err(format!("Enter a value from {lo} to {hi}")) } else { Ok(json!(n)) }
        }
        Kind::Bool | Kind::Choice(_) | Kind::OpenModel | Kind::OpenProviders | Kind::OpenPermissions | Kind::Info(_) => {
            Err("This row is not edited as text".into())
        }
    }
}

/// A value as the row shows it.
pub fn show(v: &Value) -> String {
    match v {
        Value::Null => "(default)".into(),
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::String(s) if s.is_empty() => "(empty)".into(),
        Value::String(s) => s.replace('\n', " "),
        Value::Array(a) if a.iter().all(Value::is_string) => {
            if a.is_empty() {
                "(none)".into()
            } else {
                a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
            }
        }
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// The next choice after [current] (wrapping).
pub fn next_choice(options: &[&'static str], current: &str) -> &'static str {
    let i = options.iter().position(|o| *o == current).map_or(0, |i| i + 1);
    options[i % options.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{self, Settings};

    #[test]
    fn the_color_themes_offered_are_the_shared_ones() {
        let ids: Vec<&str> = arce_base::tokens::THEMES.iter().map(|t| t.id).collect();
        assert_eq!(THEME_NAMES, ids.as_slice());
    }

    #[test]
    fn every_row_is_a_real_setting_with_a_value_of_the_right_shape() {
        let s = Settings::default();
        for r in ROWS.iter().filter(|r| !r.key.is_empty()) {
            if settings::is_cli_only(r.key) || settings::is_share_key(r.key) || settings::is_user_file_only(r.key) {
                continue;
            }
            let v = settings::get_value(&s, r.key).unwrap_or_else(|| panic!("{} is not a setting", r.key));
            match r.kind {
                Kind::Bool => assert!(v.is_boolean(), "{}", r.key),
                Kind::Choice(opts) => assert!(opts.contains(&v.as_str().unwrap_or("?")), "{}: {v}", r.key),
                Kind::Whole(lo, hi) => assert!(v.as_u64().is_some_and(|n| n >= lo && n <= hi), "{}: {v}", r.key),
                Kind::Decimal(lo, hi) => assert!(v.as_f64().is_some_and(|n| n >= lo && n <= hi), "{}: {v}", r.key),
                Kind::OptWhole | Kind::OptDecimal(..) => assert!(v.is_null() || v.is_number(), "{}", r.key),
                Kind::Text => assert!(v.is_string(), "{}", r.key),
                _ => {}
            }
        }
    }

    #[test]
    fn every_value_the_screen_can_write_is_accepted_by_the_schema() {
        let s = Settings::default();
        for r in ROWS.iter().filter(|r| !r.key.is_empty() && !settings::is_cli_only(r.key) && !settings::is_share_key(r.key)) {
            let sample = match r.kind {
                Kind::Bool => json!(true),
                Kind::Choice(opts) => json!(opts[0]),
                Kind::Whole(lo, _) => json!(lo),
                Kind::Decimal(lo, _) => json!(lo),
                Kind::OptWhole | Kind::OptDecimal(..) => Value::Null,
                Kind::Text => json!("p|m"),
                _ => continue,
            };
            settings::set_json(&s, r.key, sample.clone()).unwrap_or_else(|e| panic!("{} = {sample}: {e}", r.key));
        }
    }

    #[test]
    fn every_share_key_is_a_row_of_the_same_kind_with_a_default_that_fits() {
        use crate::settings::{SHARE_KEYS, ShareKind, ShareSettings};
        let d = ShareSettings::default();
        for (k, _, kind) in SHARE_KEYS {
            let r = ROWS.iter().find(|r| r.key == *k).unwrap_or_else(|| panic!("{k} has no row"));
            assert_eq!(r.category, 4, "{k}");
            let v = d.get(k).unwrap_or_else(|| panic!("{k} has no value"));
            match (kind, r.kind) {
                (ShareKind::Bool, Kind::Bool) => assert!(v.is_boolean(), "{k}"),
                (ShareKind::Whole(a, b), Kind::Whole(lo, hi)) => {
                    assert_eq!((*a, *b), (lo, hi), "{k}");
                    assert!(v.as_u64().is_some_and(|n| n >= lo && n <= hi), "{k}: {v}");
                }
                (ShareKind::Text | ShareKind::List, Kind::Text) => {}
                (a, b) => panic!("{k}: {a:?} vs {b:?}"),
            }
            // what the screen would write is accepted by the same check the commands use
            let sample = match r.kind {
                Kind::Bool => json!(true),
                Kind::Whole(lo, _) => json!(lo),
                _ => json!("x"),
            };
            crate::settings::normalize_share_value(*kind, sample).unwrap_or_else(|e| panic!("{k}: {e}"));
        }
        for r in ROWS.iter().filter(|r| r.key.starts_with("share.")) {
            assert!(crate::settings::is_share_key(r.key), "{} is not a share setting", r.key);
        }
    }

    #[test]
    fn the_title_and_agent_rows_show_the_value_in_effect() {
        use crate::settings::{GuiChoices, choice_value};
        let g = GuiChoices { auto_title: false, title_model: "p|m".into(), ai_agent_selection: false, ..GuiChoices::default() };
        for key in ["title.auto", "title.model", "agent_auto"] {
            assert!(ROWS.iter().any(|r| r.key == key), "{key} has a row");
            assert!(choice_value(&g, key).is_some(), "{key}");
            assert!(settings::is_user_file_only(key), "{key}");
        }
        assert_eq!(choice_value(&g, "title.auto"), Some(json!(false)));
        assert_eq!(choice_value(&GuiChoices::default(), "agent_auto"), Some(json!(true)));
        assert_eq!(choice_value(&g, "tone"), None);
    }

    #[test]
    fn the_cli_only_keys_are_rows_too() {
        for (k, _, _) in settings::CLI_ONLY_KEYS {
            assert!(ROWS.iter().any(|r| r.key == *k), "{k}");
        }
    }

    #[test]
    fn all_six_categories_have_rows() {
        for (c, (name, _)) in CATEGORIES.iter().enumerate() {
            assert!(!rows_of(c).is_empty(), "{name}");
        }
        assert_eq!(CATEGORIES[0].0, "Models");
        assert_eq!(CATEGORIES[5].0, "Advanced & About");
    }

    #[test]
    fn typed_values_are_checked_against_the_row() {
        assert_eq!(parse(Kind::Whole(1, 10), " 5 ").unwrap(), json!(5));
        assert!(parse(Kind::Whole(1, 10), "11").is_err());
        assert!(parse(Kind::Whole(1, 10), "x").is_err());
        assert_eq!(parse(Kind::OptDecimal(0.0, 2.0), "").unwrap(), Value::Null);
        assert_eq!(parse(Kind::OptDecimal(0.0, 2.0), "0.7").unwrap(), json!(0.7));
        assert!(parse(Kind::OptDecimal(0.0, 2.0), "3").is_err());
        assert_eq!(parse(Kind::Text, "gentle").unwrap(), json!("gentle"));
    }

    #[test]
    fn choices_cycle() {
        assert_eq!(next_choice(MODES, "ask"), "auto-edit");
        assert_eq!(next_choice(MODES, "yolo"), "ask");
        assert_eq!(next_choice(MODES, "?"), "ask");
        assert_eq!(show(&json!(true)), "on");
        assert_eq!(show(&Value::Null), "(default)");
    }
}
