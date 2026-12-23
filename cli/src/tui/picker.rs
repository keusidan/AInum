//! `ListPicker`: the one list widget of every picker (models, providers, settings, permissions,
//! sessions, commands). A bordered box with a filter, rows, and a hint line.
//!
//! Two ways to filter. `Always`: typing filters at once (model list, sessions, palette), and plain
//! letters are text, so an input method works. `OnSlash`: letters are free for the owner's single-key
//! actions, `j`/`k` move, and `/` starts a filter (settings, providers).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::style::Styles;
use super::text::{fuzzy, truncate, width};
use crate::theme::Token;

#[derive(Clone, Debug)]
pub struct Item<T> {
    pub value: T,
    pub label: String,
    /// the right column (a value, a size, a date)
    pub detail: String,
    /// short tags after the label
    pub badges: Vec<(String, Token)>,
    pub dim: bool,
    /// extra text the filter also searches (not shown)
    pub search: String,
}

impl<T> Item<T> {
    pub fn new(value: T, label: impl Into<String>) -> Item<T> {
        Item { value, label: label.into(), detail: String::new(), badges: vec![], dim: false, search: String::new() }
    }

    pub fn detail(mut self, d: impl Into<String>) -> Item<T> {
        self.detail = d.into();
        self
    }

    pub fn badge(mut self, text: impl Into<String>, tone: Token) -> Item<T> {
        self.badges.push((text.into(), tone));
        self
    }

    pub fn dim(mut self, on: bool) -> Item<T> {
        self.dim = on;
        self
    }

    pub fn search(mut self, s: impl Into<String>) -> Item<T> {
        self.search = s.into();
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    Always,
    OnSlash,
}

/// What a key did to the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerKey {
    /// handled (moved, filtered)
    Handled,
    /// Esc with nothing to undo: close the picker
    Close,
    /// Enter on the selected row
    Select,
    /// not the picker's: the owner may use it
    Other(KeyEvent),
}

