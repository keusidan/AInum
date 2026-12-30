//! The state of the full screen and what every key and event does to it. Nothing here touches the
//! terminal or the controller: key handling is a pure function of the state that returns
//! [`Effect`]s for the event loop to carry out, so all of it can be tested without a terminal.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};

use super::bridge::{AppEvent, JobEnd, Scope, Snapshot, UiEvent};
use super::commands::{self, CmdInfo};
use super::dialog::{ApprovalDialog, AskDialog, DialogOut};
use super::editor::Editor;
use super::effect::Effect;
use super::overlays::{self, Ctx, ModelOverlay, Out, Overlay, PaletteAction, ProbeState, RemoteModels};
use super::provider_ui::ProviderOverlay;
use super::settings_ui::SettingsOverlay;
use super::share::{ShareEvent, ShareState};
use super::style::Styles;
use super::text::fuzzy;
use super::transcript::{Block, ToolState, Transcript, Welcome};
use crate::session;
use crate::settings::PermissionMode;
use crate::theme;
use crate::ui::{Level, PlanItem};

/// A second Ctrl+C within this time quits.
const QUIT_WINDOW: Duration = Duration::from_secs(3);
/// How long a one-line message stays in the status bar.
const MESSAGE_FOR: Duration = Duration::from_secs(5);
/// Rows of the slash and file popups.
pub const POPUP_ROWS: usize = 8;
/// The most lines of output one tool call keeps.
const TOOL_OUTPUT_MAX: usize = 400;
/// The most queued messages.
const QUEUE_MAX: usize = 20;
/// The most history entries kept in memory.
const HISTORY_MAX: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupKind {
    Slash,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopupItem {
    /// what goes into the input
    pub insert: String,
    pub label: String,
    pub detail: String,
    pub takes_arg: bool,
}

/// The list over the input for `/` and `@`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Popup {
    pub kind: PopupKind,
    pub items: Vec<PopupItem>,
    pub selected: usize,
}

impl Popup {
    /// The window of rows to show, as the first row index.
    pub fn top(&self) -> usize {
        self.selected.saturating_sub(POPUP_ROWS - 1).min(self.items.len().saturating_sub(POPUP_ROWS))
    }
}

/// A file the reply touched, with the counts its summary gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touched {
    pub path: String,
    pub added: u64,
    pub removed: u64,
}

pub struct App {
    pub styles: Styles,
    pub snap: Snapshot,
    pub tr: Transcript,
    pub welcome: Welcome,
    pub ed: Editor,
    /// jobs sent to the worker and not finished (a reply is one)
    pub pending: usize,
    pub queue: Vec<String>,
    /// a reply runs (between its start and its job's end): what is entered goes to the model at once
    pub replying: bool,
    /// texts sent to the running reply that the model has not read yet, oldest first
    pub steered: Vec<String>,
    pub history: Vec<String>,
    hist_pos: Option<usize>,
    hist_draft: String,
    pub approval: Option<ApprovalDialog>,
    pub ask: Option<AskDialog>,
    pub overlay: Option<Overlay>,
    pub popup: Option<Popup>,
    /// the input text for which the popup was dismissed with Esc
    popup_off_for: Option<String>,
    pub sidebar: bool,
    pub expanded: bool,
    pub mouse: bool,
    quit_armed: Option<Instant>,
    pub quit: bool,
    /// a new version `/update` installed, waiting until nothing runs
    update_ready: Option<std::path::PathBuf>,
    /// the program to start again on this session when the screen closes
    pub restart: Option<std::path::PathBuf>,
    pub spinner: usize,
    pub touched: Vec<Touched>,
    pub plan: Vec<PlanItem>,
    pub tokens_per_sec: Option<f64>,
    reply_started: Option<Instant>,
    streamed_chars: usize,
    pub probes: HashMap<String, ProbeState>,
    pub remote: RemoteModels,
    pub sessions: Option<Vec<session::Info>>,
    pub share: ShareState,
    pub files: Option<Vec<String>>,
    files_asked: bool,
    message: Option<(String, Instant)>,
    /// the controller's own status line ("waiting for the model…")
    pub status_text: Option<String>,
    /// rows of the conversation window at the last draw (for PgUp / PgDn)
    pub view_height: usize,
    /// the width the input is wrapped to at the last draw
    pub input_width: usize,
    pub snapshot_seen: bool,
    pub cmds: Vec<CmdInfo>,
}

fn is_job(e: &Effect) -> bool {
    matches!(
        e,
        Effect::Send(_)
            | Effect::Slash(_)
            | Effect::Shell(_)
            | Effect::SetModel { .. }
            | Effect::SetMode(_)
            | Effect::SetEffort(_)
            | Effect::SetSetting { .. }
            | Effect::Resume(_)
            | Effect::ReloadProviders
            | Effect::Revoke(_)
            | Effect::RemoveSaved(_)
    )
}

/// The next approval mode on Shift+Tab. `yolo` is never reached this way.
pub fn next_mode(m: PermissionMode) -> PermissionMode {
    match m {
        PermissionMode::Ask => PermissionMode::AutoEdit,
        PermissionMode::AutoEdit => PermissionMode::Plan,
        PermissionMode::Plan | PermissionMode::Yolo => PermissionMode::Ask,
    }
}

fn key_pressed(key: &KeyEvent) -> bool {
    matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat)
}

/// `path (+12 -2)` → (path, 12, 2)
fn parse_counts(summary: &str) -> (String, u64, u64) {
    let Some(open) = summary.rfind(" (") else { return (summary.trim().to_string(), 0, 0) };
    let path = summary[..open].trim().to_string();
    let (mut added, mut removed) = (0, 0);
    for tok in summary[open..].trim_matches([' ', '(', ')']).split_whitespace() {
        if let Some(n) = tok.strip_prefix('+').and_then(|n| n.parse().ok()) {
            added = n;
        } else if let Some(n) = tok.strip_prefix('-').and_then(|n| n.parse().ok()) {
            removed = n;
        }
    }
    if added == 0 && removed == 0 && !summary[open..].contains(['+', '-']) {
        return (summary.trim().to_string(), 0, 0);
    }
    (path, added, removed)
}

impl App {
    pub fn new(styles: Styles, mouse: bool) -> App {
        let snap = Snapshot::default();
        App {
            styles,
            welcome: Welcome::default(),
            snap,
            tr: Transcript::new(),
            ed: Editor::new(),
            pending: 0,
            queue: vec![],
            replying: false,
            steered: vec![],
            history: vec![],
            hist_pos: None,
            hist_draft: String::new(),
            approval: None,
            ask: None,
            overlay: None,
            popup: None,
            popup_off_for: None,
            sidebar: false,
            expanded: false,
            mouse,
            quit_armed: None,
            quit: false,
            update_ready: None,
            restart: None,
            spinner: 0,
            touched: vec![],
            plan: vec![],
            tokens_per_sec: None,
            reply_started: None,
            streamed_chars: 0,
            probes: HashMap::new(),
            remote: HashMap::new(),
            sessions: None,
            share: ShareState::default(),
            files: None,
            files_asked: false,
            message: None,
            status_text: None,
            view_height: 20,
            input_width: 70,
            snapshot_seen: false,
            cmds: commands::catalogue(&[]),
        }
    }

    pub fn busy(&self) -> bool {
        self.pending > 0
    }

    /// The one-line message of the status bar, while it lasts.
    pub fn message(&self) -> Option<&str> {
        self.message.as_ref().filter(|(_, at)| at.elapsed() < MESSAGE_FOR).map(|(m, _)| m.as_str())
    }

    pub fn say(&mut self, m: impl Into<String>) {
        self.message = Some((m.into(), Instant::now()));
    }

    pub fn quit_armed(&self) -> bool {
        self.quit_armed.is_some_and(|t| t.elapsed() < QUIT_WINDOW)
    }

    pub fn load_history(&mut self, mut lines: Vec<String>) {
        let cut = lines.len().saturating_sub(HISTORY_MAX);
        self.history = lines.split_off(cut);
    }

    /// Sends [text] as if it had been typed and entered (the message given on the command line).
    pub fn submit_text(&mut self, text: &str) -> Vec<Effect> {
        self.ed.set_text(text);
        let fx = self.enter();
        self.finish(fx)
    }

    /// The screen is going: whatever waits for an answer gets "no" / "nothing".
    pub fn abandon_dialogs(&mut self) {
        if let Some(mut a) = self.approval.take() {
            a.abandon();
        }
        if let Some(mut a) = self.ask.take() {
            a.abandon();
        }
    }

    /// Context used, as a percentage (None when the window is not known).
    pub fn context_percent(&self) -> Option<u64> {
        self.snap.context.and_then(|(used, window)| (window > 0).then(|| (used * 100 / window).min(999)))
    }

    // ---- ticks --------------------------------------------------------------------------------

