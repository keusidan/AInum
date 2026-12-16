//! `ainum doctor`: what is installed, where, and what the terminal can do.
//!
//! The report comes first; `arce doctor` (settings, keys, connections) runs right after it.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use crate::gui;

/// The colors a terminal can show, from what it says about itself.
pub fn color_level(no_color: bool, is_tty: bool, term: &str, colorterm: &str) -> &'static str {
    let colorterm = colorterm.to_ascii_lowercase();
    if no_color || !is_tty || term == "dumb" {
        "none"
    } else if colorterm.contains("truecolor") || colorterm.contains("24bit") {
        "truecolor"
    } else if term.contains("256color") {
        "256"
    } else if term.is_empty() {
        "none"
    } else {
        "16"
    }
}

/// Whether the locale names UTF-8 (Windows terminals are taken as UTF-8 capable).
pub fn utf8_locale(lc_all: &str, lc_ctype: &str, lang: &str) -> bool {
    let first = [lc_all, lc_ctype, lang].into_iter().find(|v| !v.is_empty()).unwrap_or("");
    let lower = first.to_ascii_lowercase();
    lower.contains("utf-8") || lower.contains("utf8")
}

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn found_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    find_in(&dirs, name, |p| p.is_file())
}

/// The first directory in `dirs` that holds a file called `name`.
pub fn find_in(dirs: &[PathBuf], name: &str, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    dirs.iter().filter(|d| !d.as_os_str().is_empty()).map(|d| d.join(name)).find(|p| is_file(p))
}

fn present(path: &Option<PathBuf>, none: &str) -> String {
    match path {
        Some(p) => format!("found  {}", p.display()),
        None => none.to_string(),
    }
}

fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

fn exists_mark(p: &Path) -> &'static str {
    if p.exists() { "(exists)" } else { "(not yet created)" }
}

/// The "On PATH" line(s) of the report: whether the folder holding this program is on PATH, and the
/// command that adds it when it is not.
pub fn path_lines(st: &crate::path::Status) -> Vec<String> {
    use crate::path::How;
    match (&st.how, &st.on_path) {
        (How::Android, _) => vec!["On PATH      yes (the app's Linux environment has `ainum` and `arce`)".into()],
        (_, Some(entry)) => vec![format!("On PATH      yes ({})", entry.display())],
        (How::Unknown, None) => vec![format!("On PATH      no; add {} to PATH in your shell's startup file", st.dir.display())],
        (_, None) => vec![
            format!("On PATH      no ({} is not on PATH)", st.dir.display()),
            format!("             add it: ainum path --add   or: {}", st.command()),
        ],
    }
}

