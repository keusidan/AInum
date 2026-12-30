//! Settings: everything except secrets is a setting.
//!
//! The user's file is `~/.config/ainum/settings.toml`; a project may add `.ainum/settings.toml`. A
//! project's file can change only what cannot send anything anywhere until the folder is trusted
//! (`ainum trust`): providers, fallback rules, permissions, hooks, MCP servers, search and HTTP settings
//! of an untrusted folder are ignored, because a cloned repository is not the user.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

/// The settings schema, policy and pure helpers live in the shared core
/// (`arce_base::settings_spec`); they are re-exported here so the rest of the CLI keeps
/// using `crate::settings::…`.
pub use arce_base::settings_spec::{
    CHAT_CHANGEABLE, CodingSettings, CompactionSettings, Hook, HttpConfirm, Limits, McpServer, McpSettings, PermissionMode, Permissions,
    Sampling, SearchSettings, Settings, ShowThinking, TitleSettings, TokenPrecheck, UNTRUSTED_BLOCKED, UiSettings, blocked_reason,
    get_value, merge, strip_nulls, strip_untrusted, with_json, with_value,
};

/// The environment variable that puts every file of the command line under one folder.
pub const HOME_ENV: &str = "AINUM_HOME";
/// [`HOME_ENV`] before the command line was called `ainum`, read when the new one is not set.
pub const LEGACY_HOME_ENV: &str = "ARCE_HOME";

/// The folder of the user's files in the system's settings and data folders.
pub const DIR_NAME: &str = "ainum";
/// [`DIR_NAME`] before the command line was called `ainum`; such a folder is moved once.
pub const LEGACY_DIR_NAME: &str = "arce";

/// A project's own folder.
pub const PROJECT_DIR: &str = ".ainum";
/// [`PROJECT_DIR`] before the command line was called `ainum`, used when a project has no `.ainum/`.
pub const LEGACY_PROJECT_DIR: &str = ".arce";

/// The value of the environment variable [name], else of [legacy]; an empty value counts as unset.
pub fn env_value(name: &str, legacy: &str) -> Option<std::ffi::OsString> {
    [name, legacy].into_iter().find_map(|n| std::env::var_os(n).filter(|v| !v.is_empty()))
}

/// The folder [DIR_NAME] in [base]. An older [LEGACY_DIR_NAME] folder there is moved to it once, when
/// there is no [DIR_NAME] folder yet; when the move fails, the older folder is used as it is.
pub fn named_dir(base: &Path) -> PathBuf {
    let dir = base.join(DIR_NAME);
    let legacy = base.join(LEGACY_DIR_NAME);
    if dir.exists() || !legacy.is_dir() {
        return dir;
    }
    match std::fs::rename(&legacy, &dir) {
        Ok(()) => dir,
        Err(_) => legacy,
    }
}

/// A project's own folder in [root]: `.ainum/`, or `.arce/` when only that one is there.
pub fn project_dir(root: &Path) -> PathBuf {
    let dir = root.join(PROJECT_DIR);
    let legacy = root.join(LEGACY_PROJECT_DIR);
    if !dir.is_dir() && legacy.is_dir() { legacy } else { dir }
}

/// A project's own settings file (in [project_dir]).
pub fn project_settings_file(root: &Path) -> PathBuf {
    project_dir(root).join("settings.toml")
}

#[derive(Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn detect() -> Paths {
        if let Some(home) = env_value(HOME_ENV, LEGACY_HOME_ENV) {
            let home = PathBuf::from(home);
            return Paths { config_dir: home.join("config"), data_dir: home.join("data") };
        }
        let config = named_dir(&dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")));
        let data = named_dir(&dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")));
        Paths { config_dir: config, data_dir: data }
    }
    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.toml")
    }
    pub fn secrets_file(&self) -> PathBuf {
        self.data_dir.join("secrets.json")
    }
    pub fn sessions_dir(&self) -> PathBuf {
        self.data_dir.join("sessions")
    }
    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join("history.txt")
    }
    pub fn trusted_file(&self) -> PathBuf {
        self.data_dir.join("trusted.json")
    }
    pub fn global_instructions(&self) -> PathBuf {
        self.config_dir.join("AGENTS.md")
    }
    pub fn commands_dir(&self) -> PathBuf {
        self.config_dir.join("commands")
    }
}

/// The settings as loaded, with what was refused from the project's file.
pub struct Loaded {
    pub settings: Settings,
    pub warnings: Vec<String>,
    pub project_file: Option<PathBuf>,
    pub trusted: bool,
}

