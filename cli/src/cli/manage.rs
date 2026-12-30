//! The management commands besides settings and providers' basics: MCP servers (`ainum mcp`), fallback rules
//! (`ainum fallback`), the search sources (`ainum search`), a model's own settings and a provider's
//! (`ainum providers set-model` / `edit`), and which models a key can use (`ainum providers check`).
//!
//! Each writes only the user's own settings file, as the other commands do; what a project's file says is
//! shown where it changes the result.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde_json::{Value, json};

use crate::provider::{self, Availability, FallbackRule, ModelConfig, ProviderApi, ProviderConfig, ThinkingFormat, ToolMode};
use crate::secrets::SecretStore;
use crate::settings::{self, McpServer, Paths};
use crate::theme::{accent, amber, faint, green, muted, red};
use crate::ui::pad;

/// `ainum mcp …`.
#[derive(Subcommand)]
pub enum McpCmd {
    /// Every server (the user's file, the project's, and the app's), with its tools' trust and token
    List,
    /// Add a server: --url for a Streamable HTTP server, or the command after `--` for a local one
    Add {
        id: String,
        /// The server's Streamable HTTP address
        #[arg(long)]
        url: Option<String>,
        /// Bearer token for --url: `{{secret:ID}}` (store it with `ainum secrets set ID`) or `env:NAME`
        #[arg(long)]
        token: Option<String>,
        /// Extra header for --url, `name=value` (repeatable; a value may use `{{secret:ID}}`)
        #[arg(long = "header")]
        headers: Vec<String>,
        /// Environment variable for a local server, `NAME=value` (repeatable; a value may use `{{secret:ID}}`)
        #[arg(long = "env")]
        env: Vec<String>,
        /// Add it switched off
        #[arg(long)]
        disabled: bool,
        /// The command (and its arguments) of a local server
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Remove a server of the user's file
    Rm { id: String },
    /// Start a server (or every enabled one) and list its tools
    Test { id: Option<String> },
}

/// `ainum fallback …`.
#[derive(Subcommand)]
pub enum FallbackCmd {
    /// The rules, numbered
    List,
    /// Add a rule: when FROM (`provider|model`, `provider|*` or `*`) fails before answering, try the TARGETS in order
    Add {
        from: String,
        #[arg(required = true)]
        targets: Vec<String>,
        /// HTTP status that starts it (repeatable; none: 401 403 404 408 429 and 5xx, and no connection)
        #[arg(long = "status")]
        statuses: Vec<u16>,
    },
    /// Remove rule N (its number in `ainum fallback list`)
    Rm { n: usize },
    /// Move rule N to position TO (rules of the same kind are tried in this order)
    Move { n: usize, to: usize },
}

/// `ainum search …`.
#[derive(Subcommand)]
pub enum SearchCmd {
    /// The search APIs set up (in [[search.apis]], else the app's list), with whether each has its key
    Apis,
    /// The order the sources are tried in; with ids (`searxng`, `api:<id>`, `duckduckgo`) set it
    Order { ids: Vec<String> },
}

// ---- MCP ------------------------------------------------------------------------------------------------

fn user_doc(paths: &Paths) -> Result<Value> {
    Ok(settings::read_toml(&paths.settings_file())?.unwrap_or(json!({})))
}

/// The servers of the user's own file.
fn user_mcp_servers(paths: &Paths) -> Result<Vec<McpServer>> {
    let doc = user_doc(paths)?;
    match doc.pointer("/mcp/servers") {
        Some(v) => serde_json::from_value(v.clone()).context("cannot read mcp.servers in settings.toml"),
        None => Ok(vec![]),
    }
}

/// `name=value` split at the first `=`.
fn pair(text: &str, what: &str) -> Result<(String, String)> {
    let (k, v) = text.split_once('=').with_context(|| format!("{what} must be name=value: {text}"))?;
    let k = k.trim();
    if k.is_empty() {
        bail!("{what} has no name: {text}");
    }
    Ok((k.to_string(), v.to_string()))
}

/// Whether [value] names a secret or a variable instead of holding one.
fn is_reference(value: &str) -> bool {
    let v = value.trim();
    v.is_empty() || v.starts_with("env:") || (v.starts_with("{{") && v.ends_with("}}") && v.contains("secret:"))
}

/// The server `ainum mcp add` makes, checked: a token or a header that would hold a secret must name one
/// (`{{secret:ID}}` / `env:NAME`), so no secret is written into the settings file.
pub fn new_server(
    id: &str,
    url: Option<&str>,
    token: Option<&str>,
    headers: &[String],
    env: &[String],
    command: &[String],
    enabled: bool,
) -> Result<McpServer> {
    if !crate::secrets::valid_id(id) || id.contains("__") {
        bail!("use lowercase letters, digits and - _ . for the id (not __)");
    }
    let mut s = McpServer { id: id.to_string(), enabled, ..McpServer::default() };
    match (url, command.split_first()) {
        (Some(_), Some(_)) => bail!("give --url or a command after --, not both"),
        (None, None) => bail!("give --url <address> for an HTTP server, or the command after -- for a local one"),
        (Some(u), None) => {
            let parsed = url::Url::parse(u.trim()).with_context(|| format!("{u} is not an address"))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                bail!("the address must start with https:// (or http://)");
            }
            s.url = u.trim().to_string();
        }
        (None, Some((cmd, args))) => {
            s.command = cmd.clone();
            s.args = args.to_vec();
        }
    }
    if let Some(t) = token {
        if s.url.is_empty() {
            bail!("--token is for a server with --url");
        }
        if !is_reference(t) {
            bail!(
                "--token must name a secret, not hold one: store it with `ainum secrets set <id>` and pass --token '{{{{secret:<id>}}}}' (or env:NAME)"
            );
        }
        s.token = t.trim().to_string();
    }
    for h in headers {
        if s.url.is_empty() {
            bail!("--header is for a server with --url");
        }
        let (k, v) = pair(h, "--header")?;
        if ProviderConfig::sensitive_header(&k) && !is_reference(&v) {
            bail!("header {k} may hold a secret: store it with `ainum secrets set <id>` and write the value as {{{{secret:<id>}}}}");
        }
        s.headers.insert(k, v);
    }
    for e in env {
        let (k, v) = pair(e, "--env")?;
        s.env.insert(k, v);
    }
    Ok(s)
}

