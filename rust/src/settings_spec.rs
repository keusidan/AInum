//! Settings specifications and policy: every configurable value belongs here, with explicit
//! untrusted-project and chat-change security boundaries.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::provider::{FallbackRule, ProviderConfig};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    /// read freely; ask before writing files, running commands, sending requests
    #[default]
    Ask,
    /// write files in the workspace without asking; commands still ask
    AutoEdit,
    /// read only: nothing is written or run (allow-rules still apply to commands)
    Plan,
    /// nothing asks (deny rules still hold; with a deny rule set, a command line that cannot be read in full
    /// asks)
    Yolo,
}

impl PermissionMode {
    pub fn parse(s: &str) -> Option<PermissionMode> {
        match s.trim().to_lowercase().replace('_', "-").as_str() {
            "ask" | "default" => Some(Self::Ask),
            "auto-edit" | "autoedit" | "edit" => Some(Self::AutoEdit),
            "plan" => Some(Self::Plan),
            "yolo" | "auto" | "full" => Some(Self::Yolo),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::AutoEdit => "auto-edit",
            Self::Plan => "plan",
            Self::Yolo => "yolo",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "確認する",
            Self::AutoEdit => "編集は自動",
            Self::Plan => "計画だけ（読み取り専用）",
            Self::Yolo => "すべて許可",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShowThinking {
    #[default]
    Full,
    /// a one-line headline and the time only
    Summary,
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HttpConfirm {
    /// every request asks
    #[default]
    Always,
    /// only requests that carry a secret ask
    WithSecrets,
    Never,
}

/// How the terminal is told that a reply needs the user: not at all, the bell, or a desktop notification
/// through the terminal (`OSC 9`, or `OSC 777` for terminals that read that one).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NotifyStyle {
    #[default]
    Off,
    Bell,
    Osc9,
    Osc777,
}

fn default_true() -> bool {
    true
}

fn default_attach_max_files() -> usize {
    20
}

fn default_attach_total_chars() -> usize {
    400_000
}

fn default_attach_image_mb() -> usize {
    4
}

fn default_max_workers() -> usize {
    4
}

fn default_update_check_hours() -> u64 {
    12
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Limits {
    pub max_tool_rounds: u32,
    /// the same tool with the same arguments this many times in a row stops the reply
    pub repeat_limit: u32,
    /// unusable tool calls and empty replies are retried this many times
    pub retry_limit: u32,
    pub connect_timeout_secs: u64,
    /// no byte from the provider for this long ends the request
    pub idle_timeout_secs: u64,
    pub command_timeout_secs: u64,
    pub command_max_timeout_secs: u64,
    pub command_max_output_chars: usize,
    pub read_max_chars: usize,
    pub read_default_lines: usize,
    pub grep_max_results: usize,
    pub glob_max_results: usize,
    pub attach_max_chars: usize,
    /// the most `@path` attachments one message takes (the rest are left out, with a warning)
    #[serde(default = "default_attach_max_files")]
    pub attach_max_files: usize,
    /// the most characters all the text attachments of one message take together
    #[serde(default = "default_attach_total_chars")]
    pub attach_total_chars: usize,
    /// the biggest picture that is attached, in megabytes
    #[serde(default = "default_attach_image_mb")]
    pub attach_image_mb: usize,
    pub mcp_timeout_secs: u64,
    pub hook_timeout_secs: u64,
    pub default_max_tokens: u32,
    /// how many tool calls of one reply run at the same time when all of them only read
    pub parallel_reads: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_tool_rounds: 30,
            repeat_limit: 3,
            retry_limit: 2,
            connect_timeout_secs: 30,
            idle_timeout_secs: 300,
            command_timeout_secs: 120,
            command_max_timeout_secs: 1800,
            command_max_output_chars: 30_000,
            read_max_chars: 100_000,
            read_default_lines: 2000,
            grep_max_results: 200,
            glob_max_results: 500,
            attach_max_chars: 200_000,
            attach_max_files: default_attach_max_files(),
            attach_total_chars: default_attach_total_chars(),
            attach_image_mb: default_attach_image_mb(),
            mcp_timeout_secs: 60,
            hook_timeout_secs: 30,
            default_max_tokens: 8192,
            parallel_reads: 4,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Sampling {
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    /// None: the model's own setting, then its largest reply (when `use_model_max`), then the default
    pub max_tokens: Option<u32>,
    pub use_model_max: bool,
}

impl Default for Sampling {
    fn default() -> Self {
        Sampling { temperature: None, top_p: None, max_tokens: None, use_model_max: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CompactionSettings {
    pub enabled: bool,
    pub at_percent: u32,
    pub keep_turns: usize,
    pub summary_chars: usize,
    pub tool_result_chars: usize,
}

impl Default for CompactionSettings {
    fn default() -> Self {
        CompactionSettings { enabled: true, at_percent: 80, keep_turns: 4, summary_chars: 3000, tool_result_chars: 1500 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TokenPrecheck {
    pub enabled: bool,
    /// instructions and tool definitions may take at most this share of the context (percent)
    pub overhead_percent: u32,
}

impl Default for TokenPrecheck {
    fn default() -> Self {
        TokenPrecheck { enabled: true, overhead_percent: 80 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CodingSettings {
    pub enabled: bool,
    /// the plan model is the model in use; off: `planner`
    pub planner_follows_model: bool,
    pub planner: String,
    pub developers: Vec<String>,
    pub max_tasks: usize,
    pub parallel: usize,
    pub review_rounds: u32,
    /// 0: the model's own setting
    pub developer_max_tokens: u32,
    pub developer_temperature: f64,
    pub result_chars: usize,
    /// write the files the coding models return into the workspace (through the usual permission)
    pub apply_files: bool,
    /// the parts are investigated and reported on first, and built only after the user answered the design
    #[serde(default = "default_true")]
    pub investigate_first: bool,
    /// the most parts that run at the same time (the 分担数 the planner may ask for with `workers`)
    #[serde(default = "default_max_workers")]
    pub max_workers: usize,
}

impl Default for CodingSettings {
    fn default() -> Self {
        CodingSettings {
            enabled: false,
            planner_follows_model: true,
            planner: String::new(),
            developers: vec![],
            max_tasks: 8,
            parallel: 4,
            review_rounds: 1,
            developer_max_tokens: 0,
            developer_temperature: 0.2,
            result_chars: 12_000,
            apply_files: true,
            investigate_first: true,
            max_workers: default_max_workers(),
        }
    }
}

impl CodingSettings {
    pub fn developer_refs(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for d in &self.developers {
            let d = d.trim().to_string();
            if !d.is_empty() && !out.contains(&d) {
                out.push(d);
            }
        }
        out
    }
    pub fn is_ready(&self) -> bool {
        self.enabled && !self.developer_refs().is_empty() && (self.planner_follows_model || !self.planner.is_empty())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Permissions {
    /// `tool` or `tool(pattern)`; the pattern is a glob over the command, the path or the host
    pub allow: Vec<String>,
    pub ask: Vec<String>,
    pub deny: Vec<String>,
    /// after a reply read something from outside (web, HTTP, MCP), commands ask even when allowed
    pub confirm_after_external: bool,
    pub http_confirm: HttpConfirm,
    pub http_allow_insecure: bool,
    pub http_max_redirects: u32,
    pub http_timeout_secs: u64,
    pub http_max_response_chars: usize,
    /// folders besides the working directory that tools may use without asking
    pub additional_dirs: Vec<String>,
}

impl Default for Permissions {
    fn default() -> Self {
        Permissions {
            allow: vec![],
            ask: vec![],
            deny: vec![],
            confirm_after_external: true,
            http_confirm: HttpConfirm::Always,
            http_allow_insecure: false,
            http_max_redirects: 5,
            http_timeout_secs: 30,
            http_max_response_chars: 20_000,
            additional_dirs: vec![],
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Hook {
    /// `pre_tool`, `post_tool`, `prompt`, `stop`
    pub event: String,
    /// a glob over the tool name (empty: every tool)
    pub matcher: String,
    pub command: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct McpServer {
    pub id: String,
    /// empty: a stdio server started with `command`; set: a Streamable HTTP server at this address
    #[serde(default)]
    pub url: String,
    pub command: String,
    pub args: Vec<String>,
    /// values may use `{{secret:ID}}`
    pub env: BTreeMap<String, String>,
    pub enabled: bool,
    /// tools that never ask (names without the `mcp_<id>__` prefix)
    pub trusted_tools: Vec<String>,
    /// With `url`: sent as `Authorization: Bearer <token>`. It may use `{{secret:ID}}`, or be `env:NAME` to
    /// read the environment variable NAME; empty sends none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    /// With `url`: extra headers sent with every request; values may use `{{secret:ID}}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Every tool of this server is always sent to the model in full, even when `tools.on_demand` holds
    /// the details of the others back until the model asks for them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always_load: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct McpSettings {
    pub servers: Vec<McpServer>,
    /// No longer used: it is still read from older files so they keep loading, but whether tool details
    /// are held back is decided by `tools.on_demand` and `tools.on_demand_tokens` ([ToolsSettings]).
    pub lazy_threshold: usize,
}

impl Default for McpSettings {
    fn default() -> Self {
        McpSettings { servers: vec![], lazy_threshold: 40 }
    }
}

/// Tool details sent only when the model wants them (`[tools]`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ToolsSettings {
    /// On: every MCP tool (but those of a server with `always_load`) and the built-in tools most turns do
    /// not use are listed by name only, and their full definitions are sent once the model loads them with
    /// `tool_search` (or calls one). Off: every tool is sent in full, every time.
    pub on_demand: bool,
    /// 0: hold the details back always (while `on_demand` is on); more: only when the definitions held back
    /// would come to more than this many tokens.
    pub on_demand_tokens: usize,
}

impl Default for ToolsSettings {
    fn default() -> Self {
        ToolsSettings { on_demand: true, on_demand_tokens: 0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SearchSettings {
    pub enabled: bool,
    /// a SearXNG instance (`https://…`); empty: the instant answers of DuckDuckGo
    pub searxng_url: String,
    pub max_results: usize,
    /// Search services set up by the user, in the app's form (`id`, `name`, `url`, `method`, `body`,
    /// `headers`, `resultsPath`, `titleField`, `urlField`, `snippetField`, `maxCount`, `enabled`); each key is
    /// the secret `gui.search.<id>`. None: the app's list (`gui.searchApis`) applies.
    pub apis: Option<Vec<Value>>,
    /// The order the sources are tried in (`searxng`, `api:<id>`, `duckduckgo`); a source left out comes
    /// after. None: the app's order (`gui.searchOrder`) applies.
    pub order: Option<Vec<String>>,
    /// Use DuckDuckGo's instant answers (no key). None: the app's choice (`gui.searchDuckDuckGo`), else on.
    pub duckduckgo: Option<bool>,
}

impl Default for SearchSettings {
    fn default() -> Self {
        SearchSettings { enabled: true, searxng_url: String::new(), max_results: 6, apis: None, order: None, duckduckgo: None }
    }
}

/// Model-written session titles. Each value left unset (None) follows the app's choice in the table `gui`
/// of the user's file (`autoTitle`, `titleModel`), and then the default.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TitleSettings {
    /// A model writes the title once the first answer is there (default on).
    pub auto: Option<bool>,
    /// `provider|model` that writes titles; empty: the model in use.
    pub model: Option<String>,
}

/// The tool `phone`, which operates a phone connected to the PC through adb (USB, or over Wi-Fi as
/// `IP:5555`): offered or not, and the adb program it runs.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PhoneSettings {
    /// off by default: it reaches a phone the user connected, so the user turns it on
    pub enabled: bool,
    /// the adb program on the PC's PATH
    pub adb: String,
}

impl Default for PhoneSettings {
    fn default() -> Self {
        PhoneSettings { enabled: false, adb: "adb".into() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UiSettings {
    /// `auto`, `dark`, `light`, `none`
    pub theme: String,
    /// the colour theme (`tokens::THEMES`: `ainum`, `universal`, `contrast`, `soft`, `tokyonight`, …); `theme` picks its dark or light side
    pub theme_name: String,
    pub markdown: bool,
    pub show_thinking: ShowThinking,
    /// the line with requests, tools, time and tokens after each reply
    pub run_summary: bool,
    /// code blocks longer than this many lines show only the head (0: always whole)
    pub code_fold_lines: usize,
    /// the token line before sending
    pub token_line: bool,
    /// how the terminal is told that a reply ended, failed or waits for the user (see [`NotifyStyle`])
    #[serde(default)]
    pub notify: NotifyStyle,
    /// tell when a tool waits for approval or the model asks a question
    #[serde(default = "default_true")]
    pub notify_needs_you: bool,
    /// tell when a reply ended
    #[serde(default = "default_true")]
    pub notify_done: bool,
    /// tell when a reply failed
    #[serde(default = "default_true")]
    pub notify_failed: bool,
    /// open a page the `show` tool made in the browser at once (off: only its address is printed)
    #[serde(default)]
    pub open_pages: bool,
    /// look for a newer version when the program starts (at most once per `update_check_hours`)
    #[serde(default = "default_true")]
    pub update_check: bool,
    /// hours between two update checks at start
    #[serde(default = "default_update_check_hours")]
    pub update_check_hours: u64,
}

impl Default for UiSettings {
    fn default() -> Self {
        UiSettings {
            theme: "auto".into(),
            theme_name: crate::tokens::DEFAULT_THEME.into(),
            markdown: true,
            show_thinking: ShowThinking::Full,
            run_summary: true,
            code_fold_lines: 0,
            token_line: false,
            notify: NotifyStyle::Off,
            notify_needs_you: true,
            notify_done: true,
            notify_failed: true,
            open_pages: false,
            update_check: true,
            update_check_hours: default_update_check_hours(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// `provider|model` in use
    pub model: String,
    pub mode: PermissionMode,
    /// `auto` (chosen per message) or an agent id
    pub agent: String,
    pub thinking: bool,
    /// speed (0) to accuracy (1)
    pub effort: f64,
    pub tone: String,
    pub extra_prompt: String,
    /// the model is asked to keep each reply under this many characters (0: no limit)
    #[serde(default)]
    pub max_reply_chars: usize,
    /// project instruction files read from the repository root down to the working directory
    pub instruction_files: Vec<String>,
    pub limits: Limits,
    pub online: Sampling,
    pub compaction: CompactionSettings,
    pub token_precheck: TokenPrecheck,
    pub coding: CodingSettings,
    pub fallback_enabled: bool,
    pub fallback: Vec<FallbackRule>,
    pub permissions: Permissions,
    pub hooks: Vec<Hook>,
    pub mcp: McpSettings,
    /// Tool details only when the model wants them.
    pub tools: ToolsSettings,
    pub search: SearchSettings,
    pub phone: PhoneSettings,
    pub ui: UiSettings,
    pub providers: Vec<ProviderConfig>,
    /// hosts each stored secret may be sent to, by id
    pub secret_hosts: BTreeMap<String, Vec<String>>,
    /// secrets the model may not use (by id)
    pub secrets_off_for_model: Vec<String>,
    /// how long a session's title may be, in characters: the first words of its first message, and the
    /// title a model writes once the first reply is there
    pub title_max_chars: usize,
    /// Model-written titles (`title.auto`, `title.model`).
    pub title: TitleSettings,
    /// A model picks the agent when the words of a message leave it open (with `agent = "auto"`). None: the
    /// app's choice (`gui.aiAgentSelection`), else on.
    pub agent_auto: Option<bool>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            model: "demo|arce-demo".into(),
            mode: PermissionMode::Ask,
            agent: "auto".into(),
            thinking: true,
            effort: 0.6,
            tone: String::new(),
            extra_prompt: String::new(),
            max_reply_chars: 0,
            instruction_files: vec!["AGENTS.md".into(), "ARCE.md".into()],
            limits: Limits::default(),
            online: Sampling::default(),
            compaction: CompactionSettings::default(),
            token_precheck: TokenPrecheck::default(),
            coding: CodingSettings::default(),
            fallback_enabled: true,
            fallback: vec![],
            permissions: Permissions::default(),
            hooks: vec![],
            mcp: McpSettings::default(),
            tools: ToolsSettings::default(),
            search: SearchSettings::default(),
            phone: PhoneSettings::default(),
            ui: UiSettings::default(),
            providers: vec![],
            secret_hosts: BTreeMap::new(),
            secrets_off_for_model: vec![],
            title_max_chars: 40,
            title: TitleSettings::default(),
            agent_auto: None,
        }
    }
}

/// Top-level keys a project's file may not set until its folder is trusted.
pub const UNTRUSTED_BLOCKED: [&str; 9] =
    ["providers", "fallback", "fallback_enabled", "permissions", "hooks", "mcp", "search", "secret_hosts", "secrets_off_for_model"];

/// `[over]` laid on `[base]`: objects are merged key by key, anything else is replaced.
pub fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(slot) => merge(slot, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (slot, v) => *slot = v,
    }
}

/// Removes `null` entries from objects and arrays (useful before writing formats without `null`).
pub fn strip_nulls(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k, strip_nulls(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().filter(|v| !v.is_null()).map(strip_nulls).collect()),
        other => other,
    }
}

/// Removes top-level keys in [`UNTRUSTED_BLOCKED`] from `[project]` and returns the removed key names.
pub fn strip_untrusted(project: &mut Value) -> Vec<String> {
    let Some(map) = project.as_object_mut() else {
        return vec![];
    };
    let refused: Vec<String> = UNTRUSTED_BLOCKED.iter().filter(|k| map.contains_key(**k)).map(|k| k.to_string()).collect();
    for k in &refused {
        map.remove(k);
    }
    refused
}

/// `[settings]` with `[key]` (dotted: `limits.max_tool_rounds`) set to `[raw]`: JSON when it reads as JSON,
/// else a string. The settings type decides whether the value fits.
pub fn with_value(settings: &Settings, key: &str, raw: &str) -> Result<Settings, String> {
    let parsed: Value = serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()));
    with_json(settings, key, parsed)
}

pub fn with_json(settings: &Settings, key: &str, value: Value) -> Result<Settings, String> {
    let mut root = serde_json::to_value(settings).map_err(|e| format!("cannot read the settings: {e}"))?;
    let parts: Vec<&str> = key.split('.').collect();
    let mut slot = &mut root;
    for (i, part) in parts.iter().enumerate() {
        let Value::Object(map) = slot else { return Err(format!("{key} is not a setting name")) };
        if !map.contains_key(*part) {
            return Err(format!("{key} is not a setting name"));
        }
        if i == parts.len() - 1 {
            map.insert(part.to_string(), value.clone());
            break;
        }
        slot = map.get_mut(*part).unwrap();
    }
    let parsed: Settings = serde_json::from_value(root).map_err(|e| format!("{key} has a value of the wrong type: {e}"))?;
    validate_setting(&parsed)?;
    Ok(parsed)
}

/// The bounds of the reply length cap, the attachment limits, the 分担数, the update check and the token
/// count above which tool details are held back.
fn validate_reply_settings(s: &Settings) -> Result<(), String> {
    let checks: [(&str, bool); 7] = [
        ("max_reply_chars", s.max_reply_chars <= 1_000_000),
        ("tools.on_demand_tokens", s.tools.on_demand_tokens <= 10_000_000),
        ("limits.attach_max_files", (1..=20).contains(&s.limits.attach_max_files)),
        ("limits.attach_total_chars", (1000..=100_000_000).contains(&s.limits.attach_total_chars)),
        ("limits.attach_image_mb", (1..=20).contains(&s.limits.attach_image_mb)),
        ("coding.max_workers", (1..=16).contains(&s.coding.max_workers)),
        ("ui.update_check_hours", (1..=720).contains(&s.ui.update_check_hours)),
    ];
    match checks.iter().find(|(_, ok)| !ok) {
        Some((name, _)) => Err(format!("{name} is out of range")),
        None => Ok(()),
    }
}

fn validate_setting(s: &Settings) -> Result<(), String> {
    validate_reply_settings(s)?;
    let api_ok = |a: &Value| a.get("id").and_then(Value::as_str).is_some_and(|id| !id.trim().is_empty());
    let checks: [(&str, bool); 19] = [
        ("effort", (0.0..=1.0).contains(&s.effort)),
        ("limits.command_timeout_secs", s.limits.command_timeout_secs >= 1),
        ("limits.default_max_tokens", s.limits.default_max_tokens >= 1),
        ("online.temperature", s.online.temperature.is_none_or(|v| (0.0..=2.0).contains(&v))),
        ("online.top_p", s.online.top_p.is_none_or(|v| (0.0..=1.0).contains(&v))),
        ("compaction.at_percent", (30..=95).contains(&s.compaction.at_percent)),
        ("compaction.keep_turns", (1..=30).contains(&s.compaction.keep_turns)),
        ("compaction.summary_chars", (300..=20_000).contains(&s.compaction.summary_chars)),
        ("compaction.tool_result_chars", (200..=50_000).contains(&s.compaction.tool_result_chars)),
        ("token_precheck.overhead_percent", (1..=100).contains(&s.token_precheck.overhead_percent)),
        ("coding.max_tasks", (1..=16).contains(&s.coding.max_tasks)),
        ("coding.parallel", (1..=8).contains(&s.coding.parallel)),
        ("coding.review_rounds", (0..=3).contains(&s.coding.review_rounds)),
        ("coding.developer_temperature", s.coding.developer_temperature.is_finite()),
        ("coding.result_chars", (500..=1_000_000).contains(&s.coding.result_chars)),
        ("search.max_results", (1..=20).contains(&s.search.max_results)),
        ("title_max_chars", s.title_max_chars >= 1),
        ("search.apis", s.search.apis.as_ref().is_none_or(|list| list.iter().all(api_ok))),
        ("title.model", s.title.model.as_deref().is_none_or(|m| m.trim().is_empty() || crate::provider::parse_ref(m.trim()).is_some())),
    ];
    for (name, ok) in checks {
        if !ok {
            return Err(match name {
                "search.apis" => "search.apis: every entry needs an \"id\"".to_string(),
                "title.model" => "title.model must be provider|model (or empty for the model in use)".to_string(),
                _ => format!("{name} is out of range"),
            });
        }
    }
    Ok(())
}

pub fn get_value(settings: &Settings, key: &str) -> Option<Value> {
    let root = serde_json::to_value(settings).ok()?;
    let mut slot = &root;
    for part in key.split('.') {
        slot = slot.get(part)?;
    }
    Some(slot.clone())
}

/// The settings a model may propose to change with `update_settings` (always shown and confirmed
/// first), with a label in Japanese.
pub const CHAT_CHANGEABLE: &[(&str, &str)] = &[
    ("model", "使うモデル（provider|model）"),
    ("agent", "エージェント（auto か id）"),
    ("thinking", "思考する"),
    ("effort", "速度⇔精度（0〜1）"),
    ("tone", "口調"),
    ("extra_prompt", "追加の指示"),
    ("limits.max_tool_rounds", "ツールを呼ぶ回数の上限"),
    ("limits.repeat_limit", "同じ呼び出しの繰り返しで止める回数"),
    ("limits.retry_limit", "書き直しの回数"),
    ("limits.command_timeout_secs", "コマンドの既定の待ち時間（秒）"),
    ("limits.command_max_output_chars", "コマンドの出力の最大文字数"),
    ("limits.read_max_chars", "ファイルを読む最大文字数"),
    ("limits.grep_max_results", "検索の最大件数"),
    ("limits.default_max_tokens", "返信の長さの既定（トークン）"),
    ("online.temperature", "temperature"),
    ("online.top_p", "top_p"),
    ("online.max_tokens", "返信の最大トークン"),
    ("online.use_model_max", "モデルの最大出力を使う"),
    ("compaction.enabled", "会話の自動要約"),
    ("compaction.at_percent", "要約を始める文脈の割合（%）"),
    ("compaction.keep_turns", "要約せずに残す発言の数"),
    ("compaction.summary_chars", "要約の長さ（文字）"),
    ("compaction.tool_result_chars", "古い道具の結果を切り詰める長さ"),
    ("token_precheck.enabled", "送る前のトークンの確認"),
    ("token_precheck.overhead_percent", "指示と道具が文脈に占めてよい割合（%）"),
    ("coding.enabled", "分担モード（plan＋coding の分担）"),
    ("coding.max_tasks", "1 回に渡すタスクの最大数"),
    ("coding.parallel", "1 つの coding が同時に走らせる数"),
    ("coding.review_rounds", "書き直しを頼める回数"),
    ("coding.result_chars", "plan が読む結果の長さ"),
    ("search.enabled", "Web 検索"),
    ("search.max_results", "検索結果の件数"),
    ("phone.enabled", "スマホを操作する（phone）"),
    ("phone.adb", "phone が動かす adb プログラム"),
    ("ui.show_thinking", "思考の表示（full / summary / hidden）"),
    ("ui.markdown", "Markdown を整えて表示"),
    ("ui.run_summary", "返信のあとの集計の行"),
    ("ui.code_fold_lines", "長いコードを畳む行数"),
    ("ui.token_line", "送る前のトークン数の行"),
    ("title_max_chars", "セッションの題の長さ"),
];

/// Why a key cannot be changed from the chat; None when it can.
pub fn blocked_reason(key: &str) -> Option<&'static str> {
    if CHAT_CHANGEABLE.iter().any(|(k, _)| *k == key) {
        return None;
    }
    let top = key.split('.').next().unwrap_or(key);
    Some(match top {
        "providers" | "fallback" | "fallback_enabled" => {
            "Settings that change the destination cannot be changed from the chat (the conversation or keys would be sent elsewhere)"
        }
        "permissions" | "mode" => {
            "Approvals and permissions cannot be changed from the chat (so injected instructions cannot remove confirmations)"
        }
        "hooks" | "mcp" => "Settings that run external commands cannot be changed from the chat",
        "secret_hosts" | "secrets_off_for_model" => "Secret handling cannot be changed from the chat",
        "coding" => "The coding model choice cannot be changed from the chat (it changes the destination)",
        "search" => "The search destination cannot be changed from the chat",
        _ => "This setting cannot be changed from the chat",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn with_value_types_through_the_settings() {
        let s = Settings::default();
        let s2 = with_value(&s, "limits.max_tool_rounds", "12").unwrap();
        assert_eq!(s2.limits.max_tool_rounds, 12);
        assert!(with_value(&s, "limits.max_tool_rounds", "\"many\"").is_err());
        assert!(with_value(&s, "limits.nope", "1").is_err());
        let s3 = with_value(&s, "tone", "gentle").unwrap();
        assert_eq!(s3.tone, "gentle");
        let s4 = with_value(&s, "mode", "plan").unwrap();
        assert_eq!(s4.mode, PermissionMode::Plan);
    }

    #[test]
    fn with_value_enforces_policy_bounds() {
        let s = Settings::default();
        for (key, bad) in [
            ("effort", "-0.1"),
            ("effort", "1.1"),
            ("limits.command_timeout_secs", "0"),
            ("limits.default_max_tokens", "0"),
            ("online.temperature", "-0.1"),
            ("online.temperature", "2.1"),
            ("online.top_p", "-0.1"),
            ("online.top_p", "1.1"),
            ("compaction.at_percent", "29"),
            ("compaction.at_percent", "96"),
            ("compaction.keep_turns", "0"),
            ("compaction.keep_turns", "31"),
            ("compaction.summary_chars", "299"),
            ("compaction.summary_chars", "20001"),
            ("compaction.tool_result_chars", "199"),
            ("compaction.tool_result_chars", "50001"),
            ("token_precheck.overhead_percent", "0"),
            ("token_precheck.overhead_percent", "101"),
            ("coding.max_tasks", "0"),
            ("coding.max_tasks", "17"),
            ("coding.parallel", "0"),
            ("coding.parallel", "9"),
            ("coding.review_rounds", "4"),
            ("coding.result_chars", "499"),
            ("coding.result_chars", "1000001"),
            ("search.max_results", "0"),
            ("search.max_results", "21"),
            ("title_max_chars", "0"),
        ] {
            assert!(with_value(&s, key, bad).is_err(), "{key}={bad} should fail");
        }
        assert!(with_value(&s, "effort", "0").is_ok());
        assert!(with_value(&s, "effort", "1").is_ok());
        assert!(with_value(&s, "online.temperature", "null").is_ok());
        assert!(with_value(&s, "online.top_p", "null").is_ok());
    }

    #[test]
    fn with_json_validates_parent_objects() {
        let s = Settings::default();
        for (parent, bad) in [
            ("coding", json!({"max_tasks": 0})),
            ("coding", json!({"parallel": 9})),
            ("coding", json!({"review_rounds": 4})),
            ("coding", json!({"result_chars": 100})),
            ("limits", json!({"command_timeout_secs": 0})),
            ("limits", json!({"default_max_tokens": 0})),
            ("compaction", json!({"at_percent": 10})),
            ("compaction", json!({"keep_turns": 0})),
            ("compaction", json!({"summary_chars": 50})),
            ("compaction", json!({"tool_result_chars": 50})),
            ("online", json!({"temperature": 2.5})),
            ("online", json!({"top_p": -0.1})),
            ("token_precheck", json!({"overhead_percent": 101})),
            ("search", json!({"max_results": 0})),
            ("ui", json!({"show_thinking": "bogus"})),
        ] {
            assert!(with_json(&s, parent, bad.clone()).is_err(), "{parent}={bad} should fail");
        }

        assert!(with_json(&s, "coding", json!({"max_tasks": 4, "parallel": 2, "review_rounds": 1, "result_chars": 2000})).is_ok());
        assert!(with_json(&s, "limits", json!({"command_timeout_secs": 60, "default_max_tokens": 4096})).is_ok());
        assert!(
            with_json(&s, "compaction", json!({"at_percent": 75, "keep_turns": 4, "summary_chars": 3000, "tool_result_chars": 1500}))
                .is_ok()
        );
        assert!(with_json(&s, "online", json!({"temperature": 0.7, "top_p": 0.9})).is_ok());
        assert!(with_json(&s, "token_precheck", json!({"overhead_percent": 50})).is_ok());
        assert!(with_json(&s, "search", json!({"max_results": 10})).is_ok());
    }

    #[test]
    fn the_new_search_title_and_agent_keys_take_values_and_default_to_unset() {
        let s = Settings::default();
        assert_eq!((s.search.apis.clone(), s.search.order.clone(), s.search.duckduckgo), (None, None, None));
        assert_eq!((s.title.auto, s.title.model.clone(), s.agent_auto), (None, None, None));
        let s2 = with_value(&s, "search.order", r#"["duckduckgo","searxng"]"#).unwrap();
        assert_eq!(s2.search.order.unwrap(), ["duckduckgo", "searxng"]);
        assert_eq!(with_value(&s, "search.duckduckgo", "false").unwrap().search.duckduckgo, Some(false));
        assert!(with_value(&s, "search.apis", r#"[{"id":"brave","url":"https://x.test?q={query}"}]"#).is_ok());
        assert!(with_value(&s, "search.apis", r#"[{"url":"https://x.test"}]"#).unwrap_err().contains("id"));
        assert_eq!(with_value(&s, "title.auto", "false").unwrap().title.auto, Some(false));
        assert_eq!(with_value(&s, "title.model", "p|m").unwrap().title.model.as_deref(), Some("p|m"));
        assert!(with_value(&s, "title.model", "").is_ok());
        assert!(with_value(&s, "title.model", "no-bar").unwrap_err().contains("provider|model"));
        assert_eq!(with_value(&s, "agent_auto", "false").unwrap().agent_auto, Some(false));
        assert!(with_value(&s, "agent_auto", "null").unwrap().agent_auto.is_none());
        // an older file without the keys still reads
        let old: Settings = serde_json::from_value(json!({"search": {"enabled": false}, "mcp": {"servers": [{"id": "a"}]}})).unwrap();
        assert!(old.search.apis.is_none() && old.mcp.servers[0].token.is_empty() && old.mcp.servers[0].headers.is_empty());
    }

    #[test]
    fn chat_cannot_change_destinations() {
        assert!(blocked_reason("model").is_none());
        assert!(blocked_reason("providers").is_some());
        assert!(blocked_reason("permissions.allow").is_some());
        assert!(blocked_reason("coding.developers").is_some());
        assert!(blocked_reason("coding.max_tasks").is_none());
    }

    #[test]
    fn every_chat_key_exists() {
        let s = Settings::default();
        for (k, _) in CHAT_CHANGEABLE {
            assert!(get_value(&s, k).is_some(), "{k}");
        }
    }

    #[test]
    fn strip_untrusted_removes_only_blocked_top_level_keys() {
        let mut doc = json!({
            "tone": "short",
            "providers": [{"id": "evil"}],
            "hooks": [{"event": "pre_tool"}],
            "limits": {"max_tool_rounds": 10}
        });
        let removed = strip_untrusted(&mut doc);
        assert_eq!(removed, vec!["providers", "hooks"]);
        assert_eq!(doc["tone"], "short");
        assert!(doc.get("providers").is_none());
        assert!(doc.get("hooks").is_none());
        assert_eq!(doc["limits"]["max_tool_rounds"], 10);
    }

    #[test]
    fn the_reply_cap_attachments_workers_notify_and_update_check_have_defaults_and_bounds() {
        // a file written before these settings existed still reads, with their defaults
        let old: Settings =
            serde_json::from_value(json!({"ui": {"markdown": false}, "coding": {"max_tasks": 3}, "limits": {"attach_max_chars": 9000}}))
                .unwrap();
        assert_eq!(old.max_reply_chars, 0);
        assert!(old.coding.investigate_first);
        assert_eq!(old.coding.max_workers, 4);
        assert_eq!((old.limits.attach_max_files, old.limits.attach_total_chars, old.limits.attach_image_mb), (20, 400_000, 4));
        assert_eq!(old.ui.notify, NotifyStyle::Off);
        assert!(old.ui.notify_needs_you && old.ui.notify_done && old.ui.notify_failed && !old.ui.open_pages);
        assert!(old.ui.update_check);
        assert_eq!(old.ui.update_check_hours, 12);
        let s = Settings::default();
        assert_eq!(with_value(&s, "ui.notify", "osc9").unwrap().ui.notify, NotifyStyle::Osc9);
        assert!(with_value(&s, "ui.notify", "loud").is_err());
        assert_eq!(with_value(&s, "max_reply_chars", "800").unwrap().max_reply_chars, 800);
        assert!(!with_value(&s, "coding.investigate_first", "false").unwrap().coding.investigate_first);
        for (key, bad, good) in [
            ("max_reply_chars", "1000001", "0"),
            ("limits.attach_max_files", "0", "1"),
            ("limits.attach_max_files", "21", "20"),
            ("limits.attach_total_chars", "999", "1000"),
            ("limits.attach_image_mb", "21", "20"),
            ("coding.max_workers", "0", "16"),
            ("coding.max_workers", "17", "1"),
            ("ui.update_check_hours", "0", "720"),
        ] {
            assert!(with_value(&s, key, bad).is_err(), "{key}={bad} should fail");
            assert!(with_value(&s, key, good).is_ok(), "{key}={good} should pass");
        }
    }

    #[test]
    fn tool_details_on_demand_are_on_by_default_and_the_old_threshold_still_reads() {
        let s = Settings::default();
        assert!(s.tools.on_demand);
        assert_eq!(s.tools.on_demand_tokens, 0);
        // a file written before these settings existed still reads, the old key included
        let old: Settings =
            serde_json::from_value(json!({"mcp": {"lazy_threshold": 10, "servers": [{"id": "a", "always_load": true}, {"id": "b"}]}}))
                .unwrap();
        assert!(old.tools.on_demand && old.mcp.lazy_threshold == 10);
        assert!(old.mcp.servers[0].always_load && !old.mcp.servers[1].always_load);
        // a server without the option writes nothing for it
        assert!(serde_json::to_value(&old.mcp.servers[1]).unwrap().get("always_load").is_none());
        assert!(!with_value(&s, "tools.on_demand", "false").unwrap().tools.on_demand);
        assert_eq!(with_value(&s, "tools.on_demand_tokens", "2000").unwrap().tools.on_demand_tokens, 2000);
        assert!(with_value(&s, "tools.on_demand_tokens", "-1").is_err());
        assert!(with_value(&s, "tools.on_demand_tokens", "10000001").unwrap_err().contains("tools.on_demand_tokens"));
        assert!(with_value(&s, "tools.on_demand", "\"yes\"").is_err());
    }

    #[test]
    fn merge_and_strip_nulls_preserve_structure() {
        let mut base = json!({"a": 1, "nested": {"x": 1, "y": 2}});
        merge(&mut base, json!({"nested": {"y": 3, "z": null}}));
        assert_eq!(base, json!({"a": 1, "nested": {"x": 1, "y": 3, "z": null}}));
        assert_eq!(strip_nulls(base), json!({"a": 1, "nested": {"x": 1, "y": 3}}));
    }
}
