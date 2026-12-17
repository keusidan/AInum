//! Where `run_command` runs a command, and running it there.
//!
//! The app runs a model's commands in a place of its own: on Android inside its Linux environment
//! (proot over an Ubuntu root file system, [`proot`]); on a PC inside a Docker or Podman container that
//! sees only the app's workspace ([`container`]), when its sandbox setting is on. The command line does
//! the same when it works for the app, so a command runs in the same place whichever of the two runs
//! the conversation:
//!
//! - the command line the Android app carries runs every command in the app's Linux environment;
//! - on a PC, a command whose folder is inside the app's workspace runs in the app's container when the
//!   app's setting (`desktopSandbox` in the `[gui]` table of `settings.toml`, on by default) says so;
//! - everything else runs on this computer, as the command line always did.
//!
//! [`Place::detect`] decides, [`run`] runs, and [`render`] turns the outcome into what the model reads.

pub mod container;
pub mod proot;
pub mod screen;
pub mod session;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

use container::{Container, ContainerSettings};
use proot::{ProotEnv, ProotSettings};

/// Where a command runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// On this computer, with `sh -c` (`cmd /C` on Windows), in the command's folder.
    Host,
    /// In the Android app's Linux environment.
    Proot { env: ProotEnv, settings: ProotSettings },
    /// In the app's container on a PC.
    Container(Container),
}

impl Place {
    /// Where a command started in [cwd] runs, from this process and the app's settings in the user's
    /// `settings.toml`.
    pub fn detect(cwd: &Path) -> Place {
        let file = crate::settings::Paths::detect().settings_file();
        Place::detect_from(&file, cwd)
    }

    /// [`Place::detect`] with the settings file named.
    pub fn detect_from(settings_file: &Path, cwd: &Path) -> Place {
        let gui = gui_table(settings_file);
        Place::decide(gui.as_ref(), cwd, ProotEnv::detect(), gui_workspace())
    }

    /// The rule itself: [gui] is the app's `[gui]` table (None when the file has none: the app's
    /// defaults), [android] the app's environment when this is its command line, [workspace] the app's
    /// workspace folder on this PC.
    pub fn decide(gui: Option<&Value>, cwd: &Path, android: Option<ProotEnv>, workspace: Option<PathBuf>) -> Place {
        let empty = Value::Object(Default::default());
        let gui = gui.filter(|g| g.is_object()).unwrap_or(&empty);
        if let Some(env) = android {
            return Place::Proot { env, settings: proot_settings(gui) };
        }
        let Some(workspace) = workspace else { return Place::Host };
        if !flag(gui, "desktopSandbox", true) || !inside(cwd, &workspace) {
            return Place::Host;
        }
        Place::Container(Container { settings: container_settings(gui), workspace })
    }

    /// What `run_command`'s description should add about this place (the model cannot look it up); None
    /// on this computer, where the description stays as it is.
    pub fn tool_note(&self) -> Option<String> {
        match self {
            Place::Host => None,
            Place::Proot { settings, .. } => {
                let limit = settings.workspace_limit_bytes / (1024 * 1024);
                Some(format!(
                    "Commands run in the Linux environment (Ubuntu 24.04, arm64) that lives inside the app, in the root file \
system under proot. It is a pseudo root, not a sandbox, and there is no systemd. /workspace is shared by every chat \
and kept between them{}; HOME is /workspace/home. apt, pip (use --user) and git work. Commands run one at a time \
and cannot ask for input; a command that fills the workspace is stopped.",
                    if limit > 0 { format!(" (up to {limit} MB)") } else { String::new() }
                ))
            }
            Place::Container(c) => Some(format!(
                "Commands run in a Linux container ({}, Docker or Podman) on the user's PC. Only /workspace is shared with \
the PC (it is kept, and every chat sees it); HOME is /workspace/home. What you install with apt or pip stays in the \
container until the user makes it again. {}The first command may download the image, which can take minutes. \
Commands run one at a time and cannot ask for input.",
                c.settings.image,
                if c.settings.network { "The container can reach the network. " } else { "The container has no network. " }
            )),
        }
    }

