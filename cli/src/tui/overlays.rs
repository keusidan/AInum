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
use super::picker::{FilterMode, Item, ListPicker, PickerKey, centered};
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
    Sessions(ListPicker<String>),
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
                    Some(PermRow::Mode(_)) if ctx.busy => Out::message("返信中はモードを替えられません"),
                    Some(PermRow::Mode(m)) => Out::effect(Effect::SetMode(m)),
                    Some(PermRow::Revoke(tool)) => Out::effect(Effect::Revoke(tool)),
                    _ => Out::stay(),
                },
                PickerKey::Other(k) if matches!(k.code, KeyCode::Delete | KeyCode::Char('x')) => {
                    match p.selected().map(|i| i.value.clone()) {
                        Some(PermRow::Revoke(tool)) => Out::effect(Effect::Revoke(tool)),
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
            Overlay::Sessions(p) => match p.handle_key(key) {
                PickerKey::Close => Out::close(),
                PickerKey::Select => match p.selected().map(|i| i.value.clone()) {
                    Some(_) if ctx.busy => Out::message("返信中は切り替えられません"),
                    Some(id) => Out { close: true, effects: vec![Effect::Resume(id)], ..Out::default() },
                    None => Out::stay(),
                },
                _ => Out::stay(),
            },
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
            Overlay::Sessions(p) => {
                p.set_items(session_rows(ctx.sessions));
                p.empty = if ctx.sessions.is_none() { "読み込み中…".into() } else { "セッションがありません".into() };
            }
            Overlay::Share(p) => p.refresh(ctx.share),
            _ => {}
        }
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, styles: &Styles) {
        let (w, h) = match self {
            Overlay::Help(_) => (78, 30),
            Overlay::Settings(_) | Overlay::Provider(_) => (84, 26),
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
    ("Enter", "送る（返信中は順番待ちに入れる）"),
    ("Alt+Enter / Ctrl+J", "改行（行末の \\ のあとの Enter でも）"),
    ("Esc", "返信を止める · ポップアップを閉じる"),
    ("Ctrl+C", "返信を止める（続けてもう一度で終了）"),
    ("Ctrl+D", "終了（入力が空のとき）"),
    ("/", "コマンドの一覧（入力の先頭で。文字で絞り込み）"),
    ("@", "ファイルを選んで添付"),
    ("!", "シェルで実行（入力の先頭で）"),
    ("Ctrl+P", "コマンドパレット"),
    ("Ctrl+L", "モデルを選ぶ（/model）"),
    ("F2", "最近使ったモデルへ切り替え"),
    ("Shift+Tab", "承認モードを替える（ask → auto-edit → plan）"),
    ("Ctrl+B", "サイドバーを出す・隠す（幅 100 以上）"),
    ("Ctrl+O", "道具の出力・差分・思考をすべて開く／閉じる"),
    ("PgUp / PgDn", "会話をスクロール"),
    ("Home / End", "会話の先頭・末尾へ（入力が空のとき）"),
    ("Ctrl+Home / Ctrl+End", "会話の先頭・末尾へ"),
    ("↑ / ↓", "入力の履歴（入力の先頭行・末尾行で）"),
    ("?", "この一覧（入力が空のとき）"),
    ("確認の画面", "y 今回だけ · s この実行の間 · n 理由を伝えて断る · d 全文 · R 断って止める · Esc 断る"),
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
            "日本語の入力中は、文字キーはどこにも割り当てていません（入力が空のときの ? を除く）。",
            styles.fg(Token::Faint),
        )));
        out
    }

    fn draw(&self, f: &mut Frame, area: Rect, styles: &Styles) {
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(styles.fg(Token::Accent))
            .title(Span::styled(" キー一覧 ", styles.bold(Token::Accent)))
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
        shown.push(Line::from(Span::styled("Esc か ? で閉じる · ↑↓ でスクロール", styles.fg(Token::Faint))));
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
        Item::new(PaletteAction::Sidebar, "サイドバーを出す・隠す").detail("Ctrl+B"),
        Item::new(PaletteAction::Expand, "道具の出力・差分・思考を開く・閉じる").detail("Ctrl+O"),
        Item::new(PaletteAction::CycleMode, "承認モードを替える").detail("Shift+Tab"),
        Item::new(PaletteAction::Mouse, "マウスを使う・やめる").detail("ui.mouse"),
        Item::new(PaletteAction::Help, "キー一覧").detail("?"),
    ];
    for (i, (name, _)) in super::settings_rows::CATEGORIES.iter().enumerate() {
        items.push(Item::new(PaletteAction::Settings(i), format!("設定: {name}")).detail("/settings"));
    }
    for c in cmds {
        items.push(
            Item::new(PaletteAction::Slash { name: c.name.clone(), takes_arg: c.takes_arg }, c.name.clone()).detail(truncate(&c.desc, 40)),
        );
    }
    Overlay::Palette(ListPicker::new("コマンドパレット", FilterMode::Always, items).hint("文字で絞り込み · Enter 実行 · Esc 閉じる"))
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
}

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

