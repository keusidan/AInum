//! The conversations an app-server runs: which sessions are loaded, which turn runs in each, and the
//! turn methods of the protocol (`turn/start`, `turn/interrupt`, `turn/steer`, `turns/active`,
//! `session/compact`), and the other methods that need a session's controller (`session/undo`, ...).
//!
//! One [Registry] serves the whole process (every connection of `ainum web` shares it). A session is
//! loaded (its [Controller] built, as the command line builds one) on its first turn and stays loaded
//! while turns come; 60 seconds after its last turn ended with none running, it is dropped. One turn
//! runs at a time in a session; any number of sessions run at once. A turn belongs to the connection
//! that started it: its notifications and the server's questions go there, and when that connection
//! closes the turn is interrupted.
//!
//! The MCP servers are started once per process ([mcp::Pool]) and shared by every session.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::app::{self, Options};
use crate::app_server::{BUSY, Handler, INVALID_PARAMS, RpcError, file_revision};
use crate::controller::{Controller, Outcome, Start, Steer};
use crate::mcp;
use crate::rpc_ui::{Peer, QuietUi, RpcUi};
use crate::session::Session;
use crate::settings::{self, Paths};
use crate::ui::{RunMeter, Ui};

/// How long a session stays loaded after its last turn.
pub const IDLE_UNLOAD: Duration = Duration::from_secs(60);

/// The JSON-RPC error of a compaction that failed or was stopped.
const INTERNAL_ERROR: i64 = -32603;

/// Every conversation of the process.
pub struct Registry {
    paths: Paths,
    /// the MCP servers, shared by every session
    pub mcp: mcp::Pool,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    idle: Duration,
    next_turn: AtomicU64,
}

/// One session: its controller when loaded, and the turn that runs in it.
struct Slot {
    loaded: tokio::sync::Mutex<Option<Loaded>>,
    run: Mutex<Option<Running>>,
    /// counts the turns that ended, so an unload planned after one is dropped when another came
    ended: AtomicU64,
}

struct Loaded {
    c: Controller,
    /// what the controller was built from (see [fingerprint])
    built_from: String,
}

#[derive(Clone)]
struct Running {
    turn_id: String,
    peer: u64,
    cancel: CancellationToken,
    steer: Steer,
    /// what runs: a reply, or another change to the session
    kind: Kind,
}

/// What holds a session: only one of them at a time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// a reply (`turn/start`)
    Reply,
    /// a compaction (`session/compact`)
    Compact,
    /// the files of the last turn put back (`session/undo`)
    Undo,
}

impl Kind {
    /// The `kind` `turns/active` names (none for a reply).
    fn name(self) -> Option<&'static str> {
        match self {
            Kind::Reply => None,
            Kind::Compact => Some("compact"),
            Kind::Undo => Some("undo"),
        }
    }
}

/// A turn that was let in: [Registry::end] must follow.
struct Admitted {
    slot: Arc<Slot>,
    run: Running,
}

/// What a session's controller is built from: the settings, the keys, the trust list, the project's
/// settings, the working folder, and whether the session file is there. When any of it changed, the
/// controller is built again before the next turn (what the user allowed for the session is kept).
fn fingerprint(paths: &Paths, cwd: &std::path::Path, session_file: &std::path::Path) -> String {
    let root = settings::project_root(cwd);
    let files = [paths.settings_file(), paths.secrets_file(), paths.trusted_file(), settings::project_settings_file(&root)];
    let mut out = format!("{}|{}", cwd.display(), session_file.is_file());
    for f in files {
        out.push('|');
        out.push_str(&file_revision(&f).unwrap_or_default());
    }
    out
}

impl Registry {
    pub fn new(paths: Paths) -> Arc<Registry> {
        Registry::with_idle(paths, IDLE_UNLOAD)
    }