    /// A few words for the approval card and the tool line: where the command runs.
    pub fn describe(&self) -> String {
        match self {
            Place::Host => "this computer".into(),
            Place::Proot { .. } => "the app's Linux environment".into(),
            Place::Container(c) => format!("the container {} ({})", c.settings.name, c.settings.image),
        }
    }
}

/// The app's `[gui]` table in [settings_file]; None when the file or the table is not there.
pub fn gui_table(settings_file: &Path) -> Option<Value> {
    let doc = crate::settings::read_toml(settings_file).ok().flatten()?;
    doc.get(crate::settings_text::APP_TABLE).filter(|g| g.is_object()).cloned()
}

/// The app's `[gui]` table in the user's `settings.toml`, or an empty table (the app's defaults).
pub fn load_gui() -> Value {
    gui_table(&crate::settings::Paths::detect().settings_file()).unwrap_or_else(|| Value::Object(Default::default()))
}

fn flag(gui: &Value, key: &str, fallback: bool) -> bool {
    gui.get(key).and_then(Value::as_bool).unwrap_or(fallback)
}

fn text<'a>(gui: &'a Value, key: &str, fallback: &'a str) -> &'a str {
    gui.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback)
}

/// The Linux environment's settings from the app's table (the app's defaults where it says nothing).
pub fn proot_settings(gui: &Value) -> ProotSettings {
    let mb = gui.get("workspaceLimitMb").and_then(Value::as_i64).unwrap_or(2048).clamp(0, 65536) as u64;
    ProotSettings { workspace_limit_bytes: mb * 1024 * 1024, no_seccomp: flag(gui, "shellCompatMode", false) }
}

/// The container's settings from the app's table (the app's defaults where it says nothing).
pub fn container_settings(gui: &Value) -> ContainerSettings {
    let engine = match gui.get("desktopContainerEngine").and_then(Value::as_str) {
        Some(e @ ("auto" | "docker" | "podman")) => e.to_string(),
        _ => "auto".into(),
    };
    ContainerSettings {
        engine,
        image: text(gui, "desktopContainerImage", container::DEFAULT_IMAGE).to_string(),
        name: text(gui, "desktopContainerName", container::DEFAULT_CONTAINER).to_string(),
        network: flag(gui, "desktopContainerNetwork", true),
    }
}

/// The app's workspace folder on this PC: `workspace` in the app's support folder (where the app's
/// Flutter side keeps it: the application id on Linux and macOS, the company and product name on
/// Windows).
pub fn gui_workspace() -> Option<PathBuf> {
    let data = dirs::data_dir()?;
    let support = if cfg!(windows) { data.join("ai.arce").join("AInum") } else { data.join("ai.arce.app") };
    Some(support.join("workspace"))
}

/// Whether [path] is [dir] or inside it, as written or with links resolved.
fn inside(path: &Path, dir: &Path) -> bool {
    if path.starts_with(dir) {
        return true;
    }
    match (path.canonicalize(), dir.canonicalize()) {
        (Ok(p), Ok(d)) => p.starts_with(d),
        _ => false,
    }
}

// ------------------------------------------------------------------------ running

/// One command to run.
pub struct Request<'a> {
    /// What runs: an `sh -c` string (`bash -c` in the Linux environment), placeholders already filled.
    pub command: &'a str,
    /// The command's folder, as the conversation has it.
    pub cwd: &'a Path,
    /// Variables for this one command only (the secrets it was given).
    pub vars: &'a [(String, String)],
    pub timeout: Duration,
    pub cancel: &'a CancellationToken,
    /// Shows a line of the output while the command runs.
    pub on_line: Option<&'a (dyn Fn(&str) + Sync)>,
    /// How much of each stream is kept while it runs (the start and the end; the middle is the part
    /// nobody reads). The model gets less; this only bounds memory.
    pub keep_chars: usize,
}

/// Why a command was stopped before it ended by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Timeout,
    /// The Linux environment's workspace grew past its limit.
    Workspace {
        bytes: u64,
        limit: u64,
    },
}

