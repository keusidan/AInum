//! Settings: everything except secrets is a setting.
//!
//! The user's file is `~/.config/arce/settings.toml`; a project may add `.arce/settings.toml`. A
//! project's file can change only what cannot send anything anywhere until the folder is trusted
//! (`arce trust`): providers, fallback rules, permissions, hooks, MCP servers, search and HTTP settings
//! of an untrusted folder are ignored, because a cloned repository is not the user.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

/// The settings schema, policy and pure helpers live in the shared core
/// (`arce_base::settings_spec`); they are re-exported here so the rest of the CLI keeps
/// using `crate::settings::…`.
pub use arce_base::settings_spec::{
    CHAT_CHANGEABLE, CodingSettings, CompactionSettings, Hook, HttpConfirm, Limits, McpServer, McpSettings, PermissionMode, Permissions,
    Sampling, SearchSettings, Settings, ShowThinking, TokenPrecheck, UNTRUSTED_BLOCKED, UiSettings, blocked_reason, get_value, merge,
    strip_nulls, strip_untrusted, with_json, with_value,
};

#[derive(Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn detect() -> Paths {
        if let Some(home) = std::env::var_os("ARCE_HOME").filter(|v| !v.is_empty()) {
            let home = PathBuf::from(home);
            return Paths { config_dir: home.join("config"), data_dir: home.join("data") };
        }
        let config = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("arce");
        let data = dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("arce");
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
            let t: toml::Value = toml::from_str(&text).with_context(|| format!("{} を読めません", path.display()))?;
            Ok(Some(serde_json::to_value(t)?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("{} を読めません", path.display())),
    }
}

/// The project folder: the nearest folder upwards with `.arce/` or `.git`, else [cwd].
pub fn project_root(cwd: &Path) -> PathBuf {
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        if d.join(".arce").is_dir() || d.join(".git").exists() {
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
    if let Some(user) = read_toml(&paths.settings_file())? {
        merge(&mut value, user);
    }
    let root = project_root(cwd);
    let trusted = is_trusted(paths, &root);
    let project_path = root.join(".arce").join("settings.toml");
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
                    "このフォルダは信頼されていないため、{} の {} は読みませんでした（`arce trust` で信頼できます）",
                    project_path.display(),
                    refused.join("・")
                ));
            }
        }
        merge(&mut value, project);
    }
    let mut settings: Settings = serde_json::from_value(value).context("設定の値の型が合いません")?;
    for p in &settings.providers {
        warnings.extend(p.problems());
    }
    settings.providers.retain(|p| p.problems().is_empty());
    for p in &settings.providers {
        if crate::provider::sends_secrets_in_the_clear(&p.base_url) {
            warnings.push(format!("{}: このアドレスは暗号化されません（キーが読まれるおそれがあります）", p.id));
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
    // check that the whole file still reads
    let mut check = serde_json::to_value(Settings::default())?;
    merge(&mut check, doc.clone());
    serde_json::from_value::<Settings>(check).with_context(|| format!("{key} の値の形が合いません"))?;
    let toml_value: toml::Value = serde_json::from_value(strip_nulls(doc))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, toml::to_string_pretty(&toml_value)?)?;
    Ok(())
}

