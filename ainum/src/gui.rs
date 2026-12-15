//! `ainum gui`: find the installed GUI app and start it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const RELEASES_URL: &str = "https://github.com/keusidan/AInum/releases";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Mac,
    Windows,
    Other,
}

impl Os {
    pub fn current() -> Os {
        match std::env::consts::OS {
            "linux" => Os::Linux,
            "macos" => Os::Mac,
            "windows" => Os::Windows,
            _ => Os::Other,
        }
    }

    /// The prefix of the GUI's release tags on this OS (`linux-v1.2.3`).
    fn tag_prefix(self) -> &'static str {
        match self {
            Os::Linux => "linux-v",
            Os::Mac => "macos-v",
            Os::Windows => "windows-v",
            Os::Other => "",
        }
    }
}

/// How a found app is started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// a program to run
    Exe,
    /// a macOS `.app` bundle, opened with `open`
    MacApp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub kind: Kind,
}

/// What the search needs to know about the machine (so tests can give it any machine).
#[derive(Debug, Default, Clone)]
pub struct Env {
    /// `AINUM_GUI`: the user's own path to the app
    pub override_path: Option<PathBuf>,
    pub home: Option<PathBuf>,
    /// Windows `%LOCALAPPDATA%`
    pub local_app_data: Option<PathBuf>,
    /// Windows `%ProgramFiles%`
    pub program_files: Option<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
}

impl Env {
    pub fn from_process() -> Env {
        Env {
            override_path: std::env::var_os("AINUM_GUI").filter(|v| !v.is_empty()).map(PathBuf::from),
            home: dirs_home(),
            local_app_data: std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from),
            program_files: std::env::var_os("ProgramFiles").filter(|v| !v.is_empty()).map(PathBuf::from),
            path_dirs: std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default(),
        }
    }
}

fn dirs_home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The names the GUI app has had: its own (`arce_ai`, the Flutter executable) and `ainum-gui`.
const APP_NAMES: [&str; 2] = ["AInum", "ARCE.AI"];

/// Every place the app is looked for, best first.
pub fn candidates(os: Os, env: &Env) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    let exe = |p: PathBuf| Found { path: p, kind: Kind::Exe };
    let app = |p: PathBuf| Found { path: p, kind: Kind::MacApp };

    if let Some(p) = &env.override_path {
        let kind = if p.extension().is_some_and(|e| e == "app") { Kind::MacApp } else { Kind::Exe };
        out.push(Found { path: p.clone(), kind });
    }

    // `ainum-gui` on the PATH, on every OS
    let on_path = if os == Os::Windows { "ainum-gui.exe" } else { "ainum-gui" };
    for dir in &env.path_dirs {
        if !dir.as_os_str().is_empty() {
            out.push(exe(dir.join(on_path)));
        }
    }

    match os {
        Os::Linux | Os::Other => {
            if let Some(home) = &env.home {
                out.push(exe(home.join(".local/share/ainum/gui/ainum-gui")));
                out.push(exe(home.join(".local/share/ainum/gui/arce_ai")));
                out.push(exe(home.join(".local/opt/ainum-gui/arce_ai")));
                for name in APP_NAMES {
                    out.push(exe(home.join("Applications").join(name).join("arce_ai")));
                }
            }
            out.push(exe(PathBuf::from("/opt/ainum/gui/ainum-gui")));
            out.push(exe(PathBuf::from("/opt/ainum/gui/arce_ai")));
            out.push(exe(PathBuf::from("/opt/ARCE.AI/arce_ai")));
        }
        Os::Mac => {
            for name in APP_NAMES {
                out.push(app(PathBuf::from("/Applications").join(format!("{name}.app"))));
            }
            if let Some(home) = &env.home {
                for name in APP_NAMES {
                    out.push(app(home.join("Applications").join(format!("{name}.app"))));
                }
            }
        }
        Os::Windows => {
            let roots: Vec<PathBuf> =
                [env.local_app_data.as_ref().map(|p| p.join("Programs")), env.local_app_data.clone(), env.program_files.clone()]
                    .into_iter()
                    .flatten()
                    .collect();
            for root in roots {
                out.push(exe(root.join("AInum").join("gui").join("ainum-gui.exe")));
                out.push(exe(root.join("AInum").join("gui").join("arce_ai.exe")));
                for name in APP_NAMES {
                    out.push(exe(root.join(name).join("arce_ai.exe")));
                }
            }
        }
    }
    out
}

/// The first candidate that exists (`exists` is `Path::exists` outside the tests).
pub fn find(os: Os, env: &Env, exists: impl Fn(&Path) -> bool) -> Option<Found> {
    candidates(os, env).into_iter().find(|c| exists(&c.path))
}

pub fn find_installed() -> Option<Found> {
    find(Os::current(), &Env::from_process(), |p| p.exists())
}

/// Where to get the app when it is not installed.
pub fn download_hint(os: Os) -> String {
    let mut s = format!("GUI app not found. Download: {RELEASES_URL}");
    match os {
        Os::Other => {}
        _ => s.push_str(&format!("\n  Releases for this OS have tags starting with `{}`.", os.tag_prefix())),
    }
    s.push_str(
        "\n  If it is installed somewhere non-standard, set the AINUM_GUI environment variable to the app's path, or put it on PATH as `ainum-gui`.",
    );
    s
}

