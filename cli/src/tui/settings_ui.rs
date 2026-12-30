//! The settings screen: the six categories, then the rows of one category, edited in place. Where a
//! change is written (the user's file or the project's) is chosen with Tab, and the trust rules of
//! the project apply: an untrusted project's file gets nothing that sets a destination or a command.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use serde_json::Value;

use super::bridge::{Scope, check_scope};
use super::editor::Editor;
use super::effect::Effect;
use super::overlays::{Ctx, Out, Overlay, PaletteAction};
use super::picker::{FilterMode, Item, ListPicker, PickerKey};
use super::settings_rows::{CATEGORIES, InfoKind, Kind, ROWS, Row, next_choice, parse, rows_of, show};
use super::style::Styles;
use crate::settings::{self, Settings};
use crate::theme::Token;

struct Edit {
    row: usize,
    ed: Editor,
    error: Option<String>,
}

enum State {
    Categories(ListPicker<usize>),
    Rows { cat: usize, picker: ListPicker<usize>, edit: Option<Edit> },
}

pub struct SettingsOverlay {
    state: State,
    pub scope: Scope,
}

/// The "category" that holds every row, for a search over all of them.
const ALL: usize = usize::MAX;

fn category_picker() -> ListPicker<usize> {
    let items: Vec<Item<usize>> = CATEGORIES.iter().enumerate().map(|(i, (name, sub))| Item::new(i, *name).detail(*sub)).collect();
    ListPicker::new("Settings", FilterMode::OnSlash, items).hint("Enter open · / search all settings · Esc close")
}

/// The rows of category [cat], or of every category for [ALL].
fn rows_in(cat: usize) -> Vec<usize> {
    if cat == ALL { (0..ROWS.len()).collect() } else { rows_of(cat) }
}

/// Whether a row holds a value that can be put back to its default (not a row that opens a screen or shows
/// information).
fn resettable(r: &Row) -> bool {
    !r.key.is_empty() && !matches!(r.kind, Kind::Info(_) | Kind::OpenModel | Kind::OpenProviders | Kind::OpenPermissions)
}

/// The current value of a row.
pub fn value_of(snap: &super::bridge::Snapshot, r: &Row) -> Option<Value> {
    if settings::is_cli_only(r.key) {
        return snap.extras.get(r.key).map(Value::Bool);
    }
    if settings::is_share_key(r.key) {
        return snap.share_settings.get(r.key);
    }
    if let Some(v) = settings::choice_value(&snap.listed, r.key) {
        return Some(v);
    }
    settings::get_value(&snap.settings, r.key)
}

fn default_of(r: &Row) -> Option<Value> {
    if let Some((_, _, d)) = settings::CLI_ONLY_KEYS.iter().find(|(k, _, _)| *k == r.key) {
        return Some(Value::Bool(*d));
    }
    if settings::is_share_key(r.key) {
        return settings::ShareSettings::default().get(r.key);
    }
    if let Some(v) = settings::choice_value(&settings::GuiChoices::default(), r.key) {
        return Some(v);
    }
    settings::get_value(&Settings::default(), r.key)
}

fn info_text(kind: InfoKind, ctx: &Ctx) -> String {
    let s = ctx.snap;
    match kind {
        InfoKind::Version => format!("AInum cli {}", env!("CARGO_PKG_VERSION")),
        InfoKind::UserFile => s.user_file.display().to_string(),
        InfoKind::ProjectFile => s.project_file.display().to_string(),
        InfoKind::Trust => if s.trusted { "Trusted" } else { "Untrusted (trust with ainum trust)" }.to_string(),
        InfoKind::DataDir => s.data_dir.join("sessions").display().to_string(),
        InfoKind::SecretsFile => s.data_dir.join("secrets.json").display().to_string(),
        InfoKind::ShareConnection => if ctx.share.connected {
            "Connected"
        } else if ctx.share.serving {
            "Reconnecting"
        } else {
            "Not connected"
        }
        .to_string(),
        InfoKind::SharePending => format!("{} pending", ctx.share.pending.len()),
        InfoKind::ShareGrants => format!("{} active", ctx.share.grants.len()),
    }
}

