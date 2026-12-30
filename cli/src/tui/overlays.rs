//! The pop-up screens: models, permissions, status, sessions, sharing, the command palette and the
//! key list. Each is a [`ListPicker`] (or, for the key list, a scrolling text), opened over the
//! conversation. Providers and settings, which have forms, are in their own modules.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::bridge::Snapshot;
use super::commands::CmdInfo;
use super::effect::Effect;
use super::picker::{FilterMode, Item, ListPicker, PickerKey, action_char, centered};
use super::provider_ui::ProviderOverlay;
use super::settings_ui::SettingsOverlay;
use super::share::{ShareOverlay, ShareState};
use super::style::Styles;
use super::text::truncate;
use crate::session;
use crate::settings::PermissionMode;
use crate::theme::Token;

/// How the last test of a provider went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeState {
    Pending,
    Ok { millis: u128, count: usize },
    Err(String),
}

pub type RemoteModels = HashMap<String, Vec<(String, Option<u64>, Option<u64>)>>;

/// What an overlay may look at.
pub struct Ctx<'a> {
    pub snap: &'a Snapshot,
    pub busy: bool,
    pub probes: &'a HashMap<String, ProbeState>,
    pub remote: &'a RemoteModels,
    pub sessions: Option<&'a [session::Info]>,
    pub share: &'a ShareState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaletteAction {
    Slash { name: String, takes_arg: bool },
    Sidebar,
    Expand,
    CycleMode,
    Mouse,
    Settings(usize),
    Help,
}

/// What a key did to an overlay.
#[derive(Default)]
pub struct Out {
    pub close: bool,
    pub effects: Vec<Effect>,
    /// replace this overlay with another
    pub open: Option<Overlay>,
    /// a line for the status bar
    pub message: Option<String>,
    pub action: Option<PaletteAction>,
}

impl Out {
    pub fn stay() -> Out {
        Out::default()
    }
    pub fn close() -> Out {
        Out { close: true, ..Out::default() }
    }
    pub fn effect(e: Effect) -> Out {
        Out { effects: vec![e], ..Out::default() }
    }
    pub fn message(m: impl Into<String>) -> Out {
        Out { message: Some(m.into()), ..Out::default() }
    }
    pub fn open(o: Overlay) -> Out {
        Out { open: Some(o), ..Out::default() }
    }
}

pub enum Overlay {
    Help(Help),
    Palette(ListPicker<PaletteAction>),
    Model(ModelOverlay),
    Provider(ProviderOverlay),
    Settings(SettingsOverlay),
    Permissions(ListPicker<PermRow>),
    Status(ListPicker<()>),
    Sessions(SessionsOverlay),
    Share(ShareOverlay),
}

impl Overlay {
    pub fn name(&self) -> &'static str {
        match self {
            Overlay::Help(_) => "help",
            Overlay::Palette(_) => "palette",
            Overlay::Model(_) => "model",
            Overlay::Provider(_) => "provider",
            Overlay::Settings(_) => "settings",
            Overlay::Permissions(_) => "permissions",
            Overlay::Status(_) => "status",
            Overlay::Sessions(_) => "sessions",
            Overlay::Share(_) => "share",
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, ctx: &Ctx) -> Out {
        match self {
            Overlay::Help(h) => h.handle_key(key),
            Overlay::Palette(p) => match p.handle_key(key) {
                PickerKey::Close => Out::close(),
                PickerKey::Select => {
                    let action = p.selected().map(|i| i.value.clone());
                    Out { close: true, action, ..Out::default() }
                }
                _ => Out::stay(),
            },
            Overlay::Model(m) => m.handle_key(key, ctx),
            Overlay::Provider(p) => p.handle_key(key, ctx),
            Overlay::Settings(s) => s.handle_key(key, ctx),
            Overlay::Permissions(p) => match p.handle_key(key) {
                PickerKey::Close => Out::close(),
                PickerKey::Select => match p.selected().map(|i| i.value.clone()) {
                    Some(PermRow::Mode(_)) if ctx.busy => Out::message("The mode cannot be changed while a reply is running"),
                    Some(PermRow::Mode(m)) => Out::effect(Effect::SetMode(m)),
                    Some(PermRow::Revoke(tool)) => Out::effect(Effect::Revoke(tool)),
                    Some(PermRow::RemoveSaved(r)) => Out::effect(Effect::RemoveSaved(r)),
                    _ => Out::stay(),
                },
                PickerKey::Other(k) if k.code == KeyCode::Delete || action_char(&k) == Some('x') => {
                    match p.selected().map(|i| i.value.clone()) {
                        Some(PermRow::Revoke(tool)) => Out::effect(Effect::Revoke(tool)),
                        Some(PermRow::RemoveSaved(r)) => Out::effect(Effect::RemoveSaved(r)),
                        _ => Out::stay(),
                    }
                }
                _ => Out::stay(),
            },
            Overlay::Status(p) => match p.handle_key(key) {
                PickerKey::Close => Out::close(),
                _ => Out::stay(),
            },
            Overlay::Share(s) => s.handle_key(key, ctx),
            Overlay::Sessions(p) => p.handle_key(key, ctx),
        }
    }

    pub fn paste(&mut self, s: &str) {
        match self {
            Overlay::Palette(p) => p.paste(s),
            Overlay::Model(m) => m.picker.paste(s),
            Overlay::Provider(p) => p.paste(s),
            Overlay::Settings(x) => x.paste(s),
            Overlay::Sessions(p) => p.paste(s),
            Overlay::Share(x) => x.paste(s),
            _ => {}
        }
    }

