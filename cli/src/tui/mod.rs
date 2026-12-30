//! The full-screen display of the interactive mode: a conversation that scrolls, a sidebar, an input
//! that grows, a status bar and pop-up pickers, drawn with `ratatui` on the alternate screen.
//!
//! The line display (`repl`) stays as the fallback: when stdin or stdout is not a terminal, when
//! `TERM=dumb`, with `--no-tui`, or when the setting `ui.tui` is off.
//!
//! Layout of the code: [`app`] is the state and the key handling (pure), [`view`] draws it, the
//! overlays and pickers are `overlays`, `settings_ui`, `provider_ui`, `picker`, [`bridge`] connects the
//! controller (which lives in a worker task) to the screen, and this file owns the terminal and the
//! event loop.

pub mod ansi;
pub mod app;
pub mod bridge;
pub mod commands;
pub mod dialog;
pub mod editor;
pub mod effect;
pub mod overlays;
pub mod picker;
pub mod provider_ui;
#[cfg(test)]
pub mod screens;
pub mod settings_rows;
pub mod settings_ui;
pub mod share;
pub mod style;
pub mod text;
pub mod transcript;
pub mod view;

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossterm::event::{self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event};
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use crossterm::{cursor, execute};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

use self::app::App;
use self::bridge::{AppEvent, Job, UiEvent};
use self::effect::Effect;
use self::style::Styles;
use crate::controller::Controller;
use crate::settings::{self, Paths};
use crate::ui::Level;

/// Frames are drawn at most this often.
const FRAME: Duration = Duration::from_millis(33);
/// The animation tick (the spinner) while something runs.
const TICK: Duration = Duration::from_millis(100);
/// The most files the `@` picker looks at.
const FILES_MAX: usize = 8000;
/// The smallest terminal the full screen is started in; below it the line display is used.
const START_MIN: (u16, u16) = (40, 10);

/// Whether the full screen is used for this run.
pub fn wanted(no_tui: bool, setting: bool, term: Option<&str>, tty: bool, size: Option<(u16, u16)>) -> bool {
    if no_tui || !setting || !tty {
        return false;
    }
    if matches!(term, Some("dumb")) || term.is_none_or(str::is_empty) && !cfg!(windows) {
        return false;
    }
    size.is_none_or(|(w, h)| w >= START_MIN.0 && h >= START_MIN.1)
}

/// The decision for the real process.
pub fn use_tui(no_tui: bool, setting: bool) -> bool {
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    wanted(no_tui, setting, std::env::var("TERM").ok().as_deref(), tty, crossterm::terminal::size().ok())
}

// ---- the terminal -------------------------------------------------------------------------------

/// Puts the terminal back: used on exit, on a panic and when the guard is dropped.
fn restore_terminal() {
    let mut out = std::io::stdout();
    let _ = execute!(out, DisableMouseCapture, DisableBracketedPaste, LeaveAlternateScreen, cursor::Show);
    let _ = disable_raw_mode();
    let _ = out.flush();
}

struct TermGuard {
    active: bool,
    mouse: bool,
}

