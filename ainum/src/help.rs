//! `ainum --help`: arce's own help, then the launcher's commands and a short "Add to PATH" section
//! for this install.
//!
//! arce's parser prints its help and ends the process, so the help is produced by a second run of
//! this same program with [`AS_ARCE`] set (which makes it plain `arce` for that one run), and the
//! section is printed after it. If that run cannot be started, arce's help is printed directly.

use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::process::{Command, Stdio};

/// Set to `1` for one run of this program: it then behaves as plain `arce` (no launcher commands).
pub const AS_ARCE: &str = "AINUM_AS_ARCE";

/// Whether the process was started with [`AS_ARCE`].
pub fn as_arce() -> bool {
    std::env::var_os(AS_ARCE).is_some_and(|v| v == "1")
}

/// Colours on when the help goes to a terminal and nobody asked for none (`NO_COLOR`).
fn want_color() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

/// The section, with the heading in bold and underlined like the help's own headings.
pub fn section(text: &str, color: bool) -> String {
    match text.split_once('\n') {
        Some((head, rest)) if color => format!("\x1b[1m\x1b[4m{head}\x1b[0m\n{rest}"),
        _ => text.to_string(),
    }
}

/// The commands this launcher handles itself (they are not in arce's own list).
pub const LAUNCHER_COMMANDS: &str = "Launcher commands:
  gui     Start the installed GUI app (`gui update` updates only the app)
  cli     `cli update` updates only this program
  web     Serve the browser version of the app on this computer
  update  Update this program and the GUI app to the latest release (--check only checks)
  path    Show this program's folder and whether it is on PATH (--add adds it)
  relay   Run the collaboration relay
Each of them takes --help.
";

const CLI_USAGE: &str = "Usage: ainum cli update [--check] [--version X.Y.Z] [--force]

  Updates only this program (the command line). `ainum update` updates it and the GUI app together.";

/// `ainum cli ...` other than `cli update`: its usage, or an error for anything unknown.
pub fn cli(args: &[OsString]) -> i32 {
    match args {
        [a] if a == "--help" || a == "-h" => {
            println!("{CLI_USAGE}");
            0
        }
        [] => {
            eprintln!("ainum cli needs a subcommand\n{CLI_USAGE}");
            2
        }
        [a, ..] => {
            eprintln!("unknown argument: {}\n{CLI_USAGE}", a.to_string_lossy());
            2
        }
    }
}

/// Runs `ainum <arg>` as arce and prints its output followed by the section. Returns the exit code
/// or `None` when the second run could not be started.
pub fn run(arg: &OsString) -> Option<i32> {
    let exe = std::env::current_exe().ok()?;
    let mut cmd = Command::new(&exe);
    #[cfg(unix)]
    {
        // keep the name the user typed, so the usage line reads `ainum ...` as before
        use std::os::unix::process::CommandExt;
        if let Some(arg0) = std::env::args_os().next() {
            cmd.arg0(arg0);
        }
    }
    cmd.arg(arg).env(AS_ARCE, "1").stdin(Stdio::null()).stderr(Stdio::inherit());
    let color = want_color();
    if color {
        cmd.env("CLICOLOR_FORCE", "1");
    }
    let out = cmd.output().ok()?;
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(&out.stdout);
    let code = out.status.code().unwrap_or(1);
    if code == 0 {
        let _ = writeln!(stdout);
        let _ = stdout.write_all(section(LAUNCHER_COMMANDS, color).as_bytes());
        if let Ok(st) = crate::path::current_status() {
            let _ = writeln!(stdout);
            let _ = stdout.write_all(section(&crate::path::help_section(&st), color).as_bytes());
        }
    }
    let _ = stdout.flush();
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_commands_are_all_listed() {
        for c in ["gui", "cli", "web", "update", "path", "relay"] {
            assert!(LAUNCHER_COMMANDS.lines().any(|l| l.trim_start().starts_with(c)), "{c}");
        }
    }

    #[test]
    fn section_heading_is_styled_only_with_colour() {
        let text = "Add to PATH:\n  line\n";
        assert_eq!(section(text, false), text);
        let c = section(text, true);
        assert!(c.starts_with("\x1b[1m\x1b[4mAdd to PATH:\x1b[0m\n"));
        assert!(c.ends_with("  line\n"));
    }
}