    /// A registry whose sessions are dropped [idle] after their last turn.
    pub fn with_idle(paths: Paths, idle: Duration) -> Arc<Registry> {
        Arc::new(Registry { paths, mcp: mcp::Pool::default(), slots: Mutex::new(HashMap::new()), idle, next_turn: AtomicU64::new(0) })
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Slot>>> {
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The sessions loaded or running now, sorted.
    pub fn sessions(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.slots().keys().cloned().collect();
        ids.sort();
        ids
    }

    /// The turns that run: (session id, turn id, what runs when it is not a reply), sorted by session.
    pub fn active(&self) -> Vec<(String, String, Option<&'static str>)> {
        let mut out: Vec<(String, String, Option<&'static str>)> = self
            .slots()
            .iter()
            .filter_map(|(id, slot)| lock(&slot.run).as_ref().map(|r| (id.clone(), r.turn_id.clone(), r.kind.name())))
            .collect();
        out.sort();
        out
    }

    /// Interrupts the turn of session [id]; false when none runs.
    pub fn interrupt(&self, id: &str) -> bool {
        let slot = self.slots().get(id).cloned();
        let Some(slot) = slot else { return false };
        let run = lock(&slot.run);
        match run.as_ref() {
            Some(r) => {
                r.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Gives [text] to the reply that runs in session [id]; false when none runs (or a compaction does).
    pub fn steer(&self, id: &str, text: &str) -> bool {
        let slot = self.slots().get(id).cloned();
        let Some(slot) = slot else { return false };
        let run = lock(&slot.run);
        match run.as_ref() {
            Some(r) if r.kind == Kind::Reply && !r.cancel.is_cancelled() => {
                r.steer.push(text.to_string());
                true
            }
            _ => false,
        }
    }

    /// Interrupts every turn that connection [peer] started (it closed).
    pub fn close_peer(&self, peer: u64) {
        for slot in self.slots().values() {
            if let Some(r) = lock(&slot.run).as_ref()
                && r.peer == peer
            {
                r.cancel.cancel();
            }
        }
    }

    /// Waits until no turn runs, at most [limit]; whether none does.
    pub async fn wait_idle(&self, limit: Duration) -> bool {
        let until = tokio::time::Instant::now() + limit;
        loop {
            if self.active().is_empty() {
                return true;
            }
            if tokio::time::Instant::now() >= until {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Lets a turn into session [id], or refuses it when one already runs there.
    fn begin(&self, id: &str, peer: u64, kind: Kind) -> Result<Admitted, RpcError> {
        let mut slots = self.slots();
        let slot = slots
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(Slot { loaded: tokio::sync::Mutex::new(None), run: Mutex::new(None), ended: AtomicU64::new(0) }))
            .clone();
        let mut run = lock(&slot.run);
        if run.is_some() {
            return Err(RpcError::new(BUSY, "a turn already runs in this session"));
        }
        let n = self.next_turn.fetch_add(1, Ordering::Relaxed) + 1;
        let r = Running {
            turn_id: format!(
                "{}{n}",
                match kind {
                    Kind::Reply => "t",
                    Kind::Compact => "c",
                    Kind::Undo => "u",
                }
            ),
            peer,
            cancel: CancellationToken::new(),
            steer: Steer::default(),
            kind,
        };
        *run = Some(r.clone());
        drop(run);
        Ok(Admitted { slot, run: r })
    }

    /// The turn ended: the session is free again, and dropped after a while unless another turn
    /// comes.
    fn end(self: &Arc<Self>, id: &str, admitted: &Admitted) {
        let ended = {
            let mut run = lock(&admitted.slot.run);
            if run.as_ref().is_some_and(|r| r.turn_id == admitted.run.turn_id) {
                *run = None;
            }
            admitted.slot.ended.fetch_add(1, Ordering::Relaxed) + 1
        };
        let registry: Weak<Registry> = Arc::downgrade(self);
        let id = id.to_string();
        let idle = self.idle;
        tokio::spawn(async move {
            tokio::time::sleep(idle).await;
            if let Some(r) = registry.upgrade() {
                r.unload_if_idle(&id, ended);
            }
        });
    }

    /// Drops session [id] when no turn came since the [ended]th one ended.
    fn unload_if_idle(&self, id: &str, ended: u64) {
        let mut slots = self.slots();
        let Some(slot) = slots.get(id) else { return };
        let idle = lock(&slot.run).is_none() && slot.ended.load(Ordering::Relaxed) == ended;
        if idle {
            slots.remove(id);
        }
    }

    /// The controller of the session, built when it is not loaded or what it was built from changed.
    async fn load<'a>(
        &self,
        loaded: &'a mut Option<Loaded>,
        id: &str,
        cwd: &std::path::Path,
        ui: Arc<dyn Ui>,
    ) -> Result<&'a mut Controller, String> {
        let file = self.paths.sessions_dir().join(format!("{id}.jsonl"));
        let built_from = fingerprint(&self.paths, cwd, &file);
        if loaded.as_ref().is_some_and(|l| l.built_from == built_from) {
            let l = loaded.as_mut().unwrap();
            l.c.ui = ui;
            return Ok(&mut l.c);
        }
        let opt = Options { cwd: Some(cwd.to_path_buf()), session_id: Some(id.to_string()), interactive: true, ..Default::default() };
        let mut c = app::build_with(self.paths.clone(), &opt, move |_| ui, Some(&self.mcp)).await.map_err(|e| format!("{e:#}"))?;
        // a model-written title comes after `turn/completed` (see run_turn), not before it
        c.defer_title = true;
        if let Some(old) = loaded.take() {
            // what the user allowed for this session, and what it learned about the providers
            c.perms.approved = old.c.perms.approved;
            c.cache_refused = old.c.cache_refused;
            c.last_agent = old.c.last_agent;
            c.delegated = old.c.delegated;
        }
        // built against the file as it is now (the build may have made it)
        let built_from = fingerprint(&self.paths, cwd, &file);
        Ok(&mut loaded.insert(Loaded { c, built_from }).c)
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What `turn/start` asks for.
enum Mode {
    Send,
    Regenerate,
    Continue,
}

struct TurnRequest {
    session: String,
    mode: Mode,
    input: String,
    images: Vec<String>,
    model: Option<String>,
    /// whether the conversation keeps [Self::model] as its own (`keepModel`, true when left out); false
    /// runs this turn with it but records that the conversation keeps none, so it follows the model in use
    keep_model: bool,
    agent: Option<String>,
    /// whether the model thinks in this turn (`thinking`); left out, the settings say
    thinking: Option<bool>,
    /// what the tools may do without asking in this turn (`permissionMode`); left out, the settings say
    permission_mode: Option<settings::PermissionMode>,
    /// folders besides [Self::cwd] the tools may use without asking in this turn (`addDirs`)
    add_dirs: Vec<PathBuf>,
    cwd: PathBuf,
    /// the model `turn/started` names when the reply ends before choosing one
    shown_model: String,
}

fn bad(message: impl Into<String>) -> RpcError {
    RpcError::new(INVALID_PARAMS, message)
}

/// The `sessionId` of [params], which must follow the session id rule.
fn session_param(params: &Value) -> Result<String, RpcError> {
    match params.get("sessionId").and_then(Value::as_str) {
        Some(id) if crate::session::valid_id(id) => Ok(id.to_string()),
        _ => Err(bad("sessionId must be a session id (lowercase letters, digits and - _ .)")),
    }
}

/// `provider|model` from `provider/model` (the first `/` divides; a model id may hold more) or
/// `provider|model`.
pub fn model_reference(text: &str) -> Option<String> {
    let text = text.trim();
    let (p, m) = text.split_once('|').or_else(|| text.split_once('/'))?;
    (!p.is_empty() && !m.is_empty()).then(|| format!("{p}|{m}"))
}

/// The real folder of `/workspace[/...]` (the Linux environment's view of the app's workspace [workspace]).
pub(crate) fn outer_workspace(dir: &str, workspace: &std::path::Path) -> Option<PathBuf> {
    let rest = if dir == "/workspace" { "" } else { dir.strip_prefix("/workspace/")? };
    Some(if rest.is_empty() { workspace.to_path_buf() } else { workspace.join(rest) })
}

/// The folder a session works in: the one asked for, the one its file names, or this process's.
fn working_folder(paths: &Paths, id: &str, asked: Option<&str>) -> Result<PathBuf, RpcError> {
    if let Some(dir) = asked {
        // an app that names the folder as its Linux environment sees it (`/workspace` on Android)
        let real = crate::runner::proot::ProotEnv::detect().and_then(|env| outer_workspace(dir, &env.workspace()));
        let dir_path = real.unwrap_or_else(|| PathBuf::from(dir));
        return dir_path.canonicalize().ok().filter(|p| p.is_dir()).ok_or_else(|| bad(format!("{dir} is not a folder")));
    }
    if let Some(dir) = Session::meta_cwd(&paths.sessions_dir(), id)
        && let Ok(p) = PathBuf::from(&dir).canonicalize()
        && p.is_dir()
    {
        return Ok(p);
    }
    std::env::current_dir()
        .ok()
        .or_else(dirs::home_dir)
        .and_then(|p| p.canonicalize().ok())
        .ok_or_else(|| RpcError::new(crate::app_server::IO_ERROR, "no working folder"))
}

fn read_request(paths: &Paths, params: &Value) -> Result<TurnRequest, RpcError> {
    let session = session_param(params)?;
    let mode = match params.get("mode") {
        None | Some(Value::Null) => Mode::Send,
        Some(Value::String(m)) if m == "send" => Mode::Send,
        Some(Value::String(m)) if m == "regenerate" => Mode::Regenerate,
        Some(Value::String(m)) if m == "continue" => Mode::Continue,
        Some(_) => return Err(bad("mode must be send, regenerate or continue")),
    };
    let input = match params.get("input") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(bad("input must be a text")),
    };
    let images = match params.get("images") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(items)) => {
            let mut out = vec![];
            for i in items {
                match i.as_str() {
                    Some(u) if u.starts_with("data:image/") && u.contains(";base64,") => out.push(u.to_string()),
                    _ => return Err(bad("images must be data: URLs of images (data:image/…;base64,…)")),
                }
            }
            out
        }
        Some(_) => return Err(bad("images must be a list of data: URLs")),
    };
    if matches!(mode, Mode::Send) && input.trim().is_empty() && images.is_empty() {
        return Err(bad("input is empty"));
    }
    let agent = match params.get("agent") {
        None | Some(Value::Null) => None,
        Some(Value::String(a)) if a == "auto" || crate::agents::by_id(a).is_some() => Some(a.clone()),
        Some(_) => return Err(bad("agent must be auto or an agent id (general, coding, research, artifact, file-analysis)")),
    };
    let model = match params.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(m)) => Some(model_reference(m).ok_or_else(|| bad(format!("model \"{m}\" is not provider/model")))?),
        Some(_) => return Err(bad("model must be a text")),
    };
    let keep_model = match params.get("keepModel") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad("keepModel must be true or false")),
    };
    let thinking = match params.get("thinking") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(bad("thinking must be true or false")),
    };
    let permission_mode = match params.get("permissionMode") {
        None | Some(Value::Null) => None,
        Some(Value::String(m)) => {
            Some(settings::PermissionMode::parse(m).ok_or_else(|| bad("permissionMode must be ask, auto-edit, plan or yolo"))?)
        }
        Some(_) => return Err(bad("permissionMode must be ask, auto-edit, plan or yolo")),
    };
    let cwd = match params.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(d)) => Some(d.as_str()),
        Some(_) => return Err(bad("cwd must be a text")),
    };
    let cwd = working_folder(paths, &session, cwd)?;
    let add_dirs = match params.get("addDirs") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(items)) => {
            let mut out = vec![];
            for d in items {
                let Some(d) = d.as_str() else { return Err(bad("addDirs must be a list of folders")) };
                let p = cwd.join(d).canonicalize().ok().filter(|p| p.is_dir()).ok_or_else(|| bad(format!("{d} is not a folder")))?;
                out.push(p);
            }
            out
        }
        Some(_) => return Err(bad("addDirs must be a list of folders")),
    };
    // the model must resolve against the settings the turn will run with
    let loaded = settings::load(paths, &cwd).map_err(|e| RpcError::new(crate::app_server::INVALID_SETTINGS, format!("{e:#}")))?;
    let shown_model = model.clone().unwrap_or_else(|| loaded.settings.model.clone());
    if let Some(m) = &model {
        let pid = m.split_once('|').map(|(p, _)| p).unwrap_or_default();
        if pid != "demo" && !loaded.settings.providers.iter().any(|p| p.id == pid) {
            return Err(bad(format!("provider {pid} does not exist")));
        }
    }
    Ok(TurnRequest { session, mode, input, images, model, keep_model, agent, thinking, permission_mode, add_dirs, cwd, shown_model })
}