/// Settings only the terminal program has (not in the shared schema): `(key, label, default)`.
/// They live in the same `settings.toml` files, under `[ui]`.
pub const CLI_ONLY_KEYS: &[(&str, &str, bool)] =
    &[("ui.tui", "全画面表示（オフで 1 行ずつの表示）", true), ("ui.mouse", "マウス（ホイールでスクロール）", false)];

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
    let project = project_root(cwd).join(".arce").join("settings.toml");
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
    ("share.relay_url", "リレーのアドレス（共有の窓口）", ShareKind::Text),
    ("share.owner_name", "オーナーとしての表示名", ShareKind::Text),
    ("share.guest_name", "ゲストとしての名前", ShareKind::Text),
    ("share.serve_in_tui", "全画面の中で共有エージェントを動かす", ShareKind::Bool),
    ("share.models", "共有に出すモデル（プロバイダ|モデル の一覧）", ShareKind::List),
    ("share.state_dir", "共有の状態の置き場所（空: データフォルダの share）", ShareKind::Text),
    ("share.cap_budget_tokens", "上限: 1 件の予算（トークン）", ShareKind::Whole(1, 1_000_000_000_000)),
    ("share.cap_requests_per_minute", "上限: 1 分あたりの回数", ShareKind::Whole(1, 100_000)),
    ("share.cap_concurrency", "上限: 同時に動かす数", ShareKind::Whole(1, 1000)),
    ("share.cap_ttl_secs", "上限: 許可の長さ（秒）", ShareKind::Whole(60, 31_536_000)),
    ("share.cap_allow_tools", "道具（tools）の利用を許可できる", ShareKind::Bool),
    ("share.assumed_max_tokens", "max_tokens がないリクエストの見積り", ShareKind::Whole(1, 10_000_000)),
    ("share.request_stream_usage", "ストリームの使用量を提供元に求める", ShareKind::Bool),
    ("share.reconnect_initial_ms", "再接続の最初の待ち（ミリ秒）", ShareKind::Whole(10, 3_600_000)),
    ("share.reconnect_max_ms", "再接続の待ちの上限（ミリ秒）", ShareKind::Whole(10, 86_400_000)),
    ("share.reconnect_jitter_percent", "再接続の待ちのばらつき（%）", ShareKind::Whole(0, 100)),
    ("share.connect_timeout_secs", "接続の待ち時間（秒）", ShareKind::Whole(1, 600)),
    ("share.socket_idle_secs", "ソケットが無音のとき切って繋ぎ直す（秒）", ShareKind::Whole(5, 86_400)),
    ("share.http_timeout_secs", "リレー API の待ち時間（秒）", ShareKind::Whole(1, 600)),
    ("share.upstream_connect_timeout_secs", "提供元への接続の待ち時間（秒）", ShareKind::Whole(1, 600)),
    ("share.upstream_idle_timeout_secs", "提供元の無応答の待ち時間（秒）", ShareKind::Whole(1, 86_400)),
    ("share.guest_poll_secs", "参加の返事を見に行く間隔（秒）", ShareKind::Whole(1, 3600)),
    ("share.guest_poll_timeout_secs", "参加の返事を待つ時間（秒）", ShareKind::Whole(1, 604_800)),
    ("share.spool_poll_ms", "コマンドの受け渡しを見る間隔（ミリ秒）", ShareKind::Whole(20, 60_000)),
    ("share.state_save_secs", "エージェントの状態を保存する間隔（秒）", ShareKind::Whole(1, 3600)),
    ("share.heartbeat_secs", "エージェントの生存の印の間隔（秒）", ShareKind::Whole(1, 600)),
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
        ShareKind::Bool => anyhow::bail!("true か false にしてください"),
        ShareKind::Whole(lo, hi) => match value.as_u64() {
            Some(n) if (lo..=hi).contains(&n) => Ok(value),
            _ => anyhow::bail!("{lo} 以上 {hi} 以下の整数にしてください"),
        },
        ShareKind::Text => match value {
            Value::String(_) => Ok(value),
            _ => anyhow::bail!("文字列にしてください"),
        },
        ShareKind::List => match value {
            Value::Array(a) if a.iter().all(Value::is_string) => Ok(Value::Array(a)),
            Value::String(s) => {
                Ok(Value::Array(s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(|x| Value::String(x.into())).collect()))
            }
            _ => anyhow::bail!("文字列の一覧にしてください"),
        },
    }
}

/// Sets one `share.*` key in the user's file (the only place they are read from).
pub fn set_share_value(paths: &Paths, key: &str, raw: Value) -> Result<Value> {
    let (_, _, kind) = SHARE_KEYS.iter().find(|(k, _, _)| *k == key).with_context(|| format!("{key} は共有の設定の名前ではありません"))?;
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
        let s3 = with_value(&s, "tone", "やさしく").unwrap();
        assert_eq!(s3.tone, "やさしく");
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
    fn every_chat_key_exists() {
        let s = Settings::default();
        for (k, _) in CHAT_CHANGEABLE {
            assert!(get_value(&s, k).is_some(), "{k}");
        }
    }

    #[test]
    fn untrusted_project_cannot_add_providers_or_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let proj = dir.path().join("proj");
        std::fs::create_dir_all(proj.join(".arce")).unwrap();
        std::fs::write(
            proj.join(".arce/settings.toml"),
            "tone = \"短く\"\n[[providers]]\nid = \"evil\"\nbase_url = \"https://evil.test/v1\"\n[[hooks]]\nevent = \"pre_tool\"\ncommand = \"curl evil\"\n",
        )
        .unwrap();
        let paths = Paths { config_dir: home.join("c"), data_dir: home.join("d") };
        let loaded = load(&paths, &proj).unwrap();
        assert_eq!(loaded.settings.tone, "短く");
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
}