/// Where each server comes from: the user's file, the project's, or the app's list.
fn mcp_source(id: &str, user: &[McpServer], app: &[McpServer]) -> &'static str {
    if user.iter().any(|s| s.id == id) {
        "user"
    } else if app.iter().any(|s| s.id == id) {
        "app"
    } else {
        "project"
    }
}

fn secret_fill(paths: &Paths) -> impl Fn(&str) -> String + Sync {
    let store = SecretStore::load(paths.secrets_file());
    move |v: &str| crate::secrets::placeholders::substitute(v, |id| store.value(id))
}

pub async fn mcp(action: &McpCmd, paths: &Paths, cwd: &Path) -> Result<()> {
    match action {
        McpCmd::List => {
            let loaded = settings::load(paths, cwd)?;
            let user = user_mcp_servers(paths)?;
            let app = settings::gui_mcp_servers(&user_doc(paths)?);
            let fill = secret_fill(paths);
            if loaded.settings.mcp.servers.is_empty() {
                println!(
                    "{}",
                    muted("No MCP servers (add one with ainum mcp add <id> --url <address>, or ainum mcp add <id> -- <command>)")
                );
            }
            for s in &loaded.settings.mcp.servers {
                let state = if s.enabled { green("on") } else { muted("off") };
                let target = if s.url.is_empty() { format!("{} {}", s.command, s.args.join(" ")) } else { s.url.clone() };
                println!("{} {} {} {}", accent(&pad(&s.id, 16)), state, faint(mcp_source(&s.id, &user, &app)), target);
                if !s.url.is_empty() && !s.token.is_empty() {
                    let has = crate::mcp::token_value(s, &fill).is_some();
                    println!("    token {} {}", s.token, if has { green("set") } else { red("no value") });
                }
                for k in s.headers.keys() {
                    println!("    header {k}");
                }
                if !s.trusted_tools.is_empty() {
                    println!("    never asks: {}", s.trusted_tools.join(", "));
                }
            }
        }
        McpCmd::Add { id, url, token, headers, env, disabled, command } => {
            let server = new_server(id, url.as_deref(), token.as_deref(), headers, env, command, !disabled)?;
            let mut list = user_mcp_servers(paths)?;
            if list.iter().any(|s| s.id == server.id) {
                bail!("{id} already exists (to remove it: ainum mcp rm {id})");
            }
            if !server.url.is_empty() && provider::sends_secrets_in_the_clear(&server.url) && !server.token.is_empty() {
                eprintln!("{} This address is not encrypted (the token could be read)", amber("▲"));
            }
            list.push(server);
            settings::persist(&paths.settings_file(), "mcp.servers", serde_json::to_value(&list)?)?;
            println!("{} Added {id}  {}", green("✓"), faint(&format!("check it with ainum mcp test {id}")));
        }
        McpCmd::Rm { id } => {
            let mut list = user_mcp_servers(paths)?;
            let before = list.len();
            list.retain(|s| s.id != *id);
            if list.len() == before {
                if settings::gui_mcp_servers(&user_doc(paths)?).iter().any(|s| s.id == *id) {
                    bail!("{id} is one of the app's servers: remove it in the app's settings");
                }
                bail!("no MCP server {id} in the user settings file");
            }
            settings::persist(&paths.settings_file(), "mcp.servers", serde_json::to_value(&list)?)?;
            println!("{} Removed {id}", green("✓"));
        }
        McpCmd::Test { id } => {
            let loaded = settings::load(paths, cwd)?;
            let servers: Vec<McpServer> = loaded
                .settings
                .mcp
                .servers
                .iter()
                .filter(|s| match id {
                    Some(id) => s.id == *id,
                    None => s.enabled,
                })
                .map(|s| McpServer { enabled: true, ..s.clone() })
                .collect();
            if servers.is_empty() {
                match id {
                    Some(id) => bail!("no MCP server {id}"),
                    None => bail!("no MCP server is on"),
                }
            }
            let fill = secret_fill(paths);
            let timeout = Duration::from_secs(loaded.settings.limits.mcp_timeout_secs);
            let mut failed = false;
            for s in &servers {
                let (m, errors) = crate::mcp::Manager::start(std::slice::from_ref(s), usize::MAX, &fill, timeout).await;
                for e in &errors {
                    failed = true;
                    println!("{} {}: {e}", red("✕"), s.id);
                }
                for c in &m.clients {
                    println!("{} {}: {} tools", green("✓"), c.id, c.tools.len());
                    for t in &c.tools {
                        println!("    {} {}", t.name, faint(t.description.lines().next().unwrap_or("")));
                    }
                }
            }
            if failed {
                bail!("a server could not be started");
            }
        }
    }
    Ok(())
}