/// `turn/start`: lets the turn in, answers `{turnId}` and runs it on its own task.
pub(crate) fn turn_start(reg: &Arc<Registry>, peer: &Arc<Peer>, handler: &Arc<Handler>, params: &Value) -> Result<Value, RpcError> {
    let req = read_request(&reg.paths, params)?;
    let admitted = reg.begin(&req.session, peer.id, Kind::Reply)?;
    let turn_id = admitted.run.turn_id.clone();
    let reg = reg.clone();
    let peer = peer.clone();
    let handler = handler.clone();
    tokio::spawn(async move { run_turn(reg, peer, handler, req, admitted).await });
    Ok(json!({"turnId": turn_id}))
}

async fn run_turn(reg: Arc<Registry>, peer: Arc<Peer>, handler: Arc<Handler>, req: TurnRequest, admitted: Admitted) {
    let run = admitted.run.clone();
    let ui = Arc::new(RpcUi::new(peer, &req.session, &run.turn_id, run.cancel.clone(), Some(req.shown_model.clone())));
    // the turn's own writes are not announced to the connection that started it
    handler.hold_session(&req.session);
    let (outcome, meter) = {
        let mut loaded = admitted.slot.loaded.lock().await;
        match reg.load(&mut loaded, &req.session, &req.cwd, ui.clone()).await {
            Err(e) => (Outcome::Failed(format!("cannot open the session: {e}")), RunMeter::default()),
            Ok(c) => {
                c.steer = run.steer.clone();
                // AGENTS.md may have changed since the last turn (`/init`, `/memory`, an edit)
                c.reload_instructions();
                let saved = (c.settings.model.clone(), c.settings.agent.clone(), c.settings.thinking);
                let saved_mode = c.perms.mode;
                if let Some(m) = req.permission_mode {
                    c.set_mode(m);
                }
                let saved_roots = c.perms.roots.clone();
                for d in &req.add_dirs {
                    let _ = c.add_dir(d);
                }
                if let Some(m) = &req.model {
                    c.settings.model = m.clone();
                }
                // the reply's record says which model the conversation keeps: the one asked for, or none
                c.keep_model = Some(if req.keep_model { req.model.clone() } else { None });
                if let Some(a) = &req.agent {
                    c.settings.agent = a.clone();
                }
                if let Some(t) = req.thinking {
                    c.settings.thinking = t;
                }
                let start = match req.mode {
                    Mode::Send => Start::Send { input: &req.input, images: req.images.clone() },
                    Mode::Regenerate => Start::Regenerate,
                    Mode::Continue => Start::Continue,
                };
                let outcome = c.start(start, run.cancel.clone()).await;
                (c.settings.model, c.settings.agent, c.settings.thinking) = saved;
                c.set_mode(saved_mode);
                c.perms.roots = saved_roots;
                c.keep_model = None;
                c.ui = Arc::new(QuietUi);
                c.steer = Steer::default();
                (outcome, c.last_meter.clone().unwrap_or_default())
            }
        }
    };
    handler.release_session(&req.session);
    reg.end(&req.session, &admitted);
    ui.completed(&outcome, &meter);
    write_title(&admitted, &handler, &req.session, ui).await;
}