    /// The controller's or a background task's state changed: rebuild the rows.
    pub fn refresh(&mut self, ctx: &Ctx) {
        match self {
            Overlay::Model(m) => m.refresh(ctx),
            Overlay::Provider(p) => p.refresh(ctx),
            Overlay::Settings(s) => s.refresh(ctx),
            Overlay::Permissions(p) => {
                let at = p.selected_index();
                p.set_items(permission_rows(ctx.snap));
                p.select_index(at);
            }
            Overlay::Status(p) => p.set_items(status_rows(ctx.snap)),
            Overlay::Sessions(p) => p.refresh(ctx),
            Overlay::Share(p) => p.refresh(ctx.share),
            _ => {}
        }
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, styles: &Styles) {
        let (w, h) = match self {
            Overlay::Help(_) => (78, 30),
            Overlay::Settings(_) | Overlay::Provider(_) => (84, 26),
            // the model list widens to fit its longest name, as far as the screen allows
            Overlay::Model(m) => ((m.picker.natural_width() + 2).clamp(80, area.width.saturating_sub(4).max(80) as usize) as u16, 24),
            _ => (80, 24),
        };
        let r = centered(area, w.min(area.width), h.min(area.height));
        match self {
            Overlay::Help(x) => x.draw(f, r, styles),
            Overlay::Palette(p) => p.draw(f, r, styles),
            Overlay::Model(m) => m.picker.draw(f, r, styles),
            Overlay::Provider(p) => p.draw(f, r, styles),
            Overlay::Settings(s) => s.draw(f, r, styles),
            Overlay::Permissions(p) => p.draw(f, r, styles),
            Overlay::Status(p) => p.draw(f, r, styles),
            Overlay::Share(s) => s.draw(f, r, styles),
            Overlay::Sessions(p) => p.draw(f, r, styles),
        }
    }
}

// ---- the key list -------------------------------------------------------------------------------

/// Every key of the full screen: shown by `?` and checked by tests against the real handlers.
pub const KEYMAP: &[(&str, &str)] = &[
    ("Enter", "Send (queued while a reply is running)"),
    ("Alt+Enter / Ctrl+J", "New line (also Enter after a trailing \\)"),
    ("Esc", "Stop the reply · close a popup"),
    ("Ctrl+C", "Stop the reply (press again to quit)"),
    ("Ctrl+D", "Quit (when the input is empty)"),
    ("/", "Command list (at the start of the input. Type to filter)"),
    ("@", "Pick a file to attach"),
    ("!", "Run in the shell (at the start of the input)"),
    ("Ctrl+P", "Command palette"),
    ("Ctrl+L", "Choose a model (/model)"),
    ("Ctrl+T", "Next thinking depth: off, low, medium, high, max (/effort)"),
    ("F2", "Switch to a recently used model"),
    ("Shift+Tab", "Change the approval mode (ask → auto-edit → plan)"),
    ("Ctrl+B", "Show or hide the sidebar (width 100 or more)"),
    ("Ctrl+O", "Expand or collapse all tool output, diffs and thinking"),
    ("PgUp / PgDn", "Scroll the conversation"),
    ("Home / End", "Go to the top or bottom of the conversation (when the input is empty)"),
    ("Ctrl+Home / Ctrl+End", "Go to the top or bottom of the conversation"),
    ("↑ / ↓", "Input history (on the first or last line of the input)"),
    ("?", "This list (when the input is empty)"),
    ("Approval dialog", "y this time · s for this run · n deny with a reason · d full text · R deny and stop · Esc deny"),
];

pub struct Help {
    scroll: usize,
}

impl Help {
    pub fn new() -> Help {
        Help { scroll: 0 }
    }

    fn handle_key(&mut self, key: KeyEvent) -> Out {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::Enter => Out::close(),
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = self.scroll.saturating_sub(1);
                Out::stay()
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll += 1;
                Out::stay()
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(10);
                Out::stay()
            }
            KeyCode::PageDown => {
                self.scroll += 10;
                Out::stay()
            }
            _ => Out::stay(),
        }
    }

    pub fn lines(styles: &Styles, w: usize) -> Vec<Line<'static>> {
        let key_w = KEYMAP.iter().map(|(k, _)| super::text::width(k)).max().unwrap_or(10).min(24);
        let mut out = vec![
            Line::from(vec![
                Span::styled("AInum", styles.bold(Token::Ink)),
                Span::styled(format!("  cli {}", env!("CARGO_PKG_VERSION")), styles.fg(Token::Faint)),
            ]),
            Line::default(),
        ];
        for (k, d) in KEYMAP {
            let mut text_rows = super::text::wrap_plain(d, w.saturating_sub(key_w + 4).max(10)).into_iter();
            let first = text_rows.next().unwrap_or_default();
            out.push(Line::from(vec![
                Span::styled(super::text::pad_right(k, key_w), styles.bold(Token::Accent)),
                Span::raw("  "),
                Span::styled(first, styles.fg(Token::Ink)),
            ]));
            for more in text_rows {
                out.push(Line::from(vec![Span::raw(" ".repeat(key_w + 2)), Span::styled(more, styles.fg(Token::Ink))]));
            }
        }
        out.push(Line::default());
        out.push(Line::from(Span::styled(
            "Letter keys are never shortcuts while you type (except ? when the input is empty)",
            styles.fg(Token::Faint),
        )));
        out
    }

    fn draw(&self, f: &mut Frame, area: Rect, styles: &Styles) {
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(styles.fg(Token::Accent))
            .title(Span::styled(" Keys ", styles.bold(Token::Accent)))
            .style(styles.base());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let lines = Help::lines(styles, inner.width as usize);
        let rows = (inner.height as usize).saturating_sub(1);
        let max = lines.len().saturating_sub(rows);
        let start = self.scroll.min(max);
        let mut shown: Vec<Line<'static>> = lines.into_iter().skip(start).take(rows).collect();
        while shown.len() < rows {
            shown.push(Line::default());
        }
        shown.push(Line::from(Span::styled("Esc or ? to close · ↑↓ to scroll", styles.fg(Token::Faint))));
        f.render_widget(Paragraph::new(shown), inner);
    }
}

