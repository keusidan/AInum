//! `ainum`: one install for AInum.
//!
//! `ainum` runs exactly the commands of `arce` (it calls [`arce::cli::main_entry`]). A few launcher
//! subcommands are handled first, before the arguments reach `arce`'s own parser:
//!
//! * `ainum gui` starts the installed GUI app,
//! * `ainum update` replaces this program and the installed GUI app with the latest release
//!   (checksum verified); `ainum cli update` and `ainum gui update` replace one of them,
//! * `ainum doctor` prints what is installed and where, then runs `arce doctor`,
//! * `ainum web` serves the browser version of the app on this computer (`web.rs`),
//! * `ainum relay` runs the collaboration relay in this process (`ainum_relay::serve`),
//! * `ainum path [--add]` shows (or adds) this program's folder on PATH,
//! * `ainum --help` prints arce's help, then the launcher commands and how to put this install on PATH,
//! * `ainum --version` prints the version of this launcher.
//!
//! Everything else, including `ainum -p "..."`, goes to `arce` untouched. A copy of this binary named
//! `arce` behaves as plain `arce`: the launcher subcommands are only active under the name `ainum`.

mod doctor;
mod gui;
mod gui_update;
mod help;
mod path;
mod relay;
mod route;
mod update;
mod web;

use route::Route;

/// The version of this launcher (the `version` in `ainum/Cargo.toml`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let route = if help::as_arce() { Route::Delegate } else { route::route(&args) };
    let code = match route {
        Route::Version => {
            println!("ainum {VERSION}");
            0
        }
        Route::Gui(rest) => gui::run(&rest),
        Route::Update(rest) => update::run(&rest, update::Scope::Both).await,
        Route::GuiUpdate(rest) => update::run(&rest, update::Scope::Gui).await,
        Route::CliUpdate(rest) => update::run(&rest, update::Scope::Cli).await,
        Route::Cli(rest) => help::cli(&rest),
        Route::Relay(rest) => relay::run(&rest).await,
        Route::Web(rest) => web::run(&rest).await,
        Route::Path(rest) => path::run(&rest),
        Route::Help(arg) => match help::run(&arg) {
            Some(code) => code,
            None => arce::cli::main_entry().await,
        },
        Route::Doctor => {
            // `ainum doctor --help` shows only the help, without the report
            if !args.iter().skip(2).any(|a| a == "--help" || a == "-h") {
                doctor::print();
            }
            // arce's own `doctor` (settings, keys, connections) follows, with its own flags.
            arce::cli::main_entry().await
        }
        Route::Typo { word, command } => {
            eprintln!(
                "✕ unknown command \"{word}\"\n  Did you mean ainum {command}?\n\nRun ainum --help to list commands, or ainum -p \"{word}\" to send it as a prompt."
            );
            1
        }
        Route::Delegate => arce::cli::main_entry().await,
    };
    std::process::exit(code);
}
