//! The two halves of the full screen talk through channels: the screen (this thread's event loop)
//! and the worker task that owns the [`Controller`].
//!
//! * [`TuiUi`] is the controller's `Ui`: every call becomes a [`UiEvent`] for the screen. Approval
//!   and questions block the controller (as they do in the line display) until the screen answers.
//! * [`Job`]s go to the worker, one at a time; each ends with a fresh [`Snapshot`] of everything the
//!   screen shows about the controller, so the screen never reads the controller itself.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_util::sync::CancellationToken;

use super::commands::{self, Cmd};
use super::transcript::Block;
use crate::agents;
use crate::controller::{Controller, Outcome, Start};
use crate::secrets::hosts;
use crate::session;
use crate::settings::{self, PermissionMode, Settings, UiExtras};
use crate::ui::{Approval, ApprovalRequest, Level, PlanItem, Question, RunMeter, Ui};

/// What the controller tells the screen.
pub enum UiEvent {
    ReplyStart,
    Text(String),
    Reasoning(String),
    ReasoningEnd(f64),
    ToolStart {
        name: String,
        summary: String,
    },
    ToolOutput {
        name: String,
        line: String,
    },
    ToolEnd {
        name: String,
        ok: bool,
        summary: String,
    },
    ToolDiff {
        name: String,
        diff: String,
    },
    Notice(Level, String),
    Status(Option<String>),
    Approve {
        req: ApprovalRequest,
        reply: Reply<Approval>,
    },
    Ask {
        q: Question,
        reply: Reply<Option<String>>,
    },
    Plan(Vec<PlanItem>),
    Shown(String),
    ReplyEnd {
        meter: RunMeter,
        ok: bool,
    },
    /// the model read the first n texts sent while the reply ran
    SteerRead(usize),
    /// a page the `show` tool made: its title and the address to open it at
    Page {
        title: String,
        address: String,
    },
}

/// The way back for a question the controller waits on.
pub struct Reply<T>(pub std_mpsc::Sender<T>);

