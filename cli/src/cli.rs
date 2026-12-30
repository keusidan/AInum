//! The command line of AInum (`arce`, and `ainum` which runs the same commands).
//!
//! Both binaries call [`main_entry`]; the argument parser and the subcommands live here so that the
//! `ainum` launcher shares them without a second copy.

use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};

use crate::app::{self, Options};
use crate::controller::Outcome;
use crate::provider::{self, ModelConfig, ProviderConfig};
use crate::secrets::{Location, SecretStore};
use crate::session;
use crate::settings::{self, Paths};
use crate::theme::{accent, faint, green, muted, red};
use crate::ui::{JsonUi, TerminalUi, Ui, pad};

pub mod manage;
pub mod marks;

#[derive(Parser)]
#[command(name = "ainum", version, about = "AInum — a coding and chat assistant for the terminal", long_about = None)]
struct Cli {
    /// The first message to send (with -p: send it and exit)
    prompt: Vec<String>,
    /// Non-interactive: send, print the answer and exit (also reads stdin)
    #[arg(short = 'p', long)]
    print: bool,
    /// Output format for -p
    #[arg(long, value_enum, default_value = "text")]
    output_format: OutputFormat,
    /// Continue the last session in this folder
    #[arg(short = 'c', long = "continue")]
    continue_last: bool,
    /// Open a session by id
    #[arg(short = 'r', long)]
    resume: Option<String>,
    /// Model to use (provider|model)
    #[arg(short = 'm', long)]
    model: Option<String>,
    /// Approval mode: ask / auto-edit / plan / yolo
    #[arg(long)]
    mode: Option<String>,
    /// Pin the agent: auto / general / coding / research / artifact / file-analysis
    #[arg(long)]
    agent: Option<String>,
    /// Add a working folder (repeatable)
    #[arg(long = "add-dir")]
    add_dir: Vec<PathBuf>,
    /// Allow rule for this run only (e.g. "run_command(cargo test*)")
    #[arg(long)]
    allow: Vec<String>,
    /// Deny rule for this run only
    #[arg(long)]
    deny: Vec<String>,
    /// Do not save the session
    #[arg(long)]
    no_session: bool,
    /// Use line-by-line output instead of the full-screen view
    #[arg(long)]
    no_tui: bool,
    /// Working folder (default: the current folder)
    #[arg(short = 'C', long)]
    cwd: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Clone, Copy, ValueEnum, PartialEq, Eq)]
enum OutputFormat {
    Text,
    Json,
    StreamJson,
}

#[derive(Subcommand)]
enum Command {
    /// Read or change settings (settings.toml)
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
    /// Providers (OpenAI-compatible endpoints)
    Providers {
        #[command(subcommand)]
        action: ProvidersCmd,
    },
    /// API keys and tokens (OS key store when available, else secrets.json readable by the owner only)
    Secrets {
        #[command(subcommand)]
        action: SecretsCmd,
    },
    /// Saved sessions
    Sessions {
        #[command(subcommand)]
        action: SessionsCmd,
    },
    /// Trust this folder (project). A trusted project also has the destinations, hooks and permissions in .ainum/settings.toml read
    Trust {
        path: Option<PathBuf>,
        /// Stop trusting it
        #[arg(long)]
        off: bool,
    },
    /// Sharing (let others use your models, or use theirs, without handing over keys)
    Share {
        #[command(subcommand)]
        action: crate::share::cmd::ShareCmd,
    },
    /// MCP servers (tools of other programs and services)
    Mcp {
        #[command(subcommand)]
        action: manage::McpCmd,
    },
    /// Fallback rules: the models tried when one fails before it answers
    Fallback {
        #[command(subcommand)]
        action: manage::FallbackCmd,
    },
    /// Web search sources and their order
    Search {
        #[command(subcommand)]
        action: manage::SearchCmd,
    },
    /// Check settings, keys and connections
    Doctor {
        /// Query each provider's /models
        #[arg(long)]
        ping: bool,
    },
    /// The app's connection to the command line (JSON-RPC on standard input and output)
    #[command(hide = true)]
    AppServer,
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Print a value (key in a.b form)
    Get { key: String },
    /// Change a value (parsed as JSON if possible, otherwise a string)
    Set {
        key: String,
        value: String,
        /// Write to the project's .ainum/settings.toml
        #[arg(long)]
        project: bool,
    },
    /// All settings (after merging)
    List,
    /// Path of the settings file
    Path,
}

#[derive(Subcommand)]
enum ProvidersCmd {
    List,
    /// Add one (its id and its OpenAI-compatible address)
    Add {
        #[arg(long)]
        id: String,
        #[arg(long)]
        url: String,
        #[arg(long)]
        name: Option<String>,
        /// The server has no function calling
        #[arg(long)]
        text_tools: bool,
    },
    /// Remove one
    Remove {
        id: String,
    },
    /// List the provider's /models
    Models {
        id: String,
    },
    /// Add a model (with its limits, if known)
    AddModel {
        provider: String,
        model: String,
        #[arg(long)]
        context: Option<u32>,
        #[arg(long)]
        max_output: Option<u32>,
        /// How thinking is sent: none / deepseek / zai / chat_template / openai / openrouter
        #[arg(long)]
        thinking: Option<String>,
    },
    /// Add a model or change its own settings (only the ones given)
    SetModel {
        provider: String,
        model: String,
        /// The name shown in the lists
        #[arg(long)]
        name: Option<String>,
        /// Takes images: on / off / auto (guessed from its name)
        #[arg(long)]
        vision: Option<String>,
        #[arg(long)]
        context: Option<u32>,
        #[arg(long)]
        max_output: Option<u32>,
        /// 0 to 2, or default (the session's)
        #[arg(long)]
        temperature: Option<String>,
        /// 0 to 1, or default
        #[arg(long)]
        top_p: Option<String>,
        /// Instructions added for this model
        #[arg(long)]
        prompt: Option<String>,
        /// service_tier: auto / default / flex / priority …
        #[arg(long)]
        tier: Option<String>,
        /// How tools are sent: auto / native / text
        #[arg(long)]
        tool_style: Option<String>,
        /// How thinking is sent: none / deepseek / zai / chat_template / openai / openrouter
        #[arg(long)]
        thinking: Option<String>,
    },
    /// Change a provider (only what is given)
    Edit {
        id: String,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        name: Option<String>,
        /// The endpoint: chat (Chat Completions) or responses
        #[arg(long)]
        api: Option<String>,
        /// With --api responses: run in the background and poll (on / off)
        #[arg(long)]
        background: Option<String>,
        /// The server has no function calling (on / off)
        #[arg(long)]
        text_tools: Option<String>,
        /// A header, name=value (repeatable; an empty value removes it)
        #[arg(long = "header")]
        headers: Vec<String>,
    },
    /// Ask each model of a provider (or of every provider) for one word, to find which ones this key can use;
    /// the result marks the model lists for the app's number of days. Every question is a real request
    Check {
        id: Option<String>,
        /// Only this model (repeatable)
        #[arg(long = "model")]
        models: Vec<String>,
    },
}