/// The title a model writes for the session's first reply, after the turn's end was announced so the
/// client never waits for it. A turn that started meanwhile has taken the wait away (its reply comes first).
async fn write_title(admitted: &Admitted, handler: &Arc<Handler>, session: &str, ui: Arc<RpcUi>) {
    let mut loaded = admitted.slot.loaded.lock().await;
    let Some(l) = loaded.as_mut() else { return };
    if l.c.pending_title.is_none() {
        return;
    }
    handler.hold_session(session);
    l.c.ui = ui;
    l.c.write_title().await;
    l.c.ui = Arc::new(QuietUi);
    handler.release_session(session);
}

/// `turn/interrupt`
pub(crate) fn turn_interrupt(reg: &Registry, params: &Value) -> Result<Value, RpcError> {
    let id = session_param(params)?;
    Ok(json!({"interrupted": reg.interrupt(&id)}))
}

/// `turn/steer`
pub(crate) fn turn_steer(reg: &Registry, params: &Value) -> Result<Value, RpcError> {
    let id = session_param(params)?;
    let text = params.get("text").and_then(Value::as_str).ok_or_else(|| bad("text must be a text"))?;
    if text.trim().is_empty() {
        return Ok(json!({"queued": false}));
    }
    Ok(json!({"queued": reg.steer(&id, text)}))
}

