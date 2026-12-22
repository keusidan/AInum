//! `/update` inside a session: runs the launcher's `ainum update` (the same download, checksum and
//! replacement as in a terminal) as a child process and reports what it printed.
//!
//! The update itself lives in the `ainum` launcher, which wraps this crate, so it is reached as a
//! program: this program when it runs as `ainum`, otherwise an `ainum` next to it or on `PATH`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use tokio_util::sync::CancellationToken;

/// The launcher's file name on this OS.
fn launcher_name() -> &'static str {
    if cfg!(windows) { "ainum.exe" } else { "ainum" }
}

fn is_launcher(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(launcher_name()))
}

/// The `ainum` program to run: this one, the one beside it, or the first on `PATH`.
pub fn find_launcher(exe: Option<&Path>, path_var: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    if let Some(exe) = exe {
        if is_launcher(exe) {
            return Some(exe.to_path_buf());
        }
        if let Some(beside) = exe.parent().map(|d| d.join(launcher_name()))
            && beside.is_file()
        {
            return Some(beside);
        }
    }
    std::env::split_paths(path_var?).map(|d| d.join(launcher_name())).find(|p| p.is_file())
}

/// The launcher's arguments for `/update [cli|gui] [options]`.
pub fn update_args(rest: &str) -> Vec<String> {
    let mut words: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
    match words.first().map(String::as_str) {
        Some("cli" | "gui") => {
            let which = words.remove(0);
            let mut out = vec![which, "update".to_string()];
            out.extend(words);
            out
        }
        _ => {
            let mut out = vec!["update".to_string()];
            out.extend(words);
            out
        }
    }
}

/// What `/update` shows: the launcher's output, and whether to restart for a new version.
pub fn report(output: &str, ok: bool, before: &str, after: Option<&str>) -> String {
    let mut s = output.trim_end().to_string();
    if !ok {
        s.push_str("\n✕ The update did not finish (see above)");
    } else if let Some(after) = after.filter(|a| *a != before) {
        s.push_str(&format!("\nNow {after} is installed (this session runs {before}): it starts again on {after} once nothing is running"));
    }
    s
}

/// What `/update` did: the text to show, and the program to start again when a new version was installed.
pub struct Updated {
    pub text: String,
    pub restart: Option<PathBuf>,
}

/// Starts [program] again on session [session] in this folder, in place of this process (the new version
/// takes over the terminal). Returns only when it could not be started.
pub fn restart_into(program: &Path, session: &str) -> std::io::Error {
    let mut cmd = std::process::Command::new(program);
    if !session.is_empty() {
        cmd.args(["-r", session]);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.exec()
    }
    #[cfg(not(unix))]
    {
        match cmd.status() {
            Ok(status) => std::process::exit(status.code().unwrap_or(0)),
            Err(e) => e,
        }
    }
}

/// Runs the launcher's update and returns what to show.
pub async fn run(rest: &str, cancel: &CancellationToken) -> Result<Updated> {
    let exe = std::env::current_exe().ok();
    let path_var = std::env::var_os("PATH");
    let Some(launcher) = find_launcher(exe.as_deref(), path_var.as_deref()) else {
        bail!("No ainum program was found next to this one or on PATH: run `ainum update` in a terminal");
    };
    let mut cmd = tokio::process::Command::new(&launcher);
    cmd.args(update_args(rest)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let child = cmd.spawn().with_context(|| format!("cannot run {}", launcher.display()))?;
    let out = tokio::select! {
        out = child.wait_with_output() => out.with_context(|| format!("{} stopped", launcher.display()))?,
        _ = cancel.cancelled() => bail!("Update stopped"),
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let after = tokio::process::Command::new(&launcher)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .await
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().nth(1).map(str::to_string));
    let before = env!("CARGO_PKG_VERSION");
    let newer = out.status.success() && after.as_deref().is_some_and(|a| a != before);
    Ok(Updated { text: report(&text, out.status.success(), before, after.as_deref()), restart: newer.then_some(launcher) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_become_the_launchers_update_command() {
        assert_eq!(update_args(""), ["update"]);
        assert_eq!(update_args("--check"), ["update", "--check"]);
        assert_eq!(update_args("gui --force"), ["gui", "update", "--force"]);
        assert_eq!(update_args("cli"), ["cli", "update"]);
    }

    #[test]
    fn the_launcher_is_this_program_or_one_beside_it_or_on_path() {
        let dir = std::env::temp_dir().join(format!("ainum-self-update-{}", std::process::id()));
        let bin = dir.join("bin");
        let other = dir.join("other");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let me = bin.join(launcher_name());
        assert_eq!(find_launcher(Some(&me), None), Some(me.clone()));
        let arce = bin.join("arce");
        assert_eq!(find_launcher(Some(&arce), None), None);
        std::fs::write(other.join(launcher_name()), b"").unwrap();
        let path = std::env::join_paths([&other]).unwrap();
        assert_eq!(find_launcher(Some(&arce), Some(&path)), Some(other.join(launcher_name())));
        std::fs::write(&me, b"").unwrap();
        assert_eq!(find_launcher(Some(&arce), Some(&path)), Some(me));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_version_asks_for_a_restart() {
        assert!(report("Updated\n", true, "2.3.11", Some("2.3.12")).contains("starts again on 2.3.12"));
        assert!(!report("up to date\n", true, "2.3.11", Some("2.3.11")).contains("starts again"));
        assert!(report("✕ 403\n", false, "2.3.11", None).contains("did not finish"));
    }
}