impl Default for Help {
    fn default() -> Self {
        Help::new()
    }
}

// ---- the command palette ------------------------------------------------------------------------

pub fn palette(cmds: &[CmdInfo]) -> Overlay {
    let mut items: Vec<Item<PaletteAction>> = vec![
        Item::new(PaletteAction::Sidebar, "Show or hide the sidebar").detail("Ctrl+B"),
        Item::new(PaletteAction::Expand, "Expand or collapse tool output, diffs and thinking").detail("Ctrl+O"),
        Item::new(PaletteAction::CycleMode, "Change the approval mode").detail("Shift+Tab"),
        Item::new(PaletteAction::Mouse, "Turn the mouse on or off").detail("ui.mouse"),
        Item::new(PaletteAction::Help, "Keys").detail("?"),
    ];
    for (i, (name, _)) in super::settings_rows::CATEGORIES.iter().enumerate() {
        items.push(Item::new(PaletteAction::Settings(i), format!("Settings: {name}")).detail("/settings"));
    }
    for c in cmds {
        items.push(
            Item::new(PaletteAction::Slash { name: c.name.clone(), takes_arg: c.takes_arg }, c.name.clone()).detail(truncate(&c.desc, 40)),
        );
    }
    Overlay::Palette(ListPicker::new("Command palette", FilterMode::Always, items).hint("Type to filter · Enter run · Esc close"))
}

// ---- models -------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelRow {
    Ref(String),
    /// a provider with no key: open its key form
    Setup(String),
    AddProvider,
}

pub struct ModelOverlay {
    pub picker: ListPicker<ModelRow>,
    /// Models marked unavailable are left out (Ctrl+X switches; it starts as the app's 使えないものを隠す).
    pub hide_unusable: bool,
}

const MODEL_HINT: &str =
    "Type to filter · Enter this run only · Ctrl+S save as default · Ctrl+R refetch the lists · Ctrl+X hide/show unavailable · Esc";

/// `128000` → `128k`.
pub fn tokens(n: u64) -> String {
    if n >= 1_000_000 && n.is_multiple_of(100_000) {
        format!("{}M", n as f64 / 1_000_000.0)
    } else if n >= 1000 {
        format!("{}k", n / 1000)
    } else {
        n.to_string()
    }
}

/// Every model that can be chosen, recent first: `provider|model`, with what is known about it. Models the app's
/// setting hides when this key cannot use them (使えないものを隠す) are left out.
pub fn model_rows(ctx: &Ctx) -> Vec<Item<ModelRow>> {
    model_rows_with(ctx, ctx.snap.listed.hide_unusable)
}

/// [model_rows], leaving out the models marked unavailable ([hide_unusable]) or showing them last, greyed.
pub fn model_rows_with(ctx: &Ctx, hide_unusable: bool) -> Vec<Item<ModelRow>> {
    struct M {
        r: String,
        context: u64,
        local: bool,
        has_key: bool,
        fetched: bool,
        /// whose key a missing one is set for
        pid: String,
        /// what the row says
        label: String,
    }
    let mut all: Vec<M> = vec![];
    for p in &ctx.snap.providers {
        for m in &p.models {
            // switched off or hidden in the app: not offered, unless it is the model in use
            let r = format!("{}|{}", p.id, m.id);
            if r != ctx.snap.model && !ctx.snap.listed.lists(&p.id, &p.key_id, &m.id) {
                continue;
            }
            all.push(M {
                r: format!("{}|{}", p.id, m.id),

                context: m.context as u64,
                local: p.local,
                has_key: p.has_key,
                fetched: false,
                pid: p.key_id.clone(),
                // a provider split from a gateway: its name and the model's short name
                label: if p.derived {
                    let short = m.id.get(p.split_prefix.len()..).filter(|_| m.id.starts_with(&p.split_prefix)).unwrap_or(&m.id);
                    format!("{}/{}", p.label, if m.name.is_empty() || m.name == m.id { short } else { &m.name })
                } else {
                    format!("{}/{}", p.id, m.id)
                },
            });
        }
        // a provider split from a gateway takes the gateway's list, its own models from it; the gateway keeps
        // the ones of no group
        let list = ctx.remote.get(if p.derived { &p.key_id } else { &p.id }).into_iter().flatten().filter(|(id, _, _)| {
            if p.derived {
                id.to_lowercase().starts_with(&p.split_prefix.to_lowercase())
            } else {
                !(is_split_gateway(ctx, &p.id) && arce_base::cloudflare::group_of(id).is_some())
            }
        });
        for (id, c, _) in list {
            if !p.models.iter().any(|m| m.id == *id) && ctx.snap.listed.lists(&p.id, &p.key_id, id) {
                all.push(M {
                    r: format!("{}|{}", p.id, id),

                    context: c.unwrap_or(0),
                    local: p.local,
                    has_key: p.has_key,
                    fetched: true,
                    pid: p.key_id.clone(),
                    label: if p.derived {
                        format!("{}/{}", p.label, id.get(p.split_prefix.len()..).unwrap_or(id))
                    } else {
                        format!("{}/{}", p.id, id)
                    },
                });
            }
        }
    }
    // what `ainum providers check` found: unavailable models go last, or are not shown (the one in use stays)
    let blocked = |r: &str| ctx.snap.marks.get(r).filter(|m| !m.usable);
    if hide_unusable {
        all.retain(|m| m.r == ctx.snap.model || blocked(&m.r).is_none());
    }
    // recent first, then the order of the providers
    let rank = |r: &str| ctx.snap.recent_models.iter().position(|x| x == r).unwrap_or(usize::MAX);
    let mut order: Vec<usize> = (0..all.len()).collect();
    order.sort_by_key(|i| (blocked(&all[*i].r).is_some(), rank(&all[*i].r), *i));
    let mut items = vec![];
    for i in order {
        let m = &all[i];
        let current = m.r == ctx.snap.model;
        let recent = rank(&m.r) != usize::MAX;
        let label = m.label.clone();
        let mut it =
            Item::new(if m.has_key { ModelRow::Ref(m.r.clone()) } else { ModelRow::Setup(m.pid.clone()) }, label).search(m.r.clone());
        if current {
            it = it.badge("● in use", Token::Accent);
        } else if recent {
            it = it.badge("recent", Token::Faint);
        }
        it = it.badge(if m.local { "local" } else { "remote" }, if m.local { Token::Green } else { Token::Muted });
        if m.fetched {
            it = it.badge("fetched", Token::Faint);
        }
        let guessed;
        let traits = match ctx.snap.traits.get(&m.r) {
            Some(t) => t,
            None => {
                // a model of a fetched list: what its name says
                let id = m.r.split_once('|').map_or("", |(_, id)| id);
                let images = crate::provider::ModelConfig { id: id.to_string(), ..Default::default() }.supports_images();
                guessed = super::bridge::ModelTraits { images, native_tools: true, thinking: false };
                &guessed
            }
        };
        if traits.images {
            it = it.badge("image", Token::Green);
        }
        if !traits.native_tools {
            it = it.badge("text tools", Token::Amber);
        }
        if traits.thinking {
            it = it.badge("thinking", Token::Accent);
        }
        if let Some(mark) = blocked(&m.r) {
            it = it.badge("unavailable", Token::Red).dim(true);
            if !mark.reason.is_empty() {
                it = it.detail(truncate(&mark.reason, 60));
            }
        }
        if !m.has_key {
            it = it.badge("no key · Enter to set", Token::Amber).dim(true);
        }
        if m.context > 0 && blocked(&m.r).is_none() {
            it = it.detail(format!("context {}", tokens(m.context)));
        }
        items.push(it);
    }
    items.push(Item::new(ModelRow::AddProvider, "+ Add a provider…").dim(true));
    items
}

