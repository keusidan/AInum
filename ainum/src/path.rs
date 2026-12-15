//! `ainum path`: where this program is, whether its folder is on PATH, and how to add it.
//!
//! `ainum path` only reports. `ainum path --add` makes the change for the current user: on Unix it
//! appends one marked block to the shell's startup file in the home folder, on Windows it adds the
//! folder to the user's `Path` (HKCU\Environment). Nothing system-wide is touched, and running it
//! twice changes nothing the second time.
//!
//! The text building, the startup-file choice, the PATH comparison and the file append are pure (or
//! work on a given file) so the tests cover them without touching the real home folder.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::gui::Os;

/// The first line of the block `ainum path --add` appends to a startup file.
pub const MARKER: &str = "# added by ainum path --add";

// ---------------------------------------------------------------- shells and startup files

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
    /// sh, dash, ksh, an unknown shell or no `$SHELL`: `~/.profile`
    Posix,
}

impl Shell {
    /// From the value of `$SHELL` (`/bin/zsh`, `/usr/local/bin/fish`, ...).
    pub fn from_var(shell: Option<&str>) -> Shell {
        let Some(shell) = shell.map(str::trim).filter(|s| !s.is_empty()) else { return Shell::Posix };
        let name = shell.rsplit('/').next().unwrap_or(shell);
        match name {
            "zsh" => Shell::Zsh,
            "bash" => Shell::Bash,
            "fish" => Shell::Fish,
            _ => Shell::Posix,
        }
    }
}

/// The startup file the shell reads in a new terminal.
///
/// zsh: `$ZDOTDIR/.zshrc` (or `~/.zshrc`). bash: `~/.bashrc`, but `~/.bash_profile` on macOS, whose
/// terminals start login shells that do not read `~/.bashrc`. fish: `$XDG_CONFIG_HOME/fish/config.fish`
/// (or `~/.config/fish/config.fish`). Anything else: `~/.profile`.
pub fn rc_file(shell: Shell, os: Os, home: &Path, zdotdir: Option<&Path>, xdg_config: Option<&Path>) -> PathBuf {
    match shell {
        Shell::Zsh => zdotdir.filter(|d| d.is_absolute()).unwrap_or(home).join(".zshrc"),
        Shell::Bash if os == Os::Mac => home.join(".bash_profile"),
        Shell::Bash => home.join(".bashrc"),
        Shell::Fish => {
            xdg_config.filter(|d| d.is_absolute()).map(Path::to_path_buf).unwrap_or_else(|| home.join(".config")).join("fish/config.fish")
        }
        Shell::Posix => home.join(".profile"),
    }
}

// ---------------------------------------------------------------- quoting

fn is_plain_word(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-+,:@%=".contains(&b))
}

/// `s` as one word for a POSIX shell: as it is when it is plain, else in single quotes.
pub fn sh_word(s: &str) -> String {
    if is_plain_word(s) { s.to_string() } else { format!("'{}'", s.replace('\'', r"'\''")) }
}