/// `ainum gui [args]`: starts the app and returns at once (the app keeps running on its own).
pub fn run(args: &[OsString]) -> i32 {
    let os = Os::current();
    let Some(found) = find_installed() else {
        eprintln!("{}", download_hint(os));
        return 1;
    };
    let mut cmd = match found.kind {
        Kind::Exe => {
            let mut c = Command::new(&found.path);
            c.args(args);
            c
        }
        Kind::MacApp => {
            let mut c = Command::new("open");
            c.arg(&found.path);
            if !args.is_empty() {
                c.arg("--args").args(args);
            }
            c
        }
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    detach(&mut cmd);
    match cmd.spawn() {
        Ok(_) => {
            println!("Started the GUI: {}", found.path.display());
            0
        }
        Err(e) => {
            eprintln!("Could not start the GUI ({}): {e}", found.path.display());
            1
        }
    }
}

/// Keeps the app alive after `ainum` exits and away from the terminal's Ctrl-C.
fn detach(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = cmd;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Env {
        Env {
            override_path: None,
            home: Some(PathBuf::from("/home/u")),
            local_app_data: Some(PathBuf::from("C:/Users/u/AppData/Local")),
            program_files: Some(PathBuf::from("C:/Program Files")),
            path_dirs: vec![PathBuf::from("/usr/bin"), PathBuf::from("/home/u/.local/bin")],
        }
    }

    #[test]
    fn path_name_is_ainum_gui_and_comes_first() {
        let c = candidates(Os::Linux, &env());
        assert_eq!(c[0].path, PathBuf::from("/usr/bin/ainum-gui"));
        assert_eq!(c[1].path, PathBuf::from("/home/u/.local/bin/ainum-gui"));
        assert!(c.iter().all(|f| f.kind == Kind::Exe));
    }

    #[test]
    fn override_wins_and_a_dot_app_is_opened_not_run() {
        let mut e = env();
        e.override_path = Some(PathBuf::from("/Users/u/Tools/AInum.app"));
        let c = candidates(Os::Mac, &e);
        assert_eq!(c[0], Found { path: PathBuf::from("/Users/u/Tools/AInum.app"), kind: Kind::MacApp });
        e.override_path = Some(PathBuf::from("/opt/x/gui"));
        assert_eq!(candidates(Os::Linux, &e)[0].kind, Kind::Exe);
    }

    #[test]
    fn macos_looks_in_applications() {
        let c = candidates(Os::Mac, &env());
        let paths: Vec<_> = c.iter().filter(|f| f.kind == Kind::MacApp).map(|f| f.path.clone()).collect();
        assert!(paths.contains(&PathBuf::from("/Applications/ARCE.AI.app")));
        assert!(paths.contains(&PathBuf::from("/Applications/AInum.app")));
        assert!(paths.contains(&PathBuf::from("/home/u/Applications/AInum.app")));
    }

    #[test]
    fn windows_uses_exe_names_and_local_app_data() {
        let c = candidates(Os::Windows, &env());
        assert_eq!(c[0].path, PathBuf::from("/usr/bin").join("ainum-gui.exe"));
        let paths: Vec<_> = c.iter().map(|f| f.path.clone()).collect();
        assert!(paths.contains(&PathBuf::from("C:/Users/u/AppData/Local").join("Programs").join("ARCE.AI").join("arce_ai.exe")));
        assert!(paths.contains(&PathBuf::from("C:/Program Files").join("AInum").join("gui").join("ainum-gui.exe")));
    }

    #[test]
    fn linux_well_known_locations() {
        let paths: Vec<_> = candidates(Os::Linux, &env()).into_iter().map(|f| f.path).collect();
        assert!(paths.contains(&PathBuf::from("/home/u/.local/share/ainum/gui/arce_ai")));
        assert!(paths.contains(&PathBuf::from("/opt/ARCE.AI/arce_ai")));
    }

    #[test]
    fn find_returns_the_first_existing_candidate() {
        let want = PathBuf::from("/opt/ainum/gui/arce_ai");
        let hit = find(Os::Linux, &env(), |p| p == want);
        assert_eq!(hit, Some(Found { path: want, kind: Kind::Exe }));
        assert_eq!(find(Os::Linux, &env(), |_| false), None);
    }

    #[test]
    fn empty_path_entries_are_ignored() {
        let mut e = env();
        e.path_dirs = vec![PathBuf::new()];
        assert!(
            candidates(Os::Linux, &e).iter().all(|f| f.path.as_path() != std::path::Path::new("ainum-gui")),
            "an empty PATH entry must not turn into the current folder"
        );
    }

    #[test]
    fn hint_names_the_release_page_and_the_tag_prefix() {
        let h = download_hint(Os::Linux);
        assert!(h.contains("https://github.com/keusidan/AInum/releases"));
        assert!(h.contains("linux-v"));
        assert!(h.contains("AINUM_GUI"));
        assert!(download_hint(Os::Windows).contains("windows-v"));
        assert!(download_hint(Os::Mac).contains("macos-v"));
    }
}