fn row_items(cat: usize, scope: Scope, ctx: &Ctx) -> Vec<Item<usize>> {
    rows_in(cat)
        .into_iter()
        .map(|i| {
            let r = &ROWS[i];
            let mut it = Item::new(i, r.label);
            match r.kind {
                Kind::Info(k) => it = it.detail(info_text(k, ctx)),
                Kind::OpenModel => it = it.detail(format!("{}  →", ctx.snap.model)),
                Kind::OpenProviders | Kind::OpenPermissions => it = it.detail("→"),
                _ => {
                    let v = value_of(ctx.snap, r).unwrap_or(Value::Null);
                    it = it.detail(show(&v));
                    if default_of(r).is_some_and(|d| d != v) {
                        it = it.badge("●", Token::Accent);
                    }
                    if r.restart {
                        it = it.badge("*", Token::Amber);
                    }
                    if check_scope(r.key, scope, ctx.snap.trusted).is_err() {
                        it = it.dim(true).badge("needs trust", Token::Amber);
                    }
                }
            }
            if cat == ALL {
                it = it.badge(CATEGORIES[r.category].0, Token::Faint);
            }
            it.search(format!("{} {}", r.key, CATEGORIES[r.category].0))
        })
        .collect()
}

fn rows_hint(scope: Scope) -> String {
    format!("Enter change · d default · Tab save to [{}] · / filter · ● not default · * from next start · Esc back", scope.label())
}

impl SettingsOverlay {
    pub fn new() -> SettingsOverlay {
        SettingsOverlay { state: State::Categories(category_picker()), scope: Scope::User }
    }

    /// Opens straight onto category [cat].
    pub fn at(cat: usize, ctx: &Ctx) -> SettingsOverlay {
        let mut s = SettingsOverlay::new();
        s.open_category(cat, ctx);
        s
    }

    fn open_category(&mut self, cat: usize, ctx: &Ctx) {
        let mut picker =
            ListPicker::new(self.rows_title(cat), FilterMode::OnSlash, row_items(cat, self.scope, ctx)).hint(rows_hint(self.scope));
        picker.empty = "(none)".into();
        self.state = State::Rows { cat, picker, edit: None };
    }

    fn rows_title(&self, cat: usize) -> String {
        let name = if cat == ALL { "All" } else { CATEGORIES[cat].0 };
        format!("Settings · {name} · save to: {}", self.scope.label())
    }

    pub fn paste(&mut self, s: &str) {
        match &mut self.state {
            State::Rows { edit: Some(e), .. } => e.ed.insert_str(&s.replace('\n', " ")),
            State::Rows { picker, .. } => picker.paste(s),
            State::Categories(p) => p.paste(s),
        }
    }