impl TermGuard {
    fn enter(mouse: bool) -> Result<TermGuard> {
        enable_raw_mode().context("Cannot put the terminal in raw mode")?;
        let mut out = std::io::stdout();
        let mut guard = TermGuard { active: true, mouse: false };
        execute!(out, EnterAlternateScreen, EnableBracketedPaste, cursor::Hide).context("Cannot switch to the full-screen view")?;
        guard.set_mouse(mouse);
        // a panic must not leave the terminal in raw mode on the alternate screen
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal();
            previous(info);
        }));
        Ok(guard)
    }

    fn set_mouse(&mut self, on: bool) {
        if on == self.mouse {
            return;
        }
        self.mouse = on;
        let mut out = std::io::stdout();
        let _ = if on { execute!(out, EnableMouseCapture) } else { execute!(out, DisableMouseCapture) };
    }

    fn restore(&mut self) {
        if self.active {
            self.active = false;
            restore_terminal();
        }
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

// ---- history ------------------------------------------------------------------------------------

fn history_path(paths: &Paths) -> PathBuf {
    paths.history_file().with_file_name("tui_history.jsonl")
}

fn load_history(path: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().filter_map(|l| serde_json::from_str::<String>(l).ok()).collect()
}

fn append_history(path: &std::path::Path, entry: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
        && let Ok(line) = serde_json::to_string(entry)
    {
        let _ = writeln!(f, "{line}");
    }
}

// ---- helpers that run beside the screen ---------------------------------------------------------

fn list_files(cwd: PathBuf) -> Vec<String> {
    let mut out = vec![];
    let walk = ignore::WalkBuilder::new(&cwd).max_depth(Some(10)).build();
    for entry in walk.flatten() {
        if out.len() >= FILES_MAX {
            break;
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(&cwd) {
            let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            out.push(rel.join("/"));
        }
    }
    out.sort();
    out
}

/// Provider changes made in the screen go to the same files the commands use; the key goes only to
/// the secret store. Returns what to tell the user.
fn provider_change(paths: &Paths, e: Effect) -> Result<String> {
    use crate::secrets::SecretStore;
    match e {
        Effect::AddProvider { id, url, key } => {
            let mut list = crate::cli::user_providers(paths)?;
            if list.iter().any(|p| p.id == id) {
                anyhow::bail!("{id} already exists");
            }
            let p = crate::provider::ProviderConfig { id: id.clone(), base_url: url, ..Default::default() };
            let problems = p.problems();
            if !problems.is_empty() {
                anyhow::bail!("{}", problems.join(" / "));
            }
            list.push(p);
            crate::cli::save_providers(paths, &list)?;
            if !key.is_empty() {
                let mut store = SecretStore::load(paths.secrets_file());
                let mut entry = store.items.remove(&id).unwrap_or_default();
                entry.value = key.expose().trim().to_string();
                store.items.insert(id.clone(), entry);
                store.save()?;
            }
            Ok(format!("Added provider {id}"))
        }
        Effect::EditProvider { id, url, key } => {
            let mut list = crate::cli::user_providers(paths)?;
            let p = list
                .iter_mut()
                .find(|p| p.id == id)
                .with_context(|| format!("{id} is not in the user settings file (only providers there can be changed)"))?;
            if !url.is_empty() {
                p.base_url = url;
            }
            let problems = p.problems();
            if !problems.is_empty() {
                anyhow::bail!("{}", problems.join(" / "));
            }
            crate::cli::save_providers(paths, &list)?;
            if let Some(key) = key {
                let mut store = SecretStore::load(paths.secrets_file());
                let mut entry = store.items.remove(&id).unwrap_or_default();
                entry.value = key.expose().trim().to_string();
                store.items.insert(id.clone(), entry);
                store.save()?;
            }
            Ok(format!("Updated provider {id}"))
        }
        Effect::RemoveProvider(id) => {
            let Some(lost) = crate::cli::remove_provider(paths, &id)? else {
                anyhow::bail!("{id} is not in the user settings file (only providers there can be deleted)");
            };
            let mut store = SecretStore::load(paths.secrets_file());
            let key = store.remove(&id)?;
            let mut said = if key { format!("Deleted provider {id} and its key") } else { format!("Deleted provider {id}") };
            if let Some(model) = lost {
                said = format!("{said}\n{}", crate::cli::cleared_model(&model));
            }
            Ok(said)
        }
        Effect::AddModel { provider: pid, model, context, max_output } => {
            let tokens = |n: Option<u64>| n.map(|n| u32::try_from(n).unwrap_or(u32::MAX));
            crate::cli::add_model(paths, &pid, &model, tokens(context), tokens(max_output), None)
        }
        _ => Ok(String::new()),
    }
}

fn start_probe(tx: UnboundedSender<AppEvent>, paths: &Paths, cwd: &std::path::Path, id: &str) {
    use crate::secrets::SecretStore;
    let list = settings::load(paths, cwd).map(|l| l.settings.providers).unwrap_or_default();
    let found = list.into_iter().find(|p| p.id == id);
    let Some(p) = found else {
        let _ = tx.send(AppEvent::Probe { id: id.into(), result: Err("This provider was not found".into()) });
        return;
    };
    let store = SecretStore::load(paths.secrets_file());
    let key = if p.api_key_env.is_empty() {
        store.value(p.key_id())
    } else {
        std::env::var(&p.api_key_env).ok().or_else(|| store.value(p.key_id()))
    };
    bridge::probe_provider(tx, p, key, paths.clone());
}

// ---- the event loop -----------------------------------------------------------------------------

struct Runner {
    paths: Paths,
    jobs: UnboundedSender<Job>,
    tx: UnboundedSender<AppEvent>,
    cancel: Option<CancellationToken>,
    history: PathBuf,
    share: Arc<share::LiveShare>,
    /// what the user sends while a reply runs, read by the controller between tool rounds
    steer: crate::controller::Steer,
}

impl Runner {
    fn token(&mut self) -> CancellationToken {
        let c = CancellationToken::new();
        self.cancel = Some(c.clone());
        c
    }

    fn run(&mut self, app: &App, guard: &mut TermGuard, e: Effect) {
        let cwd = app.snap.cwd.clone();
        match e {
            Effect::Send(text) => {
                append_history(&self.history, &text);
                let cancel = self.token();
                let _ = self.jobs.send(Job::Send { text, cancel });
            }
            Effect::Steer(text) => {
                append_history(&self.history, &text);
                self.steer.push(text);
            }
            Effect::Slash(text) => {
                append_history(&self.history, &text);
                let cancel = self.token();
                let _ = self.jobs.send(Job::Slash { text, cancel });
            }
            Effect::Shell(cmd) => {
                append_history(&self.history, &format!("!{cmd}"));
                let cancel = self.token();
                let _ = self.jobs.send(Job::Shell { cmd, cancel });
            }
            Effect::SetModel { model, save } => {
                let _ = self.jobs.send(Job::SetModel { model, save });
            }
            Effect::SetMode(m) => {
                let _ = self.jobs.send(Job::SetMode(m));
            }
            Effect::SetEffort(step) => {
                let _ = self.jobs.send(Job::SetEffort(step));
            }
            Effect::SetSetting { key, value, scope } => {
                let _ = self.jobs.send(Job::SetSetting { key, value, scope });
            }
            Effect::Resume(id) => {
                let _ = self.jobs.send(Job::Resume(id));
            }
            Effect::ReloadProviders => {
                let _ = self.jobs.send(Job::ReloadProviders);
            }
            Effect::Revoke(tool) => {
                let _ = self.jobs.send(Job::Revoke(tool));
            }
            Effect::RemoveSaved(entry) => {
                let _ = self.jobs.send(Job::RemoveSaved(entry));
            }
            Effect::Notify(seq) | Effect::Copy(seq) => crate::notify::write(&seq),
            Effect::Open(at) => {
                if let Err(e) = crate::tools::show::open_in_browser(&at) {
                    let _ = self.tx.send(AppEvent::Ui(UiEvent::Notice(Level::Warn, format!("Could not open {at}: {e}"))));
                }
            }
            Effect::CancelReply => {
                if let Some(c) = &self.cancel {
                    c.cancel();
                }
            }
            Effect::Quit | Effect::RefetchModelLists => {}
            Effect::Probe(id) => start_probe(self.tx.clone(), &self.paths, &cwd, &id),
            e @ (Effect::AddProvider { .. } | Effect::EditProvider { .. } | Effect::RemoveProvider(_) | Effect::AddModel { .. }) => {
                let paths = self.paths.clone();
                let tx = self.tx.clone();
                let jobs = self.jobs.clone();
                tokio::task::spawn_blocking(move || {
                    match provider_change(&paths, e) {
                        Ok(msg) => {
                            let _ = tx.send(AppEvent::System(msg));
                        }
                        Err(err) => {
                            let _ = tx.send(AppEvent::Ui(UiEvent::Notice(Level::Error, format!("{err:#}"))));
                        }
                    }
                    let _ = jobs.send(Job::ReloadProviders);
                });
            }
            Effect::LoadSessions => {
                let dir = self.paths.sessions_dir();
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = tx.send(AppEvent::Sessions(crate::session::list(&dir)));
                });
            }
            Effect::DeleteSession(id) => {
                let dir = self.paths.sessions_dir();
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    match crate::cli::remove_session(&dir, &id) {
                        Ok(()) => {
                            let _ = tx.send(AppEvent::System(format!("Deleted session {id}")));
                        }
                        Err(err) => {
                            let _ = tx.send(AppEvent::Ui(UiEvent::Notice(Level::Error, format!("{err:#}"))));
                        }
                    }
                    let _ = tx.send(AppEvent::Sessions(crate::session::list(&dir)));
                });
            }
            Effect::LoadFiles => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = tx.send(AppEvent::Files(list_files(cwd)));
                });
            }
            Effect::SetMouse(on) => guard.set_mouse(on),
            e @ (Effect::ShareRefresh
            | Effect::ShareServe(_)
            | Effect::ShareApprove { .. }
            | Effect::ShareDeny { .. }
            | Effect::ShareGrant { .. }) => {
                use share::{ShareBackend, ShareEvent};
                let (backend, tx) = (Arc::clone(&self.share), self.tx.clone());
                tokio::task::spawn_blocking(move || {
                    let done = match e {
                        Effect::ShareApprove { request_id, form } => Some(backend.approve(&request_id, form.as_deref())),
                        Effect::ShareDeny { request_id, block } => Some(backend.deny(&request_id, block)),
                        Effect::ShareGrant { grant_id, action } => Some(backend.grant(&grant_id, &action)),
                        Effect::ShareServe(on) => Some(backend.serve(on)),
                        _ => None,
                    };
                    let refresh_error = match &done {
                        Some(r) => r.clone().err(),
                        None => None,
                    };
                    if let Some(r) = done {
                        let _ = tx.send(AppEvent::Share(ShareEvent::Done(r)));
                    }
                    match backend.refresh() {
                        Ok(state) => {
                            let _ = tx.send(AppEvent::Share(ShareEvent::State(state)));
                        }
                        // the screen keeps what it had; say why only when nothing else said it
                        Err(e) if refresh_error.is_none() => {
                            let _ = tx.send(AppEvent::Share(ShareEvent::Done(Err(e))));
                        }
                        Err(_) => {}
                    }
                });
            }
        }
    }
}