/// `turns/active`
pub(crate) fn turns_active(reg: &Registry) -> Value {
    let turns: Vec<Value> = reg
        .active()
        .into_iter()
        .map(|(s, t, kind)| {
            let mut v = json!({"sessionId": s, "turnId": t});
            if let Some(kind) = kind {
                v["kind"] = json!(kind);
            }
            v
        })
        .collect();
    json!({"turns": turns})
}

/// `session/compact`: summarizes the earlier part of the conversation; answers when done.
pub(crate) async fn session_compact(
    reg: &Arc<Registry>,
    peer: &Arc<Peer>,
    handler: &Arc<Handler>,
    params: &Value,
) -> Result<Value, RpcError> {
    let id = session_param(params)?;
    if !reg.paths.sessions_dir().join(format!("{id}.jsonl")).is_file() {
        return Err(bad(format!("there is no session {id}")));
    }
    let cwd = working_folder(&reg.paths, &id, None)?;
    let admitted = reg.begin(&id, peer.id, Kind::Compact)?;
    let run = admitted.run.clone();
    let ui = Arc::new(RpcUi::new(peer.clone(), &id, &run.turn_id, run.cancel.clone(), None));
    handler.hold_session(&id);
    let result = {
        let mut loaded = admitted.slot.loaded.lock().await;
        match reg.load(&mut loaded, &id, &cwd, ui).await {
            Err(e) => Err(format!("cannot open the session: {e}")),
            Ok(c) => {
                c.catch_up();
                let r = c.compact_now(&run.cancel).await;
                c.ui = Arc::new(QuietUi);
                r
            }
        }
    };
    handler.release_session(&id);
    reg.end(&id, &admitted);
    match result {
        Ok(()) => Ok(json!({})),
        Err(_) if run.cancel.is_cancelled() => Err(RpcError::new(INTERNAL_ERROR, "stopped")),
        Err(e) => Err(RpcError::new(INTERNAL_ERROR, e)),
    }
}