#[derive(Subcommand)]
enum SecretsCmd {
    /// Set a value (read without echo; stdin also works)
    Set {
        id: String,
        /// Host this secret may be sent to (repeatable). A provider key gets its base_url host automatically
        #[arg(long)]
        host: Vec<String>,
    },
    /// Show only the name, hosts and where a value is set (never the value)
    List,
    /// Remove a secret (its value and its hosts) from the key store and secrets.json
    Rm { id: String },
    /// Print stored values as one JSON object {"id":"value",...} (key store, then secrets.json; not
    /// the environment). Ids without a value are left out
    Get {
        /// Required: values are only printed as JSON
        #[arg(long)]
        json: bool,
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// Print where new values are saved: `keyring` (OS key store) or `file` (secrets.json)
    Backend,
    /// Let the model use a secret in its tools (on), or not (off): `secrets_off_for_model`
    Model {
        /// on or off
        state: String,
        id: String,
    },
}

#[derive(Subcommand)]
enum SessionsCmd {
    List,
    Search { query: Vec<String> },
    Show { id: String },
    Rm { id: String },
}

fn options(cli: &Cli, interactive: bool) -> Options {
    Options {
        cwd: cli.cwd.clone(),
        model: cli.model.clone(),
        mode: cli.mode.clone(),
        agent: cli.agent.clone(),
        add_dirs: cli.add_dir.clone(),
        allow: cli.allow.clone(),
        deny: cli.deny.clone(),
        resume: cli.resume.clone(),
        continue_last: cli.continue_last,
        no_session: cli.no_session,
        interactive,
        session_id: None,
    }
}

/// Parses `std::env::args`, runs the command and returns the process exit code.
/// The names (and aliases) of the subcommands, for telling a mistyped one from a prompt.
pub fn command_names() -> Vec<String> {
    use clap::CommandFactory;
    let cmd = Cli::command();
    let mut out = vec![];
    for s in cmd.get_subcommands() {
        out.push(s.get_name().to_string());
        out.extend(s.get_all_aliases().map(str::to_string));
    }
    out
}

pub async fn main_entry() -> i32 {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{} {e:#}", red("✕"));
            1
        }
    }
}

async fn run(cli: Cli) -> Result<i32> {
    if let Some(cmd) = &cli.command {
        subcommand(cmd, &cli).await?;
        return Ok(0);
    }
    let mut prompt = cli.prompt.join(" ");
    if cli.print {
        if !std::io::stdin().is_terminal() {
            let mut piped = String::new();
            std::io::stdin().read_to_string(&mut piped)?;
            if !piped.trim().is_empty() {
                prompt = if prompt.is_empty() { piped } else { format!("{prompt}\n\n{piped}") };
            }
        }
        if prompt.trim().is_empty() {
            bail!("-p needs a message to send (as an argument or on stdin)");
        }
        return headless(&cli, &prompt).await;
    }
    let opt = options(&cli, true);
    let first = (!prompt.trim().is_empty()).then_some(prompt);
    let ui_extras = settings::ui_extras(&Paths::detect(), &app::working_dir(&opt)?);
    if crate::tui::use_tui(cli.no_tui, ui_extras.tui) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let ui_tx = tx.clone();
        let c = app::build(&opt, move |_| -> Arc<dyn Ui> { Arc::new(crate::tui::bridge::TuiUi::new(ui_tx)) }).await?;
        crate::tui::run(c, tx, rx, first).await?;
        return Ok(0);
    }
    let c = app::build(&opt, |s| -> Arc<dyn Ui> {
        Arc::new(TerminalUi::new(true, s.ui.markdown, s.ui.show_thinking, s.ui.run_summary, s.ui.code_fold_lines, false))
    })
    .await?;
    crate::repl::run(c, first).await?;
    Ok(0)
}

async fn headless(cli: &Cli, prompt: &str) -> Result<i32> {
    let opt = options(cli, false);
    let json_ui = Arc::new(JsonUi::new(cli.output_format == OutputFormat::StreamJson));
    let format = cli.output_format;
    let ui_for_build = json_ui.clone();
    let mut c = app::build(&opt, move |s| -> Arc<dyn Ui> {
        match format {
            OutputFormat::Text => {
                Arc::new(TerminalUi::new(false, s.ui.markdown, s.ui.show_thinking, s.ui.run_summary, s.ui.code_fold_lines, true))
            }
            _ => ui_for_build,
        }
    })
    .await?;
    // A one-shot run prints its result and exits, so it makes no extra request
    // for a model-written title; the session keeps the title taken from the words.
    c.defer_title = true;
    let started = std::time::Instant::now();
    let outcome = {
        let text = prompt.trim();
        if text.starts_with('/') {
            match crate::repl::command(&mut c, text).await {
                Ok(_) => Outcome::Done,
                Err(e) => Outcome::Failed(e.to_string()),
            }
        } else {
            crate::repl::send(&mut c, prompt).await
        }
    };
    let meter = c.last_meter.clone().unwrap_or_default();
    let code = match &outcome {
        Outcome::Done => 0,
        Outcome::Cancelled => 130,
        Outcome::Failed(_) => 1,
    };
    if format == OutputFormat::Json || format == OutputFormat::StreamJson {
        let result = json_ui.text.lock().unwrap().clone();
        let (status, error) = match &outcome {
            Outcome::Done => ("done", Value::Null),
            Outcome::Cancelled => ("cancelled", Value::Null),
            Outcome::Failed(e) => ("failed", json!(e)),
        };
        let mut v = json!({
            "type": "result",
            "status": status,
            "error": error,
            "result": result,
            "session_id": c.session.id,
            "model": c.settings.model,
            "requests": meter.requests + meter.developer_requests,
            "tools": meter.tools,
            "duration_ms": started.elapsed().as_millis() as u64,
        });
        if meter.has_usage {
            v["usage"] =
                json!({ "input_tokens": meter.usage.input, "output_tokens": meter.usage.output, "cached_tokens": meter.usage.cached });
        }
        if format == OutputFormat::Json {
            v["events"] = Value::Array(json_ui.events.lock().unwrap().clone());
        }
        println!("{v}");
    }
    Ok(code)
}

fn user_file_value(paths: &Paths) -> Result<Value> {
    Ok(settings::read_toml(&paths.settings_file())?.unwrap_or(json!({})))
}

pub(crate) fn user_providers(paths: &Paths) -> Result<Vec<ProviderConfig>> {
    let v = user_file_value(paths)?;
    Ok(match v.get("providers") {
        Some(p) => serde_json::from_value(p.clone()).context("cannot read providers in settings.toml")?,
        None => vec![],
    })
}

pub(crate) fn save_providers(paths: &Paths, list: &[ProviderConfig]) -> Result<()> {
    settings::persist(&paths.settings_file(), "providers", serde_json::to_value(list)?)
}

