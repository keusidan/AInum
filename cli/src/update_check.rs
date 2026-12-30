//! The look for a newer version when the interactive program starts: at most once per
//! `ui.update_check_hours` (12 by default, as the app's update interval), through the launcher's own
//! `ainum cli update --check` (nothing is downloaded). A newer version found is remembered, so the
//! banner shows at each start until it is installed (`/update`), without asking the network again.
//! `ui.update_check = false` turns it off.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::settings::Paths;
use crate::settings_spec::UiSettings;

/// How long the launcher may take to answer.
const TIMEOUT: Duration = Duration::from_secs(20);

/// What the last look found, kept in the data folder.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct State {
    /// when the last look ran (seconds since the Unix epoch)
    pub checked: i64,
    /// the newer version it found, if any
    #[serde(default)]
    pub newer: Option<String>,
}

fn state_file(paths: &Paths) -> PathBuf {
    paths.data_dir.join("update_check.json")
}

/// The state in the data folder (the default when there is none or it cannot be read).
pub fn load(paths: &Paths) -> State {
    std::fs::read_to_string(state_file(paths)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(paths: &Paths, state: &State) {
    let file = state_file(paths);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, serde_json::to_string(state).unwrap_or_default());
}

/// Whether a look is due at [now]: never looked, the clock went back, or [hours] passed since [checked].
pub fn due(checked: i64, now: i64, hours: u64) -> bool {
    checked <= 0 || now < checked || now - checked >= (hours.max(1) as i64) * 3600
}

/// `X.Y.Z` as numbers (anything else after the numbers is ignored).
fn version(v: &str) -> Option<(u64, u64, u64)> {
    let mut parts = v.trim().trim_start_matches('v').split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>());
    let mut next = || parts.next().and_then(|p| p.parse::<u64>().ok());
    Some((next()?, next()?, next()?))
}

/// Whether [candidate] is newer than [current].
pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((version(candidate), version(current)), (Some(a), Some(b)) if a > b)
}

/// The newer version the launcher's `update --check` reports, or None (up to date, or not said).
pub fn parse(output: &str) -> Option<String> {
    if !output.contains("A newer version is available") {
        return None;
    }
    output
        .lines()
        .find_map(|l| l.trim().strip_prefix("Target version:"))
        .and_then(|rest| rest.split_whitespace().next())
        .map(str::to_string)
}

/// The line shown at start.
pub fn banner(newer: &str, current: &str) -> String {
    format!("AInum {newer} is available (this is {current}): /update installs it")
}

/// Asks the launcher, bounded by [TIMEOUT]; None when it cannot be asked or says nothing newer.
async fn ask_launcher() -> Option<Option<String>> {
    let exe = std::env::current_exe().ok();
    let path_var = std::env::var_os("PATH");
    let launcher = crate::self_update::find_launcher(exe.as_deref(), path_var.as_deref())?;
    let mut cmd = tokio::process::Command::new(launcher);
    cmd.args(crate::self_update::update_args("cli --check"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(TIMEOUT, cmd.output()).await.ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse(&String::from_utf8_lossy(&out.stdout)))
}

/// What is known without asking the launcher: Some(the banner, or None) when no look is due or the
/// setting is off; None when a look is due.
pub fn remembered(paths: &Paths, ui: &UiSettings) -> Option<Option<String>> {
    if !ui.update_check {
        return Some(None);
    }
    let current = env!("CARGO_PKG_VERSION");
    let state = load(paths);
    if due(state.checked, chrono::Utc::now().timestamp(), ui.update_check_hours) {
        return None;
    }
    Some(state.newer.filter(|v| is_newer(v, current)).map(|v| banner(&v, current)))
}

/// The banner to show at start, or None: the setting is off, nothing newer was found, or the look
/// could not run. Asks the launcher only when a look is due.
pub async fn check(paths: &Paths, ui: &UiSettings) -> Option<String> {
    if !ui.update_check {
        return None;
    }
    let current = env!("CARGO_PKG_VERSION");
    let mut state = load(paths);
    let now = chrono::Utc::now().timestamp();
    if due(state.checked, now, ui.update_check_hours) {
        // a look that could not run is tried again next time
        let found = ask_launcher().await?;
        state = State { checked: now, newer: found };
        save(paths, &state);
    }
    state.newer.filter(|v| is_newer(v, current)).map(|v| banner(&v, current))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_is_due_once_the_interval_passed() {
        assert!(due(0, 1000, 12));
        assert!(!due(1000, 1000 + 11 * 3600, 12));
        assert!(due(1000, 1000 + 12 * 3600, 12));
        assert!(due(5000, 1000, 12), "the clock went back");
    }

    #[test]
    fn the_launchers_check_is_read_and_only_a_newer_version_is_shown() {
        let newer = "Current version: 2.3.28  (linux x86_64, keusidan/arce.ai-cli)\nTarget version:  2.4.0  (ainum-v2.4.0)\nA newer version is available: ainum-2.4.0-linux-x86_64.tar.gz\n(nothing downloaded because of --check)\n";
        assert_eq!(parse(newer).as_deref(), Some("2.4.0"));
        assert_eq!(parse("Current version: 2.3.28\nTarget version:  2.3.28  (ainum-v2.3.28)\nCommand line already up to date\n"), None);
        assert!(is_newer("2.4.0", "2.3.28") && is_newer("2.3.29", "2.3.28"));
        assert!(!is_newer("2.3.28", "2.3.28") && !is_newer("2.3.9", "2.3.28") && !is_newer("x", "2.3.28"));
        assert_eq!(banner("2.4.0", "2.3.28"), "AInum 2.4.0 is available (this is 2.3.28): /update installs it");
    }

    #[tokio::test]
    async fn a_remembered_newer_version_is_shown_without_asking_again_and_nothing_when_off() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        save(&paths, &State { checked: chrono::Utc::now().timestamp(), newer: Some("999.0.0".into()) });
        let ui = UiSettings::default();
        assert_eq!(check(&paths, &ui).await, Some(banner("999.0.0", env!("CARGO_PKG_VERSION"))));
        assert_eq!(remembered(&paths, &ui), Some(Some(banner("999.0.0", env!("CARGO_PKG_VERSION")))));
        save(&paths, &State { checked: 1, newer: None });
        assert_eq!(remembered(&paths, &ui), None, "a look is due");
        save(&paths, &State { checked: chrono::Utc::now().timestamp(), newer: Some("0.0.1".into()) });
        assert_eq!(check(&paths, &ui).await, None, "an older one is not shown");
        let off = UiSettings { update_check: false, ..UiSettings::default() };
        save(&paths, &State { checked: chrono::Utc::now().timestamp(), newer: Some("999.0.0".into()) });
        assert_eq!(check(&paths, &off).await, None);
    }
}