/// `session/undo`: puts back the files of the session's last turn that changed any, as `/undo` does,
/// and tells the model so in the session. Answers `{undone, turn, files}` (`files` as the command line
/// shows them, relative to the working folder when inside it). [BUSY] while a turn runs.
pub(crate) async fn session_undo(reg: &Arc<Registry>, peer: &Arc<Peer>, handler: &Arc<Handler>, params: &Value) -> Result<Value, RpcError> {
    let id = session_param(params)?;
    if !reg.paths.sessions_dir().join(format!("{id}.jsonl")).is_file() {
        return Err(bad(format!("there is no session {id}")));
    }
    let cwd = working_folder(&reg.paths, &id, None)?;
    let admitted = reg.begin(&id, peer.id, Kind::Undo)?;
    // the note to the model is written by this server: the client reads the session again itself
    handler.hold_session(&id);
    let result = {
        let mut loaded = admitted.slot.loaded.lock().await;
        match reg.load(&mut loaded, &id, &cwd, Arc::new(QuietUi)).await {
            Err(e) => Err(format!("cannot open the session: {e}")),
            Ok(c) => {
                c.catch_up();
                match c.undo() {
                    Ok(r) => {
                        Ok(r.map(|(turn, paths)| (turn, paths.iter().map(|p| crate::tools::shown_path(&c.cwd, p)).collect::<Vec<_>>())))
                    }
                    Err(e) => Err(format!("{e:#}")),
                }
            }
        }
    };
    handler.release_session(&id);
    reg.end(&id, &admitted);
    match result {
        Ok(Some((turn, files))) => Ok(json!({"undone": true, "turn": turn, "files": files})),
        Ok(None) => Ok(json!({"undone": false, "turn": null, "files": []})),
        Err(e) => Err(RpcError::new(INTERNAL_ERROR, e)),
    }
}