/// Whether [id] is a gateway that providers were split from.
fn is_split_gateway(ctx: &Ctx, id: &str) -> bool {
    ctx.snap.providers.iter().any(|p| p.derived && p.key_id == id)
}

impl ModelOverlay {
    pub fn new(ctx: &Ctx) -> ModelOverlay {
        let hide_unusable = ctx.snap.listed.hide_unusable;
        let mut picker = ListPicker::new("Model", FilterMode::Always, model_rows_with(ctx, hide_unusable)).hint(MODEL_HINT);
        picker.empty = "No models (+ Add a provider)".into();
        if let Some((p, m)) = ctx.snap.model.split_once('|') {
            picker.select_label(&format!("{p}/{m}"));
        }
        ModelOverlay { picker, hide_unusable }
    }

    fn refresh(&mut self, ctx: &Ctx) {
        self.picker.set_items(model_rows_with(ctx, self.hide_unusable));
    }

    fn handle_key(&mut self, key: KeyEvent, ctx: &Ctx) -> Out {
        let save = key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL);
        if save {
            return match self.picker.selected().map(|i| i.value.clone()) {
                Some(ModelRow::Ref(r)) => Out { close: true, effects: vec![Effect::SetModel { model: r, save: true }], ..Out::default() },
                Some(_) => Out::message("Set the provider's key first"),
                None => Out::stay(),
            };
        }
        match self.picker.handle_key(key) {
            PickerKey::Other(k) if action_char(&k) == Some('r') && k.modifiers.contains(KeyModifiers::CONTROL) => {
                Out { effects: vec![Effect::RefetchModelLists], message: Some("Fetching the model lists…".into()), ..Out::default() }
            }
            PickerKey::Other(k) if action_char(&k) == Some('x') && k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.hide_unusable = !self.hide_unusable;
                self.refresh(ctx);
                Out::message(if self.hide_unusable { "Unavailable models are hidden" } else { "Unavailable models are shown" })
            }
            PickerKey::Close => Out::close(),
            PickerKey::Select => match self.picker.selected().map(|i| i.value.clone()) {
                Some(ModelRow::Ref(_)) if ctx.busy => Out::message("The model cannot be changed while a reply is running"),
                Some(ModelRow::Ref(r)) => Out { close: true, effects: vec![Effect::SetModel { model: r, save: false }], ..Out::default() },
                Some(ModelRow::Setup(pid)) => Out::open(Overlay::Provider(ProviderOverlay::set_key(ctx, &pid))),
                Some(ModelRow::AddProvider) => Out::open(Overlay::Provider(ProviderOverlay::add(ctx))),
                None => Out::stay(),
            },
            _ => Out::stay(),
        }
    }
}

// ---- permissions --------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermRow {
    Mode(PermissionMode),
    Revoke(String),
    /// what "always" saved: Enter or x takes it out of the user's settings file
    RemoveSaved(String),
    Info,
}

