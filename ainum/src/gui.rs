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
    /// this program's own path, links resolved (for the app it ships inside)
    pub exe: Option<PathBuf>,
}

impl Env {
    pub fn from_process() -> Env {
        Env {
            override_path: std::env::var_os("AINUM_GUI").filter(|v| !v.is_empty()).map(PathBuf::from),
            home: dirs_home(),
            local_app_data: std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from),
            program_files: std::env::var_os("ProgramFiles").filter(|v| !v.is_empty()).map(PathBuf::from),
            path_dirs: std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default(),
            exe: crate::path::current_exe().ok(),
        }
    }
}

fn dirs_home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The names of the folder the GUI app is installed in.
const APP_NAMES: [&str; 2] = ["AInum", "ARCE.AI"];

/// The GUI's executable on Linux (Flutter's BINARY_NAME), then the name it had before. Releases
/// still carry a copy under the old name, for the shortcuts and updaters of older installs.
const GUI_EXES_LINUX: [&str; 2] = ["ainum-gui", "arce_ai"];

/// The same on Windows.
const GUI_EXES_WINDOWS: [&str; 2] = ["AInum.exe", "arce_ai.exe"];

/// Where the app is when `exe` is the CLI shipped inside it, in the `bin` folder of a release:
/// Linux `<root>/bin/ainum` next to `<root>/ainum-gui`, Windows `<root>\bin\ainum.exe` next to
/// `<root>\AInum.exe` (older releases: `arce_ai`), macOS `<X>.app/Contents/Resources/bin/ainum`
/// inside `<X>.app`.
pub fn bundle_candidates(os: Os, exe: &Path) -> Vec<Found> {
    let Some(bin) = exe.parent() else { return vec![] };
    let named = |p: &Path, name: &str| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name));
    if !named(bin, "bin") {
        return vec![];
    }
    let Some(root) = bin.parent() else { return vec![] };
    match os {
        Os::Mac => {
            let app = root.parent().filter(|c| named(root, "Resources") && named(c, "Contents")).and_then(Path::parent);
            match app {
                Some(app) if app.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) => {
                    vec![Found { path: app.to_path_buf(), kind: Kind::MacApp }]
                }
                _ => vec![],
            }
        }
        Os::Windows => GUI_EXES_WINDOWS.iter().map(|n| Found { path: root.join(n), kind: Kind::Exe }).collect(),
        Os::Linux | Os::Other => GUI_EXES_LINUX.iter().map(|n| Found { path: root.join(n), kind: Kind::Exe }).collect(),
    }
}

/// This program as part of an app release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bundle {
    /// in the `bin` folder of a desktop release, next to this app
    Desktop(Found),
    /// the native library of the Android app (shown as `ainum` in the app's Linux environment)
    Android,
}

/// Whether `exe` ships inside an app release (`exists` is `Path::exists` outside the tests).
pub fn bundle(os: Os, exe: &Path, exists: impl Fn(&Path) -> bool) -> Option<Bundle> {
    if exe.file_name().is_some_and(|n| n == crate::path::ANDROID_LIB_NAME) {
        return Some(Bundle::Android);
    }
    bundle_candidates(os, exe).into_iter().find(|f| exists(&f.path)).map(Bundle::Desktop)
}

pub fn current_bundle() -> Option<Bundle> {
    let exe = crate::path::current_exe().ok()?;
    if android_linux_env(&exe) {
        return Some(Bundle::Android);
    }
    bundle(Os::current(), &exe, |p| p.exists())
}

/// Set to `android` by the Android app for the programs it runs in its Linux environment.
pub const BUNDLED_ENV: &str = "AINUM_BUNDLED";

/// Whether `/proc/self/mountinfo` shows an Android system (it mounts `/apex`). The app's Linux
/// environment shares the host's `/proc`, so this holds inside it too.
pub fn mountinfo_is_android(text: &str) -> bool {
    text.lines().filter_map(|l| l.split(' ').nth(4)).any(|mp| mp == "/apex" || mp.starts_with("/apex/"))
}

/// Whether `exe` is the program the Android app shows in its Linux environment (as
/// `/usr/local/bin/ainum` and `/usr/local/bin/arce`, read-only).
pub fn is_android_linux_env(exe: &Path, bundled_env: Option<&str>, mountinfo: impl FnOnce() -> String) -> bool {
    if bundled_env == Some("android") {
        return true;
    }
    exe.parent() == Some(Path::new("/usr/local/bin")) && mountinfo_is_android(&mountinfo())
}

pub fn android_linux_env(exe: &Path) -> bool {
    cfg!(target_os = "linux")
        && is_android_linux_env(exe, std::env::var(BUNDLED_ENV).ok().as_deref(), || {
            std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default()
        })
}

