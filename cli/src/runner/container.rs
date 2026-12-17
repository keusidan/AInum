//! Commands on a PC inside the app's Docker or Podman container: the one container every chat uses,
//! which sees only the app's workspace folder (as `/workspace`). The app makes and uses it
//! (`desktop_shell.dart`); the command line makes and uses the same one, with the same name, image,
//! mount and network setting, so what one installed in it the other finds.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Docker Hub's official Ubuntu image: the same system the Android environment has.
pub const DEFAULT_IMAGE: &str = "ubuntu:24.04";
pub const DEFAULT_CONTAINER: &str = "ainum-workspace";

/// The container's settings, from the app's `[gui]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerSettings {
    /// `auto` (Docker, else Podman), `docker` or `podman`.
    pub engine: String,
    pub image: String,
    /// The name of the one container every chat uses.
    pub name: String,
    /// Whether the container may reach the network.
    pub network: bool,
}

impl Default for ContainerSettings {
    fn default() -> Self {
        ContainerSettings { engine: "auto".into(), image: DEFAULT_IMAGE.into(), name: DEFAULT_CONTAINER.into(), network: true }
    }
}

/// The container, and the folder of the PC it sees as `/workspace`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub settings: ContainerSettings,
    pub workspace: PathBuf,
}

impl ContainerSettings {
    /// The engines to try, in order.
    pub fn candidates(&self) -> Vec<&'static str> {
        match self.engine.trim().to_ascii_lowercase().as_str() {
            "docker" => vec!["docker"],
            "podman" => vec!["podman"],
            _ => vec!["docker", "podman"],
        }
    }
}

/// The arguments that make the container: the workspace at /workspace and nothing else of the PC, HOME
/// in it, and a process that only waits (commands come in with `exec`).
pub fn create_args(s: &ContainerSettings, workspace: &Path) -> Vec<String> {
    let mut out: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        s.name.clone(),
        "-v".into(),
        format!("{}:/workspace", workspace.display()),
        "-w".into(),
        "/workspace".into(),
        "-e".into(),
        "HOME=/workspace/home".into(),
    ];
    if !s.network {
        out.extend(["--network".into(), "none".into()]);
    }
    out.extend([s.image.clone(), "sleep".into(), "infinity".into()]);
    out
}

/// The arguments of one command: its folder, the names of its variables (their values come from the
/// environment of the engine's own process, never from its command line), and `timeout` inside the
/// container, which stops the command there too.
pub fn exec_args(s: &ContainerSettings, command: &str, cwd: &str, timeout_secs: u64, var_names: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = vec!["exec".into(), "-i".into(), "-w".into(), cwd.into()];
    for name in var_names {
        out.extend(["-e".into(), name.to_string()]);
    }
    out.extend([
        s.name.clone(),
        "timeout".into(),
        "-s".into(),
        "KILL".into(),
        timeout_secs.to_string(),
        "sh".into(),
        "-c".into(),
        command.into(),
    ]);
    out
}

/// The arguments that ask whether the container runs (`true` / `false`; an error when there is none).
pub fn inspect_args(name: &str) -> Vec<String> {
    vec!["container".into(), "inspect".into(), "-f".into(), "{{.State.Running}}".into(), name.into()]
}

/// The folder in the container a command starts in: `/workspace` when none is given, the same place for a
/// folder of the workspace on the PC, an absolute path inside as it is. A folder of the PC outside the
/// workspace is not in the container: None.
pub fn inner_cwd(workspace: &Path, cwd: &str) -> Option<String> {
    let given = cwd.trim();
    if given.is_empty() {
        return Some("/workspace".into());
    }
    if let Ok(rest) = Path::new(given).strip_prefix(workspace) {
        let parts: Vec<String> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        return Some(if parts.is_empty() { "/workspace".into() } else { format!("/workspace/{}", parts.join("/")) });
    }
    if given == "/workspace" || given.starts_with("/workspace/") {
        return Some(given.into());
    }
    None
}

/// What the engine said when asked whether the container runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Missing,
    Running,
    Stopped,
}

async fn output(program: &str, args: &[String]) -> std::io::Result<std::process::Output> {
    let mut c = tokio::process::Command::new(program);
    c.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    // a stuck engine must not hold a command for ever
    match tokio::time::timeout(Duration::from_secs(120), c.output()).await {
        Ok(r) => r,
        Err(_) => Err(std::io::Error::new(std::io::ErrorKind::TimedOut, format!("{program} did not answer"))),
    }
}