// ---- fallback -------------------------------------------------------------------------------------------

/// The rules of the user's own file.
fn user_rules(paths: &Paths) -> Result<Vec<FallbackRule>> {
    match user_doc(paths)?.get("fallback") {
        Some(v) => serde_json::from_value(v.clone()).context("cannot read fallback in settings.toml"),
        None => Ok(vec![]),
    }
}

/// Whether [from] is a rule's `from`: `*`, `provider|*` or `provider|model`.
fn valid_from(from: &str) -> bool {
    from == "*" || provider::parse_ref(from).is_some_and(|(_, m)| !m.is_empty())
}

/// [rules] after `ainum fallback add` / `rm` / `move` ([n] and [to] count from 1).
pub fn edit_rules(mut rules: Vec<FallbackRule>, change: &FallbackCmd) -> Result<Vec<FallbackRule>> {
    let at = |n: usize, len: usize| -> Result<usize> {
        if n == 0 || n > len {
            bail!("there is no rule {n} (see ainum fallback list)");
        }
        Ok(n - 1)
    };
    match change {
        FallbackCmd::List => {}
        FallbackCmd::Add { from, targets, statuses } => {
            let from = from.trim();
            if !valid_from(from) {
                bail!("{from} is not provider|model, provider|* or *");
            }
            for t in targets {
                if provider::parse_ref(t).is_none_or(|(_, m)| m.is_empty() || m == "*") {
                    bail!("the target {t} is not provider|model");
                }
            }
            if let Some(s) = statuses.iter().find(|s| !(100..=599).contains(*s)) {
                bail!("{s} is not an HTTP status");
            }
            rules.push(FallbackRule { from: from.to_string(), targets: targets.clone(), statuses: statuses.clone() });
        }
        FallbackCmd::Rm { n } => {
            let i = at(*n, rules.len())?;
            rules.remove(i);
        }
        FallbackCmd::Move { n, to } => {
            let i = at(*n, rules.len())?;
            let j = at(*to, rules.len())?;
            let r = rules.remove(i);
            rules.insert(j, r);
        }
    }
    Ok(rules)
}

/// One rule as `ainum fallback list` shows it.
pub fn rule_line(r: &FallbackRule) -> String {
    let when = if r.statuses.is_empty() {
        "default statuses".to_string()
    } else {
        format!("on {}", r.statuses.iter().map(u16::to_string).collect::<Vec<_>>().join(", "))
    };
    format!("{} → {}  ({when})", r.from, r.targets.join(" → "))
}

pub fn fallback(action: &FallbackCmd, paths: &Paths, cwd: &Path) -> Result<()> {
    let rules = user_rules(paths)?;
    if let FallbackCmd::List = action {
        let loaded = settings::load(paths, cwd)?;
        if !loaded.settings.fallback_enabled {
            println!("{} Fallback is off (turn it on with ainum config set fallback_enabled true)", amber("▲"));
        }
        if rules.is_empty() {
            println!("{}", muted("No rules (add one with ainum fallback add <provider|model> <provider|model>...)"));
        }
        for (i, r) in rules.iter().enumerate() {
            println!("{} {}", accent(&format!("{:>2}.", i + 1)), rule_line(r));
        }
        if loaded.settings.fallback != rules {
            println!("{} The project's settings replace these rules here:", amber("▲"));
            for r in &loaded.settings.fallback {
                println!("    {}", rule_line(r));
            }
        }
        return Ok(());
    }
    let next = edit_rules(rules, action)?;
    settings::persist(&paths.settings_file(), "fallback", serde_json::to_value(&next)?)?;
    for (i, r) in next.iter().enumerate() {
        println!("{} {}", accent(&format!("{:>2}.", i + 1)), rule_line(r));
    }
    Ok(())
}

// ---- search ---------------------------------------------------------------------------------------------

/// The search setup as `web_search` reads it from the user's file.
fn search_config(paths: &Paths, cwd: &Path) -> Result<crate::tools::search::SearchConfig> {
    let loaded = settings::load(paths, cwd)?;
    let store = SecretStore::load(paths.secrets_file());
    Ok(crate::tools::search::SearchConfig::load(&loaded.settings, &user_doc(paths)?, &|id| store.value(id)))
}

/// What `ainum search order` writes for [ids]: each id once, each one a source that is set up ([available]).
pub fn checked_order(ids: &[String], available: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for id in ids {
        let id = id.trim().to_string();
        if !available.contains(&id) {
            bail!("{id} is not a search source here (these are: {})", available.join(", "));
        }
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

pub fn search(action: &SearchCmd, paths: &Paths, cwd: &Path) -> Result<()> {
    let c = search_config(paths, cwd)?;
    let own = user_doc(paths)?;
    match action {
        SearchCmd::Apis => {
            let from = if own.pointer("/search/apis").is_some() { "search.apis" } else { "the app's list (gui.searchApis)" };
            if c.apis.is_empty() {
                println!("{}", muted("No search APIs (add them under [[search.apis]] in settings.toml, or in the app)"));
            } else {
                println!("{}", faint(&format!("from {from}")));
            }
            for api in &c.apis {
                let key = if !api.needs_key() {
                    muted("no key needed")
                } else if c.keys.contains_key(&api.id) {
                    green("key set")
                } else {
                    red(&format!("no key (ainum secrets set {})", api.key_id()))
                };
                let host = url::Url::parse(&api.url.replace("{query}", "q").replace("{count}", "1").replace("{key}", "k"))
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string))
                    .unwrap_or_default();
                println!("{} {} {} {}", accent(&pad(&format!("api:{}", api.id), 20)), pad(api.label(), 20), key, faint(&host));
            }
        }
        SearchCmd::Order { ids } if ids.is_empty() => {
            for (i, id) in c.resolved_order().iter().enumerate() {
                println!("{} {id}", accent(&format!("{:>2}.", i + 1)));
            }
            if c.resolved_order().is_empty() {
                println!("{}", muted("No search source (search.duckduckgo is off and none is set up)"));
            }
        }
        SearchCmd::Order { ids } => {
            let mut available = c.resolved_order();
            // a source switched off can still be put in the order
            if !available.iter().any(|s| s == crate::tools::search::DUCKDUCKGO) {
                available.push(crate::tools::search::DUCKDUCKGO.into());
            }
            let order = checked_order(ids, &available)?;
            settings::persist(&paths.settings_file(), "search.order", json!(order))?;
            println!("{} search.order = {}", green("✓"), order.join(", "));
        }
    }
    Ok(())
}