/// Every place the app is looked for, best first.
pub fn candidates(os: Os, env: &Env) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    let exe = |p: PathBuf| Found { path: p, kind: Kind::Exe };
    let app = |p: PathBuf| Found { path: p, kind: Kind::MacApp };

    if let Some(p) = &env.override_path {
        let kind = if p.extension().is_some_and(|e| e == "app") { Kind::MacApp } else { Kind::Exe };
        out.push(Found { path: p.clone(), kind });
    }

    // the app this program ships inside
    if let Some(exe) = &env.exe {
        out.extend(bundle_candidates(os, exe));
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
                for gui in GUI_EXES_LINUX {
                    out.push(exe(home.join(".local/opt/ainum-gui").join(gui)));
                }
                for name in APP_NAMES {
                    for gui in GUI_EXES_LINUX {
                        out.push(exe(home.join("Applications").join(name).join(gui)));
                    }
                }
            }
            out.push(exe(PathBuf::from("/opt/ainum/gui/ainum-gui")));
            out.push(exe(PathBuf::from("/opt/ainum/gui/arce_ai")));
            for name in APP_NAMES {
                for gui in GUI_EXES_LINUX {
                    out.push(exe(PathBuf::from("/opt").join(name).join(gui)));
                }
            }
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
                for gui in GUI_EXES_WINDOWS {
                    out.push(exe(root.join("AInum").join("gui").join(gui)));
                }
                for name in APP_NAMES {
                    for gui in GUI_EXES_WINDOWS {
                        out.push(exe(root.join(name).join(gui)));
                    }
                }
            }
        }
    }
    out
}

/// The first candidate that exists (`exists` is `Path::exists` outside the tests).
#[cfg(test)]
pub fn find(os: Os, env: &Env, exists: impl Fn(&Path) -> bool) -> Option<Found> {
    candidates(os, env).into_iter().find(|c| exists(&c.path))
}

/// Every install found, best first: one entry per app folder (a link to it, or the app's second
/// executable name in the same folder, counts once).
pub fn find_all(os: Os, env: &Env, exists: impl Fn(&Path) -> bool) -> Vec<Found> {
    let mut seen = std::collections::HashSet::new();
    let folder = |c: &Found| {
        let real = std::fs::canonicalize(&c.path).unwrap_or_else(|_| c.path.clone());
        match c.kind {
            Kind::MacApp => real,
            Kind::Exe => real.parent().map(Path::to_path_buf).unwrap_or(real),
        }
    };
    candidates(os, env).into_iter().filter(|c| exists(&c.path)).filter(|c| seen.insert(folder(c))).collect()
}

/// Which of the installs found to use: the one `AINUM_GUI` names or the app this program ships
/// inside (both are listed first, see [candidates]), else the newest version; among equal versions,
/// the one listed first. [version] reads a found app's version (None: unknown, ranked last).
pub fn choose<V: Ord + Copy>(found: &[Found], pinned: bool, version: impl Fn(&Found) -> Option<V>) -> Option<usize> {
    if found.is_empty() {
        return None;
    }
    if pinned {
        return Some(0);
    }
    let versions: Vec<Option<V>> = found.iter().map(&version).collect();
    let mut best = 0;
    for i in 1..found.len() {
        if versions[i] > versions[best] {
            best = i;
        }
    }
    Some(best)
}

/// The app `ainum gui` starts (and `ainum update` updates), with the other installs found and their
/// versions.
pub struct Installed {
    pub chosen: Found,
    pub version: Option<crate::update::Version>,
    pub others: Vec<(Found, Option<crate::update::Version>)>,
}

pub fn installed() -> Option<Installed> {
    let os = Os::current();
    let env = Env::from_process();
    let found = find_all(os, &env, |p| p.exists());
    let pinned = env.override_path.as_ref().is_some_and(|p| p.exists())
        || env.exe.as_ref().is_some_and(|exe| bundle_candidates(os, exe).iter().any(|c| c.path.exists()));
    let versions: Vec<Option<crate::update::Version>> = found.iter().map(|f| crate::gui_update::found_version(f, os)).collect();
    let i = choose(&found, pinned, |f| versions[found.iter().position(|g| g == f).unwrap_or(0)])?;
    let others = found.iter().cloned().zip(versions.iter().copied()).enumerate().filter(|(j, _)| *j != i).map(|(_, x)| x).collect();
    Some(Installed { chosen: found[i].clone(), version: versions[i], others })
}