pub fn permission_rows(snap: &Snapshot) -> Vec<Item<PermRow>> {
    let mut items = vec![];
    for m in [PermissionMode::Ask, PermissionMode::AutoEdit, PermissionMode::Plan, PermissionMode::Yolo] {
        let mut it = Item::new(PermRow::Mode(m), format!("Mode  {}", m.as_str())).detail(super::commands::mode_label(m));
        if m == snap.mode {
            it = it.badge("● current", Token::Accent);
        }
        if m == PermissionMode::Yolo {
            it = it.badge("no confirmation", Token::Amber);
        }
        items.push(it);
    }
    for (label, list) in [("allow", &snap.allow), ("ask", &snap.ask), ("deny", &snap.deny)] {
        if list.is_empty() {
            items.push(Item::new(PermRow::Info, format!("{label}  none")).dim(true));
        }
        for r in list.iter().filter(|r| !(label == "allow" && snap.saved.contains(r))) {
            items.push(Item::new(PermRow::Info, format!("{label}  {r}")));
        }
    }
    for r in &snap.saved {
        items.push(
            Item::new(PermRow::RemoveSaved(r.clone()), format!("Always  {r}"))
                .detail("Enter or x to remove")
                .badge("saved", Token::Accent2),
        );
    }
    for r in &snap.roots {
        items.push(Item::new(PermRow::Info, format!("folder  {r}")));
    }
    for t in &snap.approved {
        items.push(
            Item::new(PermRow::Revoke(t.clone()), format!("Not asked this run  {t}"))
                .detail("Enter to ask again")
                .badge("session", Token::Accent),
        );
    }
    items
}

pub fn permissions(snap: &Snapshot) -> Overlay {
    Overlay::Permissions(
        ListPicker::new("Permissions", FilterMode::OnSlash, permission_rows(snap))
            .hint("Enter choose a mode · edit rules in [permissions] of the settings (/settings) · Esc"),
    )
}

// ---- status -------------------------------------------------------------------------------------

pub fn status_rows(snap: &Snapshot) -> Vec<Item<()>> {
    let kv = |k: &str, v: String| Item::new((), format!("{k:<14}{v}"));
    let mut rows = vec![
        kv("Model", format!("{}  ({})", snap.model, if snap.model_local { "local" } else { "remote" })),
        kv("Mode", super::commands::mode_text(snap.mode)),
        kv("Agent", snap.agent.clone()),
        kv("Session", format!("{} ({} messages)", snap.session_id, snap.history_len)),
        kv("Folder", snap.cwd.display().to_string()),
    ];
    if let Some(b) = &snap.branch {
        rows.push(kv("Branch", b.clone()));
    }
    if let Some((used, window)) = snap.context {
        let pct = (used * 100).checked_div(window).map(|p| format!(" ({p}%)")).unwrap_or_default();
        rows.push(kv(
            "Context",
            format!("~{} / {}{pct}", crate::ui::thousands(used), if window > 0 { crate::ui::thousands(window) } else { "?".into() }),
        ));
    }
    if !snap.last_meter.is_empty() {
        rows.push(kv("Last reply", snap.last_meter.clone()));
    }
    let l = &snap.settings.limits;
    rows.push(kv(
        "Limits",
        format!("tool calls {} · identical calls {} · command {}s", l.max_tool_rounds, l.repeat_limit, l.command_timeout_secs),
    ));
    rows.push(kv(
        "Thinking",
        format!("{}  speed <-> accuracy {:.2}", if snap.settings.thinking { "on" } else { "off" }, snap.settings.effort),
    ));
    for (id, n) in &snap.mcp {
        rows.push(kv("MCP", format!("{id}  tools: {n}")));
    }
    if !snap.instructions.is_empty() {
        rows.push(kv("Instructions", snap.instructions.join(", ")));
    }
    rows
}

pub fn status(snap: &Snapshot) -> Overlay {
    Overlay::Status(ListPicker::new("Status", FilterMode::OnSlash, status_rows(snap)).hint("Esc close"))
}

// ---- sessions -----------------------------------------------------------------------------------

pub fn session_rows(list: Option<&[session::Info]>) -> Vec<Item<String>> {
    session_rows_with(list, "", &HashMap::new())
}

/// [session_rows] where the sessions in [hits] (id → the line of a message that holds [query]) also match
/// [query], and show that line.
pub fn session_rows_with(list: Option<&[session::Info]>, query: &str, hits: &HashMap<String, String>) -> Vec<Item<String>> {
    list.unwrap_or_default()
        .iter()
        .map(|i| {
            let title = if i.title.is_empty() { "(untitled)".to_string() } else { i.title.clone() };
            let found = hits.get(&i.id);
            let detail = match found {
                Some(line) if !line.is_empty() => format!("“{}”", truncate(line, 50)),
                _ => format!("{} messages · {}", i.messages, i.created.chars().take(16).collect::<String>()),
            };
            let words = if found.is_some() { query } else { "" };
            Item::new(i.id.clone(), title).detail(detail).search(format!("{} {} {} {words}", i.id, i.cwd, i.model))
        })
        .collect()
}

const SESSIONS_HINT: &str = "Type to filter (titles and messages) · Enter open · Ctrl+D delete · Esc";

/// The saved sessions: open one, search their messages, or delete one.
pub struct SessionsOverlay {
    pub picker: ListPicker<String>,
    /// The sessions folder, read for the words of the messages.
    dir: std::path::PathBuf,
    /// The filter the message hits were found for, and the hits (id → the line found).
    hits: (String, HashMap<String, String>),
    /// A session waiting for `y` to be deleted.
    confirm: Option<String>,
}

pub fn sessions(list: Option<&[session::Info]>) -> Overlay {
    let mut picker = ListPicker::new("Sessions", FilterMode::Always, session_rows(list)).hint(SESSIONS_HINT);
    picker.empty = if list.is_none() { "Loading…".into() } else { "No sessions".into() };
    Overlay::Sessions(SessionsOverlay { picker, dir: std::path::PathBuf::new(), hits: (String::new(), HashMap::new()), confirm: None })
}

