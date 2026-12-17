//! `shell_session`: programs that run for a long time and are talked to (a read-eval loop, an installer
//! that asks questions, a command-line agent), in the Android app's Linux environment.
//!
//! Each session is a child process (proot, and inside it `script`, which gives the program a pseudo
//! terminal: see [`ProotEnv::session_command`]) whose output is kept in a ring buffer and whose input is
//! written to its stdin. A read takes the bytes since the last one and feeds them to a [`Screen`], and
//! the model reads that screen. The app does the same (`ShellSessions.kt` and `shell_sessions.dart`);
//! the tool has the app's name, parameters and description.
//!
//! Nothing here decides whether a command may run: the caller has done that (the approval card).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use super::proot::{self, ProotEnv, ProotSettings};
use super::screen::Screen;
use crate::llm::ToolSpec;
use crate::secrets::{env_name, legacy_env_name, redaction};

pub const NAME: &str = "shell_session";
pub const ACTIONS: &[&str] = &["start", "send", "read", "stop", "list"];

/// What the app's settings allow for a session (its `[gui]` table).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSettings {
    pub max_sessions: usize,
    /// A session nobody reads or writes for this long is stopped (0: never).
    pub idle_minutes: u64,
    /// How long a start, a send or a read waits for output when the model does not say.
    pub wait_ms: u64,
    pub max_wait_ms: u64,
    pub cols: u16,
    pub rows: u16,
    /// Lines that scrolled off the screen and are kept for the next read.
    pub scrollback: usize,
    /// What is kept of a session's output between two reads.
    pub buffer_kb: usize,
}

impl Default for SessionSettings {
    fn default() -> Self {
        SessionSettings {
            max_sessions: 3,
            idle_minutes: 15,
            wait_ms: 1500,
            max_wait_ms: 30_000,
            cols: 120,
            rows: 40,
            scrollback: 500,
            buffer_kb: 256,
        }
    }
}

impl SessionSettings {
    /// The settings in the app's `[gui]` table, with the app's defaults and bounds.
    pub fn from_gui(gui: &Value) -> SessionSettings {
        let d = SessionSettings::default();
        let n = |key: &str, fallback: i64, lo: i64, hi: i64| gui.get(key).and_then(Value::as_i64).unwrap_or(fallback).clamp(lo, hi);
        SessionSettings {
            max_sessions: n("shellSessionMax", d.max_sessions as i64, 1, 20) as usize,
            idle_minutes: n("shellSessionIdleMinutes", d.idle_minutes as i64, 0, 1440) as u64,
            wait_ms: n("shellSessionWaitMs", d.wait_ms as i64, 0, 120_000) as u64,
            max_wait_ms: n("shellSessionMaxWaitSeconds", 30, 1, 120) as u64 * 1000,
            cols: n("shellSessionCols", d.cols as i64, 20, 400) as u16,
            rows: n("shellSessionRows", d.rows as i64, 5, 200) as u16,
            scrollback: n("shellSessionScrollback", d.scrollback as i64, 0, 5000) as usize,
            buffer_kb: n("shellSessionBufferKb", d.buffer_kb as i64, 16, 8192) as usize,
        }
    }
}

/// The base description of the tool, as the app has it (`Protocol.shellSession`).
const BASE_DESCRIPTION: &str = "Talk to a program that keeps running and asks for input, in the Linux environment: a read-eval loop \
(python3, node), an installer with questions, a command-line agent. \
action \"start\" runs command under a pseudo terminal (cwd and secrets as for run_command) and answers with \
a session id; \"send\" types input and presses keys in session; \"read\" only looks again (use it while the \
program is still working); \"stop\" ends it; \"list\" lists the sessions. Every answer is the terminal \
screen as a person would see it, plus the lines that scrolled off since the last answer. \
input is typed as it is (a line break is the Enter key); keys are names pressed after the input: \
Enter, Tab, Esc, Up, Down, Left, Right, Backspace, Delete, Home, End, PageUp, PageDown, Space, \
Ctrl-C, Ctrl-D, Ctrl-<letter>. wait_ms is how long to wait for output before answering. \
A command that does not need talking to is better run with run_command. {{secret:ID}} may stand in \
command (as for run_command), and in input only for a secret the session was started with; the user \
approves it every time.";

/// The tool's definition, with what the settings allow written into its description (the model cannot
/// look the limits up). [confirm]: the user approves every start and every input. [usable]: the secrets
/// the model may write as placeholders, with the hosts each may go to (ids and hosts, never values).
pub fn spec(s: &SessionSettings, confirm: bool, usable: &[(String, Vec<String>)]) -> ToolSpec {
    let idle = if s.idle_minutes == 0 { "ever is kept".to_string() } else { format!("{} minutes is stopped", s.idle_minutes) };
    let mut description = format!(
        "{BASE_DESCRIPTION} At most {} sessions run at once; one that nobody uses for {idle}. The terminal is {} columns wide and \
{} rows high. The user approves a session that reaches outside the sandbox, one given a \
secret, and what is typed into a session in the same cases. In input, {{{{secret:ID}}}} becomes a reference \
to the environment variable (right for a shell); a program that is not a shell reads AINUM_SECRET_<ID> itself.",
        s.max_sessions, s.cols, s.rows
    );
    if confirm {
        description.push_str(" The user approves every start and every input first.");
    }
    description.push_str(&placeholder_hint(usable));
    ToolSpec { name: NAME.into(), description, parameters: parameters() }
}

