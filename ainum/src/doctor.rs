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
        Some(p) => format!("あり  {}", p.display()),
        None => none.to_string(),
    }
}

fn yes_no(b: bool) -> &'static str {
    if b { "はい" } else { "いいえ" }
}

fn exists_mark(p: &Path) -> &'static str {
    if p.exists() { "（ある）" } else { "（まだない）" }
}

pub fn print() {
    println!("AInum");
    println!("  ainum        {}", crate::VERSION);
    match std::env::current_exe() {
        Ok(p) => println!("  実行ファイル {}", p.display()),
        Err(e) => println!("  実行ファイル 不明（{e}）"),
    }
    println!("  OS / arch    {} {}", std::env::consts::OS, std::env::consts::ARCH);

    println!();
    println!("できること");
    println!("  arce         内蔵（`ainum` は `arce` と同じコマンドを動かします）");
    let arce_name = if cfg!(windows) { "arce.exe" } else { "arce" };
    println!("  PATH の arce {}", present(&found_in_path(arce_name), "なし（ainum だけで足ります）"));
    println!("  GUI          {}", present(&gui::find_installed().map(|f| f.path), "なし（`ainum gui` がダウンロード先を案内します）"));
    println!("  relay        内蔵（`ainum relay` で動かします。鍵を貸す側は `ainum share owner ...`）");

    let paths = arce::settings::Paths::detect();
    println!();
    println!("設定の場所（arce と共通）");
    if let Some(home) = std::env::var_os("ARCE_HOME").filter(|v| !v.is_empty()) {
        println!("  ARCE_HOME    {}", PathBuf::from(home).display());
    }
    println!("  設定         {} {}", paths.settings_file().display(), exists_mark(&paths.settings_file()));
    println!("  データ       {} {}", paths.data_dir.display(), exists_mark(&paths.data_dir));
    println!("  セッション   {}", paths.sessions_dir().display());

    println!();
    println!("端末");
    let is_tty = std::io::stdout().is_terminal();
    println!("  標準入力 / 標準出力が端末: {} / {}", yes_no(std::io::stdin().is_terminal()), yes_no(is_tty));
    let term = var("TERM");
    let colorterm = var("COLORTERM");
    println!("  TERM         {}", if term.is_empty() { "（未設定）" } else { &term });
    println!("  色           {}", color_level(std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()), is_tty, &term, &colorterm));
    if let Ok((cols, rows)) = crossterm::terminal::size() {
        println!("  大きさ       {cols} x {rows}");
    }
    let utf8 = cfg!(windows) || utf8_locale(&var("LC_ALL"), &var("LC_CTYPE"), &var("LANG"));
    println!("  UTF-8        {}", yes_no(utf8));

    println!();
    println!("ランチャーのコマンド: ainum gui | ainum update [--check] | ainum doctor | ainum relay [引数] | ainum --version");
    println!();
    println!("arce doctor");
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
}
