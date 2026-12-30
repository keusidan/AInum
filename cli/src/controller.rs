//! One conversation: a message in, a reply out, with the tools in between.
//!
//! A reply is a loop: build the request (the agent, the prompt, the tools), make room when the
//! conversation would not fit, send it (switching to a fallback model only before the first word),
//! stream the answer, and when the model calls tools, check and run them and go round again. A tool
//! call that cannot be used is not an error: the model is told why and writes it again. The same
//! call with the same arguments too many times in a row stops the reply.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use base64::Engine;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::agents::{self, Agent};
use crate::compaction::{self, FEEDBACK_PREFIX};
use crate::delegation;
use crate::hooks;
use crate::llm::{self, ChatRequest, Completion, Message, ProviderError, StreamEvent, ToolCall, ToolSpec};
use crate::mcp;
use crate::on_demand;
use crate::permissions::{Decision, PermissionState, ToolKind};
use crate::prompt;
use crate::provider::{self, ModelConfig, ProviderConfig, ThinkingFormat, parse_ref};
use crate::secrets::SecretStore;
use crate::session::{self, Session};
use crate::settings::{self, Paths, Settings};
use crate::tools::{self, Book, BookEntry, Env, Prepared};
use crate::ui::{Approval, ApprovalRequest, Level, PlanItem, RunMeter, Ui};

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Cancelled,
    Failed(String),
}

/// How a reply starts.
pub enum Start<'a> {
    /// a new message from the user, with images (`data:` URLs) besides the ones its `@path`s attach
    Send { input: &'a str, images: Vec<String> },
    /// the last reply dropped (everything after the last message the user wrote) and written again
    Regenerate,
    /// the model goes on from where its last reply stopped
    Continue,
}

/// Texts the user sends while a reply runs. The model reads them at the next break between two
/// tool rounds, or before the reply would end.
#[derive(Clone, Default)]
pub struct Steer(Arc<Mutex<Vec<String>>>);

impl Steer {
    pub fn push(&self, text: String) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).push(text);
    }

    /// The texts waiting, and the queue emptied.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|p| p.into_inner()))
    }
}

/// What the model is told when its reply was cut off at the output limit.
const LENGTH_CONTINUE: &str = "The previous response was truncated due to length limits. Please continue exactly from where you stopped, without repeating the text you already wrote.";

/// What the model is told when the user asks it to go on with its last reply.
const CONTINUE_REPLY: &str =
    "[from the app] Continue your previous reply exactly from where it stopped, without repeating the text you already wrote.";

/// Where the last message the user wrote is (not one the app added: feedback, a request to go on).
fn last_user_message(history: &[Message]) -> Option<usize> {
    history.iter().rposition(|m| match m {
        Message::User { content, .. } => !content.starts_with(FEEDBACK_PREFIX) && content != LENGTH_CONTINUE,
        _ => false,
    })
}

pub struct Controller {
    pub settings: Settings,
    pub paths: Paths,
    pub cwd: PathBuf,
    pub root: PathBuf,
    pub is_git: bool,
    pub store: SecretStore,
    pub client: reqwest::Client,
    pub session: Session,
    pub perms: PermissionState,
    /// the MCP servers (shared with the other sessions of an app-server)
    pub mcp: Arc<mcp::Manager>,
    pub ui: Arc<dyn Ui>,
    /// what the user sent while the reply runs
    pub steer: Steer,
    pub last_agent: Option<&'static Agent>,
    pub delegated: delegation::Store,
    /// providers whose cache key was refused this session
    pub cache_refused: HashSet<String>,
    pub last_meter: Option<RunMeter>,
    pub instructions: Vec<(PathBuf, String)>,
    /// what the app's tools read besides the settings (see [`Controller::reload_extras`])
    pub extras: tools::Extras,
    /// the app's switches for model-written titles and the model-based agent choice
    pub gui: settings::GuiChoices,
    /// a model-written title waits until after the turn's end has been announced ([`Controller::write_title`]
    /// is then called by whoever announces it); false: the reply writes it itself before it returns
    pub defer_title: bool,
    /// the first reply of the session, waiting for a model-written title
    pub pending_title: Option<PendingTitle>,
    /// how long the model has thought in the reply that runs, in seconds
    pub thinking_secs: f64,
    /// the model the reply that runs asked last (`provider|model`); empty before its first request
    pub answering: String,
    /// the model the conversation keeps, as the app said when it started the turn (`provider|model`, or
    /// None when it follows the model in use); not set: nobody said (a reply in the terminal). Goes into
    /// the reply's record ([session::ReplyRecord::model_ref]).
    pub keep_model: Option<Option<String>>,
}

/// The question an `ask_user` call asks: `question` (or `title`, the app's name for it), the choices
/// (blank ones and repeats left out), `multi_select`, and `allow_free_input` (taken when not given).
pub fn question_of(args: &Map<String, Value>) -> crate::ui::Question {
    let text = ["question", "title"].iter().find_map(|k| args.get(*k).and_then(Value::as_str).filter(|t| !t.trim().is_empty()));
    let mut options: Vec<String> = vec![];
    for o in args.get("options").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        let o = o.trim().to_string();
        if !o.is_empty() && !options.contains(&o) {
            options.push(o);
        }
    }
    crate::ui::Question {
        question: text.unwrap_or("").to_string(),
        options,
        multi_select: args.get("multi_select").and_then(Value::as_bool).unwrap_or(false),
        allow_free_input: args.get("allow_free_input").and_then(Value::as_bool).unwrap_or(true),
    }
}

/// What the planner is told after a `delegate` round besides the results: what to do next after an
/// investigation, and that it asked for more workers ([asked]) than the setting allows ([max_workers]).
pub fn round_note(investigate: bool, investigate_first: bool, asked: Option<usize>, max_workers: usize, stopped: bool) -> String {
    let mut out = String::new();
    if let Some(n) = asked.filter(|n| *n > max_workers) {
        out.push_str(&format!(
            "\nYou asked for {n} workers; the setting allows {max_workers} (coding.max_workers). If the work needs more, propose it to the user: they can raise it in the settings.\n"
        ));
    }
    if investigate && !stopped {
        out.push_str(if investigate_first {
            "\nNothing is built yet. Now combine these reports into the design and show it to the user: the diagram, what each part does, the risks, and the number of workers. Then ask with ask_user whether to build it (for example Build it / Change the design, with free input) and wait. If they want changes, revise and investigate again; if they approve, call delegate with phase \"build\" and the same task ids. The user already sees the reports: do not copy them.\n"
        } else {
            "\nNothing is built yet. Read the reports and build with phase \"build\" and the same task ids.\n"
        });
    }
    out
}

/// What a model-written title is made from: the first message, the first reply, and the model that wrote it.
#[derive(Clone, Debug)]
pub struct PendingTitle {
    pub question: String,
    pub answer: String,
    pub model: String,
}

/// What the app's tools read: the settings, the user's own settings file, the working folder, the
/// session's own folder for pages (`<sessions>/<id>/pages`) and the secrets.
pub fn load_extras(settings: &Settings, paths: &Paths, cwd: &Path, session: &Session, store: &SecretStore) -> tools::Extras {
    let file = paths.settings_file();
    let user_doc = settings::read_toml(&file).ok().flatten().unwrap_or(Value::Null);
    tools::Extras::load(settings, &user_doc, cwd, session.dir.join("pages"), file, &|id| store.value(id))
}

/// What the demo model says: it answers without any network and tells how to connect a real model.
const DEMO_REPLY: &str = "This is a reply from the demo model (no network is used).\n\nTo connect a real model:\n\n1. `ainum providers add --id openrouter --url https://openrouter.ai/api/v1` (any OpenAI-compatible address works)\n2. `ainum secrets set openrouter` (the key is entered without showing it on screen)\n3. `ainum config set model \"openrouter|<model name>\"`\n\nIn the full-screen view, you can also set this up with Ctrl+L or /provider.";

/// The demo model's reply, sent through the same events as a real one (no request is made).
fn demo_completion(on_event: &mut (dyn FnMut(StreamEvent) + Send)) -> llm::Completion {
    on_event(StreamEvent::Text(DEMO_REPLY.to_string()));
    llm::Completion { text: DEMO_REPLY.to_string(), finish_reason: Some("stop".into()), ..Default::default() }
}

/// The built-in demo provider (no network), used until a provider is set up.
pub fn demo_provider() -> ProviderConfig {
    ProviderConfig {
        id: "demo".into(),
        name: "Demo (no network)".into(),
        base_url: "http://127.0.0.1/".into(),
        models: vec![ModelConfig { id: "arce-demo".into(), name: "ARCE demo".into(), ..Default::default() }],
        ..Default::default()
    }
}

/// What the settings add to the instructions: the two rounds of the coding mode when its parts are
/// investigated first ([coding]: the coding mode is on for this reply), and the reply length cap.
pub fn reply_rules(settings: &Settings, coding: bool) -> String {
    let mut out = String::new();
    if coding && settings.coding.investigate_first {
        out.push_str("\n\n");
        out.push_str(&delegation::rounds_instructions(settings.coding.max_workers));
    }
    if settings.max_reply_chars > 0 {
        out.push_str(&format!("\n\nKeep each reply under {} characters.", settings.max_reply_chars));
    }
    out
}

/// The limits of what `@path`s attach to one message.
#[derive(Clone, Debug)]
pub struct AttachLimits {
    /// the most attachments (files and folders)
    pub max_files: usize,
    /// the most characters of one text file
    pub file_chars: usize,
    /// the most characters of all the text files together
    pub total_chars: usize,
    /// the biggest picture, in bytes
    pub image_bytes: usize,
}

/// What the `@path`s of a message attach: the text added to the message, whether anything was attached,
/// the pictures as `data:` URLs, and what the user is told about what was left out.
#[derive(Debug, Default)]
pub struct Attached {
    pub text: String,
    pub any: bool,
    pub images: Vec<String>,
    pub warnings: Vec<String>,
}