/// The parameters, as the app has them.
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": ACTIONS},
            "command": {"type": "string"},
            "cwd": {"type": "string"},
            "session": {"type": "string"},
            "input": {"type": "string"},
            "keys": {"type": "array", "items": {"type": "string"}},
            "wait_ms": {"type": "integer"},
            "secrets": {"type": "array", "items": {"type": "string"}},
        },
        "required": ["action"],
        "additionalProperties": false,
    })
}

fn placeholder_hint(usable: &[(String, Vec<String>)]) -> String {
    if usable.is_empty() {
        return String::new();
    }
    let list: Vec<String> = usable.iter().map(|(id, hosts)| format!("{id} → {}", hosts.join(", "))).collect();
    format!(
        " Secrets you may write as {{{{secret:ID}}}} in the command (id → the hosts it may be sent to): {}. \
The app puts the value in only at the moment of use, rejects a command that writes another address \
with one of them (and says \"nothing was run\"), and the user approves such a command every time; \
write the whole https:// address in the command so that it can be checked. \
A script written with a here-document reads the key from the variable AINUM_SECRET_<ID in capitals, - as _> \
({{{{secret:ID}}}} is not replaced inside the here-document, so that the key is never written to a file).",
        list.join("; ")
    )
}

// ------------------------------------------------------------------------ keys

/// The bytes of key [name] (`Enter`, `Ctrl-C`, `ctrl+d` ...); None when it is not a key this knows.
pub fn key_bytes(name: &str) -> Option<String> {
    let key: String = name.trim().to_lowercase().replace('+', "-").replace(' ', "");
    let named = match key.as_str() {
        "enter" | "return" => "\r",
        "tab" => "\t",
        "esc" | "escape" => "\x1b",
        "space" => " ",
        "backspace" => "\x7f",
        "delete" => "\x1b[3~",
        "up" => "\x1b[A",
        "down" => "\x1b[B",
        "right" => "\x1b[C",
        "left" => "\x1b[D",
        "home" => "\x1b[H",
        "end" => "\x1b[F",
        "pageup" => "\x1b[5~",
        "pagedown" => "\x1b[6~",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.into());
    }
    let letter = key.strip_prefix("ctrl-").or_else(|| key.strip_prefix("c-"))?;
    let mut chars = letter.chars();
    match (chars.next(), chars.next()) {
        (Some(c @ 'a'..='z'), None) => Some(((c as u8 - b'a' + 1) as char).to_string()),
        _ => None,
    }
}

/// What a model typed as text: a line break is the Enter key.
pub fn typed(text: &str) -> String {
    text.replace("\r\n", "\r").replace('\n', "\r")
}

// ------------------------------------------------------------------------ secrets

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{\s*secret\s*:\s*([A-Za-z0-9][A-Za-z0-9_.\-]{0,63})\s*\}\}").unwrap());

/// [text] with each `{{secret:ID}}` turned into a reference to the variable that holds the value (never the
/// value itself, so it is not written into a shell's history or a file): `"${AINUM_SECRET_ID}"` in the open,
/// `${AINUM_SECRET_ID}` in double quotes, and in single quotes the quote is closed and opened around it.
/// The ids used, lower case, once each.
pub fn rewrite_placeholders(text: &str) -> (String, Vec<String>) {
    #[derive(Clone, Copy, PartialEq)]
    enum Q {
        Open,
        Single,
        Double,
    }
    let mut out = String::new();
    let mut ids: Vec<String> = Vec::new();
    let mut state = Q::Open;
    let mut last = 0;
    let mut escaped = false;
    let matches: Vec<(usize, usize, String)> =
        PLACEHOLDER.captures_iter(text).map(|c| (c.get(0).unwrap().start(), c.get(0).unwrap().end(), c[1].to_lowercase())).collect();
    let mut next = 0;
    let mut i = 0;
    while i < text.len() {
        if next < matches.len() && matches[next].0 == i {
            let (start, end, id) = &matches[next];
            out.push_str(&text[last..*start]);
            let var = env_name(id);
            out.push_str(&match state {
                Q::Open => format!("\"${{{var}}}\""),
                Q::Double => format!("${{{var}}}"),
                Q::Single => format!("'\"${{{var}}}\"'"),
            });
            if !ids.contains(id) {
                ids.push(id.clone());
            }
            last = *end;
            i = *end;
            next += 1;
            escaped = false;
            continue;
        }
        let c = text[i..].chars().next().unwrap_or(' ');
        if escaped {
            escaped = false;
        } else {
            match (state, c) {
                (Q::Open | Q::Double, '\\') => escaped = true,
                (Q::Open, '\'') => state = Q::Single,
                (Q::Single, '\'') => state = Q::Open,
                (Q::Open, '"') => state = Q::Double,
                (Q::Double, '"') => state = Q::Open,
                _ => {}
            }
        }
        i += c.len_utf8();
    }
    out.push_str(&text[last..]);
    (out, ids)
}

/// [text] without the values of a session's secrets ([id_values]: id -> value), in every form a program may
/// print them in. [screen]: the end is where a program is still writing, so the start of a value at the very
/// end is taken out too.
fn redact(text: &str, id_values: &BTreeMap<String, String>, screen: bool) -> String {
    if id_values.is_empty() { text.to_string() } else { redaction::redact(text, id_values, screen) }
}

// ------------------------------------------------------------------------ one session

struct Ring {
    buf: Vec<u8>,
    total: u64,
}