impl<T> Reply<T> {
    pub fn send(&self, v: T) {
        let _ = self.0.send(v);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobEnd {
    /// a reply or command ended well
    Done,
    Cancelled,
    Failed,
}

pub enum AppEvent {
    Term(crossterm::event::Event),
    Ui(UiEvent),
    /// the worker finished a job
    JobDone {
        end: JobEnd,
        reply: bool,
    },
    Snapshot(Box<Snapshot>),
    /// the text a command printed
    System(String),
    /// a session was opened (resume) or started (new)
    Session {
        blocks: Vec<Block>,
        fresh: bool,
    },
    Sessions(Vec<session::Info>),
    Probe {
        id: String,
        result: Result<Probe, String>,
    },
    Files(Vec<String>),
    /// sharing: the state, what an action did, a new request
    Share(super::share::ShareEvent),
    /// `/update` installed a new version: start it on this session once nothing runs
    UpdateInstalled(std::path::PathBuf),
    /// SIGINT/SIGTERM from outside, or the worker ended
    Quit,
}

/// A provider's `/models` answer.
#[derive(Clone, Debug)]
pub struct Probe {
    pub millis: u128,
    pub models: Vec<(String, Option<u64>, Option<u64>)>,
}

pub struct TuiUi {
    tx: UnboundedSender<AppEvent>,
}

impl TuiUi {
    pub fn new(tx: UnboundedSender<AppEvent>) -> TuiUi {
        TuiUi { tx }
    }

    fn emit(&self, e: UiEvent) {
        let _ = self.tx.send(AppEvent::Ui(e));
    }
}

impl Ui for TuiUi {
    fn interactive(&self) -> bool {
        true
    }
    fn reply_start(&self) {
        self.emit(UiEvent::ReplyStart);
    }
    fn text(&self, s: &str) {
        self.emit(UiEvent::Text(s.to_string()));
    }
    fn reasoning(&self, s: &str) {
        self.emit(UiEvent::Reasoning(s.to_string()));
    }
    fn reasoning_end(&self, secs: f64) {
        self.emit(UiEvent::ReasoningEnd(secs));
    }
    fn tool_start(&self, name: &str, summary: &str) {
        self.emit(UiEvent::ToolStart { name: name.into(), summary: summary.into() });
    }
    fn tool_output(&self, name: &str, line: &str) {
        self.emit(UiEvent::ToolOutput { name: name.into(), line: line.into() });
    }
    fn tool_end(&self, name: &str, ok: bool, summary: &str) {
        self.emit(UiEvent::ToolEnd { name: name.into(), ok, summary: summary.into() });
    }
    fn tool_diff(&self, name: &str, diff: &str) {
        self.emit(UiEvent::ToolDiff { name: name.into(), diff: diff.into() });
    }
    fn notice(&self, level: Level, msg: &str) {
        self.emit(UiEvent::Notice(level, msg.into()));
    }
    fn status(&self, msg: Option<&str>) {
        self.emit(UiEvent::Status(msg.map(str::to_string)));
    }
    fn approve(&self, req: &ApprovalRequest) -> Approval {
        let (tx, rx) = std_mpsc::channel();
        let copy = ApprovalRequest {
            tool: req.tool.clone(),
            title: req.title.clone(),
            detail: req.detail.clone(),
            reason: req.reason.clone(),
            can_remember: req.can_remember,
            kind: req.kind,
            outside: req.outside,
            secret: req.secret,
            always: req.always.clone(),
        };
        self.emit(UiEvent::Approve { req: copy, reply: Reply(tx) });
        // the screen is gone (it quit): the safe answer is no
        rx.recv().unwrap_or(Approval::No(None))
    }
    fn ask(&self, q: &Question) -> Option<String> {
        let (tx, rx) = std_mpsc::channel();
        self.emit(UiEvent::Ask { q: q.clone(), reply: Reply(tx) });
        rx.recv().unwrap_or(None)
    }
    fn plan(&self, items: &[PlanItem]) {
        self.emit(UiEvent::Plan(items.to_vec()));
    }
    fn shown(&self, markdown: &str) {
        self.emit(UiEvent::Shown(markdown.into()));
    }
    fn reply_end(&self, meter: &RunMeter, ok: bool) {
        self.emit(UiEvent::ReplyEnd { meter: meter.clone(), ok });
    }
    fn steered(&self, count: usize) {
        self.emit(UiEvent::SteerRead(count));
    }
    fn page(&self, title: &str, path: &str, url: Option<&str>) {
        let address = crate::tools::show::address((!path.is_empty()).then(|| std::path::Path::new(path)), url);
        self.emit(UiEvent::Page { title: title.into(), address });
    }
}

/// Where a setting is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    User,
    Project,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::User => "user",
            Scope::Project => "project",
        }
    }
}

pub enum Job {
    Send {
        text: String,
        cancel: CancellationToken,
    },
    Slash {
        text: String,
        cancel: CancellationToken,
    },
    Shell {
        cmd: String,
        cancel: CancellationToken,
    },
    /// use this model; [save] also writes it as the default
    SetModel {
        model: String,
        save: bool,
    },
    SetMode(PermissionMode),
    SetEffort(&'static str),
    SetSetting {
        key: String,
        value: Value,
        scope: Scope,
    },
    Resume(String),
    /// re-read providers (and the secret store) after the screen changed them
    ReloadProviders,
    /// the tool is asked about again
    Revoke(String),
    /// what "always" saved is taken out of the user's settings file
    RemoveSaved(String),
    Quit,
}

#[derive(Clone, Debug)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub context: u32,
    pub max_output: u32,
}