/// Reads the `@path`s of [text] (relative to [cwd]) within [limits]. [images]: Ok when the model takes
/// pictures, else Err with the model's name (a picture is then left out and the user told why).
pub fn attach(text: &str, cwd: &Path, limits: &AttachLimits, images: Result<(), &str>) -> Attached {
    let re = regex::Regex::new(r"(?:^|\s)@([^\s@]+)").unwrap();
    let mut out = Attached::default();
    let mut count = 0usize;
    let mut used = 0usize;
    let mut over = 0usize;
    for c in re.captures_iter(text) {
        let raw = c[1].trim_end_matches([',', '.', '、', '。', ')', '）']);
        let p = crate::permissions::resolve(cwd, raw);
        if !p.is_file() && !p.is_dir() {
            continue;
        }
        if count >= limits.max_files.max(1) {
            over += 1;
            continue;
        }
        count += 1;
        if p.is_dir() {
            let names: Vec<String> = std::fs::read_dir(&p)
                .map(|rd| {
                    rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned() + if e.path().is_dir() { "/" } else { "" }).collect()
                })
                .unwrap_or_default();
            out.text.push_str(&format!("\n\n<folder path=\"{}\">\n{}\n</folder>", tools::shown_path(cwd, &p), names.join("\n")));
            out.any = true;
            continue;
        }
        if let Some(mime) = Controller::image_mime(&p) {
            if let Err(model) = images {
                out.warnings.push(format!(
                    "@{raw} was not attached: {model} does not take images (if it does, set vision = true for it in the provider's models)"
                ));
                continue;
            }
            match std::fs::read(&p) {
                Ok(bytes) if bytes.len() > limits.image_bytes => out.warnings.push(format!(
                    "@{raw} was not attached: the picture is {:.1} MB, more than limits.attach_image_mb ({} MB)",
                    bytes.len() as f64 / 1_048_576.0,
                    limits.image_bytes / 1_048_576
                )),
                Ok(bytes) => {
                    out.images.push(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes)));
                    out.text
                        .push_str(&format!("\n\n<image path=\"{}\" mime=\"{mime}\">image attached</image>", tools::shown_path(cwd, &p)));
                    out.any = true;
                }
                Err(e) => out.warnings.push(format!("cannot read @{raw}: {e}")),
            }
            continue;
        }
        match std::fs::read(&p) {
            Ok(bytes) if !bytes.iter().take(8192).any(|b| *b == 0) => {
                let room = limits.file_chars.min(limits.total_chars.saturating_sub(used));
                if room == 0 {
                    out.warnings.push(format!(
                        "@{raw} was not attached: the attachments reached limits.attach_total_chars ({})",
                        limits.total_chars
                    ));
                    continue;
                }
                let t = String::from_utf8_lossy(&bytes);
                let clipped = tools::clip_middle(&t, room);
                used += t.chars().count().min(room);
                out.text.push_str(&format!("\n\n<file path=\"{}\">\n{clipped}\n</file>", tools::shown_path(cwd, &p)));
                out.any = true;
            }
            _ => out.warnings.push(format!("@{raw} could not be read as text")),
        }
    }
    if over > 0 {
        out.warnings.push(format!(
            "{over} more attachment(s) were left out: at most {} per message (limits.attach_max_files)",
            limits.max_files.max(1)
        ));
    }
    out
}

fn canonical(v: &Value) -> String {
    // serde_json's map is ordered by key, so the text is the same for the same arguments
    v.to_string()
}

impl Controller {
    pub fn providers(&self) -> Vec<ProviderConfig> {
        let mut out = self.settings.providers.clone();
        if !out.iter().any(|p| p.id == "demo") {
            out.push(demo_provider());
        }
        out
    }

    /// Every `provider|model` that can be chosen: every provider's models, less the ones the app switched off or hid (the model in use
    /// stays).
    pub fn model_refs(&self) -> Vec<String> {
        let mut out = vec![];
        for p in self.providers() {
            for m in &p.models {
                let r = format!("{}|{}", p.id, m.id);
                if r == self.settings.model || self.gui.lists(&p.id, p.key_id(), &m.id) {
                    out.push(r);
                }
            }
        }
        out
    }

    pub fn resolve(&self, reference: &str) -> Result<(ProviderConfig, ModelConfig), String> {
        let (pid, mid) = parse_ref(reference).ok_or_else(|| format!("model \"{reference}\" is not in the form provider|model"))?;
        let p = arce_base::cloudflare::find(&self.providers(), pid, mid)
            .ok_or_else(|| format!("provider {pid} does not exist (add it with ainum providers add)"))?;
        // a model that is not in the list is still used: the list is only for settings
        let m = p.model(mid).cloned().unwrap_or_else(|| ModelConfig { id: mid.to_string(), ..Default::default() });
        Ok((p, m))
    }

    pub fn api_key(&self, p: &ProviderConfig) -> Option<String> {
        if !p.api_key_env.is_empty()
            && let Ok(v) = std::env::var(&p.api_key_env)
            && !v.is_empty()
        {
            return Some(v);
        }
        self.store.value(p.key_id())
    }

    /// The secrets the tools may use, with the hosts each may go to.
    pub fn book(&self) -> Book {
        let mut book = Book::default();
        let off: HashSet<&str> = self.settings.secrets_off_for_model.iter().map(String::as_str).collect();
        let mut extra = BTreeMap::new();
        // a provider split from a gateway uses the gateway's key, which the gateway itself names
        for p in self.settings.providers.iter().filter(|p| !p.is_derived()) {
            if let Some(v) = self.api_key(p) {
                extra.insert(p.id.clone(), v.clone());
                let host = reqwest::Url::parse(&p.base_url).ok().and_then(|u| u.host_str().map(str::to_string)).into_iter().collect();
                if !off.contains(p.id.as_str()) {
                    book.entries.insert(p.id.clone(), BookEntry { value: v, hosts: host, kind: "provider" });
                }
            }
        }
        for (id, s) in &self.store.items {
            let Some(v) = self.store.value(id) else { continue };
            if book.entries.contains_key(id) || off.contains(id.as_str()) {
                continue;
            }
            let mut hosts = s.hosts.clone();
            hosts.extend(self.settings.secret_hosts.get(id).cloned().unwrap_or_default());
            book.entries.insert(id.clone(), BookEntry { value: v, hosts, kind: "user" });
        }
        book.all_values = self.store.all_values(&extra);
        book
    }

    pub fn reload_instructions(&mut self) {
        let files = prompt::instruction_files(&self.paths.global_instructions(), &self.root, &self.cwd, &self.settings.instruction_files);
        let max = self.settings.limits.attach_max_chars;
        self.instructions =
            files.into_iter().filter_map(|p| std::fs::read_to_string(&p).ok().map(|t| (p, tools::clip_middle(&t, max)))).collect();
    }

    /// Reads again what the app's tools and switches take from the settings file and the secrets (after a
    /// change of the settings or of the working folder).
    pub fn reload_extras(&mut self) {
        self.extras = load_extras(&self.settings, &self.paths, &self.cwd, &self.session, &self.store);
        self.gui = settings::gui_choices(&self.paths);
    }

    pub fn coding_ready(&self) -> bool {
        self.settings.coding.is_ready()
    }

    pub fn system_prompt(&self, agent: &Agent, model: &ModelConfig) -> String {
        let ids = self.book().ids();
        let coding = self.coding_ready() && agent.id == agents::CODING.id;
        let mut text = prompt::build(&prompt::PromptParts {
            base: None,
            settings: &self.settings,
            agent,
            mode: self.perms.mode,
            cwd: &self.cwd,
            is_git: self.is_git,
            instructions: &self.instructions,
            model_prompt: &model.prompt,
            secret_ids: &ids,
            coding_ready: coding,
            held_tools: &self.offer(agent).held_tools(),
        });
        text.push_str(&reply_rules(&self.settings, coding));
        text
    }

    /// Every tool [agent] is offered, with its full definition, and which of them are held back until the
    /// model loads them (see [on_demand]).
    pub fn offer(&self, agent: &Agent) -> on_demand::Offer {
        let mode = self.perms.mode;
        let ex = &self.extras;
        let mut out: Vec<ToolSpec> = tools::specs()
            .into_iter()
            .filter(|t| tools::offered(agent, &t.name, ex))
            .filter(|t| !(mode == settings::PermissionMode::Plan && matches!(t.name.as_str(), "write_file" | "edit_file" | "delegate")))
            .filter(|t| t.name != "delegate" || (self.coding_ready() && agent.id == agents::CODING.id))
            .collect();
        // where a command runs is told to the model when it is not this computer
        if let Some(note) = ex.place.tool_note() {
            for t in out.iter_mut().filter(|t| t.name == "run_command") {
                t.description = format!("{} {note}", t.description);
            }
        }
        if tools::offered(agent, crate::runner::session::NAME, ex) {
            out.push(tools::shell_session_spec(ex, &self.book()));
        }
        let mut all: Vec<on_demand::Candidate> = out.into_iter().map(on_demand::Candidate::builtin).collect();
        if agent.allows("mcp_x__y") {
            all.extend(self.mcp.specs().into_iter().map(|(spec, c)| on_demand::Candidate {
                spec,
                server: Some(c.id.clone()),
                always: c.always_load,
            }));
        }
        on_demand::plan(all, &self.session.loaded, &self.settings.tools)
    }

    /// The tools sent with the next request of [agent] (those held back are named in the instructions).
    pub fn tool_specs(&self, agent: &Agent) -> Vec<ToolSpec> {
        self.offer(agent).sent
    }

    /// What `/mcp` says about the tools held back: None when every tool is sent in full.
    pub fn on_demand_note(&self) -> Option<String> {
        let o = self.offer(self.last_agent.unwrap_or(&agents::CODING));
        let held = o.listed.iter().filter(|c| o.is_held(&c.spec.name)).count();
        o.active().then(|| {
            format!(
                "{held} tools are given to the model by name only until it loads them with tool_search ({} loaded; tools.on_demand)",
                o.listed.len() - held
            )
        })
    }

    /// Asks the user; the wait holds no runtime thread.
    async fn approve(&self, req: ApprovalRequest) -> Approval {
        self.ui.clone().approve_async(req).await
    }

    /// Asks when the rules say so; Err is what the model is told.
    async fn authorize(&mut self, tool: &str, prep: &Prepared) -> Result<(), String> {
        match self.perms.decide(tool, prep.kind, &prep.subjects, prep.outside, prep.secret) {
            Decision::Allow => Ok(()),
            Decision::Deny(why) => Err(why),
            Decision::Ask(reason) => {
                let can_remember = prep.kind != ToolKind::Command && prep.kind != ToolKind::Settings;
                match self
                    .approve(ApprovalRequest {
                        tool: tool.to_string(),
                        title: prep.title.clone(),
                        detail: prep.detail.clone(),
                        reason,
                        can_remember,
                        kind: prep.kind,
                        outside: prep.outside,
                        secret: prep.secret,
                        always: crate::saved_rules::for_call(tool, prep.kind, &prep.subjects, prep.outside, prep.secret),
                    })
                    .await
                {
                    Approval::Yes => Ok(()),
                    Approval::Always => {
                        self.perms.approved.insert(tool.to_string());
                        Ok(())
                    }
                    Approval::Saved => {
                        let always = crate::saved_rules::for_call(tool, prep.kind, &prep.subjects, prep.outside, prep.secret);
                        if let Some(always) = always {
                            match crate::saved_rules::save(&self.paths.settings_file(), &always, &mut self.perms) {
                                Ok(said) => self.ui.notice(Level::Info, &said),
                                Err(e) => self.ui.notice(Level::Warn, &format!("could not save the approval: {e:#}")),
                            }
                        }
                        Ok(())
                    }
                    Approval::No(why) => Err(match why {
                        Some(w) => format!("The user declined. Reason: {w}"),
                        None => "The user declined. Try another approach or ask the user".into(),
                    }),
                }
            }
        }
    }