/// The engine to use: the first of the candidates whose `version` answers. Err says why none does.
pub async fn find_engine(s: &ContainerSettings) -> Result<&'static str, String> {
    let mut not_running = None;
    for name in s.candidates() {
        match output(name, &["version".into()]).await {
            Ok(o) if o.status.success() => return Ok(name),
            // the program is there, but its service does not answer (Docker Desktop not started, no daemon)
            Ok(_) => not_running = not_running.or(Some(name)),
            Err(_) => {}
        }
    }
    Err(match not_running {
        Some(name) => format!("{name} is installed but not running (start Docker Desktop or its service)"),
        None => "neither Docker nor Podman was found".into(),
    })
}

pub async fn state(engine: &str, name: &str) -> State {
    match output(engine, &inspect_args(name)).await {
        Ok(o) if o.status.success() => {
            if String::from_utf8_lossy(&o.stdout).trim() == "true" {
                State::Running
            } else {
                State::Stopped
            }
        }
        _ => State::Missing,
    }
}

/// Makes the container, or starts it, so that a command can go in; the engine's name.
pub async fn ensure(c: &Container) -> Result<&'static str, String> {
    let engine = find_engine(&c.settings).await?;
    let _ = std::fs::create_dir_all(c.workspace.join("home"));
    match state(engine, &c.settings.name).await {
        State::Running => {}
        State::Missing => {
            let made = output(engine, &create_args(&c.settings, &c.workspace)).await.map_err(|e| e.to_string())?;
            if !made.status.success() {
                return Err(format!("could not create the container: {}", String::from_utf8_lossy(&made.stderr).trim()));
            }
        }
        State::Stopped => {
            let started = output(engine, &["start".into(), c.settings.name.clone()]).await.map_err(|e| e.to_string())?;
            if !started.status.success() {
                return Err(format!("could not start the container: {}", String::from_utf8_lossy(&started.stderr).trim()));
            }
        }
    }
    Ok(engine)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_container_is_made_as_the_app_makes_it() {
        let s = ContainerSettings::default();
        assert_eq!(
            create_args(&s, Path::new("/home/me/.local/share/ai.arce.app/workspace")),
            strings(&[
                "run",
                "-d",
                "--name",
                "ainum-workspace",
                "-v",
                "/home/me/.local/share/ai.arce.app/workspace:/workspace",
                "-w",
                "/workspace",
                "-e",
                "HOME=/workspace/home",
                "ubuntu:24.04",
                "sleep",
                "infinity",
            ])
        );
        let off = ContainerSettings { network: false, image: "debian:12".into(), name: "arce-workspace".into(), ..s };
        let args = create_args(&off, Path::new("/w"));
        assert_eq!(&args[10..], strings(&["--network", "none", "debian:12", "sleep", "infinity"]));
        assert_eq!(args[3], "arce-workspace");
    }

    #[test]
    fn a_command_goes_in_with_exec_and_timeout() {
        let s = ContainerSettings::default();
        assert_eq!(
            exec_args(&s, "ls -la", "/workspace/p", 30, &["AINUM_SECRET_TOK"]),
            strings(&[
                "exec",
                "-i",
                "-w",
                "/workspace/p",
                "-e",
                "AINUM_SECRET_TOK",
                "ainum-workspace",
                "timeout",
                "-s",
                "KILL",
                "30",
                "sh",
                "-c",
                "ls -la"
            ])
        );
        assert_eq!(inspect_args("x"), strings(&["container", "inspect", "-f", "{{.State.Running}}", "x"]));
    }

    #[test]
    fn engines_are_tried_as_the_setting_says() {
        let mut s = ContainerSettings::default();
        assert_eq!(s.candidates(), vec!["docker", "podman"]);
        s.engine = "Podman".into();
        assert_eq!(s.candidates(), vec!["podman"]);
        s.engine = "docker".into();
        assert_eq!(s.candidates(), vec!["docker"]);
    }

    #[test]
    fn folders_of_the_workspace_map_into_the_container() {
        let ws = Path::new("/home/me/ws");
        assert_eq!(inner_cwd(ws, "").as_deref(), Some("/workspace"));
        assert_eq!(inner_cwd(ws, "/home/me/ws").as_deref(), Some("/workspace"));
        assert_eq!(inner_cwd(ws, "/home/me/ws/a/b").as_deref(), Some("/workspace/a/b"));
        assert_eq!(inner_cwd(ws, "/workspace/x").as_deref(), Some("/workspace/x"));
        assert_eq!(inner_cwd(ws, "/home/me/other"), None);
    }
}