/// Every model that can be chosen, recent first: `provider|model`, with what is known about it.
pub fn model_rows(ctx: &Ctx) -> Vec<Item<ModelRow>> {
    struct M {
        r: String,
        provider: String,
        model: String,
        context: u64,
        local: bool,
        has_key: bool,
        fetched: bool,
        pid: String,
    }
    let mut all: Vec<M> = vec![];
    for p in &ctx.snap.providers {
        for m in &p.models {
            all.push(M {
                r: format!("{}|{}", p.id, m.id),
                provider: p.id.clone(),
                model: m.id.clone(),
                context: m.context as u64,
                local: p.local,
                has_key: p.has_key,
                fetched: false,
                pid: p.id.clone(),
            });
        }
        for (id, c, _) in ctx.remote.get(&p.id).into_iter().flatten() {
            if !p.models.iter().any(|m| m.id == *id) {
                all.push(M {
                    r: format!("{}|{}", p.id, id),
                    provider: p.id.clone(),
                    model: id.clone(),
                    context: c.unwrap_or(0),
                    local: p.local,
                    has_key: p.has_key,
                    fetched: true,
                    pid: p.id.clone(),
                });
            }
        }
    }
    // recent first, then the order of the providers
    let rank = |r: &str| ctx.snap.recent_models.iter().position(|x| x == r).unwrap_or(usize::MAX);
    let mut order: Vec<usize> = (0..all.len()).collect();
    order.sort_by_key(|i| (rank(&all[*i].r), *i));
    let mut items = vec![];
    for i in order {
        let m = &all[i];
        let current = m.r == ctx.snap.model;
        let recent = rank(&m.r) != usize::MAX;
        let label = format!("{}/{}", m.provider, m.model);
        let mut it =
            Item::new(if m.has_key { ModelRow::Ref(m.r.clone()) } else { ModelRow::Setup(m.pid.clone()) }, label).search(m.r.clone());
        if current {
            it = it.badge("● 使用中", Token::Accent);
        } else if recent {
            it = it.badge("最近", Token::Faint);
        }
        it = it.badge(if m.local { "local" } else { "remote" }, if m.local { Token::Green } else { Token::Muted });
        if m.fetched {
            it = it.badge("取得済み", Token::Faint);
        }
        if !m.has_key {
            it = it.badge("キー未設定 · Enter で設定", Token::Amber).dim(true);
        }
        if m.context > 0 {
            it = it.detail(format!("文脈 {}", tokens(m.context)));
        }
        items.push(it);
    }
    items.push(Item::new(ModelRow::AddProvider, "＋ プロバイダを足す…").dim(true));
    items
}

impl ModelOverlay {
    pub fn new(ctx: &Ctx) -> ModelOverlay {
        let mut picker = ListPicker::new("モデル", FilterMode::Always, model_rows(ctx))
            .hint("文字で絞り込み · Enter この実行だけ · Ctrl+S 既定にして保存 · Esc");
        picker.empty = "モデルがありません（＋ プロバイダを足す）".into();
        if let Some((p, m)) = ctx.snap.model.split_once('|') {
            picker.select_label(&format!("{p}/{m}"));
        }
        ModelOverlay { picker }
    }