fn spawn_reader(tx: UnboundedSender<AppEvent>, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match event::poll(Duration::from_millis(100)) {
                Ok(true) => match event::read() {
                    Ok(ev) => {
                        if tx.send(AppEvent::Term(ev)).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                Ok(false) => {}
                Err(_) => break,
            }
        }
    })
}

fn spawn_signals(tx: UnboundedSender<AppEvent>) {
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let (Ok(mut term), Ok(mut hup)) = (signal(SignalKind::terminate()), signal(SignalKind::hangup())) else { return };
            tokio::select! {
                _ = term.recv() => {}
                _ = hup.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
        let _ = tx.send(AppEvent::Quit);
    });
}

/// Runs the full screen until the user leaves. The controller `c` was built with a [`bridge::TuiUi`]
/// that sends into [`tx`].
pub async fn run(
    c: Controller,
    tx: UnboundedSender<AppEvent>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<AppEvent>,
    first: Option<String>,
) -> Result<()> {
    let paths = c.paths.clone();
    let extras = settings::ui_extras(&paths, &c.cwd);
    let styles = Styles::current();
    let (jobs_tx, jobs_rx) = unbounded_channel::<Job>();
    let mut guard = TermGuard::enter(extras.mouse)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(std::io::stdout())).context("Cannot set up the screen")?;
    terminal.clear().ok();
    let stop = Arc::new(AtomicBool::new(false));
    let reader = spawn_reader(tx.clone(), stop.clone());
    spawn_signals(tx.clone());
    let steer = c.steer.clone();
    {
        // the look for a newer version: its banner comes into the conversation when it is done
        let (paths, ui, tx) = (c.paths.clone(), c.settings.ui.clone(), tx.clone());
        tokio::spawn(async move {
            if let Some(line) = crate::update_check::check(&paths, &ui).await {
                let _ = tx.send(AppEvent::Ui(UiEvent::Notice(Level::Info, line)));
            }
        });
    }
    let worker = tokio::spawn(bridge::worker(c, jobs_rx, tx.clone()));

    let history = history_path(&paths);
    let mut app = App::new(styles, extras.mouse);
    app.load_history(load_history(&history));
    let share = Arc::new(share::LiveShare::new(paths.clone(), tx.clone(), tokio::runtime::Handle::current()));
    share.autostart();
    let mut runner = Runner { paths, jobs: jobs_tx.clone(), tx: tx.clone(), cancel: None, history, share: Arc::clone(&share), steer };
    let mut first = first;
    let mut dirty = true;
    let mut last_draw = Instant::now().checked_sub(FRAME).unwrap_or_else(Instant::now);
    let mut last_tick = Instant::now();
    let mut failure: Option<anyhow::Error> = None;

    loop {
        if dirty && last_draw.elapsed() >= FRAME {
            if let Err(e) = terminal.draw(|f| view::draw(f, &mut app)) {
                failure = Some(anyhow::Error::new(e).context("Cannot draw the screen"));
                break;
            }
            dirty = false;
            last_draw = Instant::now();
        }
        let wait = if dirty { FRAME.saturating_sub(last_draw.elapsed()) } else { TICK.saturating_sub(last_tick.elapsed()) };
        let got = tokio::select! {
            ev = rx.recv() => Some(ev),
            _ = tokio::time::sleep(wait.max(Duration::from_millis(1))) => None,
        };
        if last_tick.elapsed() >= TICK {
            last_tick = Instant::now();
            if app.tick() {
                dirty = true;
            }
        }
        let Some(ev) = got else { continue };
        let Some(ev) = ev else { break };
        let mut batch = vec![ev];
        while batch.len() < 256 {
            match rx.try_recv() {
                Ok(e) => batch.push(e),
                Err(_) => break,
            }
        }
        for ev in batch {
            let fx = match ev {
                AppEvent::Term(Event::Key(k)) => app.on_key(k),
                AppEvent::Term(Event::Paste(s)) => app.on_paste(&s),
                AppEvent::Term(Event::Mouse(m)) => {
                    app.on_mouse(m.kind);
                    vec![]
                }
                AppEvent::Term(_) => vec![],
                other => app.on_event(other),
            };
            dirty = true;
            for e in fx {
                runner.run(&app, &mut guard, e);
            }
            if app.snapshot_seen
                && let Some(text) = first.take()
            {
                for e in app.submit_text(&text) {
                    runner.run(&app, &mut guard, e);
                }
            }
        }
        if app.quit {
            break;
        }
    }

    // leaving: stop what runs, answer what waits with "no", end the worker
    if let Some(c) = &runner.cancel {
        c.cancel();
    }
    app.abandon_dialogs();
    let _ = jobs_tx.send(Job::Quit);
    share.shutdown().await;
    stop.store(true, Ordering::Relaxed);
    let _ = tokio::time::timeout(Duration::from_secs(3), worker).await;
    let _ = reader.join();
    drop(terminal);
    guard.restore();
    if let Some(program) = app.restart.take() {
        println!("{}", crate::theme::faint(&format!("Starting the new version on session {}…", app.snap.session_id)));
        let e = crate::self_update::restart_into(&program, &app.snap.session_id);
        eprintln!("✕ could not start {}: {e} (continue with ainum -r {})", program.display(), app.snap.session_id);
        return Ok(());
    }
    if app.snap.history_len > 0 || !app.snap.session_id.is_empty() {
        let id = &app.snap.session_id;
        if !id.is_empty() {
            println!("{}", crate::theme::faint(&format!("Session {id} (continue with ainum -r {id})")));
        }
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_added_in_the_screen_can_be_deleted_with_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("config"), data_dir: dir.path().join("data") };
        let add =
            Effect::AddProvider { id: "mine".into(), url: "https://x.test/v1".into(), key: crate::tui::effect::Secret::new("sk-test-1") };
        provider_change(&paths, add).unwrap();
        assert!(crate::cli::user_providers(&paths).unwrap().iter().any(|p| p.id == "mine"));
        assert!(crate::secrets::SecretStore::load(paths.secrets_file()).items.contains_key("mine"));
        let said = provider_change(&paths, Effect::RemoveProvider("mine".into())).unwrap();
        assert_eq!(said, "Deleted provider mine and its key");
        assert!(!crate::cli::user_providers(&paths).unwrap().iter().any(|p| p.id == "mine"));
        assert!(!crate::secrets::SecretStore::load(paths.secrets_file()).items.contains_key("mine"));
        // one that is not in the user's file is refused
        assert!(provider_change(&paths, Effect::RemoveProvider("mine".into())).is_err());
    }

    #[test]
    fn the_full_screen_needs_a_terminal_and_the_setting() {
        let big = Some((120, 40));
        assert!(wanted(false, true, Some("xterm-256color"), true, big));
        assert!(!wanted(true, true, Some("xterm-256color"), true, big), "--no-tui");
        assert!(!wanted(false, false, Some("xterm-256color"), true, big), "ui.tui = false");
        assert!(!wanted(false, true, Some("xterm-256color"), false, big), "not a terminal");
        assert!(!wanted(false, true, Some("dumb"), true, big), "TERM=dumb");
        assert!(!wanted(false, true, Some("xterm"), true, Some((30, 8))), "too small to start");
        assert!(wanted(false, true, Some("xterm"), true, None), "size unknown: try");
    }
}