// ---- a model's settings and a provider's ----------------------------------------------------------------

/// What `ainum providers set-model` changes (None: left as it is).
#[derive(Clone, Debug, Default)]
pub struct ModelChange {
    pub name: Option<String>,
    /// `on`, `off` or `auto` (guessed from the name)
    pub vision: Option<String>,
    pub context: Option<u32>,
    pub max_output: Option<u32>,
    /// a number, or `default` for the session's
    pub temperature: Option<String>,
    pub top_p: Option<String>,
    pub prompt: Option<String>,
    pub tier: Option<String>,
    /// `auto`, `native` or `text`
    pub tool_style: Option<String>,
    /// none / deepseek / zai / chat_template / openai / openrouter
    pub thinking: Option<String>,
}

/// `on` / `off` (and `true` / `false`, `yes` / `no`).
pub fn on_off(word: &str) -> Result<bool> {
    match word.trim().to_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Ok(true),
        "off" | "false" | "no" | "0" => Ok(false),
        _ => bail!("{word}: use on or off"),
    }
}

/// A number in [lo]..=[hi], or `default` (None).
fn number_or_default(word: &str, what: &str, lo: f64, hi: f64) -> Result<Option<f64>> {
    let w = word.trim();
    if w.eq_ignore_ascii_case("default") || w.is_empty() {
        return Ok(None);
    }
    let n: f64 = w.parse().with_context(|| format!("{what} must be a number or default"))?;
    if !(lo..=hi).contains(&n) {
        bail!("{what} must be from {lo} to {hi}");
    }
    Ok(Some(n))
}

/// [m] with [change] applied.
pub fn apply_model_change(mut m: ModelConfig, change: &ModelChange) -> Result<ModelConfig> {
    if let Some(n) = &change.name {
        m.name = n.trim().to_string();
    }
    if let Some(v) = &change.vision {
        m.vision = if v.trim().eq_ignore_ascii_case("auto") { None } else { Some(on_off(v)?) };
    }
    if let Some(c) = change.context {
        m.context_tokens = c;
    }
    if let Some(o) = change.max_output {
        m.max_output_tokens = o;
    }
    if let Some(t) = &change.temperature {
        m.temperature = number_or_default(t, "--temperature", 0.0, 2.0)?;
    }
    if let Some(t) = &change.top_p {
        m.top_p = number_or_default(t, "--top-p", 0.0, 1.0)?;
    }
    if let Some(p) = &change.prompt {
        m.prompt = p.clone();
    }
    if let Some(t) = &change.tier {
        let clean = ModelConfig::clean_tier(t);
        if clean.is_empty() && !t.trim().is_empty() && !t.trim().eq_ignore_ascii_case("default") {
            bail!("--tier is a word such as auto, default, flex or priority");
        }
        m.service_tier = if t.trim().eq_ignore_ascii_case("default") { String::new() } else { clean };
    }
    if let Some(t) = &change.tool_style {
        let mode: ToolMode =
            serde_json::from_value(json!(t.trim().to_lowercase())).map_err(|_| anyhow::anyhow!("--tool-style is auto, native or text"))?;
        m.tool_mode = Some(mode);
    }
    if let Some(t) = &change.thinking {
        let format: ThinkingFormat =
            serde_json::from_value(json!(t.trim().to_lowercase())).with_context(|| format!("no thinking format \"{t}\""))?;
        m.thinking.format = format;
        m.thinking.manual = true;
    }
    Ok(m)
}

/// Adds the model [model] to provider [pid] of the user's file, or changes the one it has, with [change].
pub fn set_model(paths: &Paths, pid: &str, model: &str, change: &ModelChange) -> Result<String> {
    let mut list = super::user_providers(paths)?;
    let p = list.iter_mut().find(|p| p.id == pid).with_context(|| format!("{pid} is not in the user settings file"))?;
    let at = p.models.iter().position(|m| m.id == model);
    let before = at.map(|i| p.models[i].clone()).unwrap_or(ModelConfig { id: model.to_string(), ..Default::default() });
    let after = apply_model_change(before.clone(), change)?;
    let said = match at {
        Some(_) if before == after => return Ok(format!("{pid}|{model} is unchanged")),
        Some(i) => {
            p.models[i] = after;
            format!("Updated {pid}|{model}")
        }
        None => {
            p.models.push(after);
            format!("Added {pid}|{model}")
        }
    };
    super::save_providers(paths, &list)?;
    Ok(said)
}