impl Ring {
    fn new(capacity: usize) -> Ring {
        Ring { buf: vec![0; capacity.max(4096)], total: 0 }
    }

    fn push(&mut self, data: &[u8]) {
        let cap = self.buf.len() as u64;
        for (i, b) in data.iter().enumerate() {
            self.buf[((self.total + i as u64) % cap) as usize] = *b;
        }
        self.total += data.len() as u64;
    }

    /// The bytes since [from], where the next read starts, and whether some were overwritten before
    /// they were read.
    fn since(&self, from: u64) -> (Vec<u8>, u64, bool) {
        let cap = self.buf.len() as u64;
        let oldest = self.total.saturating_sub(cap);
        let start = from.clamp(oldest, self.total);
        let out = (start..self.total).map(|i| self.buf[(i % cap) as usize]).collect();
        (out, self.total, from < oldest)
    }
}

struct Shared {
    ring: Mutex<Ring>,
    /// None while it runs; then its exit code (None again for a signal).
    exit: Mutex<Option<Option<i32>>>,
    stopped_by: Mutex<Option<String>>,
    last_used: Mutex<Instant>,
    /// Bumped on every new output and when the process ends.
    tick: tokio::sync::watch::Sender<u64>,
}

impl Shared {
    fn alive(&self) -> bool {
        self.exit.lock().map(|e| e.is_none()).unwrap_or(false)
    }
    fn exit_code(&self) -> Option<i32> {
        self.exit.lock().ok().and_then(|e| e.flatten())
    }
    fn touch(&self) {
        if let Ok(mut t) = self.last_used.lock() {
            *t = Instant::now();
        }
    }
}

struct Session {
    id: String,
    /// What the model and the card see of the command (as the model wrote it, placeholders and all).
    label: String,
    /// id -> value of the secrets this session was given (taken out of every screen).
    id_values: BTreeMap<String, String>,
    settings: SessionSettings,
    shared: Arc<Shared>,
    stdin: tokio::sync::Mutex<Option<tokio::process::ChildStdin>>,
    kill: CancellationToken,
    screen: Mutex<Screen>,
    offset: Mutex<u64>,
    idle: Duration,
}

impl Session {
    fn stop(&self, reason: &str) {
        if let Ok(mut s) = self.shared.stopped_by.lock()
            && s.is_none()
        {
            *s = Some(reason.to_string());
        }
        self.kill.cancel();
    }
}

/// What a model sees of a session after it started, was written to or was read: the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionView {
    pub id: String,
    pub command: String,
    pub screen: String,
    pub scrolled: Vec<String>,
    pub alive: bool,
    pub exit: Option<i32>,
    pub stopped_by: Option<String>,
    /// The program wrote more than the buffer held between two reads: some of it is gone.
    pub lost: bool,
    pub cols: usize,
    pub rows: usize,
}

impl SessionView {
    pub fn status(&self) -> String {
        if self.alive {
            return "running".into();
        }
        let why = match self.stopped_by.as_deref() {
            Some("idle") => Some("stopped by the app: nobody used it for too long"),
            Some("workspace") => Some("stopped by the app: the workspace is full"),
            Some("removed") => Some("stopped by the app: the Linux environment was removed"),
            Some("stopped") => Some("stopped"),
            _ => None,
        };
        match why {
            Some(w) => w.into(),
            None => format!("ended{}", self.exit.map(|c| format!(" with exit code {c}")).unwrap_or_default()),
        }
    }

    /// The text the model reads.
    pub fn describe(&self) -> String {
        let mut b = format!("session {} · {} · {}x{}\n$ {}", self.id, self.status(), self.cols, self.rows, self.command);
        if self.lost {
            b.push_str("\n(Some output was lost: the program wrote more than could be kept between two reads.)");
        }
        if !self.scrolled.is_empty() {
            b.push_str(&format!("\n--- scrolled off the screen ({} lines) ---\n{}", self.scrolled.len(), self.scrolled.join("\n")));
        }
        b.push_str("\n--- screen ---\n");
        b.push_str(if self.screen.is_empty() { "(empty)" } else { &self.screen });
        b
    }
}

// ------------------------------------------------------------------------ the sessions of this process

/// A program to start as a session: its command line and the environment of that process.
pub struct Launch {
    pub line: Vec<String>,
    /// The process gets only these variables (true) or these on top of this process's own (false).
    pub clear_env: bool,
    pub env: Vec<(String, String)>,
    /// The folder whose size is watched while sessions run, with its limit (0: not watched).
    pub workspace: Option<(PathBuf, u64)>,
}

/// Every session this process started. One per process: a session outlives the turn that started it.
pub struct Sessions {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    list: Vec<Arc<Session>>,
    counter: u64,
    reaper: bool,
}

/// The sessions of this process.
pub fn sessions() -> &'static Arc<Sessions> {
    static ALL: LazyLock<Arc<Sessions>> = LazyLock::new(|| Arc::new(Sessions::new()));
    &ALL
}

impl Default for Sessions {
    fn default() -> Self {
        Sessions::new()
    }
}

impl Sessions {
    pub fn new() -> Sessions {
        Sessions { inner: Mutex::new(Inner::default()) }
    }

    fn get(&self, id: &str) -> Result<Arc<Session>, String> {
        let inner = self.inner.lock().map_err(|_| "the sessions are not usable".to_string())?;
        let id = id.trim();
        inner.list.iter().find(|s| s.id == id).cloned().ok_or_else(|| {
            let ids: Vec<&str> = inner.list.iter().map(|s| s.id.as_str()).collect();
            format!(
                "There is no session \"{id}\". Sessions this run has started: {}.",
                if ids.is_empty() { "none".to_string() } else { ids.join(", ") }
            )
        })
    }