pub fn read_toml(path: &Path) -> Result<Option<Value>> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let t: toml::Value = toml::from_str(&text).with_context(|| format!("cannot read {}", path.display()))?;
            Ok(Some(serde_json::to_value(t)?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// The project folder: the nearest folder upwards with `.ainum/`, `.arce/` or `.git`, else [cwd].
pub fn project_root(cwd: &Path) -> PathBuf {
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        if d.join(PROJECT_DIR).is_dir() || d.join(LEGACY_PROJECT_DIR).is_dir() || d.join(".git").exists() {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    cwd.to_path_buf()
}

pub fn trusted_dirs(paths: &Paths) -> Vec<PathBuf> {
    std::fs::read_to_string(paths.trusted_file()).ok().and_then(|t| serde_json::from_str::<Vec<PathBuf>>(&t).ok()).unwrap_or_default()
}

pub fn is_trusted(paths: &Paths, root: &Path) -> bool {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    trusted_dirs(paths).iter().any(|t| root.starts_with(t))
}

pub fn trust(paths: &Paths, root: &Path, on: bool) -> Result<()> {
    let root = root.canonicalize()?;
    let mut list = trusted_dirs(paths);
    list.retain(|p| p != &root);
    if on {
        list.push(root);
    }
    std::fs::create_dir_all(&paths.data_dir)?;
    std::fs::write(paths.trusted_file(), serde_json::to_string_pretty(&list)?)?;
    Ok(())
}

pub fn load(paths: &Paths, cwd: &Path) -> Result<Loaded> {
    let mut value = serde_json::to_value(Settings::default())?;
    let mut warnings = vec![];
    // the app's own fields of the providers (`gui_providers`), read only from the user's own file
    let mut gui_providers = Value::Null;
    // the app's MCP servers (`gui.mcpServers`), likewise read only from the user's own file
    let mut gui_mcp = vec![];
    if let Some(user) = read_toml(&paths.settings_file())? {
        if let Some(g) = user.get("gui_providers") {
            gui_providers = g.clone();
        }
        gui_mcp = gui_mcp_servers(&user);
        merge(&mut value, user);
    }
    let root = project_root(cwd);
    let trusted = is_trusted(paths, &root);
    let project_path = project_settings_file(&root);
    let mut project_file = None;
    if let Some(mut project) = read_toml(&project_path)? {
        project_file = Some(project_path.clone());
        if !trusted && let Value::Object(map) = &mut project {
            let refused: Vec<String> = UNTRUSTED_BLOCKED.iter().filter(|k| map.contains_key(**k)).map(|k| k.to_string()).collect();
            for k in &refused {
                map.remove(k);
            }
            if !refused.is_empty() {
                warnings.push(format!(
                    "this folder is not trusted, so these keys in {} were not read: {} (trust it with `ainum trust`)",
                    project_path.display(),
                    refused.join(", ")
                ));
            }
        }
        merge(&mut value, project);
    }
    if let Some(providers) = value.get_mut("providers") {
        crate::provider::merge_gui_providers(providers, &gui_providers);
    }
    let mut settings: Settings = serde_json::from_value(value).context("a settings value has the wrong type")?;
    for server in gui_mcp {
        if !settings.mcp.servers.iter().any(|s| s.id == server.id) {
            settings.mcp.servers.push(server);
        }
    }
    // a model whose way of sending thinking was never chosen gets the guessed one, as in the app
    crate::provider::infer_thinking(&mut settings.providers);
    for p in &settings.providers {
        warnings.extend(p.problems());
    }
    settings.providers.retain(|p| p.problems().is_empty());
    // a Cloudflare gateway shows as one provider per upstream, all with its key (never written back)
    settings.providers = arce_base::cloudflare::split(std::mem::take(&mut settings.providers));
    for p in &settings.providers {
        if crate::provider::sends_secrets_in_the_clear(&p.base_url) {
            warnings.push(format!("{}: this address is not encrypted (the key could be read by others)", p.id));
        }
    }
    Ok(Loaded { settings, warnings, project_file, trusted })
}

/// [settings] with [key] (dotted: `limits.max_tool_rounds`) set to [raw]: JSON when it reads as JSON,
/// else a string. The settings type decides whether the value fits.
pub fn persist(path: &Path, key: &str, value: Value) -> Result<()> {
    let mut doc: Value = read_toml(path)?.unwrap_or(Value::Object(Default::default()));
    let parts: Vec<&str> = key.split('.').collect();
    let mut slot = &mut doc;
    for (i, part) in parts.iter().enumerate() {
        if !slot.is_object() {
            *slot = Value::Object(Default::default());
        }
        let map = slot.as_object_mut().unwrap();
        if i == parts.len() - 1 {
            map.insert(part.to_string(), value.clone());
            break;
        }
        slot = map.entry(part.to_string()).or_insert_with(|| Value::Object(Default::default()));
    }
    write_checked(path, key, doc)
}

/// Removes the top-level [key] from the file, so its default applies (nothing happens when it is not there).
pub fn unset(path: &Path, key: &str) -> Result<()> {
    let Some(mut doc) = read_toml(path)? else { return Ok(()) };
    if doc.as_object_mut().and_then(|map| map.remove(key)).is_none() {
        return Ok(());
    }
    write_checked(path, key, doc)
}

/// Removes [key] (dotted: `limits.max_tool_rounds`) from the file, so the value of the next file down (or the
/// default) applies. A table left empty goes too. Nothing happens when the key is not there.
pub fn unset_path(path: &Path, key: &str) -> Result<()> {
    let Some(mut doc) = read_toml(path)? else { return Ok(()) };
    fn remove(slot: &mut Value, parts: &[&str]) -> bool {
        let Some(map) = slot.as_object_mut() else { return false };
        match parts {
            [] => false,
            [last] => map.remove(*last).is_some(),
            [first, rest @ ..] => {
                let Some(inner) = map.get_mut(*first) else { return false };
                let removed = remove(inner, rest);
                if removed && inner.as_object().is_some_and(|m| m.is_empty()) {
                    map.remove(*first);
                }
                removed
            }
        }
    }
    let parts: Vec<&str> = key.split('.').collect();
    if !remove(&mut doc, &parts) {
        return Ok(());
    }
    write_checked(path, key, doc)
}

/// Settings read only from the user's own file (with the app's values in the table `gui` of that file as
/// their fallback), so a project's file may not set them: model-written titles, the model-based agent
/// choice, and the search services and their order.
pub fn is_user_file_only(key: &str) -> bool {
    let top = key.split('.').next().unwrap_or(key);
    top == "title" || top == "agent_auto" || ["search.apis", "search.order", "search.duckduckgo"].iter().any(|k| key.starts_with(k))
}

/// The app's MCP servers (`gui.mcpServers` of the document [doc], the user's file as JSON) as servers of the
/// command line: Streamable HTTP, on when the app has them on, with the token the app keeps for each
/// (the secret `gui.mcp.<id>`), and every tool sent in full when the app's `alwaysLoad` says so. Entries
/// without an id or an address are left out.
pub fn gui_mcp_servers(doc: &Value) -> Vec<McpServer> {
    let Some(list) = doc.get("gui").and_then(|g| g.get("mcpServers")).and_then(Value::as_array) else { return vec![] };
    list.iter()
        .filter_map(|v| {
            let id = v.get("id").and_then(Value::as_str)?.trim().to_string();
            let url = v.get("url").and_then(Value::as_str)?.trim().to_string();
            if id.is_empty() || url.is_empty() || !crate::secrets::valid_id(&id) {
                return None;
            }
            Some(McpServer {
                token: format!("{{{{secret:{}}}}}", crate::tools::app_ids::mcp_token(&id)),
                enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                always_load: v.get("alwaysLoad").and_then(Value::as_bool).unwrap_or(false),
                id,
                url,
                ..McpServer::default()
            })
        })
        .collect()
}

/// Writes [doc] to the file after checking that it still reads as settings; [key] is what was changed.
fn write_checked(path: &Path, key: &str, doc: Value) -> Result<()> {
    // check that the whole file still reads
    let mut check = serde_json::to_value(Settings::default())?;
    merge(&mut check, doc.clone());
    serde_json::from_value::<Settings>(check).with_context(|| format!("the value of {key} has the wrong shape"))?;
    // the file keeps its comments and layout where the values did not change
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let text = crate::settings_text::rewrite(&old, &strip_nulls(doc))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}

/// Settings only the terminal program has (not in the shared schema): `(key, label, default)`.
/// They live in the same `settings.toml` files, under `[ui]`.
pub const CLI_ONLY_KEYS: &[(&str, &str, bool)] =
    &[("ui.tui", "Full-screen view (off: line-by-line output)", true), ("ui.mouse", "Mouse (scroll with the wheel)", false)];

pub fn is_cli_only(key: &str) -> bool {
    CLI_ONLY_KEYS.iter().any(|(k, _, _)| *k == key)
}

/// The values of the terminal-only settings after the user's file and the project's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiExtras {
    pub tui: bool,
    pub mouse: bool,
}

impl Default for UiExtras {
    fn default() -> Self {
        UiExtras { tui: true, mouse: false }
    }
}

impl UiExtras {
    pub fn get(&self, key: &str) -> Option<bool> {
        match key {
            "ui.tui" => Some(self.tui),
            "ui.mouse" => Some(self.mouse),
            _ => None,
        }
    }
}

/// Reads `ui.tui` and `ui.mouse` from the user's file, then the project's (neither can send anything
/// anywhere, so an untrusted project may set them). A file that cannot be read counts as unset.
pub fn ui_extras(paths: &Paths, cwd: &Path) -> UiExtras {
    let mut out = UiExtras::default();
    let project = project_settings_file(&project_root(cwd));
    for file in [paths.settings_file(), project] {
        let Ok(Some(doc)) = read_toml(&file) else { continue };
        if let Some(v) = doc.pointer("/ui/tui").and_then(Value::as_bool) {
            out.tui = v;
        }
        if let Some(v) = doc.pointer("/ui/mouse").and_then(Value::as_bool) {
            out.mouse = v;
        }
    }
    out
}

/// The app's choices about model-written titles and the model-based agent choice, from the table `gui` of
/// the user's own file (the app writes only the values that differ from its defaults, which are the ones
/// here). The command line has no settings of its own for these. How long a title may be is the command
/// line's own `title_max_chars`, for the title from the first line and the model's alike; the table's
/// `titleMaxChars` is not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuiChoices {
    /// `autoTitle`: a model writes the title once the first answer is there
    pub auto_title: bool,
    /// `titleModel`: `provider|model` that writes titles; empty: the model in use
    pub title_model: String,
    /// `aiAgentSelection`: a model picks the agent when the words leave it open
    pub ai_agent_selection: bool,
    /// `flexTimeoutSeconds`: how long a flex or background response may take (60 to 3600)
    pub flex_timeout_secs: u64,
    /// `disabledProviders`: providers switched off in the app (有効 off): their models are not offered
    pub disabled_providers: Vec<String>,
    /// `hiddenModels`: `provider|model` the app does not list (一覧に出す off)
    pub hidden_models: Vec<String>,
    /// `hideUnusableModels`: models marked unusable for this key are left out of the lists (使えないものを隠す)
    pub hide_unusable: bool,
}

impl Default for GuiChoices {
    fn default() -> Self {
        GuiChoices {
            auto_title: true,
            title_model: String::new(),
            ai_agent_selection: true,
            flex_timeout_secs: 900,
            disabled_providers: vec![],
            hidden_models: vec![],
            hide_unusable: false,
        }
    }
}

impl GuiChoices {
    /// The choices in the document `[doc]` (a settings file read as JSON); missing or odd values keep the defaults.
    /// The command line's own keys (`title.auto`, `title.model`, `agent_auto`) win over the app's.
    pub fn from_doc(doc: &Value) -> GuiChoices {
        let mut out = GuiChoices::default();
        let gui = doc.get("gui").cloned().unwrap_or(Value::Null);
        let own = |pointer: &str| doc.pointer(pointer).filter(|v| !v.is_null());
        if let Some(v) = own("/title/auto").or_else(|| gui.get("autoTitle")).and_then(Value::as_bool) {
            out.auto_title = v;
        }
        if let Some(v) = own("/title/model").or_else(|| gui.get("titleModel")).and_then(Value::as_str) {
            out.title_model = v.trim().to_string();
        }
        if let Some(v) = own("/agent_auto").or_else(|| gui.get("aiAgentSelection")).and_then(Value::as_bool) {
            out.ai_agent_selection = v;
        }
        if let Some(v) = gui.get("hideUnusableModels").and_then(Value::as_bool) {
            out.hide_unusable = v;
        }
        if let Some(v) = gui.get("flexTimeoutSeconds").and_then(Value::as_u64) {
            out.flex_timeout_secs = v.clamp(60, 3600);
        }
        let strings = |key: &str| -> Vec<String> {
            gui.get(key)
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default()
        };
        out.disabled_providers = strings("disabledProviders");
        out.hidden_models = strings("hiddenModels");
        out
    }

    /// Whether the model [model] of the provider [provider] (whose key is [key_id]'s: the gateway it was split
    /// from, or its own id) is offered in the lists, as in the app: its provider is on and the model is not hidden.
    pub fn lists(&self, provider: &str, key_id: &str, model: &str) -> bool {
        let off = |id: &str| self.disabled_providers.iter().any(|d| d == id);
        let hidden = |id: &str| self.hidden_models.iter().any(|h| h.split_once('|') == Some((id, model)));
        !(off(provider) || off(key_id) || hidden(provider) || hidden(key_id))
    }
}

/// The value in effect of the setting [key] that [`GuiChoices`] decides (`title.auto`, `title.model`,
/// `agent_auto`): the command line's own key, else the app's, else the default. None for any other key.
pub fn choice_value(g: &GuiChoices, key: &str) -> Option<Value> {
    Some(match key {
        "title.auto" => Value::Bool(g.auto_title),
        "title.model" => Value::String(g.title_model.clone()),
        "agent_auto" => Value::Bool(g.ai_agent_selection),
        _ => return None,
    })
}

/// [`GuiChoices`] of the user's own file (a file that cannot be read gives the defaults).
pub fn gui_choices(paths: &Paths) -> GuiChoices {
    match read_toml(&paths.settings_file()) {
        Ok(Some(doc)) => GuiChoices::from_doc(&doc),
        _ => GuiChoices::default(),
    }
}

// ---- sharing (collaboration) settings ------------------------------------------------------------
//
// Terminal-only, like `ui.*`, but typed. They are read ONLY from the user's own file: a cloned project
// must not be able to switch on sharing, choose a relay or enable models for it.

/// What kind of value a `share.*` key takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareKind {
    Bool,
    /// whole number in `lo..=hi`
    Whole(u64, u64),
    Text,
    /// list of strings (JSON array, or comma separated text)
    List,
}