#[derive(Clone, Debug)]
pub struct Outcome {
    /// None when a signal ended it.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub elapsed: Duration,
    pub stopped: Option<Stop>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// The turn was interrupted; the command was stopped.
    Cancelled,
    /// It could not be started, or its place cannot run it now.
    Failed(String),
}

/// One command at a time in the Linux environment and in the container: the workspace is shared, and the
/// app does the same.
static SHARED: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Runs [req] in [place] and waits for it.
pub async fn run(place: &Place, req: Request<'_>) -> Result<Outcome, RunError> {
    match place {
        Place::Host => run_host(req).await,
        Place::Proot { env, settings } => run_proot(env, settings, req).await,
        Place::Container(c) => run_container(c, req).await,
    }
}

/// The variables every command the command line runs gets: it was a command of the command line.
fn marked(vars: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = vec![("AINUM_CLI".to_string(), "1".to_string()), ("ARCE_CLI".to_string(), "1".to_string())];
    out.extend(vars.iter().cloned());
    out
}

async fn run_host(req: Request<'_>) -> Result<Outcome, RunError> {
    let mut c = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(req.command);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.arg("-c").arg(req.command);
        c
    };
    c.current_dir(req.cwd).envs(marked(req.vars));
    collect(c, &req, None).await
}

async fn run_proot(env: &ProotEnv, settings: &ProotSettings, req: Request<'_>) -> Result<Outcome, RunError> {
    if let Some(problem) = env.problem() {
        return Err(RunError::Failed(problem));
    }
    if req.command.contains('\0') {
        return Err(RunError::Failed("the command has a NUL character".into()));
    }
    for (name, value) in req.vars {
        if !proot::valid_var_name(name) {
            return Err(RunError::Failed(format!("not a usable name for a variable: {name}")));
        }
        if value.contains('\0') {
            return Err(RunError::Failed("a secret has a NUL character".into()));
        }
    }
    let _one = tokio::select! {
        _ = req.cancel.cancelled() => return Err(RunError::Cancelled),
        g = SHARED.lock() => g,
    };
    env.prepare();
    let line = env.command(req.command, &env.inner_cwd(&req.cwd.to_string_lossy()), &marked(req.vars));
    let mut c = tokio::process::Command::new(&line[0]);
    c.args(&line[1..]).env_clear().envs(env.proot_vars(settings));
    let limit = settings.workspace_limit_bytes;
    let watch = if limit > 0 {
        let ws = env.workspace();
        let at = ws.clone();
        let before = tokio::task::spawn_blocking(move || proot::size_of(&at, u64::MAX)).await.unwrap_or(0);
        Some(Watch { workspace: ws, limit, before })
    } else {
        None
    };
    collect(c, &req, watch).await
}

async fn run_container(c: &Container, req: Request<'_>) -> Result<Outcome, RunError> {
    let Some(cwd) = container::inner_cwd(&c.workspace, &req.cwd.to_string_lossy()) else {
        return Err(RunError::Failed(format!("{} is not inside the workspace the container sees", req.cwd.display())));
    };
    let _one = tokio::select! {
        _ = req.cancel.cancelled() => return Err(RunError::Cancelled),
        g = SHARED.lock() => g,
    };
    let engine = tokio::select! {
        _ = req.cancel.cancelled() => return Err(RunError::Cancelled),
        r = container::ensure(c) => r.map_err(|e| RunError::Failed(format!(
            "{e}; start or install one, or turn off the sandbox in the app's settings to run commands on this computer"
        )))?,
    };
    let vars = marked(req.vars);
    let names: Vec<&str> = vars.iter().map(|(k, _)| k.as_str()).collect();
    let secs = req.timeout.as_secs().max(1);
    let mut cmd = tokio::process::Command::new(engine);
    // the values reach the container through the engine's own environment, never its command line
    cmd.args(container::exec_args(&c.settings, req.command, &cwd, secs, &names)).envs(vars.iter().cloned());
    // `timeout` stops the command inside; the engine's own process is stopped a little later if it hangs
    let inner = Request { timeout: req.timeout + Duration::from_secs(10), ..req };
    let mut out = collect(cmd, &inner, None).await?;
    // 137 is what `timeout -s KILL` leaves
    if out.code == Some(137) && out.stopped.is_none() && out.elapsed >= Duration::from_secs(secs) {
        out.stopped = Some(Stop::Timeout);
    }
    Ok(out)
}