/// What `ainum providers edit` changes (None: left as it is).
#[derive(Clone, Debug, Default)]
pub struct ProviderChange {
    pub url: Option<String>,
    pub name: Option<String>,
    /// `chat` (Chat Completions) or `responses`
    pub api: Option<String>,
    pub background: Option<String>,
    pub text_tools: Option<String>,
    /// `name=value`; an empty value removes the header
    pub headers: Vec<String>,
}

/// [p] with [change] applied, checked as a provider is on load.
pub fn apply_provider_change(mut p: ProviderConfig, change: &ProviderChange) -> Result<ProviderConfig> {
    if let Some(u) = &change.url {
        p.base_url = u.trim().to_string();
    }
    if let Some(n) = &change.name {
        p.name = n.trim().to_string();
    }
    if let Some(a) = &change.api {
        p.api = match a.trim().to_lowercase().replace('-', "_").as_str() {
            "chat" | "chat_completions" | "completions" => ProviderApi::ChatCompletions,
            "responses" => ProviderApi::Responses,
            _ => bail!("--api is chat or responses"),
        };
    }
    if let Some(b) = &change.background {
        p.background = on_off(b)?;
    }
    if let Some(t) = &change.text_tools {
        p.tool_mode = if on_off(t)? { ToolMode::Text } else { ToolMode::Auto };
    }
    for h in &change.headers {
        let (k, v) = pair(h, "--header")?;
        if v.trim().is_empty() {
            p.headers.remove(&k);
        } else {
            p.headers.insert(k, v.trim().to_string());
        }
    }
    let problems = p.problems();
    if !problems.is_empty() {
        bail!("{}", problems.join("\n"));
    }
    Ok(p)
}

/// Changes provider [id] of the user's file with [change].
pub fn edit_provider(paths: &Paths, id: &str, change: &ProviderChange) -> Result<String> {
    let mut list = super::user_providers(paths)?;
    let i = list.iter().position(|p| p.id == id).with_context(|| format!("{id} is not in the user settings file"))?;
    let next = apply_provider_change(list[i].clone(), change)?;
    if next == list[i] {
        return Ok(format!("{id} is unchanged"));
    }
    if provider::sends_secrets_in_the_clear(&next.base_url) {
        eprintln!("{} This address is not encrypted (the key could be read)", amber("▲"));
    }
    list[i] = next;
    super::save_providers(paths, &list)?;
    Ok(format!("Updated {id}"))
}

// ---- which models a key can use ---------------------------------------------------------------------------

/// What a probe of one model found: the verdict and why.
pub fn verdict_of(result: &std::result::Result<(), crate::llm::ProviderError>) -> (Availability, String) {
    match result {
        Ok(()) => (Availability::Usable, "Usable".into()),
        Err(e) if e.aborted => (Availability::Temporary, "Timed out".into()),
        Err(e) => provider::classify(e.status, &e.body),
    }
}

/// Asks [model] of [p] for the shortest answer (one word, no tools, one token), as the app does; the answer is
/// thrown away.
async fn ask_once(client: &reqwest::Client, p: &ProviderConfig, model: &str, key: Option<String>) -> (Availability, String) {
    let messages = [crate::llm::Message::user("hi")];
    let req = crate::llm::ChatRequest {
        provider: p,
        model,
        api_key: key,
        system: String::new(),
        messages: &messages,
        tools: &[],
        temperature: Some(0.0),
        top_p: Some(1.0),
        max_tokens: Some(1),
        extra: serde_json::Map::new(),
        cache_key: None,
        pass_reasoning: false,
    };
    let cancel = tokio_util::sync::CancellationToken::new();
    let stop = cancel.clone();
    let timer = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(30)).await;
        stop.cancel();
    });
    let mut ignore = |_e: crate::llm::StreamEvent| {};
    let result = crate::llm::stream_chat(client, &req, &mut ignore, &cancel, Duration::from_secs(30)).await.map(|_| ());
    timer.abort();
    verdict_of(&result)
}

/// Probes [models] of [p], three at a time, stopping when the key is refused. The outcome of each model asked,
/// in order, and how many were not asked.
pub async fn probe(
    client: &reqwest::Client,
    p: &ProviderConfig,
    models: &[String],
    key: Option<String>,
) -> (Vec<(String, Availability, String)>, usize) {
    let mut out = vec![];
    let mut left = models.len();
    for chunk in models.chunks(3) {
        let asks = chunk.iter().map(|m| ask_once(client, p, m, key.clone()));
        let found = futures_util::future::join_all(asks).await;
        left -= chunk.len();
        let refused = found.iter().any(|(a, _)| *a == Availability::KeyRejected);
        out.extend(chunk.iter().cloned().zip(found).map(|(m, (a, why))| (m, a, why)));
        if refused {
            break;
        }
    }
    (out, left)
}