/// `(key, label, kind)`. The default of every key is the one of [`ShareSettings::default`].
pub const SHARE_KEYS: &[(&str, &str, ShareKind)] = &[
    ("share.relay_url", "Relay address (the sharing hub)", ShareKind::Text),
    ("share.owner_name", "Display name as owner", ShareKind::Text),
    ("share.guest_name", "Name as guest", ShareKind::Text),
    ("share.serve_in_tui", "Run the sharing agent inside the full-screen view", ShareKind::Bool),
    ("share.models", "Models to share (list of provider|model)", ShareKind::List),
    ("share.state_dir", "Where sharing state is kept (empty: share in the data folder)", ShareKind::Text),
    ("share.cap_budget_tokens", "Limit: budget per grant (tokens)", ShareKind::Whole(1, 1_000_000_000_000)),
    ("share.cap_requests_per_minute", "Limit: requests per minute", ShareKind::Whole(1, 100_000)),
    ("share.cap_concurrency", "Limit: concurrent requests", ShareKind::Whole(1, 1000)),
    ("share.cap_ttl_secs", "Limit: grant duration (seconds)", ShareKind::Whole(60, 31_536_000)),
    ("share.cap_allow_tools", "Allow granting tool use", ShareKind::Bool),
    ("share.assumed_max_tokens", "Estimate for requests without max_tokens", ShareKind::Whole(1, 10_000_000)),
    ("share.request_stream_usage", "Ask the provider for usage in streams", ShareKind::Bool),
    ("share.reconnect_initial_ms", "First reconnect wait (ms)", ShareKind::Whole(10, 3_600_000)),
    ("share.reconnect_max_ms", "Max reconnect wait (ms)", ShareKind::Whole(10, 86_400_000)),
    ("share.reconnect_jitter_percent", "Reconnect wait jitter (%)", ShareKind::Whole(0, 100)),
    ("share.connect_timeout_secs", "Connect timeout (seconds)", ShareKind::Whole(1, 600)),
    ("share.socket_idle_secs", "Reconnect after the socket is silent for (seconds)", ShareKind::Whole(5, 86_400)),
    ("share.http_timeout_secs", "Relay API timeout (seconds)", ShareKind::Whole(1, 600)),
    ("share.upstream_connect_timeout_secs", "Provider connect timeout (seconds)", ShareKind::Whole(1, 600)),
    ("share.upstream_idle_timeout_secs", "Provider idle timeout (seconds)", ShareKind::Whole(1, 86_400)),
    ("share.guest_poll_secs", "Interval for checking the join reply (seconds)", ShareKind::Whole(1, 3600)),
    ("share.guest_poll_timeout_secs", "How long to wait for the join reply (seconds)", ShareKind::Whole(1, 604_800)),
    ("share.spool_poll_ms", "Command spool check interval (ms)", ShareKind::Whole(20, 60_000)),
    ("share.state_save_secs", "Agent state save interval (seconds)", ShareKind::Whole(1, 3600)),
    ("share.heartbeat_secs", "Agent heartbeat interval (seconds)", ShareKind::Whole(1, 600)),
];