/// The Linux environment's workspace, measured while a command runs.
struct Watch {
    workspace: PathBuf,
    limit: u64,
    before: u64,
}

/// What the watch found: a workspace over its limit that grew while the command ran.
async fn over(w: &Watch) -> Option<u64> {
    let (ws, limit) = (w.workspace.clone(), w.limit);
    let now = tokio::task::spawn_blocking(move || proot::size_of(&ws, limit + 1)).await.ok()?;
    (now > w.limit && now > w.before).then_some(now)
}

async fn collect(mut c: tokio::process::Command, req: &Request<'_>, watch: Option<Watch>) -> Result<Outcome, RunError> {
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let mut child = c.spawn().map_err(|e| RunError::Failed(format!("cannot start the command: {e}")))?;
    let started = Instant::now();
    let (Some(out_pipe), Some(err_pipe)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(RunError::Failed("cannot read the command's output".into()));
    };
    let keep = req.keep_chars.max(1000);
    let out = Arc::new(std::sync::Mutex::new(Kept::new(keep)));
    let err = Arc::new(std::sync::Mutex::new(Kept::new(keep)));
    let show = req.on_line;
    let read = async {
        tokio::join!(lines(out_pipe, &out, show), lines(err_pipe, &err, show));
    };
    let watching = async {
        let Some(w) = &watch else { return std::future::pending::<u64>().await };
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Some(bytes) = over(w).await {
                return bytes;
            }
        }
    };
    let mut read = std::pin::pin!(read);
    let mut read_done = false;
    enum Ended {
        Cancelled,
        Stopped(Stop),
        Exited(std::io::Result<std::process::ExitStatus>),
    }
    let ended = tokio::select! {
        _ = req.cancel.cancelled() => Ended::Cancelled,
        _ = tokio::time::sleep(req.timeout) => Ended::Stopped(Stop::Timeout),
        bytes = watching => Ended::Stopped(Stop::Workspace { bytes, limit: watch.as_ref().map_or(0, |w| w.limit) }),
        st = async {
            (&mut read).await;
            read_done = true;
            child.wait().await
        } => Ended::Exited(st),
    };
    let (code, stopped) = match ended {
        Ended::Cancelled => {
            let _ = child.kill().await;
            return Err(RunError::Cancelled);
        }
        Ended::Exited(Ok(st)) => (st.code(), None),
        Ended::Exited(Err(e)) => return Err(RunError::Failed(format!("the command failed: {e}"))),
        Ended::Stopped(why) => {
            let _ = child.kill().await;
            (None, Some(why))
        }
    };
    // a child that outlives the shell may keep the pipes open: what came so far is enough
    if !read_done {
        let _ = tokio::time::timeout(Duration::from_secs(1), &mut read).await;
    }
    let stdout = out.lock().map(|k| k.text()).unwrap_or_default();
    let stderr = err.lock().map(|k| k.text()).unwrap_or_default();
    Ok(Outcome { code, stdout, stderr, elapsed: started.elapsed(), stopped })
}

async fn lines<R: tokio::io::AsyncRead + Unpin>(pipe: R, kept: &std::sync::Mutex<Kept>, show: Option<&(dyn Fn(&str) + Sync)>) {
    let mut reader = BufReader::new(pipe);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end_matches(['\n', '\r']);
        if let Some(f) = show {
            f(line);
        }
        if let Ok(mut k) = kept.lock() {
            k.push(line);
        }
    }
}

/// The first and the last lines of a stream, within a number of characters, and how much was left out.
struct Kept {
    head: String,
    head_max: usize,
    tail: std::collections::VecDeque<String>,
    tail_chars: usize,
    tail_max: usize,
    dropped: usize,
}

impl Kept {
    fn new(max: usize) -> Kept {
        let head_max = max * 2 / 3;
        Kept { head: String::new(), head_max, tail: Default::default(), tail_chars: 0, tail_max: max - head_max, dropped: 0 }
    }

