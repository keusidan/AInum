//! The Android app's Linux environment, run by the command line itself: an Ubuntu root file system
//! that proot runs commands in, and one workspace folder shared by every chat, seen inside as
//! `/workspace`.
//!
//! The app sets it up (`LinuxEnv.kt`): it downloads and unpacks the root file system, and its APK
//! carries proot as native libraries, which Android unpacks into the app's native library folder
//! (the only place an app may start a program from). The command line the app carries
//! (`libainum_native.so`) lives in that same folder, and the app starts it with `HOME` set to the
//! workspace's `home`. From those two facts this finds every path the app uses, and builds the same
//! command lines the app builds, so a command runs the same whether the app or the command line
//! started it.
//!
//! proot is not a sandbox: a command runs with the app's own user, and proot only translates paths.

use std::path::{Path, PathBuf};

/// The `PATH` inside the environment.
pub const INNER_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Where the app's files are, as the app lays them out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProotEnv {
    /// The app's native library folder: `libproot.so`, `libproot_loader.so`, `libainum.so`.
    pub library_dir: PathBuf,
    /// The app's data folder (`filesDir`): `linux/rootfs`, `workspace`.
    pub files_dir: PathBuf,
    /// The app's cache folder (`cacheDir`): proot's temporary files.
    pub cache_dir: PathBuf,
}

/// The settings of the environment that the app keeps in its `[gui]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProotSettings {
    /// The most the workspace may hold, in bytes; 0 is no limit.
    pub workspace_limit_bytes: u64,
    /// Start proot without its seccomp filter (`PROOT_NO_SECCOMP=1`), for devices that refuse it.
    pub no_seccomp: bool,
}

impl Default for ProotSettings {
    fn default() -> Self {
        ProotSettings { workspace_limit_bytes: 2048 * 1024 * 1024, no_seccomp: false }
    }
}