/// `s` made safe inside double quotes of a POSIX shell.
pub fn sh_double_quoted_body(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `s` as one word for fish: as it is when it is plain, else in single quotes.
pub fn fish_word(s: &str) -> String {
    if is_plain_word(s) { s.to_string() } else { format!("'{}'", s.replace('\\', r"\\").replace('\'', r"\'")) }
}

/// `s` inside single quotes of PowerShell.
pub fn ps_single_quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// `/home/u/.zshrc` -> `~/.zshrc` (so the shell expands it), quoted where needed.
pub fn display_rc(rc: &Path, home: &Path) -> String {
    match rc.strip_prefix(home) {
        Ok(rest) if !rest.as_os_str().is_empty() => format!("~/{}", sh_word(&rest.to_string_lossy())),
        _ => sh_word(&rc.to_string_lossy()),
    }
}

// ---------------------------------------------------------------- the lines and commands

/// The line a startup file needs: `export PATH="<dir>:$PATH"` (fish: `fish_add_path <dir>`).
pub fn rc_line(shell: Shell, dir: &str) -> String {
    match shell {
        Shell::Fish => format!("fish_add_path {}", fish_word(dir)),
        _ => format!("export PATH=\"{}:$PATH\"", sh_double_quoted_body(dir)),
    }
}

/// The one command to type in this shell that adds `dir` for good.
pub fn unix_command(shell: Shell, dir: &str, rc_display: &str) -> String {
    match shell {
        // fish_add_path keeps the folder in a universal variable: one command is enough
        Shell::Fish => rc_line(shell, dir),
        _ => format!("echo {} >> {rc_display}", sh_word(&rc_line(shell, dir))),
    }
}

/// The PowerShell command that appends `dir` to the user's Path.
pub fn windows_command(dir: &str) -> String {
    format!(
        "[Environment]::SetEnvironmentVariable('Path', [Environment]::GetEnvironmentVariable('Path', 'User') + {}, 'User')",
        ps_single_quoted(&format!(";{dir}"))
    )
}

/// The PowerShell script `ainum path --add` runs on Windows. It reads the folder from the
/// `AINUM_PATH_DIR` environment variable (so no quoting is needed), keeps the user Path as
/// REG_EXPAND_SZ with its `%VARIABLES%` unexpanded, adds the folder only when it is missing, and
/// tells running programs that the environment changed. It prints `present` or `added`.
pub const WINDOWS_ADD_SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
$d = $env:AINUM_PATH_DIR
$k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
$v = [string]$k.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
$parts = @($v -split ';' | Where-Object { $_ -ne '' })
$want = $d.TrimEnd('\').ToLowerInvariant()
foreach ($p in $parts) {
  if ([Environment]::ExpandEnvironmentVariables($p).TrimEnd('\').ToLowerInvariant() -eq $want) { 'present'; exit 0 }
}
$k.SetValue('Path', (($parts + $d) -join ';'), [Microsoft.Win32.RegistryValueKind]::ExpandString)
$k.Close()
[Environment]::SetEnvironmentVariable('AINUM_PATH_REFRESH', '1', 'User')
[Environment]::SetEnvironmentVariable('AINUM_PATH_REFRESH', $null, 'User')
'added'
"#;

/// PowerShell's `-EncodedCommand` form: base64 of the UTF-16LE text.
pub fn powershell_encoded(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64(&bytes)
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ---------------------------------------------------------------- is it on PATH?

/// Two folder names that mean the same folder: trailing separators ignored, and on Windows also
/// case and `/` against `\`.
pub fn same_dir(a: &Path, b: &Path, windows: bool) -> bool {
    let norm = |p: &Path| {
        let mut s = p.to_string_lossy().into_owned();
        if windows {
            s = s.replace('/', "\\").to_lowercase();
        }
        while s.len() > 1 && (s.ends_with('/') || (windows && s.ends_with('\\') && !s.ends_with(":\\"))) {
            s.pop();
        }
        s
    };
    norm(a) == norm(b)
}

/// The PATH entry that is `dir` (as written, or after `canon` resolves its links), if any.
pub fn dir_on_path(dir: &Path, entries: &[PathBuf], windows: bool, canon: impl Fn(&Path) -> Option<PathBuf>) -> Option<PathBuf> {
    entries
        .iter()
        .filter(|e| !e.as_os_str().is_empty())
        .find(|e| same_dir(e, dir, windows) || canon(e).is_some_and(|c| same_dir(&c, dir, windows)))
        .cloned()
}

/// The PATH entry holding a file called `name` that is this very program (through a link, for
/// example `/usr/local/bin/ainum` pointing at the real file), if any.
pub fn exe_on_path(exe: &Path, name: &str, entries: &[PathBuf], canon: impl Fn(&Path) -> Option<PathBuf>) -> Option<PathBuf> {
    let me = canon(exe)?;
    entries.iter().filter(|e| !e.as_os_str().is_empty()).find(|e| canon(&e.join(name)).is_some_and(|c| c == me)).cloned()
}

// ---------------------------------------------------------------- appending to a startup file

#[derive(Debug, PartialEq, Eq)]
pub enum Appended {
    /// the block was added
    Added,
    /// the file already names the folder; nothing was written
    AlreadyThere,
}

/// Whether a non-comment line of `text` names `dir` as a whole folder (not `<dir>2`).
pub fn mentions_dir(text: &str, dir: &str) -> bool {
    if dir.is_empty() {
        return false;
    }
    let forms = [dir.to_string(), sh_double_quoted_body(dir), fish_word(dir)];
    text.lines().filter(|l| !l.trim_start().starts_with('#')).any(|line| {
        forms.iter().any(|needle| {
            line.match_indices(needle.as_str()).any(|(at, _)| {
                let before = line[..at].chars().next_back();
                let after = line[at + needle.len()..].chars().next();
                let edge = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || matches!(c, ':' | '"' | '\'' | '='));
                edge(before) && (edge(after) || after == Some('/'))
            })
        })
    })
}

/// The block appended to a startup file.
pub fn block(line: &str) -> String {
    format!("{MARKER}\n{line}\n")
}

/// Appends the block for `dir` to `rc` unless the file already names `dir`. Creates the file (and
/// its folder, for fish) when it is missing. Never rewrites what is there.
pub fn append_block(rc: &Path, dir: &str, line: &str) -> std::io::Result<Appended> {
    let existing = match std::fs::read(rc) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    if mentions_dir(&existing, dir) {
        return Ok(Appended::AlreadyThere);
    }
    if let Some(parent) = rc.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut text = String::new();
    if !existing.is_empty() {
        if !existing.ends_with('\n') {
            text.push('\n');
        }
        text.push('\n');
    }
    text.push_str(&block(line));
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(rc)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    Ok(Appended::Added)
}

// ---------------------------------------------------------------- this install

/// How the folder gets onto PATH on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum How {
    Unix {
        shell: Shell,
        rc: PathBuf,
        rc_display: String,
        line: String,
        command: String,
    },
    Windows {
        command: String,
    },
    /// the program that ships in the Android app: the app's Linux environment already has it
    Android,
    /// no home folder to write to
    Unknown,
}

#[derive(Debug, Clone)]
pub struct Status {
    /// this program, links resolved
    pub exe: PathBuf,
    /// the folder that holds it
    pub dir: PathBuf,
    /// the PATH entry through which it is found, when it is
    pub on_path: Option<PathBuf>,
    pub how: How,
}

impl Status {
    /// ` (through <entry>)` when the program is found through another PATH entry (a link), else "".
    pub fn through(&self) -> String {
        match &self.on_path {
            Some(entry) if !same_dir(entry, &self.dir, cfg!(windows)) => format!(" (through {})", entry.display()),
            _ => String::new(),
        }
    }

    /// The command for this install, as one line ("" on Android).
    pub fn command(&self) -> &str {
        match &self.how {
            How::Unix { command, .. } | How::Windows { command } => command,
            How::Android | How::Unknown => "",
        }
    }
}

/// What the computation needs from the machine (so the tests can give it any machine).
#[derive(Debug, Clone, Default)]
pub struct Machine {
    pub os: Option<Os>,
    pub home: Option<PathBuf>,
    pub shell: Option<String>,
    pub zdotdir: Option<PathBuf>,
    pub xdg_config: Option<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
    /// this program runs in the Android app's Linux environment
    pub android: bool,
}

impl Machine {
    pub fn from_process() -> Machine {
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        Machine {
            os: Some(Os::current()),
            home: var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from),
            shell: var("SHELL").map(|s| s.to_string_lossy().into_owned()),
            zdotdir: var("ZDOTDIR").map(PathBuf::from),
            xdg_config: var("XDG_CONFIG_HOME").map(PathBuf::from),
            path_dirs: var("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default(),
            android: false,
        }
    }
}

/// The file name of the program inside the Android app.
pub const ANDROID_LIB_NAME: &str = "libainum.so";

pub fn status_for(exe: &Path, m: &Machine, canon: impl Fn(&Path) -> Option<PathBuf>) -> Status {
    let os = m.os.unwrap_or(Os::Other);
    let windows = os == Os::Windows;
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let dir_text = dir.to_string_lossy().into_owned();
    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let android = m.android || name == ANDROID_LIB_NAME;
    let on_path = dir_on_path(&dir, &m.path_dirs, windows, &canon).or_else(|| {
        // reached through a link on PATH, under its own name, `ainum` or `arce`
        let names = [name.clone(), if windows { "ainum.exe".into() } else { "ainum".into() }];
        names.iter().find_map(|n| exe_on_path(exe, n, &m.path_dirs, &canon))
    });
    let how = if android {
        How::Android
    } else if windows {
        How::Windows { command: windows_command(&dir_text) }
    } else if let Some(home) = &m.home {
        let shell = Shell::from_var(m.shell.as_deref());
        let rc = rc_file(shell, os, home, m.zdotdir.as_deref(), m.xdg_config.as_deref());
        let rc_display = display_rc(&rc, home);
        How::Unix { shell, line: rc_line(shell, &dir_text), command: unix_command(shell, &dir_text, &rc_display), rc, rc_display }
    } else {
        How::Unknown
    };
    Status { exe: exe.to_path_buf(), dir, on_path, how }
}

/// This program's own path with links resolved.
pub fn current_exe() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(dunce_canonical(&exe).unwrap_or(exe))
}

/// `canonicalize`, without Windows' `\\?\` prefix (which PATH entries never have).
fn dunce_canonical(p: &Path) -> Option<PathBuf> {
    let c = std::fs::canonicalize(p).ok()?;
    #[cfg(windows)]
    {
        let s = c.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            if !rest.starts_with("UNC\\") {
                return Some(PathBuf::from(rest));
            }
        }
    }
    Some(c)
}

pub fn current_status() -> std::io::Result<Status> {
    let exe = current_exe()?;
    let mut m = Machine::from_process();
    m.android = crate::gui::android_linux_env(&exe);
    Ok(status_for(&exe, &m, dunce_canonical))
}

/// The "Add to PATH" section at the end of `ainum --help`.
pub fn help_section(st: &Status) -> String {
    let dir = st.dir.display();
    let mut s = String::from("Add to PATH:\n");
    match (&st.how, &st.on_path) {
        (How::Android, _) => {
            s.push_str("  In the app's Linux environment this program is already on PATH as `ainum` and `arce`.\n");
            return s;
        }
        (_, Some(_)) => s.push_str(&format!("  This program is in {dir}, already on PATH{}.\n", st.through())),
        (_, None) => s.push_str(&format!("  This program is in {dir}, which is not on PATH yet.\n")),
    }
    match &st.how {
        How::Unknown => s.push_str("  Add that folder to PATH in your shell's startup file.\n"),
        _ => {
            s.push_str("  Run `ainum path --add`, or add it yourself:\n");
            s.push_str(&format!("    {}\n", st.command()));
            s.push_str("  Then open a new terminal.\n");
        }
    }
    s
}

// ---------------------------------------------------------------- the command

const USAGE: &str = "Usage: ainum path [--add]

  Shows the folder that holds this program, whether it is on PATH, and the command that adds it.
  --add   Add the folder to PATH for this user (shell startup file / user Path on Windows)";

pub fn run(args: &[OsString]) -> i32 {
    let mut add = false;
    for a in args {
        match a.to_str() {
            Some("--add") => add = true,
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return 0;
            }
            _ => {
                eprintln!("unknown argument: {}\n{USAGE}", a.to_string_lossy());
                return 2;
            }
        }
    }
    let st = match current_status() {
        Ok(st) => st,
        Err(e) => {
            eprintln!("✕ cannot find this program's own path: {e}");
            return 1;
        }
    };
    if add { add_to_path(&st) } else { report(&st) }
}