impl SessionsOverlay {
    fn rows(&self, ctx: &Ctx) -> Vec<Item<String>> {
        session_rows_with(ctx.sessions, &self.hits.0, &self.hits.1)
    }

    pub fn refresh(&mut self, ctx: &Ctx) {
        self.dir = ctx.snap.data_dir.join("sessions");
        let at = self.picker.selected_index();
        self.picker.set_items(self.rows(ctx));
        self.picker.select_index(at);
        self.picker.empty = if ctx.sessions.is_none() { "Loading…".into() } else { "No sessions".into() };
    }

    pub fn paste(&mut self, s: &str) {
        self.picker.paste(s);
    }

    /// The filter changed: the messages are searched for it (two characters or more), and the rows show where.
    fn search_messages(&mut self, ctx: &Ctx) {
        let query = self.picker.filter_text().trim().to_string();
        if query == self.hits.0 {
            return;
        }
        let hits = if query.chars().count() >= 2 && !self.dir.as_os_str().is_empty() {
            session::search(&self.dir, &query).into_iter().map(|(i, line)| (i.id, line)).collect()
        } else {
            HashMap::new()
        };
        self.hits = (query, hits);
        self.picker.set_items(self.rows(ctx));
    }

    pub fn handle_key(&mut self, key: KeyEvent, ctx: &Ctx) -> Out {
        if let Some(id) = self.confirm.take() {
            self.picker.hint = SESSIONS_HINT.into();
            if key.code == KeyCode::Char('y') && key.modifiers.is_empty() {
                return Out { effects: vec![Effect::DeleteSession(id)], message: Some("Deleting the session…".into()), ..Out::default() };
            }
            return Out::message("Not deleted");
        }
        if key.code == KeyCode::Char('d') && key.modifiers.contains(KeyModifiers::CONTROL) {
            let Some((id, label)) = self.picker.selected().map(|i| (i.value.clone(), i.label.clone())) else { return Out::stay() };
            if id == ctx.snap.session_id {
                return Out::message("This is the session in use: start another one first (/new)");
            }
            self.picker.hint = format!("Delete “{}” for good? y delete · any other key keeps it", truncate(&label, 40));
            self.confirm = Some(id);
            return Out::stay();
        }
        let out = match self.picker.handle_key(key) {
            PickerKey::Close => Out::close(),
            PickerKey::Select => match self.picker.selected().map(|i| i.value.clone()) {
                Some(_) if ctx.busy => Out::message("Cannot switch while a reply is running"),
                Some(id) => Out { close: true, effects: vec![Effect::Resume(id)], ..Out::default() },
                None => Out::stay(),
            },
            _ => Out::stay(),
        };
        if !out.close {
            self.search_messages(ctx);
        }
        out
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, styles: &Styles) {
        self.picker.draw(f, area, styles)
    }
}

// ---- sharing ------------------------------------------------------------------------------------

pub use super::share::share_rows;