pub fn find_installed() -> Option<Found> {
    installed().map(|i| i.chosen)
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

const USAGE: &str = "Usage: ainum gui
       ainum gui update [--check] [--version X.Y.Z] [--force]

  Starts the installed GUI app and returns at once (the app keeps running on its own).
  `ainum gui update` updates the installed app (see `ainum gui update --help`).
  Set AINUM_GUI to the app's path if it is installed somewhere non-standard.";

/// What `ainum gui ARGS` asks for. `update` is routed before this (`route.rs`).
#[derive(Debug, PartialEq, Eq)]
pub enum Ask {
    Start,
    Help,
}

/// `ainum gui` takes nothing but `--help`: an unknown argument is an error, not something passed on
/// to the app (the app reads no command line, so a typo would silently start it as usual).
pub fn parse(args: &[OsString]) -> Result<Ask, String> {
    match args {
        [] => Ok(Ask::Start),
        [a] if a == "--help" || a == "-h" => Ok(Ask::Help),
        [a, ..] => Err(format!("unknown argument: {}", a.to_string_lossy())),
    }
}

/// `ainum gui`: starts the app and returns at once (the app keeps running on its own).
pub fn run(args: &[OsString]) -> i32 {
    match parse(args) {
        Ok(Ask::Start) => {}
        Ok(Ask::Help) => {
            println!("{USAGE}");
            return 0;
        }
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return 2;
        }
    }
    let os = Os::current();
    let Some(Installed { chosen: found, version, others }) = installed() else {
        eprintln!("{}", download_hint(os));
        return 1;
    };
    let shown = |v: &Option<crate::update::Version>| v.map(|v| v.to_string()).unwrap_or_else(|| "version unknown".into());
    let mut cmd = match found.kind {
        Kind::Exe => Command::new(&found.path),
        Kind::MacApp => {
            let mut c = Command::new("open");
            c.arg(&found.path);
            c
        }
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    detach(&mut cmd);
    match cmd.spawn() {
        Ok(_) => {
            println!("Started the GUI: {} ({})", found.path.display(), shown(&version));
            if !others.is_empty() {
                println!("Other GUI installs found (not started; set AINUM_GUI to choose one):");
                for (f, v) in &others {
                    println!("  {} ({})", f.path.display(), shown(v));
                }
            }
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

    #[test]
    fn only_help_is_accepted_and_anything_else_is_refused() {
        let v = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(parse(&v(&[])), Ok(Ask::Start));
        assert_eq!(parse(&v(&["--help"])), Ok(Ask::Help));
        assert_eq!(parse(&v(&["-h"])), Ok(Ask::Help));
        for bad in [&["--x"][..], &["--x", "--help"], &["--help", "--x"], &["foo"], &["-"], &["--"]] {
            let err = parse(&v(bad)).unwrap_err();
            assert!(err.starts_with("unknown argument: "), "{bad:?}: {err}");
        }
    }

    #[test]
    fn the_newest_install_is_chosen_unless_one_is_pinned() {
        let f = |p: &str| Found { path: PathBuf::from(p), kind: Kind::Exe };
        let found = [f("/a"), f("/b"), f("/c")];
        let v = |list: [Option<u32>; 3]| move |x: &Found| list[found_index(x)];
        fn found_index(x: &Found) -> usize {
            ["/a", "/b", "/c"].iter().position(|p| x.path == PathBuf::from(p)).unwrap()
        }
        assert_eq!(choose(&found, false, v([Some(1), Some(3), Some(2)])), Some(1));
        assert_eq!(choose(&found, false, v([Some(2), None, Some(2)])), Some(0), "ties keep the order");
        assert_eq!(choose(&found, false, v([None, Some(1), None])), Some(1), "unknown ranks last");
        assert_eq!(choose(&found, true, v([Some(1), Some(3), Some(2)])), Some(0), "AINUM_GUI or the bundle wins");
        assert_eq!(choose::<u32>(&[], false, |_| None), None);
    }

    fn env() -> Env {
        Env {
            override_path: None,
            home: Some(PathBuf::from("/home/u")),
            local_app_data: Some(PathBuf::from("C:/Users/u/AppData/Local")),
            program_files: Some(PathBuf::from("C:/Program Files")),
            path_dirs: vec![PathBuf::from("/usr/bin"), PathBuf::from("/home/u/.local/bin")],
            exe: None,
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

    #[test]
    fn the_app_next_to_the_bin_folder_comes_right_after_the_override() {
        let mut e = env();
        e.exe = Some(PathBuf::from("/opt/AInum/bin/ainum"));
        let c = candidates(Os::Linux, &e);
        assert_eq!(c[0], Found { path: PathBuf::from("/opt/AInum/ainum-gui"), kind: Kind::Exe });
        assert_eq!(c[1], Found { path: PathBuf::from("/opt/AInum/arce_ai"), kind: Kind::Exe }, "an older release");
        e.override_path = Some(PathBuf::from("/my/gui"));
        let c = candidates(Os::Linux, &e);
        assert_eq!(c[0].path, PathBuf::from("/my/gui"));
        assert_eq!(c[1].path, PathBuf::from("/opt/AInum/ainum-gui"));
        assert_eq!(c[2].path, PathBuf::from("/opt/AInum/arce_ai"));
        // the usual places still follow
        assert_eq!(c[3].path, PathBuf::from("/usr/bin/ainum-gui"));
    }

    #[test]
    fn bundle_layouts_per_os() {
        let win = bundle_candidates(Os::Windows, &PathBuf::from("C:/Apps/AInum/bin/ainum.exe"));
        assert_eq!(
            win,
            vec![
                Found { path: PathBuf::from("C:/Apps/AInum").join("AInum.exe"), kind: Kind::Exe },
                Found { path: PathBuf::from("C:/Apps/AInum").join("arce_ai.exe"), kind: Kind::Exe },
            ]
        );
        let mac = bundle_candidates(Os::Mac, &PathBuf::from("/Applications/AInum.app/Contents/Resources/bin/ainum"));
        assert_eq!(mac, vec![Found { path: PathBuf::from("/Applications/AInum.app"), kind: Kind::MacApp }]);
        // not a bundle: no `bin` folder, or a `bin` that is not inside an app
        assert!(bundle_candidates(Os::Linux, &PathBuf::from("/home/u/.local/ainum")).is_empty());
        assert!(bundle_candidates(Os::Mac, &PathBuf::from("/usr/local/bin/ainum")).is_empty());
        assert!(bundle_candidates(Os::Mac, &PathBuf::from("/x/Contents/Resources/bin/ainum")).is_empty());
    }

    #[test]
    fn bundle_detection_on_a_real_folder_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("AInum-v2.0.3-linux-x64");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/ainum"), b"x").unwrap();
        let exe = root.join("bin/ainum");
        // no app next to it yet: a plain install
        assert_eq!(bundle(Os::Linux, &exe, |p| p.exists()), None);
        // an older release: only the old name
        std::fs::write(root.join("arce_ai"), b"x").unwrap();
        assert_eq!(bundle(Os::Linux, &exe, |p| p.exists()), Some(Bundle::Desktop(Found { path: root.join("arce_ai"), kind: Kind::Exe })));
        // a newer one has both, and the new name is the app
        std::fs::write(root.join("ainum-gui"), b"x").unwrap();
        assert_eq!(bundle(Os::Linux, &exe, |p| p.exists()), Some(Bundle::Desktop(Found { path: root.join("ainum-gui"), kind: Kind::Exe })));
        let mut e = env();
        e.exe = Some(exe.clone());
        assert_eq!(find(Os::Linux, &e, |p| p.exists()).map(|f| f.path), Some(root.join("ainum-gui")));

        let app = tmp.path().join("AInum.app");
        std::fs::create_dir_all(app.join("Contents/Resources/bin")).unwrap();
        let mac_exe = app.join("Contents/Resources/bin/ainum");
        assert_eq!(bundle(Os::Mac, &mac_exe, |p| p.exists()), Some(Bundle::Desktop(Found { path: app.clone(), kind: Kind::MacApp })));

        assert_eq!(bundle(Os::Linux, &PathBuf::from("/data/app/x/lib/arm64/libainum.so"), |_| false), Some(Bundle::Android));
        // `ainum-gui` on PATH next to a plain install does not make it a release
        assert_eq!(bundle(Os::Linux, &PathBuf::from("/home/u/.local/bin/ainum"), |p| p == Path::new("/home/u/.local/bin/ainum-gui")), None);
    }

    #[test]
    fn the_android_linux_environment_is_recognized() {
        let android = "22 1 253:1 / / ro - ext4 /dev/block/dm-1 ro\n41 22 0:20 / /apex rw - tmpfs tmpfs rw\n";
        let desktop = "22 1 8:1 / / rw - ext4 /dev/sda1 rw\n30 22 0:5 / /dev rw - devtmpfs udev rw\n";
        assert!(mountinfo_is_android(android));
        assert!(!mountinfo_is_android(desktop));
        assert!(!mountinfo_is_android(""));
        let exe = PathBuf::from("/usr/local/bin/ainum");
        assert!(is_android_linux_env(&exe, None, || android.into()));
        assert!(!is_android_linux_env(&exe, None, || desktop.into()));
        assert!(!is_android_linux_env(&PathBuf::from("/opt/AInum/bin/ainum"), None, || android.into()));
        assert!(is_android_linux_env(&PathBuf::from("/x/ainum"), Some("android"), || desktop.into()));
        assert!(!is_android_linux_env(&exe, Some("other"), || desktop.into()));
    }
}