    pub fn refresh(&mut self, ctx: &Ctx) {
        let scope = self.scope;
        let title = match &self.state {
            State::Rows { cat, .. } => Some(self.rows_title(*cat)),
            _ => None,
        };
        if let State::Rows { cat, picker, .. } = &mut self.state {
            let at = picker.selected_index();
            picker.set_items(row_items(*cat, scope, ctx));
            picker.select_index(at);
            if let Some(t) = title {
                picker.title = t;
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, ctx: &Ctx) -> Out {
        let scope = self.scope;
        match &mut self.state {
            // `/` searches every row of every category at once
            State::Categories(_) if key.code == KeyCode::Char('/') && key.modifiers.is_empty() => {
                self.open_category(ALL, ctx);
                if let State::Rows { picker, .. } = &mut self.state {
                    picker.handle_key(key);
                }
                Out::stay()
            }
            State::Categories(p) => match p.handle_key(key) {
                PickerKey::Close => Out::close(),
                PickerKey::Select => {
                    if let Some(cat) = p.selected().map(|i| i.value) {
                        self.open_category(cat, ctx);
                    }
                    Out::stay()
                }
                _ => Out::stay(),
            },
            State::Rows { picker, edit, .. } => {
                if let Some(e) = edit.as_mut() {
                    let (out, done) = Self::edit_key(e, key, scope, ctx);
                    if done {
                        *edit = None;
                    }
                    return out;
                }
                match picker.handle_key(key) {
                    PickerKey::Close => {
                        self.state = State::Categories(category_picker());
                        Out::stay()
                    }
                    PickerKey::Select => {
                        let Some(i) = picker.selected().map(|it| it.value) else { return Out::stay() };
                        self.activate(i, ctx)
                    }
                    PickerKey::Other(k) => match k.code {
                        KeyCode::Tab | KeyCode::BackTab => {
                            self.scope = if self.scope == Scope::User { Scope::Project } else { Scope::User };
                            self.refresh(ctx);
                            Out::message(format!("Save to: {}", self.scope.label()))
                        }
                        KeyCode::Char(' ') => {
                            let Some(i) = (match &self.state {
                                State::Rows { picker, .. } => picker.selected().map(|it| it.value),
                                _ => None,
                            }) else {
                                return Out::stay();
                            };
                            self.activate(i, ctx)
                        }
                        KeyCode::Char('d') if k.modifiers.is_empty() => {
                            let Some(i) = (match &self.state {
                                State::Rows { picker, .. } => picker.selected().map(|it| it.value),
                                _ => None,
                            }) else {
                                return Out::stay();
                            };
                            self.reset(i, ctx)
                        }
                        _ => Out::stay(),
                    },
                    _ => Out::stay(),
                }
            }
        }
    }

    /// `d` on a row: the setting is taken out of the file of the scope, so the next file down (or the default)
    /// applies. The effect carries no value (null) for that.
    fn reset(&mut self, i: usize, ctx: &Ctx) -> Out {
        let r = &ROWS[i];
        if !resettable(r) {
            return Out::message("This row has no value to reset");
        }
        if ctx.busy && r.key == "mode" {
            return Out::message("The mode cannot be changed while a reply is running");
        }
        if let Err(e) = check_scope(r.key, self.scope, ctx.snap.trusted) {
            return Out::message(e.to_string());
        }
        Out::effect(Effect::SetSetting { key: r.key.to_string(), value: Value::Null, scope: self.scope })
    }

    /// Enter on a row: toggle, cycle, start an edit, or open another screen.
    fn activate(&mut self, i: usize, ctx: &Ctx) -> Out {
        let r = &ROWS[i];
        let scope = self.scope;
        let set = |value: Value| -> Out {
            if let Err(e) = check_scope(r.key, scope, ctx.snap.trusted) {
                return Out::message(e.to_string());
            }
            Out::effect(Effect::SetSetting { key: r.key.to_string(), value, scope })
        };
        let current = value_of(ctx.snap, r);
        match r.kind {
            Kind::Info(_) => Out::stay(),
            Kind::OpenModel => Out::open(Overlay::Model(super::overlays::ModelOverlay::new(ctx))),
            Kind::OpenProviders => Out::open(Overlay::Provider(super::provider_ui::ProviderOverlay::new(ctx))),
            Kind::OpenPermissions => Out::open(super::overlays::permissions(ctx.snap)),
            Kind::Bool => {
                if r.key == "ui.mouse" {
                    // takes effect at once
                    let on = !current.and_then(|v| v.as_bool()).unwrap_or(false);
                    let mut out = set(Value::Bool(on));
                    if !out.effects.is_empty() {
                        out.effects.push(Effect::SetMouse(on));
                    }
                    return out;
                }
                set(Value::Bool(!current.and_then(|v| v.as_bool()).unwrap_or(false)))
            }
            Kind::Choice(opts) => {
                if ctx.busy && r.key == "mode" {
                    return Out::message("The mode cannot be changed while a reply is running");
                }
                let now = current.as_ref().and_then(Value::as_str).unwrap_or("");
                set(Value::String(next_choice(opts, now).to_string()))
            }
            Kind::Whole(..) | Kind::Decimal(..) | Kind::OptWhole | Kind::OptDecimal(..) | Kind::Text => {
                if let Err(e) = check_scope(r.key, scope, ctx.snap.trusted) {
                    return Out::message(e.to_string());
                }
                let start = match &current {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
                    Some(v) => v.to_string(),
                };
                if let State::Rows { edit, .. } = &mut self.state {
                    *edit = Some(Edit { row: i, ed: Editor::with_text(&start), error: None });
                }
                Out::stay()
            }
        }
    }

    /// A key while a value is being typed: (what it did, the edit is over).
    fn edit_key(e: &mut Edit, key: KeyEvent, scope: Scope, ctx: &Ctx) -> (Out, bool) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let r = &ROWS[e.row];
        match key.code {
            KeyCode::Esc => (Out::stay(), true),
            KeyCode::Enter => match parse(r.kind, e.ed.text()) {
                Ok(v) => {
                    if let Err(err) = check_scope(r.key, scope, ctx.snap.trusted) {
                        return (Out::message(err.to_string()), true);
                    }
                    (Out::effect(Effect::SetSetting { key: r.key.to_string(), value: v, scope }), true)
                }
                Err(msg) => {
                    e.error = Some(msg);
                    (Out::stay(), false)
                }
            },
            KeyCode::Backspace => {
                e.ed.backspace();
                e.error = None;
                (Out::stay(), false)
            }
            KeyCode::Left => {
                e.ed.left();
                (Out::stay(), false)
            }
            KeyCode::Right => {
                e.ed.right();
                (Out::stay(), false)
            }
            KeyCode::Char('u') if ctrl => {
                e.ed.clear();
                (Out::stay(), false)
            }
            KeyCode::Char(c) if !ctrl => {
                e.ed.insert_char(c);
                e.error = None;
                (Out::stay(), false)
            }
            _ => (Out::stay(), false),
        }
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, styles: &Styles) {
        match &mut self.state {
            State::Categories(p) => p.draw(f, area, styles),
            State::Rows { picker, edit, .. } => {
                // an edit in progress replaces the hint with the text being typed
                if let Some(e) = edit {
                    let r = &ROWS[e.row];
                    let msg = e.error.as_ref().map(|m| format!("  ({m})")).unwrap_or_default();
                    picker.hint = format!("{} › {}▏{msg}  Enter confirm · Esc cancel", r.label, e.ed.text());
                } else {
                    picker.hint = rows_hint(self.scope);
                }
                picker.draw(f, area, styles)
            }
        }
    }

    #[cfg(test)]
    pub fn is_editing(&self) -> bool {
        matches!(&self.state, State::Rows { edit: Some(_), .. })
    }

    #[cfg(test)]
    pub fn category(&self) -> Option<usize> {
        match &self.state {
            State::Rows { cat, .. } => Some(*cat),
            _ => None,
        }
    }
}

impl Default for SettingsOverlay {
    fn default() -> Self {
        SettingsOverlay::new()
    }
}

impl SettingsOverlay {
    /// Palette entries open a category directly.
    pub fn from_action(a: &PaletteAction, ctx: &Ctx) -> Option<SettingsOverlay> {
        match a {
            PaletteAction::Settings(c) => Some(SettingsOverlay::at(*c, ctx)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::bridge::Snapshot;
    use crate::tui::overlays::RemoteModels;
    use crate::tui::share::{NotConnected, ShareBackend};
    use serde_json::json;
    use std::collections::HashMap;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn run<R>(snap: &Snapshot, busy: bool, f: impl FnOnce(&Ctx) -> R) -> R {
        let probes = HashMap::new();
        let remote = RemoteModels::new();
        let share = NotConnected.state();
        f(&Ctx { snap, busy, probes: &probes, remote: &remote, sessions: None, share: &share })
    }

    fn pick(o: &mut SettingsOverlay, _ctx: &Ctx, label: &str) {
        if let State::Rows { picker, .. } = &mut o.state {
            picker.select_label(label);
        }
    }

    #[test]
    fn six_categories_then_the_rows_of_one() {
        let snap = Snapshot::default();
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::new();
            let State::Categories(p) = &o.state else { panic!() };
            let names: Vec<&str> = p.items().iter().map(|i| i.label.as_str()).collect();
            assert_eq!(names, vec!["Models", "Chat & Coding", "Appearance", "Data & Privacy", "Sharing", "Advanced & About"]);
            o.handle_key(key(KeyCode::Down), ctx);
            o.handle_key(key(KeyCode::Down), ctx);
            o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(o.category(), Some(2));
            // Esc goes back to the categories, then closes
            o.handle_key(key(KeyCode::Esc), ctx);
            assert_eq!(o.category(), None);
            assert!(o.handle_key(key(KeyCode::Esc), ctx).close);
        });
    }

    #[test]
    fn a_bool_toggles_a_choice_cycles_and_a_number_is_edited_in_place() {
        let snap = Snapshot::default();
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::at(2, ctx); // Appearance
            pick(&mut o, ctx, "Render Markdown");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(out.effects, vec![Effect::SetSetting { key: "ui.markdown".into(), value: json!(false), scope: Scope::User }]);
            pick(&mut o, ctx, "Show thinking");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(
                out.effects,
                vec![Effect::SetSetting { key: "ui.show_thinking".into(), value: json!("summary"), scope: Scope::User }]
            );
            pick(&mut o, ctx, "Fold code after N lines (0: never)");
            assert!(o.handle_key(key(KeyCode::Enter), ctx).effects.is_empty());
            assert!(o.is_editing());
            for c in "abc".chars() {
                o.handle_key(key(KeyCode::Char(c)), ctx);
            }
            let bad = o.handle_key(key(KeyCode::Enter), ctx);
            assert!(bad.effects.is_empty());
            assert!(o.is_editing(), "a bad value keeps the edit open");
            for _ in 0..3 {
                o.handle_key(key(KeyCode::Backspace), ctx);
            }
            for c in "40".chars() {
                o.handle_key(key(KeyCode::Char(c)), ctx);
            }
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(out.effects, vec![Effect::SetSetting { key: "ui.code_fold_lines".into(), value: json!(40), scope: Scope::User }]);
            let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 28)).unwrap();
            let st = Styles::new(crate::theme::Theme::plain());
            t.draw(|f| o.draw(f, f.area(), &st)).unwrap();
            assert!(!o.is_editing());
        });
    }

    #[test]
    fn the_terminal_only_settings_are_rows_with_their_own_values() {
        let mut snap = Snapshot::default();
        snap.extras.tui = false;
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::at(2, ctx);
            pick(&mut o, ctx, "Full-screen view");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(out.effects, vec![Effect::SetSetting { key: "ui.tui".into(), value: json!(true), scope: Scope::User }]);
            pick(&mut o, ctx, "Mouse (scroll with the wheel)");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(out.effects.len(), 2);
            assert_eq!(out.effects[1], Effect::SetMouse(true));
        });
    }

    #[test]
    fn tab_switches_the_scope_and_an_untrusted_project_gets_no_destinations() {
        let snap = Snapshot { trusted: false, ..Snapshot::default() };
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::at(1, ctx); // Chat & Coding
            // user scope: the HTTP rule can be changed
            pick(&mut o, ctx, "HTTP confirmation");
            assert_eq!(o.handle_key(key(KeyCode::Enter), ctx).effects.len(), 1);
            let out = o.handle_key(key(KeyCode::Tab), ctx);
            assert_eq!(o.scope, Scope::Project);
            assert!(out.message.unwrap().contains("project"));
            // project scope, untrusted: refused, with the reason
            pick(&mut o, ctx, "HTTP confirmation");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert!(out.effects.is_empty());
            assert!(out.message.unwrap().contains("trust"));
            // a plain setting is fine in the project file
            pick(&mut o, ctx, "Tone");
            o.handle_key(key(KeyCode::Enter), ctx);
            for c in "brief".chars() {
                o.handle_key(key(KeyCode::Char(c)), ctx);
            }
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(out.effects, vec![Effect::SetSetting { key: "tone".into(), value: json!("brief"), scope: Scope::Project }]);
        });
        // trusted: allowed
        let snap = Snapshot { trusted: true, ..Snapshot::default() };
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::at(1, ctx);
            o.handle_key(key(KeyCode::Tab), ctx);
            pick(&mut o, ctx, "HTTP confirmation");
            assert_eq!(o.handle_key(key(KeyCode::Enter), ctx).effects.len(), 1);
        });
    }

    #[test]
    fn changed_settings_are_marked_and_restart_ones_too() {
        let mut snap = Snapshot::default();
        snap.settings.ui.markdown = false;
        run(&snap, false, |ctx| {
            let o = SettingsOverlay::at(2, ctx);
            let State::Rows { picker, .. } = &o.state else { panic!() };
            let md = picker.items().iter().find(|i| i.label == "Render Markdown").unwrap();
            assert!(md.badges.iter().any(|(b, _)| b == "●"));
            assert_eq!(md.detail, "off");
            let theme = picker.items().iter().find(|i| i.label.starts_with("Colors")).unwrap();
            assert!(theme.badges.iter().any(|(b, _)| b == "*"));
            assert!(!theme.badges.iter().any(|(b, _)| b == "●"));
        });
    }

    #[test]
    fn rows_that_open_screens_and_information_rows_do_not_write_anything() {
        let snap = Snapshot::default();
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::at(0, ctx);
            pick(&mut o, ctx, "Model");
            assert!(matches!(o.handle_key(key(KeyCode::Enter), ctx).open, Some(Overlay::Model(_))));
            pick(&mut o, ctx, "Providers (endpoints and keys)");
            assert!(matches!(o.handle_key(key(KeyCode::Enter), ctx).open, Some(Overlay::Provider(_))));
            let mut o = SettingsOverlay::at(5, ctx);
            pick(&mut o, ctx, "Version");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert!(out.effects.is_empty() && out.open.is_none());
            let o = SettingsOverlay::at(4, ctx); // Sharing
            let State::Rows { picker, .. } = &o.state else { panic!() };
            assert!(picker.items().iter().any(|i| i.label == "Connection" && i.detail == "Not connected"));
        });
    }

    #[test]
    fn the_mode_is_not_changed_while_a_reply_runs() {
        let snap = Snapshot::default();
        run(&snap, true, |ctx| {
            let mut o = SettingsOverlay::at(1, ctx);
            pick(&mut o, ctx, "Approval mode");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert!(out.effects.is_empty() && out.message.is_some());
        });
    }

    #[test]
    fn slash_on_the_categories_searches_every_row() {
        let snap = Snapshot::default();
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::new();
            o.handle_key(key(KeyCode::Char('/')), ctx);
            assert_eq!(o.category(), Some(ALL));
            for c in "timeout".chars() {
                o.handle_key(key(KeyCode::Char(c)), ctx);
            }
            let State::Rows { picker, .. } = &o.state else { panic!() };
            let found: Vec<&str> = picker.items().iter().map(|i| i.label.as_str()).collect();
            assert!(picker.len() > 3, "rows of several categories: {found:?}");
            assert!(picker.selected().unwrap().badges.iter().any(|(b, _)| b == "Models"), "each row names its category");
            // Enter keeps the filter and edits the row it is on; Esc twice goes back to the categories
            o.handle_key(key(KeyCode::Enter), ctx);
            o.handle_key(key(KeyCode::Enter), ctx);
            assert!(o.is_editing());
            o.handle_key(key(KeyCode::Esc), ctx);
            o.handle_key(key(KeyCode::Esc), ctx);
            o.handle_key(key(KeyCode::Esc), ctx);
            assert_eq!(o.category(), None);
        });
    }

    #[test]
    fn d_puts_a_row_back_to_its_default_in_the_chosen_file() {
        let snap = Snapshot { trusted: false, ..Snapshot::default() };
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::at(2, ctx);
            pick(&mut o, ctx, "Render Markdown");
            let out = o.handle_key(key(KeyCode::Char('d')), ctx);
            assert_eq!(out.effects, vec![Effect::SetSetting { key: "ui.markdown".into(), value: Value::Null, scope: Scope::User }]);
            // a row that opens a screen has nothing to reset
            let mut o = SettingsOverlay::at(0, ctx);
            pick(&mut o, ctx, "Model");
            let out = o.handle_key(key(KeyCode::Char('d')), ctx);
            assert!(out.effects.is_empty() && out.message.is_some());
            // the project's file of an untrusted folder is refused as for a change
            let mut o = SettingsOverlay::at(1, ctx);
            o.handle_key(key(KeyCode::Tab), ctx);
            pick(&mut o, ctx, "HTTP confirmation");
            let out = o.handle_key(key(KeyCode::Char('d')), ctx);
            assert!(out.effects.is_empty() && out.message.unwrap().contains("trust"));
        });
    }

    #[test]
    fn the_title_and_agent_rows_show_the_value_in_effect_and_stay_in_the_users_file() {
        let mut snap = Snapshot { trusted: true, ..Snapshot::default() };
        snap.listed.auto_title = false;
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::at(3, ctx);
            let State::Rows { picker, .. } = &o.state else { panic!() };
            let row = picker.items().iter().find(|i| i.label == "Model-written session names").unwrap();
            assert_eq!(row.detail, "off");
            assert!(row.badges.iter().any(|(b, _)| b == "●"));
            pick(&mut o, ctx, "Model-written session names");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(out.effects, vec![Effect::SetSetting { key: "title.auto".into(), value: json!(true), scope: Scope::User }]);
            o.handle_key(key(KeyCode::Tab), ctx);
            pick(&mut o, ctx, "Model-written session names");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert!(out.effects.is_empty() && out.message.unwrap().contains("user settings file"));
        });
    }

    #[test]
    fn slash_filters_rows_by_label_and_key() {
        let snap = Snapshot::default();
        run(&snap, false, |ctx| {
            let mut o = SettingsOverlay::at(1, ctx);
            o.handle_key(key(KeyCode::Char('/')), ctx);
            for c in "timeout".chars() {
                o.handle_key(key(KeyCode::Char(c)), ctx);
            }
            let State::Rows { picker, .. } = &o.state else { panic!() };
            assert_eq!(picker.len(), 1, "matched by the key text");
            assert!(picker.selected().unwrap().label.contains("Command timeout"));
        });
    }
}