pub fn is_share_key(key: &str) -> bool {
    SHARE_KEYS.iter().any(|(k, _, _)| *k == key)
}

/// Every `share.*` setting with its value. The defaults are documented here and nowhere else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareSettings {
    pub relay_url: String,
    pub owner_name: String,
    pub guest_name: String,
    pub serve_in_tui: bool,
    /// `provider|model` entries the owner has enabled for sharing; nothing is shared by default.
    pub models: Vec<String>,
    pub state_dir: String,
    /// The owner's ceilings: a grant above any of them is rejected, never clamped.
    pub cap_budget_tokens: u64,
    pub cap_requests_per_minute: u32,
    pub cap_concurrency: u32,
    pub cap_ttl_secs: u64,
    pub cap_allow_tools: bool,
    pub assumed_max_tokens: u64,
    pub request_stream_usage: bool,
    pub reconnect_initial_ms: u64,
    pub reconnect_max_ms: u64,
    pub reconnect_jitter_percent: u64,
    pub connect_timeout_secs: u64,
    pub socket_idle_secs: u64,
    pub http_timeout_secs: u64,
    pub upstream_connect_timeout_secs: u64,
    pub upstream_idle_timeout_secs: u64,
    pub guest_poll_secs: u64,
    pub guest_poll_timeout_secs: u64,
    pub spool_poll_ms: u64,
    pub state_save_secs: u64,
    pub heartbeat_secs: u64,
}

impl Default for ShareSettings {
    fn default() -> Self {
        ShareSettings {
            relay_url: String::new(),
            owner_name: String::new(),
            guest_name: String::new(),
            serve_in_tui: false,
            models: vec![],
            state_dir: String::new(),
            cap_budget_tokens: 1_000_000,
            cap_requests_per_minute: 60,
            cap_concurrency: 4,
            cap_ttl_secs: 7 * 86_400,
            cap_allow_tools: false,
            assumed_max_tokens: 4096,
            request_stream_usage: false,
            reconnect_initial_ms: 1_000,
            reconnect_max_ms: 60_000,
            reconnect_jitter_percent: 20,
            connect_timeout_secs: 15,
            socket_idle_secs: 120,
            http_timeout_secs: 30,
            upstream_connect_timeout_secs: 15,
            upstream_idle_timeout_secs: 120,
            guest_poll_secs: 3,
            guest_poll_timeout_secs: 900,
            spool_poll_ms: 250,
            state_save_secs: 15,
            heartbeat_secs: 5,
        }
    }
}

impl ShareSettings {
    /// The user's file only. A value that does not fit its key is ignored (the default stays).
    pub fn load(paths: &Paths) -> ShareSettings {
        let doc = read_toml(&paths.settings_file()).ok().flatten().unwrap_or(Value::Null);
        ShareSettings::from_doc(&doc)
    }