/// Adds a model to the provider [pid] of the user's file, or changes the given fields of the one it has (which stays
/// where it is). Returns what was done, to tell the user.
pub(crate) fn add_model(
    paths: &Paths,
    pid: &str,
    model: &str,
    context: Option<u32>,
    max_output: Option<u32>,
    thinking: Option<provider::ThinkingFormat>,
) -> Result<String> {
    let mut list = user_providers(paths)?;
    let p = list.iter_mut().find(|p| p.id == pid).with_context(|| format!("{pid} is not in the user settings file"))?;
    let at = p.models.iter().position(|m| m.id == model);
    let mut m = at.map(|i| p.models[i].clone()).unwrap_or(ModelConfig { id: model.to_string(), ..Default::default() });
    if let Some(c) = context {
        m.context_tokens = c;
    }
    if let Some(o) = max_output {
        m.max_output_tokens = o;
    }
    if let Some(t) = thinking {
        m.thinking.format = t;
    }
    let said = match at {
        Some(i) if serde_json::to_value(&p.models[i])? == serde_json::to_value(&m)? => {
            return Ok(format!("{pid}|{model} is already added"));
        }
        Some(i) => {
            p.models[i] = m;
            format!("Updated {pid}|{model}")
        }
        None => {
            p.models.push(m);
            format!("Added {pid}|{model}")
        }
    };
    save_providers(paths, &list)?;
    Ok(said)
}

/// Removes the provider [id] from the user's file. A default model that names it, or a provider split from it, goes
/// with it: that model is returned, so the user can be told to choose another. None: there is no such provider.
pub(crate) fn remove_provider(paths: &Paths, id: &str) -> Result<Option<Option<String>>> {
    let mut list = user_providers(paths)?;
    let before = list.len();
    list.retain(|p| p.id != id);
    if list.len() == before {
        return Ok(None);
    }
    save_providers(paths, &list)?;
    let model = user_file_value(paths)?.get("model").and_then(Value::as_str).map(str::to_string);
    let lost = model.filter(|m| {
        provider::parse_ref(m).is_some_and(|(pid, _)| {
            let split = pid.strip_prefix(id).is_some_and(|rest| rest.starts_with(arce_base::cloudflare::ID_SEPARATOR));
            pid == id || (split && !list.iter().any(|p| p.id == pid))
        })
    });
    if lost.is_some() {
        settings::unset(&paths.settings_file(), "model")?;
    }
    Ok(Some(lost))
}

/// What to tell the user about the default model [remove_provider] cleared.
pub(crate) fn cleared_model(model: &str) -> String {
    format!("The default model {model} was cleared: choose another with /model or ainum config set model \"provider|model\"")
}

async fn subcommand(cmd: &Command, cli: &Cli) -> Result<()> {
    let paths = Paths::detect();
    let cwd = app::working_dir(&options(cli, false))?;
    match cmd {
        Command::Config { action } => match action {
            ConfigCmd::Path => {
                println!("{}", paths.settings_file().display());
                println!("{}", settings::project_settings_file(&settings::project_root(&cwd)).display());
            }
            ConfigCmd::List => {
                let loaded = settings::load(&paths, &cwd)?;
                let t: toml::Value = serde_json::from_value(strip_null(serde_json::to_value(&loaded.settings)?))?;
                print!("{}", toml::to_string_pretty(&t)?);
                println!("\n[share]");
                let share = settings::ShareSettings::load(&paths);
                for (key, _, _) in settings::SHARE_KEYS {
                    if let Some(v) = share.get(key) {
                        println!("{} = {v}", &key["share.".len()..]);
                    }
                }
                for w in loaded.warnings {
                    eprintln!("{} {w}", crate::theme::amber("▲"));
                }
            }
            ConfigCmd::Get { key } if settings::is_share_key(key) => {
                let v = settings::ShareSettings::load(&paths).get(key).unwrap_or_default();
                println!("{}", if let Value::String(s) = &v { s.clone() } else { v.to_string() });
            }
            ConfigCmd::Get { key } if settings::is_cli_only(key) => {
                println!("{}", settings::ui_extras(&paths, &cwd).get(key).unwrap_or_default());
            }
            ConfigCmd::Get { key } if settings::choice_value(&settings::gui_choices(&paths), key).is_some() => {
                let v = settings::choice_value(&settings::gui_choices(&paths), key).unwrap_or_default();
                println!("{}", if let Value::String(s) = &v { s.clone() } else { v.to_string() });
            }
            ConfigCmd::Get { key } => {
                let loaded = settings::load(&paths, &cwd)?;
                match settings::get_value(&loaded.settings, key) {
                    Some(v) => println!("{}", if let Value::String(s) = &v { s.clone() } else { v.to_string() }),
                    None => bail!("{key} is not a setting name"),
                }
            }
            ConfigCmd::Set { key, value, project } if settings::is_share_key(key) => {
                if *project {
                    bail!(
                        "{key} is your own setting and cannot be written to project settings (sharing settings cannot be decided by a cloned project)"
                    );
                }
                let kind = settings::SHARE_KEYS.iter().find(|(k, _, _)| k == key).map(|(_, _, k)| *k);
                // a text setting keeps what was typed ("123" stays text); the others read as JSON
                let parsed: Value = match kind {
                    Some(settings::ShareKind::Text) => Value::String(value.clone()),
                    _ => serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.clone())),
                };
                settings::set_share_value(&paths, key, parsed)?;
                println!("{} {key} = {value}  {}", green("✓"), faint(&paths.settings_file().display().to_string()));
            }
            ConfigCmd::Set { key, value, project } => {
                if *project && settings::is_user_file_only(key) {
                    bail!("{key} is read only from the user settings file, so it cannot be written to the project's");
                }
                let parsed: Value = serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.clone()));
                if settings::is_cli_only(key) {
                    if !parsed.is_boolean() {
                        bail!("{key} must be true or false");
                    }
                } else {
                    settings::set_json(&settings::Settings::default(), key, parsed.clone())?;
                }
                let file = if *project { settings::project_settings_file(&settings::project_root(&cwd)) } else { paths.settings_file() };
                settings::persist(&file, key, parsed)?;
                println!("{} {key} = {value}  {}", green("✓"), faint(&file.display().to_string()));
            }
        },
        Command::Share { action } => crate::share::cmd::run(action, &paths).await?,
        Command::Providers { action } => providers(action, &paths, &cwd).await?,
        Command::Secrets { action } => secrets_cmd(action, &paths, &cwd)?,
        Command::Sessions { action } => {
            let dir = paths.sessions_dir();
            match action {
                SessionsCmd::List => {
                    for i in session::list(&dir) {
                        println!(
                            "{} {} {}",
                            accent(&i.id),
                            pad(&i.title, 40),
                            faint(&format!("messages: {} · {} · {}", i.messages, i.model, i.cwd))
                        );
                    }
                }
                SessionsCmd::Search { query } => {
                    for (i, hit) in session::search(&dir, &query.join(" ")) {
                        println!("{} {}\n    {}", accent(&i.id), i.title, faint(&hit));
                    }
                }
                SessionsCmd::Show { id } => {
                    let s = session::Session::open(&dir, id)?;
                    print!("{}", session::to_markdown(&s.title, &s.history));
                }
                SessionsCmd::Rm { id } => {
                    remove_session(&dir, id)?;
                    println!("{} Removed", green("✓"));
                }
            }
        }
        Command::Trust { path, off } => {
            let root = settings::project_root(&path.clone().map_or(cwd.clone(), |p| cwd.join(p)));
            settings::trust(&paths, &root, !off)?;
            println!("{} {} {}", green("✓"), root.display(), if *off { "is no longer trusted" } else { "is now trusted" });
        }
        Command::Mcp { action } => manage::mcp(action, &paths, &cwd).await?,
        Command::Fallback { action } => manage::fallback(action, &paths, &cwd)?,
        Command::Search { action } => manage::search(action, &paths, &cwd)?,
        Command::Doctor { ping } => doctor(&paths, &cwd, *ping).await?,
        Command::AppServer => crate::app_server::serve(paths).await?,
    }
    Ok(())
}

