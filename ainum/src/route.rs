//! Decides, from the command line alone, whether a launcher subcommand handles it or `arce` does.

use std::ffi::OsString;
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// `ainum --version` (nothing else on the line)
    Version,
    /// `ainum gui [args]`
    Gui(Vec<OsString>),
    /// `ainum gui update [args]`: the GUI app only
    GuiUpdate(Vec<OsString>),
    /// `ainum cli update [args]`: the command line only
    CliUpdate(Vec<OsString>),
    /// `ainum cli [args]` without `update`: its usage, or an error
    Cli(Vec<OsString>),
    /// `ainum update [args]`: the command line and the GUI app
    Update(Vec<OsString>),
    /// `ainum web [args]`
    Web(Vec<OsString>),
    /// `ainum relay [args]`
    Relay(Vec<OsString>),
    /// `ainum doctor [args]`: the launcher's report first, then `arce doctor`
    Doctor,
    /// `ainum path [args]`
    Path(Vec<OsString>),
    /// `ainum --help`, `ainum -h` or `ainum help` (nothing else on the line): arce's help, then the
    /// "Add to PATH" section for this install. Holds the argument as it was given.
    Help(OsString),
    /// anything else: `arce::cli::main_entry()`
    Delegate,
}

/// `args[0]` is the program name as it was started.
///
/// Only the first argument is looked at, so `ainum -p "gui"` and `ainum -- update` still reach `arce`
/// as they are. Under the name `arce` (a copy of this binary) every command is `arce`'s.
pub fn route(args: &[OsString]) -> Route {
    let Some(program) = args.first() else { return Route::Delegate };
    if program_stem(program) == "arce" {
        return Route::Delegate;
    }
    let Some(first) = args.get(1).and_then(|a| a.to_str()) else { return Route::Delegate };
    let rest = || args[2..].to_vec();
    let after_update = || args[3..].to_vec();
    let second_is_update = args.get(2).is_some_and(|a| a == "update");
    match first {
        "--version" | "-V" if args.len() == 2 => Route::Version,
        "gui" if second_is_update => Route::GuiUpdate(after_update()),
        "gui" => Route::Gui(rest()),
        "cli" if second_is_update => Route::CliUpdate(after_update()),
        "cli" => Route::Cli(rest()),
        "update" => Route::Update(rest()),
        "relay" => Route::Relay(rest()),
        "web" => Route::Web(rest()),
        "doctor" => Route::Doctor,
        "path" => Route::Path(rest()),
        "--help" | "-h" | "help" if args.len() == 2 => Route::Help(args[1].clone()),
        _ => Route::Delegate,
    }
}

/// `/usr/bin/arce` -> `arce`, `C:\bin\Arce.EXE` -> `arce`.
fn program_stem(program: &OsString) -> String {
    let text = program.to_string_lossy();
    let name = text.rsplit(['/', '\\']).next().unwrap_or(&text);
    let stem = Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    stem.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn launcher_subcommands_are_routed() {
        assert_eq!(route(&v(&["ainum", "--version"])), Route::Version);
        assert_eq!(route(&v(&["ainum", "-V"])), Route::Version);
        assert_eq!(route(&v(&["ainum", "gui"])), Route::Gui(vec![]));
        assert_eq!(route(&v(&["ainum", "gui", "--x"])), Route::Gui(v(&["--x"])));
        assert_eq!(route(&v(&["ainum", "gui", "update"])), Route::GuiUpdate(vec![]));
        assert_eq!(route(&v(&["ainum", "gui", "update", "--check"])), Route::GuiUpdate(v(&["--check"])));
        assert_eq!(route(&v(&["ainum", "gui", "--x", "update"])), Route::Gui(v(&["--x", "update"])));
        assert_eq!(route(&v(&["ainum", "cli", "update", "--force"])), Route::CliUpdate(v(&["--force"])));
        assert_eq!(route(&v(&["ainum", "cli"])), Route::Cli(vec![]));
        assert_eq!(route(&v(&["ainum", "cli", "--help"])), Route::Cli(v(&["--help"])));
        assert_eq!(route(&v(&["ainum", "update", "--check"])), Route::Update(v(&["--check"])));
        assert_eq!(route(&v(&["ainum", "relay", "serve", "--port", "1"])), Route::Relay(v(&["serve", "--port", "1"])));
        assert_eq!(route(&v(&["ainum", "web", "--port", "1"])), Route::Web(v(&["--port", "1"])));
        assert_eq!(route(&v(&["ainum", "doctor", "--ping"])), Route::Doctor);
        assert_eq!(route(&v(&["ainum", "path"])), Route::Path(vec![]));
        assert_eq!(route(&v(&["ainum", "path", "--add"])), Route::Path(v(&["--add"])));
        assert_eq!(route(&v(&["ainum", "--help"])), Route::Help("--help".into()));
        assert_eq!(route(&v(&["ainum", "-h"])), Route::Help("-h".into()));
        assert_eq!(route(&v(&["ainum", "help"])), Route::Help("help".into()));
    }

    #[test]
    fn arce_commands_are_delegated_unchanged() {
        assert_eq!(route(&v(&["ainum"])), Route::Delegate);
        assert_eq!(route(&v(&["ainum", "-p", "gui"])), Route::Delegate);
        assert_eq!(route(&v(&["ainum", "-p", "update the README"])), Route::Delegate);
        assert_eq!(route(&v(&["ainum", "--", "gui"])), Route::Delegate);
        assert_eq!(route(&v(&["ainum", "config", "list"])), Route::Delegate);
        // help for a subcommand, or with more on the line, is arce's own
        assert_eq!(route(&v(&["ainum", "help", "config"])), Route::Delegate);
        assert_eq!(route(&v(&["ainum", "config", "--help"])), Route::Delegate);
        assert_eq!(route(&v(&["ainum", "-p", "--help"])), Route::Delegate);
        assert_eq!(route(&v(&["ainum", "hello", "gui"])), Route::Delegate);
        // `--version` with more after it is arce's business
        assert_eq!(route(&v(&["ainum", "--version", "x"])), Route::Delegate);
    }

    #[test]
    fn a_copy_named_arce_is_plain_arce() {
        assert_eq!(route(&v(&["arce", "update"])), Route::Delegate);
        assert_eq!(route(&v(&["arce", "--help"])), Route::Delegate);
        assert_eq!(route(&v(&["arce", "path"])), Route::Delegate);
        assert_eq!(route(&v(&["/home/u/.local/bin/arce", "doctor"])), Route::Delegate);
        assert_eq!(route(&v(&["C:\\Users\\u\\AInum\\bin\\arce.exe", "gui"])), Route::Delegate);
        assert_eq!(route(&v(&["/home/u/.local/bin/ainum", "gui"])), Route::Gui(vec![]));
        assert_eq!(route(&v(&["C:\\bin\\ainum.exe", "update"])), Route::Update(vec![]));
    }

    #[test]
    fn non_utf8_first_argument_is_delegated() {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let args = vec![OsString::from("ainum"), OsString::from_vec(vec![0xff, 0xfe])];
            assert_eq!(route(&args), Route::Delegate);
        }
    }
}