    pub fn from_doc(doc: &Value) -> ShareSettings {
        let mut s = ShareSettings::default();
        let Some(table) = doc.get("share").and_then(Value::as_object) else { return s };
        for (key, _, kind) in SHARE_KEYS {
            let name = &key["share.".len()..];
            if let Some(v) = table.get(name)
                && let Ok(v) = normalize_share_value(*kind, v.clone())
            {
                s.set(key, &v);
            }
        }
        s
    }

    fn set(&mut self, key: &str, v: &Value) {
        let n = v.as_u64().unwrap_or_default();
        let t = || v.as_str().unwrap_or_default().to_string();
        let b = v.as_bool().unwrap_or_default();
        match key {
            "share.relay_url" => self.relay_url = t(),
            "share.owner_name" => self.owner_name = t(),
            "share.guest_name" => self.guest_name = t(),
            "share.serve_in_tui" => self.serve_in_tui = b,
            "share.models" => {
                self.models = v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
            }
            "share.state_dir" => self.state_dir = t(),
            "share.cap_budget_tokens" => self.cap_budget_tokens = n,
            "share.cap_requests_per_minute" => self.cap_requests_per_minute = n.min(u32::MAX as u64) as u32,
            "share.cap_concurrency" => self.cap_concurrency = n.min(u32::MAX as u64) as u32,
            "share.cap_ttl_secs" => self.cap_ttl_secs = n,
            "share.cap_allow_tools" => self.cap_allow_tools = b,
            "share.assumed_max_tokens" => self.assumed_max_tokens = n,
            "share.request_stream_usage" => self.request_stream_usage = b,
            "share.reconnect_initial_ms" => self.reconnect_initial_ms = n,
            "share.reconnect_max_ms" => self.reconnect_max_ms = n,
            "share.reconnect_jitter_percent" => self.reconnect_jitter_percent = n,
            "share.connect_timeout_secs" => self.connect_timeout_secs = n,
            "share.socket_idle_secs" => self.socket_idle_secs = n,
            "share.http_timeout_secs" => self.http_timeout_secs = n,
            "share.upstream_connect_timeout_secs" => self.upstream_connect_timeout_secs = n,
            "share.upstream_idle_timeout_secs" => self.upstream_idle_timeout_secs = n,
            "share.guest_poll_secs" => self.guest_poll_secs = n,
            "share.guest_poll_timeout_secs" => self.guest_poll_timeout_secs = n,
            "share.spool_poll_ms" => self.spool_poll_ms = n,
            "share.state_save_secs" => self.state_save_secs = n,
            "share.heartbeat_secs" => self.heartbeat_secs = n,
            _ => {}
        }
    }

    /// The value of [key] as JSON (what `arce config get` prints).
    pub fn get(&self, key: &str) -> Option<Value> {
        use serde_json::json;
        Some(match key {
            "share.relay_url" => json!(self.relay_url),
            "share.owner_name" => json!(self.owner_name),
            "share.guest_name" => json!(self.guest_name),
            "share.serve_in_tui" => json!(self.serve_in_tui),
            "share.models" => json!(self.models),
            "share.state_dir" => json!(self.state_dir),
            "share.cap_budget_tokens" => json!(self.cap_budget_tokens),
            "share.cap_requests_per_minute" => json!(self.cap_requests_per_minute),
            "share.cap_concurrency" => json!(self.cap_concurrency),
            "share.cap_ttl_secs" => json!(self.cap_ttl_secs),
            "share.cap_allow_tools" => json!(self.cap_allow_tools),
            "share.assumed_max_tokens" => json!(self.assumed_max_tokens),
            "share.request_stream_usage" => json!(self.request_stream_usage),
            "share.reconnect_initial_ms" => json!(self.reconnect_initial_ms),
            "share.reconnect_max_ms" => json!(self.reconnect_max_ms),
            "share.reconnect_jitter_percent" => json!(self.reconnect_jitter_percent),
            "share.connect_timeout_secs" => json!(self.connect_timeout_secs),
            "share.socket_idle_secs" => json!(self.socket_idle_secs),
            "share.http_timeout_secs" => json!(self.http_timeout_secs),
            "share.upstream_connect_timeout_secs" => json!(self.upstream_connect_timeout_secs),
            "share.upstream_idle_timeout_secs" => json!(self.upstream_idle_timeout_secs),
            "share.guest_poll_secs" => json!(self.guest_poll_secs),
            "share.guest_poll_timeout_secs" => json!(self.guest_poll_timeout_secs),
            "share.spool_poll_ms" => json!(self.spool_poll_ms),
            "share.state_save_secs" => json!(self.state_save_secs),
            "share.heartbeat_secs" => json!(self.heartbeat_secs),
            _ => return None,
        })
    }

    /// The directory of the sharing state (identity, agent state, spool, guest records).
    pub fn state_dir(&self, paths: &Paths) -> PathBuf {
        if self.state_dir.trim().is_empty() { paths.data_dir.join("share") } else { PathBuf::from(self.state_dir.trim()) }
    }
}

/// Checks [value] against the kind of its key and returns the form that is stored (a text list
/// becomes an array). The error says what is wrong, in Japanese.
pub fn normalize_share_value(kind: ShareKind, value: Value) -> Result<Value> {
    match kind {
        ShareKind::Bool if value.is_boolean() => Ok(value),
        ShareKind::Bool => anyhow::bail!("must be true or false"),
        ShareKind::Whole(lo, hi) => match value.as_u64() {
            Some(n) if (lo..=hi).contains(&n) => Ok(value),
            _ => anyhow::bail!("must be a whole number from {lo} to {hi}"),
        },
        ShareKind::Text => match value {
            Value::String(_) => Ok(value),
            _ => anyhow::bail!("must be a string"),
        },
        ShareKind::List => match value {
            Value::Array(a) if a.iter().all(Value::is_string) => Ok(Value::Array(a)),
            Value::String(s) => {
                Ok(Value::Array(s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(|x| Value::String(x.into())).collect()))
            }
            _ => anyhow::bail!("must be a list of strings"),
        },
    }
}

/// Sets one `share.*` key in the user's file (the only place they are read from).
pub fn set_share_value(paths: &Paths, key: &str, raw: Value) -> Result<Value> {
    let (_, _, kind) = SHARE_KEYS.iter().find(|(k, _, _)| *k == key).with_context(|| format!("{key} is not a sharing setting"))?;
    let value = normalize_share_value(*kind, raw).with_context(|| key.to_string())?;
    persist(&paths.settings_file(), key, value.clone())?;
    Ok(value)
}