#[derive(Clone, Debug, Default)]
pub struct ProviderInfo {
    pub id: String,
    pub label: String,
    /// The provider whose key this one uses: its own id, or the gateway it was split from.
    pub key_id: String,
    /// Split from a gateway when the settings were loaded: picked from, never edited.
    pub derived: bool,
    /// With [Self::derived]: the part in front of its models' names (`openai/`, `@cf/`).
    pub split_prefix: String,
    pub base_url: String,
    pub has_key: bool,
    pub local: bool,
    pub demo: bool,
    pub models: Vec<ModelInfo>,
}

/// What the model list shows of a model besides its name (from the settings, or guessed from its name).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelTraits {
    /// It takes images.
    pub images: bool,
    /// Tools go as function calls (false: in the text form).
    pub native_tools: bool,
    /// Thinking is asked for in one of the known forms.
    pub thinking: bool,
}

/// What the screen knows of the controller. Plain data: nothing secret (no key values).
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub model: String,
    pub model_local: bool,
    pub mode: PermissionMode,
    pub agent: String,
    pub session_id: String,
    pub session_title: String,
    pub history_len: usize,
    pub cwd: PathBuf,
    pub branch: Option<String>,
    /// (estimated tokens of the next request, context window; 0 when unknown)
    pub context: Option<(u64, u64)>,
    pub providers: Vec<ProviderInfo>,
    pub allow: Vec<String>,
    pub ask: Vec<String>,
    pub deny: Vec<String>,
    pub roots: Vec<String>,
    pub approved: Vec<String>,
    /// what "always" saved in the user's settings file (allow rules, and trusted MCP tools by full name)
    pub saved: Vec<String>,
    pub settings: Box<Settings>,
    pub extras: UiExtras,
    pub share_settings: settings::ShareSettings,
    pub trusted: bool,
    pub user_file: PathBuf,
    pub project_file: PathBuf,
    pub data_dir: PathBuf,
    pub mcp: Vec<(String, usize)>,
    pub last_meter: String,
    pub instructions: Vec<String>,
    pub recent_models: Vec<String>,
    pub custom_commands: Vec<(String, String)>,
    /// The app's choices of which providers and models are offered (有効 / 一覧に出す).
    pub listed: settings::GuiChoices,
    /// What each configured model (`provider|model`) can do, for the model list's badges.
    pub traits: HashMap<String, ModelTraits>,
    /// What `ainum providers check` found of each model (`provider|model`), while it is believed.
    pub marks: HashMap<String, crate::cli::marks::Mark>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot {
            model: "demo|arce-demo".into(),
            model_local: true,
            mode: PermissionMode::Ask,
            agent: "auto".into(),
            session_id: String::new(),
            session_title: String::new(),
            history_len: 0,
            cwd: PathBuf::from("."),
            branch: None,
            context: None,
            providers: vec![],
            allow: vec![],
            ask: vec![],
            deny: vec![],
            roots: vec![],
            approved: vec![],
            saved: vec![],
            settings: Box::default(),
            extras: UiExtras::default(),
            share_settings: settings::ShareSettings::default(),
            trusted: false,
            user_file: PathBuf::new(),
            project_file: PathBuf::new(),
            data_dir: PathBuf::new(),
            mcp: vec![],
            last_meter: String::new(),
            instructions: vec![],
            recent_models: vec![],
            custom_commands: vec![],
            listed: settings::GuiChoices::default(),
            traits: HashMap::new(),
            marks: HashMap::new(),
        }
    }
}

/// The branch name from `.git/HEAD` (also when `.git` is a file pointing elsewhere): no process is run.
pub fn git_branch(root: &std::path::Path) -> Option<String> {
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_file() {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let p = text.trim().strip_prefix("gitdir:")?.trim().to_string();
        let p = PathBuf::from(p);
        if p.is_absolute() { p } else { root.join(p) }
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: refs/heads/") {
        Some(b) => Some(b.to_string()),
        None if head.len() >= 7 => Some(head.chars().take(7).collect()),
        None => None,
    }
}

fn recent_file(c: &Controller) -> PathBuf {
    c.paths.data_dir.join("recent_models.json")
}