    fn push(&mut self, line: &str) {
        let n = line.chars().count() + 1;
        if self.tail.is_empty() && self.head.chars().count() + n <= self.head_max {
            self.head.push_str(line);
            self.head.push('\n');
            return;
        }
        self.tail.push_back(line.to_string());
        self.tail_chars += n;
        while self.tail_chars > self.tail_max && self.tail.len() > 1 {
            let gone = self.tail.pop_front().unwrap_or_default();
            let g = gone.chars().count() + 1;
            self.tail_chars -= g;
            self.dropped += g;
        }
    }

    fn text(&self) -> String {
        let mut out = self.head.clone();
        if self.dropped > 0 {
            out.push_str(&format!("[… {} characters left out …]\n", self.dropped));
        }
        for l in &self.tail {
            out.push_str(l);
            out.push('\n');
        }
        out
    }
}

// ------------------------------------------------------------------------ what the model reads

/// What `run_command` hands back: the text for the model (not yet redacted), whether it worked, and
/// one line for the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rendered {
    pub text: String,
    pub ok: bool,
    pub summary: String,
}

/// [o] as `run_command` has always written it: the exit code, then stdout cut to [max] characters and
/// stderr to half of that. A command stopped by its time limit or by a full workspace says so first.
pub fn render(o: &Outcome, timeout_secs: u64, max: usize) -> Rendered {
    let mut text = String::new();
    let stop = match &o.stopped {
        Some(Stop::Timeout) => Some(format!(
            "stopped because it did not finish in {timeout_secs}s (for long-running work, raise timeout_seconds or run it in another terminal)"
        )),
        Some(Stop::Workspace { bytes, limit }) => Some(format!(
            "stopped because the workspace grew past its limit ({} of {}); make room in /workspace before going on",
            mb(*bytes),
            mb(*limit)
        )),
        None => None,
    };
    if let Some(s) = &stop {
        text.push_str(&format!("Error: {s}\n"));
    }
    text.push_str(&format!("exit code: {}\n", o.code.map_or("(signal)".into(), |c| c.to_string())));
    if !o.stdout.trim().is_empty() {
        text.push_str(&format!("--- stdout ---\n{}\n", crate::clip_middle(o.stdout.trim_end(), max)));
    }
    if !o.stderr.trim().is_empty() {
        text.push_str(&format!("--- stderr ---\n{}\n", crate::clip_middle(o.stderr.trim_end(), max / 2)));
    }
    let ok = stop.is_none() && o.code == Some(0);
    let lines = o.stdout.lines().count() + o.stderr.lines().count();
    let summary = match stop {
        Some(s) => s,
        None => format!("exit code {} · {lines} lines · {:.1}s", o.code.map_or("-".into(), |c| c.to_string()), o.elapsed.as_secs_f64()),
    };
    Rendered { text, ok, summary }
}