impl ProotEnv {
    /// The environment of this process, when it is the command line the Android app carries: built for
    /// Android, started by the app (`AINUM_BUNDLED=android`), and proot is beside the program. Whether
    /// the root file system is installed is not checked here ([`ProotEnv::installed`]).
    pub fn detect() -> Option<ProotEnv> {
        if !cfg!(target_os = "android") || std::env::var("AINUM_BUNDLED").ok().as_deref() != Some("android") {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let env = ProotEnv::from_paths(exe.parent()?, &home)?;
        env.proot_present().then_some(env)
    }

    /// The layout from the folder the program is in and its `HOME` (`<filesDir>/workspace/home`).
    /// `cacheDir` is the folder `cache` beside `filesDir`, as Android makes it.
    pub fn from_paths(library_dir: &Path, home: &Path) -> Option<ProotEnv> {
        let workspace = home.parent()?;
        if workspace.file_name()? != "workspace" {
            return None;
        }
        let files_dir = workspace.parent()?;
        let cache_dir = files_dir.parent()?.join("cache");
        Some(ProotEnv { library_dir: library_dir.to_path_buf(), files_dir: files_dir.to_path_buf(), cache_dir })
    }

    pub fn proot(&self) -> PathBuf {
        self.library_dir.join("libproot.so")
    }
    pub fn loader(&self) -> PathBuf {
        self.library_dir.join("libproot_loader.so")
    }
    /// The linux-aarch64 command line, seen inside as `/usr/local/bin/ainum` and `/usr/local/bin/arce`.
    pub fn inner_cli(&self) -> PathBuf {
        self.library_dir.join("libainum.so")
    }
    pub fn rootfs(&self) -> PathBuf {
        self.files_dir.join("linux/rootfs")
    }
    pub fn marker(&self) -> PathBuf {
        self.files_dir.join("linux/rootfs.json")
    }
    pub fn workspace(&self) -> PathBuf {
        self.files_dir.join("workspace")
    }
    pub fn tmp(&self) -> PathBuf {
        self.cache_dir.join("proot-tmp")
    }

    pub fn proot_present(&self) -> bool {
        self.proot().is_file() && self.loader().is_file()
    }

    /// Whether the root file system is unpacked and finished (what the app checks).
    pub fn installed(&self) -> bool {
        let rootfs = self.rootfs();
        rootfs.is_dir() && self.marker().is_file() && rootfs.join("bin").exists()
    }

    /// Why a command cannot run now, for the model and the user; None when it can.
    pub fn problem(&self) -> Option<String> {
        if !self.proot_present() {
            return Some("this app has no proot".into());
        }
        if !self.installed() {
            return Some(
                "the Linux environment is not installed: install it in the app (Settings, Linux environment), then try again".into(),
            );
        }
        None
    }

    /// The environment proot itself is started with (not what the command sees).
    pub fn proot_vars(&self, settings: &ProotSettings) -> Vec<(String, String)> {
        let mut out = vec![
            ("PROOT_LOADER".to_string(), self.loader().display().to_string()),
            ("PROOT_TMP_DIR".to_string(), self.tmp().display().to_string()),
        ];
        if settings.no_seccomp {
            out.push(("PROOT_NO_SECCOMP".into(), "1".into()));
        }
        out
    }

    /// What every proot command line starts with, up to the program that is run inside. [vars] are
    /// variables for this one command (`env -i` clears everything else, so they are named here).
    pub fn base(&self, cwd: &str, vars: &[(String, String)], term: &str) -> Vec<String> {
        let cli = self.inner_cli();
        let mut out: Vec<String> = vec![
            self.proot().display().to_string(),
            "--kill-on-exit".into(),
            "--link2symlink".into(),
            "-0".into(),
            "-r".into(),
            self.rootfs().display().to_string(),
            "-b".into(),
            "/dev".into(),
            "-b".into(),
            "/proc".into(),
            "-b".into(),
            format!("{}:/workspace", self.workspace().display()),
        ];
        if cli.is_file() {
            out.extend(["-b".into(), format!("{}:/usr/local/bin/ainum", cli.display())]);
            out.extend(["-b".into(), format!("{}:/usr/local/bin/arce", cli.display())]);
        }
        out.extend([
            "-w".into(),
            cwd.into(),
            "/usr/bin/env".into(),
            "-i".into(),
            "HOME=/workspace/home".into(),
            format!("PATH={INNER_PATH}"),
            "LANG=C.UTF-8".into(),
            format!("TERM={term}"),
            "TMPDIR=/tmp".into(),
            "SHELL=/bin/bash".into(),
        ]);
        // tells the bundled command line that the app updates it (so `ainum update` does not replace itself)
        if cli.is_file() {
            out.push("AINUM_BUNDLED=android".into());
        }
        out.extend(vars.iter().map(|(k, v)| format!("{k}={v}")));
        out
    }

    /// The command line of [command] (a `bash -c` string), run in [cwd] inside the root file system.
    pub fn command(&self, command: &str, cwd: &str, vars: &[(String, String)]) -> Vec<String> {
        let mut out = self.base(cwd, vars, "dumb");
        out.extend(["/bin/bash".into(), "-c".into(), command.into()]);
        out
    }

    /// The command line of a session: [command] runs under a pseudo terminal (`script` from util-linux,
    /// part of the base system) of the size asked for. The command is handed over as an argument ($1),
    /// so no quoting of it can go wrong.
    pub fn session_command(&self, command: &str, cwd: &str, vars: &[(String, String)], cols: u16, rows: u16) -> Vec<String> {
        let mut out = self.base(cwd, vars, "xterm-256color");
        out.extend([
            "/bin/bash".into(),
            "-c".into(),
            "exec script -qefc \"$1\" /dev/null".into(),
            "arce-session".into(),
            format!("stty cols {cols} rows {rows} 2>/dev/null; {command}"),
        ]);
        out
    }

    /// The folder inside the environment a command starts in: `/workspace` when none is given, the same
    /// place inside for a folder of the workspace on the device, and an absolute path inside as it is.
    pub fn inner_cwd(&self, cwd: &str) -> String {
        let given = cwd.trim();
        if given.is_empty() {
            return "/workspace".into();
        }
        let ws = self.workspace();
        if let Ok(rest) = Path::new(given).strip_prefix(&ws) {
            let rest = rest.to_string_lossy();
            return if rest.is_empty() { "/workspace".into() } else { format!("/workspace/{rest}") };
        }
        if given.starts_with('/') && !given.contains('\n') && !given.contains('\0') {
            return given.to_string();
        }
        "/workspace".into()
    }

    /// Makes the folders a command needs (the app makes them before every command).
    pub fn prepare(&self) {
        let _ = std::fs::create_dir_all(self.workspace().join("home"));
        let _ = std::fs::create_dir_all(self.tmp());
    }
}

/// The names the app sets itself, or that change how a program is loaded: a secret may not take them.
const RESERVED: &[&str] = &[
    "HOME",
    "PATH",
    "LANG",
    "TERM",
    "TMPDIR",
    "SHELL",
    "USER",
    "PWD",
    "PROOT_LOADER",
    "PROOT_TMP_DIR",
    "PROOT_NO_SECCOMP",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "BASH_ENV",
    "ENV",
];

/// Whether [name] may be given to a command as a variable (the app's rule).
pub fn valid_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    first_ok
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !RESERVED.contains(&name.to_ascii_uppercase().as_str())
}