/// `ainum providers check [id] [--model m]`.
pub async fn check(paths: &Paths, cwd: &Path, id: Option<&str>, only: &[String]) -> Result<()> {
    let loaded = settings::load(paths, cwd)?;
    let store = SecretStore::load(paths.secrets_file());
    let chosen: Vec<&ProviderConfig> = loaded
        .settings
        .providers
        .iter()
        .filter(|p| p.id != "demo" && !p.models.is_empty())
        .filter(|p| id.is_none_or(|id| p.id == id || p.key_id() == id))
        .collect();
    if chosen.is_empty() {
        match id {
            Some(id) => bail!("no provider {id} with models (add one with ainum providers add-model {id} <model>)"),
            None => bail!("no provider with models"),
        }
    }
    let client = crate::llm::http_client(Duration::from_secs(15), concat!("arce-ai-cli/", env!("CARGO_PKG_VERSION")));
    let marks_file = super::marks::file(paths);
    let days = super::marks::trust_days(paths);
    for p in chosen {
        let key = if p.api_key_env.is_empty() { None } else { std::env::var(&p.api_key_env).ok() }.or_else(|| store.value(p.key_id()));
        let models: Vec<String> = p.models.iter().map(|m| m.id.clone()).filter(|m| only.is_empty() || only.contains(m)).collect();
        if models.is_empty() {
            continue;
        }
        println!("{} {}", muted("Checking"), p.id);
        let (found, left) = probe(&client, p, &models, key).await;
        for (m, a, why) in &found {
            match a {
                Availability::Usable => println!("{} {m}", green("✓")),
                Availability::Blocked => println!("{} {m}  {}", red("✕ unavailable"), why),
                Availability::KeyRejected => println!("{} {m}  {why} (the models were not checked)", red("✕")),
                _ => println!("{} {m}  {why}", amber("?")),
            }
        }
        if left > 0 {
            println!("{}", muted(&format!("{left} not checked: the key was refused (check it with ainum secrets set {})", p.key_id())));
        }
        super::marks::record(&marks_file, &p.id, &found, super::marks::now_ms(), days)?;
    }
    println!("{}", faint(&format!("Marks kept for {days} days in {}", marks_file.display())));
    Ok(())
}

