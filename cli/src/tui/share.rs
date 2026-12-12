//! Sharing, as the full screen shows it: who asks to use your models (with the guest's key fingerprint
//! and note), what you let people use (usage, pause, revoke), and what others let you use.
//!
//! [`ShareBackend`] is what the screen needs from the sharing service; [`LiveShare`] is the real one
//! (it uses `crate::share`, the same code as `arce share ...`), [`NotConnected`] answers "not connected"
//! (tests, and a run without sharing). The screen itself ([`ShareOverlay`]) is pure: keys go in, effects
//! come out; the event loop carries them out and sends the answers back as [`ShareEvent`]s.
//!
//! An approval here has the same shape as the approval dialog: a row of choices (approve with the
//! template, edit the limits first, deny, block), one key for each, Enter for the focused one. The limits
//! go through the same validation as `arce share owner approve`: above the owner's ceilings is rejected,
//! never lowered.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::bridge::AppEvent;
use super::editor::Editor;
use super::effect::Effect;
use super::overlays::{Ctx, Out};
use super::picker::{FilterMode, Item, ListPicker, PickerKey};
use super::style::Styles;
use super::text::{truncate, wrap_plain};
use crate::settings::{Paths, ShareSettings};
use crate::share::forms::{self, ApprovalForm};
use crate::share::guest::{self, GuestState};
use crate::share::owner::OwnerCtx;
use crate::share::owner_socket::SocketEvent;
use crate::share::serve::{self, ServeEvent};
use crate::theme::Token;

/// Someone asked to use your models and waits for an answer.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PendingRequest {
    pub id: String,
    /// who asks (the name they gave)
    pub from: String,
    /// the fingerprint of their key, to check out of band
    pub fingerprint: String,
    pub note: String,
    pub intended_use: String,
    /// what they asked for, or "希望の指定なし"
    pub what: String,
    /// the limits an approval starts from, as an editable line (`models=… budget=…`)
    pub template: String,
    pub requested_at: Option<SystemTime>,
}

/// Something you let someone use, and until when.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ActiveGrant {
    pub id: String,
    pub to: String,
    pub fingerprint: String,
    /// the limits in words
    pub scope: String,
    /// the limits as an editable line
    pub scope_line: String,
    /// 有効 / 一時停止 / 期限切れ / 取り消し済み
    pub state: String,
    pub paused: bool,
    /// revoked or expired: only the usage can be looked at
    pub ended: bool,
    /// remaining budget and totals
    pub usage: String,
    pub expires_at: Option<SystemTime>,
}

