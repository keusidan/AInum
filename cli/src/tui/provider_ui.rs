//! The provider screen: the list of connections with their status (test, refresh the model list),
//! their models, and the forms to add a provider or set its key.
//!
//! A key typed or pasted here goes through a masked field into [`Secret`] and from there only into
//! the secret store (`secrets.json`); it is not kept in the screen's state after the form closes, not
//! printed, and never written to a settings file.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::effect::{Effect, Secret};
use super::overlays::{Ctx, Out, Overlay, ProbeState, tokens};
use super::picker::{FilterMode, Item, ListPicker, PickerKey, action_char};
use super::style::Styles;
use super::text::{truncate, width, wrap_plain};
use crate::provider::ProviderConfig;
use crate::theme::Token;

#[derive(Clone)]
pub struct Field {
    pub label: String,
    pub value: String,
    pub masked: bool,
    pub optional: bool,
    pub hint: String,
}

impl Field {
    fn new(label: &str, value: &str) -> Field {
        Field { label: label.into(), value: value.into(), masked: false, optional: false, hint: String::new() }
    }
    fn masked(mut self) -> Field {
        self.masked = true;
        self
    }
    fn optional(mut self) -> Field {
        self.optional = true;
        self
    }
    fn hint(mut self, h: &str) -> Field {
        self.hint = h.into();
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormKind {
    AddProvider { preset: Option<String> },
    EditProvider { id: String },
    SetKey { id: String },
    AddModel { provider: String },
}

#[derive(Clone)]
pub struct Form {
    pub title: String,
    pub kind: FormKind,
    pub fields: Vec<Field>,
    pub focus: usize,
    pub error: Option<String>,
}

// a derived Debug would print the key
impl std::fmt::Debug for Form {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let fields: Vec<String> =
            self.fields.iter().map(|x| format!("{}={}", x.label, if x.masked { "***".to_string() } else { x.value.clone() })).collect();
        write!(f, "Form({}, {})", self.title, fields.join(", "))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum FormOut {
    Stay,
    Cancel,
    Submit,
}

impl Form {
    pub fn add_provider(preset: Option<&ProviderConfig>) -> Form {
        let (id, url) = preset.map(|p| (p.id.as_str(), p.base_url.as_str())).unwrap_or(("", ""));
        Form {
            title: "Add a provider".into(),
            kind: FormKind::AddProvider { preset: preset.map(|p| p.id.clone()) },
            fields: vec![
                Field::new("ID", id).hint("lowercase letters, digits and - _ ."),
                Field::new("URL", url).hint("e.g. https://openrouter.ai/api/v1 (OpenAI-compatible)"),
                Field::new("API key", "")
                    .masked()
                    .optional()
                    .hint("Saved only in secrets.json on this machine. May be empty for a local server"),
            ],
            focus: if preset.is_some() { 2 } else { 0 },
            error: None,
        }
    }

    pub fn edit_provider(id: &str, url: &str) -> Form {
        Form {
            title: format!("Edit {id}"),
            kind: FormKind::EditProvider { id: id.into() },
            fields: vec![
                Field::new("URL", url),
                Field::new("API key", "").masked().optional().hint("Leave empty and press Enter to keep the current key"),
            ],
            focus: 0,
            error: None,
        }
    }

    pub fn set_key(id: &str) -> Form {
        Form {
            title: format!("API key for {id}"),
            kind: FormKind::SetKey { id: id.into() },
            fields: vec![
                Field::new("API key", "").masked().hint("You can paste it. It is not shown on screen and is saved only in secrets.json"),
            ],
            focus: 0,
            error: None,
        }
    }

    pub fn add_model(provider: &str) -> Form {
        Form {
            title: format!("Add a model to {provider}"),
            kind: FormKind::AddModel { provider: provider.into() },
            fields: vec![
                Field::new("Model ID", "").hint("e.g. deepseek/deepseek-chat"),
                Field::new("Context (tokens)", "").optional().hint("If known. Works when empty"),
                Field::new("Max output (tokens)", "").optional(),
            ],
            focus: 0,
            error: None,
        }
    }

    pub fn paste(&mut self, s: &str) {
        let one_line: String = s.chars().filter(|c| !c.is_control()).collect();
        self.fields[self.focus].value.push_str(one_line.trim());
        self.error = None;
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> FormOut {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => FormOut::Cancel,
            KeyCode::Tab | KeyCode::Down => {
                self.focus = (self.focus + 1) % self.fields.len();
                FormOut::Stay
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.focus = (self.focus + self.fields.len() - 1) % self.fields.len();
                FormOut::Stay
            }
            KeyCode::Enter => {
                if self.focus + 1 < self.fields.len() {
                    self.focus += 1;
                    FormOut::Stay
                } else {
                    FormOut::Submit
                }
            }
            KeyCode::Backspace => {
                self.fields[self.focus].value.pop();
                self.error = None;
                FormOut::Stay
            }
            KeyCode::Char('u') if ctrl => {
                self.fields[self.focus].value.clear();
                FormOut::Stay
            }
            KeyCode::Char(c) if !ctrl && !c.is_control() => {
                self.fields[self.focus].value.push(c);
                self.error = None;
                FormOut::Stay
            }
            _ => FormOut::Stay,
        }
    }

    /// The effect the form asks for, or why it cannot be sent yet.
    pub fn submit(&self, ctx: &Ctx) -> Result<Effect, String> {
        let v = |i: usize| self.fields[i].value.trim().to_string();
        let url_ok = |u: &str| -> Result<(), String> {
            let parsed = reqwest::Url::parse(u).map_err(|_| "The URL is not valid (start it with https://…)".to_string())?;
            if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
                return Err("Start the URL with http:// or https://".into());
            }
            Ok(())
        };
        match &self.kind {
            FormKind::AddProvider { preset } => {
                let id = v(0).to_lowercase();
                if !crate::secrets::valid_id(&id) {
                    return Err("Use only lowercase letters, digits and - _ . in the ID".into());
                }
                if ctx.snap.providers.iter().any(|p| p.id == id) {
                    return Err(format!("{id} already exists"));
                }
                let url = v(1);
                url_ok(&url)?;
                let mut p =
                    preset.as_ref().and_then(|pid| crate::presets::presets().into_iter().find(|p| p.id == *pid)).unwrap_or_default();
                p.id = id.clone();
                p.base_url = url.clone();
                let problems = p.problems();
                if !problems.is_empty() {
                    return Err(problems.join(" / "));
                }
                let key = v(2);
                Ok(Effect::AddProvider { preset: preset.clone(), id, url, key: Secret::new(key) })
            }
            FormKind::EditProvider { id } => {
                let url = v(0);
                url_ok(&url)?;
                let key = v(1);
                Ok(Effect::EditProvider { id: id.clone(), url, key: (!key.is_empty()).then(|| Secret::new(key)) })
            }
            FormKind::SetKey { id } => {
                let key = v(0);
                if key.is_empty() {
                    return Err("The key is empty".into());
                }
                let url = ctx.snap.providers.iter().find(|p| p.id == *id).map(|p| p.base_url.clone()).unwrap_or_default();
                Ok(Effect::EditProvider { id: id.clone(), url, key: Some(Secret::new(key)) })
            }
            FormKind::AddModel { provider } => {
                let model = v(0);
                if model.is_empty() || model.contains(char::is_whitespace) || model.contains('|') {
                    return Err("The model ID must not contain spaces or |".into());
                }
                let num = |i: usize| -> Result<Option<u64>, String> {
                    let t = v(i);
                    if t.is_empty() {
                        Ok(None)
                    } else {
                        t.parse::<u64>().map(Some).map_err(|_| "Enter tokens as a whole number".to_string())
                    }
                };
                Ok(Effect::AddModel { provider: provider.clone(), model, context: num(1)?, max_output: num(2)? })
            }
        }
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, styles: &Styles) {
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(styles.fg(Token::Accent))
            .title(Span::styled(format!(" {} ", self.title), styles.bold(Token::Accent)))
            .style(styles.base());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let w = inner.width as usize;
        let mut lines: Vec<Line<'static>> = vec![];
        for (i, fld) in self.fields.iter().enumerate() {
            let focus = i == self.focus;
            let opt = if fld.optional { " (optional)" } else { "" };
            lines.push(Line::from(vec![
                Span::styled(if focus { "▸ " } else { "  " }, styles.bold(Token::Accent)),
                Span::styled(format!("{}{opt}", fld.label), if focus { styles.bold(Token::Ink) } else { styles.fg(Token::Muted) }),
            ]));
            let shown = if fld.masked {
                let n = fld.value.chars().count();
                if n == 0 { String::new() } else { format!("{}  ({n} chars)", "•".repeat(n.min(40))) }
            } else {
                fld.value.clone()
            };
            let mut spans = vec![Span::raw("    "), Span::styled(truncate(&shown, w.saturating_sub(8)), styles.fg(Token::Ink))];
            if focus {
                spans.push(Span::styled("▏", styles.fg(Token::Accent)));
            }
            lines.push(Line::from(spans));
            if focus && !fld.hint.is_empty() {
                for h in wrap_plain(&fld.hint, w.saturating_sub(6)) {
                    lines.push(Line::from(Span::styled(format!("    {h}"), styles.fg(Token::Faint))));
                }
            }
            lines.push(Line::default());
        }
        if let Some(e) = &self.error {
            for l in wrap_plain(e, w.saturating_sub(2)) {
                lines.push(Line::from(Span::styled(l, styles.fg(Token::Red))));
            }
        }
        let rows = inner.height as usize;
        lines.truncate(rows.saturating_sub(1));
        while lines.len() + 1 < rows {
            lines.push(Line::default());
        }
        lines.push(Line::from(Span::styled("Tab next field · Enter confirm · Esc back", styles.fg(Token::Faint))));
        f.render_widget(Paragraph::new(lines), inner);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelAdd {
    Use(String),
    Add { provider: String, model: String, context: Option<u64>, max_output: Option<u64> },
    Manual,
}

enum PMode {
    List(ListPicker<String>),
    Models { pid: String, picker: ListPicker<ModelAdd> },
    Presets(ListPicker<Option<String>>),
    Form(Form),
}

pub struct ProviderOverlay {
    mode: PMode,
    message: Option<(String, bool)>,
    /// after the next successful test, show this provider's models
    open_models: Option<String>,
    /// the provider that a second `d` deletes (the first only asks)
    pending_delete: Option<String>,
}

fn host(url: &str) -> String {
    reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| url.to_string())
}

fn provider_rows(ctx: &Ctx) -> Vec<Item<String>> {
    ctx.snap
        .providers
        .iter()
        // a provider split from a gateway is set up through the gateway
        .filter(|p| !p.derived)
        .map(|p| {
            let mut it = Item::new(p.id.clone(), format!("{}  {}", p.id, p.label)).detail(if p.demo {
                "no network".into()
            } else {
                host(&p.base_url)
            });
            if p.demo {
                return it.dim(true);
            }
            match ctx.probes.get(&p.id) {
                Some(ProbeState::Pending) => it = it.badge("… checking", Token::Muted),
                Some(ProbeState::Ok { millis, count }) => it = it.badge(format!("● {millis}ms · models: {count}"), Token::Green),
                Some(ProbeState::Err(_)) => it = it.badge("● error", Token::Red),
                None => it = it.badge("○ unchecked", Token::Faint),
            }
            if !p.has_key {
                it = it.badge("no key", Token::Amber);
            }
            it
        })
        .collect()
}

fn list_picker(ctx: &Ctx) -> ListPicker<String> {
    let mut p = ListPicker::new("Providers", FilterMode::OnSlash, provider_rows(ctx))
        .hint("/ filter · Ctrl+T test · Ctrl+R model list · Ctrl+K key · Ctrl+E URL · Ctrl+A add · Ctrl+D delete · Enter models · Esc");
    p.empty = "No providers (Ctrl+A to add)".into();
    p
}

fn models_picker(pid: &str, ctx: &Ctx) -> ListPicker<ModelAdd> {
    let mut items: Vec<Item<ModelAdd>> = vec![];
    let provider = ctx.snap.providers.iter().find(|p| p.id == pid);
    if let Some(p) = provider {
        for m in &p.models {
            let mut it = Item::new(ModelAdd::Use(format!("{}|{}", p.id, m.id)), m.id.clone()).badge("✓ added", Token::Green);
            if m.context > 0 {
                it = it.detail(format!("context {}", tokens(m.context as u64)));
            }
            if format!("{}|{}", p.id, m.id) == ctx.snap.model {
                it = it.badge("● in use", Token::Accent);
            }
            items.push(it);
        }
        for (id, c, o) in ctx.remote.get(pid).into_iter().flatten() {
            if p.models.iter().any(|m| m.id == *id) {
                continue;
            }
            let mut it = Item::new(ModelAdd::Add { provider: pid.into(), model: id.clone(), context: *c, max_output: *o }, id.clone())
                .badge("+ Enter to add", Token::Accent)
                .dim(true);
            if let Some(c) = c {
                it = it.detail(format!("context {}", tokens(*c)));
            }
            items.push(it);
        }
    }
    items.push(Item::new(ModelAdd::Manual, "+ Enter a model ID to add…").dim(true));
    let mut p = ListPicker::new(format!("Models of {pid}"), FilterMode::Always, items)
        .hint("Type to filter · Enter use or add · Ctrl+R refetch the list · Esc");
    p.empty = "No models (Ctrl+R to fetch the provider's list)".into();
    p
}

impl ProviderOverlay {
    pub fn new(ctx: &Ctx) -> ProviderOverlay {
        ProviderOverlay { mode: PMode::List(list_picker(ctx)), message: None, open_models: None, pending_delete: None }
    }

    /// Straight to adding a provider (the preset list).
    pub fn add(ctx: &Ctx) -> ProviderOverlay {
        let mut o = ProviderOverlay::new(ctx);
        o.mode = PMode::Presets(presets_picker());
        o
    }

    /// Straight to the key form of [pid].
    pub fn set_key(ctx: &Ctx, pid: &str) -> ProviderOverlay {
        let mut o = ProviderOverlay::new(ctx);
        o.mode = PMode::Form(Form::set_key(pid));
        o
    }

    pub fn paste(&mut self, s: &str) {
        match &mut self.mode {
            PMode::Form(f) => f.paste(s),
            PMode::Models { picker, .. } => picker.paste(s),
            _ => {}
        }
    }

    pub fn refresh(&mut self, ctx: &Ctx) {
        match &mut self.mode {
            PMode::List(p) => {
                let at = p.selected_index();
                p.set_items(provider_rows(ctx));
                p.select_index(at);
                if let Some(id) = p.selected().map(|i| i.value.clone()) {
                    self.message = match ctx.probes.get(&id) {
                        Some(ProbeState::Err(e)) => Some((format!("{id}: {e}"), true)),
                        Some(ProbeState::Ok { .. }) if self.message.as_ref().is_some_and(|(_, err)| *err) => None,
                        _ => self.message.take(),
                    };
                }
            }
            PMode::Models { pid, picker } => {
                let at = picker.selected_index();
                *picker = models_picker(pid, ctx);
                picker.select_index(at);
            }
            _ => {}
        }
        if let Some(pid) = self.open_models.clone()
            && matches!(ctx.probes.get(&pid), Some(ProbeState::Ok { .. }))
        {
            self.open_models = None;
            self.mode = PMode::Models { picker: models_picker(&pid, ctx), pid };
            self.message = None;
        }
        if let Some(pid) = &self.open_models
            && let Some(ProbeState::Err(e)) = ctx.probes.get(pid)
        {
            self.message = Some((format!("{pid}: {e}"), true));
            self.open_models = None;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, ctx: &Ctx) -> Out {
        match &mut self.mode {
            PMode::Form(form) => match form.handle_key(key) {
                FormOut::Stay => Out::stay(),
                FormOut::Cancel => {
                    self.mode = PMode::List(list_picker(ctx));
                    Out::stay()
                }
                FormOut::Submit => match form.submit(ctx) {
                    Ok(effect) => {
                        // the form (and the key in it) is dropped here
                        self.mode = PMode::List(list_picker(ctx));
                        self.message = Some(("Saving…".into(), false));
                        Out::effect(effect)
                    }
                    Err(e) => {
                        form.error = Some(e);
                        Out::stay()
                    }
                },
            },
            PMode::Presets(p) => match p.handle_key(key) {
                PickerKey::Close => {
                    self.mode = PMode::List(list_picker(ctx));
                    Out::stay()
                }
                PickerKey::Select => {
                    let sel = p.selected().map(|i| i.value.clone());
                    let preset = sel.flatten().and_then(|id| crate::presets::presets().into_iter().find(|p| p.id == id));
                    self.mode = PMode::Form(Form::add_provider(preset.as_ref()));
                    Out::stay()
                }
                _ => Out::stay(),
            },
            PMode::Models { pid, picker } => {
                let pid = pid.clone();
                match picker.handle_key(key) {
                    PickerKey::Close => {
                        self.mode = PMode::List(list_picker(ctx));
                        Out::stay()
                    }
                    PickerKey::Select => match picker.selected().map(|i| i.value.clone()) {
                        Some(ModelAdd::Use(_)) if ctx.busy => Out::message("The model cannot be changed while a reply is running"),
                        Some(ModelAdd::Use(r)) => {
                            Out { close: true, effects: vec![Effect::SetModel { model: r, save: false }], ..Out::default() }
                        }
                        Some(ModelAdd::Add { provider, model, context, max_output }) => {
                            self.message = Some((format!("Adding {model}…"), false));
                            Out::effect(Effect::AddModel { provider, model, context, max_output })
                        }
                        Some(ModelAdd::Manual) => {
                            self.mode = PMode::Form(Form::add_model(&pid));
                            Out::stay()
                        }
                        None => Out::stay(),
                    },
                    // the filter takes every letter here, so the refetch is Ctrl+R
                    PickerKey::Other(k) if action_char(&k) == Some('r') => Out::effect(Effect::Probe(pid)),
                    _ => Out::stay(),
                }
            }
            PMode::List(p) => {
                let sel = p.selected().map(|i| i.value.clone());
                let is_demo = sel.as_deref() == Some("demo");
                // a delete is asked for again with any other key in between
                let pending = self.pending_delete.take();
                match p.handle_key(key) {
                    PickerKey::Close => Out::close(),
                    PickerKey::Select => {
                        if let Some(id) = sel {
                            self.mode = PMode::Models { picker: models_picker(&id, ctx), pid: id };
                        }
                        Out::stay()
                    }
                    PickerKey::Other(k) => match (action_char(&k), sel) {
                        (Some('a'), _) => {
                            self.mode = PMode::Presets(presets_picker());
                            Out::stay()
                        }
                        (Some('t' | 'r' | 'k' | 'e'), Some(_)) if is_demo => Out::message("The demo provider cannot be configured"),
                        (Some('d'), Some(_)) if is_demo => Out::message("The demo provider cannot be deleted"),
                        (Some('d'), Some(id)) if crate::share::is_shared_provider(&id) => {
                            Out::message("A shared provider is removed with ainum share leave")
                        }
                        (Some('d'), Some(id)) if ctx.snap.model.split('|').next() == Some(id.as_str()) => {
                            Out::message(format!("{id} is in use: pick a model of another provider first"))
                        }
                        (Some('d'), Some(id)) if pending.as_deref() == Some(id.as_str()) => {
                            self.message = Some((format!("Deleting {id}…"), false));
                            Out::effect(Effect::RemoveProvider(id))
                        }
                        (Some('d'), Some(id)) => {
                            self.message = Some((format!("Press Ctrl+D again to delete {id} and its key"), true));
                            self.pending_delete = Some(id);
                            Out::stay()
                        }
                        (Some('t'), Some(id)) => {
                            self.message = Some((format!("Checking {id}…"), false));
                            Out::effect(Effect::Probe(id))
                        }
                        (Some('r'), Some(id)) => {
                            self.open_models = Some(id.clone());
                            self.message = Some((format!("Fetching the model list of {id}…"), false));
                            Out::effect(Effect::Probe(id))
                        }
                        (Some('k' | 'e'), Some(id)) if crate::share::is_shared_provider(&id) => {
                            Out::message("A shared provider has no key (to stop using it: ainum share leave)")
                        }
                        (Some('k'), Some(id)) => {
                            self.mode = PMode::Form(Form::set_key(&id));
                            Out::stay()
                        }
                        (Some('e'), Some(id)) => {
                            let url = ctx.snap.providers.iter().find(|p| p.id == id).map(|p| p.base_url.clone()).unwrap_or_default();
                            self.mode = PMode::Form(Form::edit_provider(&id, &url));
                            Out::stay()
                        }
                        _ => Out::stay(),
                    },
                    _ => Out::stay(),
                }
            }
        }
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, styles: &Styles) {
        // the message sits on the line above the hint, inside the box
        match &mut self.mode {
            PMode::Form(form) => form.draw(f, area, styles),
            PMode::Presets(p) => p.draw(f, area, styles),
            PMode::Models { picker, .. } => picker.draw(f, area, styles),
            PMode::List(p) => {
                p.draw(f, area, styles);
                if let Some((m, err)) = &self.message
                    && area.height > 4
                {
                    let r = Rect { x: area.x + 1, y: area.y + area.height - 3, width: area.width.saturating_sub(2), height: 1 };
                    let tok = if *err { Token::Red } else { Token::Muted };
                    let text = truncate(m, r.width as usize);
                    let pad = r.width as usize - width(&text);
                    f.render_widget(Paragraph::new(Line::from(Span::styled(format!("{text}{}", " ".repeat(pad)), styles.fg(tok)))), r);
                }
            }
        }
    }

    #[cfg(test)]
    pub fn in_form(&self) -> Option<&Form> {
        match &self.mode {
            PMode::Form(f) => Some(f),
            _ => None,
        }
    }
}

fn presets_picker() -> ListPicker<Option<String>> {
    let mut items: Vec<Item<Option<String>>> = crate::presets::presets()
        .into_iter()
        .map(|p| Item::new(Some(p.id.clone()), p.id.clone()).detail(p.name.clone()).search(p.base_url))
        .collect();
    items.push(Item::new(None, "Custom (enter a URL)").dim(true));
    ListPicker::new("Add a provider", FilterMode::Always, items).hint("Type to filter · Enter choose · Esc back")
}

impl From<ProviderOverlay> for Overlay {
    fn from(p: ProviderOverlay) -> Overlay {
        Overlay::Provider(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::bridge::{ModelInfo, ProviderInfo, Snapshot};
    use crate::tui::overlays::{ProbeState, RemoteModels};
    use crate::tui::share::{NotConnected, ShareBackend};
    use std::collections::HashMap;

    fn snap() -> Snapshot {
        Snapshot {
            providers: vec![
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
                    models: vec![ModelInfo { id: "a/b".into(), name: String::new(), context: 8192, max_output: 0 }],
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
                    models: vec![],
                },
            ],
            ..Snapshot::default()
        }
    }

    fn run<R>(s: &Snapshot, probes: &HashMap<String, ProbeState>, remote: &RemoteModels, f: impl FnOnce(&Ctx) -> R) -> R {
        let share = NotConnected.state();
        f(&Ctx { snap: s, busy: false, probes, remote, sessions: None, share: &share })
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn type_text(o: &mut ProviderOverlay, ctx: &Ctx, text: &str) {
        for c in text.chars() {
            o.handle_key(key(KeyCode::Char(c)), ctx);
        }
    }

    #[test]
    fn t_tests_r_refreshes_k_asks_for_the_key_and_a_adds() {
        let s = snap();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let mut o = ProviderOverlay::new(ctx);
            assert_eq!(o.handle_key(key(KeyCode::Char('t')), ctx).effects, vec![Effect::Probe("or".into())]);
            let r = o.handle_key(key(KeyCode::Char('r')), ctx);
            assert_eq!(r.effects, vec![Effect::Probe("or".into())]);
            assert_eq!(o.open_models.as_deref(), Some("or"));
            o.handle_key(key(KeyCode::Esc), ctx);
            o.handle_key(key(KeyCode::Char('k')), ctx);
            assert!(o.in_form().is_some_and(|f| f.kind == FormKind::SetKey { id: "or".into() }));
            o.handle_key(key(KeyCode::Esc), ctx);
            assert!(o.in_form().is_none());
            o.handle_key(key(KeyCode::Char('a')), ctx);
            assert!(matches!(o.mode, PMode::Presets(_)));
        });
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn ctrl_letters_act_even_while_the_filter_is_typed_into() {
        let s = snap();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let mut o = ProviderOverlay::new(ctx);
            o.handle_key(key(KeyCode::Char('/')), ctx);
            type_text(&mut o, ctx, "or");
            // the letters went to the filter
            assert!(matches!(&o.mode, PMode::List(p) if p.filter_text() == "or"));
            assert_eq!(o.handle_key(ctrl('t'), ctx).effects, vec![Effect::Probe("or".into())]);
            assert!(o.handle_key(ctrl('d'), ctx).effects.is_empty());
            assert!(o.message.as_ref().is_some_and(|(m, _)| m.contains("Press Ctrl+D again")));
            assert_eq!(o.handle_key(ctrl('d'), ctx).effects, vec![Effect::RemoveProvider("or".into())]);
            o.handle_key(ctrl('a'), ctx);
            assert!(matches!(o.mode, PMode::Presets(_)));
        });
    }

    #[test]
    fn in_the_model_list_r_is_text_and_ctrl_r_refetches() {
        let s = snap();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let mut o = ProviderOverlay::new(ctx);
            o.handle_key(key(KeyCode::Enter), ctx);
            assert!(matches!(o.mode, PMode::Models { .. }));
            assert!(o.handle_key(key(KeyCode::Char('r')), ctx).effects.is_empty());
            assert!(matches!(&o.mode, PMode::Models { picker, .. } if picker.filter_text() == "r"));
            assert_eq!(o.handle_key(ctrl('r'), ctx).effects, vec![Effect::Probe("or".into())]);
        });
    }

    #[test]
    fn d_asks_once_and_deletes_on_the_second_press() {
        let s = snap();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let mut o = ProviderOverlay::new(ctx);
            assert!(o.handle_key(key(KeyCode::Char('d')), ctx).effects.is_empty());
            assert!(o.message.as_ref().is_some_and(|(m, _)| m.contains("Press Ctrl+D again")));
            assert_eq!(o.handle_key(key(KeyCode::Char('d')), ctx).effects, vec![Effect::RemoveProvider("or".into())]);
            // another key in between: asked again
            let mut o = ProviderOverlay::new(ctx);
            o.handle_key(key(KeyCode::Char('d')), ctx);
            o.handle_key(key(KeyCode::Char('x')), ctx);
            assert!(o.handle_key(key(KeyCode::Char('d')), ctx).effects.is_empty());
            // the demo provider stays
            let mut o = ProviderOverlay::new(ctx);
            o.handle_key(key(KeyCode::Down), ctx);
            for _ in 0..2 {
                let out = o.handle_key(key(KeyCode::Char('d')), ctx);
                assert!(out.effects.is_empty() && out.message.is_some());
            }
        });
        // the provider of the model in use is not deleted
        let mut s = snap();
        s.model = "or|a/b".into();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let mut o = ProviderOverlay::new(ctx);
            for _ in 0..2 {
                let out = o.handle_key(key(KeyCode::Char('d')), ctx);
                assert!(out.effects.is_empty() && out.message.as_deref().is_some_and(|m| m.contains("in use")));
            }
        });
    }

    #[test]
    fn the_demo_provider_cannot_be_tested_or_given_a_key() {
        let s = snap();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let mut o = ProviderOverlay::new(ctx);
            o.handle_key(key(KeyCode::Down), ctx);
            for c in ['t', 'k', 'e', 'r'] {
                let out = o.handle_key(key(KeyCode::Char(c)), ctx);
                assert!(out.effects.is_empty() && out.message.is_some(), "{c}");
            }
        });
    }

    #[test]
    fn the_key_is_masked_in_the_form_and_only_leaves_as_a_secret_effect() {
        let s = snap();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let mut o = ProviderOverlay::set_key(ctx, "or");
            o.paste("sk-test-0123456789\n");
            // not on the screen
            let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 16)).unwrap();
            let st = Styles::new(crate::theme::Theme::plain());
            t.draw(|f| o.draw(f, f.area(), &st)).unwrap();
            let buf = t.backend().buffer().clone();
            let screen: String = crate::tui::text::buffer_rows(&buf, 80, 16).concat();
            assert!(!screen.contains("sk-test"), "the key must not be drawn");
            assert!(screen.contains("•"), "{screen}");
            assert!(screen.contains("18 chars"), "{screen}");
            // its Debug does not show it either
            assert!(!format!("{:?}", o.in_form().unwrap()).contains("sk-test"));
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(out.effects.len(), 1);
            let Effect::EditProvider { id, key: Some(k), .. } = &out.effects[0] else { panic!("{:?}", out.effects) };
            assert_eq!(id, "or");
            assert_eq!(k.expose(), "sk-test-0123456789");
            // the form is gone
            assert!(o.in_form().is_none());
        });
    }

    #[test]
    fn an_empty_key_is_refused_with_a_reason() {
        let s = snap();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let mut o = ProviderOverlay::set_key(ctx, "or");
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert!(out.effects.is_empty());
            assert!(o.in_form().unwrap().error.as_deref().is_some_and(|e| e.contains("empty")));
        });
    }

    #[test]
    fn adding_a_provider_from_a_preset_asks_only_for_the_key_and_validates_the_rest() {
        let s = snap();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let preset = crate::presets::presets().into_iter().next().unwrap();
            let mut f = Form::add_provider(Some(&preset));
            assert_eq!(f.focus, 2, "the key is the one thing left to fill");
            f.paste("secret-key-value");
            let Ok(Effect::AddProvider { preset: p, id, key, .. }) = f.submit(ctx) else { panic!("{:?}", f.submit(ctx)) };
            assert_eq!(p.as_deref(), Some(preset.id.as_str()));
            assert_eq!(id, preset.id);
            assert_eq!(key.expose(), "secret-key-value");
            // a bad id, a taken id and a bad URL
            let mut bad = Form::add_provider(None);
            bad.fields[0].value = "Bad Id!".into();
            bad.fields[1].value = "https://x.test/v1".into();
            assert!(bad.submit(ctx).is_err());
            bad.fields[0].value = "or".into();
            assert!(bad.submit(ctx).unwrap_err().contains("already"));
            bad.fields[0].value = "mine".into();
            bad.fields[1].value = "ftp://x".into();
            assert!(bad.submit(ctx).is_err());
            bad.fields[1].value = "not a url".into();
            assert!(bad.submit(ctx).is_err());
            bad.fields[1].value = "http://127.0.0.1:11434/v1".into();
            assert!(matches!(bad.submit(ctx), Ok(Effect::AddProvider { .. })));
        });
    }

    #[test]
    fn fetched_models_can_be_added_and_a_manual_one_validates_its_numbers() {
        let s = snap();
        let mut remote = RemoteModels::new();
        remote.insert("or".into(), vec![("new/model".into(), Some(32768), None), ("a/b".into(), None, None)]);
        let mut probes = HashMap::new();
        probes.insert("or".to_string(), ProbeState::Ok { millis: 120, count: 2 });
        run(&s, &probes, &remote, |ctx| {
            let mut o = ProviderOverlay::new(ctx);
            o.handle_key(key(KeyCode::Enter), ctx); // the models of "or"
            let PMode::Models { picker, .. } = &o.mode else { panic!("not the models view") };
            let labels: Vec<&str> = picker.items().iter().map(|i| i.label.as_str()).collect();
            assert_eq!(labels, vec!["a/b", "new/model", "+ Enter a model ID to add…"]);
            o.handle_key(key(KeyCode::Down), ctx);
            let out = o.handle_key(key(KeyCode::Enter), ctx);
            assert_eq!(
                out.effects,
                vec![Effect::AddModel { provider: "or".into(), model: "new/model".into(), context: Some(32768), max_output: None }]
            );
            let mut f = Form::add_model("or");
            f.fields[0].value = "x/y".into();
            f.fields[1].value = "abc".into();
            assert!(f.submit(ctx).is_err());
            f.fields[1].value = "4096".into();
            assert_eq!(
                f.submit(ctx).unwrap(),
                Effect::AddModel { provider: "or".into(), model: "x/y".into(), context: Some(4096), max_output: None }
            );
        });
    }

    #[test]
    fn a_successful_refresh_opens_the_model_view_and_a_failure_shows_the_error() {
        let s = snap();
        let remote = RemoteModels::new();
        run(&s, &HashMap::new(), &remote, |ctx| {
            let mut o = ProviderOverlay::new(ctx);
            o.handle_key(key(KeyCode::Char('r')), ctx);
            let mut probes = HashMap::new();
            probes.insert("or".to_string(), ProbeState::Err("401: the key was rejected".into()));
            let share = NotConnected.state();
            o.refresh(&Ctx { snap: &s, busy: false, probes: &probes, remote: &remote, sessions: None, share: &share });
            assert!(matches!(o.mode, PMode::List(_)));
            assert!(o.message.as_ref().is_some_and(|(m, e)| *e && m.contains("401")));
            o.handle_key(key(KeyCode::Char('r')), ctx);
            probes.insert("or".to_string(), ProbeState::Ok { millis: 5, count: 0 });
            o.refresh(&Ctx { snap: &s, busy: false, probes: &probes, remote: &remote, sessions: None, share: &share });
            assert!(matches!(o.mode, PMode::Models { .. }));
        });
    }

    #[test]
    fn typing_japanese_in_a_form_field_is_plain_text() {
        let s = snap();
        run(&s, &HashMap::new(), &RemoteModels::new(), |ctx| {
            let mut o = ProviderOverlay::set_key(ctx, "or");
            type_text(&mut o, ctx, "キー");
            assert_eq!(o.in_form().unwrap().fields[0].value, "キー");
        });
    }
}