pub fn load_recent(path: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn remember_model(c: &Controller, model: &str) {
    let path = recent_file(c);
    let mut list = load_recent(&path);
    list.retain(|m| m != model);
    list.insert(0, model.to_string());
    list.truncate(10);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, serde_json::to_string(&list).unwrap_or_default());
}

impl Snapshot {
    pub fn of(c: &Controller) -> Snapshot {
        let providers: Vec<ProviderInfo> = c
            .providers()
            .iter()
            .map(|p| ProviderInfo {
                id: p.id.clone(),
                label: p.label().to_string(),
                key_id: p.key_id().to_string(),
                derived: p.is_derived(),
                split_prefix: p.split_prefix.clone(),
                base_url: p.base_url.clone(),
                has_key: p.id == "demo" || c.api_key(p).is_some(),
                local: p.id == "demo" || is_local(&p.base_url),
                demo: p.id == "demo",
                models: p
                    .models
                    .iter()
                    .map(|m| ModelInfo {
                        id: m.id.clone(),
                        name: m.name.clone(),
                        context: m.context_tokens,
                        max_output: m.max_output_tokens,
                    })
                    .collect(),
            })
            .collect();
        let model_local =
            c.settings.model.split_once('|').and_then(|(pid, _)| providers.iter().find(|p| p.id == pid)).is_some_and(|p| p.local);
        let agent = c.last_agent.unwrap_or(&agents::CODING);
        Snapshot {
            model: c.settings.model.clone(),
            model_local,
            mode: c.perms.mode,
            agent: c.last_agent.map_or(c.settings.agent.clone(), |a| a.id.to_string()),
            session_id: c.session.id.clone(),
            session_title: c.session.title.clone(),
            history_len: c.session.history.len(),
            cwd: c.cwd.clone(),
            branch: git_branch(&c.root),
            context: c.context_usage(agent, ""),
            providers,
            allow: c.perms.allow.iter().map(|r| r.text.clone()).collect(),
            ask: c.perms.ask.iter().map(|r| r.text.clone()).collect(),
            deny: c.perms.deny.iter().map(|r| r.text.clone()).collect(),
            roots: c.perms.roots.iter().map(|p| p.display().to_string()).collect(),
            approved: {
                let mut v: Vec<String> = c.perms.approved.iter().cloned().collect();
                v.sort();
                v
            },
            saved: crate::saved_rules::listed(&c.paths.settings_file()),
            settings: Box::new(c.settings.clone()),
            extras: settings::ui_extras(&c.paths, &c.cwd),
            share_settings: settings::ShareSettings::load(&c.paths),
            trusted: settings::is_trusted(&c.paths, &c.root),
            user_file: c.paths.settings_file(),
            project_file: crate::settings::project_settings_file(&c.root),
            data_dir: c.paths.data_dir.clone(),
            mcp: c.mcp.clients.iter().map(|m| (m.id.clone(), m.tools.len())).collect(),
            last_meter: c.last_meter.as_ref().map(|m| m.line()).unwrap_or_default(),
            instructions: c.instructions.iter().map(|(p, _)| crate::tools::shown_path(&c.cwd, p)).collect(),
            recent_models: load_recent(&recent_file(c)),
            custom_commands: crate::app::custom_commands(&c.paths, &c.root).into_iter().map(|(n, _, d)| (n, d)).collect(),
            listed: c.gui.clone(),
            traits: c
                .providers()
                .iter()
                .flat_map(|p| {
                    p.models.iter().map(|m| {
                        let traits = ModelTraits {
                            images: m.supports_images(),
                            native_tools: p.uses_native_tools_for(&m.id),
                            thinking: m.thinking.format != crate::provider::ThinkingFormat::None,
                        };
                        (format!("{}|{}", p.id, m.id), traits)
                    })
                })
                .collect(),
            marks: crate::cli::marks::load(
                &crate::cli::marks::file(&c.paths),
                crate::cli::marks::now_ms(),
                crate::cli::marks::trust_days(&c.paths),
            )
            .into_iter()
            .collect(),
        }
    }
}