/// Deletes the saved session [id] of [dir] for good: its file and its folder (pages, files).
pub(crate) fn remove_session(dir: &std::path::Path, id: &str) -> Result<()> {
    if !crate::secrets::valid_id(id) {
        bail!("invalid id");
    }
    std::fs::remove_file(dir.join(format!("{id}.jsonl"))).with_context(|| format!("no session {id}"))?;
    let sub = dir.join(id);
    if sub.is_dir() {
        std::fs::remove_dir_all(sub)?;
    }
    Ok(())
}

fn strip_null(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k, strip_null(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(strip_null).collect()),
        o => o,
    }
}

async fn providers(action: &ProvidersCmd, paths: &Paths, cwd: &std::path::Path) -> Result<()> {
    match action {
        ProvidersCmd::List => {
            let marks = manage::current_marks(paths);
            let store = SecretStore::load(paths.secrets_file());
            let list = user_providers(paths)?;
            if list.is_empty() {
                println!("{}", muted("No providers (add one with ainum providers add --id <id> --url <address>)"));
            }
            for p in list {
                let key = if !p.api_key_env.is_empty() && std::env::var(&p.api_key_env).is_ok() || store.value(p.key_id()).is_some() {
                    green("key set")
                } else {
                    red("no key")
                };
                println!("{} {} {} {}", accent(&pad(&p.id, 12)), pad(p.label(), 24), key, faint(&p.base_url));
                for m in &p.models {
                    let limits = match (m.context_tokens, m.max_output_tokens) {
                        (0, 0) => String::new(),
                        (c, o) => format!("context {c} · output {o}"),
                    };
                    let mark = match marks.get(&marks::key(&p.id, &m.id)) {
                        Some(k) if !k.usable => format!(" {} {}", red("unavailable"), faint(&k.reason)),
                        _ => String::new(),
                    };
                    println!("    {} {}{mark}", m.id, faint(&limits));
                }
            }
        }
        ProvidersCmd::SetModel {
            provider: pid,
            model,
            name,
            vision,
            context,
            max_output,
            temperature,
            top_p,
            prompt,
            tier,
            tool_style,
            thinking,
        } => {
            let change = manage::ModelChange {
                name: name.clone(),
                vision: vision.clone(),
                context: *context,
                max_output: *max_output,
                temperature: temperature.clone(),
                top_p: top_p.clone(),
                prompt: prompt.clone(),
                tier: tier.clone(),
                tool_style: tool_style.clone(),
                thinking: thinking.clone(),
            };
            println!("{} {}", green("✓"), manage::set_model(paths, pid, model, &change)?);
        }
        ProvidersCmd::Edit { id, url, name, api, background, text_tools, headers } => {
            if crate::share::is_shared_provider(id) {
                bail!("{id} is a provider borrowed through sharing and cannot be edited");
            }
            let change = manage::ProviderChange {
                url: url.clone(),
                name: name.clone(),
                api: api.clone(),
                background: background.clone(),
                text_tools: text_tools.clone(),
                headers: headers.clone(),
            };
            println!("{} {}", green("✓"), manage::edit_provider(paths, id, &change)?);
        }
        ProvidersCmd::Check { id, models } => manage::check(paths, cwd, id.as_deref(), models).await?,
        ProvidersCmd::Add { id, url, name, text_tools } => {
            let mut p = ProviderConfig { id: id.clone(), base_url: url.clone(), ..Default::default() };
            if let Some(n) = name {
                p.name = n.clone();
            }
            if *text_tools {
                p.tool_mode = provider::ToolMode::Text;
            }
            let problems = p.problems();
            if !problems.is_empty() {
                bail!("{}", problems.join("\n"));
            }
            let mut list = user_providers(paths)?;
            if list.iter().any(|x| x.id == p.id) {
                bail!("{} already exists (to remove it: ainum providers remove {})", p.id, p.id);
            }
            if provider::sends_secrets_in_the_clear(&p.base_url) {
                eprintln!("{} This address is not encrypted (the key could be read)", crate::theme::amber("▲"));
            }
            let id = p.id.clone();
            list.push(p);
            save_providers(paths, &list)?;
            println!("{} Added {id}", green("✓"));
            println!(
                "{}",
                faint(&format!(
                    "Next: ainum secrets set {id}  →  ainum providers models {id}  →  ainum providers add-model {id} <model>  →  ainum config set model \"{id}|<model>\""
                ))
            );
        }
        ProvidersCmd::Remove { id } => {
            if crate::share::is_shared_provider(id) {
                bail!(
                    "{id} is a provider borrowed through sharing. To stop, use `ainum share leave {}` (this also cleans up the grant record)",
                    id.trim_start_matches(crate::share::SHARED_PROVIDER_PREFIX)
                );
            }
            let Some(lost) = remove_provider(paths, id)? else { bail!("no provider {id}") };
            println!("{} Removed {id} (remove its key with ainum secrets rm {id})", green("✓"));
            if let Some(model) = lost {
                println!("{} {}", crate::theme::amber("▲"), cleared_model(&model));
            }
        }
        ProvidersCmd::AddModel { provider: pid, model, context, max_output, thinking } => {
            let thinking = match thinking {
                Some(t) => Some(serde_json::from_value(json!(t)).with_context(|| format!("no thinking format \"{t}\""))?),
                None => None,
            };
            println!("{} {}", green("✓"), add_model(paths, pid, model, *context, *max_output, thinking)?);
        }
        ProvidersCmd::Models { id } => {
            let list = user_providers(paths)?;
            let p = list.iter().find(|p| p.id == *id).with_context(|| format!("no provider {id}"))?;
            let store = SecretStore::load(paths.secrets_file());
            let key = if p.api_key_env.is_empty() {
                store.value(p.key_id())
            } else {
                std::env::var(&p.api_key_env).ok().or_else(|| store.value(p.key_id()))
            };
            let models = if p.is_cloudflare_gateway() {
                if let Some(k) = &key {
                    print_cloudflare_access(p, k).await;
                }
                let (list, removed) = refresh_cloudflare(paths, p, key).await?;
                for note in &list.notes {
                    println!("{} {note}", crate::theme::amber("▲"));
                }
                for id in &removed {
                    println!("{} Removed {id} (no longer offered)", green("✓"));
                }
                list.models
            } else {
                fetch_models(p, key).await?
            };
            for (id, ctx, out) in models {
                let limits = match (ctx, out) {
                    (None, None) => String::new(),
                    (c, o) => {
                        format!("context {} · output {}", c.map_or("?".into(), |x| x.to_string()), o.map_or("?".into(), |x| x.to_string()))
                    }
                };
                println!("{id} {}", faint(&limits));
            }
        }
    }
    Ok(())
}

/// A model a provider lists: id, context, largest reply (the limits when it says them).
pub(crate) type ListedModel = (String, Option<u64>, Option<u64>);