/// The action letter of a key left to a picker's owner: Ctrl+letter always (also while the filter
/// takes the text), and the bare letter when the filter is not being typed into.
pub fn action_char(k: &KeyEvent) -> Option<char> {
    if k.modifiers.contains(KeyModifiers::ALT) {
        return None;
    }
    match k.code {
        KeyCode::Char(c) => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

/// [text] cut into lines of [w] columns wherever it reaches the edge (a name has no spaces to break at).
fn hard_wrap(text: &str, w: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for ch in text.chars() {
        let cw = width(&ch.to_string());
        if width(out.last().unwrap()) + cw > w.max(1) {
            out.push(String::new());
        }
        out.last_mut().unwrap().push(ch);
    }
    out
}

/// [label] shortened to [room] columns by taking out its middle (`head…tail`), and where a character of
/// the label is in what is shown (None when it was taken out).
fn middle_cut(label: &str, room: usize) -> (String, impl Fn(usize) -> Option<usize>) {
    let chars: Vec<char> = label.chars().collect();
    let n = chars.len();
    if width(label) <= room || room < 3 {
        let shown = if room < 3 { truncate(label, room) } else { label.to_string() };
        let keep = shown.chars().count();
        return (shown, Box::new(move |i: usize| (i < keep).then_some(i)) as Box<dyn Fn(usize) -> Option<usize>>);
    }
    let budget = room - 1;
    let head_w = budget.div_ceil(2);
    let tail_w = budget - head_w;
    let (mut h, mut used) = (0, 0);
    while h < n && used + width(&chars[h].to_string()) <= head_w {
        used += width(&chars[h].to_string());
        h += 1;
    }
    let (mut t, mut used) = (0, 0);
    while t < n - h && used + width(&chars[n - 1 - t].to_string()) <= tail_w {
        used += width(&chars[n - 1 - t].to_string());
        t += 1;
    }
    let shown: String = chars[..h].iter().chain(std::iter::once(&'…')).chain(chars[n - t..].iter()).collect();
    let at = move |i: usize| {
        if i < h {
            Some(i)
        } else if i >= n - t {
            Some(h + 1 + i - (n - t))
        } else {
            None
        }
    };
    (shown, Box::new(at) as Box<dyn Fn(usize) -> Option<usize>>)
}

/// [hint] broken into lines of at most [w] columns at its ` · ` separators, so no key is cut off
/// (a single part wider than a line is the only one shortened).
pub fn hint_lines(hint: &str, w: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut line = String::new();
    for part in hint.split(" · ") {
        let joined = if line.is_empty() { part.to_string() } else { format!("{line} · {part}") };
        if width(&joined) <= w || line.is_empty() {
            line = joined;
        } else {
            out.push(std::mem::take(&mut line));
            line = part.to_string();
        }
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    out.into_iter().map(|l| truncate(&l, w)).collect()
}

pub struct ListPicker<T> {
    pub title: String,
    pub hint: String,
    pub empty: String,
    items: Vec<Item<T>>,
    mode: FilterMode,
    filter: String,
    filtering: bool,
    /// (item index, matched char indices of the label) in display order
    visible: Vec<(usize, Vec<usize>)>,
    selected: usize,
    scroll: usize,
}

impl<T> ListPicker<T> {
    pub fn new(title: impl Into<String>, mode: FilterMode, items: Vec<Item<T>>) -> ListPicker<T> {
        let mut p = ListPicker {
            title: title.into(),
            hint: String::new(),
            empty: "(none)".into(),
            items,
            mode,
            filter: String::new(),
            filtering: mode == FilterMode::Always,
            visible: vec![],
            selected: 0,
            scroll: 0,
        };
        p.refilter();
        p
    }

    pub fn hint(mut self, h: impl Into<String>) -> ListPicker<T> {
        self.hint = h.into();
        self
    }

    pub fn items(&self) -> &[Item<T>] {
        &self.items
    }

    pub fn filter_text(&self) -> &str {
        &self.filter
    }

    pub fn is_filtering(&self) -> bool {
        self.filtering && (self.mode == FilterMode::OnSlash || !self.filter.is_empty() || self.mode == FilterMode::Always)
    }

    pub fn len(&self) -> usize {
        self.visible.len()
    }

    pub fn is_empty(&self) -> bool {
        self.visible.is_empty()
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// The selected item, if any row is shown.
    pub fn selected(&self) -> Option<&Item<T>> {
        self.visible.get(self.selected).map(|(i, _)| &self.items[*i])
    }

    pub fn selected_item_index(&self) -> Option<usize> {
        self.visible.get(self.selected).map(|(i, _)| *i)
    }

    /// Replaces the rows, keeping the filter and (when possible) the position.
    pub fn set_items(&mut self, items: Vec<Item<T>>) {
        self.items = items;
        self.refilter();
    }

    pub fn select_index(&mut self, i: usize) {
        self.selected = i.min(self.visible.len().saturating_sub(1));
    }

    /// Moves the selection to the first row whose label is [label].
    pub fn select_label(&mut self, label: &str) {
        if let Some(p) = self.visible.iter().position(|(i, _)| self.items[*i].label == label) {
            self.selected = p;
        }
    }

    fn refilter(&mut self) {
        let was = self.selected_item_index();
        let mut hits: Vec<(i32, usize, Vec<usize>)> = vec![];
        for (i, it) in self.items.iter().enumerate() {
            if self.filter.is_empty() {
                hits.push((0, i, vec![]));
                continue;
            }
            let hay = if it.search.is_empty() { it.label.clone() } else { format!("{} {}", it.label, it.search) };
            if let Some((score, _)) = fuzzy(&self.filter, &hay) {
                let pos = fuzzy(&self.filter, &it.label).map(|(_, p)| p).unwrap_or_default();
                hits.push((score, i, pos));
            }
        }
        if !self.filter.is_empty() {
            hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        self.visible = hits.into_iter().map(|(_, i, p)| (i, p)).collect();
        self.selected = was.and_then(|w| self.visible.iter().position(|(i, _)| *i == w)).unwrap_or(0);
        self.scroll = 0;
    }

    fn step(&mut self, delta: isize) {
        if self.visible.is_empty() {
            return;
        }
        let n = self.visible.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(n) as usize;
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> PickerKey {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => {
                if !self.filter.is_empty() {
                    self.filter.clear();
                    self.refilter();
                    if self.mode == FilterMode::OnSlash {
                        self.filtering = false;
                    }
                    return PickerKey::Handled;
                }
                if self.mode == FilterMode::OnSlash && self.filtering {
                    self.filtering = false;
                    return PickerKey::Handled;
                }
                PickerKey::Close
            }
            KeyCode::Enter => {
                if self.mode == FilterMode::OnSlash && self.filtering && !self.filter.is_empty() {
                    self.filtering = false; // keep the filter, go back to moving
                    return PickerKey::Handled;
                }
                if self.visible.is_empty() { PickerKey::Handled } else { PickerKey::Select }
            }
            KeyCode::Up => {
                self.step(-1);
                PickerKey::Handled
            }
            KeyCode::Down => {
                self.step(1);
                PickerKey::Handled
            }
            KeyCode::PageUp => {
                self.step(-8);
                PickerKey::Handled
            }
            KeyCode::PageDown => {
                self.step(8);
                PickerKey::Handled
            }
            KeyCode::Home if !self.filtering || self.filter.is_empty() => {
                self.selected = 0;
                PickerKey::Handled
            }
            KeyCode::End if !self.filtering || self.filter.is_empty() => {
                self.selected = self.visible.len().saturating_sub(1);
                PickerKey::Handled
            }
            KeyCode::Backspace if self.filtering => {
                self.filter.pop();
                self.refilter();
                PickerKey::Handled
            }
            KeyCode::Char('u') if ctrl && self.filtering => {
                self.filter.clear();
                self.refilter();
                PickerKey::Handled
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                if self.filtering {
                    if !c.is_control() {
                        self.filter.push(c);
                        self.refilter();
                    }
                    return PickerKey::Handled;
                }
                match c {
                    '/' => {
                        self.filtering = true;
                        PickerKey::Handled
                    }
                    _ => PickerKey::Other(key),
                }
            }
            _ => PickerKey::Other(key),
        }
    }

    /// A pasted text goes to the filter when it is being typed.
    pub fn paste(&mut self, s: &str) {
        if self.filtering {
            self.filter.push_str(&s.replace(['\n', '\r'], " "));
            self.refilter();
        }
    }

    /// Draws the picker in [area] (clearing it first).
    pub fn draw(&mut self, f: &mut Frame, area: Rect, styles: &Styles) {
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(styles.fg(Token::Accent))
            .title(Span::styled(format!(" {} ", self.title), styles.bold(Token::Accent)))
            .style(styles.base());
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.height < 2 || inner.width < 8 {
            return;
        }
        let w = inner.width as usize;
        let mut lines: Vec<Line<'static>> = vec![];
        // the filter line
        let filter_line = if self.filtering {
            Line::from(vec![
                Span::styled("› ", styles.bold(Token::Accent)),
                Span::styled(self.filter.clone(), styles.fg(Token::Ink)),
                Span::styled("▏", styles.fg(Token::Accent)),
            ])
        } else if !self.filter.is_empty() {
            Line::from(vec![Span::styled("/ ", styles.fg(Token::Faint)), Span::styled(self.filter.clone(), styles.fg(Token::Muted))])
        } else if self.mode == FilterMode::OnSlash {
            Line::from(Span::styled("/ to filter", styles.fg(Token::Faint)))
        } else {
            Line::default()
        };
        lines.push(filter_line);
        let hint = hint_lines(&self.hint_text(), w);
        // the hint keeps at most half the box; the rows take the rest
        let hint = hint[..hint.len().min((inner.height as usize / 2).max(1))].to_vec();
        // the selected row's whole name, when its row had to shorten it
        let full: Vec<String> = self
            .selected_cut_label(w)
            .map(|l| hard_wrap(&l, w.saturating_sub(2)).into_iter().take(3).map(|s| format!("  {s}")).collect())
            .unwrap_or_default();
        let rows = (inner.height as usize).saturating_sub(1 + hint.len() + full.len()).max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
        if self.selected >= self.scroll + rows {
            self.scroll = self.selected + 1 - rows;
        }
        if self.visible.is_empty() {
            lines.push(Line::from(Span::styled(self.empty.clone(), styles.fg(Token::Faint))));
        }
        for (n, (i, pos)) in self.visible.iter().enumerate().skip(self.scroll).take(rows) {
            let it = &self.items[*i];
            lines.push(self.row(styles, it, pos, n == self.selected, w));
        }
        while lines.len() < rows + 1 {
            lines.push(Line::default());
        }
        for l in full {
            lines.push(Line::from(Span::styled(l, styles.fg(Token::Accent))));
        }
        for h in hint {
            lines.push(Line::from(Span::styled(h, styles.fg(Token::Faint))));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn hint_text(&self) -> String {
        if self.hint.is_empty() { "↑↓ choose · Enter confirm · Esc close".to_string() } else { self.hint.clone() }
    }

    /// How many lines the hint takes in a box [outer_width] wide (its border included).
    pub fn hint_height(&self, outer_width: u16) -> usize {
        hint_lines(&self.hint_text(), outer_width.saturating_sub(2) as usize).len()
    }

    /// The columns a row of [w] leaves for [it]'s label.
    fn label_room(it: &Item<T>, w: usize) -> usize {
        let badges: usize = it.badges.iter().map(|(b, _)| width(b) + 1).sum();
        let detail_w = width(&it.detail);
        w.saturating_sub(2 + badges + if detail_w > 0 { detail_w + 2 } else { 0 }).max(6)
    }

    /// The columns the widest row wants (mark, label, badges and detail), for a box that fits its rows.
    pub fn natural_width(&self) -> usize {
        self.items
            .iter()
            .map(|it| {
                let badges: usize = it.badges.iter().map(|(b, _)| width(b) + 1).sum();
                let detail_w = width(&it.detail);
                2 + width(&it.label) + badges + if detail_w > 0 { detail_w + 2 } else { 0 }
            })
            .max()
            .unwrap_or(0)
    }

    /// The selected row's label when its row cannot show it whole, for the line under the rows.
    fn selected_cut_label(&self, w: usize) -> Option<String> {
        let it = self.selected()?;
        (width(&it.label) > Self::label_room(it, w)).then(|| it.label.clone())
    }

    fn row(&self, styles: &Styles, it: &Item<T>, pos: &[usize], selected: bool, w: usize) -> Line<'static> {
        let base_tok = if it.dim { Token::Faint } else { Token::Ink };
        let mark = if selected { "▸ " } else { "  " };
        // a label too long for its row loses its middle, so the start and the end (where names differ) show
        let detail_w = width(&it.detail);
        let (shown, at) = middle_cut(&it.label, Self::label_room(it, w));
        let mut spans: Vec<Span<'static>> = vec![Span::styled(mark.to_string(), styles.bold(Token::Accent))];
        // the matched characters of the label stand out
        let pos: Vec<usize> = pos.iter().filter_map(|p| at(*p)).collect();
        for (ci, ch) in shown.chars().enumerate() {
            let hit = pos.contains(&ci);
            let mut st = styles.fg(base_tok);
            if hit {
                st = styles.bold(Token::Accent).add_modifier(Modifier::UNDERLINED);
            }
            spans.push(Span::styled(ch.to_string(), st));
        }
        for (b, tone) in &it.badges {
            spans.push(Span::styled(format!(" {b}"), styles.fg(*tone)));
        }
        let used: usize = spans.iter().map(|s| width(&s.content)).sum();
        if detail_w > 0 && used + detail_w + 1 < w {
            spans.push(Span::raw(" ".repeat(w - used - detail_w)));
            spans.push(Span::styled(it.detail.clone(), styles.fg(Token::Muted)));
        }
        let mut line = Line::from(spans);
        if selected {
            line = line.style(if styles.colored() {
                Style::default().bg(styles.color(Token::AccentSoft).unwrap_or(ratatui::style::Color::Reset))
            } else {
                Style::default().add_modifier(Modifier::REVERSED)
            });
        }
        line
    }
}

/// A rectangle of [w] x [h] centred in [area] (clamped to it).
pub fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorDepth, Palette, Theme};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn items() -> Vec<Item<u32>> {
        vec![
            Item::new(1, "openai/gpt-4o").detail("128k").badge("remote", Token::Muted),
            Item::new(2, "ollama/llama3.1:8b").detail("32k").badge("local", Token::Green),
            Item::new(3, "デモ モデル").dim(true),
        ]
    }

    fn screen(p: &mut ListPicker<u32>, w: u16, h: u16) -> Vec<String> {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        let st = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::None });
        t.draw(|f| p.draw(f, f.area(), &st)).unwrap();
        let buf = t.backend().buffer().clone();
        crate::tui::text::buffer_rows(&buf, w, h)
    }

    #[test]
    fn typing_filters_in_always_mode_and_ranks() {
        let mut p = ListPicker::new("Models", FilterMode::Always, items());
        assert_eq!(p.len(), 3);
        for c in "llama".chars() {
            assert_eq!(p.handle_key(key(KeyCode::Char(c))), PickerKey::Handled);
        }
        assert_eq!(p.len(), 1);
        assert_eq!(p.selected().unwrap().value, 2);
        assert_eq!(p.handle_key(key(KeyCode::Enter)), PickerKey::Select);
        // Esc clears the filter first, and closes only when there is nothing to clear
        assert_eq!(p.handle_key(key(KeyCode::Esc)), PickerKey::Handled);
        assert_eq!(p.len(), 3);
        assert_eq!(p.handle_key(key(KeyCode::Esc)), PickerKey::Close);
    }

    #[test]
    fn japanese_text_filters_like_any_other() {
        let mut p = ListPicker::new("x", FilterMode::Always, items());
        p.paste("デモ");
        assert_eq!(p.len(), 1);
        assert_eq!(p.selected().unwrap().value, 3);
    }

    #[test]
    fn on_slash_mode_leaves_letters_to_the_owner() {
        let mut p = ListPicker::new("x", FilterMode::OnSlash, items());
        assert_eq!(p.handle_key(key(KeyCode::Char('t'))), PickerKey::Other(key(KeyCode::Char('t'))));
        // j and k are the owner's too (the provider screen uses k)
        assert_eq!(p.handle_key(key(KeyCode::Char('k'))), PickerKey::Other(key(KeyCode::Char('k'))));
        assert_eq!(p.handle_key(key(KeyCode::Char('/'))), PickerKey::Handled);
        for c in "gpt".chars() {
            p.handle_key(key(KeyCode::Char(c)));
        }
        assert_eq!(p.len(), 1);
        assert_eq!(p.handle_key(key(KeyCode::Enter)), PickerKey::Handled); // ends the filter, keeps it
        assert_eq!(p.len(), 1);
        assert_eq!(p.handle_key(key(KeyCode::Enter)), PickerKey::Select);
        assert_eq!(p.handle_key(key(KeyCode::Esc)), PickerKey::Handled); // clears the filter
        assert_eq!(p.len(), 3);
    }

    #[test]
    fn selection_wraps_and_pages() {
        let mut p = ListPicker::new("x", FilterMode::OnSlash, items());
        p.handle_key(key(KeyCode::Up));
        assert_eq!(p.selected_index(), 2);
        p.handle_key(key(KeyCode::Down));
        assert_eq!(p.selected_index(), 0);
        p.handle_key(key(KeyCode::End));
        assert_eq!(p.selected_index(), 2);
        p.handle_key(key(KeyCode::Home));
        assert_eq!(p.selected_index(), 0);
    }

    #[test]
    fn a_long_name_keeps_its_end_and_the_selected_one_shows_whole() {
        let names = [
            "custom-heabsy · Cloudflare/deepseek-v4.1-flash-1214-abliterated",
            "custom-heabsy · Cloudflare/deepseek-v4.1-flash-1214-uncensored",
        ];
        let items: Vec<Item<u32>> = names.iter().enumerate().map(|(i, n)| Item::new(i as u32, *n).badge("remote", Token::Muted)).collect();
        let mut p = ListPicker::new("Model", FilterMode::Always, items);
        let all = screen(&mut p, 40, 12).join("\n");
        // the rows differ where the names do, at the end
        assert!(all.contains("abliterated") && all.contains("…"), "{all}");
        // the selected name is shown whole under the rows
        let joined: String = all.lines().map(|r| r.trim_matches(|c: char| c == '│' || c == ' ')).collect();
        assert!(joined.contains(names[0]), "{all}");
        assert!(p.natural_width() > 40);
        let (shown, at) = middle_cut("abcdefghij", 7);
        assert_eq!(shown, "abc…hij");
        assert_eq!((at(1), at(5), at(9)), (Some(1), None, Some(6)));
    }

    #[test]
    fn a_long_hint_wraps_at_its_separators_instead_of_being_cut() {
        let hint = "/ filter · Ctrl+T test · Ctrl+K key · Ctrl+E URL · Ctrl+A add · Ctrl+D delete · Enter models · Esc";
        let lines = hint_lines(hint, 40);
        assert!(lines.len() > 1 && lines.iter().all(|l| width(l) <= 40 && !l.contains('…')), "{lines:?}");
        assert_eq!(lines.join(" · "), hint, "every key is shown, in order");
        assert_eq!(hint_lines(hint, 200), vec![hint.to_string()]);
        // in the box: the last key is on screen
        let mut p = ListPicker::new("Providers", FilterMode::OnSlash, items()).hint(hint);
        let all = screen(&mut p, 44, 12).join("\n");
        assert!(all.contains("Enter models · Esc") && !all.contains('…'), "{all}");
        assert_eq!(p.hint_height(44), 3);
    }

    #[test]
    fn draws_title_rows_badges_details_and_the_hint() {
        let mut p = ListPicker::new("Models", FilterMode::Always, items()).hint("Enter this run · Ctrl+S make default");
        let rows = screen(&mut p, 60, 10);
        let all = rows.join("\n");
        assert!(rows[0].contains("Models"), "{all}");
        assert!(rows[2].starts_with("│▸ openai/gpt-4o remote"), "{all}");
        assert!(rows[2].contains("128k"), "{all}");
        assert!(all.contains("ollama/llama3.1:8b local"), "{all}");
        assert!(all.contains("Ctrl+S make default"), "{all}");
        // every row has the same display width: the box is not distorted by wide characters
        assert!(rows.iter().all(|r| width(r) == 60), "{all}");
    }

    #[test]
    fn long_lists_scroll_with_the_selection() {
        let many: Vec<Item<u32>> = (0..30).map(|i| Item::new(i, format!("item {i}"))).collect();
        let mut p = ListPicker::new("x", FilterMode::OnSlash, many);
        p.select_index(25);
        let rows = screen(&mut p, 30, 8);
        assert!(rows.iter().any(|r| r.contains("item 25")), "{rows:?}");
        assert!(!rows.iter().any(|r| r.contains("item 0 ")));
    }

    #[test]
    fn empty_list_says_so() {
        let mut p: ListPicker<u32> = ListPicker::new("x", FilterMode::Always, vec![]);
        p.empty = "No models".into();
        assert!(screen(&mut p, 40, 6).join("\n").contains("No models"));
        assert_eq!(p.handle_key(key(KeyCode::Enter)), PickerKey::Handled);
    }
}