/// What the next request of controller [c] would take, as `/context` counts it, with [input] as the
/// message and [model] (`provider|model`) in place of the controller's own when given.
fn context_of(c: &mut Controller, model: Option<&str>, input: &str) -> Value {
    let saved = c.settings.model.clone();
    if let Some(m) = model {
        c.settings.model = m.to_string();
    }
    let agent = c.last_agent.unwrap_or(&crate::agents::CODING);
    let out = match c.resolve(&c.settings.model) {
        Ok((_, m)) => {
            let instructions = crate::compaction::estimate_tokens(&c.system_prompt(agent, &m));
            let tools = crate::compaction::estimate_tokens(&serde_json::to_string(&c.tool_specs(agent)).unwrap_or_default());
            let conversation = crate::compaction::estimate_messages(&c.session.history);
            let input_tokens = crate::compaction::estimate_tokens(input);
            json!({
                "model": c.settings.model,
                "instructions": instructions,
                "tools": tools,
                "conversation": conversation,
                "input": input_tokens,
                "total": instructions + tools + conversation + input_tokens,
                "context": m.context_tokens,
                "line": c.context_line(agent, input),
            })
        }
        Err(e) => json!({"model": c.settings.model, "error": e}),
    };
    c.settings.model = saved;
    out
}

/// `session/context` `{sessionId?, input?, model?, cwd?}`: the tokens the next request of the session
/// would take, in the parts `/context` shows (`instructions`, `tools`, `conversation`, `input`, `total`,
/// the model's `context` or 0, and the command line's own `line`). A session without a file (or none
/// named) is counted as a new conversation in [cwd], and nothing is written. [BUSY] while a turn runs.
pub(crate) async fn session_context(reg: &Arc<Registry>, params: &Value) -> Result<Value, RpcError> {
    let id = match params.get("sessionId") {
        None | Some(Value::Null) => None,
        Some(_) => Some(session_param(params)?),
    };
    let text = |key: &str| match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(bad(format!("{key} must be a text"))),
    };
    let input = text("input")?.unwrap_or_default();
    let model = match text("model")? {
        None => None,
        Some(m) => Some(model_reference(&m).ok_or_else(|| bad(format!("model \"{m}\" is not provider/model")))?),
    };
    let asked = text("cwd")?;
    let file = id.as_ref().map(|id| reg.paths.sessions_dir().join(format!("{id}.jsonl")));
    // a loaded session is counted with its own controller, as its next turn sees it
    if let Some(id) = &id {
        let slot = reg.slots().get(id).cloned();
        if let Some(slot) = slot {
            let Ok(mut loaded) = slot.loaded.try_lock() else {
                return Err(RpcError::new(BUSY, "a turn runs in this session"));
            };
            if let Some(l) = loaded.as_mut()
                && file.as_ref().is_some_and(|f| l.built_from == fingerprint(&reg.paths, &l.c.cwd, f))
            {
                l.c.catch_up();
                return Ok(context_of(&mut l.c, model.as_deref(), &input));
            }
        }
    }
    let cwd = working_folder(&reg.paths, id.as_deref().unwrap_or_default(), asked.as_deref())?;
    let has_file = file.as_ref().is_some_and(|f| f.is_file());
    let opt = Options {
        cwd: Some(cwd),
        session_id: if has_file { id.clone() } else { None },
        // a conversation that has no file yet gets none from counting
        no_session: true,
        interactive: true,
        ..Default::default()
    };
    let quiet: Arc<dyn Ui> = Arc::new(QuietUi);
    let mut c = app::build_with(reg.paths.clone(), &opt, move |_| quiet, Some(&reg.mcp))
        .await
        .map_err(|e| RpcError::new(INTERNAL_ERROR, format!("{e:#}")))?;
    Ok(context_of(&mut c, model.as_deref(), &input))
}