fn is_local(base_url: &str) -> bool {
    reqwest::Url::parse(base_url).ok().and_then(|u| u.host_str().map(|h| hosts::is_private(h.trim_matches(['[', ']'])))).unwrap_or(false)
}

fn end_of(o: &Outcome) -> JobEnd {
    match o {
        Outcome::Done => JobEnd::Done,
        Outcome::Cancelled => JobEnd::Cancelled,
        Outcome::Failed(_) => JobEnd::Failed,
    }
}

/// The worker: runs jobs in order against the controller. Ends on `Job::Quit` or when the screen goes.
pub async fn worker(mut c: Controller, mut jobs: UnboundedReceiver<Job>, tx: UnboundedSender<AppEvent>) {
    let _ = tx.send(AppEvent::Snapshot(Box::new(Snapshot::of(&c))));
    if let Some(note) = c.session.cut_off_note() {
        c.ui.notice(Level::Warn, &note);
    }
    while let Some(job) = jobs.recv().await {
        let mut reply = false;
        let mut end = JobEnd::Done;
        let mut quit = false;
        match job {
            Job::Send { text, cancel } => {
                reply = true;
                end = end_of(&c.send(&text, cancel).await);
            }
            Job::Slash { text, cancel } => match commands::run(&mut c, &text, &cancel).await {
                Ok(Cmd::Text(s)) => {
                    let _ = tx.send(AppEvent::System(s));
                }
                Ok(Cmd::Quiet) => {}
                Ok(Cmd::Exit) => quit = true,
                Ok(Cmd::Restart { text, program }) => {
                    let _ = tx.send(AppEvent::System(text));
                    let _ = tx.send(AppEvent::UpdateInstalled(program));
                }
                Ok(Cmd::Send(msg)) => {
                    reply = true;
                    end = end_of(&c.send(&msg, cancel).await);
                    c.reload_instructions();
                }
                Ok(Cmd::Retry) => {
                    reply = true;
                    end = end_of(&c.start(Start::Regenerate, cancel).await);
                }
                Ok(Cmd::Continue) => {
                    reply = true;
                    end = end_of(&c.start(Start::Continue, cancel).await);
                }
                Ok(Cmd::NewSession) => {
                    let _ = tx.send(AppEvent::Session { blocks: vec![], fresh: true });
                }
                Ok(Cmd::Resumed) => {
                    let _ = tx.send(AppEvent::Session { blocks: commands::history_blocks(&c.session.history), fresh: false });
                    if let Some(note) = c.session.cut_off_note() {
                        c.ui.notice(Level::Warn, &note);
                    }
                }
                Err(e) => {
                    end = JobEnd::Failed;
                    c.ui.notice(Level::Error, &format!("{e:#}"));
                }
            },
            Job::Shell { cmd, cancel } => {
                let out = commands::shell(&mut c, &cmd, &cancel).await;
                let _ = tx.send(AppEvent::System(out));
            }
            Job::SetModel { model, save } => match c.resolve(&model) {
                Ok(_) => {
                    c.settings.model = model.clone();
                    remember_model(&c, &model);
                    let mut msg = format!("Model → {model}");
                    if save {
                        match settings::persist(&c.paths.settings_file(), "model", Value::String(model.clone())) {
                            Ok(()) => msg.push_str(" (set as default)"),
                            Err(e) => {
                                end = JobEnd::Failed;
                                c.ui.notice(Level::Error, &format!("Could not save as the default: {e:#}"));
                            }
                        }
                    } else {
                        msg.push_str(" (for this run only)");
                    }
                    let _ = tx.send(AppEvent::System(msg));
                }
                Err(e) => {
                    end = JobEnd::Failed;
                    c.ui.notice(Level::Error, &e);
                }
            },
            Job::SetMode(m) => {
                c.set_mode(m);
                c.settings.mode = m;
            }
            Job::SetEffort(step) => {
                crate::effort::set(&mut c.settings, step);
            }
            Job::SetSetting { key, value, scope } => match apply_setting(&mut c, &key, value, scope) {
                Ok(msg) => {
                    let _ = tx.send(AppEvent::System(msg));
                }
                Err(e) => {
                    end = JobEnd::Failed;
                    c.ui.notice(Level::Error, &format!("{e:#}"));
                }
            },
            Job::Resume(id) => match session::Session::open(&c.paths.sessions_dir(), &id) {
                Ok(s) => {
                    c.session = s;
                    let _ = tx.send(AppEvent::Session { blocks: commands::history_blocks(&c.session.history), fresh: false });
                    if let Some(note) = c.session.cut_off_note() {
                        c.ui.notice(Level::Warn, &note);
                    }
                }
                Err(e) => {
                    end = JobEnd::Failed;
                    c.ui.notice(Level::Error, &format!("{e:#}"));
                }
            },
            Job::ReloadProviders => match settings::load(&c.paths, &c.cwd) {
                Ok(l) => {
                    c.settings.providers = l.settings.providers;
                    c.store = crate::secrets::SecretStore::load(c.paths.secrets_file());
                    c.reload_extras();
                }
                Err(e) => {
                    end = JobEnd::Failed;
                    c.ui.notice(Level::Error, &format!("{e:#}"));
                }
            },
            Job::Revoke(tool) => {
                c.perms.approved.remove(&tool);
            }
            Job::RemoveSaved(entry) => match crate::saved_rules::remove(&c.paths.settings_file(), &entry, &mut c.perms) {
                Ok(said) => {
                    let _ = tx.send(AppEvent::System(said));
                }
                Err(e) => {
                    end = JobEnd::Failed;
                    c.ui.notice(Level::Error, &format!("{e:#}"));
                }
            },
            Job::Quit => quit = true,
        }
        let _ = tx.send(AppEvent::Snapshot(Box::new(Snapshot::of(&c))));
        let _ = tx.send(AppEvent::JobDone { end, reply });
        if quit {
            break;
        }
    }
    let _ = tx.send(AppEvent::Quit);
}