pub fn print() {
    println!("AInum");
    println!("  ainum        {}", crate::VERSION);
    match crate::path::current_status() {
        Ok(st) => {
            println!("  Executable   {}", st.exe.display());
            for line in path_lines(&st) {
                println!("  {line}");
            }
        }
        Err(e) => println!("  Executable   unknown ({e})"),
    }
    println!("  OS / arch    {} {}", std::env::consts::OS, std::env::consts::ARCH);

    println!();
    println!("Components");
    println!("  arce         built in (`ainum` runs the same commands as `arce`)");
    let arce_name = if cfg!(windows) { "arce.exe" } else { "arce" };
    println!("  arce in PATH {}", present(&found_in_path(arce_name), "none (ainum alone is enough)"));
    println!("  GUI          {}", present(&gui::find_installed().map(|f| f.path), "none (`ainum gui` shows where to download it)"));
    println!("  relay        built in (run it with `ainum relay`; the side lending a key uses `ainum share owner ...`)");

    let paths = arce::settings::Paths::detect();
    println!();
    println!("Settings locations");
    if let Some(home) = arce::settings::env_value(arce::settings::HOME_ENV, arce::settings::LEGACY_HOME_ENV) {
        println!("  AINUM_HOME   {}", PathBuf::from(home).display());
    }
    println!("  Settings     {} {}", paths.settings_file().display(), exists_mark(&paths.settings_file()));
    println!("  Data         {} {}", paths.data_dir.display(), exists_mark(&paths.data_dir));
    println!("  Sessions     {}", paths.sessions_dir().display());

    println!();
    println!("Terminal");
    let is_tty = std::io::stdout().is_terminal();
    println!("  stdin / stdout is a terminal: {} / {}", yes_no(std::io::stdin().is_terminal()), yes_no(is_tty));
    let term = var("TERM");
    let colorterm = var("COLORTERM");
    println!("  TERM         {}", if term.is_empty() { "(not set)" } else { &term });
    println!("  Colors       {}", color_level(std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()), is_tty, &term, &colorterm));
    if let Ok((cols, rows)) = crossterm::terminal::size() {
        println!("  Size         {cols} x {rows}");
    }
    let utf8 = cfg!(windows) || utf8_locale(&var("LC_ALL"), &var("LC_CTYPE"), &var("LANG"));
    println!("  UTF-8        {}", yes_no(utf8));

    println!();
    println!(
        "Launcher commands: ainum gui | ainum update [--check] | ainum path [--add] | ainum doctor | ainum relay [args] | ainum web | ainum --version"
    );
    println!();
    println!("Settings, keys and connections");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_first_directory_with_the_file() {
        let dirs = vec![PathBuf::new(), PathBuf::from("/a"), PathBuf::from("/b"), PathBuf::from("/c")];
        let hit = find_in(&dirs, "arce", |p| p == Path::new("/b/arce") || p == Path::new("/c/arce"));
        assert_eq!(hit, Some(PathBuf::from("/b/arce")));
        assert_eq!(find_in(&dirs, "arce", |_| false), None);
    }

    #[test]
    fn finds_a_real_file_in_a_real_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("arce"), b"x").unwrap();
        let hit = find_in(&[dir.path().to_path_buf()], "arce", |p| p.is_file());
        assert_eq!(hit, Some(dir.path().join("arce")));
    }

    #[test]
    fn color_levels() {
        assert_eq!(color_level(false, true, "xterm-256color", "truecolor"), "truecolor");
        assert_eq!(color_level(false, true, "xterm-256color", ""), "256");
        assert_eq!(color_level(false, true, "xterm", ""), "16");
        assert_eq!(color_level(true, true, "xterm-256color", "truecolor"), "none");
        assert_eq!(color_level(false, false, "xterm-256color", "truecolor"), "none");
        assert_eq!(color_level(false, true, "dumb", ""), "none");
        assert_eq!(color_level(false, true, "", ""), "none");
        assert_eq!(color_level(false, true, "xterm", "24BIT"), "truecolor");
    }

    #[test]
    fn utf8_detection_follows_locale_precedence() {
        assert!(utf8_locale("", "", "ja_JP.UTF-8"));
        assert!(utf8_locale("en_US.utf8", "", "C"));
        assert!(!utf8_locale("C", "", "ja_JP.UTF-8")); // LC_ALL wins
        assert!(!utf8_locale("", "", ""));
    }

    #[test]
    fn path_line_says_where_and_how() {
        use crate::path::{Machine, status_for};
        let m = Machine {
            os: Some(crate::gui::Os::Linux),
            home: Some(PathBuf::from("/home/u")),
            shell: Some("/bin/bash".into()),
            path_dirs: vec![PathBuf::from("/usr/bin")],
            ..Machine::default()
        };
        let off = status_for(Path::new("/opt/AInum/bin/ainum"), &m, |_| None);
        let lines = path_lines(&off);
        assert!(lines[0].starts_with("On PATH      no"));
        assert!(lines[0].contains("/opt/AInum/bin"));
        assert!(lines[1].contains("ainum path --add"));
        assert!(lines[1].contains(r#"echo 'export PATH="/opt/AInum/bin:$PATH"' >> ~/.bashrc"#));
        let on = status_for(Path::new("/usr/bin/ainum"), &m, |_| None);
        assert_eq!(path_lines(&on), vec!["On PATH      yes (/usr/bin)".to_string()]);
    }
}