/// The models of the marks file still believed, for `ainum providers list`.
pub fn current_marks(paths: &Paths) -> BTreeMap<String, super::marks::Mark> {
    super::marks::load(&super::marks::file(paths), super::marks::now_ms(), super::marks::trust_days(paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_names_its_secrets_and_needs_an_address_or_a_command() {
        let s =
            new_server("gh", Some("https://api.test/mcp"), Some("{{secret:gh-token}}"), &["X-Team=blue".into()], &[], &[], true).unwrap();
        assert_eq!(
            (s.url.as_str(), s.token.as_str(), s.headers["X-Team"].as_str()),
            ("https://api.test/mcp", "{{secret:gh-token}}", "blue")
        );
        assert!(
            new_server("gh", Some("https://api.test"), Some("ghp_plain"), &[], &[], &[], true).unwrap_err().to_string().contains("secret")
        );
        assert!(new_server("gh", Some("https://api.test"), None, &["Authorization=Bearer x".into()], &[], &[], true).is_err());
        assert!(new_server("gh", Some("https://api.test"), None, &["X-Api-Key={{secret:k}}".into()], &[], &[], true).is_ok());
        assert!(new_server("gh", Some("https://api.test"), Some("env:GH_TOKEN"), &[], &[], &[], true).is_ok());
        let local = new_server("fs", None, None, &[], &["ROOT={{secret:r}}".into()], &["npx".into(), "server".into()], false).unwrap();
        assert_eq!((local.command.as_str(), local.args.clone(), local.enabled), ("npx", vec!["server".to_string()], false));
        assert!(new_server("fs", None, None, &[], &[], &[], true).is_err(), "neither an address nor a command");
        assert!(new_server("fs", Some("https://x.test"), None, &[], &[], &["npx".into()], true).is_err(), "both");
        assert!(new_server("Bad Id", Some("https://x.test"), None, &[], &[], &[], true).is_err());
        assert!(new_server("a__b", Some("https://x.test"), None, &[], &[], &[], true).is_err());
        assert!(new_server("fs", None, Some("{{secret:t}}"), &[], &[], &["npx".into()], true).is_err(), "a token needs --url");
        assert!(new_server("x", Some("ftp://x.test"), None, &[], &[], &[], true).is_err());
    }

    #[tokio::test]
    async fn mcp_add_list_and_rm_write_the_users_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.settings_file(), "tone = \"kept\"\n[gui]\nmcpServers = [{ id = \"app\", url = \"https://app.test\" }]\n")
            .unwrap();
        let add = McpCmd::Add {
            id: "team".into(),
            url: Some("https://team.test/mcp".into()),
            token: Some("{{secret:team}}".into()),
            headers: vec![],
            env: vec![],
            disabled: false,
            command: vec![],
        };
        mcp(&add, &paths, dir.path()).await.unwrap();
        assert!(mcp(&add, &paths, dir.path()).await.is_err(), "the same id twice");
        let loaded = settings::load(&paths, dir.path()).unwrap().settings;
        let ids: Vec<&str> = loaded.mcp.servers.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["team", "app"]);
        assert_eq!(loaded.mcp.servers[0].token, "{{secret:team}}");
        assert_eq!(loaded.tone, "kept");
        mcp(&McpCmd::List, &paths, dir.path()).await.unwrap();
        assert!(mcp(&McpCmd::Rm { id: "app".into() }, &paths, dir.path()).await.unwrap_err().to_string().contains("app's"));
        mcp(&McpCmd::Rm { id: "team".into() }, &paths, dir.path()).await.unwrap();
        assert!(user_mcp_servers(&paths).unwrap().is_empty());
    }

    #[test]
    fn fallback_rules_are_added_removed_and_moved() {
        let add = |from: &str, to: &[&str], st: &[u16]| FallbackCmd::Add {
            from: from.into(),
            targets: to.iter().map(|s| s.to_string()).collect(),
            statuses: st.to_vec(),
        };
        let r = edit_rules(vec![], &add("a|x", &["b|y"], &[])).unwrap();
        let r = edit_rules(r, &add("*", &["c|z", "d|w"], &[429])).unwrap();
        let r = edit_rules(r, &add("a|*", &["e|v"], &[])).unwrap();
        assert_eq!(r.iter().map(|r| r.from.as_str()).collect::<Vec<_>>(), ["a|x", "*", "a|*"]);
        assert_eq!(rule_line(&r[1]), "* → c|z → d|w  (on 429)");
        assert_eq!(rule_line(&r[0]), "a|x → b|y  (default statuses)");
        let moved = edit_rules(r.clone(), &FallbackCmd::Move { n: 3, to: 1 }).unwrap();
        assert_eq!(moved.iter().map(|r| r.from.as_str()).collect::<Vec<_>>(), ["a|*", "a|x", "*"]);
        let removed = edit_rules(moved, &FallbackCmd::Rm { n: 2 }).unwrap();
        assert_eq!(removed.iter().map(|r| r.from.as_str()).collect::<Vec<_>>(), ["a|*", "*"]);
        assert!(edit_rules(removed.clone(), &FallbackCmd::Rm { n: 0 }).is_err());
        assert!(edit_rules(removed.clone(), &FallbackCmd::Move { n: 1, to: 9 }).is_err());
        assert!(edit_rules(vec![], &add("nobar", &["b|y"], &[])).is_err());
        assert!(edit_rules(vec![], &add("a|x", &["b"], &[])).is_err());
        assert!(edit_rules(vec![], &add("a|x", &["b|*"], &[])).is_err());
        assert!(edit_rules(vec![], &add("a|x", &["b|y"], &[42])).is_err());
    }

    #[test]
    fn fallback_commands_write_rules_the_settings_read() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        let add = FallbackCmd::Add { from: "a|x".into(), targets: vec!["b|y".into()], statuses: vec![] };
        fallback(&add, &paths, dir.path()).unwrap();
        fallback(&FallbackCmd::List, &paths, dir.path()).unwrap();
        let s = settings::load(&paths, dir.path()).unwrap().settings;
        assert_eq!(provider::fallback_targets(&s.fallback, "a", "x", Some(429)), ["b|y"]);
        fallback(&FallbackCmd::Rm { n: 1 }, &paths, dir.path()).unwrap();
        assert!(settings::load(&paths, dir.path()).unwrap().settings.fallback.is_empty());
    }

    #[test]
    fn the_search_order_takes_each_known_source_once() {
        let available = vec!["searxng".to_string(), "api:brave".to_string(), "duckduckgo".to_string()];
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(checked_order(&ids(&["api:brave", "searxng", "api:brave"]), &available).unwrap(), ids(&["api:brave", "searxng"]));
        assert!(checked_order(&ids(&["api:none"]), &available).unwrap_err().to_string().contains("api:none"));
    }

    #[test]
    fn search_order_and_apis_use_the_own_keys_first() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(
            paths.settings_file(),
            "[gui]\nsearchApis = [{ id = \"brave\", url = \"https://b.test/?q={query}\", headers = { X-Key = \"{key}\" } }]\n",
        )
        .unwrap();
        search(&SearchCmd::Apis, &paths, dir.path()).unwrap();
        search(&SearchCmd::Order { ids: vec!["api:brave".into(), "duckduckgo".into()] }, &paths, dir.path()).unwrap();
        let c = search_config(&paths, dir.path()).unwrap();
        assert_eq!(c.resolved_order(), ["api:brave", "duckduckgo"]);
        assert!(search(&SearchCmd::Order { ids: vec!["searxng".into()] }, &paths, dir.path()).is_err(), "no SearXNG is set up");
        // the command line's own list wins over the app's
        settings::persist(&paths.settings_file(), "search.apis", json!([{"id": "own", "url": "https://o.test/?q={query}"}])).unwrap();
        let c = search_config(&paths, dir.path()).unwrap();
        assert_eq!(c.apis.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["own"]);
    }

    #[test]
    fn a_models_settings_are_changed_one_by_one() {
        let m = ModelConfig { id: "gpt-x".into(), temperature: Some(0.3), ..Default::default() };
        let change = ModelChange {
            name: Some("GPT X".into()),
            vision: Some("on".into()),
            context: Some(128_000),
            max_output: Some(16_000),
            temperature: Some("default".into()),
            top_p: Some("0.9".into()),
            prompt: Some("Be brief".into()),
            tier: Some("flex".into()),
            tool_style: Some("text".into()),
            thinking: Some("openai".into()),
        };
        let out = apply_model_change(m.clone(), &change).unwrap();
        assert_eq!(out.name, "GPT X");
        assert_eq!(out.vision, Some(true));
        assert_eq!((out.context_tokens, out.max_output_tokens), (128_000, 16_000));
        assert_eq!((out.temperature, out.top_p), (None, Some(0.9)));
        assert_eq!((out.prompt.as_str(), out.service_tier.as_str()), ("Be brief", "flex"));
        assert_eq!(out.tool_mode, Some(ToolMode::Text));
        assert_eq!(out.thinking.format, ThinkingFormat::Openai);
        assert!(out.thinking.manual, "a chosen format is not guessed again");
        // nothing given: nothing changes
        assert_eq!(apply_model_change(m.clone(), &ModelChange::default()).unwrap(), m);
        assert_eq!(
            apply_model_change(out, &ModelChange { vision: Some("auto".into()), tier: Some("default".into()), ..Default::default() })
                .unwrap()
                .vision,
            None
        );
        for bad in [
            ModelChange { vision: Some("maybe".into()), ..Default::default() },
            ModelChange { temperature: Some("3".into()), ..Default::default() },
            ModelChange { top_p: Some("x".into()), ..Default::default() },
            ModelChange { tool_style: Some("magic".into()), ..Default::default() },
            ModelChange { thinking: Some("loud".into()), ..Default::default() },
            ModelChange { tier: Some("Very Fast!".into()), ..Default::default() },
        ] {
            assert!(apply_model_change(m.clone(), &bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn set_model_and_edit_write_the_users_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.settings_file(), "[[providers]]\nid = \"oa\"\nbase_url = \"https://api.openai.com/v1\"\n").unwrap();
        let change = ModelChange { context: Some(1000), vision: Some("off".into()), ..Default::default() };
        assert_eq!(set_model(&paths, "oa", "m", &change).unwrap(), "Added oa|m");
        assert_eq!(set_model(&paths, "oa", "m", &change).unwrap(), "oa|m is unchanged");
        assert_eq!(set_model(&paths, "oa", "m", &ModelChange { context: Some(2000), ..Default::default() }).unwrap(), "Updated oa|m");
        assert!(set_model(&paths, "none", "m", &change).is_err());
        let edit = ProviderChange {
            name: Some("OpenAI".into()),
            api: Some("responses".into()),
            background: Some("on".into()),
            text_tools: Some("on".into()),
            headers: vec!["X-Org=team".into()],
            ..Default::default()
        };
        assert_eq!(edit_provider(&paths, "oa", &edit).unwrap(), "Updated oa");
        let p = &super::super::user_providers(&paths).unwrap()[0];
        assert_eq!((p.name.as_str(), p.api, p.background, p.tool_mode), ("OpenAI", ProviderApi::Responses, true, ToolMode::Text));
        assert_eq!(p.headers["X-Org"], "team");
        assert_eq!((p.models[0].context_tokens, p.models[0].vision), (2000, Some(false)));
        // a header that could carry a key, or a bad address, is refused and nothing is written
        assert!(edit_provider(&paths, "oa", &ProviderChange { headers: vec!["Authorization=x".into()], ..Default::default() }).is_err());
        assert!(edit_provider(&paths, "oa", &ProviderChange { url: Some("nope".into()), ..Default::default() }).is_err());
        assert_eq!(
            edit_provider(&paths, "oa", &ProviderChange { headers: vec!["X-Org=".into()], ..Default::default() }).unwrap(),
            "Updated oa"
        );
        assert!(super::super::user_providers(&paths).unwrap()[0].headers.is_empty());
        assert!(apply_provider_change(p.clone(), &ProviderChange { api: Some("soap".into()), ..Default::default() }).is_err());
    }

    /// A provider that answers model `ok`, says `gone` does not exist, and limits `busy` for the minute.
    async fn fake_provider() -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let mut buf = vec![];
                    let mut chunk = [0u8; 4096];
                    let body = loop {
                        let Ok(n) = sock.read(&mut chunk).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf).to_string();
                        if let Some(at) = text.find("\r\n\r\n") {
                            let len: usize = text[..at]
                                .lines()
                                .find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                                .unwrap_or(0);
                            if buf.len() >= at + 4 + len {
                                break text[at + 4..].to_string();
                            }
                        }
                    };
                    let model =
                        serde_json::from_str::<Value>(&body).ok().and_then(|v| v["model"].as_str().map(str::to_string)).unwrap_or_default();
                    let (status, answer) = match model.as_str() {
                        "ok" => ("200 OK", json!({"choices":[{"message":{"role":"assistant","content":"h"},"finish_reason":"length"}]})),
                        "gone" => ("404 Not Found", json!({"error":{"message":"The model `gone` does not exist"}})),
                        "nokey" => ("401 Unauthorized", json!({"error":{"message":"Incorrect API key provided"}})),
                        _ => ("429 Too Many Requests", json!({"error":{"message":"Rate limit reached, please retry"}})),
                    };
                    let text = answer.to_string();
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{text}",
                        text.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        base
    }

    #[tokio::test]
    async fn a_probe_tells_usable_unavailable_and_passing_failures_apart_and_stops_at_a_refused_key() {
        let base = fake_provider().await;
        let p = ProviderConfig { id: "x".into(), base_url: base, ..Default::default() };
        let client = crate::llm::http_client(Duration::from_secs(5), "test");
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (found, left) = probe(&client, &p, &ids(&["ok", "gone", "busy"]), Some("k".into())).await;
        let verdicts: Vec<Availability> = found.iter().map(|(_, a, _)| *a).collect();
        assert_eq!(verdicts, [Availability::Usable, Availability::Blocked, Availability::Temporary]);
        assert_eq!(left, 0);
        let (found, left) = probe(&client, &p, &ids(&["nokey", "ok", "ok2", "a", "b"]), None).await;
        assert_eq!(found.len(), 3, "the first three were asked together");
        assert_eq!(found[0].1, Availability::KeyRejected);
        assert_eq!(left, 2, "the rest were not asked");
        // what is kept: the usable and the unavailable ones
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.json");
        let (found, _) = probe(&client, &p, &ids(&["ok", "gone", "busy"]), Some("k".into())).await;
        assert_eq!(super::super::marks::record(&path, "x", &found, super::super::marks::now_ms(), 7).unwrap(), 2);
        let marks = super::super::marks::load(&path, super::super::marks::now_ms(), 7);
        assert!(marks["x|ok"].usable && !marks["x|gone"].usable && !marks.contains_key("x|busy"));
    }
}