/// Writes one setting to the user's or the project's file and applies it to the running session.
/// A project that is not trusted does not get settings that set destinations or commands.
pub fn apply_setting(c: &mut Controller, key: &str, value: Value, scope: Scope) -> anyhow::Result<String> {
    let trusted = settings::is_trusted(&c.paths, &c.root);
    let file = match scope {
        Scope::User => c.paths.settings_file(),
        Scope::Project => crate::settings::project_settings_file(&c.root),
    };
    check_scope(key, scope, trusted)?;
    if value.is_null() {
        return reset_setting(c, key, scope, &file);
    }
    if settings::is_share_key(key) {
        settings::set_share_value(&c.paths, key, value.clone())?;
        return Ok(format!("{key} = {value} (written to the user settings file)"));
    }
    if settings::is_cli_only(key) {
        if !value.is_boolean() {
            anyhow::bail!("{key} must be true or false");
        }
        settings::persist(&file, key, value.clone())?;
        return Ok(format!("{key} = {value} (written to the {} settings file)", scope.label()));
    }
    let next = settings::set_json(&c.settings, key, value.clone())?;
    settings::persist(&file, key, value.clone())?;
    c.settings = next;
    c.reload_extras();
    if key == "mode" {
        c.perms.mode = c.settings.mode;
    }
    if key.starts_with("ui.theme") {
        return Ok(format!("{key} = {value} (written to the {} settings. Colors change from the next start)", scope.label()));
    }
    Ok(format!("{key} = {value} (written to the {} settings)", scope.label()))
}