fn report(st: &Status) -> i32 {
    println!("Folder   {}", st.dir.display());
    if st.how == How::Android {
        println!("On PATH  yes: the app's Linux environment has this program as `ainum` and `arce`");
        return 0;
    }
    match &st.on_path {
        Some(_) => println!("On PATH  yes{}", st.through()),
        None => println!("On PATH  no"),
    }
    match &st.how {
        How::Unknown => println!("Add it   no home folder is set; add the folder to PATH in your shell's startup file"),
        _ if st.on_path.is_some() => println!("Command  {}  (not needed here)", st.command()),
        _ => {
            println!("Add it   ainum path --add");
            println!("   or    {}", st.command());
            println!("Then open a new terminal.");
        }
    }
    0
}

fn add_to_path(st: &Status) -> i32 {
    if st.how == How::Android {
        println!("Nothing to do: the app's Linux environment already has this program on PATH as `ainum` and `arce`.");
        return 0;
    }
    if st.on_path.is_some() {
        println!("{} is already on PATH{}; nothing changed.", st.dir.display(), st.through());
        return 0;
    }
    let dir = st.dir.to_string_lossy().into_owned();
    match &st.how {
        How::Unix { rc, rc_display, line, .. } => match append_block(rc, &dir, line) {
            Ok(Appended::Added) => {
                println!("Added to {}:", rc.display());
                for l in block(line).lines() {
                    println!("  {l}");
                }
                println!("Open a new terminal (or run `. {rc_display}`) to use `ainum` from anywhere.");
                0
            }
            Ok(Appended::AlreadyThere) => {
                println!("{} already adds {dir} to PATH; nothing changed. Open a new terminal to use it.", rc.display());
                0
            }
            Err(e) => {
                eprintln!("✕ cannot write {}: {e}", rc.display());
                eprintln!("  Add this line to it yourself: {line}");
                1
            }
        },
        How::Windows { command } => add_windows(&dir, command),
        How::Unknown => {
            eprintln!("✕ no home folder is set (HOME); add {dir} to PATH in your shell's startup file.");
            1
        }
        How::Android => 0,
    }
}