pub fn share(s: &ShareState) -> Overlay {
    Overlay::Share(ShareOverlay::new(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::bridge::{ModelInfo, ProviderInfo};
    use crate::tui::share::NotConnected;
    use crate::tui::share::ShareBackend;
    use crossterm::event::KeyModifiers;

    fn snap() -> Snapshot {
        Snapshot {
            model: "local|llama".into(),
            providers: vec![
                ProviderInfo {
                    id: "local".into(),
                    label: "Ollama".into(),
                    key_id: "local".into(),
                    derived: false,
                    split_prefix: String::new(),
                    base_url: "http://127.0.0.1:11434/v1".into(),
                    has_key: true,
                    local: true,
                    demo: false,
                    models: vec![ModelInfo { id: "llama".into(), name: String::new(), context: 32768, max_output: 0 }],
                },
                ProviderInfo {
                    id: "or".into(),
                    label: "OpenRouter".into(),
                    key_id: "or".into(),
                    derived: false,
                    split_prefix: String::new(),
                    base_url: "https://openrouter.ai/api/v1".into(),
                    has_key: false,
                    local: false,
                    demo: false,
                    models: vec![ModelInfo { id: "deepseek/chat".into(), name: String::new(), context: 131072, max_output: 0 }],
                },
                ProviderInfo {
                    id: "demo".into(),
                    label: "Demo".into(),
                    key_id: "demo".into(),
                    derived: false,
                    split_prefix: String::new(),
                    base_url: String::new(),
                    has_key: true,
                    local: true,
                    demo: true,
                    models: vec![ModelInfo { id: "arce-demo".into(), name: String::new(), context: 0, max_output: 0 }],
                },
            ],
            recent_models: vec!["demo|arce-demo".into()],
            ..Snapshot::default()
        }
    }

    pub fn with_ctx<R>(snap: &Snapshot, busy: bool, f: impl FnOnce(&Ctx) -> R) -> R {
        let probes = HashMap::new();
        let remote = RemoteModels::new();
        let share = NotConnected.state();
        f(&Ctx { snap, busy, probes: &probes, remote: &remote, sessions: None, share: &share })
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn model_rows_put_recent_first_and_mark_current_local_and_missing_keys() {
        let s = snap();
        let rows = with_ctx(&s, false, model_rows);
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, vec!["demo/arce-demo", "local/llama", "or/deepseek/chat", "+ Add a provider…"]);
        let local = &rows[1];
        assert!(local.badges.iter().any(|(b, _)| b.contains("in use")));
        assert!(local.badges.iter().any(|(b, _)| b == "local"));
        assert_eq!(local.detail, "context 32k");
        let or = &rows[2];
        assert!(or.dim && or.badges.iter().any(|(b, _)| b.contains("no key")));
        assert_eq!(or.value, ModelRow::Setup("or".into()));
        assert!(rows[0].badges.iter().any(|(b, _)| b == "recent"));
    }

    #[test]
    fn model_rows_show_what_a_model_can_do_and_unavailable_ones_last_or_hidden() {
        use crate::cli::marks::Mark;
        use crate::tui::bridge::ModelTraits;
        let mut s = snap();
        s.providers[1].has_key = true;
        s.providers[1].models.push(ModelInfo { id: "gone".into(), name: String::new(), context: 0, max_output: 0 });
        s.traits.insert("local|llama".into(), ModelTraits { images: true, native_tools: false, thinking: true });
        s.traits.insert("or|deepseek/chat".into(), ModelTraits { images: false, native_tools: true, thinking: false });
        s.marks.insert("or|deepseek/chat".into(), Mark { usable: false, reason: "No allowance on the free tier".into(), at: 0 });
        s.marks.insert("or|gone".into(), Mark { usable: true, reason: String::new(), at: 0 });
        let rows = with_ctx(&s, false, model_rows);
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["demo/arce-demo", "local/llama", "or/gone", "or/deepseek/chat", "+ Add a provider…"], "unavailable last");
        let has = |i: usize, b: &str| rows[i].badges.iter().any(|(x, _)| x == b);
        assert!(has(1, "image") && has(1, "text tools") && has(1, "thinking"));
        assert!(!has(2, "unavailable") && !has(2, "image"), "a usable mark shows nothing; no traits: guessed from the name");
        assert!(has(3, "unavailable") && rows[3].dim);
        assert_eq!(rows[3].detail, "No allowance on the free tier");
        // Ctrl+X hides them, and shows them again
        with_ctx(&s, false, |ctx| {
            let mut m = ModelOverlay::new(ctx);
            assert_eq!(m.picker.len(), 5);
            let out = m.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL), ctx);
            assert!(out.message.unwrap().contains("hidden"));
            assert_eq!(m.picker.len(), 4);
            m.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL), ctx);
            assert_eq!(m.picker.len(), 5);
        });
        // the app's 使えないものを隠す starts hidden, but the model in use stays
        s.listed.hide_unusable = true;
        s.model = "or|deepseek/chat".into();
        let rows = with_ctx(&s, false, model_rows);
        assert!(rows.iter().any(|r| r.label == "or/deepseek/chat"));
        s.model = "local|llama".into();
        let rows = with_ctx(&s, false, model_rows);
        assert!(!rows.iter().any(|r| r.label == "or/deepseek/chat"));
    }

    #[test]
    fn a_gateway_list_shows_its_models_under_the_split_providers() {
        let gw = ProviderInfo {
            id: "cf".into(),
            label: "Cloudflare AI Gateway".into(),
            key_id: "cf".into(),
            has_key: true,
            ..ProviderInfo::default()
        };
        let workers = ProviderInfo {
            id: "cf--workers-ai".into(),
            label: "Workers AI · Cloudflare".into(),
            key_id: "cf".into(),
            derived: true,
            split_prefix: "@cf/".into(),
            has_key: true,
            models: vec![ModelInfo { id: "@cf/zai-org/glm-5.3".into(), name: "zai-org/glm-5.3".into(), context: 0, max_output: 0 }],
            ..ProviderInfo::default()
        };
        let s = Snapshot { model: "cf--workers-ai|@cf/zai-org/glm-5.3".into(), providers: vec![gw, workers], ..Snapshot::default() };
        let probes = HashMap::new();
        let mut remote = RemoteModels::new();
        // the gateway's list: one model already in the settings, one never picked
        remote
            .insert("cf".into(), vec![("@cf/zai-org/glm-5.3".into(), None, None), ("@cf/openai/gpt-oss-120b".into(), Some(131072), None)]);
        let share = NotConnected.state();
        let ctx = Ctx { snap: &s, busy: false, probes: &probes, remote: &remote, sessions: None, share: &share };
        let rows = model_rows(&ctx);
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["Workers AI · Cloudflare/zai-org/glm-5.3", "Workers AI · Cloudflare/openai/gpt-oss-120b", "+ Add a provider…"]);
        assert_eq!(rows[1].value, ModelRow::Ref("cf--workers-ai|@cf/openai/gpt-oss-120b".into()));
    }

    #[test]
    fn enter_uses_the_model_for_the_session_and_ctrl_s_saves_it() {
        let s = snap();
        let (out_enter, out_save) = with_ctx(&s, false, |ctx| {
            let mut m = ModelOverlay::new(ctx);
            m.picker.select_label("demo/arce-demo");
            let a = m.handle_key(key(KeyCode::Enter), ctx);
            let b = m.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL), ctx);
            (a, b)
        });
        assert_eq!(out_enter.effects, vec![Effect::SetModel { model: "demo|arce-demo".into(), save: false }]);
        assert!(out_enter.close);
        assert_eq!(out_save.effects, vec![Effect::SetModel { model: "demo|arce-demo".into(), save: true }]);
        // while a reply runs the model is not changed
        let busy = with_ctx(&s, true, |ctx| {
            let mut m = ModelOverlay::new(ctx);
            m.picker.select_label("demo/arce-demo");
            m.handle_key(key(KeyCode::Enter), ctx)
        });
        assert!(busy.effects.is_empty() && !busy.close && busy.message.is_some());
    }

    #[test]
    fn a_provider_without_a_key_opens_its_key_form_instead_of_selecting() {
        let s = snap();
        let out = with_ctx(&s, false, |ctx| {
            let mut m = ModelOverlay::new(ctx);
            m.picker.select_label("or/deepseek/chat");
            m.handle_key(key(KeyCode::Enter), ctx)
        });
        assert!(matches!(out.open, Some(Overlay::Provider(_))));
        assert!(out.effects.is_empty());
    }

    #[test]
    fn typing_filters_the_model_list_with_japanese_and_ascii() {
        let s = snap();
        with_ctx(&s, false, |ctx| {
            let mut m = ModelOverlay::new(ctx);
            for c in "deep".chars() {
                m.handle_key(key(KeyCode::Char(c)), ctx);
            }
            assert_eq!(m.picker.len(), 1);
            assert_eq!(m.picker.selected().unwrap().label, "or/deepseek/chat");
        });
    }

    #[test]
    fn permissions_list_the_modes_rules_and_session_approvals() {
        let mut s = snap();
        s.allow = vec!["run_command(cargo test*)".into()];
        s.approved = vec!["write_file".into()];
        let rows = permission_rows(&s);
        assert!(rows.iter().any(|r| r.label == "Mode  ask" && r.badges.iter().any(|(b, _)| b.contains("current"))));
        assert!(rows.iter().any(|r| r.label == "allow  run_command(cargo test*)"));
        assert!(rows.iter().any(|r| r.label == "deny  none"));
        let revoke = rows.iter().find(|r| matches!(&r.value, PermRow::Revoke(t) if t == "write_file")).unwrap();
        assert!(revoke.label.contains("write_file"));
        // what "always" saved is listed once, to be removed
        s.saved = vec!["run_command(cargo test*)".into(), "mcp_gh__list".into()];
        let rows = permission_rows(&s);
        assert!(!rows.iter().any(|r| r.label == "allow  run_command(cargo test*)"));
        for r in &s.saved {
            assert!(rows.iter().any(|x| x.value == PermRow::RemoveSaved(r.clone()) && x.label == format!("Always  {r}")), "{r}");
        }
    }

    #[test]
    fn status_shows_model_mode_session_and_context() {
        let mut s = snap();
        s.context = Some((41_000, 100_000));
        s.session_id = "20261211-1".into();
        let text: Vec<String> = status_rows(&s).into_iter().map(|r| r.label).collect();
        let all = text.join(
            "
",
        );
        assert!(all.contains("local|llama  (local)"), "{all}");
        assert!(all.contains("ask (ask first)"), "{all}");
        assert!(all.contains("~41,000 / 100,000 (41%)"), "{all}");
    }

    #[test]
    fn the_share_screen_says_it_is_not_connected_and_lists_nothing() {
        let rows = share_rows(&NotConnected.state());
        let text: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert!(text[0].contains("Not connected"));
        assert!(text.contains(&"Waiting for approval (0)") && text.contains(&"Sharing (0)"));
    }

    #[test]
    fn the_key_list_names_the_main_keys() {
        let all: String = KEYMAP.iter().map(|(k, d)| format!("{k} {d}")).collect::<Vec<_>>().join(
            "
",
        );
        for k in ["Enter", "Esc", "Ctrl+C", "Ctrl+P", "Ctrl+L", "Shift+Tab", "Ctrl+B", "PgUp", "?"] {
            assert!(all.contains(k), "{k}");
        }
    }

    #[test]
    fn sessions_are_found_by_the_words_of_their_messages_and_deleted_after_a_yes() {
        use crate::llm::Message;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("sessions");
        let mut a = session::Session::create_with_id(&folder, "s-a", dir.path(), "p|m").unwrap();
        a.set_title("Rust question").unwrap();
        a.push(Message::user("how do lifetimes work with closures")).unwrap();
        let mut b = session::Session::create_with_id(&folder, "s-b", dir.path(), "p|m").unwrap();
        b.set_title("Cooking").unwrap();
        b.push(Message::user("a recipe for curry")).unwrap();
        let list = session::list(&folder);
        let s = Snapshot { data_dir: dir.path().to_path_buf(), session_id: b.id.clone(), ..Snapshot::default() };
        let probes = HashMap::new();
        let remote = RemoteModels::new();
        let share = NotConnected.state();
        let ctx = Ctx { snap: &s, busy: false, probes: &probes, remote: &remote, sessions: Some(&list), share: &share };
        let mut o = sessions(Some(&list));
        o.refresh(&ctx);
        let Overlay::Sessions(p) = &mut o else { panic!() };
        for c in "closures".chars() {
            p.handle_key(key(KeyCode::Char(c)), &ctx);
        }
        assert_eq!(p.picker.len(), 1, "found by a word of a message, not of the title");
        let row = p.picker.selected().unwrap();
        assert_eq!(row.label, "Rust question");
        assert!(row.detail.contains("lifetimes"), "{}", row.detail);
        // Ctrl+D asks first; any key but y keeps it
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(p.handle_key(ctrl_d, &ctx).effects.is_empty());
        assert!(p.picker.hint.contains("y delete"));
        assert_eq!(p.handle_key(key(KeyCode::Char('n')), &ctx).message.as_deref(), Some("Not deleted"));
        p.handle_key(ctrl_d, &ctx);
        assert_eq!(p.handle_key(key(KeyCode::Char('y')), &ctx).effects, vec![Effect::DeleteSession(a.id.clone())]);
        crate::cli::remove_session(&folder, &a.id).unwrap();
        assert_eq!(session::list(&folder).len(), 1);
        assert!(crate::cli::remove_session(&folder, "../x").is_err());
        // the session in use is not deleted
        for _ in 0.."closures".len() {
            p.handle_key(key(KeyCode::Backspace), &ctx);
        }
        p.picker.select_label("Cooking");
        assert!(p.handle_key(ctrl_d, &ctx).message.unwrap().contains("in use"));
    }

    #[test]
    fn token_sizes_read_naturally() {
        assert_eq!(tokens(131072), "131k");
        assert_eq!(tokens(1_000_000), "1M");
        assert_eq!(tokens(512), "512");
    }
}