/// [apply_setting] with no value: [key] is taken out of [file] (a sharing setting: out of the user's file), so the
/// next file down, or the default, applies.
fn reset_setting(c: &mut Controller, key: &str, scope: Scope, file: &std::path::Path) -> anyhow::Result<String> {
    if settings::is_share_key(key) {
        settings::unset_path(&c.paths.settings_file(), key)?;
        return Ok(format!("{key} is back to its default (removed from the user settings file)"));
    }
    settings::unset_path(file, key)?;
    if !settings::is_cli_only(key) {
        let loaded = settings::load(&c.paths, &c.cwd)?;
        let now = settings::get_value(&loaded.settings, key).unwrap_or(Value::Null);
        c.settings = settings::set_json(&c.settings, key, now)?;
        c.reload_extras();
        if key == "mode" {
            c.perms.mode = c.settings.mode;
        }
    }
    Ok(format!("{key} was removed from the {} settings file", scope.label()))
}

/// Refuses a write the trust rules do not allow: an untrusted project's file may not set what the
/// shared policy blocks (destinations, permissions, hooks, MCP, search, secrets).
pub fn check_scope(key: &str, scope: Scope, project_trusted: bool) -> anyhow::Result<()> {
    if scope == Scope::Project && settings::is_share_key(key) {
        anyhow::bail!("{key} can only be written to the user settings file (project settings cannot control sharing)");
    }
    if scope == Scope::Project && settings::is_user_file_only(key) {
        anyhow::bail!("{key} is read only from the user settings file, so it cannot be written to the project's");
    }
    if scope == Scope::Project && !project_trusted {
        let top = key.split('.').next().unwrap_or(key);
        if settings::UNTRUSTED_BLOCKED.contains(&top) {
            anyhow::bail!(
                "{key} cannot be written to an untrusted project (it sets destinations or what runs. Trust the project with `ainum trust`)"
            );
        }
    }
    Ok(())
}