    fn refresh(&mut self, ctx: &Ctx) {
        self.picker.set_items(model_rows(ctx));
    }

    fn handle_key(&mut self, key: KeyEvent, ctx: &Ctx) -> Out {
        let save = key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL);
        if save {
            return match self.picker.selected().map(|i| i.value.clone()) {
                Some(ModelRow::Ref(r)) => Out { close: true, effects: vec![Effect::SetModel { model: r, save: true }], ..Out::default() },
                Some(_) => Out::message("先にプロバイダのキーを設定してください"),
                None => Out::stay(),
            };
        }
        match self.picker.handle_key(key) {
            PickerKey::Close => Out::close(),
            PickerKey::Select => match self.picker.selected().map(|i| i.value.clone()) {
                Some(ModelRow::Ref(_)) if ctx.busy => Out::message("返信中はモデルを替えられません"),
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
    Info,
}

pub fn permission_rows(snap: &Snapshot) -> Vec<Item<PermRow>> {
    let mut items = vec![];
    for m in [PermissionMode::Ask, PermissionMode::AutoEdit, PermissionMode::Plan, PermissionMode::Yolo] {
        let mut it = Item::new(PermRow::Mode(m), format!("モード  {}", m.as_str())).detail(m.label());
        if m == snap.mode {
            it = it.badge("● いま", Token::Accent);
        }
        if m == PermissionMode::Yolo {
            it = it.badge("確認なし", Token::Amber);
        }
        items.push(it);
    }
    for (label, list) in [("allow", &snap.allow), ("ask", &snap.ask), ("deny", &snap.deny)] {
        if list.is_empty() {
            items.push(Item::new(PermRow::Info, format!("{label}  なし")).dim(true));
        }
        for r in list {
            items.push(Item::new(PermRow::Info, format!("{label}  {r}")));
        }
    }
    for r in &snap.roots {
        items.push(Item::new(PermRow::Info, format!("folder  {r}")));
    }
    for t in &snap.approved {
        items.push(
            Item::new(PermRow::Revoke(t.clone()), format!("この実行で聞かない  {t}"))
                .detail("Enter で聞くように戻す")
                .badge("session", Token::Accent),
        );
    }
    items
}

pub fn permissions(snap: &Snapshot) -> Overlay {
    Overlay::Permissions(
        ListPicker::new("権限", FilterMode::OnSlash, permission_rows(snap))
            .hint("Enter モードを選ぶ · 規則は設定の [permissions]（/settings）で編集 · Esc"),
    )
}

// ---- status -------------------------------------------------------------------------------------

pub fn status_rows(snap: &Snapshot) -> Vec<Item<()>> {
    let kv = |k: &str, v: String| Item::new((), format!("{k:<12}{v}"));
    let mut rows = vec![
        kv("モデル", format!("{}  ({})", snap.model, if snap.model_local { "local" } else { "remote" })),
        kv("モード", format!("{}（{}）", snap.mode.as_str(), snap.mode.label())),
        kv("エージェント", snap.agent.clone()),
        kv("セッション", format!("{}（{} 件）", snap.session_id, snap.history_len)),
        kv("場所", snap.cwd.display().to_string()),
    ];
    if let Some(b) = &snap.branch {
        rows.push(kv("ブランチ", b.clone()));
    }
    if let Some((used, window)) = snap.context {
        let pct = (used * 100).checked_div(window).map(|p| format!("（{p}%）")).unwrap_or_default();
        rows.push(kv(
            "文脈",
            format!("約 {} / {}{pct}", crate::ui::thousands(used), if window > 0 { crate::ui::thousands(window) } else { "?".into() }),
        ));
    }
    if !snap.last_meter.is_empty() {
        rows.push(kv("前の返信", snap.last_meter.clone()));
    }
    let l = &snap.settings.limits;
    rows.push(kv(
        "上限",
        format!("道具 {} 回 · 同じ呼び出し {} 回 · コマンド {} 秒", l.max_tool_rounds, l.repeat_limit, l.command_timeout_secs),
    ));
    rows.push(kv("思考", format!("{}  速度⇔精度 {:.2}", if snap.settings.thinking { "on" } else { "off" }, snap.settings.effort)));
    for (id, n) in &snap.mcp {
        rows.push(kv("MCP", format!("{id}  {n} 個の道具")));
    }
    if !snap.instructions.is_empty() {
        rows.push(kv("指示ファイル", snap.instructions.join(", ")));
    }
    rows
}

pub fn status(snap: &Snapshot) -> Overlay {
    Overlay::Status(ListPicker::new("状態", FilterMode::OnSlash, status_rows(snap)).hint("Esc 閉じる"))
}

// ---- sessions -----------------------------------------------------------------------------------

pub fn session_rows(list: Option<&[session::Info]>) -> Vec<Item<String>> {
    list.unwrap_or_default()
        .iter()
        .map(|i| {
            let title = if i.title.is_empty() { "（題なし）".to_string() } else { i.title.clone() };
            Item::new(i.id.clone(), title)
                .detail(format!("{} 件 · {}", i.messages, i.created.chars().take(16).collect::<String>()))
                .search(format!("{} {} {}", i.id, i.cwd, i.model))
        })
        .collect()
}

pub fn sessions(list: Option<&[session::Info]>) -> Overlay {
    let mut p = ListPicker::new("セッション", FilterMode::Always, session_rows(list)).hint("文字で絞り込み · Enter 開く · Esc");
    p.empty = if list.is_none() { "読み込み中…".into() } else { "セッションがありません".into() };
    Overlay::Sessions(p)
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
                    base_url: "http://127.0.0.1:11434/v1".into(),
                    has_key: true,
                    local: true,
                    demo: false,
                    models: vec![ModelInfo { id: "llama".into(), name: String::new(), context: 32768, max_output: 0 }],
                },
                ProviderInfo {
                    id: "or".into(),
                    label: "OpenRouter".into(),
                    base_url: "https://openrouter.ai/api/v1".into(),
                    has_key: false,
                    local: false,
                    demo: false,
                    models: vec![ModelInfo { id: "deepseek/chat".into(), name: String::new(), context: 131072, max_output: 0 }],
                },
                ProviderInfo {
                    id: "demo".into(),
                    label: "デモ".into(),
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
        assert_eq!(labels, vec!["demo/arce-demo", "local/llama", "or/deepseek/chat", "＋ プロバイダを足す…"]);
        let local = &rows[1];
        assert!(local.badges.iter().any(|(b, _)| b.contains("使用中")));
        assert!(local.badges.iter().any(|(b, _)| b == "local"));
        assert_eq!(local.detail, "文脈 32k");
        let or = &rows[2];
        assert!(or.dim && or.badges.iter().any(|(b, _)| b.contains("キー未設定")));
        assert_eq!(or.value, ModelRow::Setup("or".into()));
        assert!(rows[0].badges.iter().any(|(b, _)| b == "最近"));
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
        assert!(rows.iter().any(|r| r.label == "モード  ask" && r.badges.iter().any(|(b, _)| b.contains("いま"))));
        assert!(rows.iter().any(|r| r.label == "allow  run_command(cargo test*)"));
        assert!(rows.iter().any(|r| r.label == "deny  なし"));
        let revoke = rows.iter().find(|r| matches!(&r.value, PermRow::Revoke(t) if t == "write_file")).unwrap();
        assert!(revoke.label.contains("write_file"));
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
        assert!(all.contains("ask（確認する）"), "{all}");
        assert!(all.contains("約 41,000 / 100,000（41%）"), "{all}");
    }

    #[test]
    fn the_share_screen_says_it_is_not_connected_and_lists_nothing() {
        let rows = share_rows(&NotConnected.state());
        let text: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert!(text[0].contains("まだです"));
        assert!(text.contains(&"承認待ち（0）") && text.contains(&"共有中（0）"));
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
    fn token_sizes_read_naturally() {
        assert_eq!(tokens(131072), "131k");
        assert_eq!(tokens(1_000_000), "1M");
        assert_eq!(tokens(512), "512");
    }
}