/// The provider's `/models`.
pub(crate) async fn fetch_models(p: &ProviderConfig, key: Option<String>) -> Result<Vec<ListedModel>> {
    let client = crate::llm::http_client(Duration::from_secs(15), concat!("arce-ai-cli/", env!("CARGO_PKG_VERSION")));
    if p.is_cloudflare_gateway() {
        return Ok(cloudflare_list(p, key).await?.models);
    }
    if !p.key_header.is_empty() {
        // a provider the Cloudflare gateway reaches with the key stored in it
        let key = key.with_context(|| format!("no API key (ainum secrets set {})", p.key_id()))?;
        let group = p.split_prefix.trim_end_matches('/').to_lowercase();
        let route = arce_base::cloudflare::route(&group).with_context(|| format!("no route through the gateway for {group}"))?;
        let gateway = p.base_url.trim_end_matches('/').strip_suffix(&format!("/{}", route.chat)).unwrap_or(&p.base_url);
        return gateway_group_models(&client, gateway, &group, &route, &key).await;
    }
    let url = format!("{}/models", p.base_url.trim_end_matches('/'));
    let mut req = client.get(&url).timeout(Duration::from_secs(30));
    if let Some(k) = key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.context("could not connect")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let (_, why) = provider::classify(Some(status.as_u16()), &text);
        bail!("{why} (HTTP {})", status.as_u16());
    }
    let mut out = models_of_list(&text)?;
    out.sort();
    Ok(out)
}

/// The saved models of a gateway provider that what its providers answered ([fetched]) shows are gone: a model of a provider the
/// gateway reaches with a stored key ([`arce_base::cloudflare::route`]) whose key is no longer stored, or whose
/// provider's list was read and no longer has it. Models of other providers (Workers AI, Cloudflare's own billing)
/// cannot be checked, so they stay.
fn gone_models(saved: &[ModelConfig], fetched: &[String], keyed: &(Vec<String>, Vec<String>)) -> Vec<String> {
    let (stored, read) = keyed;
    saved
        .iter()
        .filter(|m| {
            let Some((group, _)) = arce_base::cloudflare::group_of(&m.id) else { return false };
            if arce_base::cloudflare::route(&group).is_none() {
                return false;
            }
            !stored.contains(&group) || (read.contains(&group) && !fetched.contains(&m.id))
        })
        .map(|m| m.id.clone())
        .collect()
}

/// Lists gateway provider [p]'s models ([cloudflare_list]) and removes from the user's file the models of it that
/// are gone ([gone_models]); the list and the ids removed.
pub(crate) async fn refresh_cloudflare(paths: &Paths, p: &ProviderConfig, key: Option<String>) -> Result<(CfList, Vec<String>)> {
    let list = cloudflare_list(p, key).await?;
    let mut removed = vec![];
    if let Some(keyed) = &list.keyed {
        let mut providers = user_providers(paths)?;
        if let Some(stored) = providers.iter_mut().find(|x| x.id == p.id) {
            removed = gone_models(&stored.models, &list.fetched, keyed);
            if !removed.is_empty() {
                stored.models.retain(|m| !removed.contains(&m.id));
                save_providers(paths, &providers)?;
            }
        }
    }
    let models = list.models.into_iter().filter(|(id, _, _)| !removed.contains(id)).collect();
    Ok((CfList { models, ..list }, removed))
}

/// The models of an OpenAI-style (`data`) or Gemini-style (`models`) list: id, context, largest reply when said.
fn models_of_list(text: &str) -> Result<Vec<ListedModel>> {
    let v: Value = serde_json::from_str(text).context("the list is not JSON")?;
    let items = v.get("data").or_else(|| v.get("models")).and_then(Value::as_array).cloned().unwrap_or_default();
    let n = |m: &Value, keys: &[&str]| keys.iter().find_map(|k| m.get(*k).and_then(Value::as_u64));
    let out: Vec<ListedModel> = items
        .iter()
        .filter_map(|m| {
            let id = m.get("id").or_else(|| m.get("name")).and_then(Value::as_str)?.trim_start_matches("models/").to_string();
            let ctx = n(m, &["context_length", "context_window", "max_context_length", "max_model_len", "inputTokenLimit"]);
            let out = m
                .get("top_provider")
                .and_then(|t| t.get("max_completion_tokens"))
                .and_then(Value::as_u64)
                .or_else(|| n(m, &["max_completion_tokens", "outputTokenLimit"]));
            Some((id, ctx, out))
        })
        .collect();
    Ok(out)
}

/// What [cloudflare_list] found for a gateway provider.
pub(crate) struct CfList {
    /// The models: the settings' own, Cloudflare's own (Workers AI), and those of each provider whose key is
    /// stored in the gateway (`{group}/{model}`).
    pub models: Vec<ListedModel>,
    /// What could not be listed, one line each.
    pub notes: Vec<String>,
    /// When the gateway's stored keys could be read: the groups with a key, and those whose list was read.
    pub keyed: Option<(Vec<String>, Vec<String>)>,
    /// The ids those providers answered just now (without the settings' own models).
    pub fetched: Vec<String>,
}

/// The model list of Cloudflare gateway provider [p]: the token is checked, then Cloudflare's own models are
/// searched and, where the token may read the gateway, the models of each provider whose key is stored in it are
/// asked of that provider through the gateway. A part that cannot be read leaves a note; only a refused token fails.
pub(crate) async fn cloudflare_list(p: &ProviderConfig, key: Option<String>) -> Result<CfList> {
    use arce_base::cloudflare as cf;
    let client = crate::llm::http_client(Duration::from_secs(15), concat!("arce-ai-cli/", env!("CARGO_PKG_VERSION")));
    let key = key.with_context(|| format!("no API key (ainum secrets set {})", p.key_id()))?;
    let resp = client.get(cf::VERIFY_URL).timeout(Duration::from_secs(30)).bearer_auth(&key).send().await.context("could not connect")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !cloudflare_token_active(status.is_success(), &text) {
        bail!("the Cloudflare API token was refused (HTTP {})", status.as_u16());
    }
    let mut out: Vec<ListedModel> = p
        .models
        .iter()
        .map(|m| {
            let n = |v: u32| (v > 0).then_some(v as u64);
            (m.id.clone(), n(m.context_tokens), n(m.max_output_tokens))
        })
        .collect();
    let mut notes = vec![];
    let mut keyed = None;
    let mut fetched = vec![];
    if let Some(account) = cf::account_of(&p.base_url) {
        let api = format!("https://api.cloudflare.com/client/v4/accounts/{account}");
        // the models Cloudflare runs itself (Workers AI)
        let url = format!("{api}/ai/models/search?per_page=1000&format=openrouter");
        match cf_get(&client, &url, &key, cf::PERM_WORKERS_AI_READ).await {
            Ok(text) => merge_models(&mut out, cloudflare_search_models(&text)),
            Err(why) => notes.push(format!("Workers AI models: {why}")),
        }
        // the providers whose key is stored in the gateway, each asked for its own list through the gateway
        let gateway = cf::gateway_of(&p.headers);
        match stored_key_groups(&client, &api, &gateway, &key).await {
            Err(why) => notes.push(format!("stored provider keys of gateway {gateway}: {why}")),
            Ok(groups) => {
                let base = cf::gateway_url(&account, &gateway);
                let mut read = vec![];
                for group in &groups {
                    let Some(route) = cf::route(group) else {
                        notes.push(format!("{group}: the gateway does not reach it with an OpenAI-compatible API (not listed)"));
                        continue;
                    };
                    match gateway_group_models(&client, &base, group, &route, &key).await {
                        Ok(list) => {
                            fetched.extend(list.iter().map(|(id, _, _)| id.clone()));
                            merge_models(&mut out, list);
                            read.push(group.clone());
                        }
                        Err(e) => notes.push(format!("{group}: {e:#}")),
                    }
                }
                keyed = Some((groups, read));
            }
        }
    }
    out.sort();
    Ok(CfList { models: out, notes, keyed, fetched })
}