/// How much room a folder takes, counted the way the disk does: every file and folder takes whole 4 KiB
/// blocks. Symbolic links are counted as links and never followed. The walk stops as soon as the size is
/// over [stop_after].
pub fn size_of(root: &Path, stop_after: u64) -> u64 {
    const BLOCK: u64 = 4096;
    if std::fs::symlink_metadata(root).is_err() {
        return 0;
    }
    let mut total = 0u64;
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        total += BLOCK;
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(meta) = entry.path().symlink_metadata() else { continue };
            if meta.file_type().is_symlink() {
                total += BLOCK;
            } else if meta.is_dir() {
                pending.push(entry.path());
            } else {
                let len = meta.len();
                total += if len == 0 { BLOCK } else { len.div_ceil(BLOCK) * BLOCK };
            }
            if total > stop_after {
                return total;
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> ProotEnv {
        ProotEnv::from_paths(Path::new("/data/app/x/lib/arm64"), Path::new("/data/user/0/ai.arce.app/files/workspace/home")).unwrap()
    }

    #[test]
    fn the_layout_follows_from_home_and_the_program() {
        let e = env();
        assert_eq!(e.files_dir, Path::new("/data/user/0/ai.arce.app/files"));
        assert_eq!(e.cache_dir, Path::new("/data/user/0/ai.arce.app/cache"));
        assert_eq!(e.proot(), Path::new("/data/app/x/lib/arm64/libproot.so"));
        assert_eq!(e.rootfs(), Path::new("/data/user/0/ai.arce.app/files/linux/rootfs"));
        assert_eq!(e.tmp(), Path::new("/data/user/0/ai.arce.app/cache/proot-tmp"));
        // a HOME that is not the workspace's is not the app's layout
        assert!(ProotEnv::from_paths(Path::new("/x"), Path::new("/home/me")).is_none());
    }

    // paths here are Android's, joined with '/' as on the device
    #[cfg(unix)]
    #[test]
    fn a_command_line_is_the_apps() {
        let e = env();
        let vars = vec![("AINUM_SECRET_TOK".to_string(), "v".to_string())];
        let line = e.command("echo hi", "/workspace/p", &vars);
        let want: Vec<String> = [
            "/data/app/x/lib/arm64/libproot.so",
            "--kill-on-exit",
            "--link2symlink",
            "-0",
            "-r",
            "/data/user/0/ai.arce.app/files/linux/rootfs",
            "-b",
            "/dev",
            "-b",
            "/proc",
            "-b",
            "/data/user/0/ai.arce.app/files/workspace:/workspace",
            "-w",
            "/workspace/p",
            "/usr/bin/env",
            "-i",
            "HOME=/workspace/home",
            "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            "LANG=C.UTF-8",
            "TERM=dumb",
            "TMPDIR=/tmp",
            "SHELL=/bin/bash",
            "AINUM_SECRET_TOK=v",
            "/bin/bash",
            "-c",
            "echo hi",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(line, want);
    }

    #[test]
    fn the_inner_command_line_is_bound_when_the_app_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("libainum.so"), b"").unwrap();
        let home = dir.path().join("files/workspace/home");
        let e = ProotEnv::from_paths(&lib, &home).unwrap();
        let line = e.session_command("python3", "/workspace", &[], 100, 30);
        let cli = lib.join("libainum.so").display().to_string();
        let at = line.iter().position(|a| *a == format!("{cli}:/usr/local/bin/ainum")).unwrap();
        assert_eq!(line[at - 1], "-b");
        assert!(line.contains(&format!("{cli}:/usr/local/bin/arce")));
        assert!(line.contains(&"AINUM_BUNDLED=android".to_string()));
        assert!(line.contains(&"TERM=xterm-256color".to_string()));
        let tail = &line[line.len() - 5..];
        assert_eq!(
            tail,
            ["/bin/bash", "-c", "exec script -qefc \"$1\" /dev/null", "arce-session", "stty cols 100 rows 30 2>/dev/null; python3"]
        );
    }

    #[test]
    fn proot_variables_and_the_installed_check() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("lib");
        let e = ProotEnv::from_paths(&lib, &dir.path().join("files/workspace/home")).unwrap();
        assert!(e.problem().unwrap().contains("no proot"));
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(e.proot(), b"").unwrap();
        std::fs::write(e.loader(), b"").unwrap();
        assert!(e.problem().unwrap().contains("not installed"));
        std::fs::create_dir_all(e.rootfs().join("bin")).unwrap();
        std::fs::write(e.marker(), b"{}").unwrap();
        assert!(e.problem().is_none());
        let vars = e.proot_vars(&ProotSettings { workspace_limit_bytes: 0, no_seccomp: true });
        assert_eq!(vars[0], ("PROOT_LOADER".into(), e.loader().display().to_string()));
        assert_eq!(vars[2], ("PROOT_NO_SECCOMP".into(), "1".into()));
        assert_eq!(e.proot_vars(&ProotSettings::default()).len(), 2);
    }

    #[test]
    fn folders_map_into_the_environment() {
        let e = env();
        assert_eq!(e.inner_cwd(""), "/workspace");
        assert_eq!(e.inner_cwd("/data/user/0/ai.arce.app/files/workspace"), "/workspace");
        assert_eq!(e.inner_cwd("/data/user/0/ai.arce.app/files/workspace/proj/a"), "/workspace/proj/a");
        assert_eq!(e.inner_cwd("/workspace/x"), "/workspace/x");
        assert_eq!(e.inner_cwd("relative"), "/workspace");
    }

    #[test]
    fn variable_names_follow_the_apps_rule() {
        assert!(valid_var_name("AINUM_SECRET_TOK"));
        assert!(valid_var_name("_x1"));
        assert!(!valid_var_name("1x"));
        assert!(!valid_var_name("PATH"));
        assert!(!valid_var_name("ld_preload"));
        assert!(!valid_var_name("A-B"));
        assert!(!valid_var_name(&"A".repeat(65)));
    }

    #[test]
    fn sizes_count_blocks_and_stop_early() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), vec![0u8; 5000]).unwrap();
        std::fs::write(dir.path().join("b"), b"").unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        // the folder, a (2 blocks), b (1), d (1)
        assert_eq!(size_of(dir.path(), u64::MAX), 4096 * 5);
        assert!(size_of(dir.path(), 4096) > 4096);
        assert_eq!(size_of(&dir.path().join("none"), u64::MAX), 0);
    }
}