/// The tools the user said not to ask about again in session [id] (`acceptForSession`), sorted; empty
/// when the session is not loaded. With [revoke], those (all of them when it is empty) are asked about
/// again from the next call on. [BUSY] while a turn runs.
async fn session_approved(reg: &Registry, id: &str, revoke: Option<&[String]>) -> Result<Vec<String>, RpcError> {
    let slot = reg.slots().get(id).cloned();
    let Some(slot) = slot else { return Ok(vec![]) };
    let Ok(mut loaded) = slot.loaded.try_lock() else {
        return Err(RpcError::new(BUSY, "a turn runs in this session"));
    };
    let Some(l) = loaded.as_mut() else { return Ok(vec![]) };
    let approved = &mut l.c.perms.approved;
    let mut out: Vec<String> = match revoke {
        None => approved.iter().cloned().collect(),
        Some([]) => approved.drain().collect(),
        Some(tools) => tools.iter().filter(|t| approved.remove(*t)).cloned().collect(),
    };
    out.sort();
    Ok(out)
}

/// `session/approvals` `{sessionId}` → `{tools}`: what the user said not to ask about again in the session.
pub(crate) async fn session_approvals(reg: &Arc<Registry>, params: &Value) -> Result<Value, RpcError> {
    let id = session_param(params)?;
    Ok(json!({"tools": session_approved(reg, &id, None).await?}))
}

/// `session/revoke` `{sessionId, tools?}` → `{revoked}`: those tools (every one when left out or empty) ask again.
pub(crate) async fn session_revoke(reg: &Arc<Registry>, params: &Value) -> Result<Value, RpcError> {
    let id = session_param(params)?;
    let tools = match params.get("tools") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(items)) => items
            .iter()
            .map(|t| t.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| bad("tools must be a list of texts"))?,
        Some(_) => return Err(bad("tools must be a list of texts")),
    };
    Ok(json!({"revoked": session_approved(reg, &id, Some(&tools)).await?}))
}

#[cfg(test)]
#[path = "turns_tests.rs"]
mod tests;