fn merge_models(out: &mut Vec<ListedModel>, found: Vec<ListedModel>) {
    for f in found {
        if !out.iter().any(|(id, _, _)| *id == f.0) {
            out.push(f);
        }
    }
}

/// GET [url] of Cloudflare's API with [key]; the body, or why not (naming a missing permission).
async fn cf_get(client: &reqwest::Client, url: &str, key: &str, permission: &str) -> std::result::Result<String, String> {
    let resp = client
        .get(url)
        .timeout(Duration::from_secs(30))
        .bearer_auth(key)
        .send()
        .await
        .map_err(|e| format!("could not connect: {}", e.without_url()))?;
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok(body);
    }
    if arce_base::cloudflare::lacks_permission(status, &body) {
        return Err(format!("the Cloudflare API token lacks {permission} (add it to the token in the Cloudflare dashboard)"));
    }
    let said = provider::provider_message(&body, 200).map(|m| format!(": {m}")).unwrap_or_default();
    Err(format!("HTTP {status}{said}"))
}

/// The groups of the provider keys stored in gateway [gateway] ([`arce_base::cloudflare::key_group`]), in the
/// order listed, each once.
async fn stored_key_groups(client: &reqwest::Client, api: &str, gateway: &str, key: &str) -> std::result::Result<Vec<String>, String> {
    let keys = cf_get(
        client,
        &format!("{api}/ai-gateway/gateways/{gateway}/provider_configs?per_page=100"),
        key,
        arce_base::cloudflare::PERM_GATEWAY_READ,
    )
    .await?;
    let custom =
        cf_get(client, &format!("{api}/ai-gateway/custom-providers?per_page=100"), key, arce_base::cloudflare::PERM_GATEWAY_READ).await?;
    Ok(key_groups(&keys, &custom))
}

/// [stored_key_groups] from the bodies of the stored keys and the custom providers.
fn key_groups(keys: &str, custom: &str) -> Vec<String> {
    let result = |body: &str| -> Vec<Value> {
        serde_json::from_str::<Value>(body).ok().and_then(|v| v.get("result").and_then(Value::as_array).cloned()).unwrap_or_default()
    };
    let custom: Vec<String> = result(custom).iter().filter_map(|c| c.get("slug").and_then(Value::as_str).map(str::to_string)).collect();
    let mut groups: Vec<String> = vec![];
    for k in result(keys) {
        let Some(slug) = k.get("provider_slug").and_then(Value::as_str) else { continue };
        let g = arce_base::cloudflare::key_group(slug, &custom);
        if !groups.contains(&g) {
            groups.push(g);
        }
    }
    groups
}

/// The models of [group] asked through the gateway at [gateway] (its own address) with the Cloudflare token,
/// named `{group}/{model}` as the gateway provider keeps them.
async fn gateway_group_models(
    client: &reqwest::Client,
    gateway: &str,
    group: &str,
    route: &arce_base::cloudflare::Route,
    key: &str,
) -> Result<Vec<ListedModel>> {
    let mut url = format!("{}/{}", gateway.trim_end_matches('/'), route.models);
    if route.gemini {
        url.push_str("?pageSize=1000");
    }
    let resp = client
        .get(&url)
        .timeout(Duration::from_secs(30))
        .header(arce_base::cloudflare::KEY_HEADER, format!("Bearer {key}"))
        .send()
        .await
        .context("could not connect")?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        let hint = match arce_base::cloudflare::refused_hint(status, &text) {
            "" if matches!(status, 401 | 403) => arce_base::cloudflare::STORED_KEY_REFUSED,
            h => h,
        };
        let said = provider::provider_message(&text, 200).map(|m| format!(": {m}")).unwrap_or_default();
        bail!("HTTP {status}{said}{}", if hint.is_empty() { String::new() } else { format!(". {hint}") });
    }
    Ok(models_of_list(&text)?.into_iter().map(|(id, c, o)| (format!("{group}/{id}"), c, o)).collect())
}

/// What the Cloudflare API token of gateway provider [p] may do, asked of the API itself: each permission the
/// app uses, with why it is missing. Workers AI Read lists and runs Cloudflare's own models; AI Gateway Read
/// lists the provider keys stored in the gateway; AI Gateway Run sends through the gateway with those keys.
pub(crate) async fn cloudflare_access(p: &ProviderConfig, key: &str) -> Vec<(&'static str, Result<(), String>)> {
    use arce_base::cloudflare as cf;
    let Some(account) = cf::account_of(&p.base_url) else { return vec![] };
    let gateway = cf::gateway_of(&p.headers);
    let client = crate::llm::http_client(Duration::from_secs(15), concat!("arce-ai-cli/", env!("CARGO_PKG_VERSION")));
    let api = format!("https://api.cloudflare.com/client/v4/accounts/{account}");
    let checks = [
        (cf::PERM_WORKERS_AI_READ, format!("{api}/ai/models/search?per_page=1"), "authorization"),
        (cf::PERM_GATEWAY_READ, format!("{api}/ai-gateway/gateways/{gateway}/provider_configs?per_page=1"), "authorization"),
        (cf::PERM_GATEWAY_RUN, format!("https://gateway.ai.cloudflare.com/v1/{account}/{gateway}/compat/models"), "cf-aig-authorization"),
    ];
    let mut out = vec![];
    for (permission, url, header) in checks {
        let sent = client.get(&url).timeout(Duration::from_secs(30)).header(header, format!("Bearer {key}")).send().await;
        let result = match sent {
            Err(e) => Err(format!("could not connect: {}", e.without_url())),
            Ok(resp) => {
                let status = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                access_result(permission, &gateway, status, &body)
            }
        };
        out.push((permission, result));
    }
    out
}

/// One check of [cloudflare_access] from the answer [status]/[body].
fn access_result(permission: &str, gateway: &str, status: u16, body: &str) -> Result<(), String> {
    if arce_base::cloudflare::lacks_permission(status, body) {
        return Err(format!("the Cloudflare API token lacks {permission} (add it to the token in the Cloudflare dashboard)"));
    }
    if permission == arce_base::cloudflare::PERM_GATEWAY_READ && status == 404 {
        return Err(format!("no gateway {gateway} in this account (set the header cf-aig-gateway-id to the gateway's name)"));
    }
    // the gateway's own paths answer 404 for a path it does not route, after the token was accepted
    if (200..300).contains(&status) || (permission == arce_base::cloudflare::PERM_GATEWAY_RUN && status == 404) {
        Ok(())
    } else {
        let said = provider::provider_message(body, 200).map(|m| format!(": {m}")).unwrap_or_default();
        Err(format!("HTTP {status}{said}"))
    }
}