    fn hook_timeout(&self) -> Duration {
        Duration::from_secs(self.settings.limits.hook_timeout_secs)
    }

    /// The sampling for one request.
    fn sampling(&self, p: &ProviderConfig, m: &ModelConfig, used: u64) -> (Option<f64>, Option<f64>, Option<u32>) {
        let o = &self.settings.online;
        let temperature = m.temperature.or(o.temperature);
        let top_p = m.top_p.or(o.top_p);
        if p.id == "demo" {
            return (temperature, top_p, None);
        }
        let mut max = m
            .max_tokens
            .or(o.max_tokens)
            .or_else(|| (o.use_model_max && m.max_output_tokens > 0).then_some(m.max_output_tokens))
            .unwrap_or(self.settings.limits.default_max_tokens);
        if m.max_output_tokens > 0 {
            max = max.min(m.max_output_tokens);
        }
        if m.context_tokens > 0 {
            let room = (m.context_tokens as u64).saturating_sub(used + 512).max(256) as u32;
            max = max.min(room);
        }
        (temperature, top_p, Some(max))
    }

    /// One request to [reference]; the events go to the screen.
    async fn request_once(
        &mut self,
        reference: &str,
        system: &str,
        tools: &[ToolSpec],
        messages: &[Message],
        cancel: &CancellationToken,
        partial: &mut String,
    ) -> Result<Completion, ProviderError> {
        let (p, m) = self.resolve(reference).map_err(|e| ProviderError {
            status: None,
            body: String::new(),
            message: e,
            before_output: true,
            aborted: false,
        })?;
        let key = self.api_key(&p);
        let local = reqwest::Url::parse(&p.base_url)
            .ok()
            .and_then(|u| u.host_str().map(|h| crate::secrets::hosts::is_private(h.trim_matches(['[', ']']))))
            .unwrap_or(false);
        if key.is_none() && p.id != "demo" && !local {
            return Err(ProviderError {
                status: None,
                body: String::new(),
                message: format!(
                    "no API key for {} (set it with `ainum secrets set {}` or in the environment variable {}){}",
                    p.label(),
                    p.key_id(),
                    if p.api_key_env.is_empty() { crate::secrets::env_name(p.key_id()) } else { p.api_key_env.clone() },
                    self.store.missing_reason(p.key_id()).map(|why| format!(": {why}")).unwrap_or_default()
                ),
                before_output: true,
                aborted: false,
            });
        }
        let used = compaction::estimate_tokens(system)
            + compaction::estimate_tokens(&serde_json::to_string(tools).unwrap_or_default())
            + compaction::estimate_messages(messages);
        let (temperature, top_p, max_tokens) = self.sampling(&p, &m, used);
        let extra = m.thinking.body_fields(self.settings.thinking, self.settings.effort);
        let pass_reasoning = matches!(m.thinking.format, ThinkingFormat::Deepseek | ThinkingFormat::Zai) && p.uses_native_tools();
        let use_cache = p.prompt_cache && !self.cache_refused.contains(&p.id);
        let ui = self.ui.clone();
        let idle = Duration::from_secs(self.settings.limits.idle_timeout_secs);

        let mut attempt_cache = use_cache;
        loop {
            let req = ChatRequest {
                provider: &p,
                model: &m.id,
                api_key: key.clone(),
                system: system.to_string(),
                messages,
                tools,
                temperature,
                top_p,
                max_tokens,
                extra: extra.clone(),
                cache_key: attempt_cache.then(|| self.session.cache_key.clone()),
                pass_reasoning,
            };
            // the waiting line until the first piece arrives
            let first = Arc::new(AtomicBool::new(false));
            let ticker = {
                let first = first.clone();
                let ui = ui.clone();
                let big = used >= 3000 && local;
                tokio::spawn(async move {
                    let started = Instant::now();
                    loop {
                        if first.load(Ordering::Relaxed) {
                            break;
                        }
                        let secs = started.elapsed().as_secs();
                        let note = if big { " (models on this machine take a while to read long instructions)" } else { "" };
                        ui.status(Some(&format!("Sending to the model (waiting for a reply) {secs}s{note}")));
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                })
            };
            let mut thinking_since: Option<Instant> = None;
            let mut thinking_done = false;
            let mut thought = 0.0f64;
            let mut on_event = |e: StreamEvent| {
                if !first.swap(true, Ordering::Relaxed) {
                    ui.status(None);
                }
                match e {
                    StreamEvent::Reasoning(s) => {
                        thinking_since.get_or_insert_with(Instant::now);
                        ui.reasoning(&s);
                    }
                    StreamEvent::Text(s) => {
                        if let (Some(t), false) = (thinking_since, thinking_done) {
                            thought = t.elapsed().as_secs_f64();
                            ui.reasoning_end(thought);
                            thinking_done = true;
                        }
                        partial.push_str(&s);
                        ui.text(&s);
                    }
                    StreamEvent::ToolCallStarted(_) => {
                        if let (Some(t), false) = (thinking_since, thinking_done) {
                            thought = t.elapsed().as_secs_f64();
                            ui.reasoning_end(thought);
                            thinking_done = true;
                        }
                    }
                }
            };
            let r = if p.id == "demo" {
                Ok(demo_completion(&mut on_event))
            } else {
                llm::stream_chat(&self.client, &req, &mut on_event, cancel, idle).await
            };
            ticker.abort();
            ui.status(None);
            if let (Some(t), false) = (thinking_since, thinking_done) {
                thought = t.elapsed().as_secs_f64();
                ui.reasoning_end(thought);
            }
            self.thinking_secs += thought;
            match r {
                Err(e)
                    if attempt_cache
                        && matches!(e.status, Some(400) | Some(422))
                        && e.body.contains(&p.prompt_cache_field)
                        && !p.extra_body.contains_key(&p.prompt_cache_field) =>
                {
                    // the server refused the cache key by name: once more without it
                    self.cache_refused.insert(p.id.clone());
                    attempt_cache = false;
                    self.ui.notice(
                        Level::Warn,
                        &format!("{} did not accept {}, so it will not be sent in this conversation", p.label(), p.prompt_cache_field),
                    );
                }
                other => return other,
            }
        }
    }

    /// Sends with fallback: a model that fails before writing anything is replaced by the rules' targets.
    async fn request(
        &mut self,
        agent: &Agent,
        messages: &[Message],
        cancel: &CancellationToken,
        partial: &mut String,
    ) -> Result<(Completion, String), ProviderError> {
        let mut current = self.reply_model(agent);
        let mut tried = vec![current.clone()];
        loop {
            let (_, m) = self.resolve(&current).map_err(|e| ProviderError {
                status: None,
                body: String::new(),
                message: e,
                before_output: true,
                aborted: false,
            })?;
            let system = self.system_prompt(agent, &m);
            let tools = self.tool_specs(agent);
            self.answering = current.clone();
            match self.request_once(&current, &system, &tools, messages, cancel, partial).await {
                Ok(c) => return Ok((c, current)),
                Err(e) if e.aborted || !e.before_output || !self.settings.fallback_enabled => return Err(e),
                Err(e) => {
                    let (p, mm) = parse_ref(&current).unwrap_or(("", ""));
                    let next =
                        provider::fallback_targets(&self.settings.fallback, p, mm, e.status).into_iter().find(|t| !tried.contains(t));
                    match next {
                        Some(n) => {
                            let why = e.status.map_or("cannot connect".to_string(), |s| format!("HTTP {s}"));
                            self.ui.notice(Level::Warn, &format!("{current} failed ({why}), switched to {n}"));
                            tried.push(n.clone());
                            current = n;
                        }
                        None => return Err(e),
                    }
                }
            }
        }
    }

    /// `@path` in a message: the file (or folder listing) is attached, within the attachment limits. Images
    /// (png, jpeg, gif, webp) are sent to the model as `image_url` parts when the model in use takes them; the
    /// returned `images` are their `data:` URLs.
    fn attachments(&self, text: &str) -> (String, bool, Vec<String>) {
        let providers = self.providers();
        let model = self.settings.model.clone();
        let images_ok = self.resolve(&model).map(|(p, m)| m.takes_images(&p, &providers)).unwrap_or(false);
        let limits = &self.settings.limits;
        let a = attach(
            text,
            &self.cwd,
            &AttachLimits {
                max_files: limits.attach_max_files,
                file_chars: limits.attach_max_chars,
                total_chars: limits.attach_total_chars,
                image_bytes: limits.attach_image_mb.saturating_mul(1024 * 1024),
            },
            images_ok.then_some(()).ok_or(model.as_str()),
        );
        for w in &a.warnings {
            self.ui.notice(Level::Warn, w);
        }
        (a.text, a.any, a.images)
    }

    /// The mime type of an image file by its extension; None for anything else.
    fn image_mime(p: &std::path::Path) -> Option<&'static str> {
        let ext = p.extension()?.to_str()?.to_lowercase();
        match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            _ => None,
        }
    }

    /// Sends [input] and runs the reply to its end.
    pub async fn send(&mut self, input: &str, cancel: CancellationToken) -> Outcome {
        self.start(Start::Send { input, images: vec![] }, cancel).await
    }

    /// Runs one reply to its end: a new message ([Start::Send]), the last reply again, or the
    /// last reply continued.
    pub async fn start(&mut self, start: Start<'_>, cancel: CancellationToken) -> Outcome {
        let mut meter = RunMeter::default();
        let started = chrono::Local::now();
        self.thinking_secs = 0.0;
        self.answering.clear();
        // what the reply shows besides its text goes into its record too
        let log = crate::reply_log::ReplyLog::new(self.ui.clone());
        self.ui = log.clone();
        self.ui.reply_start();
        let sent = matches!(start, Start::Send { .. });
        if !sent {
            self.pending_title = None;
        }
        let mut agent_used = None;
        let outcome = match self.begin(start).await {
            Ok(agent) => {
                agent_used = Some(agent);
                let outcome = self.run_loop(agent, &cancel, &mut meter).await;
                self.finish_pending_title(agent, &outcome);
                outcome
            }
            Err(outcome) => {
                self.pending_title = None;
                outcome
            }
        };
        match &outcome {
            Outcome::Failed(msg) => self.ui.notice(Level::Error, msg),
            Outcome::Cancelled => self.ui.notice(Level::Warn, "Stopped"),
            Outcome::Done => {}
        }
        let unread = self.steer.take();
        if !unread.is_empty() {
            self.ui.notice(
                Level::Warn,
                &format!("The reply ended before the model read what was sent meanwhile ({} message(s))", unread.len()),
            );
        }
        let stop = hooks::run(
            &self.settings.hooks,
            "stop",
            "",
            &json!({"event": "stop", "session_id": self.session.id, "cwd": self.cwd}),
            &self.cwd,
            self.hook_timeout(),
        )
        .await;
        for e in stop.errors {
            self.ui.notice(Level::Warn, &e);
        }
        // a reply that got its turn (begun: its `turn` record and its messages are in the file) is
        // recorded with how it ended
        self.ui = log.inner();
        if let Some(agent) = agent_used {
            let mut record = self.reply_record(agent, &outcome, &meter, started);
            (record.tools, record.blocks) = log.take();
            if let Err(e) = self.session.record_reply(&record) {
                self.ui.notice(Level::Warn, &format!("cannot save the session: {e}"));
            }
        }
        self.ui.reply_end(&meter, outcome == Outcome::Done);
        self.last_meter = Some(meter);
        if !self.defer_title {
            self.write_title().await;
        }
        outcome
    }

    /// The record of the reply that just ended (see [session::ReplyRecord]).
    fn reply_record(
        &self,
        agent: &Agent,
        outcome: &Outcome,
        meter: &RunMeter,
        started: chrono::DateTime<chrono::Local>,
    ) -> session::ReplyRecord {
        let (status, error) = match outcome {
            Outcome::Done => ("completed", None),
            Outcome::Cancelled => ("interrupted", None),
            Outcome::Failed(e) => ("failed", Some(e.clone())),
        };
        let answered = if self.answering.is_empty() { self.reply_model(agent) } else { self.answering.clone() };
        let (provider, model) = parse_ref(&answered).map(|(p, m)| (p.to_string(), m.to_string())).unwrap_or((String::new(), answered));
        session::ReplyRecord {
            turn: self.session.turn,
            started: started.to_rfc3339(),
            ended: chrono::Local::now().to_rfc3339(),
            status: status.into(),
            error,
            provider,
            model,
            model_ref: self.keep_model.clone(),
            agent: agent.id.into(),
            agent_name: agent.name.into(),
            thinking_secs: (self.thinking_secs * 1000.0).round() / 1000.0,
            tools: vec![],
            blocks: vec![],
            usage: session::ReplyUsage {
                requests: meter.requests,
                developer_requests: meter.developer_requests,
                tools: meter.tools,
                input_tokens: meter.usage.input,
                output_tokens: meter.usage.output,
                cached_tokens: meter.usage.cached,
                ms: meter.started.elapsed().as_millis() as u64,
            },
        }
    }

    /// The agent for a new message: the words' choice, or the model's when the words leave it open and the
    /// app's `aiAgentSelection` is on. The model asked is the one the reply will use.
    async fn choose_agent(&self, input: &str, has_attachments: bool) -> &'static Agent {
        let pinned = &self.settings.agent;
        let use_model = self.gui.ai_agent_selection;
        let Ok((p, m)) = self.resolve(&self.settings.model) else {
            return agents::select(input, has_attachments, pinned, self.last_agent);
        };
        if p.id == "demo" {
            return agents::select(input, has_attachments, pinned, self.last_agent);
        }
        let key = self.api_key(&p);
        agents::select_with_model(&self.client, &p, &m.id, key, input, has_attachments, pinned, self.last_agent, use_model).await
    }

    /// Keeps what a model-written title is made from, once the first reply of the session has ended well.
    fn finish_pending_title(&mut self, agent: &Agent, outcome: &Outcome) {
        let Some(mut pending) = self.pending_title.take() else { return };
        if *outcome != Outcome::Done {
            return;
        }
        let answer = self.session.history.iter().rev().find_map(|m| match m {
            Message::Assistant { content, .. } if !content.trim().is_empty() => Some(content.clone()),
            _ => None,
        });
        let Some(answer) = answer else { return };
        pending.answer = answer;
        pending.model = self.reply_model(agent);
        self.pending_title = Some(pending);
    }

    /// Writes the title a model gives the conversation, when its first reply is waiting for one: the app's
    /// `titleModel`, or the model that answered. The placeholder (the first line of the message) stays when
    /// the model gives nothing usable. Bounded by the title request's own time limit.
    pub async fn write_title(&mut self) {
        let Some(pending) = self.pending_title.take() else { return };
        let reference = if self.gui.title_model.is_empty() || self.resolve(&self.gui.title_model).is_err() {
            pending.model.clone()
        } else {
            self.gui.title_model.clone()
        };
        let Ok((p, m)) = self.resolve(&reference) else { return };
        if p.id == "demo" {
            return;
        }
        let key = self.api_key(&p);
        let made =
            arce_base::titles::make_title(&self.client, &p, &m.id, key, &pending.question, &pending.answer, self.settings.title_max_chars)
                .await;
        if let Some(title) = made
            && title != self.session.title
            && self.session.set_title(&title).is_ok()
        {
            self.ui.title(&title);
        }
    }

    /// The model a reply with [agent] starts with (a fallback may replace it later).
    pub fn reply_model(&self, agent: &Agent) -> String {
        if agent.id == agents::CODING.id && self.coding_ready() && !self.settings.coding.planner_follows_model {
            self.settings.coding.planner.clone()
        } else {
            self.settings.model.clone()
        }
    }

    /// Reads the session again when the app went on with it meanwhile.
    pub fn catch_up(&mut self) {
        if let Some((level, note)) = self.reload_session() {
            self.ui.notice(level, &note);
        }
    }

    /// [catch_up] with what the user is to be told given back instead of shown.
    fn reload_session(&mut self) -> Option<(Level, String)> {
        match self.session.reload_if_changed() {
            Ok(true) => Some((Level::Info, "This session was continued elsewhere (the app); going on from there".into())),
            Ok(false) => None,
            Err(e) => Some((Level::Warn, format!("cannot read the session again: {e}"))),
        }
    }

    /// What comes before the first request: the user's message saved (or the last reply dropped),
    /// and the agent chosen. Err ends the reply before anything is sent.
    async fn begin(&mut self, start: Start<'_>) -> Result<&'static Agent, Outcome> {
        let note;
        let agent = match start {
            Start::Send { input, images } => return self.begin_send(input, images).await,
            Start::Regenerate => {
                note = self.reload_session();
                let Some(at) = last_user_message(&self.session.history) else {
                    return Err(Outcome::Failed("there is no message to answer again".into()));
                };
                let text = self.session.history[at].text().to_string();
                if at + 1 < self.session.history.len() {
                    let kept = self.session.history[..=at].to_vec();
                    if let Err(e) = self.session.replace(kept) {
                        return Err(Outcome::Failed(format!("cannot save the session: {e}")));
                    }
                }
                agents::select(&text, false, &self.settings.agent, self.last_agent)
            }
            Start::Continue => {
                note = self.reload_session();
                if !matches!(self.session.history.last(), Some(Message::Assistant { .. })) {
                    return Err(Outcome::Failed("there is no reply to continue".into()));
                }
                let text = last_user_message(&self.session.history).map(|i| self.session.history[i].text().to_string()).unwrap_or_default();
                if let Err(e) = self.session.push(Message::user(CONTINUE_REPLY)) {
                    return Err(Outcome::Failed(format!("cannot save the session: {e}")));
                }
                agents::select(&text, false, &self.settings.agent, self.last_agent)
            }
        };
        self.last_agent = Some(agent);
        self.ui.reply_info(&self.reply_model(agent), agent.id);
        if let Some((level, note)) = note {
            self.ui.notice(level, &note);
        }
        if let Err(e) = self.session.next_turn() {
            return Err(Outcome::Failed(format!("cannot save the session: {e}")));
        }
        self.perms.external_seen = false;
        Ok(agent)
    }

    async fn begin_send(&mut self, input: &str, sent_images: Vec<String>) -> Result<&'static Agent, Outcome> {
        let mut text = input.to_string();
        let hook = hooks::run(
            &self.settings.hooks,
            "prompt",
            "",
            &json!({"event": "prompt", "prompt": input, "session_id": self.session.id, "cwd": self.cwd}),
            &self.cwd,
            self.hook_timeout(),
        )
        .await;
        for e in &hook.errors {
            self.ui.notice(Level::Warn, e);
        }
        if let Some(why) = hook.blocked {
            return Err(Outcome::Failed(format!("a hook stopped the send: {why}")));
        }
        if !hook.output.is_empty() {
            text.push_str(&format!("\n\n[from a hook]\n{}", hook.output));
        }
        let (files, has_attachments, mut images) = self.attachments(input);
        text.push_str(&files);
        let has_attachments = has_attachments || !sent_images.is_empty();
        images.extend(sent_images);
        let agent = self.choose_agent(input, has_attachments).await;
        self.last_agent = Some(agent);
        self.ui.reply_info(&self.reply_model(agent), agent.id);
        // the app may have gone on with this conversation meanwhile
        self.catch_up();
        if let Err(e) = self.session.next_turn() {
            return Err(Outcome::Failed(format!("cannot save the session: {e}")));
        }
        self.pending_title = None;
        if self.session.title.is_empty() {
            let title = session::title_from(input, self.settings.title_max_chars);
            if self.session.set_title(&title).is_ok() {
                self.ui.title(&title);
            }
            // the first reply of the session: a model may write a better title once it is there
            if self.gui.auto_title {
                self.pending_title = Some(PendingTitle { question: input.to_string(), answer: String::new(), model: String::new() });
            }
        }
        // the user wrote: a design that waits for their answer is answered now
        self.delegated.inputs += 1;
        let msg = if images.is_empty() { Message::user(text) } else { Message::user_with_images(text, images) };
        if let Err(e) = self.session.push(msg) {
            return Err(Outcome::Failed(format!("cannot save the session: {e}")));
        }
        self.perms.external_seen = false;
        Ok(agent)
    }

    /// Texts the user sent while the reply ran, saved as one message for the model to read next.
    fn read_steered(&mut self) -> Result<bool, String> {
        let texts = self.steer.take();
        if texts.is_empty() {
            return Ok(false);
        }
        self.session.push(Message::user(texts.join("\n\n"))).map_err(|e| format!("cannot save the session: {e}"))?;
        self.ui.steered(texts.len());
        Ok(true)
    }

    async fn run_loop(&mut self, agent: &'static Agent, cancel: &CancellationToken, meter: &mut RunMeter) -> Outcome {
        let mut rounds = 0u32;
        let mut retries = 0u32;
        let mut last_sig = String::new();
        let mut repeats = 0u32;
        let mut length_continues: u32 = 0;
        loop {
            if cancel.is_cancelled() {
                return Outcome::Cancelled;
            }
            if let Err(e) = self.make_room(agent, false, cancel, meter).await {
                return Outcome::Failed(e);
            }
            if let Err(e) = self.precheck(agent) {
                return Outcome::Failed(e);
            }
            let history = self.session.history.clone();
            let mut partial = String::new();
            meter.requests += 1;
            let (c, used_model) = match self.request(agent, &history, cancel, &mut partial).await {
                Ok(x) => x,
                Err(e) if e.aborted => {
                    if !partial.trim().is_empty() {
                        let _ = self.session.push(Message::Assistant {
                            content: format!("{partial}\n\n(stopped here)"),
                            reasoning: None,
                            tool_calls: vec![],
                        });
                    }
                    return Outcome::Cancelled;
                }
                Err(e) => return Outcome::Failed(e.message),
            };
            if let Some(u) = &c.usage {
                meter.add_usage(u);
            }
            if c.text.trim().is_empty() && c.tool_calls.is_empty() && c.unreadable_calls.is_empty() {
                if c.finish_reason.as_deref() == Some("length") {
                    return Outcome::Failed(
                        "thinking alone reached the output limit. Raise the max tokens or lower the thinking level".into(),
                    );
                }
                retries += 1;
                if retries > self.settings.limits.retry_limit {
                    return Outcome::Failed(format!("{used_model} gave an empty reply ({retries} times)"));
                }
                self.ui.notice(Level::Warn, "The reply was empty, asking again");
                continue;
            }
            let reasoning = (!c.reasoning.is_empty()).then(|| c.reasoning.clone());
            if !c.unreadable_calls.is_empty() {
                let _ = self.session.push(Message::Assistant { content: c.text.clone(), reasoning, tool_calls: vec![] });
                retries += 1;
                if retries > self.settings.limits.retry_limit {
                    return Outcome::Failed("could not read the tool call (the JSON is broken)".into());
                }
                self.ui.notice(Level::Warn, "Could not read the tool call (the JSON is broken). Asking the model to write it again");
                let _ = self.session.push(Message::user(format!(
                    "{FEEDBACK_PREFIX} The tool call could not be read (the JSON is broken). Write it again as <tool_call>{{\"name\": \"…\", \"arguments\": {{…}}}}</tool_call> with valid JSON."
                )));
                continue;
            }
            let calls = c.tool_calls.clone();
            if let Err(e) = self.session.push(Message::Assistant { content: c.text.clone(), reasoning, tool_calls: calls.clone() }) {
                return Outcome::Failed(format!("cannot save the session: {e}"));
            }
            if calls.is_empty() {
                if c.finish_reason.as_deref() == Some("length") {
                    length_continues += 1;
                    if length_continues > 3 {
                        return Outcome::Failed(
                            "the output was cut off repeatedly because it is too long. Ask for something shorter, or ask for the rest in another message"
                                .into(),
                        );
                    }
                    self.ui.notice(Level::Warn, &format!("The output was cut off, continuing automatically ({length_continues}/3)"));
                    let _ = self.session.push(Message::user(LENGTH_CONTINUE));
                    continue;
                }
                // what the user sent meanwhile is answered before the reply ends
                match self.read_steered() {
                    Ok(true) => continue,
                    Ok(false) => return Outcome::Done,
                    Err(e) => return Outcome::Failed(e),
                }
            }
            // the same call with the same arguments, again and again
            let sig = calls
                .iter()
                .map(|c| format!("{}:{}", c.name, c.args().map(|a| canonical(&Value::Object(a))).unwrap_or_else(|_| c.arguments.clone())))
                .collect::<Vec<_>>()
                .join("|");
            if sig == last_sig {
                repeats += 1;
            } else {
                last_sig = sig;
                repeats = 1;
            }
            if repeats >= self.settings.limits.repeat_limit.max(2) {
                for call in &calls {
                    let _ = self.session.push(Message::Tool {
                        tool_call_id: call.id.clone(),
                        name: call.name.clone(),
                        content: "Error: stopped (the same call was repeated)".into(),
                    });
                }
                return Outcome::Failed(format!(
                    "stopped because the same tool was called with the same arguments {repeats} times in a row"
                ));
            }
            for call in &calls {
                if cancel.is_cancelled() {
                    let _ = self.session.push(Message::Tool {
                        tool_call_id: call.id.clone(),
                        name: call.name.clone(),
                        content: "Error: stopped by the user".into(),
                    });
                    continue;
                }
                meter.tools += 1;
                let (content, _ok) = self.run_tool(agent, call, cancel, meter).await;
                if let Err(e) = self.session.push(Message::Tool { tool_call_id: call.id.clone(), name: call.name.clone(), content }) {
                    return Outcome::Failed(format!("cannot save the session: {e}"));
                }
            }
            if cancel.is_cancelled() {
                return Outcome::Cancelled;
            }
            // a break between two tool rounds: what the user sent meanwhile is read now
            if let Err(e) = self.read_steered() {
                return Outcome::Failed(e);
            }
            rounds += 1;
            if rounds >= self.settings.limits.max_tool_rounds {
                return Outcome::Failed(format!("reached the limit of {rounds} tool calls. Send again to continue"));
            }
        }
    }

    /// Runs one call: checks, asks, runs, and returns what the model is told.
    async fn run_tool(&mut self, agent: &Agent, call: &ToolCall, cancel: &CancellationToken, meter: &mut RunMeter) -> (String, bool) {
        let (content, ok, external) = self.run_tool_inner(agent, call, cancel, meter).await;
        if external {
            self.perms.external_seen = true;
        }
        (content, ok)
    }

    /// [run_tool] with whether what came back is from outside (an MCP server).
    async fn run_tool_inner(
        &mut self,
        agent: &Agent,
        call: &ToolCall,
        cancel: &CancellationToken,
        meter: &mut RunMeter,
    ) -> (String, bool, bool) {
        let name = call.name.as_str();
        let args = match call.args() {
            Ok(a) => a,
            Err(e) => {
                self.ui.tool_start(name, "");
                self.ui.tool_end(name, false, &e);
                return (format!("Error: {e}. Call the tool again with a valid JSON object."), false, false);
            }
        };
        let offer = self.offer(agent);
        let held = offer.is_held(name);
        let old_name = offer.active() && matches!(name, on_demand::OLD_FIND | on_demand::OLD_DESCRIBE);
        let offered = offer.is_sent(name) || held || old_name;
        if !offered {
            let why = if self.perms.mode == settings::PermissionMode::Plan && matches!(name, "write_file" | "edit_file" | "delegate") {
                "not available in plan mode".to_string()
            } else {
                format!("{name} is not an available tool right now")
            };
            self.ui.tool_start(name, "");
            self.ui.tool_end(name, false, &why);
            return (format!("Error: {why}. Use one of the tools you were given."), false, false);
        }
        if held {
            // called by its name before it was loaded: it runs with the same checks, and is loaded
            if let Err(e) = self.session.load_tools(&[name.to_string()]) {
                self.ui.notice(Level::Warn, &format!("cannot save the session: {e}"));
            }
        }
        match name {
            "ask_user" => {
                let answer = self.ui.clone().ask_async(question_of(&args)).await;
                match answer {
                    Some(a) => {
                        self.delegated.inputs += 1;
                        (format!("The user answered: {a}"), true, false)
                    }
                    None => (
                        "The user cannot answer now (non-interactive). Decide with the most reasonable choice and say which.".into(),
                        false,
                        false,
                    ),
                }
            }
            "update_plan" => {
                let items: Vec<PlanItem> = args
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|i| PlanItem {
                                step: i["step"].as_str().unwrap_or("").to_string(),
                                status: i["status"].as_str().unwrap_or("pending").to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.ui.plan(&items);
                ("Plan updated.".into(), true, false)
            }
            "get_settings" => {
                self.ui.tool_start(name, "");
                let v = self.settings_view();
                self.ui.tool_end(name, true, "Read the settings");
                (v, true, false)
            }
            "update_settings" => {
                let (c, ok) = self.update_settings(&args).await;
                (c, ok, false)
            }
            "delegate" => {
                let (c, ok) = self.delegate(&args, cancel, meter).await;
                (c, ok, false)
            }
            on_demand::SEARCH | on_demand::OLD_FIND | on_demand::OLD_DESCRIBE => self.tool_search(&offer, name, &args),
            on_demand::CALL => {
                let inner = args.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string();
                let a = args.get("arguments").cloned().unwrap_or(json!({}));
                self.call_by_name(&offer, &inner, a, cancel).await
            }
            n if n.starts_with("mcp_") => self.call_mcp(n, Value::Object(args.clone())).await,
            _ => self.run_builtin(name, &args, cancel).await,
        }
    }

    /// `tool_search` (and its older names `mcp_find` / `mcp_describe`): finds tools among those of
    /// [offer] given by name only, describes them, and loads them for the next request.
    fn tool_search(&mut self, offer: &on_demand::Offer, name: &str, args: &Map<String, Value>) -> (String, bool, bool) {
        let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let (query, names) = match name {
            on_demand::OLD_FIND => (text("query"), vec![]),
            on_demand::OLD_DESCRIBE => (String::new(), vec![text("name")]),
            _ => (
                text("query"),
                args.get("names").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
            ),
        };
        let summary = [query.trim().to_string(), names.join(", ")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        self.ui.tool_start(name, &summary);
        let found = on_demand::search(&offer.listed, &query, &names);
        if let Err(e) = self.session.load_tools(&found.names) {
            self.ui.notice(Level::Warn, &format!("cannot save the session: {e}"));
        }
        let ok = !found.names.is_empty();
        let said = if ok { format!("Loaded {}", found.names.join(", ")) } else { "Nothing found".into() };
        self.ui.tool_end(name, ok, &said);
        (found.text, ok, false)
    }

    /// `mcp_call`: runs [name], a tool of [offer] given by name only (or an MCP tool sent in full), with
    /// [a] as its arguments, without loading it; the same checks as a direct call.
    async fn call_by_name(&mut self, offer: &on_demand::Offer, name: &str, a: Value, cancel: &CancellationToken) -> (String, bool, bool) {
        let mcp = name.starts_with("mcp_") && self.mcp.find_tool(name).is_some() && (offer.is_listed(name) || offer.is_sent(name));
        if mcp {
            return self.call_mcp(name, a).await;
        }
        if !offer.is_listed(name) {
            let why = if offer.is_sent(name) {
                format!("{name} is one of your tools: call it directly")
            } else {
                format!("there is no tool named {name} (find one with tool_search)")
            };
            self.ui.tool_start(on_demand::CALL, name);
            self.ui.tool_end(on_demand::CALL, false, &why);
            return (format!("Error: {why}"), false, false);
        }
        let Value::Object(args) = a else {
            self.ui.tool_start(name, "");
            self.ui.tool_end(name, false, "arguments is not an object");
            return (format!("Error: arguments of {name} must be a JSON object"), false, false);
        };
        self.run_builtin(name, &args, cancel).await
    }

    async fn call_mcp(&mut self, full: &str, a: Value) -> (String, bool, bool) {
        let Some((client, tool)) = self.mcp.find_tool(full) else {
            return (format!("Error: there is no MCP tool named {full} (find one with tool_search)"), false, false);
        };
        let tool_name = tool.name.clone();
        let server = client.id.clone();
        let mut prep = Prepared {
            kind: ToolKind::Mcp,
            subjects: vec![],
            outside: false,
            secret: false,
            summary: format!("{server} · {tool_name}"),
            title: format!("{server} · {tool_name}"),
            detail: serde_json::to_string_pretty(&a).unwrap_or_default(),
            writes: vec![],
        };
        prep.detail = tools::clip_middle(&prep.detail, 4000);
        self.ui.tool_start(full, &prep.summary);
        if let Err(why) = self.authorize(full, &prep).await {
            self.ui.tool_end(full, false, &why);
            return (format!("Error: {why}"), false, false);
        }
        let pre = hooks::run(
            &self.settings.hooks,
            "pre_tool",
            full,
            &json!({"event":"pre_tool","tool":full,"input":a,"session_id":self.session.id}),
            &self.cwd,
            self.hook_timeout(),
        )
        .await;
        if let Some(why) = pre.blocked {
            self.ui.tool_end(full, false, &why);
            return (format!("Error: a hook refused this call: {why}"), false, false);
        }
        let mcp = self.mcp.clone();
        let (client, _) = mcp.find_tool(full).unwrap();
        let r = client.call(&tool_name, a).await;
        let book = self.book();
        let (text, ok) = match r {
            Ok((t, is_err)) => (book.redact(&tools::clip_middle(&t, self.settings.limits.command_max_output_chars)), !is_err),
            Err(e) => (format!("Error: {e:#}"), false),
        };
        let lines = text.lines().count();
        self.ui.tool_end(full, ok, &format!("{lines} lines"));
        let _ = hooks::run(
            &self.settings.hooks,
            "post_tool",
            full,
            &json!({"event":"post_tool","tool":full,"ok":ok,"output":tools::clip_middle(&text, 2000),"session_id":self.session.id}),
            &self.cwd,
            self.hook_timeout(),
        )
        .await;
        (text, ok, true)
    }

    async fn run_builtin(&mut self, name: &str, args: &Map<String, Value>, cancel: &CancellationToken) -> (String, bool, bool) {
        // pages go to the folder of the session now open (another may have been opened since the last load)
        let pages = self.session.dir.join("pages");
        if self.extras.show.pages_dir != pages {
            self.extras.show.pages_dir = pages;
        }
        let book = self.book();
        let roots = self.perms.roots.clone();
        let prep = {
            let env = Env {
                cwd: &self.cwd,
                roots: &roots,
                settings: &self.settings,
                book: &book,
                client: &self.client,
                cancel,
                output: Some(&|line| self.ui.tool_output(name, line)),
            };
            tools::prepare(name, args, &env)
        };
        let mut prep = match prep {
            Ok(p) => p,
            Err(e) => {
                self.ui.tool_start(name, "");
                self.ui.tool_end(name, false, &e);
                return (format!("Error: {e}"), false, false);
            }
        };
        if name == "run_command" && self.extras.place != crate::runner::Place::Host {
            prep.detail.push_str(&format!("\nRuns in: {}", self.extras.place.describe()));
        }
        self.ui.tool_start(name, &prep.summary);
        if let Err(why) = self.authorize(name, &prep).await {
            self.ui.tool_end(name, false, &why);
            return (format!("Error: {why}"), false, false);
        }
        if prep.kind == ToolKind::Write && !prep.detail.is_empty() {
            self.ui.tool_diff(name, &prep.detail);
        }
        let pre = hooks::run(
            &self.settings.hooks,
            "pre_tool",
            name,
            &json!({"event":"pre_tool","tool":name,"input":args,"session_id":self.session.id,"cwd":self.cwd}),
            &self.cwd,
            self.hook_timeout(),
        )
        .await;
        for e in &pre.errors {
            self.ui.notice(Level::Warn, e);
        }
        if let Some(why) = pre.blocked {
            self.ui.tool_end(name, false, &why);
            return (format!("Error: a hook refused this call: {why}"), false, false);
        }
        for p in &prep.writes {
            if let Err(e) = self.session.checkpoint(p) {
                self.ui.notice(Level::Warn, &format!("could not keep a copy for undo: {e}"));
            }
        }
        let ran = {
            let env = Env {
                cwd: &self.cwd,
                roots: &roots,
                settings: &self.settings,
                book: &book,
                client: &self.client,
                cancel,
                output: Some(&|line| self.ui.tool_output(name, line)),
            };
            tools::run_with(name, args, &env, &self.extras).await
        };
        let tools::Ran { out, page, provider } = ran;
        if let Some(page) = page {
            let path = page.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            self.ui.page(&page.title, &path, page.url.as_deref());
        }
        if let Some(p) = provider {
            // the new provider can be chosen at once
            match self.settings.providers.iter_mut().find(|q| q.id == p.id) {
                Some(q) => *q = p,
                None => self.settings.providers.push(p),
            }
        }
        self.ui.tool_end(name, out.ok, &out.summary);
        let post = hooks::run(&self.settings.hooks, "post_tool", name, &json!({"event":"post_tool","tool":name,"input":args,"ok":out.ok,"output":tools::clip_middle(&out.content, 2000),"session_id":self.session.id,"cwd":self.cwd}), &self.cwd, self.hook_timeout()).await;
        for e in &post.errors {
            self.ui.notice(Level::Warn, e);
        }
        let mut content = out.content;
        if let Some(why) = post.blocked {
            content.push_str(&format!("\n[a hook says] {why}"));
        }
        (content, out.ok, out.external)
    }

    /// `get_settings`: what the model may read (never a key).
    pub fn settings_view(&self) -> String {
        let items: Vec<Value> = settings::CHAT_CHANGEABLE
            .iter()
            .map(|(k, _)| json!({ "key": k, "label": settings::chat_label(k), "value": settings::get_value(&self.settings, k) }))
            .collect();
        let providers: Vec<Value> = self
            .providers()
            .iter()
            .map(|p| {
                json!({
                    "id": p.id, "name": p.label(),
                    "host": reqwest::Url::parse(&p.base_url).ok().and_then(|u| u.host_str().map(str::to_string)),
                    "has_key": self.api_key(p).is_some(),
                    "models": p.models.iter().map(|m| json!({"id": m.id, "context_tokens": m.context_tokens, "max_output_tokens": m.max_output_tokens})).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({
            "model": self.settings.model,
            "mode": self.perms.mode.as_str(),
            "settings": items,
            "providers": providers,
            "mcp_servers": self.mcp.clients.iter().map(|c| json!({"id": c.id, "tools": c.tools.len()})).collect::<Vec<_>>(),
            "secret_ids": self.book().ids(),
            "note": "Keys and tokens are never shown. Providers, permissions, hooks, MCP servers and secrets can only be changed by the user in the settings file."
        })
        .to_string()
    }

    async fn update_settings(&mut self, args: &Map<String, Value>) -> (String, bool) {
        let changes = args.get("changes").and_then(Value::as_array).cloned().unwrap_or_default();
        self.ui.tool_start("update_settings", &format!("changes: {}", changes.len()));
        if changes.is_empty() || changes.len() > 6 {
            let e = "changes must have 1 to 6 items";
            self.ui.tool_end("update_settings", false, e);
            return (format!("Error: {e}"), false);
        }
        let mut next = self.settings.clone();
        let mut lines = vec![];
        let mut applied = vec![];
        for c in &changes {
            let key = c.get("key").and_then(Value::as_str).unwrap_or("").to_string();
            let value = c.get("value").cloned().unwrap_or(Value::Null);
            if let Some(why) = settings::blocked_reason(&key) {
                let e = format!("{key}: {why}");
                self.ui.tool_end("update_settings", false, &e);
                return (format!("Error: {e}. Changeable keys are listed by get_settings."), false);
            }
            match settings::with_json(&next, &key, value.clone()) {
                Ok(s) => {
                    let old = settings::get_value(&next, &key).map(|v| v.to_string()).unwrap_or_default();
                    let label = settings::chat_label(&key);
                    lines.push(format!("{key} ({label}): {old} → {value}"));
                    applied.push((key, value));
                    next = s;
                }
                Err(e) => {
                    let e = format!("{e:#}");
                    self.ui.tool_end("update_settings", false, &e);
                    return (format!("Error: {e}"), false);
                }
            }
        }
        let prep = Prepared {
            kind: ToolKind::Settings,
            subjects: vec![],
            outside: false,
            secret: false,
            summary: String::new(),
            title: "Change settings".into(),
            detail: lines.join("\n"),
            writes: vec![],
        };
        if let Err(why) = self.authorize("update_settings", &prep).await {
            self.ui.tool_end("update_settings", false, &why);
            return (format!("Error: {why}"), false);
        }
        self.settings = next;
        let file = self.paths.settings_file();
        for (k, v) in &applied {
            if let Err(e) = settings::persist(&file, k, v.clone()) {
                self.ui.notice(Level::Warn, &format!("could not save {k} to the file: {e:#}"));
            }
        }
        self.reload_extras();
        let now: Vec<String> = applied.iter().map(|(k, v)| format!("{k}={v}")).collect();
        self.ui.tool_end("update_settings", true, &now.join(", "));
        (format!("Applied (from the next request): {}", now.join(", ")), true)
    }

    fn developers(&self) -> (Vec<delegation::Developer>, Vec<String>) {
        let mut devs = vec![];
        let mut problems = vec![];
        let c = &self.settings.coding;
        for r in c.developer_refs() {
            match self.resolve(&r) {
                Ok((p, m)) => {
                    let max = if c.developer_max_tokens > 0 {
                        Some(c.developer_max_tokens)
                    } else {
                        m.max_tokens
                            .or_else(|| (m.max_output_tokens > 0).then_some(m.max_output_tokens))
                            .or(Some(self.settings.limits.default_max_tokens))
                    };
                    devs.push(delegation::Developer {
                        reference: r.clone(),
                        api_key: self.api_key(&p),
                        model: m.id.clone(),
                        temperature: m.temperature.or(Some(c.developer_temperature)),
                        max_tokens: if p.id == "demo" { None } else { max },
                        provider: p,
                    });
                }
                Err(e) => problems.push(e),
            }
        }
        (devs, problems)
    }

    async fn delegate(&mut self, args: &Map<String, Value>, cancel: &CancellationToken, meter: &mut RunMeter) -> (String, bool) {
        self.ui.tool_start("delegate", "Handing off to the developer models");
        let parsed = match delegation::parse(args, self.settings.coding.max_tasks) {
            Ok(a) => a,
            Err(e) => {
                self.ui.tool_end("delegate", false, &e);
                return (format!("Error: {e}. Write the delegate call again."), false);
            }
        };
        let phase = match delegation::round(&parsed, self.settings.coding.investigate_first, &self.delegated) {
            Ok(p) => p,
            Err(e) => {
                self.ui.tool_end("delegate", false, "The build waits for the investigation and your answer");
                return (e, false);
            }
        };
        let investigate = phase == delegation::Phase::Investigate;
        let max_workers = self.settings.coding.max_workers.max(1);
        let workers = parsed.workers.unwrap_or(max_workers).clamp(1, max_workers);
        let (devs, problems) = self.developers();
        for p in &problems {
            self.ui.notice(Level::Warn, p);
        }
        if devs.is_empty() {
            let e = "no developer models available (set coding.developers)";
            self.ui.tool_end("delegate", false, e);
            return (format!("Error: {e}. Do the work yourself."), false);
        }
        if parsed.revise.is_none() {
            let list: String = parsed
                .tasks
                .iter()
                .map(|t| {
                    format!(
                        "- **{}** {}{}\n",
                        t.id,
                        t.title,
                        if t.depends_on.is_empty() { String::new() } else { format!(" (after {})", t.depends_on.join(", ")) }
                    )
                })
                .collect();
            self.ui.shown(&format!("```mermaid\n{}\n```\n{list}", parsed.plan.trim()));
        }
        struct P {
            ui: Arc<dyn Ui>,
            requests: AtomicU32,
        }
        impl delegation::Progress for P {
            fn status(&self, done: usize, total: usize, working: &[String]) {
                let now = working.first().map(|w| format!(" · {w}")).unwrap_or_default();
                self.ui.status(Some(&format!("Developer models are working ({done}/{total} done){now}")));
            }
            fn finished(&self, r: &delegation::JobResult) {
                self.ui.status(None);
                let model = if r.model.is_empty() { String::new() } else { format!(" · {}", r.model) };
                self.ui.tool_end(&r.id, r.ok, &format!("{} {}{model}", r.id, r.task.title));
            }
            fn request(&self) {
                self.requests.fetch_add(1, Ordering::Relaxed);
            }
        }
        let progress = P { ui: self.ui.clone(), requests: AtomicU32::new(0) };
        let limits = delegation::Limits {
            parallel: self.settings.coding.parallel,
            workers,
            idle_timeout: Duration::from_secs(self.settings.limits.idle_timeout_secs),
            phase,
        };
        let client = self.client.clone();
        let results = delegation::run(&parsed, &devs, &mut self.delegated, &client, cancel, &limits, &progress).await;
        meter.developer_requests += progress.requests.load(Ordering::Relaxed);
        let mut written: BTreeMap<String, Vec<String>> = BTreeMap::new();
        // an investigation writes nothing: its answers are reports
        if self.settings.coding.apply_files && !investigate {
            written = self.apply_developer_files(&results).await;
        }
        let ok = results.iter().any(|r| r.ok);
        let mut text = delegation::report(&results, self.settings.coding.result_chars, &written);
        text.push_str(&round_note(investigate, self.settings.coding.investigate_first, parsed.workers, max_workers, cancel.is_cancelled()));
        (text, ok)
    }

    /// Writes the files the developers returned, through the usual permission (one card for all).
    async fn apply_developer_files(&mut self, results: &[delegation::JobResult]) -> BTreeMap<String, Vec<String>> {
        let mut planned: Vec<(String, PathBuf, String, Prepared)> = vec![];
        let book = self.book();
        let roots = self.perms.roots.clone();
        let cancel = CancellationToken::new();
        for r in results.iter().filter(|r| r.ok) {
            for (path, content) in delegation::files_in(&r.answer) {
                let mut a = Map::new();
                a.insert("path".into(), json!(path));
                a.insert("content".into(), json!(content));
                let env = Env {
                    cwd: &self.cwd,
                    roots: &roots,
                    settings: &self.settings,
                    book: &book,
                    client: &self.client,
                    cancel: &cancel,
                    output: None,
                };
                match tools::prepare("write_file", &a, &env) {
                    Ok(prep) => planned.push((r.id.clone(), prep.writes[0].clone(), content, prep)),
                    Err(e) => self.ui.notice(Level::Warn, &format!("{}: cannot write {path}: {e}", r.id)),
                }
            }
        }
        let mut written: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if planned.is_empty() {
            return written;
        }
        let mut ask = vec![];
        let mut allowed = vec![];
        for (i, (_, _, _, prep)) in planned.iter().enumerate() {
            match self.perms.decide("write_file", ToolKind::Write, &prep.subjects, prep.outside, false) {
                Decision::Allow => allowed.push(i),
                Decision::Ask(_) => ask.push(i),
                Decision::Deny(why) => self.ui.notice(Level::Warn, &format!("{}: {why}", prep.summary)),
            }
        }
        if !ask.is_empty() {
            let detail = ask.iter().map(|i| format!("{}\n{}", planned[*i].3.title, planned[*i].3.detail)).collect::<Vec<_>>().join("\n");
            let req = ApprovalRequest {
                tool: "delegate".into(),
                title: format!("Write files from the developer models (files: {})", ask.len()),
                detail,
                reason: String::new(),
                can_remember: false,
                kind: ToolKind::Write,
                outside: ask.iter().any(|i| planned[*i].3.outside),
                secret: false,
                always: None,
            };
            if matches!(self.approve(req).await, Approval::Yes | Approval::Always | Approval::Saved) {
                allowed.extend(ask);
            }
        }
        allowed.sort();
        for i in allowed {
            let (rid, path, content, _) = &planned[i];
            let _ = self.session.checkpoint(path);
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            match std::fs::write(path, content) {
                Ok(()) => {
                    let shown = tools::shown_path(&self.cwd, path);
                    self.ui.tool_end("write_file", true, &format!("{rid} → {shown}"));
                    written.entry(rid.clone()).or_default().push(shown);
                }
                Err(e) => self.ui.notice(Level::Warn, &format!("cannot write {}: {e}", path.display())),
            }
        }
        written
    }

    /// Refuses a request that cannot fit, before anything is sent.
    fn precheck(&self, agent: &Agent) -> Result<(), String> {
        if !self.settings.token_precheck.enabled {
            return Ok(());
        }
        let (_, m) = self.resolve(&self.settings.model)?;
        if m.context_tokens == 0 {
            return Ok(());
        }
        let ctx = m.context_tokens as u64;
        let system = self.system_prompt(agent, &m);
        let tools = self.tool_specs(agent);
        let tool_tokens = compaction::estimate_tokens(&serde_json::to_string(&tools).unwrap_or_default());
        let overhead = compaction::estimate_tokens(&system) + tool_tokens;
        if overhead * 100 > ctx * self.settings.token_precheck.overhead_percent as u64 {
            let mcp_sent: Vec<&ToolSpec> =
                tools.iter().filter(|t| t.name.starts_with("mcp_") && self.mcp.find_tool(&t.name).is_some()).collect();
            let mcp_part = compaction::estimate_tokens(&serde_json::to_string(&mcp_sent).unwrap_or_default());
            return Err(format!(
                "the instructions and tool definitions alone are about {} tokens, over the limit for a {}-token context ({}%) (MCP tools sent in full: about {} tokens). Use fewer MCP servers, turn tools.on_demand on (with a lower tools.on_demand_tokens), or take always_load off a server",
                crate::ui::thousands(overhead),
                crate::ui::thousands(ctx),
                self.settings.token_precheck.overhead_percent,
                crate::ui::thousands(mcp_part)
            ));
        }
        let total = overhead + compaction::estimate_messages(&self.session.history);
        if total + 256 > ctx {
            return Err(format!(
                "the conversation does not fit in the context ({}) (about {}). Summarize it with /compact or start over with /new",
                crate::ui::thousands(ctx),
                crate::ui::thousands(total)
            ));
        }
        Ok(())
    }

    /// (estimated tokens of the next request, the model's context window or 0 when unknown)
    pub fn context_usage(&self, agent: &Agent, input: &str) -> Option<(u64, u64)> {
        let (_, m) = self.resolve(&self.settings.model).ok()?;
        let system = compaction::estimate_tokens(&self.system_prompt(agent, &m));
        let tools = compaction::estimate_tokens(&serde_json::to_string(&self.tool_specs(agent)).unwrap_or_default());
        let convo = compaction::estimate_messages(&self.session.history);
        Some((system + tools + convo + compaction::estimate_tokens(input), m.context_tokens as u64))
    }

    /// `~12,340 tokens (conversation 8,000 · input 0 · instructions 1,500 · tools 2,500) / context 131,072 (9%)`
    pub fn context_line(&self, agent: &Agent, input: &str) -> String {
        let Ok((_, m)) = self.resolve(&self.settings.model) else { return String::new() };
        let system = compaction::estimate_tokens(&self.system_prompt(agent, &m));
        let tools = compaction::estimate_tokens(&serde_json::to_string(&self.tool_specs(agent)).unwrap_or_default());
        let convo = compaction::estimate_messages(&self.session.history);
        let inp = compaction::estimate_tokens(input);
        let total = system + tools + convo + inp;
        let mut line = format!(
            "~{} tokens (conversation {} · input {} · instructions {} · tools {})",
            crate::ui::thousands(total),
            crate::ui::thousands(convo),
            crate::ui::thousands(inp),
            crate::ui::thousands(system),
            crate::ui::thousands(tools)
        );
        if m.context_tokens > 0 {
            line.push_str(&format!(
                " / context {} ({}%)",
                crate::ui::thousands(m.context_tokens as u64),
                total * 100 / m.context_tokens as u64
            ));
        }
        line
    }

    /// Makes room when the next request would pass `compaction.at_percent` of the context (or always,
    /// with [force]). Errors are only for a failed summary that was asked for by hand.
    pub async fn make_room(&mut self, agent: &Agent, force: bool, cancel: &CancellationToken, meter: &mut RunMeter) -> Result<(), String> {
        let c = self.settings.compaction.clone();
        if !c.enabled && !force {
            return Ok(());
        }
        let (_, m) = self.resolve(&self.settings.model)?;
        let ctx = m.context_tokens as u64;
        if ctx == 0 && !force {
            return Ok(());
        }
        let fixed = compaction::estimate_tokens(&self.system_prompt(agent, &m))
            + compaction::estimate_tokens(&serde_json::to_string(&self.tool_specs(agent)).unwrap_or_default());
        let fits = |h: &[Message]| ctx > 0 && (fixed + compaction::estimate_messages(h)) * 100 <= ctx * c.at_percent as u64;
        let before = fixed + compaction::estimate_messages(&self.session.history);
        if !force && fits(&self.session.history) {
            return Ok(());
        }
        let cut = compaction::cut_index(&self.session.history, c.keep_turns);
        // 1. old tool answers first
        if let Some(clipped) =
            compaction::clip_tool_results(&self.session.history, cut.unwrap_or(self.session.history.len()), c.tool_result_chars)
        {
            let _ = self.session.replace(clipped);
            if !force && fits(&self.session.history) {
                let after = fixed + compaction::estimate_messages(&self.session.history);
                self.ui.notice(
                    Level::Info,
                    &format!("Trimmed old tool results (about {} → {} tokens)", crate::ui::thousands(before), crate::ui::thousands(after)),
                );
                return Ok(());
            }
        }
        // 2. a summary of everything before the kept turns
        let Some(cut) = compaction::cut_index(&self.session.history, c.keep_turns) else {
            return if force { Err("there is not enough earlier conversation to summarize".into()) } else { Ok(()) };
        };
        let lines = compaction::lines(&self.session.history[..cut], 6000, c.tool_result_chars);
        let group_chars = if ctx > 0 { (ctx as usize * 4 / 10).max(4000) } else { 24_000 };
        let mut summary = String::new();
        self.ui.status(Some("Summarizing the earlier part of the conversation…"));
        for group in compaction::chunks(&lines, group_chars) {
            let req_text = compaction::request(&group, &summary, c.summary_chars);
            meter.requests += 1;
            match self.plain_request(compaction::INSTRUCTION, &req_text, cancel).await {
                Ok(t) => match compaction::clean(&t) {
                    Some(s) => summary = s,
                    None => {
                        self.ui.status(None);
                        self.ui.notice(Level::Warn, "The summary was empty, sending the conversation as is");
                        return if force { Err("the summary was empty".into()) } else { Ok(()) };
                    }
                },
                Err(e) => {
                    self.ui.status(None);
                    self.ui.notice(Level::Warn, &format!("Could not summarize ({e}). Sending the conversation as is"));
                    return if force { Err(e) } else { Ok(()) };
                }
            }
        }
        self.ui.status(None);
        let n = cut;
        let replaced = compaction::replace(&self.session.history, cut, &summary);
        let _ = self.session.replace(replaced);
        // the summary no longer holds the searches: the model searches again for what it needs
        let _ = self.session.clear_loaded_tools();
        let after = fixed + compaction::estimate_messages(&self.session.history);
        self.ui.notice(
            Level::Info,
            &format!(
                "Summarized the earlier part of the conversation ({n} messages) (about {} → {} tokens)",
                crate::ui::thousands(before),
                crate::ui::thousands(after)
            ),
        );
        Ok(())
    }

    /// A request without tools or history, its text only (summaries).
    async fn plain_request(&mut self, system: &str, text: &str, cancel: &CancellationToken) -> Result<String, String> {
        let (p, m) = self.resolve(&self.settings.model)?;
        let key = self.api_key(&p);
        let messages = vec![Message::user(text)];
        let mut extra = Map::new();
        // a summary needs no long thinking
        extra.extend(m.thinking.body_fields(false, 0.0));
        let req = ChatRequest {
            provider: &p,
            model: &m.id,
            api_key: key,
            system: system.to_string(),
            messages: &messages,
            tools: &[],
            temperature: m.temperature.or(self.settings.online.temperature),
            top_p: None,
            max_tokens: Some(((self.settings.compaction.summary_chars / 2) as u32).max(1024)),
            extra,
            cache_key: None,
            pass_reasoning: false,
        };
        let mut ignore = |_e: StreamEvent| {};
        llm::stream_chat(&self.client, &req, &mut ignore, cancel, Duration::from_secs(self.settings.limits.idle_timeout_secs))
            .await
            .map(|c| c.text)
            .map_err(|e| e.message)
    }

    pub async fn compact_now(&mut self, cancel: &CancellationToken) -> Result<(), String> {
        let agent = self.last_agent.unwrap_or(&agents::CODING);
        let mut meter = RunMeter::default();
        self.make_room(agent, true, cancel, &mut meter).await
    }

    /// Puts back the files of the last turn that changed any, and tells the model.
    pub fn undo(&mut self) -> Result<Option<(u32, Vec<PathBuf>)>> {
        let r = self.session.undo()?;
        if let Some((turn, paths)) = &r {
            let shown: Vec<String> = paths.iter().map(|p| tools::shown_path(&self.cwd, p)).collect();
            self.session.push(Message::user(format!(
                "{FEEDBACK_PREFIX} The user undid the file changes of turn {turn}: {} are back as they were before it. Read them again before changing them.",
                shown.join(", ")
            )))?;
        }
        Ok(r)
    }

    pub fn set_mode(&mut self, mode: settings::PermissionMode) {
        self.perms.mode = mode;
    }

    pub fn add_dir(&mut self, dir: &Path) -> Result<PathBuf> {
        let p = dir.canonicalize()?;
        if !self.perms.roots.contains(&p) {
            self.perms.roots.push(p.clone());
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_add_the_reply_cap_and_the_rounds_to_the_instructions() {
        let mut s = Settings::default();
        assert_eq!(reply_rules(&s, false), "");
        // the rounds are told only to the coding planner
        assert!(reply_rules(&s, true).contains("# Investigate first"));
        s.coding.investigate_first = false;
        assert_eq!(reply_rules(&s, true), "");
        s.max_reply_chars = 800;
        assert_eq!(reply_rules(&s, false), "\n\nKeep each reply under 800 characters.");
    }

    #[test]
    fn after_an_investigation_the_planner_is_told_to_ask_and_too_many_workers_are_named() {
        let n = round_note(true, true, Some(9), 4, false);
        assert!(n.contains("You asked for 9 workers; the setting allows 4"), "{n}");
        assert!(n.contains("ask with ask_user whether to build it"), "{n}");
        assert!(round_note(false, true, Some(2), 4, false).is_empty());
        assert!(round_note(true, true, None, 4, true).is_empty(), "a stopped round says nothing more");
        assert!(round_note(true, false, None, 4, false).contains("build with phase"));
    }

    #[test]
    fn ask_user_reads_the_apps_names_too() {
        let a = |v: Value| v.as_object().unwrap().clone();
        let q = question_of(&a(json!({"question": "Which?", "options": ["A", " ", "B", "A"]})));
        assert_eq!(q, crate::ui::Question::new("Which?", vec!["A".into(), "B".into()]));
        let q = question_of(&a(json!({"title": "Pick", "options": ["A", "B"], "multi_select": true, "allow_free_input": false})));
        assert_eq!((q.question.as_str(), q.multi_select, q.allow_free_input), ("Pick", true, false));
    }

    fn limits() -> AttachLimits {
        AttachLimits { max_files: 20, file_chars: 1000, total_chars: 5000, image_bytes: 1024 }
    }

    #[test]
    fn pictures_go_only_to_a_model_that_takes_them_and_only_when_small_enough() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.png"), [1u8; 100]).unwrap();
        std::fs::write(dir.path().join("big.png"), [1u8; 2000]).unwrap();
        let a = attach("see @a.png", dir.path(), &limits(), Ok(()));
        assert_eq!(a.images.len(), 1);
        assert!(a.images[0].starts_with("data:image/png;base64,") && a.any && a.warnings.is_empty());
        let a = attach("see @a.png", dir.path(), &limits(), Err("p|text-only"));
        assert!(a.images.is_empty() && !a.any);
        assert!(a.warnings[0].contains("p|text-only does not take images"), "{:?}", a.warnings);
        let a = attach("see @big.png", dir.path(), &limits(), Ok(()));
        assert!(a.images.is_empty());
        assert!(a.warnings[0].contains("more than limits.attach_image_mb"), "{:?}", a.warnings);
    }

    #[test]
    fn attachments_stop_at_the_count_and_share_the_total_length() {
        let dir = tempfile::tempdir().unwrap();
        for n in ["a", "b", "c"] {
            std::fs::write(dir.path().join(format!("{n}.txt")), "x".repeat(800)).unwrap();
        }
        let few = AttachLimits { max_files: 2, ..limits() };
        let a = attach("@a.txt @b.txt @c.txt", dir.path(), &few, Ok(()));
        assert_eq!(a.text.matches("<file path=").count(), 2);
        assert!(a.warnings.iter().any(|w| w.contains("1 more attachment(s) were left out: at most 2")), "{:?}", a.warnings);
        // 800 + 800 + 800 over a total of 1000: the second is cut, the third has no room left
        let short = AttachLimits { total_chars: 1000, ..limits() };
        let a = attach("@a.txt @b.txt @c.txt", dir.path(), &short, Ok(()));
        assert_eq!(a.text.matches("<file path=").count(), 2);
        assert!(a.text.contains("characters left out"));
        assert!(a.warnings.iter().any(|w| w.contains("reached limits.attach_total_chars (1000)")), "{:?}", a.warnings);
        // a path that is not there is not counted
        let a = attach("mail me @someone", dir.path(), &few, Ok(()));
        assert!(!a.any && a.warnings.is_empty());
    }

    #[test]
    fn image_mime_reads_the_extension() {
        use std::path::Path;
        assert_eq!(Controller::image_mime(Path::new("a.png")), Some("image/png"));
        assert_eq!(Controller::image_mime(Path::new("a.JPG")), Some("image/jpeg"));
        assert_eq!(Controller::image_mime(Path::new("a.gif")), Some("image/gif"));
        assert_eq!(Controller::image_mime(Path::new("a.webp")), Some("image/webp"));
        assert_eq!(Controller::image_mime(Path::new("a.txt")), None);
        assert_eq!(Controller::image_mime(Path::new("a")), None);
    }
}