    /// The ids of the secrets session [id] was started with (a line typed into it may name only those).
    pub fn ids_of(&self, id: &str) -> BTreeSet<String> {
        self.get(id).map(|s| s.id_values.keys().cloned().collect()).unwrap_or_default()
    }

    /// Starts [launch] as a session and reads its first screen. Must run inside a tokio runtime.
    pub async fn start(
        self: &Arc<Self>,
        launch: Launch,
        label: &str,
        id_values: BTreeMap<String, String>,
        settings: &SessionSettings,
        wait_ms: Option<u64>,
        cancel: &CancellationToken,
    ) -> Result<SessionView, String> {
        let id = {
            let mut inner = self.inner.lock().map_err(|_| "the sessions are not usable".to_string())?;
            inner
                .list
                .retain(|s| s.shared.alive() || s.shared.last_used.lock().map(|t| t.elapsed() < Duration::from_secs(60)).unwrap_or(false));
            let running = inner.list.iter().filter(|s| s.shared.alive()).count();
            if running >= settings.max_sessions {
                return Err(format!("{running} sessions are running already (the most allowed): stop one first"));
            }
            let mut c = tokio::process::Command::new(&launch.line[0]);
            c.args(&launch.line[1..])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            if launch.clear_env {
                c.env_clear();
            }
            c.envs(launch.env.iter().cloned());
            let mut child = c.spawn().map_err(|e| format!("cannot start the session: {e}"))?;
            inner.counter += 1;
            let id = format!("s{}", inner.counter);
            let (tick, _) = tokio::sync::watch::channel(0u64);
            let shared = Arc::new(Shared {
                ring: Mutex::new(Ring::new(settings.buffer_kb * 1024)),
                exit: Mutex::new(None),
                stopped_by: Mutex::new(None),
                last_used: Mutex::new(Instant::now()),
                tick,
            });
            let kill = CancellationToken::new();
            let stdin = child.stdin.take();
            let readers: Vec<tokio::task::JoinHandle<()>> = [
                child.stdout.take().map(|p| spawn_reader(p, shared.clone())),
                child.stderr.take().map(|p| spawn_reader(p, shared.clone())),
            ]
            .into_iter()
            .flatten()
            .collect();
            {
                let shared = shared.clone();
                let kill = kill.clone();
                tokio::spawn(async move {
                    let status = tokio::select! {
                        st = child.wait() => st.ok(),
                        _ = kill.cancelled() => {
                            let _ = child.kill().await;
                            child.wait().await.ok()
                        }
                    };
                    // what it wrote last comes before the end is announced
                    for r in readers {
                        let _ = tokio::time::timeout(Duration::from_secs(1), r).await;
                    }
                    if let Ok(mut e) = shared.exit.lock() {
                        *e = Some(status.and_then(|s| s.code()));
                    }
                    shared.tick.send_modify(|n| *n += 1);
                });
            }
            let session = Arc::new(Session {
                id: id.clone(),
                label: label.to_string(),
                id_values,
                settings: settings.clone(),
                shared: shared.clone(),
                stdin: tokio::sync::Mutex::new(stdin),
                kill: kill.clone(),
                screen: Mutex::new(Screen::new(settings.cols as usize, settings.rows as usize, settings.scrollback)),
                offset: Mutex::new(0),
                idle: Duration::from_secs(settings.idle_minutes * 60),
            });
            inner.list.push(session);
            let start_reaper = !inner.reaper;
            inner.reaper = true;
            if start_reaper {
                self.clone().spawn_reaper(launch.workspace.clone());
            }
            id
        };
        let session = self.get(&id)?;
        Ok(pull(&session, wait_ms.unwrap_or(settings.wait_ms), cancel).await)
    }

    /// Types [text] and presses [keys] (in that order), then reads what the program does.
    pub async fn send(
        &self,
        id: &str,
        text: &str,
        keys: &[String],
        wait_ms: Option<u64>,
        cancel: &CancellationToken,
    ) -> Result<SessionView, String> {
        let session = self.get(id)?;
        let mut bytes = typed(text);
        for key in keys {
            match key_bytes(key) {
                Some(b) => bytes.push_str(&b),
                None => {
                    return Err(format!(
                        "Unknown key: \"{key}\". Use Enter, Tab, Esc, Up, Down, Left, Right, Backspace, Delete, Home, End, PageUp, PageDown, Space or Ctrl-<letter>."
                    ));
                }
            }
        }
        session.shared.touch();
        if !bytes.is_empty() {
            if !session.shared.alive() {
                return Err("the session has ended".into());
            }
            let mut stdin = session.stdin.lock().await;
            let pipe = stdin.as_mut().ok_or("the session has ended")?;
            pipe.write_all(bytes.as_bytes()).await.map_err(|e| format!("cannot write to the session: {e}"))?;
            pipe.flush().await.map_err(|e| format!("cannot write to the session: {e}"))?;
        }
        Ok(pull(&session, wait_ms.unwrap_or(session.settings.wait_ms), cancel).await)
    }

    pub async fn read(&self, id: &str, wait_ms: Option<u64>, cancel: &CancellationToken) -> Result<SessionView, String> {
        let session = self.get(id)?;
        Ok(pull(&session, wait_ms.unwrap_or(session.settings.wait_ms), cancel).await)
    }