/// Prints [cloudflare_access] of [p] as one line per permission.
async fn print_cloudflare_access(p: &ProviderConfig, key: &str) {
    for (permission, result) in cloudflare_access(p, key).await {
        match result {
            Ok(()) => println!("{} {}: token has {permission}", green("✓"), p.id),
            Err(why) => println!("{} {}: {why}", red("✕"), p.id),
        }
    }
}

/// The models of Cloudflare's model search in its `openrouter` form (`{"data":[{"id":"@cf/...","context_length":...}]}`).
fn cloudflare_search_models(body: &str) -> Vec<ListedModel> {
    let Ok(v) = serde_json::from_str::<Value>(body) else { return vec![] };
    v.get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m.get("id").and_then(Value::as_str)?.to_string();
            let ctx = m.get("context_length").and_then(Value::as_u64);
            let out = m.get("top_provider").and_then(|t| t.get("max_completion_tokens")).and_then(Value::as_u64);
            Some((id, ctx, out))
        })
        .collect()
}

/// Whether Cloudflare's token check says the token is active (`{"success":true,"result":{"status":"active"}}`).
fn cloudflare_token_active(ok: bool, body: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(body) else { return false };
    ok && v.get("success").and_then(Value::as_bool) == Some(true)
        && v.get("result").and_then(|r| r.get("status")).and_then(Value::as_str) == Some("active")
}

fn secrets_cmd(action: &SecretsCmd, paths: &Paths, cwd: &std::path::Path) -> Result<()> {
    if let SecretsCmd::Backend = action {
        println!("{}", crate::secrets::checked_backend().as_str());
        return Ok(());
    }
    if let SecretsCmd::Model { state, id } = action {
        let on = manage::on_off(state)?;
        let id = id.to_lowercase();
        let doc = user_file_value(paths)?;
        let now: Vec<String> = doc
            .get("secrets_off_for_model")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let next = crate::secrets::switch_for_model(&now, &id, on);
        settings::persist(&paths.settings_file(), "secrets_off_for_model", json!(next))?;
        println!("{} {id}: {}", green("✓"), if on { "the model may use it" } else { "the model may not use it" });
        return Ok(());
    }
    let mut store = SecretStore::load(paths.secrets_file());
    match action {
        SecretsCmd::Set { id, host } => {
            let id = id.to_lowercase();
            if !crate::secrets::valid_id(&id) {
                bail!("use lowercase letters, digits and - _ . for the id");
            }
            let value = if std::io::stdin().is_terminal() {
                rpassword::prompt_password(format!("Value for {id} (not shown): "))?
            } else {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                s
            };
            let value = value.trim().to_string();
            if value.is_empty() {
                bail!("the value is empty");
            }
            store.put(&id, value, host);
            store.save()?;
            let place = match store.location(&id) {
                Some(Location::KeyStore) => "OS key store".to_string(),
                _ => paths.secrets_file().display().to_string(),
            };
            println!("{} Saved {id} ({})", green("✓"), faint(&place));
        }
        SecretsCmd::List => {
            let loaded = settings::load(paths, cwd)?;
            if store.items.is_empty() {
                println!("{}", muted("No secrets"));
            }
            for (id, s) in &store.items {
                let hosts = if s.hosts.is_empty() {
                    "(no hosts: a provider key goes to its endpoint, anything else cannot be used with http_request)".to_string()
                } else {
                    s.hosts.join(", ")
                };
                let state = match store.location(id) {
                    Some(Location::KeyStore) => green("value set (key store)"),
                    Some(Location::File) => green("value set (file)"),
                    None => red("no value"),
                };
                println!("{} {} {}", accent(&pad(id, 16)), state, faint(&hosts));
                let provider = loaded.settings.providers.iter().any(|p| p.key_id() == id);
                let mut all_hosts = s.hosts.clone();
                all_hosts.extend(loaded.settings.secret_hosts.get(id).cloned().unwrap_or_default());
                let off = loaded.settings.secrets_off_for_model.iter().any(|x| x == id);
                match crate::secrets::model_use(store.value(id).is_some(), provider, &all_hosts, off) {
                    Ok(how) => println!("    {} {}", green("usable"), faint(&how)),
                    Err(why) => println!("    {} {}", red("not usable"), faint(&why)),
                }
            }
        }
        SecretsCmd::Rm { id } => {
            if !store.remove(id)? {
                bail!("no secret {id}");
            }
            println!("{} Removed {id}", green("✓"));
        }
        SecretsCmd::Get { json, ids } => {
            if !json {
                bail!("secrets get prints values only as JSON: add --json");
            }
            let mut out = serde_json::Map::new();
            for id in ids {
                if let Some(v) = store.stored_value(id) {
                    out.insert(id.clone(), Value::String(v));
                }
            }
            println!("{}", Value::Object(out));
        }
        SecretsCmd::Backend | SecretsCmd::Model { .. } => {}
    }
    Ok(())
}

async fn doctor(paths: &Paths, cwd: &std::path::Path, ping: bool) -> Result<()> {
    let ok = |s: &str| println!("{} {s}", green("✓"));
    let warn = |s: &str| println!("{} {s}", crate::theme::amber("▲"));
    println!("{} {}", muted("Settings"), paths.settings_file().display());
    let loaded = match settings::load(paths, cwd) {
        Ok(l) => {
            ok("Settings loaded");
            l
        }
        Err(e) => {
            println!("{} {e:#}", red("✕"));
            return Ok(());
        }
    };
    for w in &loaded.warnings {
        warn(w);
    }
    let root = settings::project_root(cwd);
    println!("{} {} ({})", muted("Project"), root.display(), if loaded.trusted { "trusted" } else { "untrusted" });
    let store = SecretStore::load(paths.secrets_file());
    match crate::secrets::checked_backend() {
        crate::secrets::Backend::Keyring => ok("Secrets backend: keyring (OS key store; secrets.json keeps ids and hosts)"),
        crate::secrets::Backend::File => println!("{} Secrets backend: file (secrets.json)", muted("·")),
    }
    #[cfg(unix)]
    if let Ok(md) = std::fs::metadata(paths.secrets_file()) {
        use std::os::unix::fs::PermissionsExt;
        if md.permissions().mode() & 0o077 != 0 {
            warn("secrets.json is readable by others besides the owner (run chmod 600 on it)");
        } else {
            ok("secrets.json is readable by the owner only");
        }
    }
    println!("{} {}", muted("Model"), loaded.settings.model);
    if let Some(problem) = model_problem(&loaded.settings.model, &loaded.settings.providers) {
        println!("{} {problem}", red("✕"));
    }
    for p in &loaded.settings.providers {
        let key = if !p.api_key_env.is_empty() { std::env::var(&p.api_key_env).ok() } else { None }.or_else(|| store.value(p.key_id()));
        if key.is_some() {
            ok(&format!("{}: key set", p.id))
        } else {
            warn(&format!("{}: no key (ainum secrets set {})", p.id, p.id))
        }
        if ping {
            // a gateway's token is checked once per permission (the providers made from it share it)
            if p.is_cloudflare_gateway()
                && p.key_id() == p.id
                && let Some(k) = &key
            {
                print_cloudflare_access(p, k).await;
            }
            match fetch_models(p, key).await {
                Ok(list) => ok(&format!("{}: /models lists {}", p.id, list.len())),
                Err(e) => warn(&format!("{}: {e:#}", p.id)),
            }
        }
    }
    for s in &loaded.settings.mcp.servers {
        println!("{} MCP {}: {} {}", muted("·"), s.id, s.command, s.args.join(" "));
    }
    let sessions = session::list(&paths.sessions_dir());
    println!("{} {} ({})", muted("Sessions"), sessions.len(), paths.sessions_dir().display());
    Ok(())
}