    /// Time passed (about every 100 ms): the spinner, the speed, the message. True when something on
    /// the screen changed.
    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        if self.busy() {
            self.spinner = self.spinner.wrapping_add(1);
            changed = true;
            if let Some(start) = self.reply_started {
                let secs = start.elapsed().as_secs_f64();
                if secs > 1.0 && self.streamed_chars > 0 {
                    self.tokens_per_sec = Some(self.streamed_chars as f64 / 3.5 / secs);
                }
            }
        }
        if let Some((_, at)) = &self.message
            && at.elapsed() >= MESSAGE_FOR
        {
            self.message = None;
            changed = true;
        }
        if self.quit_armed.is_some() && !self.quit_armed() {
            self.quit_armed = None;
            changed = true;
        }
        changed
    }

    // ---- events from the worker ---------------------------------------------------------------

    pub fn on_event(&mut self, e: AppEvent) -> Vec<Effect> {
        let fx = match e {
            AppEvent::Term(_) => vec![],
            AppEvent::Ui(UiEvent::Page { title, address }) => self.page(title, address),
            AppEvent::Ui(u) => {
                let note = self.notice_for(&u);
                self.on_ui(u);
                note.into_iter().collect()
            }
            AppEvent::JobDone { end, reply } => self.job_done(end, reply),
            AppEvent::Snapshot(s) => {
                self.take_snapshot(*s);
                vec![]
            }
            AppEvent::System(text) => {
                if !text.trim().is_empty() {
                    self.tr.push(Block::System { text });
                }
                vec![]
            }
            AppEvent::Session { blocks, fresh } => {
                self.new_conversation(blocks, fresh);
                vec![]
            }
            AppEvent::Sessions(list) => {
                self.sessions = Some(list);
                self.refresh_overlay();
                vec![]
            }
            AppEvent::Probe { id, result } => {
                match result {
                    Ok(p) => {
                        self.probes.insert(id.clone(), ProbeState::Ok { millis: p.millis, count: p.models.len() });
                        self.remote.insert(id, p.models);
                    }
                    Err(e) => {
                        self.probes.insert(id, ProbeState::Err(e));
                    }
                }
                self.refresh_overlay();
                vec![]
            }
            AppEvent::Share(e) => return self.share_event(e),
            AppEvent::Files(list) => {
                self.files = Some(list);
                self.update_popup();
                vec![]
            }
            AppEvent::UpdateInstalled(program) => {
                self.update_ready = Some(program);
                vec![]
            }
            AppEvent::Quit => {
                self.quit = true;
                vec![]
            }
        };
        self.finish(fx)
    }

    /// Starts the version `/update` installed once no reply or job runs, nothing waits for an answer,
    /// the input is empty and this screen does not serve shared models (a restart would cut them off).
    fn restart_when_idle(&mut self) {
        if self.update_ready.is_none()
            || self.pending > 0
            || self.approval.is_some()
            || self.ask.is_some()
            || !self.ed.is_empty()
            || self.share.serving
        {
            return;
        }
        self.restart = self.update_ready.take();
        self.quit = true;
    }

    fn finish(&mut self, fx: Vec<Effect>) -> Vec<Effect> {
        self.pending += fx.iter().filter(|e| is_job(e)).count();
        self.restart_when_idle();
        fx
    }

    fn take_snapshot(&mut self, s: Snapshot) {
        self.welcome.version = env!("CARGO_PKG_VERSION").to_string();
        self.welcome.model = s.model.clone();
        self.welcome.cwd = s.cwd.display().to_string();
        let provider = s.model.split(['|', '/']).next().unwrap_or("");
        self.welcome.demo = s.providers.iter().any(|p| p.demo && p.id == provider);
        self.welcome.instructions = s.instructions.clone();
        if !self.snapshot_seen {
            self.snapshot_seen = true;
            self.tr.push(Block::Welcome);
            self.cmds = commands::catalogue(&s.custom_commands);
            self.mouse = self.mouse || s.extras.mouse;
        } else if s.custom_commands != self.snap.custom_commands {
            self.cmds = commands::catalogue(&s.custom_commands);
        }
        self.snap = s;
        self.refresh_overlay();
    }

    fn new_conversation(&mut self, blocks: Vec<Block>, fresh: bool) {
        self.tr.clear();
        self.touched.clear();
        self.plan.clear();
        self.tokens_per_sec = None;
        self.tr.push(Block::Welcome);
        let n = blocks.len();
        for b in blocks {
            self.tr.push(b);
        }
        if fresh {
            self.tr.push(Block::System { text: "Started a new session".into() });
        } else {
            self.tr.push(Block::System { text: format!("Opened the session (messages: {n})") });
        }
        self.tr.scroll.to_bottom();
    }

    /// A page the model showed: its address in the conversation, and opened when `ui.open_pages` is on.
    fn page(&mut self, title: String, address: String) -> Vec<Effect> {
        if address.is_empty() {
            return vec![];
        }
        self.tr.close_open();
        let name = if title.trim().is_empty() { "Page".to_string() } else { title.trim().to_string() };
        self.tr.push(Block::Notice { level: Level::Info, text: format!("{name}: {address}  (/pages lists the pages of this session)") });
        if self.snap.settings.ui.open_pages { vec![Effect::Open(address)] } else { vec![] }
    }

    /// The bell or notification an event of the controller asks for (approval, a question), as `ui.notify` says.
    fn notice_for(&self, u: &UiEvent) -> Option<Effect> {
        let ui = &self.snap.settings.ui;
        let seq = match u {
            UiEvent::Approve { req, .. } => {
                crate::notify::for_event(ui, crate::notify::Event::NeedsYou, &format!("Waiting for your approval: {}", req.title))
            }
            UiEvent::Ask { q, .. } => {
                crate::notify::for_event(ui, crate::notify::Event::NeedsYou, &format!("A question waits for your answer: {}", q.question))
            }
            _ => None,
        };
        seq.map(Effect::Notify)
    }

    fn job_done(&mut self, end: JobEnd, reply: bool) -> Vec<Effect> {
        self.pending = self.pending.saturating_sub(1);
        let ui = &self.snap.settings.ui;
        let note = match (reply, end) {
            (true, JobEnd::Done) => crate::notify::for_event(ui, crate::notify::Event::Done, "The reply is ready"),
            (true, JobEnd::Failed) => crate::notify::for_event(ui, crate::notify::Event::Failed, "The reply failed"),
            _ => None,
        };
        let mut fx: Vec<Effect> = note.map(Effect::Notify).into_iter().collect();
        fx.extend(self.job_finished(end, reply));
        fx
    }

    fn job_finished(&mut self, end: JobEnd, reply: bool) -> Vec<Effect> {
        if reply {
            self.replying = false;
            self.tr.close_open();
            self.status_text = None;
            // a dialog of the reply that ended has no one waiting any more
            if let Some(mut a) = self.approval.take() {
                a.abandon();
            }
            if let Some(mut a) = self.ask.take() {
                a.abandon();
            }
            self.reply_started = None;
            if end == JobEnd::Cancelled {
                self.restore_queue();
                self.say("Stopped");
            } else if !self.steered.is_empty() {
                // the reply ended before the model read them: they go back into the input
                self.restore_queue();
            }
        }
        if self.pending == 0 && !self.queue.is_empty() {
            let next = self.queue.remove(0);
            return self.send_now(next, true);
        }
        vec![]
    }

    /// The queued messages go back into the input (after a stop), and out of the conversation.
    fn restore_queue(&mut self) {
        if self.queue.is_empty() && self.steered.is_empty() {
            return;
        }
        let mut waiting = std::mem::take(&mut self.steered);
        waiting.append(&mut self.queue);
        let mut text = waiting.join("\n");
        if !self.ed.is_empty() {
            text = format!("{text}\n{}", self.ed.text());
        }
        self.tr.retain(|b| !matches!(b, Block::User { queued: true, .. }));
        self.ed.set_text(&text);
    }

    // ---- events from the controller -----------------------------------------------------------

    pub fn on_ui(&mut self, e: UiEvent) {
        match e {
            UiEvent::ReplyStart => {
                self.replying = true;
                self.reply_started = Some(Instant::now());
                self.streamed_chars = 0;
                self.tokens_per_sec = None;
            }
            UiEvent::Text(s) => {
                self.streamed_chars += s.len();
                self.tr.append_text(&s);
            }
            UiEvent::Reasoning(s) => {
                self.streamed_chars += s.len();
                self.tr.append_reasoning(&s);
            }
            UiEvent::ReasoningEnd(secs) => {
                self.tr.edit_where(
                    |b| matches!(b, Block::Reasoning { secs: None, .. }),
                    |b| {
                        if let Block::Reasoning { secs: s, .. } = b {
                            *s = Some(secs);
                        }
                    },
                );
            }
            UiEvent::ToolStart { name, summary } => {
                self.tr.close_open();
                if matches!(name.as_str(), "write_file" | "edit_file") {
                    let (path, added, removed) = parse_counts(&summary);
                    match self.touched.iter_mut().find(|t| t.path == path) {
                        Some(t) => {
                            t.added += added;
                            t.removed += removed;
                        }
                        None => self.touched.push(Touched { path, added, removed }),
                    }
                }
                self.tr.push(Block::Tool { name, summary, state: ToolState::Running, result: String::new(), output: vec![], diff: None });
            }
            UiEvent::ToolOutput { name, line } => {
                self.tr.edit_where(
                    |b| matches!(b, Block::Tool { state: ToolState::Running, name: n, .. } if *n == name),
                    |b| {
                        if let Block::Tool { output, .. } = b
                            && output.len() < TOOL_OUTPUT_MAX
                        {
                            output.push(theme::strip_ansi(&line));
                        }
                    },
                );
            }
            UiEvent::ToolEnd { name, ok, summary } => {
                self.tr.edit_where(
                    |b| matches!(b, Block::Tool { state: ToolState::Running, name: n, .. } if *n == name),
                    |b| {
                        if let Block::Tool { state, result, .. } = b {
                            *state = if ok { ToolState::Ok } else { ToolState::Failed };
                            *result = summary;
                        }
                    },
                );
            }
            UiEvent::ToolDiff { name, diff } => {
                self.tr.edit_where(
                    |b| matches!(b, Block::Tool { name: n, .. } if *n == name),
                    |b| {
                        if let Block::Tool { diff: d, .. } = b {
                            *d = Some(theme::strip_ansi(&diff));
                        }
                    },
                );
            }
            UiEvent::Notice(level, text) => {
                self.tr.close_open();
                self.tr.push(Block::Notice { level, text });
            }
            UiEvent::Status(s) => self.status_text = s,
            UiEvent::Approve { req, reply } => {
                // a dialog for a call that is waiting must be seen: whatever was open gives way
                self.overlay = None;
                if let Some(mut old) = self.approval.take() {
                    old.abandon();
                }
                self.approval = Some(ApprovalDialog::new(req, reply));
            }
            UiEvent::Ask { q, reply } => {
                self.overlay = None;
                if let Some(mut old) = self.ask.take() {
                    old.abandon();
                }
                self.ask = Some(AskDialog::new(q, reply));
            }
            UiEvent::Plan(items) => {
                if items.len() != self.plan.len() || items.iter().zip(&self.plan).any(|(a, b)| a.step != b.step || a.status != b.status) {
                    self.tr.close_open();
                    self.tr.push(Block::Plan { items: items.clone() });
                    self.plan = items;
                }
            }
            UiEvent::Shown(markdown) => {
                self.tr.close_open();
                self.tr.push(Block::Shown { markdown });
            }
            UiEvent::Page { title, address } => {
                self.page(title, address);
            }
            UiEvent::SteerRead(n) => {
                for text in self.steered.drain(..n.min(self.steered.len())).collect::<Vec<_>>() {
                    self.tr.edit_where(
                        |b| matches!(b, Block::User { queued: true, text: t } if *t == text),
                        |b| {
                            if let Block::User { queued, .. } = b {
                                *queued = false;
                            }
                        },
                    );
                }
            }
            UiEvent::ReplyEnd { meter, ok } => {
                self.tr.close_open();
                if meter.has_usage
                    && let Some(start) = self.reply_started
                {
                    let secs = start.elapsed().as_secs_f64();
                    if secs > 0.5 && meter.usage.output > 0 {
                        self.tokens_per_sec = Some(meter.usage.output as f64 / secs);
                    }
                }
                if self.snap.settings.ui.run_summary {
                    let mark = if ok { "" } else { "✕ " };
                    self.tr.push(Block::Summary { text: format!("{mark}{}", meter.line()) });
                }
            }
        }
    }

    // ---- keys ---------------------------------------------------------------------------------

    pub fn on_mouse(&mut self, kind: MouseEventKind) {
        match kind {
            MouseEventKind::ScrollUp => self.tr.scroll.up(3),
            MouseEventKind::ScrollDown => self.tr.scroll.down(3),
            _ => {}
        }
    }

    pub fn on_paste(&mut self, text: &str) -> Vec<Effect> {
        if let Some(a) = &mut self.approval {
            a.paste(text);
        } else if let Some(a) = &mut self.ask {
            a.paste(text);
        } else if let Some(o) = &mut self.overlay {
            o.paste(text);
        } else {
            self.hist_pos = None;
            self.ed.insert_str(text);
            return self.after_edit();
        }
        vec![]
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if !key_pressed(&key) {
            return vec![];
        }
        let fx = self.key(key);
        self.finish(fx)
    }

    fn key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        // Ctrl+C is the same everywhere: stop, and then leave
        if ctrl && key.code == KeyCode::Char('c') {
            return self.interrupt();
        }
        if let Some(a) = &mut self.approval {
            return match a.handle_key(key) {
                DialogOut::Stay => vec![],
                DialogOut::Answered(_) => {
                    self.approval = None;
                    vec![]
                }
                DialogOut::RejectAll => {
                    self.approval = None;
                    vec![Effect::CancelReply]
                }
            };
        }
        if let Some(a) = &mut self.ask {
            if let Some(_answer) = a.handle_key(key) {
                self.ask = None;
            }
            return vec![];
        }
        if self.overlay.is_some() {
            return self.overlay_key(key);
        }
        self.input_key(key)
    }

    /// Ctrl+C: stops what runs; a second one within a few seconds leaves.
    fn interrupt(&mut self) -> Vec<Effect> {
        if self.quit_armed() {
            self.quit = true;
            return vec![Effect::Quit];
        }
        if let Some(a) = &mut self.approval {
            // the call that waits is declined, and the reply stops
            let _ = a.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            self.approval = None;
        }
        if let Some(a) = &mut self.ask {
            a.abandon();
            self.ask = None;
        }
        if self.overlay.is_some() {
            self.overlay = None;
            return vec![];
        }
        self.quit_armed = Some(Instant::now());
        if self.busy() {
            self.say("Stopping… Press Ctrl+C again to quit");
            return vec![Effect::CancelReply];
        }
        if !self.ed.is_empty() {
            self.ed.clear();
            self.after_edit();
            self.say("Cleared the input. Press Ctrl+C again to quit");
        } else {
            self.say("Press Ctrl+C again to quit (or Ctrl+D)");
        }
        vec![]
    }

    fn overlay_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let out = {
            let Some(o) = self.overlay.as_mut() else { return vec![] };
            let ctx = Ctx {
                snap: &self.snap,
                busy: self.pending > 0,
                probes: &self.probes,
                remote: &self.remote,
                sessions: self.sessions.as_deref(),
                share: &self.share,
            };
            o.handle_key(key, &ctx)
        };
        self.apply_out(out)
    }

    fn apply_out(&mut self, out: Out) -> Vec<Effect> {
        let mut fx = vec![];
        if let Some(m) = out.message {
            self.say(m);
        }
        if let Some(o) = out.open {
            fx.extend(self.open(o));
        } else if out.close {
            self.overlay = None;
        }
        for e in out.effects {
            fx.extend(self.local(e));
        }
        if let Some(a) = out.action {
            fx.extend(self.palette_action(a));
        }
        fx
    }

    /// An effect from an overlay: the screen's own part of it, then the rest goes on.
    fn local(&mut self, e: Effect) -> Vec<Effect> {
        match e {
            Effect::SetMouse(on) => {
                self.mouse = on;
                vec![Effect::SetMouse(on)]
            }
            Effect::Resume(id) => {
                self.overlay = None;
                vec![Effect::Resume(id)]
            }
            Effect::RefetchModelLists => {
                self.probes.retain(|_, s| matches!(s, ProbeState::Pending));
                let fx = self.fetch_model_lists();
                self.refresh_overlay();
                fx
            }
            other => vec![other],
        }
    }

    fn ctx_open(&self, f: impl FnOnce(&Ctx) -> Overlay) -> Overlay {
        let ctx = Ctx {
            snap: &self.snap,
            busy: self.pending > 0,
            probes: &self.probes,
            remote: &self.remote,
            sessions: self.sessions.as_deref(),
            share: &self.share,
        };
        f(&ctx)
    }

    /// Opens an overlay; the ones that need data ask for it.
    fn open(&mut self, o: Overlay) -> Vec<Effect> {
        let fx = match &o {
            Overlay::Sessions(_) => vec![Effect::LoadSessions],
            Overlay::Share(_) => vec![Effect::ShareRefresh],
            Overlay::Model(_) => self.fetch_model_lists(),
            _ => vec![],
        };
        self.overlay = Some(o);
        self.refresh_overlay();
        fx
    }

    /// The model lists not read yet in this run, of every provider that has a key and a network address,
    /// so models never picked before show too. Each is asked for once per run (Ctrl+R in the model
    /// screen asks again).
    fn fetch_model_lists(&mut self) -> Vec<Effect> {
        let ids: Vec<String> = self
            .snap
            .providers
            .iter()
            .filter(|p| p.has_key && !p.local && !p.demo && !p.derived && !self.probes.contains_key(&p.id))
            .map(|p| p.id.clone())
            .collect();
        for id in &ids {
            self.probes.insert(id.clone(), ProbeState::Pending);
        }
        ids.into_iter().map(Effect::Probe).collect()
    }

    pub fn open_named(&mut self, name: &str) -> Vec<Effect> {
        let o = match name {
            "help" => Overlay::Help(overlays::Help::new()),
            "palette" => overlays::palette(&self.cmds),
            "model" => self.ctx_open(|c| Overlay::Model(ModelOverlay::new(c))),
            "provider" => self.ctx_open(|c| Overlay::Provider(ProviderOverlay::new(c))),
            "settings" => Overlay::Settings(SettingsOverlay::new()),
            "permissions" => overlays::permissions(&self.snap),
            "status" => overlays::status(&self.snap),
            "sessions" => {
                self.sessions = None;
                overlays::sessions(None)
            }
            "share" => overlays::share(&self.share),
            _ => return vec![],
        };
        self.open(o)
    }

    fn share_event(&mut self, e: ShareEvent) -> Vec<Effect> {
        match e {
            ShareEvent::State(s) => {
                self.share = s;
                self.refresh_overlay();
            }
            ShareEvent::Done(Ok(text)) => self.tr.push(Block::System { text }),
            ShareEvent::Done(Err(text)) => self.tr.push(Block::Notice { level: Level::Error, text }),
            ShareEvent::Pending { from, fingerprint, note } => {
                let note = if note.is_empty() { String::new() } else { format!(" \"{note}\"") };
                self.tr.push(Block::Notice {
                    level: Level::Info,
                    text: format!("Sharing request: {from} (key fingerprint {fingerprint}){note}. Review and answer it in /share"),
                });
                self.say(format!("Sharing request received: {from}"));
                return vec![Effect::ShareRefresh];
            }
            ShareEvent::Connection(on) => {
                self.share.connected = on;
                self.refresh_overlay();
            }
        }
        vec![]
    }

    pub fn refresh_overlay(&mut self) {
        let Some(o) = self.overlay.as_mut() else { return };
        let ctx = Ctx {
            snap: &self.snap,
            busy: self.pending > 0,
            probes: &self.probes,
            remote: &self.remote,
            sessions: self.sessions.as_deref(),
            share: &self.share,
        };
        o.refresh(&ctx);
    }

    fn palette_action(&mut self, a: PaletteAction) -> Vec<Effect> {
        match a {
            PaletteAction::Slash { name, takes_arg } => {
                if takes_arg {
                    self.ed.set_text(&format!("{name} "));
                    self.after_edit()
                } else {
                    self.run_slash(&name)
                }
            }
            PaletteAction::Sidebar => {
                self.sidebar = !self.sidebar;
                vec![]
            }
            PaletteAction::Expand => {
                self.expanded = !self.expanded;
                vec![]
            }
            PaletteAction::CycleMode => self.cycle_mode(),
            PaletteAction::Mouse => {
                let on = !self.mouse;
                self.mouse = on;
                vec![
                    Effect::SetSetting { key: "ui.mouse".into(), value: serde_json::Value::Bool(on), scope: Scope::User },
                    Effect::SetMouse(on),
                ]
            }
            PaletteAction::Settings(c) => {
                let o = self.ctx_open(|ctx| Overlay::Settings(SettingsOverlay::at(c, ctx)));
                self.open(o)
            }
            PaletteAction::Help => self.open_named("help"),
        }
    }

    fn cycle_mode(&mut self) -> Vec<Effect> {
        if self.busy() {
            self.say("The mode cannot be changed while a reply is running");
            return vec![];
        }
        let next = next_mode(self.snap.mode);
        self.say(format!("Approval mode → {}", commands::mode_text(next)));
        vec![Effect::SetMode(next)]
    }

    /// Ctrl+T: the next step of `/effort` (off → low → medium → high → max → off), for this run.
    fn cycle_effort(&mut self) -> Vec<Effect> {
        if self.busy() {
            self.say("The effort cannot be changed while a reply is running");
            return vec![];
        }
        let now = crate::effort::level(self.snap.settings.thinking, self.snap.settings.effort);
        let next = crate::effort::next(now);
        // shown at once; the worker's next snapshot keeps it
        crate::effort::set(&mut self.snap.settings, next);
        self.say(format!("Effort → {next}"));
        vec![Effect::SetEffort(next)]
    }

    // ---- the input ----------------------------------------------------------------------------

    fn input_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        // the popup comes first for the keys it uses
        if self.popup.is_some()
            && let Some(fx) = self.popup_key(key)
        {
            return fx;
        }
        let w = self.input_width.max(8);
        let mut edited = false;
        match key.code {
            KeyCode::Enter if alt || shift => {
                self.ed.insert_char('\n');
                edited = true;
            }
            KeyCode::Enter => return self.enter(),
            KeyCode::Esc => {
                if self.busy() {
                    return vec![Effect::CancelReply];
                }
                self.popup_off_for = Some(self.ed.text().to_string());
                self.popup = None;
                return vec![];
            }
            KeyCode::BackTab => return self.cycle_mode(),
            KeyCode::F(2) => return self.recent_model(),
            KeyCode::PageUp => {
                let n = self.view_height.saturating_sub(2).max(1);
                self.tr.scroll.up(n);
                return vec![];
            }
            KeyCode::PageDown => {
                let n = self.view_height.saturating_sub(2).max(1);
                self.tr.scroll.down(n);
                return vec![];
            }
            KeyCode::Home if ctrl => {
                self.tr.scroll.to_top();
                return vec![];
            }
            KeyCode::End if ctrl => {
                self.tr.scroll.to_bottom();
                return vec![];
            }
            KeyCode::Home if self.ed.is_empty() => {
                self.tr.scroll.to_top();
                return vec![];
            }
            KeyCode::End if self.ed.is_empty() => {
                self.tr.scroll.to_bottom();
                return vec![];
            }
            KeyCode::Up if ctrl => {
                self.tr.scroll.up(1);
                return vec![];
            }
            KeyCode::Down if ctrl => {
                self.tr.scroll.down(1);
                return vec![];
            }
            KeyCode::Up => {
                if !self.ed.move_vertical(w, false) {
                    self.history_prev();
                }
            }
            KeyCode::Down => {
                if !self.ed.move_vertical(w, true) {
                    self.history_next();
                }
            }
            KeyCode::Left if ctrl || alt => self.ed.word_left(),
            KeyCode::Right if ctrl || alt => self.ed.word_right(),
            KeyCode::Left => self.ed.left(),
            KeyCode::Right => self.ed.right(),
            KeyCode::Home => self.ed.home(),
            KeyCode::End => self.ed.end(),
            KeyCode::Backspace if ctrl || alt => {
                self.ed.delete_word_back();
                edited = true;
            }
            KeyCode::Backspace => {
                self.ed.backspace();
                edited = true;
            }
            KeyCode::Delete => {
                self.ed.delete();
                edited = true;
            }
            KeyCode::Char(c) if ctrl => match c {
                'j' => {
                    self.ed.insert_char('\n');
                    edited = true;
                }
                'd' => {
                    if self.ed.is_empty() && !self.busy() {
                        self.quit = true;
                        return vec![Effect::Quit];
                    }
                    self.ed.delete();
                    edited = true;
                }
                'b' => {
                    self.sidebar = !self.sidebar;
                    return vec![];
                }
                'o' => {
                    self.expanded = !self.expanded;
                    return vec![];
                }
                'p' => return self.open_named("palette"),
                'l' => return self.open_named("model"),
                't' => return self.cycle_effort(),
                'a' => self.ed.home(),
                'e' => self.ed.end(),
                'w' => {
                    self.ed.delete_word_back();
                    edited = true;
                }
                'u' => {
                    self.ed.kill_to_start();
                    edited = true;
                }
                'k' => {
                    self.ed.kill_to_end();
                    edited = true;
                }
                'h' => {
                    self.ed.backspace();
                    edited = true;
                }
                _ => {}
            },
            KeyCode::Char(c) if alt => match c {
                'b' => self.ed.word_left(),
                'f' => self.ed.word_right(),
                _ => {}
            },
            KeyCode::Char('?') if self.ed.is_empty() => return self.open_named("help"),
            KeyCode::Char(c) => {
                if !c.is_control() {
                    self.ed.insert_char(c);
                    edited = true;
                }
            }
            KeyCode::Tab => {}
            _ => {}
        }
        if edited {
            self.hist_pos = None;
            return self.after_edit();
        }
        vec![]
    }

    fn recent_model(&mut self) -> Vec<Effect> {
        if self.busy() {
            self.say("The model cannot be changed while a reply is running");
            return vec![];
        }
        let current = &self.snap.model;
        match self.snap.recent_models.iter().find(|m| *m != current) {
            Some(m) => {
                let m = m.clone();
                self.say(format!("Model → {m}"));
                vec![Effect::SetModel { model: m, save: false }]
            }
            None => {
                self.say("No recent model to switch to (choose one with Ctrl+L)");
                vec![]
            }
        }
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let at = match self.hist_pos {
            None => {
                self.hist_draft = self.ed.text().to_string();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.hist_pos = Some(at);
        let t = self.history[at].clone();
        self.ed.set_text(&t);
        self.after_edit_quiet();
    }

    fn history_next(&mut self) {
        let Some(i) = self.hist_pos else { return };
        if i + 1 >= self.history.len() {
            self.hist_pos = None;
            let d = std::mem::take(&mut self.hist_draft);
            self.ed.set_text(&d);
        } else {
            self.hist_pos = Some(i + 1);
            let t = self.history[i + 1].clone();
            self.ed.set_text(&t);
        }
        self.after_edit_quiet();
    }

    fn remember(&mut self, text: &str) {
        if self.history.last().is_none_or(|l| l != text) {
            self.history.push(text.to_string());
            if self.history.len() > HISTORY_MAX {
                self.history.remove(0);
            }
        }
        self.hist_pos = None;
    }

    /// Enter: a trailing backslash continues the line; otherwise the input is sent.
    fn enter(&mut self) -> Vec<Effect> {
        if self.ed.cursor() == self.ed.text().len()
            && let Some(rest) = self.ed.text().strip_suffix('\\')
        {
            let t = format!("{rest}\n");
            self.ed.set_text(&t);
            return self.after_edit();
        }
        // a popup row picked with Enter was handled by the popup; this is the plain input
        let text = self.ed.text().trim().to_string();
        if text.is_empty() {
            return vec![];
        }
        self.ed.clear();
        self.popup = None;
        self.popup_off_for = None;
        self.remember(&text);
        self.tr.scroll.to_bottom();
        self.quit_armed = None;
        if let Some(cmd) = text.strip_prefix('!') {
            let cmd = cmd.trim();
            if cmd.is_empty() {
                return vec![];
            }
            if self.busy() {
                self.say("The shell cannot be used while a reply is running");
                self.ed.set_text(&text);
                return vec![];
            }
            self.tr.push(Block::User { text: format!("! {cmd}"), queued: false });
            return vec![Effect::Shell(cmd.to_string())];
        }
        if text.starts_with('/') && !text.contains('\n') {
            return self.run_slash(&text);
        }
        if self.busy() && self.replying {
            return self.steer_message(text);
        }
        if self.busy() {
            return self.queue_message(text);
        }
        self.send_now(text, false)
    }

    /// A message for the reply that runs: the model reads it at the next break between tool rounds (or
    /// before the reply would end); until then it shows as waiting.
    fn steer_message(&mut self, text: String) -> Vec<Effect> {
        if self.steered.len() + self.queue.len() >= QUEUE_MAX {
            self.say("Too many messages are waiting");
            self.ed.set_text(&text);
            return vec![];
        }
        self.tr.close_open();
        self.tr.push(Block::User { text: text.clone(), queued: true });
        self.steered.push(text.clone());
        self.say("Sent to the reply: the model reads it at the next break");
        vec![Effect::Steer(text)]
    }

    fn queue_message(&mut self, text: String) -> Vec<Effect> {
        if self.queue.len() >= QUEUE_MAX {
            self.say("The queue is full");
            self.ed.set_text(&text);
            return vec![];
        }
        self.tr.push(Block::User { text: text.clone(), queued: true });
        self.queue.push(text);
        self.say(format!("Queued (queued: {}). Sent after the reply · it cannot interrupt the reply", self.queue.len()));
        vec![]
    }

    /// Sends a message now. [was_queued]: its line is already in the conversation, marked as waiting.
    fn send_now(&mut self, text: String, was_queued: bool) -> Vec<Effect> {
        if was_queued {
            // the first waiting line is the one being sent
            let text2 = text.clone();
            self.tr.edit_where(
                move |b| matches!(b, Block::User { queued: true, text: t } if *t == text2),
                |b| {
                    if let Block::User { queued, .. } = b {
                        *queued = false;
                    }
                },
            );
        } else {
            self.tr.push(Block::User { text: text.clone(), queued: false });
        }
        self.reply_started = Some(Instant::now());
        self.streamed_chars = 0;
        vec![Effect::Send(text)]
    }

    // ---- slash commands -----------------------------------------------------------------------

    /// Commands that only open a screen work while a reply runs; the rest wait for the reply.
    pub fn run_slash(&mut self, text: &str) -> Vec<Effect> {
        let (name, arg) = text.split_once(char::is_whitespace).map_or((text, ""), |(a, b)| (a, b.trim()));
        match (name, arg.is_empty()) {
            ("/help", _) => return self.open_named("help"),
            ("/model", true) => return self.open_named("model"),
            ("/provider", _) => return self.open_named("provider"),
            ("/settings", true) => return self.open_named("settings"),
            ("/permissions", _) => return self.open_named("permissions"),
            ("/status", _) => return self.open_named("status"),
            ("/sessions", true) => return self.open_named("sessions"),
            // with no id, every session to pick from (the app's too), not just this folder's newest
            ("/resume", true) => return self.open_named("sessions"),
            ("/share", true) => return self.open_named("share"),
            ("/share", false) => {
                return match arg {
                    "serve" => vec![Effect::ShareServe(true)],
                    "stop" => vec![Effect::ShareServe(false)],
                    _ => {
                        self.say("Usage: /share (screen) · /share serve (run the agent) · /share stop (stop it)");
                        vec![]
                    }
                };
            }
            ("/sidebar", _) => {
                self.sidebar = !self.sidebar;
                return vec![];
            }
            ("/copy", _) => return self.copy(arg),
            ("/exit" | "/quit", _) => {
                self.quit = true;
                return vec![Effect::Quit];
            }
            _ => {}
        }
        if self.busy() {
            self.say("Not available while a reply is running (stop it with Esc first)");
            self.ed.set_text(text);
            return vec![];
        }
        match name {
            // the reply written again takes the place of the last one on the screen
            "/retry" => self.drop_last_reply(),
            // the reply goes on below what it wrote
            "/continue" => {}
            _ => self.tr.push(Block::User { text: text.to_string(), queued: false }),
        }
        vec![Effect::Slash(text.to_string())]
    }

    /// `/copy [n]`: the last reply on the screen, or its nth code block, to the clipboard.
    fn copy(&mut self, arg: &str) -> Vec<Effect> {
        let reply = self.tr.blocks().filter_map(|b| if let Block::Assistant { text, .. } = b { Some(text.as_str()) } else { None }).last();
        match crate::clip::pick(reply.unwrap_or(""), arg) {
            Ok((text, said)) => {
                self.say(said);
                vec![Effect::Copy(crate::clip::osc52(&text))]
            }
            Err(e) => {
                self.say(e);
                vec![]
            }
        }
    }

    /// Takes everything after the last message the user wrote off the screen.
    fn drop_last_reply(&mut self) {
        let blocks: Vec<&Block> = self.tr.blocks().collect();
        let Some(at) = blocks.iter().rposition(|b| matches!(b, Block::User { queued: false, text } if !text.starts_with('/'))) else {
            return;
        };
        let seen = std::cell::Cell::new(0usize);
        self.tr.retain(|_| {
            let i = seen.get();
            seen.set(i + 1);
            i <= at
        });
    }

    // ---- popups -------------------------------------------------------------------------------

    fn after_edit_quiet(&mut self) {
        self.popup_off_for = None;
        self.popup = None;
    }

    /// The input changed: the popup follows it. May ask for the file list.
    pub fn after_edit(&mut self) -> Vec<Effect> {
        let fx = self.update_popup();
        self.finish(fx)
    }

    fn update_popup(&mut self) -> Vec<Effect> {
        let text = self.ed.text().to_string();
        if self.popup_off_for.as_deref().is_some_and(|t| t != text) {
            self.popup_off_for = None;
        }
        if self.popup_off_for.is_some() || text.starts_with('!') {
            self.popup = None;
            return vec![];
        }
        let keep = self.popup.as_ref().map(|p| (p.kind, p.selected));
        // a command: the first word of the input
        if text.starts_with('/') && !text.contains(char::is_whitespace) && self.ed.cursor() == text.len() {
            let q = &text[1..];
            let mut scored: Vec<(i32, usize, &CmdInfo)> = self
                .cmds
                .iter()
                .enumerate()
                .filter_map(|(i, c)| fuzzy(q, c.name.trim_start_matches('/')).map(|(s, _)| (s, i, c)))
                .collect();
            // names that start with what was typed come first, then by score, then in catalogue order
            let lead = |c: &CmdInfo| c.name.trim_start_matches('/').to_lowercase().starts_with(&q.to_lowercase());
            scored.sort_by(|a, b| lead(b.2).cmp(&lead(a.2)).then(b.0.cmp(&a.0)).then(a.1.cmp(&b.1)));
            let items: Vec<PopupItem> = scored
                .into_iter()
                .map(|(_, _, c)| PopupItem {
                    insert: c.name.clone(),
                    label: c.name.clone(),
                    detail: c.desc.clone(),
                    takes_arg: c.takes_arg,
                })
                .collect();
            self.popup = (!items.is_empty()).then_some(Popup { kind: PopupKind::Slash, items, selected: 0 });
            return vec![];
        }
        if let Some((_, q)) = self.ed.at_token() {
            let q = q.to_string();
            let Some(files) = &self.files else {
                self.popup = None;
                if !self.files_asked {
                    self.files_asked = true;
                    return vec![Effect::LoadFiles];
                }
                return vec![];
            };
            let mut scored: Vec<(i32, &String)> = files.iter().filter_map(|f| fuzzy(&q, f).map(|(s, _)| (s, f))).collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len())));
            let items: Vec<PopupItem> = scored
                .into_iter()
                .take(200)
                .map(|(_, f)| PopupItem { insert: format!("@{f}"), label: f.clone(), detail: String::new(), takes_arg: false })
                .collect();
            let selected = keep.filter(|(k, _)| *k == PopupKind::File).map_or(0, |(_, s)| s);
            self.popup = (!items.is_empty()).then(|| {
                let selected = selected.min(items.len() - 1);
                Popup { kind: PopupKind::File, items, selected }
            });
            return vec![];
        }
        self.popup = None;
        vec![]
    }

    /// Keys the popup takes; None when the key is not the popup's.
    fn popup_key(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let p = self.popup.as_mut()?;
        match key.code {
            KeyCode::Up if !ctrl => {
                p.selected = if p.selected == 0 { p.items.len() - 1 } else { p.selected - 1 };
                Some(vec![])
            }
            KeyCode::Down if !ctrl => {
                p.selected = (p.selected + 1) % p.items.len();
                Some(vec![])
            }
            KeyCode::Esc => {
                self.popup_off_for = Some(self.ed.text().to_string());
                self.popup = None;
                Some(vec![])
            }
            KeyCode::Tab => Some(self.accept_popup(false)),
            KeyCode::Enter if !alt && !shift => Some(self.accept_popup(true)),
            _ => None,
        }
    }

    fn accept_popup(&mut self, enter: bool) -> Vec<Effect> {
        let Some(p) = self.popup.take() else { return vec![] };
        let Some(item) = p.items.get(p.selected).cloned() else { return vec![] };
        match p.kind {
            PopupKind::Slash => {
                if enter && !item.takes_arg {
                    // the command typed in full, or picked: run it
                    self.ed.clear();
                    self.remember(&item.insert);
                    return self.run_slash(&item.insert);
                }
                self.ed.set_text(&format!("{} ", item.insert));
                self.popup_off_for = None;
                self.after_edit()
            }
            PopupKind::File => {
                self.ed.replace_at_token(&format!("{} ", item.insert));
                self.popup_off_for = None;
                self.after_edit()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::ToolKind;
    use crate::theme::Theme;
    use crate::tui::bridge::Reply;
    use crate::ui::{Approval, ApprovalRequest};

    pub fn app() -> App {
        let mut a = App::new(Styles::new(Theme::plain()), false);
        a.on_event(AppEvent::Snapshot(Box::default()));
        a
    }

    fn k(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn opening_the_model_list_reads_each_keyed_list_once() {
        use crate::tui::bridge::{ProviderInfo, Snapshot};
        let mut a = App::new(Styles::new(Theme::plain()), false);
        let p = |id: &str, has_key: bool, local: bool, derived: bool| ProviderInfo {
            id: id.into(),
            key_id: if derived { "cf".into() } else { id.into() },
            has_key,
            local,
            derived,
            ..ProviderInfo::default()
        };
        let snap = Snapshot {
            providers: vec![
                p("cf", true, false, false),
                p("cf--openai", true, false, true),
                p("nokey", false, false, false),
                p("ollama", true, true, false),
            ],
            ..Snapshot::default()
        };
        a.on_event(AppEvent::Snapshot(Box::new(snap)));
        let fx = a.open_named("model");
        assert_eq!(fx, vec![Effect::Probe("cf".into())]);
        a.overlay = None;
        assert!(a.open_named("model").is_empty(), "read once per run");
        // Ctrl+R in the model screen reads the lists again (one still being read is not asked twice)
        a.probes.insert("cf".into(), ProbeState::Ok { millis: 1, count: 2 });
        let fx = a.on_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert_eq!(fx, vec![Effect::Probe("cf".into())]);
        assert!(matches!(a.probes.get("cf"), Some(ProbeState::Pending)));
        assert!(a.on_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)).is_empty());
    }

    #[test]
    fn ctrl_t_goes_through_the_effort_steps() {
        let mut a = App::new(Styles::new(Theme::plain()), false);
        a.snap.settings.thinking = true;
        a.snap.settings.effort = 0.6;
        let ctrl_t = || KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
        assert_eq!(a.on_key(ctrl_t()), vec![Effect::SetEffort("max")]);
        a.pending = 0;
        assert_eq!(a.on_key(ctrl_t()), vec![Effect::SetEffort("off")]);
        a.pending = 0;
        assert_eq!(a.on_key(ctrl_t()), vec![Effect::SetEffort("low")]);
        a.pending = 0;
        assert_eq!(a.on_key(ctrl_t()), vec![Effect::SetEffort("medium")]);
        assert!(a.message().unwrap().contains("Effort → medium"));
        // not while a reply runs
        a.pending = 1;
        assert!(a.on_key(ctrl_t()).is_empty());
    }

    #[test]
    fn an_installed_update_starts_again_only_once_nothing_runs() {
        let mut a = App::new(Styles::new(Theme::plain()), false);
        // the /update job is still counted
        a.pending = 1;
        a.on_event(AppEvent::UpdateInstalled("/bin/ainum".into()));
        assert!(!a.quit && a.restart.is_none());
        // text being typed is not thrown away
        type_text(&mut a, "half");
        a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: false });
        assert!(!a.quit, "waits for the input to be empty");
        a.ed.clear();
        a.after_edit();
        a.on_event(AppEvent::System("tick".into()));
        assert!(a.quit);
        assert_eq!(a.restart.as_deref(), Some(std::path::Path::new("/bin/ainum")));
    }

    fn ch(c: char) -> KeyEvent {
        k(KeyCode::Char(c))
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn type_text(a: &mut App, s: &str) -> Vec<Effect> {
        s.chars().flat_map(|c| a.on_key(ch(c))).collect()
    }

    fn request(kind: ToolKind) -> ApprovalRequest {
        ApprovalRequest {
            tool: "run_command".into(),
            title: "$ touch b.txt".into(),
            detail: String::new(),
            reason: String::new(),
            can_remember: false,
            kind,
            outside: false,
            secret: false,
            always: None,
        }
    }

    fn ask_for_approval(a: &mut App) -> std::sync::mpsc::Receiver<Approval> {
        let (tx, rx) = std::sync::mpsc::channel();
        a.on_ui(UiEvent::Approve { req: request(ToolKind::Command), reply: Reply(tx) });
        rx
    }

    #[test]
    fn a_saved_approval_is_removed_from_the_permissions_screen() {
        let mut a = app();
        a.snap.saved = vec!["run_command(cargo test)".into()];
        a.open_named("permissions");
        // four modes, then allow / ask / deny (none), then what was saved
        for _ in 0..7 {
            a.on_key(k(KeyCode::Down));
        }
        assert_eq!(a.on_key(k(KeyCode::Enter)), vec![Effect::RemoveSaved("run_command(cargo test)".into())]);
        assert!(a.busy(), "the worker writes the file");
    }

    #[test]
    fn retry_replaces_the_last_reply_and_continue_goes_on_below_it() {
        let mut a = app();
        type_text(&mut a, "tell a story");
        a.on_key(k(KeyCode::Enter));
        a.on_ui(UiEvent::Text("Once upon".into()));
        a.on_event(AppEvent::JobDone { end: JobEnd::Cancelled, reply: true });
        let fx = a.submit_text("/continue");
        assert_eq!(fx, vec![Effect::Slash("/continue".into())]);
        assert!(a.tr.blocks().any(|b| matches!(b, Block::Assistant { text, .. } if text == "Once upon")), "kept");
        assert!(!a.tr.blocks().any(|b| matches!(b, Block::User { text, .. } if text == "/continue")));
        a.on_ui(UiEvent::Text(" a time".into()));
        a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: true });
        assert_eq!(a.submit_text("/retry"), vec![Effect::Slash("/retry".into())]);
        assert!(matches!(a.tr.last(), Some(Block::User { text, .. }) if text == "tell a story"), "the old reply is gone");
        assert!(a.busy());
        // not while a reply runs
        assert!(a.submit_text("/retry").is_empty());
        assert_eq!(a.ed.text(), "/retry");
    }

    #[test]
    fn resume_without_an_id_opens_the_list_of_every_session() {
        let mut a = app();
        let fx = a.run_slash("/resume");
        assert_eq!(fx, vec![Effect::LoadSessions]);
        assert!(matches!(a.overlay, Some(Overlay::Sessions(_))));
    }

    #[test]
    fn enter_sends_and_the_reply_makes_the_app_busy() {
        let mut a = app();
        assert!(type_text(&mut a, "hello").is_empty());
        let fx = a.on_key(k(KeyCode::Enter));
        assert_eq!(fx, vec![Effect::Send("hello".into())]);
        assert!(a.busy() && a.ed.is_empty());
        assert!(a.tr.blocks().any(|b| matches!(b, Block::User { text, queued: false } if text == "hello")));
        assert!(a.on_key(k(KeyCode::Enter)).is_empty(), "an empty input sends nothing");
    }

    #[test]
    fn enter_while_a_reply_runs_queues_the_message_and_sends_it_after() {
        let mut a = app();
        type_text(&mut a, "one");
        a.on_key(k(KeyCode::Enter));
        type_text(&mut a, "two");
        let fx = a.on_key(k(KeyCode::Enter));
        assert!(fx.is_empty(), "queued, not sent: {fx:?}");
        assert_eq!(a.queue, vec!["two".to_string()]);
        assert!(a.tr.blocks().any(|b| matches!(b, Block::User { queued: true, .. })));
        assert!(a.message().unwrap().contains("Queued"));
        let fx = a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: true });
        assert_eq!(fx, vec![Effect::Send("two".into())]);
        assert!(a.busy() && a.queue.is_empty());
        assert!(a.tr.blocks().all(|b| !matches!(b, Block::User { queued: true, .. })));
    }

    #[test]
    fn enter_while_the_model_replies_reaches_it_at_the_next_break() {
        let mut a = app();
        type_text(&mut a, "build it");
        a.on_key(k(KeyCode::Enter));
        a.on_ui(UiEvent::ReplyStart);
        type_text(&mut a, "use sqlite");
        assert_eq!(a.on_key(k(KeyCode::Enter)), vec![Effect::Steer("use sqlite".into())]);
        assert_eq!(a.pending, 1, "no new job");
        assert!(a.tr.blocks().any(|b| matches!(b, Block::User { text, queued: true } if text == "use sqlite")));
        assert!(a.message().unwrap().contains("next break"));
        // the model read it: it is no longer waiting
        a.on_ui(UiEvent::SteerRead(1));
        assert!(a.steered.is_empty());
        assert!(a.tr.blocks().any(|b| matches!(b, Block::User { text, queued: false } if text == "use sqlite")));
        a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: true });
        assert!(a.ed.is_empty() && !a.replying);
        // one the model never read goes back into the input when the reply stops
        type_text(&mut a, "again");
        a.on_key(k(KeyCode::Enter));
        a.on_ui(UiEvent::ReplyStart);
        type_text(&mut a, "not read");
        a.on_key(k(KeyCode::Enter));
        a.on_event(AppEvent::JobDone { end: JobEnd::Cancelled, reply: true });
        assert_eq!(a.ed.text(), "not read");
        assert!(a.tr.blocks().all(|b| !matches!(b, Block::User { queued: true, .. })));
    }

    #[test]
    fn the_terminal_is_told_when_a_reply_ends_fails_or_waits_as_the_setting_says() {
        let mut a = app();
        assert!(a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: true }).is_empty(), "off by default");
        a.snap.settings.ui.notify = crate::settings_spec::NotifyStyle::Bell;
        a.pending = 1;
        assert_eq!(a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: true }), vec![Effect::Notify("\x07".into())]);
        a.pending = 1;
        assert_eq!(a.on_event(AppEvent::JobDone { end: JobEnd::Failed, reply: true }), vec![Effect::Notify("\x07".into())]);
        a.pending = 1;
        assert!(a.on_event(AppEvent::JobDone { end: JobEnd::Cancelled, reply: true }).is_empty(), "the user stopped it");
        a.pending = 1;
        assert!(a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: false }).is_empty(), "a command is no reply");
        a.snap.settings.ui.notify = crate::settings_spec::NotifyStyle::Osc9;
        let (tx, _rx) = std::sync::mpsc::channel();
        let fx = a.on_event(AppEvent::Ui(UiEvent::Approve { req: request(ToolKind::Command), reply: Reply(tx) }));
        assert_eq!(fx, vec![Effect::Notify("\x1b]9;AInum: Waiting for your approval: $ touch b.txt\x07".into())]);
        a.snap.settings.ui.notify_needs_you = false;
        let (tx, _rx) = std::sync::mpsc::channel();
        let q = crate::ui::Question::new("Which?", vec![]);
        assert!(a.on_event(AppEvent::Ui(UiEvent::Ask { q, reply: Reply(tx) })).is_empty());
    }

    #[test]
    fn copy_puts_the_last_reply_or_a_code_block_on_the_clipboard() {
        let mut a = app();
        assert!(a.submit_text("/copy").is_empty());
        assert!(a.message().unwrap().contains("no reply"));
        a.tr.push(Block::Assistant { text: "old".into(), streaming: false });
        a.tr.push(Block::Assistant { text: "run:\n```sh\nls\n```".into(), streaming: false });
        assert_eq!(a.submit_text("/copy 1"), vec![Effect::Copy(crate::clip::osc52("ls"))]);
        assert!(a.message().unwrap().contains("Copied code block 1"));
        assert_eq!(a.submit_text("/copy"), vec![Effect::Copy(crate::clip::osc52("run:\n```sh\nls\n```"))]);
        assert!(!a.busy(), "no job");
    }

    #[test]
    fn a_shown_page_says_its_address_and_opens_when_the_setting_says_so() {
        let mut a = app();
        let page = |a: &mut App| {
            a.on_event(AppEvent::Ui(UiEvent::Page { title: "Chart".into(), address: "file:///s/pages/001-Chart.html".into() }))
        };
        assert!(page(&mut a).is_empty());
        assert!(
            a.tr.blocks().any(|b| matches!(b, Block::Notice { text, .. } if text.starts_with("Chart: file:///s/pages/001-Chart.html")))
        );
        a.snap.settings.ui.open_pages = true;
        assert_eq!(page(&mut a), vec![Effect::Open("file:///s/pages/001-Chart.html".into())]);
    }

    #[test]
    fn stopping_a_reply_gives_the_queued_messages_back_to_the_input() {
        let mut a = app();
        type_text(&mut a, "one");
        a.on_key(k(KeyCode::Enter));
        type_text(&mut a, "two");
        a.on_key(k(KeyCode::Enter));
        assert_eq!(a.on_key(k(KeyCode::Esc)), vec![Effect::CancelReply]);
        let fx = a.on_event(AppEvent::JobDone { end: JobEnd::Cancelled, reply: true });
        assert!(fx.is_empty());
        assert_eq!(a.ed.text(), "two");
        assert!(a.queue.is_empty() && !a.busy());
        assert!(a.tr.blocks().all(|b| !matches!(b, Block::User { queued: true, .. })));
    }

    #[test]
    fn ctrl_c_stops_the_reply_then_a_second_one_quits() {
        let mut a = app();
        type_text(&mut a, "go");
        a.on_key(k(KeyCode::Enter));
        assert_eq!(a.on_key(ctrl('c')), vec![Effect::CancelReply]);
        assert!(!a.quit);
        assert_eq!(a.on_key(ctrl('c')), vec![Effect::Quit]);
        assert!(a.quit);
    }

    #[test]
    fn ctrl_c_when_idle_clears_the_input_and_then_asks_for_a_second_one() {
        let mut a = app();
        type_text(&mut a, "draft");
        assert!(a.on_key(ctrl('c')).is_empty());
        assert!(a.ed.is_empty() && !a.quit);
        assert_eq!(a.on_key(ctrl('c')), vec![Effect::Quit]);
        let mut b = app();
        assert!(b.on_key(ctrl('c')).is_empty());
        assert!(b.message().unwrap().contains("Ctrl+C"));
        assert_eq!(b.on_key(ctrl('d')), vec![Effect::Quit], "Ctrl+D on an empty input");
        let mut c = app();
        type_text(&mut c, "x");
        assert!(c.on_key(ctrl('d')).is_empty(), "Ctrl+D with text does not quit");
    }

    #[test]
    fn plain_letters_always_go_into_the_input() {
        // keys other apps bind to letters are text here (input methods compose with them)
        let mut a = app();
        type_text(&mut a, "qyns?jk/!@");
        assert_eq!(a.ed.text(), "qyns?jk/!@");
        assert!(a.overlay.is_none() && a.approval.is_none());
        // a question mark on an empty input is the key list
        let mut b = app();
        b.on_key(ch('?'));
        assert!(matches!(b.overlay, Some(Overlay::Help(_))));
        b.on_key(k(KeyCode::Esc));
        assert!(b.overlay.is_none());
    }

    #[test]
    fn alt_enter_ctrl_j_and_a_trailing_backslash_make_new_lines() {
        let mut a = app();
        type_text(&mut a, "a");
        a.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
        type_text(&mut a, "b");
        a.on_key(ctrl('j'));
        type_text(&mut a, "c\\");
        assert!(a.on_key(k(KeyCode::Enter)).is_empty());
        type_text(&mut a, "d");
        assert_eq!(a.ed.text(), "a\nb\nc\nd");
        assert_eq!(a.on_key(k(KeyCode::Enter)), vec![Effect::Send("a\nb\nc\nd".into())]);
    }

    #[test]
    fn shift_tab_cycles_the_approval_mode_without_yolo() {
        let mut a = app();
        assert_eq!(a.on_key(k(KeyCode::BackTab)), vec![Effect::SetMode(PermissionMode::AutoEdit)]);
        a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: false });
        let snap = Snapshot { mode: PermissionMode::Plan, ..Snapshot::default() };
        a.on_event(AppEvent::Snapshot(Box::new(snap)));
        assert_eq!(a.on_key(k(KeyCode::BackTab)), vec![Effect::SetMode(PermissionMode::Ask)]);
        a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: false });
        assert_eq!(next_mode(PermissionMode::Yolo), PermissionMode::Ask);
        // not while a reply runs
        type_text(&mut a, "x");
        a.on_key(k(KeyCode::Enter));
        assert!(a.on_key(k(KeyCode::BackTab)).is_empty());
        assert!(a.message().unwrap().contains("while a reply is running"));
    }

    #[test]
    fn only_one_command_lists_and_switches_models() {
        // `/model` alone opens the list; no second command starts with the same word
        let a = app();
        let names: Vec<&str> = a.cmds.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"/model"));
        assert!(!names.iter().any(|n| n.starts_with("/model") && *n != "/model"), "{names:?}");
    }

    #[test]
    fn the_slash_popup_filters_completes_and_runs() {
        let mut a = app();
        type_text(&mut a, "/mod");
        let p = a.popup.as_ref().expect("popup");
        assert_eq!(p.kind, PopupKind::Slash);
        assert!(p.items.iter().any(|i| i.label == "/model") && p.items.iter().any(|i| i.label == "/mode"));
        // Tab completes with a space; /model alone would open the picker, with an argument it is a command
        a.on_key(k(KeyCode::Tab));
        assert!(a.ed.text().starts_with("/mode"));
        assert!(a.ed.text().ends_with(' '));
        a.ed.clear();
        a.after_edit();
        type_text(&mut a, "/status");
        a.on_key(k(KeyCode::Enter));
        assert!(matches!(a.overlay, Some(Overlay::Status(_))), "a picker command opens its screen");
        assert!(a.ed.is_empty());
        // Esc closes the popup and the text stays
        a.on_key(k(KeyCode::Esc));
        type_text(&mut a, "/he");
        assert!(a.popup.is_some());
        a.on_key(k(KeyCode::Esc));
        assert!(a.popup.is_none() && a.ed.text() == "/he");
    }

    #[test]
    fn slash_commands_that_change_things_wait_for_the_reply() {
        let mut a = app();
        type_text(&mut a, "/new");
        // the popup is open: Enter on the exact match runs it
        let fx = a.on_key(k(KeyCode::Enter));
        assert_eq!(fx, vec![Effect::Slash("/new".into())]);
        type_text(&mut a, "/compact");
        let fx = a.on_key(k(KeyCode::Enter));
        assert!(fx.is_empty(), "busy: refused");
        assert!(a.message().unwrap().contains("while a reply is running"));
        assert_eq!(a.ed.text(), "/compact", "the text is kept");
        // opening a screen is fine while busy
        a.ed.clear();
        a.after_edit();
        type_text(&mut a, "/status");
        a.on_key(k(KeyCode::Enter));
        assert!(a.overlay.is_some());
    }

    #[test]
    fn a_bang_runs_a_shell_command_and_the_at_sign_picks_files() {
        let mut a = app();
        type_text(&mut a, "!ls -l");
        assert_eq!(a.on_key(k(KeyCode::Enter)), vec![Effect::Shell("ls -l".into())]);
        let mut b = app();
        let fx = type_text(&mut b, "see @sr");
        assert_eq!(fx, vec![Effect::LoadFiles], "the file list is asked for once");
        b.on_event(AppEvent::Files(vec!["README.md".into(), "src/main.rs".into(), "src/lib.rs".into()]));
        let p = b.popup.as_ref().expect("file popup");
        assert_eq!(p.kind, PopupKind::File);
        assert!(p.items[0].label.starts_with("src/"));
        b.on_key(k(KeyCode::Tab));
        assert!(b.ed.text().starts_with("see @src/"), "{}", b.ed.text());
        assert!(b.popup.is_none() || b.ed.at_token().is_none());
    }

    #[test]
    fn history_with_up_and_down_keeps_the_draft() {
        let mut a = app();
        for t in ["first", "second"] {
            type_text(&mut a, t);
            a.on_key(k(KeyCode::Enter));
            a.on_event(AppEvent::JobDone { end: JobEnd::Done, reply: true });
        }
        type_text(&mut a, "draft");
        a.on_key(k(KeyCode::Up));
        assert_eq!(a.ed.text(), "second");
        a.on_key(k(KeyCode::Up));
        assert_eq!(a.ed.text(), "first");
        a.on_key(k(KeyCode::Down));
        a.on_key(k(KeyCode::Down));
        assert_eq!(a.ed.text(), "draft");
    }

    #[test]
    fn approval_keys_answer_the_waiting_call() {
        let mut a = app();
        let rx = ask_for_approval(&mut a);
        assert!(a.approval.is_some());
        // letters do not leak into the input while the dialog is up
        a.on_key(ch('y'));
        assert_eq!(rx.recv().unwrap(), Approval::Yes);
        assert!(a.approval.is_none() && a.ed.is_empty());

        let rx = ask_for_approval(&mut a);
        a.on_key(k(KeyCode::Esc));
        assert!(matches!(rx.recv().unwrap(), Approval::No(_)), "Esc is no");

        let rx = ask_for_approval(&mut a);
        a.on_key(ch('n'));
        for c in "tests first".chars() {
            a.on_key(ch(c));
        }
        a.on_key(k(KeyCode::Enter));
        assert_eq!(rx.recv().unwrap(), Approval::No(Some("tests first".into())));
    }

    #[test]
    fn reject_all_declines_and_stops_the_reply_but_a_single_no_does_not() {
        let mut a = app();
        let rx = ask_for_approval(&mut a);
        a.on_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
        assert!(matches!(rx.recv().unwrap(), Approval::No(_)));
        // R stops the reply
        let mut b = app();
        let _rx = ask_for_approval(&mut b);
        let fx = b.on_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
        assert_eq!(fx, vec![Effect::CancelReply]);
        let mut c = app();
        let _rx = ask_for_approval(&mut c);
        c.on_key(ch('n'));
        // a plain no: the reply goes on (no CancelReply)
        assert!(c.on_key(k(KeyCode::Enter)).is_empty());
        assert!(c.approval.is_none());
    }

    #[test]
    fn a_dialog_in_the_way_closes_open_screens_and_ctrl_c_declines_it() {
        let mut a = app();
        a.on_key(ctrl('p'));
        assert!(a.overlay.is_some());
        let rx = ask_for_approval(&mut a);
        assert!(a.overlay.is_none());
        a.pending = 1;
        let fx = a.on_key(ctrl('c'));
        assert!(matches!(rx.recv().unwrap(), Approval::No(_)));
        assert_eq!(fx, vec![Effect::CancelReply]);
    }

    #[test]
    fn controller_events_build_the_conversation() {
        let mut a = app();
        a.on_ui(UiEvent::ReplyStart);
        a.on_ui(UiEvent::Text("hello".into()));
        a.on_ui(UiEvent::ToolStart { name: "edit_file".into(), summary: "src/net.rs (+12 -2)".into() });
        a.on_ui(UiEvent::ToolOutput { name: "edit_file".into(), line: "\x1b[31mnoise\x1b[0m".into() });
        a.on_ui(UiEvent::ToolDiff { name: "edit_file".into(), diff: "+a\n-b".into() });
        a.on_ui(UiEvent::ToolEnd { name: "edit_file".into(), ok: true, summary: "ok".into() });
        a.on_ui(UiEvent::Text("done".into()));
        let tools: Vec<_> =
            a.tr.blocks()
                .filter_map(|b| {
                    if let Block::Tool { state, output, diff, .. } = b { Some((*state, output.clone(), diff.clone())) } else { None }
                })
                .collect();
        assert_eq!(tools, vec![(ToolState::Ok, vec!["noise".to_string()], Some("+a\n-b".to_string()))]);
        assert_eq!(a.touched, vec![Touched { path: "src/net.rs".into(), added: 12, removed: 2 }]);
        assert_eq!(a.tr.blocks().filter(|b| matches!(b, Block::Assistant { .. })).count(), 2);
    }

    #[test]
    fn counts_are_read_from_the_summary() {
        assert_eq!(parse_counts("src/a b.rs (+3 -1)"), ("src/a b.rs".into(), 3, 1));
        assert_eq!(parse_counts("a.txt"), ("a.txt".into(), 0, 0));
        assert_eq!(parse_counts("a.txt (new +5)"), ("a.txt".into(), 5, 0));
    }

    #[test]
    fn scrolling_keys_and_the_wheel_move_the_view_and_follow_resumes_at_the_bottom() {
        let mut a = app();
        a.view_height = 10;
        assert!(a.tr.scroll.following());
        a.on_key(k(KeyCode::PageUp));
        assert!(!a.tr.scroll.following());
        a.on_key(k(KeyCode::PageDown));
        assert!(a.tr.scroll.following());
        a.on_mouse(MouseEventKind::ScrollUp);
        assert_eq!(a.tr.scroll.offset, 3);
        a.on_key(k(KeyCode::End));
        assert!(a.tr.scroll.following(), "End on an empty input goes to the end");
        a.on_key(k(KeyCode::Home));
        assert!(!a.tr.scroll.following());
        // with text in the input, Home/End move the cursor instead
        a.tr.scroll.to_bottom();
        type_text(&mut a, "abc");
        a.on_key(k(KeyCode::Home));
        assert!(a.tr.scroll.following());
        assert_eq!(a.ed.cursor(), 0);
    }

    #[test]
    fn key_releases_are_ignored() {
        let mut a = app();
        let mut e = ch('a');
        e.kind = KeyEventKind::Release;
        a.on_key(e);
        assert!(a.ed.is_empty());
    }

    #[test]
    fn a_paste_goes_to_whatever_has_the_focus() {
        let mut a = app();
        a.on_paste("line one\nline two");
        assert_eq!(a.ed.text(), "line one\nline two");
        let mut b = app();
        let rx = ask_for_approval(&mut b);
        b.on_key(ch('n'));
        b.on_paste("the reason\nis this");
        b.on_key(k(KeyCode::Enter));
        assert!(matches!(rx.recv().unwrap(), Approval::No(Some(r)) if r.contains("reason")));
    }

    #[test]
    fn the_end_of_a_reply_closes_dialogs_and_open_blocks() {
        let mut a = app();
        let rx = ask_for_approval(&mut a);
        a.pending = 1;
        a.on_ui(UiEvent::Text("partial".into()));
        a.on_event(AppEvent::JobDone { end: JobEnd::Failed, reply: true });
        assert!(a.approval.is_none());
        assert!(matches!(rx.recv().unwrap(), Approval::No(_)));
        assert!(a.tr.blocks().all(|b| !matches!(b, Block::Assistant { streaming: true, .. })));
    }

    #[test]
    fn a_new_session_clears_the_conversation_and_the_sidebar_data() {
        let mut a = app();
        a.on_ui(UiEvent::ToolStart { name: "write_file".into(), summary: "a.txt (+1 -0)".into() });
        a.on_event(AppEvent::Session { blocks: vec![], fresh: true });
        assert!(a.touched.is_empty());
        assert!(a.tr.blocks().any(|b| matches!(b, Block::System { text } if text.contains("new session"))));
    }

    #[test]
    fn f2_switches_to_the_most_recent_other_model() {
        let mut a = app();
        let snap = Snapshot { model: "a|x".into(), recent_models: vec!["a|x".into(), "b|y".into()], ..Snapshot::default() };
        a.on_event(AppEvent::Snapshot(Box::new(snap)));
        assert_eq!(a.on_key(k(KeyCode::F(2))), vec![Effect::SetModel { model: "b|y".into(), save: false }]);
    }

    #[test]
    fn ctrl_b_and_ctrl_o_toggle_the_sidebar_and_the_expansion() {
        let mut a = app();
        a.on_key(ctrl('b'));
        a.on_key(ctrl('o'));
        assert!(a.sidebar && a.expanded);
        a.on_key(ctrl('b'));
        assert!(!a.sidebar);
    }

    #[test]
    fn the_share_screen_asks_for_fresh_data_and_slash_share_can_run_the_agent() {
        let mut a = app();
        let fx = a.run_slash("/share");
        assert_eq!(fx, vec![Effect::ShareRefresh]);
        assert!(a.overlay.is_some());
        let mut a = app();
        assert_eq!(a.run_slash("/share serve"), vec![Effect::ShareServe(true)]);
        assert_eq!(a.run_slash("/share stop"), vec![Effect::ShareServe(false)]);
        assert!(a.run_slash("/share nonsense").is_empty(), "an unknown word only prints the usage");
    }

    #[test]
    fn a_new_request_is_announced_with_the_fingerprint_and_the_state_is_read_again() {
        let mut a = app();
        let fx = a.on_event(AppEvent::Share(ShareEvent::Pending {
            from: "Hanako".into(),
            fingerprint: "aaaa-bbbb".into(),
            note: "please".into(),
        }));
        assert_eq!(fx, vec![Effect::ShareRefresh]);
        let text: Vec<String> =
            a.tr.blocks()
                .filter_map(|b| match b {
                    Block::Notice { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect();
        assert!(text.iter().any(|t| t.contains("Hanako") && t.contains("aaaa-bbbb") && t.contains("please")), "{text:?}");
    }

    #[test]
    fn what_a_share_action_did_is_shown_and_a_failure_is_an_error_notice() {
        let mut a = app();
        a.on_event(AppEvent::Share(ShareEvent::Done(Ok("Approved".into()))));
        a.on_event(AppEvent::Share(ShareEvent::Done(Err("Over the limit".into()))));
        let mut saw_ok = false;
        let mut saw_err = false;
        for b in a.tr.blocks() {
            match b {
                Block::System { text } if text.contains("Approved") => saw_ok = true,
                Block::Notice { level: Level::Error, text } if text.contains("limit") => saw_err = true,
                _ => {}
            }
        }
        assert!(saw_ok && saw_err);
    }
}