fn mb(bytes: u64) -> String {
    format!("{:.0} MB", bytes as f64 / (1024.0 * 1024.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ws() -> PathBuf {
        PathBuf::from("/home/me/.local/share/ai.arce.app/workspace")
    }

    #[test]
    fn android_always_runs_in_its_environment() {
        let env = ProotEnv::from_paths(Path::new("/lib"), &PathBuf::from("/f/files/workspace/home")).unwrap();
        let gui = json!({"workspaceLimitMb": 10, "shellCompatMode": true});
        let place = Place::decide(Some(&gui), Path::new("/workspace"), Some(env.clone()), None);
        assert_eq!(place, Place::Proot { env, settings: ProotSettings { workspace_limit_bytes: 10 * 1024 * 1024, no_seccomp: true } });
        assert_eq!(proot_settings(&json!({})), ProotSettings::default());
    }

    #[test]
    fn a_pc_uses_the_container_inside_the_workspace_when_the_app_says_so() {
        let inside = ws().join("proj");
        // no table: the app's defaults (the sandbox is on)
        let place = Place::decide(None, &inside, None, Some(ws()));
        assert_eq!(place, Place::Container(Container { settings: ContainerSettings::default(), workspace: ws() }));
        let gui = json!({"desktopContainerEngine": "podman", "desktopContainerImage": " ", "desktopContainerName": "arce-workspace", "desktopContainerNetwork": false});
        let Place::Container(c) = Place::decide(Some(&gui), &inside, None, Some(ws())) else { panic!() };
        assert_eq!(
            c.settings,
            ContainerSettings { engine: "podman".into(), image: "ubuntu:24.04".into(), name: "arce-workspace".into(), network: false }
        );
        // the sandbox off, a folder outside the workspace, or no app: this computer
        assert_eq!(Place::decide(Some(&json!({"desktopSandbox": false})), &inside, None, Some(ws())), Place::Host);
        assert_eq!(Place::decide(None, Path::new("/home/me/code"), None, Some(ws())), Place::Host);
        assert_eq!(Place::decide(None, &inside, None, None), Place::Host);
        // an unknown engine is the app's default
        assert_eq!(container_settings(&json!({"desktopContainerEngine": "lxc"})).engine, "auto");
    }

    #[test]
    fn each_place_tells_the_model_where_it_is() {
        assert!(Place::Host.tool_note().is_none());
        let env = ProotEnv::from_paths(Path::new("/lib"), &PathBuf::from("/f/files/workspace/home")).unwrap();
        let p = Place::Proot { env, settings: ProotSettings::default() };
        assert!(p.tool_note().unwrap().contains("(up to 2048 MB)"));
        let c = Place::Container(Container { settings: ContainerSettings { network: false, ..Default::default() }, workspace: ws() });
        let note = c.tool_note().unwrap();
        assert!(note.contains("(ubuntu:24.04, Docker or Podman)") && note.contains("has no network"));
        assert_eq!(c.describe(), "the container ainum-workspace (ubuntu:24.04)");
    }

    #[test]
    fn the_settings_file_is_read_for_the_decision() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        std::fs::write(&file, "model = \"a|b\"\n\n[gui]\ndesktopSandbox = false\n").unwrap();
        // whatever this PC's workspace is, the sandbox is off
        let cwd = gui_workspace().unwrap_or_else(ws);
        assert_eq!(Place::detect_from(&file, &cwd), Place::Host);
        assert_eq!(gui_table(&file), Some(json!({"desktopSandbox": false})));
        assert_eq!(gui_table(&dir.path().join("none.toml")), None);
    }

    fn req<'a>(command: &'a str, cwd: &'a Path, cancel: &'a CancellationToken, timeout: Duration) -> Request<'a> {
        Request { command, cwd, vars: &[], timeout, cancel, on_line: None, keep_chars: 20_000 }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_host_runs_as_before_and_shows_lines() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let seen = std::sync::Mutex::new(Vec::<String>::new());
        let show = |l: &str| seen.lock().unwrap().push(l.to_string());
        let vars = vec![("AINUM_SECRET_X".to_string(), "v1".to_string())];
        let r = Request {
            vars: &vars,
            on_line: Some(&show),
            ..req("echo out; echo err >&2; echo $AINUM_SECRET_X $AINUM_CLI; pwd; exit 3", dir.path(), &cancel, Duration::from_secs(10))
        };
        let o = run(&Place::Host, r).await.unwrap();
        assert_eq!(o.code, Some(3));
        let pwd = dir.path().canonicalize().unwrap().display().to_string();
        assert_eq!(o.stdout, format!("out\nv1 1\n{pwd}\n"));
        assert_eq!(o.stderr, "err\n");
        assert_eq!(seen.lock().unwrap().len(), 4);
        let r = render(&o, 10, 1000);
        assert!(!r.ok);
        assert!(r.text.starts_with("exit code: 3\n--- stdout ---\nout\n"), "{}", r.text);
        assert!(r.text.ends_with("--- stderr ---\nerr\n"));
        assert!(r.summary.starts_with("exit code 3 · 4 lines · "));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_timeout_and_a_cancel_stop_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let o = run(&Place::Host, req("echo started; sleep 5", dir.path(), &cancel, Duration::from_millis(300))).await.unwrap();
        assert_eq!(o.stopped, Some(Stop::Timeout));
        assert!(o.elapsed < Duration::from_secs(3));
        let r = render(&o, 1, 1000);
        assert!(r.text.starts_with("Error: stopped because it did not finish in 1s"), "{}", r.text);
        assert!(r.text.contains("started"));
        assert!(!r.ok);

        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            c2.cancel();
        });
        let e = run(&Place::Host, req("sleep 5", dir.path(), &cancel, Duration::from_secs(10))).await.unwrap_err();
        assert_eq!(e, RunError::Cancelled);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn long_output_keeps_its_ends_and_bad_bytes_do_not_stop_reading() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let cmd = "printf 'a\\377b\\n'; seq 1 20000";
        let o = run(&Place::Host, Request { keep_chars: 3000, ..req(cmd, dir.path(), &cancel, Duration::from_secs(20)) }).await.unwrap();
        assert!(o.stdout.starts_with("a\u{fffd}b\n1\n2\n"), "{}", &o.stdout[..20]);
        assert!(o.stdout.ends_with("19999\n20000\n"));
        assert!(o.stdout.contains("characters left out"));
        assert!(o.stdout.chars().count() < 3200);
    }

    #[tokio::test]
    async fn a_missing_environment_says_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let env = ProotEnv::from_paths(&dir.path().join("lib"), &dir.path().join("files/workspace/home")).unwrap();
        let cancel = CancellationToken::new();
        let place = Place::Proot { env, settings: ProotSettings::default() };
        let e = run(&place, req("true", Path::new("/workspace"), &cancel, Duration::from_secs(1))).await.unwrap_err();
        assert_eq!(e, RunError::Failed("this app has no proot".into()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_environment_runs_its_command_line_and_watches_the_workspace() {
        // a stand-in for proot: a script that runs the command it is given (the last argument) and
        // prints the variables proot was started with
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        let env = ProotEnv::from_paths(&lib, &dir.path().join("files/workspace/home")).unwrap();
        let script = "#!/bin/sh\nfor last; do :; done\necho \"loader=$PROOT_LOADER home=${HOME:-none}\"\ncd \"$WS\" 2>/dev/null\nexec /bin/sh -c \"$last\"\n";
        std::fs::write(env.proot(), script.replace("$WS", &env.workspace().display().to_string())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(env.proot(), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(env.loader(), b"").unwrap();
        std::fs::create_dir_all(env.rootfs().join("bin")).unwrap();
        std::fs::write(env.marker(), b"{}").unwrap();
        let cancel = CancellationToken::new();
        let place = Place::Proot { env: env.clone(), settings: ProotSettings { workspace_limit_bytes: 64 * 1024, no_seccomp: false } };
        let o = run(&place, req("echo inside", Path::new("/workspace"), &cancel, Duration::from_secs(10))).await.unwrap();
        assert_eq!(o.stdout, format!("loader={} home=none\ninside\n", env.loader().display()));
        assert!(env.workspace().join("home").is_dir() && env.tmp().is_dir());
        // a command that fills the workspace is stopped
        let fill = "head -c 200000 /dev/zero > big; sleep 10";
        let o = run(&place, req(fill, Path::new("/workspace"), &cancel, Duration::from_secs(20))).await.unwrap();
        assert!(matches!(o.stopped, Some(Stop::Workspace { limit: 65536, .. })), "{:?}", o.stopped);
        assert!(o.elapsed < Duration::from_secs(8));
        assert!(render(&o, 20, 1000).text.starts_with("Error: stopped because the workspace grew past its limit"));
        // a variable the app would refuse is refused here too
        let vars = vec![("PATH".to_string(), "x".to_string())];
        let e = run(&place, Request { vars: &vars, ..req("true", Path::new("/workspace"), &cancel, Duration::from_secs(5)) }).await;
        assert_eq!(e.unwrap_err(), RunError::Failed("not a usable name for a variable: PATH".into()));
    }

    #[test]
    fn kept_text_keeps_both_ends() {
        let mut k = Kept::new(30);
        for i in 0..100 {
            k.push(&format!("line{i}"));
        }
        let t = k.text();
        assert!(t.starts_with("line0\nline1\nline2\n"));
        assert!(t.ends_with("line99\n"));
        assert!(t.contains("characters left out"));
    }
}