/// Why the model in use [model] cannot be sent to (the same words a request fails with), or None when
/// its provider is among [providers].
pub(crate) fn model_problem(model: &str, providers: &[ProviderConfig]) -> Option<String> {
    let Some((pid, mid)) = provider::parse_ref(model) else {
        return Some(format!("model \"{model}\" is not in the form provider|model (set it with ainum config set model provider|model)"));
    };
    if arce_base::cloudflare::find(providers, pid, mid).is_some() {
        None
    } else {
        Some(format!("provider {pid} does not exist (add it with ainum providers add, or choose another model)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(text: &str) -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("config"), data_dir: dir.path().join("data") };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.settings_file(), text).unwrap();
        (dir, paths)
    }

    #[test]
    fn a_model_is_added_once_and_keeps_its_place() {
        let (_dir, paths) = temp_paths(
            "[[providers]]\nid = \"x\"\nbase_url = \"https://x.test/v1\"\nmodels = [{ id = \"a\", context_tokens = 5 }, { id = \"b\" }]\n",
        );
        let ids = || user_providers(&paths).unwrap()[0].models.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        assert_eq!(add_model(&paths, "x", "c", Some(10), None, None).unwrap(), "Added x|c");
        assert_eq!(add_model(&paths, "x", "c", Some(10), None, None).unwrap(), "x|c is already added");
        assert_eq!(add_model(&paths, "x", "a", None, None, None).unwrap(), "x|a is already added");
        assert_eq!(add_model(&paths, "x", "a", Some(9), None, None).unwrap(), "Updated x|a");
        assert_eq!(ids(), ["a", "b", "c"]);
        assert_eq!(user_providers(&paths).unwrap()[0].models[0].context_tokens, 9);
        assert!(add_model(&paths, "none", "a", None, None, None).is_err());
    }

    #[test]
    fn removing_a_provider_clears_the_default_model_that_names_it() {
        let file = |model: &str| {
            format!(
                "model = \"{model}\"\ntone = \"kept\"\n\n[[providers]]\nid = \"cf\"\nbase_url = \"https://x.test/v1\"\n\n[[providers]]\nid = \"cf--own\"\nbase_url = \"https://y.test/v1\"\n"
            )
        };
        for (model, cleared) in
            [("cf|m", true), ("cf--custom-heabsy|custom-heabsy/m", true), ("cf--own|m", false), ("cfx|m", false), ("other|m", false)]
        {
            let (_dir, paths) = temp_paths(&file(model));
            assert_eq!(remove_provider(&paths, "cf").unwrap(), Some(cleared.then(|| model.to_string())), "{model}");
            let now = user_file_value(&paths).unwrap();
            assert_eq!(now.get("model").and_then(Value::as_str), (!cleared).then_some(model), "{model}");
            assert_eq!(now["tone"], "kept");
            assert_eq!(remove_provider(&paths, "cf").unwrap(), None, "it is gone");
        }
    }

    #[test]
    fn the_access_check_names_the_missing_permission() {
        use arce_base::cloudflare::{PERM_GATEWAY_READ, PERM_GATEWAY_RUN, PERM_WORKERS_AI_READ};
        // the answers of a token with only Workers AI Read (2026-12-21)
        let read = access_result(
            PERM_GATEWAY_READ,
            "my-gateway",
            403,
            r#"{"errors":[{"code":7028,"message":"The token is not authorized for this request"}],"success":false}"#,
        );
        assert!(read.unwrap_err().contains("lacks Account > AI Gateway > Read"));
        let run =
            access_result(PERM_GATEWAY_RUN, "my-gateway", 401, r#"{"success":false,"error":[{"code":2009,"message":"Unauthorized"}]}"#);
        assert!(run.unwrap_err().contains("lacks Account > AI Gateway > Run"));
        assert!(access_result(PERM_WORKERS_AI_READ, "g", 200, "{}").is_ok());
        assert!(access_result(PERM_GATEWAY_RUN, "g", 404, "").is_ok());
        assert!(access_result(PERM_GATEWAY_READ, "nope", 404, "{}").unwrap_err().contains("no gateway nope"));
    }

    #[test]
    fn stored_keys_name_the_groups_and_gone_models_leave() {
        let keys = r#"{"result":[{"provider_slug":"groq","alias":"a"},{"provider_slug":"groq","alias":"b"},{"provider_slug":"heabsy"},{"provider_slug":"cerebras"}]}"#;
        let stored = key_groups(keys, r#"{"result":[{"slug":"heabsy"}]}"#);
        assert_eq!(stored, ["groq", "custom-heabsy", "cerebras"]);
        let saved: Vec<ModelConfig> = ["groq/old", "groq/now", "cerebras/unread", "custom-gone/m", "@cf/x/y", "openai/gpt-5", "plain"]
            .iter()
            .map(|id| ModelConfig { id: id.to_string(), ..Default::default() })
            .collect();
        let fetched = vec!["groq/now".to_string()];
        // cerebras could not be read: its models stay
        let read = vec!["groq".to_string(), "custom-heabsy".to_string()];
        assert_eq!(gone_models(&saved, &fetched, &(stored, read)), ["groq/old", "custom-gone/m"]);
    }

    #[test]
    fn doctor_names_a_model_whose_provider_is_gone() {
        let oa = ProviderConfig { id: "oa".into(), base_url: "https://api.openai.com/v1".into(), ..Default::default() };
        assert_eq!(model_problem("oa|gpt-5", std::slice::from_ref(&oa)), None);
        assert!(model_problem("gone|m", std::slice::from_ref(&oa)).unwrap().contains("provider gone does not exist"));
        assert!(model_problem("", &[oa]).unwrap().contains("not in the form"));
    }

    #[test]
    fn cloudflare_search_gives_ids_and_lengths() {
        let body = r#"{"data":[{"id":"@cf/openai/gpt-oss-120b","context_length":131072,"top_provider":{"max_completion_tokens":8192}},{"name":"no id"}]}"#;
        assert_eq!(cloudflare_search_models(body), vec![("@cf/openai/gpt-oss-120b".to_string(), Some(131072), Some(8192))]);
        assert!(cloudflare_search_models("{}").is_empty());
    }

    #[test]
    fn a_cloudflare_token_counts_only_when_the_check_says_active() {
        assert!(cloudflare_token_active(true, r#"{"success":true,"result":{"id":"x","status":"active"}}"#));
        assert!(!cloudflare_token_active(true, r#"{"success":true,"result":{"status":"disabled"}}"#));
        assert!(!cloudflare_token_active(false, r#"{"success":false,"errors":[{"code":1000}]}"#));
        assert!(!cloudflare_token_active(true, "not json"));
    }
}