/// Spawns a task that asks a provider for its `/models`. A Cloudflare gateway provider is refreshed instead
/// ([`crate::cli::refresh_cloudflare`]): the models it no longer offers leave the user's file ([paths]).
pub fn probe_provider(
    tx: UnboundedSender<AppEvent>,
    p: crate::provider::ProviderConfig,
    key: Option<String>,
    paths: crate::settings::Paths,
) {
    tokio::spawn(async move {
        let started = std::time::Instant::now();
        let fetch = async {
            if p.is_cloudflare_gateway() {
                crate::cli::refresh_cloudflare(&paths, &p, key).await.map(|(list, _)| list.models)
            } else {
                crate::cli::fetch_models(&p, key).await
            }
        };
        let result = tokio::time::timeout(Duration::from_secs(40), fetch).await;
        let result = match result {
            Ok(Ok(models)) => Ok(Probe { millis: started.elapsed().as_millis(), models }),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(_) => Err("Timed out (40s)".into()),
        };
        let _ = tx.send(AppEvent::Probe { id: p.id.clone(), result });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_untrusted_project_cannot_set_destinations_or_commands() {
        for key in ["providers", "permissions.allow", "hooks", "mcp.lazy_threshold", "search.enabled", "fallback"] {
            assert!(check_scope(key, Scope::Project, false).is_err(), "{key}");
            assert!(check_scope(key, Scope::Project, true).is_ok(), "{key}");
            assert!(check_scope(key, Scope::User, false).is_ok(), "{key}");
        }
        assert!(check_scope("tone", Scope::Project, false).is_ok());
        assert!(check_scope("ui.tui", Scope::Project, false).is_ok());
        for key in ["title.auto", "title.model", "agent_auto", "search.order"] {
            assert!(check_scope(key, Scope::Project, true).is_err(), "{key} is read from the user's file only");
            assert!(check_scope(key, Scope::User, false).is_ok(), "{key}");
        }
    }

    #[tokio::test]
    async fn no_value_takes_the_key_out_of_the_file_and_the_next_one_down_applies() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::settings::Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.settings_file(), "tone = \"user\"\n[limits]\nmax_tool_rounds = 9\n[share]\ncap_concurrency = 2\n").unwrap();
        let proj = dir.path().join("proj");
        std::fs::create_dir_all(proj.join(".ainum")).unwrap();
        std::fs::write(proj.join(".ainum/settings.toml"), "tone = \"project\"\n").unwrap();
        let opt = crate::app::Options { cwd: Some(proj.clone()), no_session: true, ..Default::default() };
        let mut c = crate::app::build_with(
            paths.clone(),
            &opt,
            |_| -> std::sync::Arc<dyn Ui> { std::sync::Arc::new(crate::ui::JsonUi::new(false)) },
            None,
        )
        .await
        .unwrap();
        assert_eq!((c.settings.tone.as_str(), c.settings.limits.max_tool_rounds), ("project", 9));
        apply_setting(&mut c, "limits.max_tool_rounds", Value::Null, Scope::User).unwrap();
        assert_eq!(c.settings.limits.max_tool_rounds, Settings::default().limits.max_tool_rounds, "back to the default");
        apply_setting(&mut c, "tone", Value::Null, Scope::Project).unwrap();
        assert_eq!(c.settings.tone, "user", "the user's file applies again");
        apply_setting(&mut c, "share.cap_concurrency", Value::Null, Scope::User).unwrap();
        let text = std::fs::read_to_string(paths.settings_file()).unwrap();
        assert!(!text.contains("max_tool_rounds") && !text.contains("cap_concurrency") && text.contains("tone"), "{text}");
        assert!(!std::fs::read_to_string(proj.join(".ainum/settings.toml")).unwrap().contains("tone"));
    }

    #[test]
    fn the_branch_comes_from_head_without_running_git() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".git/HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        assert_eq!(git_branch(dir.path()).as_deref(), Some("feature/x"));
        std::fs::write(dir.path().join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(git_branch(dir.path()).as_deref(), Some("0123456"));
        // a worktree: .git is a file naming the real directory
        let wt = tempfile::tempdir().unwrap();
        let real = dir.path().join(".git");
        std::fs::write(wt.path().join(".git"), format!("gitdir: {}\n", real.display())).unwrap();
        std::fs::write(real.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(git_branch(wt.path()).as_deref(), Some("main"));
        assert_eq!(git_branch(std::path::Path::new("/nonexistent-dir-for-test")), None);
    }

    #[test]
    fn local_providers_are_found_by_their_address() {
        assert!(is_local("http://127.0.0.1:11434/v1"));
        assert!(is_local("http://localhost:8080/v1"));
        assert!(!is_local("https://api.openai.com/v1"));
    }

    #[test]
    fn approvals_block_until_answered_and_say_no_when_the_screen_is_gone() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ui = std::sync::Arc::new(TuiUi::new(tx));
        let req = ApprovalRequest {
            tool: "run_command".into(),
            title: "$ ls".into(),
            detail: String::new(),
            reason: String::new(),
            can_remember: false,
            kind: crate::permissions::ToolKind::Command,
            outside: false,
            secret: false,
            always: None,
        };
        let ui2 = ui.clone();
        let h = std::thread::spawn(move || ui2.approve(&req));
        let AppEvent::Ui(UiEvent::Approve { reply, .. }) = rx.blocking_recv().unwrap() else { panic!("not an approval") };
        reply.send(Approval::Yes);
        assert_eq!(h.join().unwrap(), Approval::Yes);
        // the answer channel dropped without an answer: no
        let req2 = ApprovalRequest {
            tool: "write_file".into(),
            title: String::new(),
            detail: String::new(),
            reason: String::new(),
            can_remember: true,
            kind: crate::permissions::ToolKind::Write,
            outside: false,
            secret: false,
            always: None,
        };
        let ui3 = ui.clone();
        let h = std::thread::spawn(move || ui3.approve(&req2));
        let ev = rx.blocking_recv().unwrap();
        drop(ev);
        assert_eq!(h.join().unwrap(), Approval::No(None));
    }
}