fn add_windows(dir: &str, command: &str) -> i32 {
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand"])
        .arg(powershell_encoded(WINDOWS_ADD_SCRIPT))
        .env("AINUM_PATH_DIR", dir)
        .stdin(std::process::Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => match String::from_utf8_lossy(&o.stdout).trim() {
            "present" => {
                println!("Your user Path already has {dir}; nothing changed. Open a new terminal to use it.");
                0
            }
            "added" => {
                println!("Added {dir} to your user Path (HKCU\\Environment).");
                println!("Open a new terminal to use `ainum` from anywhere.");
                0
            }
            other => {
                eprintln!("✕ PowerShell answered something unexpected: {other}");
                1
            }
        },
        Ok(o) => {
            eprintln!("✕ PowerShell could not change the user Path: {}", String::from_utf8_lossy(&o.stderr).trim());
            eprintln!("  Run this in PowerShell instead: {command}");
            1
        }
        Err(e) => {
            eprintln!("✕ cannot start PowerShell: {e}");
            eprintln!("  Run this in PowerShell instead: {command}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn shell_comes_from_the_last_part_of_shell() {
        assert_eq!(Shell::from_var(Some("/bin/zsh")), Shell::Zsh);
        assert_eq!(Shell::from_var(Some("/usr/local/bin/bash")), Shell::Bash);
        assert_eq!(Shell::from_var(Some("/opt/homebrew/bin/fish")), Shell::Fish);
        assert_eq!(Shell::from_var(Some("bash")), Shell::Bash);
        assert_eq!(Shell::from_var(Some("/bin/sh")), Shell::Posix);
        assert_eq!(Shell::from_var(Some("/bin/dash")), Shell::Posix);
        assert_eq!(Shell::from_var(Some("")), Shell::Posix);
        assert_eq!(Shell::from_var(None), Shell::Posix);
    }

    // Unix paths: startup files and links exist only on Unix-like systems
    #[cfg(unix)]
    #[test]
    fn rc_file_per_shell() {
        let home = p("/home/u");
        assert_eq!(rc_file(Shell::Zsh, Os::Linux, &home, None, None), p("/home/u/.zshrc"));
        assert_eq!(rc_file(Shell::Zsh, Os::Mac, &home, Some(&p("/home/u/.zsh")), None), p("/home/u/.zsh/.zshrc"));
        assert_eq!(rc_file(Shell::Zsh, Os::Mac, &home, Some(&p("relative")), None), p("/home/u/.zshrc"));
        assert_eq!(rc_file(Shell::Bash, Os::Linux, &home, None, None), p("/home/u/.bashrc"));
        assert_eq!(rc_file(Shell::Bash, Os::Mac, &home, None, None), p("/home/u/.bash_profile"));
        assert_eq!(rc_file(Shell::Fish, Os::Linux, &home, None, None), p("/home/u/.config/fish/config.fish"));
        assert_eq!(rc_file(Shell::Fish, Os::Linux, &home, None, Some(&p("/x/cfg"))), p("/x/cfg/fish/config.fish"));
        assert_eq!(rc_file(Shell::Posix, Os::Linux, &home, None, None), p("/home/u/.profile"));
    }

    #[test]
    fn command_text_per_shell() {
        let dir = "/opt/AInum/bin";
        assert_eq!(unix_command(Shell::Zsh, dir, "~/.zshrc"), r#"echo 'export PATH="/opt/AInum/bin:$PATH"' >> ~/.zshrc"#);
        assert_eq!(unix_command(Shell::Bash, dir, "~/.bashrc"), r#"echo 'export PATH="/opt/AInum/bin:$PATH"' >> ~/.bashrc"#);
        assert_eq!(unix_command(Shell::Posix, dir, "~/.profile"), r#"echo 'export PATH="/opt/AInum/bin:$PATH"' >> ~/.profile"#);
        assert_eq!(unix_command(Shell::Fish, dir, "~/.config/fish/config.fish"), "fish_add_path /opt/AInum/bin");
        assert_eq!(
            windows_command(r"C:\Users\u\AInum\bin"),
            r"[Environment]::SetEnvironmentVariable('Path', [Environment]::GetEnvironmentVariable('Path', 'User') + ';C:\Users\u\AInum\bin', 'User')"
        );
    }

    #[test]
    fn awkward_folder_names_are_quoted() {
        // spaces, quotes and $ survive both quoting layers
        let dir = r#"/home/u/My Apps/it's $x"#;
        assert_eq!(rc_line(Shell::Bash, dir), r#"export PATH="/home/u/My Apps/it's \$x:$PATH""#);
        assert_eq!(unix_command(Shell::Bash, dir, "~/.bashrc"), r#"echo 'export PATH="/home/u/My Apps/it'\''s \$x:$PATH"' >> ~/.bashrc"#);
        assert_eq!(rc_line(Shell::Fish, "/a b/it's"), r"fish_add_path '/a b/it\'s'");
        assert!(windows_command(r"C:\O'Neil\bin").contains(r"';C:\O''Neil\bin'"));
        assert_eq!(display_rc(&p("/home/u/.zshrc"), &p("/home/u")), "~/.zshrc");
        assert_eq!(display_rc(&p("/home/u/my zsh/.zshrc"), &p("/home/u")), "~/'my zsh/.zshrc'");
        assert_eq!(display_rc(&p("/etc/zdot/.zshrc"), &p("/home/u")), "/etc/zdot/.zshrc");
    }

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        // PowerShell's own example: "dir" as UTF-16LE
        assert_eq!(powershell_encoded("dir"), "ZABpAHIA");
        assert!(WINDOWS_ADD_SCRIPT.contains("$env:AINUM_PATH_DIR"));
        assert!(WINDOWS_ADD_SCRIPT.contains("CurrentUser"));
        assert!(!WINDOWS_ADD_SCRIPT.contains("LocalMachine"));
    }

    #[test]
    fn folder_on_path_detection() {
        let none = |_: &Path| None;
        let entries = vec![p(""), p("/usr/bin"), p("/opt/AInum/bin/")];
        assert_eq!(dir_on_path(&p("/opt/AInum/bin"), &entries, false, none), Some(p("/opt/AInum/bin/")));
        assert_eq!(dir_on_path(&p("/opt/AInum/bin2"), &entries, false, none), None);
        assert_eq!(dir_on_path(&p("/opt/AInum"), &entries, false, none), None);
        // a PATH entry that is a link to the folder
        let canon = |q: &Path| (q == Path::new("/usr/bin")).then(|| p("/opt/AInum/bin2"));
        assert_eq!(dir_on_path(&p("/opt/AInum/bin2"), &entries, false, canon), Some(p("/usr/bin")));
        // Windows: case, slashes and a trailing backslash do not matter
        let win = vec![p(r"C:\Users\U\AInum\Bin\")];
        assert!(dir_on_path(&p("c:/users/u/ainum/bin"), &win, true, none).is_some());
        assert!(dir_on_path(&p("c:/users/u/ainum/bin"), &win, false, none).is_none());
        assert!(same_dir(&p(r"C:\"), &p("c:/"), true));
        assert!(same_dir(&p("/"), &p("/"), false));
    }

    // Unix paths: startup files and links exist only on Unix-like systems
    #[cfg(unix)]
    #[test]
    fn program_reached_through_a_link_on_path() {
        // /usr/local/bin/ainum -> /data/app/lib/libainum.so
        let exe = p("/data/app/lib/libainum.so");
        let canon = |q: &Path| match q.to_str()? {
            "/usr/local/bin/ainum" | "/data/app/lib/libainum.so" => Some(p("/data/app/lib/libainum.so")),
            _ => None,
        };
        let entries = vec![p("/usr/bin"), p("/usr/local/bin")];
        assert_eq!(exe_on_path(&exe, "ainum", &entries, canon), Some(p("/usr/local/bin")));
        assert_eq!(exe_on_path(&exe, "arce", &entries, canon), None);
    }

    fn machine(shell: &str, path: &[&str]) -> Machine {
        Machine {
            os: Some(Os::Linux),
            home: Some(p("/home/u")),
            shell: Some(shell.into()),
            zdotdir: None,
            xdg_config: None,
            path_dirs: path.iter().map(PathBuf::from).collect(),
            android: false,
        }
    }

    #[test]
    fn status_of_a_bundled_program() {
        let st = status_for(&p("/opt/AInum/bin/ainum"), &machine("/bin/zsh", &["/usr/bin"]), |_| None);
        assert_eq!(st.dir, p("/opt/AInum/bin"));
        assert_eq!(st.on_path, None);
        assert_eq!(st.command(), r#"echo 'export PATH="/opt/AInum/bin:$PATH"' >> ~/.zshrc"#);
        let help = help_section(&st);
        assert!(help.starts_with("Add to PATH:"));
        assert!(help.contains("/opt/AInum/bin, which is not on PATH yet"));
        assert!(help.contains("ainum path --add"));
        assert!(help.contains(st.command()));

        let st = status_for(&p("/usr/local/bin/ainum"), &machine("/bin/bash", &["/usr/local/bin", "/usr/bin"]), |_| None);
        assert_eq!(st.on_path, Some(p("/usr/local/bin")));
        assert!(help_section(&st).contains("/usr/local/bin, already on PATH.\n"));
        assert_eq!(st.through(), "");
        let link =
            |q: &Path| (q == Path::new("/usr/bin/ainum") || q == Path::new("/opt/AInum/bin/ainum")).then(|| p("/opt/AInum/bin/ainum"));
        let st = status_for(&p("/opt/AInum/bin/ainum"), &machine("/bin/bash", &["/usr/bin"]), link);
        assert_eq!(st.through(), " (through /usr/bin)");
        assert!(help_section(&st).contains("already on PATH (through /usr/bin)."));

        let mut win = machine("", &[r"C:\Windows"]);
        win.os = Some(Os::Windows);
        let st = status_for(&p(r"C:\Apps\AInum\bin\ainum.exe"), &win, |_| None);
        assert!(st.command().starts_with("[Environment]::SetEnvironmentVariable('Path'"));

        let st = status_for(&p("/data/app/x/lib/arm64/libainum.so"), &machine("/bin/sh", &[]), |_| None);
        assert_eq!(st.how, How::Android);
        assert!(help_section(&st).contains("already on PATH as `ainum`"));

        let mut proot = machine("/bin/bash", &["/usr/local/bin", "/usr/bin"]);
        proot.android = true;
        let st = status_for(&p("/usr/local/bin/ainum"), &proot, |_| None);
        assert_eq!(st.how, How::Android);
        assert_eq!(st.on_path, Some(p("/usr/local/bin")));

        let mut homeless = machine("/bin/sh", &[]);
        homeless.home = None;
        assert_eq!(status_for(&p("/x/bin/ainum"), &homeless, |_| None).how, How::Unknown);
    }

    #[test]
    fn mentions_dir_matches_whole_folders_outside_comments() {
        let dir = "/opt/AInum/bin";
        assert!(mentions_dir(r#"export PATH="/opt/AInum/bin:$PATH""#, dir));
        assert!(mentions_dir("PATH=$PATH:/opt/AInum/bin", dir));
        assert!(mentions_dir("fish_add_path /opt/AInum/bin", dir));
        assert!(mentions_dir("export PATH=/opt/AInum/bin/:$PATH", dir));
        assert!(!mentions_dir(r#"export PATH="/opt/AInum/bin2:$PATH""#, dir));
        assert!(!mentions_dir(r#"export PATH="/x/opt/AInum/bin:$PATH""#, dir));
        assert!(!mentions_dir("# export PATH=/opt/AInum/bin:$PATH", dir));
        assert!(!mentions_dir("", dir));
        assert!(!mentions_dir("anything", ""));
        assert!(mentions_dir(r#"export PATH="/a/\$b:$PATH""#, "/a/$b"));
    }

    #[test]
    fn append_is_idempotent_and_keeps_what_was_there() {
        let tmp = tempfile::tempdir().unwrap();
        let rc = tmp.path().join(".zshrc");
        std::fs::write(&rc, "alias ll='ls -l'").unwrap(); // no newline at the end
        let dir = "/opt/AInum/bin";
        let line = rc_line(Shell::Zsh, dir);
        assert_eq!(append_block(&rc, dir, &line).unwrap(), Appended::Added);
        let once = std::fs::read_to_string(&rc).unwrap();
        assert_eq!(once, format!("alias ll='ls -l'\n\n{MARKER}\nexport PATH=\"/opt/AInum/bin:$PATH\"\n"));
        assert_eq!(append_block(&rc, dir, &line).unwrap(), Appended::AlreadyThere);
        assert_eq!(std::fs::read_to_string(&rc).unwrap(), once, "a second run must not change the file");
        // another folder is still added
        assert_eq!(append_block(&rc, "/opt/AInum/bin2", &rc_line(Shell::Zsh, "/opt/AInum/bin2")).unwrap(), Appended::Added);
        assert_eq!(std::fs::read_to_string(&rc).unwrap().matches(MARKER).count(), 2);
    }

    #[test]
    fn append_creates_a_missing_file_and_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let rc = tmp.path().join(".config/fish/config.fish");
        let line = rc_line(Shell::Fish, "/opt/AInum/bin");
        assert_eq!(append_block(&rc, "/opt/AInum/bin", &line).unwrap(), Appended::Added);
        assert_eq!(std::fs::read_to_string(&rc).unwrap(), format!("{MARKER}\nfish_add_path /opt/AInum/bin\n"));
        assert_eq!(append_block(&rc, "/opt/AInum/bin", &line).unwrap(), Appended::AlreadyThere);
    }
}