    pub fn stop(&self, id: &str) -> Result<(), String> {
        self.get(id)?.stop("stopped");
        Ok(())
    }

    /// Stops every running session ([reason]: `workspace`, `removed` ...).
    pub fn stop_all(&self, reason: &str) {
        if let Ok(inner) = self.inner.lock() {
            for s in inner.list.iter().filter(|s| s.shared.alive()) {
                s.stop(reason);
            }
        }
    }

    pub fn any_alive(&self) -> bool {
        self.inner.lock().map(|i| i.list.iter().any(|s| s.shared.alive())).unwrap_or(false)
    }

    /// One line for each session this process has started.
    pub fn list(&self) -> String {
        let Ok(inner) = self.inner.lock() else { return "No sessions.".into() };
        if inner.list.is_empty() {
            return "No sessions.".into();
        }
        inner
            .list
            .iter()
            .map(|s| format!("- {}: {} · $ {}", s.id, if s.shared.alive() { "running" } else { "ended" }, s.label))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Stops sessions nobody used for their idle time, and all of them when the workspace is over its
    /// limit; ends when no session runs.
    fn spawn_reaper(self: Arc<Self>, workspace: Option<(PathBuf, u64)>) {
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let list: Vec<Arc<Session>> = self.inner.lock().map(|i| i.list.clone()).unwrap_or_default();
                for s in &list {
                    let idle_for = s.shared.last_used.lock().map(|t| t.elapsed()).unwrap_or_default();
                    if s.shared.alive() && !s.idle.is_zero() && idle_for > s.idle {
                        s.stop("idle");
                    }
                }
                if let Some((dir, limit)) = &workspace
                    && *limit > 0
                    && self.any_alive()
                {
                    let (dir, limit) = (dir.clone(), *limit);
                    let size = tokio::task::spawn_blocking(move || proot::size_of(&dir, limit + 1)).await.unwrap_or(0);
                    if size > limit {
                        self.stop_all("workspace");
                    }
                }
                if !self.any_alive() {
                    if let Ok(mut i) = self.inner.lock() {
                        i.reaper = false;
                    }
                    return;
                }
            }
        });
    }
}

fn spawn_reader<R: tokio::io::AsyncRead + Unpin + Send + 'static>(mut pipe: R, shared: Arc<Shared>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut chunk = vec![0u8; 8192];
        loop {
            match pipe.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut r) = shared.ring.lock() {
                        r.push(&chunk[..n]);
                    }
                    shared.tick.send_modify(|t| *t += 1);
                }
            }
        }
    })
}

/// Reads the new output of [s], waiting up to [wait_ms] for the first of it and then until the program has
/// been quiet for a moment (output comes in bursts), and feeds the screen.
async fn pull(s: &Session, wait_ms: u64, cancel: &CancellationToken) -> SessionView {
    const SETTLE: Duration = Duration::from_millis(300);
    s.shared.touch();
    let from = s.offset.lock().map(|o| *o).unwrap_or(0);
    let total = || s.shared.ring.lock().map(|r| r.total).unwrap_or(0);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms.min(s.settings.max_wait_ms));
    let mut rx = s.shared.tick.subscribe();
    // the first output
    while total() <= from && s.shared.alive() {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep_until(deadline) => break,
            r = rx.changed() => if r.is_err() { break },
        }
    }
    // then a quiet moment
    if total() > from {
        while s.shared.alive() && tokio::time::Instant::now() < deadline && !cancel.is_cancelled() {
            let quiet = tokio::time::sleep(SETTLE.min(deadline - tokio::time::Instant::now()));
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = quiet => break,
                r = rx.changed() => if r.is_err() { break },
            }
        }
    }
    let (data, next, lost) = s.shared.ring.lock().map(|r| r.since(from)).unwrap_or((vec![], from, false));
    if let Ok(mut o) = s.offset.lock() {
        *o = next;
    }
    let (screen, scrolled, cols, rows) = match s.screen.lock() {
        Ok(mut sc) => {
            sc.feed(&data);
            (sc.text(), sc.take_scrolled(), sc.cols, sc.rows)
        }
        Err(_) => (String::new(), vec![], 0, 0),
    };
    SessionView {
        id: s.id.clone(),
        command: s.label.clone(),
        screen: redact(&screen, &s.id_values, true),
        scrolled: scrolled.iter().map(|l| redact(l, &s.id_values, false)).collect(),
        alive: s.shared.alive(),
        exit: s.shared.exit_code(),
        stopped_by: s.shared.stopped_by.lock().ok().and_then(|g| g.clone()),
        lost,
        cols,
        rows,
    }
}

// ------------------------------------------------------------------------ the tool

/// What a call of the tool hands back: the text for the model, whether it worked, one line for the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub content: String,
    pub ok: bool,
    pub summary: String,
}

impl Answer {
    fn ok(content: String, summary: String) -> Answer {
        Answer { content, ok: true, summary }
    }
    fn err(msg: impl Into<String>) -> Answer {
        let m = msg.into();
        Answer { content: m.clone(), ok: false, summary: m }
    }
}

/// What a call needs besides its arguments.
pub struct Context<'a> {
    pub settings: &'a SessionSettings,
    /// The value of a secret the model may use, by id (lower case); None for one it may not.
    pub value_of: &'a (dyn Fn(&str) -> Option<String> + Sync),
    pub cancel: &'a CancellationToken,
}