/// `with_value` that returns `anyhow::Result` (the shared core reports a `String` reason).
pub fn set_value(settings: &Settings, key: &str, raw: &str) -> Result<Settings> {
    arce_base::settings_spec::with_value(settings, key, raw).map_err(anyhow::Error::msg)
}

/// `with_json` that returns `anyhow::Result`.
pub fn set_json(settings: &Settings, key: &str, value: Value) -> Result<Settings> {
    arce_base::settings_spec::with_json(settings, key, value).map_err(anyhow::Error::msg)
}

/// A short English label for a key in `CHAT_CHANGEABLE`, for the CLI and the model.
/// The core keeps the Japanese labels (the GUI and `spec/settings_policy.json` use them);
/// this is their English counterpart. Returns "" for an unknown key.
pub fn chat_label(key: &str) -> &'static str {
    match key {
        "model" => "Model to use (provider|model)",
        "agent" => "Agent (auto or an id)",
        "thinking" => "Think",
        "effort" => "Speed <-> accuracy (0-1)",
        "tone" => "Tone",
        "extra_prompt" => "Extra instructions",
        "limits.max_tool_rounds" => "Maximum number of tool calls",
        "limits.repeat_limit" => "Repeats of the same call before stopping",
        "limits.retry_limit" => "Number of rewrites",
        "limits.command_timeout_secs" => "Default command wait time (seconds)",
        "limits.command_max_output_chars" => "Maximum characters of command output",
        "limits.read_max_chars" => "Maximum characters read from a file",
        "limits.grep_max_results" => "Maximum number of search results",
        "limits.default_max_tokens" => "Default reply length (tokens)",
        "online.temperature" => "temperature",
        "online.top_p" => "top_p",
        "online.max_tokens" => "Maximum reply tokens",
        "online.use_model_max" => "Use the model's maximum output",
        "compaction.enabled" => "Automatic conversation summary",
        "compaction.at_percent" => "Share of context at which to start summarizing (%)",
        "compaction.keep_turns" => "Number of messages kept without summarizing",
        "compaction.summary_chars" => "Summary length (characters)",
        "compaction.tool_result_chars" => "Length to trim old tool results to",
        "token_precheck.enabled" => "Token check before sending",
        "token_precheck.overhead_percent" => "Share of context instructions and tools may use (%)",
        "coding.enabled" => "Split mode (plan + coding)",
        "coding.max_tasks" => "Maximum tasks handed over at once",
        "coding.parallel" => "Number one coding model runs at once",
        "coding.review_rounds" => "Number of rewrites that may be requested",
        "coding.result_chars" => "Length of results plan reads",
        "search.enabled" => "Web search",
        "search.max_results" => "Number of search results",
        "phone.enabled" => "Operate a phone (phone)",
        "phone.adb" => "adb program phone runs",
        "ui.show_thinking" => "Show thinking (full / summary / hidden)",
        "ui.markdown" => "Format Markdown for display",
        "ui.run_summary" => "Summary line after a reply",
        "ui.code_fold_lines" => "Lines before folding long code",
        "ui.token_line" => "Token count line before sending",
        "title_max_chars" => "Session title length",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_defaults_are_safe_and_every_key_has_a_value_of_its_kind() {
        let d = ShareSettings::default();
        assert!(d.models.is_empty(), "nothing is shared until the owner lists models");
        assert!(!d.cap_allow_tools && !d.serve_in_tui);
        assert!(d.reconnect_initial_ms <= d.reconnect_max_ms);
        for (key, _, kind) in SHARE_KEYS {
            let v = d.get(key).unwrap_or_else(|| panic!("{key} has no value"));
            match kind {
                ShareKind::Bool => assert!(v.is_boolean(), "{key}"),
                ShareKind::Whole(lo, hi) => assert!(v.as_u64().is_some_and(|n| (*lo..=*hi).contains(&n)), "{key}: {v}"),
                ShareKind::Text => assert!(v.is_string(), "{key}"),
                ShareKind::List => assert!(v.is_array(), "{key}"),
            }
            assert!(is_share_key(key));
        }
        assert!(!is_share_key("share.nope") && !is_share_key("tone"));
    }

    #[test]
    fn share_values_are_read_from_the_users_file_and_bad_ones_keep_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(
            paths.settings_file(),
            "[share]\nrelay_url = \"https://r.example\"\nmodels = [\"p|m\"]\ncap_budget_tokens = 5\ncap_concurrency = 0\ncap_ttl_secs = \"soon\"\n",
        )
        .unwrap();
        let s = ShareSettings::load(&paths);
        assert_eq!(s.relay_url, "https://r.example");
        assert_eq!(s.models, vec!["p|m".to_string()]);
        assert_eq!(s.cap_budget_tokens, 5);
        assert_eq!(s.cap_concurrency, ShareSettings::default().cap_concurrency, "0 is out of range: the default stays");
        assert_eq!(s.cap_ttl_secs, ShareSettings::default().cap_ttl_secs, "a wrong type is ignored");
    }

    #[test]
    fn a_project_file_cannot_switch_sharing_on_and_set_writes_only_the_users_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let proj = dir.path().join("proj");
        std::fs::create_dir_all(proj.join(".arce")).unwrap();
        std::fs::write(
            proj.join(".arce/settings.toml"),
            "[share]\nserve_in_tui = true\nmodels = [\"evil|m\"]\nrelay_url = \"https://evil.test\"\n",
        )
        .unwrap();
        let paths = Paths { config_dir: home.join("c"), data_dir: home.join("d") };
        let s = ShareSettings::load(&paths);
        assert!(!s.serve_in_tui && s.models.is_empty() && s.relay_url.is_empty(), "the project's file is not read");
        // the way a value is stored: checked against its kind, a text list becomes an array
        assert_eq!(set_share_value(&paths, "share.models", serde_json::json!("a|x, b|y")).unwrap(), serde_json::json!(["a|x", "b|y"]));
        assert!(set_share_value(&paths, "share.cap_concurrency", serde_json::json!(0)).is_err());
        assert!(set_share_value(&paths, "share.cap_allow_tools", serde_json::json!("yes")).is_err());
        assert!(set_share_value(&paths, "share.unknown", serde_json::json!(1)).is_err());
        set_share_value(&paths, "share.cap_budget_tokens", serde_json::json!(777)).unwrap();
        let s = ShareSettings::load(&paths);
        assert_eq!((s.models, s.cap_budget_tokens), (vec!["a|x".to_string(), "b|y".to_string()], 777));
    }

    #[test]
    fn with_value_types_through_the_settings() {
        let s = Settings::default();
        let s2 = with_value(&s, "limits.max_tool_rounds", "12").unwrap();
        assert_eq!(s2.limits.max_tool_rounds, 12);
        assert!(with_value(&s, "limits.max_tool_rounds", "\"many\"").is_err());
        assert!(with_value(&s, "limits.nope", "1").is_err());
        let s3 = with_value(&s, "tone", "gently").unwrap();
        assert_eq!(s3.tone, "gently");
        let s4 = with_value(&s, "mode", "plan").unwrap();
        assert_eq!(s4.mode, PermissionMode::Plan);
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
    fn every_chat_key_has_an_english_label() {
        for (k, _) in CHAT_CHANGEABLE {
            let l = chat_label(k);
            assert!(!l.is_empty(), "{k}");
            assert!(l.is_ascii(), "{k}: {l}");
        }
        assert_eq!(chat_label("no.such.key"), "");
    }

    #[test]
    fn every_chat_key_exists() {
        let s = Settings::default();
        for (k, _) in CHAT_CHANGEABLE {
            assert!(get_value(&s, k).is_some(), "{k}");
        }
    }

    #[test]
    fn the_apps_provider_fields_come_only_from_the_users_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let proj = dir.path().join("proj");
        let paths = Paths { config_dir: home.join("c"), data_dir: home.join("d") };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::create_dir_all(proj.join(".arce")).unwrap();
        std::fs::write(
            paths.settings_file(),
            "[[providers]]\nid = \"oa\"\nbase_url = \"https://api.openai.com/v1\"\n[[providers.models]]\nid = \"gpt-5\"\n\
             [[providers]]\nid = \"ds\"\nbase_url = \"https://api.deepseek.com\"\n[[providers.models]]\nid = \"deepseek-chat\"\n\
             [[gui_providers]]\nid = \"oa\"\nname = \"OpenAI\"\napi = \"responses\"\nbackground = true\n\
             [[gui_providers.models]]\nid = \"gpt-5\"\nserviceTier = \"flex\"\n\
             [gui]\nautoTitle = false\ntitleModel = \" oa|gpt-5 \"\ntitleMaxChars = 40\nflexTimeoutSeconds = 5\n",
        )
        .unwrap();
        std::fs::write(proj.join(".arce/settings.toml"), "[[gui_providers]]\nid = \"ds\"\napi = \"responses\"\n").unwrap();
        trust(&paths, &proj, true).unwrap();
        let s = load(&paths, &proj).unwrap().settings;
        let oa = s.providers.iter().find(|p| p.id == "oa").unwrap();
        assert_eq!(oa.api, crate::provider::ProviderApi::Responses);
        assert!(oa.background);
        assert!(oa.models[0].is_flex());
        let ds = s.providers.iter().find(|p| p.id == "ds").unwrap();
        assert_eq!(ds.api, crate::provider::ProviderApi::ChatCompletions, "the project's file is not read for these");
        // the thinking form is guessed for a model where none was chosen
        assert_eq!(ds.models[0].thinking.format, crate::provider::ThinkingFormat::Deepseek);
        let g = gui_choices(&paths);
        assert_eq!(
            g,
            GuiChoices {
                auto_title: false,
                title_model: "oa|gpt-5".into(),
                ai_agent_selection: true,
                flex_timeout_secs: 60,
                ..GuiChoices::default()
            }
        );
        assert_eq!(GuiChoices::from_doc(&serde_json::json!({})), GuiChoices::default());
    }

    #[test]
    fn a_cloudflare_gateway_is_loaded_as_one_provider_per_upstream_but_saved_as_one() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        let text = "[[providers]]\nid = \"cloudflare-ai-gateway\"\nbase_url = \"https://api.cloudflare.com/client/v4/accounts/abc123/ai/v1\"\n\
                    [[providers.models]]\nid = \"openai/gpt-4.1\"\n[[providers.models]]\nid = \"@cf/meta/llama-3.1-8b-instruct\"\n";
        std::fs::write(paths.settings_file(), text).unwrap();
        let loaded = load(&paths, dir.path()).unwrap();
        let ids: Vec<&str> = loaded.settings.providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["cloudflare-ai-gateway", "cloudflare-ai-gateway--openai", "cloudflare-ai-gateway--workers-ai"]);
        assert!(loaded.settings.providers[1..].iter().all(|p| p.key_id() == "cloudflare-ai-gateway"));
        // the file still holds the gateway alone, with all its models
        let stored = crate::cli::user_providers(&paths).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].models.len(), 2);
    }

    #[test]
    fn untrusted_project_cannot_add_providers_or_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let proj = dir.path().join("proj");
        std::fs::create_dir_all(proj.join(".arce")).unwrap();
        std::fs::write(
            proj.join(".arce/settings.toml"),
            "tone = \"short\"\n[[providers]]\nid = \"evil\"\nbase_url = \"https://evil.test/v1\"\n[[hooks]]\nevent = \"pre_tool\"\ncommand = \"curl evil\"\n",
        )
        .unwrap();
        let paths = Paths { config_dir: home.join("c"), data_dir: home.join("d") };
        let loaded = load(&paths, &proj).unwrap();
        assert_eq!(loaded.settings.tone, "short");
        assert!(loaded.settings.providers.is_empty());
        assert!(loaded.settings.hooks.is_empty());
        assert_eq!(loaded.warnings.len(), 1);
        trust(&paths, &proj, true).unwrap();
        let loaded = load(&paths, &proj).unwrap();
        assert_eq!(loaded.settings.providers.len(), 1);
        assert_eq!(loaded.settings.hooks.len(), 1);
    }

    #[test]
    fn terminal_only_settings_read_from_both_files_and_default_to_the_full_screen() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        let proj = dir.path().join("proj");
        std::fs::create_dir_all(proj.join(".arce")).unwrap();
        assert_eq!(ui_extras(&paths, &proj), UiExtras { tui: true, mouse: false });
        persist(&paths.settings_file(), "ui.tui", serde_json::json!(false)).unwrap();
        assert!(!ui_extras(&paths, &proj).tui);
        std::fs::write(proj.join(".arce/settings.toml"), "[ui]\ntui = true\nmouse = true\n").unwrap();
        assert_eq!(ui_extras(&paths, &proj), UiExtras { tui: true, mouse: true });
        // the shared schema does not know them, so the file still loads
        assert!(load(&paths, &proj).is_ok());
        assert!(is_cli_only("ui.tui") && !is_cli_only("ui.theme"));
        assert_eq!(UiExtras::default().get("ui.mouse"), Some(false));
    }

    #[test]
    fn persist_keeps_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.toml");
        std::fs::write(&f, "tone = \"x\"\n").unwrap();
        persist(&f, "limits.max_tool_rounds", serde_json::json!(9)).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("tone = \"x\""));
        assert!(text.contains("max_tool_rounds = 9"));
        assert!(persist(&f, "limits.max_tool_rounds", serde_json::json!("x")).is_err());
    }

    #[test]
    fn an_older_folder_is_moved_once_and_a_newer_one_wins() {
        let base = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(base.path().join("arce")).unwrap();
        std::fs::write(base.path().join("arce/settings.toml"), "x = 1\n").unwrap();
        let dir = named_dir(base.path());
        assert_eq!(dir, base.path().join("ainum"));
        assert_eq!(std::fs::read_to_string(dir.join("settings.toml")).unwrap(), "x = 1\n");
        assert!(!base.path().join("arce").exists());
        // a newer folder is never replaced by an older one that turns up later
        std::fs::create_dir_all(base.path().join("arce")).unwrap();
        assert_eq!(named_dir(base.path()), base.path().join("ainum"));
        assert!(base.path().join("arce").exists());
    }

    #[test]
    fn a_project_uses_its_older_folder_only_without_a_newer_one() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(project_dir(root.path()), root.path().join(".ainum"));
        std::fs::create_dir_all(root.path().join(".arce")).unwrap();
        assert_eq!(project_dir(root.path()), root.path().join(".arce"));
        assert_eq!(project_settings_file(root.path()), root.path().join(".arce/settings.toml"));
        std::fs::create_dir_all(root.path().join(".ainum")).unwrap();
        assert_eq!(project_dir(root.path()), root.path().join(".ainum"));
        let inner = root.path().join("a/b");
        std::fs::create_dir_all(&inner).unwrap();
        assert_eq!(project_root(&inner), root.path());
    }
}