/// Something others let you use (a provider made by `arce share join`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SharedProvider {
    pub id: String,
    pub owner: String,
    /// remaining budget, window and expiry in words, or why it cannot be used
    pub line: String,
    pub usable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareState {
    /// the agent of this run is connected to the relay
    pub connected: bool,
    /// the agent runs inside this screen
    pub serving: bool,
    /// an agent runs in another process (`arce share owner serve`)
    pub external_agent: bool,
    pub registered: bool,
    pub pending: Vec<PendingRequest>,
    pub grants: Vec<ActiveGrant>,
    pub shared: Vec<SharedProvider>,
    /// why the lists could not be read (shown on the screen)
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrantAction {
    Pause,
    Resume,
    Revoke,
    /// a form line (`budget=… rpm=…`) on top of the grant's current limits
    Edit(String),
    Usage,
}

/// What the event loop tells the screen about sharing.
#[derive(Clone, Debug)]
pub enum ShareEvent {
    State(ShareState),
    /// what an action did: a line, or the reason it failed
    Done(Result<String, String>),
    /// a new request arrived while the agent runs inside this screen
    Pending {
        from: String,
        fingerprint: String,
        note: String,
    },
    Connection(bool),
}

/// What the screen needs from the sharing service. All of it may fail; the text is shown to the user.
pub trait ShareBackend: Send + Sync {
    /// the last state read (cheap; no network)
    fn state(&self) -> ShareState;
    /// reads the relay again (blocking: run it off the event loop)
    fn refresh(&self) -> Result<ShareState, String>;
    /// approves; [form] is `None` for the template as it is
    fn approve(&self, request_id: &str, form: Option<&str>) -> Result<String, String>;
    fn deny(&self, request_id: &str, block: bool) -> Result<String, String>;
    fn grant(&self, grant_id: &str, action: &GrantAction) -> Result<String, String>;
    /// starts or stops the agent inside this screen
    fn serve(&self, on: bool) -> Result<String, String>;
}

/// The backend when sharing is not wired in (tests, a run without it).
pub struct NotConnected;

const NOT_CONNECTED: &str = "共有はまだ接続されていません";

impl ShareBackend for NotConnected {
    fn state(&self) -> ShareState {
        ShareState::default()
    }
    fn refresh(&self) -> Result<ShareState, String> {
        Err(NOT_CONNECTED.into())
    }
    fn approve(&self, _: &str, _: Option<&str>) -> Result<String, String> {
        Err(NOT_CONNECTED.into())
    }
    fn deny(&self, _: &str, _: bool) -> Result<String, String> {
        Err(NOT_CONNECTED.into())
    }
    fn grant(&self, _: &str, _: &GrantAction) -> Result<String, String> {
        Err(NOT_CONNECTED.into())
    }
    fn serve(&self, _: bool) -> Result<String, String> {
        Err(NOT_CONNECTED.into())
    }
}

// ---- the real backend ---------------------------------------------------------------------------

#[derive(Default)]
struct Flags {
    serving: AtomicBool,
    connected: AtomicBool,
}

struct Running {
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/// The sharing service of this run: the owner commands, the agent (when it runs inside the screen) and
/// the guest's records. Its blocking methods are meant for `spawn_blocking`.
pub struct LiveShare {
    paths: Paths,
    tx: UnboundedSender<AppEvent>,
    rt: tokio::runtime::Handle,
    cache: Mutex<ShareState>,
    flags: Arc<Flags>,
    running: Mutex<Option<Running>>,
    /// agents asked to stop that are still saving their state
    stopping: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn at(secs: u64) -> Option<SystemTime> {
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
}

impl LiveShare {
    pub fn new(paths: Paths, tx: UnboundedSender<AppEvent>, rt: tokio::runtime::Handle) -> LiveShare {
        LiveShare {
            paths,
            tx,
            rt,
            cache: Mutex::new(ShareState::default()),
            flags: Arc::new(Flags::default()),
            running: Mutex::new(None),
            stopping: Mutex::new(vec![]),
        }
    }

    /// Starts the agent when `share.serve_in_tui` is on and this device is registered as an owner.
    pub fn autostart(&self) {
        let s = ShareSettings::load(&self.paths);
        let registered = crate::share::OwnerIdentity::load(&crate::share::SharePaths::new(&self.paths, &s)).ok().flatten().is_some();
        if s.serve_in_tui
            && registered
            && let Err(e) = self.serve(true)
        {
            let _ = self.tx.send(AppEvent::Share(ShareEvent::Done(Err(e))));
        }
    }

    /// Stops the agent and waits (briefly) for it to save its state.
    pub async fn shutdown(&self) {
        let running = lock(&self.running).take();
        let mut tasks: Vec<_> = std::mem::take(&mut *lock(&self.stopping));
        if let Some(r) = running {
            r.stop.cancel();
            tasks.push(r.task);
        }
        for t in tasks {
            let _ = tokio::time::timeout(Duration::from_secs(6), t).await;
        }
    }

    async fn read_state(&self) -> ShareState {
        let settings = ShareSettings::load(&self.paths);
        let share = crate::share::SharePaths::new(&self.paths, &settings);
        let mut st = ShareState {
            serving: self.flags.serving.load(Ordering::Relaxed),
            connected: self.flags.connected.load(Ordering::Relaxed),
            ..ShareState::default()
        };
        st.external_agent = !st.serving && serve::lock_is_live(&share, &settings);
        if crate::share::OwnerIdentity::load(&share).ok().flatten().is_some() {
            st.registered = true;
            match OwnerCtx::load(&self.paths) {
                Ok(ctx) => {
                    match ctx.pending().await {
                        Ok(list) => {
                            st.pending = list
                                .iter()
                                .map(|r| PendingRequest {
                                    id: r.request_id.clone(),
                                    from: r.guest_name.clone(),
                                    fingerprint: r.guest_fingerprint.clone(),
                                    note: r.note.clone(),
                                    intended_use: r.intended_use.clone(),
                                    what: r.requested.as_ref().map_or("希望の指定なし".to_string(), forms::describe_scope),
                                    template: {
                                        let (scope, ttl) = ctx.template_for(Some(r));
                                        forms::form_line(&scope, ttl)
                                    },
                                    requested_at: at(r.created_at),
                                })
                                .collect()
                        }
                        Err(e) => st.error = Some(format!("{e:#}")),
                    }
                    match ctx.grants().await {
                        Ok(list) => {
                            st.grants = list
                                .iter()
                                .map(|g| {
                                    use arce_base::collab::grant::GrantState;
                                    let remaining = forms::group(g.usage.remaining_tokens);
                                    ActiveGrant {
                                        id: g.grant_id.clone(),
                                        to: g.guest_name.clone(),
                                        fingerprint: g.guest_fingerprint.clone(),
                                        scope: forms::describe_scope(&g.scope),
                                        scope_line: forms::form_line(
                                            &g.scope,
                                            g.expires_at.saturating_sub(crate::share::now_secs()).max(60),
                                        ),
                                        state: crate::share::cmd::state_label(g.state).to_string(),
                                        paused: g.state == GrantState::Paused,
                                        ended: matches!(g.state, GrantState::Expired | GrantState::Revoked),
                                        usage: format!(
                                            "残り {remaining} / {} トークン · {} 回 · 期限 {}",
                                            forms::group(g.scope.budget.tokens),
                                            g.usage.total_requests,
                                            crate::share::cmd::fmt_time(g.expires_at)
                                        ),
                                        expires_at: at(g.expires_at),
                                    }
                                })
                                .collect()
                        }
                        Err(e) => st.error = Some(format!("{e:#}")),
                    }
                }
                Err(e) => st.error = Some(format!("{e:#}")),
            }
        }
        if !guest::records(&share).is_empty() {
            for s in guest::status(&self.paths).await {
                let owner = if s.record.owner_name.is_empty() { s.record.owner_id.clone() } else { s.record.owner_name.clone() };
                let (line, usable) = match (s.record.state, &s.grant) {
                    (GuestState::Pending, _) => ("承認待ち".to_string(), false),
                    (GuestState::Active, Ok(Some(g))) => (
                        format!(
                            "{} · 残り {} / {} トークン · 期限 {}",
                            crate::share::cmd::state_label(g.state),
                            forms::group(g.usage.remaining_tokens),
                            forms::group(g.scope.budget.tokens),
                            crate::share::cmd::fmt_time(g.expires_at)
                        ),
                        g.state == arce_base::collab::grant::GrantState::Active,
                    ),
                    (GuestState::Active, Ok(None)) => ("様子を読めませんでした".to_string(), false),
                    (GuestState::Active, Err(e)) => (format!("使えません（{e}）"), false),
                };
                st.shared.push(SharedProvider { id: s.record.provider_id.clone(), owner, line, usable });
            }
        }
        st
    }
}

impl ShareBackend for LiveShare {
    fn state(&self) -> ShareState {
        lock(&self.cache).clone()
    }

    fn refresh(&self) -> Result<ShareState, String> {
        let st = self.rt.block_on(self.read_state());
        *lock(&self.cache) = st.clone();
        Ok(st)
    }

    fn approve(&self, request_id: &str, form: Option<&str>) -> Result<String, String> {
        let form = match form {
            Some(line) => ApprovalForm::parse_line(line)?,
            None => ApprovalForm::default(),
        };
        self.rt.block_on(async {
            let ctx = OwnerCtx::load(&self.paths).map_err(|e| format!("{e:#}"))?;
            let view = ctx.approve(request_id, &form).await.map_err(|e| format!("{e:#}"))?;
            Ok(format!(
                "承認しました: {}（{}）{}",
                view.guest_name,
                forms::describe_scope(&view.scope),
                agent_hint(&ctx, self.flags.serving.load(Ordering::Relaxed))
            ))
        })
    }

    fn deny(&self, request_id: &str, block: bool) -> Result<String, String> {
        self.rt.block_on(async {
            let ctx = OwnerCtx::load(&self.paths).map_err(|e| format!("{e:#}"))?;
            ctx.deny(request_id, block).await.map_err(|e| format!("{e:#}"))?;
            Ok(if block {
                "断って、この鍵からの申し込みを今後受けないことにしました".to_string()
            } else {
                "断りました".to_string()
            })
        })
    }

    fn grant(&self, grant_id: &str, action: &GrantAction) -> Result<String, String> {
        self.rt.block_on(async {
            let ctx = OwnerCtx::load(&self.paths).map_err(|e| format!("{e:#}"))?;
            let err = |e: anyhow::Error| format!("{e:#}");
            match action {
                GrantAction::Pause => {
                    ctx.set_paused(grant_id, true).await.map(|g| format!("{} を一時停止しました", g.guest_name)).map_err(err)
                }
                GrantAction::Resume => {
                    ctx.set_paused(grant_id, false).await.map(|g| format!("{} を再開しました", g.guest_name)).map_err(err)
                }
                GrantAction::Revoke => ctx
                    .revoke(grant_id)
                    .await
                    .map(|g| format!("{} への許可を取り消しました（次のリクエストから使えません）", g.guest_name))
                    .map_err(err),
                GrantAction::Edit(line) => {
                    let form = ApprovalForm::parse_line(line)?;
                    ctx.edit(grant_id, &form).await.map(|g| format!("変えました: {}", forms::describe_scope(&g.scope))).map_err(err)
                }
                GrantAction::Usage => {
                    let list = ctx.usage(grant_id, 10).await.map_err(err)?;
                    if list.is_empty() {
                        return Ok("まだ使われていません".to_string());
                    }
                    let lines: Vec<String> = list
                        .iter()
                        .map(|e| {
                            format!(
                                "{} {} 入力 {} 出力 {} HTTP {}",
                                crate::share::cmd::fmt_time(e.time),
                                e.model,
                                forms::group(e.prompt_tokens),
                                forms::group(e.completion_tokens),
                                e.status
                            )
                        })
                        .collect();
                    Ok(format!("使用の履歴（中身は残りません）\n{}", lines.join("\n")))
                }
            }
        })
    }

    fn serve(&self, on: bool) -> Result<String, String> {
        let mut running = lock(&self.running);
        if !on {
            return match running.take() {
                Some(r) => {
                    r.stop.cancel();
                    let mut stopping = lock(&self.stopping);
                    stopping.retain(|t| !t.is_finished());
                    stopping.push(r.task);
                    Ok("共有エージェントを止めています".into())
                }
                None => Ok("共有エージェントは動いていません".into()),
            };
        }
        if running.is_some() {
            return Ok("共有エージェントはもう動いています".into());
        }
        let stop = CancellationToken::new();
        let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel::<ServeEvent>();
        let (paths, tx, flags, stop2) = (self.paths.clone(), self.tx.clone(), Arc::clone(&self.flags), stop.clone());
        flags.serving.store(true, Ordering::Relaxed);
        let task = self.rt.spawn(async move {
            let forward = {
                let (tx, flags) = (tx.clone(), Arc::clone(&flags));
                tokio::spawn(async move {
                    while let Some(e) = erx.recv().await {
                        let ev = match e {
                            ServeEvent::Socket(SocketEvent::Connected) => {
                                flags.connected.store(true, Ordering::Relaxed);
                                ShareEvent::Connection(true)
                            }
                            ServeEvent::Socket(SocketEvent::Disconnected { .. }) => {
                                flags.connected.store(false, Ordering::Relaxed);
                                ShareEvent::Connection(false)
                            }
                            ServeEvent::Socket(SocketEvent::RequestPending(r)) => {
                                ShareEvent::Pending { from: r.guest_name, fingerprint: r.guest_fingerprint, note: r.note }
                            }
                            ServeEvent::Warning(t) => ShareEvent::Done(Err(t)),
                            ServeEvent::Started { models, .. } => {
                                ShareEvent::Done(Ok(format!("共有エージェントを始めました（{}）", models.join("・"))))
                            }
                            ServeEvent::Note(_) | ServeEvent::Socket(_) | ServeEvent::Stopped => continue,
                        };
                        let _ = tx.send(AppEvent::Share(ev));
                    }
                })
            };
            let result = serve::run(&paths, etx, stop2).await;
            let _ = forward.await;
            flags.serving.store(false, Ordering::Relaxed);
            flags.connected.store(false, Ordering::Relaxed);
            if let Err(e) = result {
                let _ = tx.send(AppEvent::Share(ShareEvent::Done(Err(format!("共有エージェントが止まりました: {e:#}")))));
            }
            let _ = tx.send(AppEvent::Share(ShareEvent::Connection(false)));
        });
        *running = Some(Running { stop, task });
        Ok("共有エージェントを始めています".into())
    }
}

fn agent_hint(ctx: &OwnerCtx, serving_here: bool) -> &'static str {
    if serving_here || ctx.agent_running() {
        ""
    } else {
        "（共有エージェントが止まっています。/share の s か arce share owner serve で動かすと反映されます）"
    }
}

// ---- the screen ---------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Info,
    Pending(String),
    Grant(String),
    Shared,
}

fn rows(s: &ShareState) -> Vec<Item<Row>> {
    let mut rows = vec![];
    let link = if s.connected {
        Item::new(Row::Info, "共有エージェント: つながっています")
    } else if s.serving {
        Item::new(Row::Info, "共有エージェント: つなぎ直しています").dim(true)
    } else if s.external_agent {
        Item::new(Row::Info, "共有エージェント: 別のプロセスで動いています")
    } else if s.registered {
        Item::new(Row::Info, "共有エージェント: 止まっています（s で動かす）").dim(true)
    } else {
        Item::new(Row::Info, "接続はまだです（オーナーとして未登録: arce share owner register --relay URL）").dim(true)
    };
    rows.push(link);
    if let Some(e) = &s.error {
        rows.push(Item::new(Row::Info, format!("  読めませんでした: {e}")).dim(true));
    }
    rows.push(Item::new(Row::Info, format!("承認待ち（{}）", s.pending.len())));
    for p in &s.pending {
        let mut it = Item::new(Row::Pending(p.id.clone()), format!("  {}", p.from)).detail(format!("指紋 {}", p.fingerprint));
        if !p.note.is_empty() {
            it = it.badge(truncate(&p.note, 24), Token::Muted);
        }
        rows.push(it);
    }
    rows.push(Item::new(Row::Info, format!("共有中（{}）", s.grants.len())));
    for g in &s.grants {
        let tone = match (g.ended, g.paused) {
            (true, _) => Token::Red,
            (_, true) => Token::Amber,
            _ => Token::Green,
        };
        rows.push(
            Item::new(Row::Grant(g.id.clone()), format!("  {}", g.to)).detail(g.usage.clone()).badge(g.state.clone(), tone).dim(g.ended),
        );
    }
    rows.push(Item::new(Row::Info, format!("使わせてもらっている共有（{}）", s.shared.len())));
    for p in &s.shared {
        rows.push(Item::new(Row::Shared, format!("  {}", p.owner)).detail(p.line.clone()).dim(!p.usable));
    }
    rows
}

/// The rows of the list, for tests and for the plain status text.
pub fn share_rows(s: &ShareState) -> Vec<Item<()>> {
    rows(s)
        .into_iter()
        .map(|i| Item { value: (), label: i.label, detail: i.detail, badges: i.badges, dim: i.dim, search: i.search })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReqChoice {
    Template,
    Edit,
    Deny,
    Block,
}

const REQ_CHOICES: [ReqChoice; 4] = [ReqChoice::Template, ReqChoice::Edit, ReqChoice::Deny, ReqChoice::Block];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GrantChoice {
    PauseResume,
    Edit,
    Usage,
    Revoke,
}

const GRANT_CHOICES: [GrantChoice; 4] = [GrantChoice::PauseResume, GrantChoice::Edit, GrantChoice::Usage, GrantChoice::Revoke];

enum Mode {
    List,
    Request { id: String, focus: usize, edit: Option<Editor> },
    Grant { id: String, focus: usize, edit: Option<Editor>, confirm_revoke: bool },
}

pub struct ShareOverlay {
    list: ListPicker<Row>,
    mode: Mode,
    state: ShareState,
    message: Option<String>,
}

impl ShareOverlay {
    pub fn new(state: &ShareState) -> ShareOverlay {
        ShareOverlay { list: Self::picker(state), mode: Mode::List, state: state.clone(), message: None }
    }

    fn picker(s: &ShareState) -> ListPicker<Row> {
        let mut p =
            ListPicker::new("共有", FilterMode::OnSlash, rows(s)).hint("Enter 開く · s エージェント入/切 · r 読み直す · Esc 閉じる");
        p.empty = "（なし）".into();
        p
    }

    pub fn refresh(&mut self, s: &ShareState) {
        let at = self.list.selected_index();
        self.list.set_items(rows(s));
        self.list.select_index(at);
        self.state = s.clone();
        // what the detail view is about may be gone (answered elsewhere): back to the list
        let gone = match &self.mode {
            Mode::List => false,
            Mode::Request { id, .. } => !s.pending.iter().any(|p| p.id == *id),
            Mode::Grant { id, .. } => !s.grants.iter().any(|g| g.id == *id),
        };
        if gone {
            self.mode = Mode::List;
        }
    }

    pub fn paste(&mut self, text: &str) {
        let line = text.replace('\n', " ");
        match &mut self.mode {
            Mode::Request { edit: Some(ed), .. } | Mode::Grant { edit: Some(ed), .. } => ed.insert_str(&line),
            _ => {}
        }
    }

    fn pending(&self, id: &str) -> Option<&PendingRequest> {
        self.state.pending.iter().find(|p| p.id == id)
    }

    fn grant(&self, id: &str) -> Option<&ActiveGrant> {
        self.state.grants.iter().find(|g| g.id == id)
    }

    pub fn handle_key(&mut self, key: KeyEvent, _ctx: &Ctx) -> Out {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match &mut self.mode {
            Mode::List => {
                let selected = self.list.selected().map(|i| i.value.clone());
                match self.list.handle_key(key) {
                    PickerKey::Close => Out::close(),
                    PickerKey::Select => {
                        match selected {
                            Some(Row::Pending(id)) => self.mode = Mode::Request { id, focus: 0, edit: None },
                            Some(Row::Grant(id)) => self.mode = Mode::Grant { id, focus: 0, edit: None, confirm_revoke: false },
                            _ => {}
                        }
                        Out::stay()
                    }
                    PickerKey::Other(k) if !k.modifiers.contains(KeyModifiers::CONTROL) => match k.code {
                        KeyCode::Char('s') => Out::effect(Effect::ShareServe(!self.state.serving)),
                        KeyCode::Char('r') => Out::effect(Effect::ShareRefresh),
                        _ => Out::stay(),
                    },
                    _ => Out::stay(),
                }
            }
            Mode::Request { id, focus, edit } => {
                let id = id.clone();
                if let Some(ed) = edit {
                    return match key.code {
                        KeyCode::Enter => {
                            let line = ed.text().trim().to_string();
                            self.mode = Mode::List;
                            Out::effect(Effect::ShareApprove { request_id: id, form: Some(line) })
                        }
                        KeyCode::Esc => {
                            *edit = None;
                            Out::stay()
                        }
                        KeyCode::Backspace => {
                            ed.backspace();
                            Out::stay()
                        }
                        KeyCode::Left => {
                            ed.left();
                            Out::stay()
                        }
                        KeyCode::Right => {
                            ed.right();
                            Out::stay()
                        }
                        KeyCode::Char('u') if ctrl => {
                            ed.clear();
                            Out::stay()
                        }
                        KeyCode::Char(c) if !ctrl && !c.is_control() => {
                            ed.insert_char(c);
                            Out::stay()
                        }
                        _ => Out::stay(),
                    };
                }
                let choice = match key.code {
                    KeyCode::Esc => {
                        self.mode = Mode::List;
                        return Out::stay();
                    }
                    KeyCode::Left | KeyCode::BackTab => {
                        *focus = (*focus + REQ_CHOICES.len() - 1) % REQ_CHOICES.len();
                        return Out::stay();
                    }
                    KeyCode::Right | KeyCode::Tab => {
                        *focus = (*focus + 1) % REQ_CHOICES.len();
                        return Out::stay();
                    }
                    KeyCode::Char('y') | KeyCode::Char('Y') => ReqChoice::Template,
                    KeyCode::Char('e') | KeyCode::Char('E') => ReqChoice::Edit,
                    KeyCode::Char('n') | KeyCode::Char('N') => ReqChoice::Deny,
                    KeyCode::Char('b') | KeyCode::Char('B') => ReqChoice::Block,
                    KeyCode::Enter => REQ_CHOICES[*focus],
                    _ => return Out::stay(),
                };
                match choice {
                    ReqChoice::Template => {
                        self.mode = Mode::List;
                        Out::effect(Effect::ShareApprove { request_id: id, form: None })
                    }
                    ReqChoice::Edit => {
                        let line = self.pending(&id).map(|p| p.template.clone()).unwrap_or_default();
                        if let Mode::Request { edit, .. } = &mut self.mode {
                            *edit = Some(Editor::with_text(&line));
                        }
                        Out::stay()
                    }
                    ReqChoice::Deny | ReqChoice::Block => {
                        self.mode = Mode::List;
                        Out::effect(Effect::ShareDeny { request_id: id, block: choice == ReqChoice::Block })
                    }
                }
            }
            Mode::Grant { id, focus, edit, confirm_revoke } => {
                let id = id.clone();
                if let Some(ed) = edit {
                    return match key.code {
                        KeyCode::Enter => {
                            let line = ed.text().trim().to_string();
                            self.mode = Mode::List;
                            Out::effect(Effect::ShareGrant { grant_id: id, action: GrantAction::Edit(line) })
                        }
                        KeyCode::Esc => {
                            *edit = None;
                            Out::stay()
                        }
                        KeyCode::Backspace => {
                            ed.backspace();
                            Out::stay()
                        }
                        KeyCode::Left => {
                            ed.left();
                            Out::stay()
                        }
                        KeyCode::Right => {
                            ed.right();
                            Out::stay()
                        }
                        KeyCode::Char('u') if ctrl => {
                            ed.clear();
                            Out::stay()
                        }
                        KeyCode::Char(c) if !ctrl && !c.is_control() => {
                            ed.insert_char(c);
                            Out::stay()
                        }
                        _ => Out::stay(),
                    };
                }
                let ended = self.state.grants.iter().find(|g| g.id == id).is_none_or(|g| g.ended);
                let choice = match key.code {
                    KeyCode::Esc => {
                        self.mode = Mode::List;
                        return Out::stay();
                    }
                    KeyCode::Left | KeyCode::BackTab => {
                        *focus = (*focus + GRANT_CHOICES.len() - 1) % GRANT_CHOICES.len();
                        *confirm_revoke = false;
                        return Out::stay();
                    }
                    KeyCode::Right | KeyCode::Tab => {
                        *focus = (*focus + 1) % GRANT_CHOICES.len();
                        *confirm_revoke = false;
                        return Out::stay();
                    }
                    KeyCode::Char('p') | KeyCode::Char('P') => GrantChoice::PauseResume,
                    KeyCode::Char('e') | KeyCode::Char('E') => GrantChoice::Edit,
                    KeyCode::Char('u') | KeyCode::Char('U') => GrantChoice::Usage,
                    KeyCode::Char('r') | KeyCode::Char('R') => GrantChoice::Revoke,
                    KeyCode::Enter => GRANT_CHOICES[*focus],
                    _ => return Out::stay(),
                };
                if ended && choice != GrantChoice::Usage {
                    self.message = Some("終わった許可は変えられません".into());
                    return Out::stay();
                }
                match choice {
                    GrantChoice::PauseResume => {
                        let paused = self.grant(&id).is_some_and(|g| g.paused);
                        self.mode = Mode::List;
                        Out::effect(Effect::ShareGrant {
                            grant_id: id,
                            action: if paused { GrantAction::Resume } else { GrantAction::Pause },
                        })
                    }
                    GrantChoice::Edit => {
                        let line = self.grant(&id).map(|g| g.scope_line.clone()).unwrap_or_default();
                        if let Mode::Grant { edit, .. } = &mut self.mode {
                            *edit = Some(Editor::with_text(&line));
                        }
                        Out::stay()
                    }
                    GrantChoice::Usage => Out::effect(Effect::ShareGrant { grant_id: id, action: GrantAction::Usage }),
                    GrantChoice::Revoke => {
                        if let Mode::Grant { confirm_revoke, focus, .. } = &mut self.mode {
                            if *confirm_revoke {
                                self.mode = Mode::List;
                                return Out::effect(Effect::ShareGrant { grant_id: id, action: GrantAction::Revoke });
                            }
                            *confirm_revoke = true;
                            *focus = GRANT_CHOICES.iter().position(|c| *c == GrantChoice::Revoke).unwrap_or(0);
                        }
                        self.message = Some("もう一度 r（か Enter）で取り消します".into());
                        Out::stay()
                    }
                }
            }
        }
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, styles: &Styles) {
        if matches!(self.mode, Mode::List) {
            self.list.draw(f, area, styles);
            return;
        }
        f.render_widget(Clear, area);
        let title = match &self.mode {
            Mode::Request { .. } => " 共有のリクエスト ",
            _ => " 共有している許可 ",
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(styles.fg(Token::Accent))
            .title(Span::styled(title, styles.bold(Token::Accent)))
            .style(styles.base());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let w = inner.width as usize;
        let mut lines: Vec<Line<'static>> = vec![];
        let label = |t: &str| Span::styled(format!("{t} "), styles.fg(Token::Muted));
        let (choices, focus, edit): (Vec<(String, char)>, usize, Option<&Editor>) = match &self.mode {
            Mode::Request { id, focus, edit } => {
                if let Some(p) = self.pending(id) {
                    lines.push(Line::from(vec![label("だれ"), Span::styled(p.from.clone(), styles.bold(Token::Ink))]));
                    lines.push(Line::from(vec![
                        label("鍵の指紋"),
                        Span::styled(p.fingerprint.clone(), styles.fg(Token::Ink)),
                        Span::styled("  （本人に別の方法で確かめてください）", styles.fg(Token::Faint)),
                    ]));
                    for l in wrap_plain(
                        &if p.note.is_empty() { "一言: （なし）".to_string() } else { format!("一言: {}", p.note) },
                        w.saturating_sub(2),
                    ) {
                        lines.push(Line::from(Span::styled(l, styles.fg(Token::Ink))));
                    }
                    if !p.intended_use.is_empty() {
                        lines.push(Line::from(vec![label("使い道"), Span::styled(p.intended_use.clone(), styles.fg(Token::Ink))]));
                    }
                    lines.push(Line::from(vec![label("希望"), Span::styled(p.what.clone(), styles.fg(Token::Ink))]));
                    lines.push(Line::default());
                    lines.push(Line::from(Span::styled(
                        "承認すると、この人はあなたのモデルを下の上限で使えます（キーは渡りません）",
                        styles.fg(Token::Muted),
                    )));
                    for l in wrap_plain(&p.template, w.saturating_sub(4)) {
                        lines.push(Line::from(Span::styled(format!("  {l}"), styles.fg(Token::Accent))));
                    }
                    lines.push(Line::from(Span::styled(
                        "質問と答えはあなたの端末を通ります。リレーは通信の間だけ内容を見られます",
                        styles.fg(Token::Faint),
                    )));
                }
                (
                    vec![
                        ("承認（このまま）".into(), 'y'),
                        ("上限を直して承認".into(), 'e'),
                        ("断る".into(), 'n'),
                        ("断って今後も受けない".into(), 'b'),
                    ],
                    *focus,
                    edit.as_ref(),
                )
            }
            Mode::Grant { id, focus, edit, .. } => {
                let paused = self.grant(id).is_some_and(|g| g.paused);
                if let Some(g) = self.grant(id) {
                    lines.push(Line::from(vec![
                        label("だれ"),
                        Span::styled(g.to.clone(), styles.bold(Token::Ink)),
                        Span::styled(format!("  指紋 {}", g.fingerprint), styles.fg(Token::Faint)),
                    ]));
                    lines.push(Line::from(vec![
                        label("状態"),
                        Span::styled(
                            g.state.clone(),
                            styles.fg(if g.ended {
                                Token::Red
                            } else if g.paused {
                                Token::Amber
                            } else {
                                Token::Green
                            }),
                        ),
                    ]));
                    for l in wrap_plain(&g.scope, w.saturating_sub(2)) {
                        lines.push(Line::from(Span::styled(l, styles.fg(Token::Ink))));
                    }
                    for l in wrap_plain(&g.usage, w.saturating_sub(2)) {
                        lines.push(Line::from(Span::styled(l, styles.fg(Token::Muted))));
                    }
                }
                (
                    vec![
                        (if paused { "再開".into() } else { "一時停止".into() }, 'p'),
                        ("上限を直す".into(), 'e'),
                        ("使用量".into(), 'u'),
                        ("取り消す".into(), 'r'),
                    ],
                    *focus,
                    edit.as_ref(),
                )
            }
            Mode::List => (vec![], 0, None),
        };
        lines.push(Line::default());
        if let Some(ed) = edit {
            lines.push(Line::from(Span::styled("上限（models budget=数/期間 rpm conc ttl tools sig）", styles.fg(Token::Muted))));
            lines.push(Line::from(vec![
                Span::styled("  ", styles.base()),
                Span::styled(ed.text().to_string(), styles.fg(Token::Ink)),
                Span::styled("▏", styles.fg(Token::Accent)),
            ]));
            lines.push(Line::from(Span::styled(
                "上限を超える値は断られます（丸めません） · Enter 決定 · Esc 戻る",
                styles.fg(Token::Faint),
            )));
        } else {
            let mut spans = vec![];
            for (i, (name, key)) in choices.iter().enumerate() {
                let style = if i == focus { styles.on(Token::Bg, Token::Accent) } else { styles.fg(Token::Ink) };
                spans.push(Span::styled(format!(" {name} ({key}) "), style));
                spans.push(Span::raw(" "));
            }
            lines.push(Line::from(spans));
            lines.push(Line::from(Span::styled("← → 選ぶ · Enter 決定 · Esc 戻る", styles.fg(Token::Faint))));
        }
        if let Some(m) = &self.message {
            lines.push(Line::from(Span::styled(m.clone(), styles.fg(Token::Amber))));
        }
        let rows = inner.height as usize;
        lines.truncate(rows);
        f.render_widget(Paragraph::new(lines), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::bridge::Snapshot;
    use crate::tui::overlays::ProbeState;
    use std::collections::HashMap;

    fn request(id: &str) -> PendingRequest {
        PendingRequest {
            id: id.into(),
            from: "ゲスト花子".into(),
            fingerprint: "1a2b-3c4d-5e6f-7a8b".into(),
            note: "試したいです".into(),
            what: "希望の指定なし".into(),
            template: "models=m1 budget=50000/1d rpm=10 conc=1 ttl=1d tools=off sig=off".into(),
            ..Default::default()
        }
    }

    fn grant(id: &str) -> ActiveGrant {
        ActiveGrant {
            id: id.into(),
            to: "ゲスト花子".into(),
            fingerprint: "1a2b-3c4d-5e6f-7a8b".into(),
            scope: "m1 · 50,000 トークン/1日".into(),
            scope_line: "models=m1 budget=50000/1d rpm=10 conc=1 ttl=1h tools=off sig=off".into(),
            state: "有効".into(),
            usage: "残り 49,984 / 50,000 トークン".into(),
            ..Default::default()
        }
    }

    fn state() -> ShareState {
        ShareState {
            registered: true,
            connected: true,
            serving: true,
            pending: vec![request("req_1")],
            grants: vec![grant("grt_1")],
            ..Default::default()
        }
    }

    fn with_ctx<R>(f: impl FnOnce(&Ctx) -> R) -> R {
        let snap = Snapshot::default();
        let probes: HashMap<String, ProbeState> = HashMap::new();
        let remote = HashMap::new();
        let share = ShareState::default();
        f(&Ctx { snap: &snap, busy: false, probes: &probes, remote: &remote, sessions: None, share: &share })
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn press(o: &mut ShareOverlay, c: KeyCode) -> Out {
        with_ctx(|ctx| o.handle_key(key(c), ctx))
    }

    fn type_text(o: &mut ShareOverlay, text: &str) {
        for ch in text.chars() {
            press(o, KeyCode::Char(ch));
        }
    }

    fn select_row(o: &mut ShareOverlay, label_part: &str) {
        for _ in 0..20 {
            if o.list.selected().is_some_and(|i| i.label.contains(label_part)) {
                return;
            }
            press(o, KeyCode::Down);
        }
        panic!("row {label_part} not found");
    }

    #[test]
    fn not_connected_has_nothing_and_refuses_to_act() {
        let b = NotConnected;
        let s = b.state();
        assert!(!s.connected && s.pending.is_empty() && s.grants.is_empty() && s.shared.is_empty());
        assert!(b.refresh().is_err() && b.approve("x", None).is_err() && b.deny("x", false).is_err());
        assert!(b.grant("x", &GrantAction::Revoke).is_err() && b.serve(true).is_err());
    }

    #[test]
    fn the_list_shows_who_asks_with_the_fingerprint_and_what_is_shared() {
        let rows = share_rows(&state());
        let text: Vec<String> = rows.iter().map(|r| format!("{} {} {:?}", r.label, r.detail, r.badges)).collect();
        let all = text.join("\n");
        assert!(all.contains("承認待ち（1）") && all.contains("ゲスト花子") && all.contains("1a2b-3c4d-5e6f-7a8b"), "{all}");
        assert!(all.contains("試したいです"), "the note is on the row: {all}");
        assert!(all.contains("共有中（1）") && all.contains("49,984"), "{all}");
        assert!(all.contains("つながっています"));
    }

    #[test]
    fn a_request_is_approved_with_the_template_with_one_key() {
        let mut o = ShareOverlay::new(&state());
        select_row(&mut o, "ゲスト花子");
        assert!(press(&mut o, KeyCode::Enter).effects.is_empty(), "Enter opens the request");
        let out = press(&mut o, KeyCode::Char('y'));
        assert_eq!(out.effects, vec![Effect::ShareApprove { request_id: "req_1".into(), form: None }]);
    }

    #[test]
    fn the_limits_can_be_edited_before_approving() {
        let mut o = ShareOverlay::new(&state());
        select_row(&mut o, "ゲスト花子");
        press(&mut o, KeyCode::Enter);
        assert!(press(&mut o, KeyCode::Char('e')).effects.is_empty());
        // the line starts as the template; replace the budget
        for _ in 0..200 {
            press(&mut o, KeyCode::Backspace);
        }
        type_text(&mut o, "models=m1 budget=1000/1d");
        let out = press(&mut o, KeyCode::Enter);
        assert_eq!(out.effects, vec![Effect::ShareApprove { request_id: "req_1".into(), form: Some("models=m1 budget=1000/1d".into()) }]);
        // Esc leaves the edit without sending anything
        let mut o = ShareOverlay::new(&state());
        select_row(&mut o, "ゲスト花子");
        press(&mut o, KeyCode::Enter);
        press(&mut o, KeyCode::Char('e'));
        assert!(press(&mut o, KeyCode::Esc).effects.is_empty());
        assert!(matches!(o.mode, Mode::Request { edit: None, .. }));
    }

    #[test]
    fn deny_and_block_are_one_key_each_and_enter_takes_the_focused_choice() {
        let mut o = ShareOverlay::new(&state());
        select_row(&mut o, "ゲスト花子");
        press(&mut o, KeyCode::Enter);
        assert_eq!(press(&mut o, KeyCode::Char('n')).effects, vec![Effect::ShareDeny { request_id: "req_1".into(), block: false }]);
        let mut o = ShareOverlay::new(&state());
        select_row(&mut o, "ゲスト花子");
        press(&mut o, KeyCode::Enter);
        assert_eq!(press(&mut o, KeyCode::Char('b')).effects, vec![Effect::ShareDeny { request_id: "req_1".into(), block: true }]);
        let mut o = ShareOverlay::new(&state());
        select_row(&mut o, "ゲスト花子");
        press(&mut o, KeyCode::Enter);
        press(&mut o, KeyCode::Right);
        press(&mut o, KeyCode::Right);
        assert_eq!(press(&mut o, KeyCode::Enter).effects, vec![Effect::ShareDeny { request_id: "req_1".into(), block: false }]);
    }

    #[test]
    fn a_grant_can_be_paused_edited_looked_at_and_revoked_only_after_a_second_press() {
        let mut o = ShareOverlay::new(&state());
        let n = o.list.len();
        for _ in 0..n {
            if matches!(o.list.selected().map(|i| i.value.clone()), Some(Row::Grant(_))) {
                break;
            }
            press(&mut o, KeyCode::Down);
        }
        press(&mut o, KeyCode::Enter);
        assert!(matches!(o.mode, Mode::Grant { .. }));
        assert_eq!(
            press(&mut o, KeyCode::Char('u')).effects,
            vec![Effect::ShareGrant { grant_id: "grt_1".into(), action: GrantAction::Usage }]
        );
        assert_eq!(
            press(&mut o, KeyCode::Char('p')).effects,
            vec![Effect::ShareGrant { grant_id: "grt_1".into(), action: GrantAction::Pause }]
        );
        // revoke asks twice
        let mut o = ShareOverlay::new(&state());
        let n = o.list.len();
        for _ in 0..n {
            if matches!(o.list.selected().map(|i| i.value.clone()), Some(Row::Grant(_))) {
                break;
            }
            press(&mut o, KeyCode::Down);
        }
        press(&mut o, KeyCode::Enter);
        assert!(press(&mut o, KeyCode::Char('r')).effects.is_empty(), "the first press only asks");
        assert_eq!(
            press(&mut o, KeyCode::Char('r')).effects,
            vec![Effect::ShareGrant { grant_id: "grt_1".into(), action: GrantAction::Revoke }]
        );
    }

    #[test]
    fn a_paused_grant_offers_resume_and_an_ended_one_only_the_usage() {
        let mut st = state();
        st.grants[0].paused = true;
        st.grants[0].state = "一時停止".into();
        let mut o = ShareOverlay::new(&st);
        for _ in 0..o.list.len() {
            if matches!(o.list.selected().map(|i| i.value.clone()), Some(Row::Grant(_))) {
                break;
            }
            press(&mut o, KeyCode::Down);
        }
        press(&mut o, KeyCode::Enter);
        assert_eq!(
            press(&mut o, KeyCode::Char('p')).effects,
            vec![Effect::ShareGrant { grant_id: "grt_1".into(), action: GrantAction::Resume }]
        );

        let mut st = state();
        st.grants[0].ended = true;
        st.grants[0].state = "取り消し済み".into();
        let mut o = ShareOverlay::new(&st);
        for _ in 0..o.list.len() {
            if matches!(o.list.selected().map(|i| i.value.clone()), Some(Row::Grant(_))) {
                break;
            }
            press(&mut o, KeyCode::Down);
        }
        press(&mut o, KeyCode::Enter);
        assert!(press(&mut o, KeyCode::Char('r')).effects.is_empty());
        assert!(press(&mut o, KeyCode::Char('p')).effects.is_empty());
        assert!(o.message.is_some());
        assert_eq!(press(&mut o, KeyCode::Char('u')).effects.len(), 1);
    }

    #[test]
    fn a_request_answered_elsewhere_closes_its_detail() {
        let mut o = ShareOverlay::new(&state());
        select_row(&mut o, "ゲスト花子");
        press(&mut o, KeyCode::Enter);
        assert!(matches!(o.mode, Mode::Request { .. }));
        let mut st = state();
        st.pending.clear();
        o.refresh(&st);
        assert!(matches!(o.mode, Mode::List));
    }

    #[test]
    fn the_list_keys_start_and_stop_the_agent_and_read_again() {
        let mut o = ShareOverlay::new(&state());
        assert_eq!(press(&mut o, KeyCode::Char('s')).effects, vec![Effect::ShareServe(false)], "it runs, so s stops it");
        let mut idle = state();
        idle.serving = false;
        let mut o = ShareOverlay::new(&idle);
        assert_eq!(press(&mut o, KeyCode::Char('s')).effects, vec![Effect::ShareServe(true)]);
        assert_eq!(press(&mut o, KeyCode::Char('r')).effects, vec![Effect::ShareRefresh]);
        assert!(press(&mut o, KeyCode::Esc).close);
    }

    #[test]
    fn an_unregistered_owner_is_told_how_to_start() {
        let rows = share_rows(&ShareState::default());
        assert!(rows[0].label.contains("未登録"), "{}", rows[0].label);
    }
}