/// The Linux environment a session starts in.
pub fn proot_launch(
    env: &ProotEnv,
    ps: &ProotSettings,
    command: &str,
    cwd: &str,
    vars: &[(String, String)],
    s: &SessionSettings,
) -> Result<Launch, String> {
    if let Some(problem) = env.problem() {
        return Err(problem);
    }
    if command.contains('\0') {
        return Err("the command has a NUL character".into());
    }
    for (name, value) in vars {
        if !proot::valid_var_name(name) {
            return Err(format!("not a usable name for a secret: {name}"));
        }
        if value.contains('\0') {
            return Err("a secret has a NUL character".into());
        }
    }
    env.prepare();
    Ok(Launch {
        line: env.session_command(command, &env.inner_cwd(cwd), vars, s.cols, s.rows),
        clear_env: true,
        env: env.proot_vars(ps),
        workspace: Some((env.workspace(), ps.workspace_limit_bytes)),
    })
}

/// The ids a `start` uses: those written as placeholders in its command and those named in `secrets`.
pub fn secret_ids(args: &Map<String, Value>) -> Vec<String> {
    let mut ids = rewrite_placeholders(args.get("command").and_then(Value::as_str).unwrap_or("")).1;
    for id in rewrite_placeholders(args.get("input").and_then(Value::as_str).unwrap_or("")).1 {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if let Some(Value::Array(list)) = args.get("secrets") {
        for v in list.iter().filter_map(Value::as_str) {
            let id = v.trim().to_lowercase();
            if !id.is_empty() && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

/// Runs one call of `shell_session` in the Android app's Linux environment.
pub async fn call(args: &Map<String, Value>, env: &ProotEnv, ps: &ProotSettings, ctx: &Context<'_>) -> Answer {
    call_with(sessions(), args, ctx, &|command, cwd, vars| proot_launch(env, ps, command, cwd, vars, ctx.settings)).await
}

type Launcher<'a> = dyn Fn(&str, &str, &[(String, String)]) -> Result<Launch, String> + Sync + 'a;

/// [call] with the sessions and the way a session is started given (tests start plain programs).
pub async fn call_with(all: &Arc<Sessions>, args: &Map<String, Value>, ctx: &Context<'_>, launch: &Launcher<'_>) -> Answer {
    let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("");
    let action = s("action").trim();
    let id = s("session").trim();
    let wait = args.get("wait_ms").and_then(Value::as_u64).map(|w| w.min(ctx.settings.max_wait_ms));
    match action {
        "start" => {
            let command = s("command").trim();
            if command.is_empty() {
                return Answer::err("start needs a command.");
            }
            let (prepared, mut ids) = rewrite_placeholders(command);
            for id in secret_ids(args) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            let mut vars = Vec::new();
            let mut id_values = BTreeMap::new();
            let mut unknown = Vec::new();
            for id in &ids {
                match (ctx.value_of)(id) {
                    Some(v) => {
                        vars.push((env_name(id), v.clone()));
                        vars.push((legacy_env_name(id), v.clone()));
                        id_values.insert(id.clone(), v);
                    }
                    None => unknown.push(id.as_str()),
                }
            }
            if !unknown.is_empty() {
                return Answer::err(format!("Nothing was run: secret {} cannot be used here.", unknown.join(", ")));
            }
            let cwd = match s("cwd").trim() {
                "" => "/workspace",
                c => c,
            };
            let l = match launch(&prepared, cwd, &vars) {
                Ok(l) => l,
                Err(e) => return Answer::err(format!("The session could not be used: {}", redact(&e, &id_values, false))),
            };
            match all.start(l, command, id_values.clone(), ctx.settings, wait, ctx.cancel).await {
                Ok(view) => {
                    let note = if ids.is_empty() { String::new() } else { format!("  (secrets: {})", ids.join(", ")) };
                    Answer::ok(view.describe(), format!("session {}: $ {command}{note}", view.id))
                }
                Err(e) => Answer::err(format!("The session could not be used: {}", redact(&e, &id_values, false))),
            }
        }
        "send" => {
            let input = s("input");
            let keys: Vec<String> = match args.get("keys") {
                Some(Value::Array(k)) => k.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                _ => vec![],
            };
            if id.is_empty() {
                return Answer::err("send needs \"session\".");
            }
            if input.is_empty() && keys.is_empty() {
                return Answer::err("send needs input or keys.");
            }
            // a placeholder in what is typed is allowed for the secrets this session was started with: its
            // process has them, and no others
            let (prepared, used) = rewrite_placeholders(input);
            let allowed = all.ids_of(id);
            let refused: Vec<&String> = used.iter().filter(|u| !allowed.contains(*u)).collect();
            if !refused.is_empty() {
                return Answer::err(format!(
                    "Nothing was typed: session {id} was not started with secret {}.",
                    refused.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
                ));
            }
            match all.send(id, &prepared, &keys, wait, ctx.cancel).await {
                Ok(view) => {
                    let shown = if input.is_empty() { "(keys)".to_string() } else { shorten(input) };
                    Answer::ok(view.describe(), format!("session {id}: typed {shown}"))
                }
                Err(e) => Answer::err(format!("The session could not be used: {e}")),
            }
        }
        "read" => {
            if id.is_empty() {
                return Answer::err("read needs \"session\".");
            }
            match all.read(id, wait, ctx.cancel).await {
                Ok(view) => Answer::ok(view.describe(), format!("session {id}: read the screen")),
                Err(e) => Answer::err(format!("The session could not be used: {e}")),
            }
        }
        "stop" => {
            if id.is_empty() {
                return Answer::err("stop needs \"session\".");
            }
            match all.stop(id) {
                Ok(()) => Answer::ok(format!("Session {id} was stopped."), format!("session {id}: stopped")),
                Err(e) => Answer::err(format!("The session could not be used: {e}")),
            }
        }
        "list" => Answer::ok(all.list(), "sessions".into()),
        other => Answer::err(format!("Unknown action \"{other}\". Use {}.", ACTIONS.join(", "))),
    }
}

fn shorten(text: &str) -> String {
    let line = text.replace('\n', "⏎");
    if line.chars().count() <= 60 { line } else { format!("{}…", line.chars().take(59).collect::<String>()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn the_spec_is_the_apps() {
        let spec = spec(&SessionSettings::default(), false, &[]);
        assert_eq!(spec.name, "shell_session");
        assert!(spec.description.starts_with("Talk to a program that keeps running"));
        assert!(spec.description.contains(
            "At most 3 sessions run at once; one that nobody uses for 15 minutes is stopped. The terminal is 120 columns wide and 40 rows high."
        ));
        assert!(spec.description.contains("In input, {{secret:ID}} becomes a reference"));
        assert!(!spec.description.contains("approves every start"));
        assert_eq!(spec.parameters["required"], json!(["action"]));
        assert_eq!(spec.parameters["additionalProperties"], json!(false));
        assert_eq!(spec.parameters["properties"]["action"]["enum"], json!(["start", "send", "read", "stop", "list"]));
        let never = SessionSettings { idle_minutes: 0, ..Default::default() };
        let s2 = super::spec(&never, true, &[("gh".into(), vec!["api.github.com".into()])]);
        assert!(s2.description.contains("one that nobody uses for ever is kept."));
        assert!(s2.description.contains("The user approves every start and every input first."));
        assert!(s2.description.contains("gh → api.github.com"));
    }

    #[test]
    fn settings_come_from_the_apps_table_within_its_bounds() {
        let s = SessionSettings::from_gui(&json!({"shellSessionMax": 99, "shellSessionMaxWaitSeconds": 5, "shellSessionCols": 10}));
        assert_eq!(s.max_sessions, 20);
        assert_eq!(s.max_wait_ms, 5000);
        assert_eq!(s.cols, 20);
        assert_eq!(SessionSettings::from_gui(&json!({})), SessionSettings::default());
    }

    #[test]
    fn keys_are_the_bytes_a_terminal_sends() {
        assert_eq!(key_bytes("Enter").as_deref(), Some("\r"));
        assert_eq!(key_bytes("ctrl+c").as_deref(), Some("\x03"));
        assert_eq!(key_bytes("Ctrl-D").as_deref(), Some("\x04"));
        assert_eq!(key_bytes(" page up ").as_deref(), Some("\x1b[5~"));
        assert_eq!(key_bytes("Up").as_deref(), Some("\x1b[A"));
        assert!(key_bytes("F13").is_none());
        assert!(key_bytes("ctrl-ab").is_none());
        assert_eq!(typed("a\nb\r\nc"), "a\rb\rc");
    }

    #[test]
    fn placeholders_become_references_wherever_they_stand() {
        let (out, ids) = rewrite_placeholders("curl -H {{secret:gh}} \"x {{ secret:GH }}\" 'a{{secret:k.1}}b' \\'{{secret:k.1}}");
        assert_eq!(out, "curl -H \"${AINUM_SECRET_GH}\" \"x ${AINUM_SECRET_GH}\" 'a'\"${AINUM_SECRET_K_1}\"'b' \\'\"${AINUM_SECRET_K_1}\"");
        assert_eq!(ids, vec!["gh", "k.1"]);
        assert_eq!(rewrite_placeholders("plain").0, "plain");
        let a = args(json!({"command": "x {{secret:a}}", "secrets": ["B", "a"]}));
        assert_eq!(secret_ids(&a), vec!["a", "b"]);
    }

    #[test]
    fn the_ring_keeps_the_last_bytes_and_says_what_was_lost() {
        let mut r = Ring::new(4096);
        r.push(&[b'a'; 5000]);
        let (data, next, lost) = r.since(0);
        assert_eq!((data.len(), next, lost), (4096, 5000, true));
        r.push(b"xyz");
        assert_eq!(r.since(5000), (b"xyz".to_vec(), 5003, false));
    }

    #[test]
    fn views_describe_the_screen() {
        let v = SessionView {
            id: "s1".into(),
            command: "python3".into(),
            screen: ">>> ".into(),
            scrolled: vec!["Python 3".into()],
            alive: false,
            exit: Some(1),
            stopped_by: Some("idle".into()),
            lost: true,
            cols: 80,
            rows: 24,
        };
        assert_eq!(
            v.describe(),
            "session s1 · stopped by the app: nobody used it for too long · 80x24\n$ python3\n(Some output was lost: the program wrote more than could be kept between two reads.)\n--- scrolled off the screen (1 lines) ---\nPython 3\n--- screen ---\n>>> "
        );
        let ended = SessionView { stopped_by: None, lost: false, scrolled: vec![], screen: String::new(), ..v };
        assert!(ended.describe().starts_with("session s1 · ended with exit code 1 · 80x24"));
        assert!(ended.describe().ends_with("--- screen ---\n(empty)"));
    }

    #[cfg(unix)]
    fn plain(command: &str, _cwd: &str, vars: &[(String, String)]) -> Result<Launch, String> {
        Ok(Launch { line: vec!["/bin/bash".into(), "-c".into(), command.into()], clear_env: false, env: vars.to_vec(), workspace: None })
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_session_is_started_typed_into_read_and_stopped() {
        let all = Arc::new(Sessions::new());
        let settings = SessionSettings { max_sessions: 1, wait_ms: 2000, ..Default::default() };
        let cancel = CancellationToken::new();
        let value_of = |id: &str| (id == "tok").then(|| "s3cr3t-value".to_string());
        let ctx = Context { settings: &settings, value_of: &value_of, cancel: &cancel };
        // a read-eval loop of its own: answers each line, and prints the secret when asked
        // (no terminal here: Enter arrives as \r, and a line ends with \r\n, as a terminal would make it)
        let repl = "printf 'ready\\r\\n'; while read -r -d $'\\r' line; do if [ \"$line\" = env ]; then printf 'key=%s\\r\\n' \"$AINUM_SECRET_TOK\"; else printf 'got %s\\r\\n' \"$line\"; fi; done";
        let a = call_with(&all, &args(json!({"action": "start", "command": repl, "secrets": ["tok"]})), &ctx, &plain).await;
        assert!(a.ok, "{}", a.content);
        assert!(a.content.starts_with("session s1 · running · 120x40\n$ printf 'ready"), "{}", a.content);
        assert!(a.content.ends_with("--- screen ---\nready"), "{}", a.content);
        assert!(a.summary.ends_with("(secrets: tok)"));
        // one session is the most here
        let b = call_with(&all, &args(json!({"action": "start", "command": "cat"})), &ctx, &plain).await;
        assert!(!b.ok && b.content.contains("1 sessions are running already"), "{}", b.content);
        // typing: a line, then the secret's value comes back redacted
        let a = call_with(&all, &args(json!({"action": "send", "session": "s1", "input": "hello\n"})), &ctx, &plain).await;
        assert!(a.content.ends_with("ready\ngot hello"), "{}", a.content);
        let a = call_with(&all, &args(json!({"action": "send", "session": "s1", "input": "env", "keys": ["Enter"]})), &ctx, &plain).await;
        assert!(a.content.contains("key=[secret:tok]") && !a.content.contains("s3cr3t"), "{}", a.content);
        // a placeholder for a secret the session was not given is refused
        let a = call_with(&all, &args(json!({"action": "send", "session": "s1", "input": "{{secret:other}}"})), &ctx, &plain).await;
        assert!(!a.ok && a.content.contains("not started with secret other"));
        let a = call_with(&all, &args(json!({"action": "send", "session": "s1", "keys": ["F99"]})), &ctx, &plain).await;
        assert!(a.content.contains("Unknown key: \"F99\""));
        let a = call_with(&all, &args(json!({"action": "list"})), &ctx, &plain).await;
        assert!(a.content.starts_with("- s1: running · $ printf 'ready"), "{}", a.content);
        let a = call_with(&all, &args(json!({"action": "stop", "session": "s1"})), &ctx, &plain).await;
        assert_eq!(a.content, "Session s1 was stopped.");
        let a = call_with(&all, &args(json!({"action": "read", "session": "s1", "wait_ms": 1000})), &ctx, &plain).await;
        assert!(a.content.starts_with("session s1 · stopped · "), "{}", a.content);
        let a = call_with(&all, &args(json!({"action": "read", "session": "s9"})), &ctx, &plain).await;
        assert!(a.content.contains("There is no session \"s9\". Sessions this run has started: s1."));
        let a = call_with(&all, &args(json!({"action": "jump"})), &ctx, &plain).await;
        assert_eq!(a.content, "Unknown action \"jump\". Use start, send, read, stop, list.");
        // an unknown secret: nothing runs
        let a = call_with(&all, &args(json!({"action": "start", "command": "echo {{secret:nope}}"})), &ctx, &plain).await;
        assert!(!a.ok && a.content.contains("secret nope cannot be used"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_that_ends_shows_its_exit_code_and_screen_codes_are_understood() {
        let all = Arc::new(Sessions::new());
        let settings = SessionSettings { wait_ms: 3000, cols: 20, rows: 5, ..Default::default() };
        let cancel = CancellationToken::new();
        let value_of = |_: &str| None;
        let ctx = Context { settings: &settings, value_of: &value_of, cancel: &cancel };
        let cmd = "printf 'abc\\033[2Dx\\r\\n\\033[31mred\\033[0m\\n'; exit 4";
        let a = call_with(&all, &args(json!({"action": "start", "command": cmd})), &ctx, &plain).await;
        let a = if a.content.contains("running") {
            call_with(&all, &args(json!({"action": "read", "session": "s1", "wait_ms": 2000})), &ctx, &plain).await
        } else {
            a
        };
        assert!(a.content.starts_with("session s1 · ended with exit code 4 · 20x5"), "{}", a.content);
        assert!(a.content.contains("--- screen ---\naxc\nred"), "{}", a.content);
    }

    #[test]
    fn a_session_in_the_environment_needs_it_installed() {
        let dir = tempfile::tempdir().unwrap();
        let env = ProotEnv::from_paths(&dir.path().join("lib"), &dir.path().join("files/workspace/home")).unwrap();
        let e = proot_launch(&env, &ProotSettings::default(), "bash", "/workspace", &[], &SessionSettings::default()).err().unwrap();
        assert_eq!(e, "this app has no proot");
    }
}