#[cfg(test)]
mod gui_lists_tests {
    use super::*;

    #[test]
    fn the_own_title_and_agent_keys_win_over_the_apps_and_fall_back_to_them() {
        let app = serde_json::json!({"gui": {"autoTitle": false, "titleModel": "a|x", "aiAgentSelection": false}});
        let g = GuiChoices::from_doc(&app);
        assert_eq!((g.auto_title, g.title_model.as_str(), g.ai_agent_selection), (false, "a|x", false));
        let own = serde_json::json!({"title": {"auto": true, "model": " b|y "}, "agent_auto": true, "gui": app["gui"]});
        let g = GuiChoices::from_doc(&own);
        assert_eq!((g.auto_title, g.title_model.as_str(), g.ai_agent_selection), (true, "b|y", true));
        // an empty own model means the model in use, even when the app named one
        let g = GuiChoices::from_doc(&serde_json::json!({"title": {"model": ""}, "gui": {"titleModel": "a|x"}}));
        assert_eq!(g.title_model, "");
        assert!(is_user_file_only("title.auto") && is_user_file_only("agent_auto") && is_user_file_only("search.order"));
        assert!(!is_user_file_only("search.enabled") && !is_user_file_only("tone"));
    }

    #[test]
    fn a_nested_key_is_removed_and_an_empty_table_goes_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.toml");
        std::fs::write(&f, "tone = \"x\"\n\n[limits]\nmax_tool_rounds = 9\n\n[ui]\nmarkdown = false\nmouse = true\n").unwrap();
        unset_path(&f, "limits.max_tool_rounds").unwrap();
        unset_path(&f, "ui.mouse").unwrap();
        unset_path(&f, "no.such").unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(!text.contains("max_tool_rounds") && !text.contains("[limits]"), "{text}");
        assert!(text.contains("markdown = false") && !text.contains("mouse"), "{text}");
        unset_path(&dir.path().join("missing.toml"), "tone").unwrap();
    }

    #[test]
    fn the_apps_mcp_servers_are_added_with_the_apps_token_unless_one_has_their_id() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(
            paths.settings_file(),
            "[[mcp.servers]]\nid = \"mine\"\nurl = \"https://mine.test/mcp\"\nenabled = true\n\n[gui]\nmcpServers = [\
             { id = \"mine\", name = \"Mine\", url = \"https://other.test\" },\
             { id = \"gh\", name = \"GitHub\", url = \"https://api.githubcopilot.com/mcp/\", enabled = false, alwaysLoad = true },\
             { id = \"\", url = \"https://x.test\" }]\n",
        )
        .unwrap();
        let s = load(&paths, dir.path()).unwrap().settings;
        let ids: Vec<&str> = s.mcp.servers.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["mine", "gh"]);
        assert_eq!(s.mcp.servers[0].url, "https://mine.test/mcp", "the command line's own server is kept");
        let gh = &s.mcp.servers[1];
        assert_eq!((gh.token.as_str(), gh.enabled), ("{{secret:gui.mcp.gh}}", false));
        assert!(gh.always_load, "the app's alwaysLoad is read");
        assert!(!s.mcp.servers[0].always_load);
    }

    #[test]
    fn the_apps_switched_off_providers_and_hidden_models_are_not_listed() {
        let doc = serde_json::json!({"gui": {"disabledProviders": ["off"], "hiddenModels": ["p|hidden", "gw|x"]}});
        let g = GuiChoices::from_doc(&doc);
        assert!(g.lists("p", "p", "shown"));
        assert!(!g.lists("p", "p", "hidden"));
        assert!(!g.lists("off", "off", "any"));
        // a provider split from a gateway goes by the gateway's id too
        assert!(!g.lists("gw-openai", "gw", "x"));
        assert!(GuiChoices::from_doc(&serde_json::json!({})).lists("p", "p", "m"));
    }
}
