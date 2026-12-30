//! The questions the controller waits on, docked above the input so what is being decided (the exact
//! command, the diff) stays visible: the approval dialog and `ask_user`.
//!
//! Plain letters are bound here because the input has no focus while a dialog is open.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::bridge::Reply;
use super::editor::Editor;
use super::style::Styles;
use super::text::{truncate, truncate_middle, width, wrap_plain};
use super::transcript::count_spans;
use crate::permissions::ToolKind;
use crate::theme::Token;
use crate::ui::{Approval, ApprovalRequest, Question};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Low,
    Medium,
    High,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Risk::Low => "low",
            Risk::Medium => "medium",
            Risk::High => "high",
        }
    }

    pub fn token(self) -> Token {
        match self {
            Risk::Low => Token::Green,
            Risk::Medium => Token::Amber,
            Risk::High => Token::Red,
        }
    }
}

const DANGEROUS: &[&str] =
    &["rm -rf", "rm -fr", "sudo ", "mkfs", "dd if=", "chmod -R", "chown -R", "git push", "--force", "| sh", "| bash", "> /dev/", ":(){"];

/// How risky a request looks: by what it does, raised by reaching outside the work folder, carrying a
/// secret, or a command that is known to be destructive.
pub fn risk(req: &ApprovalRequest) -> Risk {
    let mut r = match req.kind {
        ToolKind::Read | ToolKind::Interaction | ToolKind::Write => Risk::Low,
        ToolKind::Command | ToolKind::Network | ToolKind::Settings | ToolKind::Mcp => Risk::Medium,
    };
    if req.outside || req.secret {
        r = r.max(Risk::High);
    }
    if req.kind == ToolKind::Command && DANGEROUS.iter().any(|d| req.title.contains(d) || req.detail.contains(d)) {
        r = Risk::High;
    }
    r
}

/// The "what is touched" line of the dialog.
pub fn scope_line(req: &ApprovalRequest) -> String {
    let what = match req.kind {
        ToolKind::Write => {
            if req.outside {
                "Write: outside the work folder"
            } else {
                "Write: inside the work folder"
            }
        }
        ToolKind::Command => "Run: shell (no sandbox) · network: unrestricted",
        ToolKind::Network => "Network: sends data out",
        ToolKind::Settings => "Rewrites a settings file",
        ToolKind::Mcp => "Calls an external tool (MCP)",
        ToolKind::Read => {
            if req.outside {
                "Read: outside the work folder"
            } else {
                "Read"
            }
        }
        ToolKind::Interaction => "",
    };
    let mut s = what.to_string();
    if req.secret {
        s.push_str(" · uses secrets");
    }
    s
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Once,
    Session,
    /// yes, and saved so the same call never asks again
    Saved,
    No,
}

pub struct ApprovalDialog {
    pub req: ApprovalRequest,
    reply: Option<Reply<Approval>>,
    choices: Vec<Choice>,
    pub focus: usize,
    pub details: bool,
    /// how far the detail is scrolled (details open)
    pub scroll: usize,
    /// typing the reason after "no"
    pub reason: Option<Editor>,
    pub index: usize,
    pub total: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogOut {
    Stay,
    Answered(Approval),
    /// no, and stop the reply so no later call asks (the explicit "reject all")
    RejectAll,
}

impl ApprovalDialog {
    pub fn new(req: ApprovalRequest, reply: Reply<Approval>) -> ApprovalDialog {
        let mut choices = vec![Choice::Once];
        if req.can_remember {
            choices.push(Choice::Session);
        }
        if req.always.is_some() {
            choices.push(Choice::Saved);
        }
        choices.push(Choice::No);
        // the safe answer has the focus
        let focus = choices.len() - 1;
        ApprovalDialog { req, reply: Some(reply), choices, focus, details: false, scroll: 0, reason: None, index: 1, total: 1 }
    }

    /// A dialog with no one waiting (for tests and drawing).
    pub fn detached(req: ApprovalRequest) -> ApprovalDialog {
        let (tx, _rx) = std::sync::mpsc::channel();
        ApprovalDialog::new(req, Reply(tx))
    }

    fn answer(&mut self, a: Approval) -> DialogOut {
        if let Some(r) = self.reply.take() {
            r.send(a.clone());
        }
        DialogOut::Answered(a)
    }

    pub fn reject_all(&mut self) -> DialogOut {
        if let Some(r) = self.reply.take() {
            r.send(Approval::No(Some("The user declined the remaining confirmations too".into())));
        }
        DialogOut::RejectAll
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> DialogOut {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(ed) = &mut self.reason {
            match key.code {
                KeyCode::Enter => {
                    let t = ed.text().trim().to_string();
                    return self.answer(Approval::No((!t.is_empty()).then_some(t)));
                }
                KeyCode::Esc => {
                    self.reason = None;
                }
                KeyCode::Backspace => ed.backspace(),
                KeyCode::Left => ed.left(),
                KeyCode::Right => ed.right(),
                KeyCode::Char('c') if ctrl => return self.reject_all(),
                KeyCode::Char(c) if !ctrl => ed.insert_char(c),
                _ => {}
            }
            return DialogOut::Stay;
        }
        match key.code {
            KeyCode::Char('c') if ctrl => self.reject_all(),
            KeyCode::Char('y') | KeyCode::Char('Y') => self.answer(Approval::Yes),
            KeyCode::Char('s') | KeyCode::Char('S') if self.req.can_remember => self.answer(Approval::Always),
            KeyCode::Char('A') if self.req.always.is_some() => self.answer(Approval::Saved),
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.reason = Some(Editor::new());
                DialogOut::Stay
            }
            KeyCode::Char('R') => self.reject_all(),
            KeyCode::Char('d') | KeyCode::Char('D') => {
                self.details = !self.details;
                self.scroll = 0;
                DialogOut::Stay
            }
            KeyCode::Esc => self.answer(Approval::No(None)),
            KeyCode::Left | KeyCode::BackTab => {
                self.focus = (self.focus + self.choices.len() - 1) % self.choices.len();
                DialogOut::Stay
            }
            KeyCode::Right | KeyCode::Tab => {
                self.focus = (self.focus + 1) % self.choices.len();
                DialogOut::Stay
            }
            KeyCode::Up => {
                self.scroll = self.scroll.saturating_sub(1);
                DialogOut::Stay
            }
            KeyCode::Down => {
                self.scroll += 1;
                DialogOut::Stay
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(8);
                DialogOut::Stay
            }
            KeyCode::PageDown => {
                self.scroll += 8;
                DialogOut::Stay
            }
            KeyCode::Enter => match self.choices[self.focus] {
                Choice::Once => self.answer(Approval::Yes),
                Choice::Session => self.answer(Approval::Always),
                Choice::Saved => self.answer(Approval::Saved),
                Choice::No => {
                    self.reason = Some(Editor::new());
                    DialogOut::Stay
                }
            },
            _ => DialogOut::Stay,
        }
    }

    pub fn paste(&mut self, s: &str) {
        if let Some(ed) = &mut self.reason {
            ed.insert_str(&s.replace('\n', " "));
        }
    }

    /// The dialog dropped (the screen is leaving): the controller must not wait forever.
    pub fn abandon(&mut self) {
        if let Some(r) = self.reply.take() {
            r.send(Approval::No(None));
        }
    }

    /// Rows the dialog wants for a width and a limit of rows; the content rows are cut to fit.
    pub fn lines(&self, styles: &Styles, w: usize, max_rows: usize, cwd: &str) -> Vec<Line<'static>> {
        let mut head: Vec<Line<'static>> = vec![];
        // the exact thing: wrapped, never cut
        for l in wrap_plain(&self.req.title, w.saturating_sub(2)) {
            head.push(Line::from(Span::styled(l, styles.bold(Token::Ink))));
        }
        let mut meta = vec![Span::styled(format!("cwd: {}", truncate_middle(cwd, w.saturating_sub(8).min(48))), styles.fg(Token::Muted))];
        let scope = scope_line(&self.req);
        if !scope.is_empty() {
            meta.push(Span::styled(format!("   {scope}"), styles.fg(Token::Muted)));
        }
        head.push(Line::from(meta));
        if !self.req.reason.is_empty() {
            for l in wrap_plain(&format!("Reason: {}", self.req.reason), w.saturating_sub(2)) {
                head.push(Line::from(Span::styled(l, styles.fg(Token::Amber))));
            }
        }
        // the footer: choices, then the hint
        let mut foot: Vec<Line<'static>> = vec![];
        if let Some(ed) = &self.reason {
            foot.push(Line::from(vec![
                Span::styled("Reason (Enter to deny · may be empty · Esc to go back)› ", styles.fg(Token::Amber)),
                Span::styled(ed.text().to_string(), styles.fg(Token::Ink)),
                Span::styled("▏", styles.fg(Token::Accent)),
            ]));
        } else {
            let mut spans = vec![];
            for (i, c) in self.choices.iter().enumerate() {
                let (key, text, tok) = match c {
                    Choice::Once => ("y", "Yes (this time)", Token::Green),
                    Choice::Session => ("s", "Yes (for this run)", Token::Accent),
                    Choice::Saved => ("A", "Always (saved)", Token::Accent2),
                    Choice::No => ("n", "No (give a reason)", Token::Red),
                };
                let label = format!("[{key}] {text}");
                let st = if i == self.focus { styles.bold(tok).add_modifier(ratatui::style::Modifier::REVERSED) } else { styles.fg(tok) };
                spans.push(Span::styled(label, st));
                spans.push(Span::raw("  "));
            }
            foot.push(Line::from(spans));
            let more = if self.total > 1 {
                format!(" · R deny all ({}/{})", self.index, self.total)
            } else {
                " · R deny and stop the reply".into()
            };
            foot.push(Line::from(Span::styled(format!("[d] full text · Esc = no · Tab to choose{more}"), styles.fg(Token::Faint))));
        }
        // the body: the diff or the arguments
        let detail_lines: Vec<&str> = self.req.detail.lines().collect();
        let room = max_rows.saturating_sub(head.len() + foot.len());
        let mut body: Vec<Line<'static>> = vec![];
        if !detail_lines.is_empty() && room > 0 {
            let clean: Vec<String> = detail_lines.iter().map(|l| crate::theme::strip_ansi(l)).collect();
            let wrapped: Vec<String> = clean.iter().flat_map(|l| wrap_plain(l, w.saturating_sub(2))).collect();
            let (start, take) = if self.details {
                let start = self.scroll.min(wrapped.len().saturating_sub(room));
                (start, room)
            } else {
                (0, room.min(wrapped.len()).clamp(1, 6))
            };
            let shown: Vec<&String> = wrapped.iter().skip(start).take(take).collect();
            for l in &shown {
                let st = if l.starts_with("+ ") || l.starts_with('+') {
                    styles.fg(Token::Green)
                } else if l.starts_with("- ") || l.starts_with('-') {
                    styles.fg(Token::Red)
                } else {
                    styles.fg(Token::Muted)
                };
                body.push(Line::from(count_spans(styles, l, st)).style(Style::default()));
            }
            let hidden = wrapped.len().saturating_sub(start + shown.len());
            if hidden > 0
                && let Some(last) = body.last_mut()
            {
                *last = Line::from(Span::styled(
                    truncate(&format!("… {hidden} more lines (d for full text)"), w.saturating_sub(2)),
                    styles.fg(Token::Faint),
                ));
            }
        }
        let mut out = head;
        out.extend(body);
        out.extend(foot);
        out
    }

    /// Rows the dialog takes at this width, including its border.
    pub fn height(&self, styles: &Styles, w: usize, max_rows: usize, cwd: &str) -> u16 {
        (self.lines(styles, w.saturating_sub(2), max_rows.saturating_sub(2), cwd).len() + 2) as u16
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, styles: &Styles, cwd: &str) {
        f.render_widget(Clear, area);
        let r = risk(&self.req);
        let title = Line::from(vec![
            Span::styled(format!(" Confirm: {} ", self.req.tool), styles.bold(Token::Amber)),
            Span::styled(format!("─ Risk: {} ", r.label()), styles.bold(r.token())),
        ]);
        let block = Block::default().borders(Borders::ALL).border_style(styles.fg(Token::Amber)).title(title).style(styles.base());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let lines = self.lines(styles, inner.width as usize, inner.height as usize, cwd);
        f.render_widget(Paragraph::new(lines), inner);
    }
}

/// `ask_user`: a question with options and/or free text; with several allowed, Space checks options.
pub struct AskDialog {
    pub question: String,
    pub options: Vec<String>,
    /// several options may be checked (Space), and Enter sends the checked ones
    pub multi: bool,
    /// the user's own words are taken besides the options
    pub free: bool,
    /// the options checked so far (multi only), by index
    pub checked: Vec<bool>,
    reply: Option<Reply<Option<String>>>,
    pub selected: usize,
    pub input: Editor,
    /// the answer is being typed (always, when there are no options)
    pub typing: bool,
}

impl AskDialog {
    pub fn new(q: Question, reply: Reply<Option<String>>) -> AskDialog {
        let typing = q.options.is_empty();
        let free = q.free();
        AskDialog {
            checked: vec![false; q.options.len()],
            multi: q.multi_select && !q.options.is_empty(),
            free,
            question: q.question,
            options: q.options,
            reply: Some(reply),
            selected: 0,
            input: Editor::new(),
            typing,
        }
    }

    pub fn detached(question: &str, options: &[&str]) -> AskDialog {
        let (tx, _rx) = std::sync::mpsc::channel();
        AskDialog::new(Question::new(question, options.iter().map(|s| s.to_string()).collect()), Reply(tx))
    }

    fn answer(&mut self, a: Option<String>) -> Option<Option<String>> {
        if let Some(r) = self.reply.take() {
            r.send(a.clone());
        }
        Some(a)
    }

    pub fn abandon(&mut self) {
        let _ = self.answer(None);
    }

    /// The checked options as one answer (the one under the cursor when none is checked).
    fn picked(&self) -> Option<String> {
        let chosen: Vec<&str> = self.options.iter().zip(&self.checked).filter(|(_, c)| **c).map(|(o, _)| o.as_str()).collect();
        if chosen.is_empty() { self.options.get(self.selected).cloned() } else { Some(chosen.join(", ")) }
    }

    /// Some(answer) when the dialog is done.
    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Option<String>> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                if self.typing && !self.options.is_empty() {
                    self.typing = false;
                    None
                } else {
                    self.answer(None)
                }
            }
            KeyCode::Char('c') if ctrl => self.answer(None),
            KeyCode::Enter => {
                if self.typing {
                    let t = self.input.text().trim().to_string();
                    if t.is_empty() { None } else { self.answer(Some(t)) }
                } else {
                    let o = if self.multi { self.picked() } else { self.options.get(self.selected).cloned() };
                    self.answer(o)
                }
            }
            KeyCode::Up if !self.typing => {
                self.selected = self.selected.saturating_sub(1);
                None
            }
            KeyCode::Down if !self.typing => {
                self.selected = (self.selected + 1).min(self.options.len().saturating_sub(1));
                None
            }
            KeyCode::Char(' ') if !self.typing && self.multi => {
                if let Some(c) = self.checked.get_mut(self.selected) {
                    *c = !*c;
                }
                None
            }
            KeyCode::Char(c) if !ctrl => {
                if !self.typing {
                    // a number picks an option (checks it, with several allowed); anything else starts a free answer
                    if let Some(n) = c.to_digit(10)
                        && n >= 1
                        && (n as usize) <= self.options.len()
                    {
                        let i = n as usize - 1;
                        if self.multi {
                            self.selected = i;
                            self.checked[i] = !self.checked[i];
                            return None;
                        }
                        return self.answer(Some(self.options[i].clone()));
                    }
                    if !self.free {
                        return None;
                    }
                    self.typing = true;
                }
                self.input.insert_char(c);
                None
            }
            KeyCode::Backspace if self.typing => {
                self.input.backspace();
                None
            }
            KeyCode::Left if self.typing => {
                self.input.left();
                None
            }
            KeyCode::Right if self.typing => {
                self.input.right();
                None
            }
            _ => None,
        }
    }

    pub fn paste(&mut self, s: &str) {
        if !self.free {
            return;
        }
        self.typing = true;
        self.input.insert_str(&s.replace('\n', " "));
    }

    pub fn lines(&self, styles: &Styles, w: usize) -> Vec<Line<'static>> {
        let mut out: Vec<Line<'static>> = wrap_plain(&self.question, w.saturating_sub(2))
            .into_iter()
            .map(|l| Line::from(Span::styled(l, styles.bold(Token::Ink))))
            .collect();
        for (i, o) in self.options.iter().enumerate() {
            let sel = !self.typing && i == self.selected;
            let mark = if sel { "▸" } else { " " };
            let check = if !self.multi {
                ""
            } else if self.checked[i] {
                "[x] "
            } else {
                "[ ] "
            };
            let st = if sel { styles.bold(Token::Accent) } else { styles.fg(Token::Ink) };
            out.push(Line::from(Span::styled(truncate(&format!("{mark} {}. {check}{o}", i + 1), w.saturating_sub(2)), st)));
        }
        if self.typing {
            out.push(Line::from(vec![
                Span::styled("Answer› ", styles.fg(Token::Accent)),
                Span::styled(self.input.text().to_string(), styles.fg(Token::Ink)),
                Span::styled("▏", styles.fg(Token::Accent)),
            ]));
        }
        let hint = match (self.options.is_empty(), self.multi, self.free) {
            (true, _, _) => "Enter to answer · Esc to cancel",
            (false, true, true) => "↑↓ · Space or a number to check · type to answer freely · Enter sends the checked · Esc to cancel",
            (false, true, false) => "↑↓ · Space or a number to check · Enter sends the checked · Esc to cancel",
            (false, false, true) => "↑↓ or a number to choose · type to answer freely · Enter · Esc to cancel",
            (false, false, false) => "↑↓ or a number to choose · Enter · Esc to cancel",
        };
        out.push(Line::from(Span::styled(truncate(hint, w.saturating_sub(2)), styles.fg(Token::Faint))));
        out
    }

    pub fn height(&self, styles: &Styles, w: usize) -> u16 {
        (self.lines(styles, w.saturating_sub(2)).len() + 2) as u16
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, styles: &Styles) {
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(styles.fg(Token::Accent))
            .title(Span::styled(" Question ", styles.bold(Token::Accent)))
            .style(styles.base());
        let inner = block.inner(area);
        f.render_widget(block, area);
        f.render_widget(Paragraph::new(self.lines(styles, inner.width as usize)), inner);
    }
}

/// Columns of the widest line (for sizing).
pub fn widest(lines: &[Line<'_>]) -> usize {
    lines.iter().map(|l| l.spans.iter().map(|s| width(&s.content)).sum::<usize>()).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorDepth, Palette, Theme};
    use crossterm::event::KeyEventKind;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn kc(c: char) -> KeyEvent {
        let mut e = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        e.kind = KeyEventKind::Press;
        e
    }

    fn req(tool: &str, title: &str, detail: &str, kind: ToolKind, can_remember: bool) -> ApprovalRequest {
        ApprovalRequest {
            tool: tool.into(),
            title: title.into(),
            detail: detail.into(),
            reason: String::new(),
            can_remember,
            kind,
            outside: false,
            secret: false,
            always: None,
        }
    }

    fn dialog_with_reply(r: ApprovalRequest) -> (ApprovalDialog, std::sync::mpsc::Receiver<Approval>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (ApprovalDialog::new(r, Reply(tx)), rx)
    }

    #[test]
    fn y_once_s_session_and_the_session_key_only_where_offered() {
        let (mut d, rx) = dialog_with_reply(req("write_file", "a.txt", "", ToolKind::Write, true));
        assert_eq!(d.handle_key(kc('y')), DialogOut::Answered(Approval::Yes));
        assert_eq!(rx.recv().unwrap(), Approval::Yes);
        let (mut d, rx) = dialog_with_reply(req("write_file", "a.txt", "", ToolKind::Write, true));
        assert_eq!(d.handle_key(kc('s')), DialogOut::Answered(Approval::Always));
        assert_eq!(rx.recv().unwrap(), Approval::Always);
        // commands are never remembered: s does nothing
        let (mut d, _rx) = dialog_with_reply(req("run_command", "$ ls", "", ToolKind::Command, false));
        assert_eq!(d.handle_key(kc('s')), DialogOut::Stay);
    }

    #[test]
    fn capital_a_saves_the_approval_where_always_is_offered() {
        let mut r = req("run_command", "$ cargo test", "", ToolKind::Command, false);
        r.always = Some(crate::saved_rules::Always::Rules(vec!["run_command(cargo test)".into()]));
        let (mut d, rx) = dialog_with_reply(r.clone());
        assert_eq!(d.handle_key(kc('A')), DialogOut::Answered(Approval::Saved));
        assert_eq!(rx.recv().unwrap(), Approval::Saved);
        // the fourth choice is there, and Tab reaches it
        let (mut d, _rx) = dialog_with_reply(r.clone());
        d.handle_key(k(KeyCode::Left));
        assert_eq!(d.handle_key(k(KeyCode::Enter)), DialogOut::Answered(Approval::Saved));
        let st = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::None });
        let rows = screen(|f| ApprovalDialog::detached(r).draw(f, Rect::new(0, 0, 100, 10), &st, "/p"), 100, 10);
        assert!(rows.join("\n").contains("[A] Always (saved)"), "{rows:?}");
        // not offered: A does nothing
        let (mut d, _rx) = dialog_with_reply(req("run_command", "$ x", "", ToolKind::Command, false));
        assert_eq!(d.handle_key(kc('A')), DialogOut::Stay);
    }

    #[test]
    fn no_asks_for_a_reason_and_passes_it_on() {
        let (mut d, rx) = dialog_with_reply(req("run_command", "$ rm x", "", ToolKind::Command, false));
        assert_eq!(d.handle_key(kc('n')), DialogOut::Stay);
        assert!(d.reason.is_some());
        for c in "tests first".chars() {
            d.handle_key(kc(c));
        }
        assert_eq!(d.handle_key(k(KeyCode::Enter)), DialogOut::Answered(Approval::No(Some("tests first".into()))));
        assert_eq!(rx.recv().unwrap(), Approval::No(Some("tests first".into())));
        // an empty reason is a plain no
        let (mut d, _rx) = dialog_with_reply(req("run_command", "$ rm x", "", ToolKind::Command, false));
        d.handle_key(kc('n'));
        assert_eq!(d.handle_key(k(KeyCode::Enter)), DialogOut::Answered(Approval::No(None)));
        // Esc in the reason box goes back to the choices; Esc again is no
        let (mut d, _rx) = dialog_with_reply(req("run_command", "$ x", "", ToolKind::Command, false));
        d.handle_key(kc('n'));
        assert_eq!(d.handle_key(k(KeyCode::Esc)), DialogOut::Stay);
        assert!(d.reason.is_none());
        assert_eq!(d.handle_key(k(KeyCode::Esc)), DialogOut::Answered(Approval::No(None)));
    }

    #[test]
    fn enter_takes_the_focused_choice_and_the_safe_one_has_the_focus() {
        let (mut d, _rx) = dialog_with_reply(req("write_file", "a", "", ToolKind::Write, true));
        // default focus: no, which asks for the reason instead of answering at once
        assert_eq!(d.handle_key(k(KeyCode::Enter)), DialogOut::Stay);
        assert!(d.reason.is_some());
        let (mut d, _rx) = dialog_with_reply(req("write_file", "a", "", ToolKind::Write, true));
        d.handle_key(k(KeyCode::Left));
        d.handle_key(k(KeyCode::Left));
        assert_eq!(d.handle_key(k(KeyCode::Enter)), DialogOut::Answered(Approval::Yes));
    }

    #[test]
    fn a_single_no_never_rejects_the_others_but_capital_r_does() {
        let (mut d, rx) = dialog_with_reply(req("run_command", "$ x", "", ToolKind::Command, false));
        assert_eq!(d.handle_key(k(KeyCode::Esc)), DialogOut::Answered(Approval::No(None)));
        assert_eq!(rx.recv().unwrap(), Approval::No(None));
        let (mut d, rx) = dialog_with_reply(req("run_command", "$ x", "", ToolKind::Command, false));
        assert_eq!(d.handle_key(kc('R')), DialogOut::RejectAll);
        assert!(matches!(rx.recv().unwrap(), Approval::No(Some(_))));
        // a lower-case r is not "reject all"
        let (mut d, _rx) = dialog_with_reply(req("run_command", "$ x", "", ToolKind::Command, false));
        assert_eq!(d.handle_key(kc('r')), DialogOut::Stay);
    }

    #[test]
    fn risk_rises_with_scope_secrets_and_destructive_commands() {
        assert_eq!(risk(&req("write_file", "a", "", ToolKind::Write, true)), Risk::Low);
        assert_eq!(risk(&req("run_command", "$ cargo test", "", ToolKind::Command, false)), Risk::Medium);
        assert_eq!(risk(&req("run_command", "$ rm -rf build", "", ToolKind::Command, false)), Risk::High);
        let mut r = req("write_file", "a", "", ToolKind::Write, true);
        r.outside = true;
        assert_eq!(risk(&r), Risk::High);
        let mut r = req("http_request", "GET x", "", ToolKind::Network, false);
        assert_eq!(risk(&r), Risk::Medium);
        r.secret = true;
        assert_eq!(risk(&r), Risk::High);
    }

    fn screen(f: impl FnOnce(&mut Frame), w: u16, h: u16) -> Vec<String> {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(f).unwrap();
        let buf = t.backend().buffer().clone();
        crate::tui::text::buffer_rows(&buf, w, h)
    }

    #[test]
    fn the_dialog_shows_the_exact_command_scope_risk_and_the_keys() {
        let st = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::None });
        let mut r = req("run_command", "$ cargo test -p core -- --nocapture", "", ToolKind::Command, false);
        r.reason = "the settings rule run_command(cargo*) says to confirm".into();
        let d = ApprovalDialog::detached(r);
        let rows = screen(|f| d.draw(f, Rect::new(0, 0, 80, 10), &st, "/home/u/proj"), 80, 10);
        let all = rows.join("\n");
        assert!(rows[0].contains("Confirm: run_command") && rows[0].contains("Risk: medium"), "{all}");
        assert!(all.contains("$ cargo test -p core -- --nocapture"), "{all}");
        assert!(all.contains("cwd: /home/u/proj"), "{all}");
        assert!(all.contains("no sandbox"), "{all}");
        assert!(all.contains("Reason: the settings rule"), "{all}");
        assert!(all.contains("[y] Yes (this time)") && all.contains("[n] No"), "{all}");
        assert!(!all.contains("[s]"), "commands cannot be remembered: {all}");
        assert!(rows.iter().all(|r| width(r) == 80), "{all}");
    }

    #[test]
    fn a_long_command_wraps_and_is_never_cut() {
        let st = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::None });
        let cmd = format!("$ echo {}", "q".repeat(150));
        let d = ApprovalDialog::detached(req("run_command", &cmd, "", ToolKind::Command, false));
        let h = d.height(&st, 60, 20, "/p");
        let rows = screen(|f| d.draw(f, Rect::new(0, 0, 60, h), &st, "/p"), 60, h);
        let joined: String = rows.iter().map(|r| r.trim_matches(['│', ' '])).collect::<Vec<_>>().join("");
        assert_eq!(joined.matches('q').count(), 150, "{rows:?}");
    }

    #[test]
    fn the_diff_is_shown_and_scrolls_when_details_are_open() {
        let st = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::None });
        let detail: String = (0..30).map(|i| format!("+ line {i}\n")).collect();
        let mut d = ApprovalDialog::detached(req("write_file", "creates a.txt", &detail, ToolKind::Write, true));
        let rows = screen(|f| d.draw(f, Rect::new(0, 0, 70, 14), &st, "/p"), 70, 14);
        let all = rows.join("\n");
        assert!(all.contains("+ line 0") && all.contains("more lines"), "{all}");
        d.handle_key(kc('d'));
        d.handle_key(k(KeyCode::PageDown));
        let rows = screen(|f| d.draw(f, Rect::new(0, 0, 70, 14), &st, "/p"), 70, 14);
        assert!(rows.join("\n").contains("+ line 8"), "{rows:?}");
    }

    #[test]
    fn ask_picks_by_number_arrows_or_free_text_and_esc_gives_up() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = AskDialog::new(Question::new("Which one?", vec!["A".into(), "B".into()]), Reply(tx));
        assert_eq!(a.handle_key(kc('2')), Some(Some("B".into())));
        assert_eq!(rx.recv().unwrap(), Some("B".into()));
        let mut a = AskDialog::detached("q", &["A", "B"]);
        a.handle_key(k(KeyCode::Down));
        assert_eq!(a.handle_key(k(KeyCode::Enter)), Some(Some("B".into())));
        let mut a = AskDialog::detached("q", &["A", "B"]);
        for c in "free".chars() {
            assert_eq!(a.handle_key(kc(c)), None);
        }
        assert_eq!(a.handle_key(k(KeyCode::Enter)), Some(Some("free".into())));
        let mut a = AskDialog::detached("q", &[]);
        assert_eq!(a.handle_key(k(KeyCode::Enter)), None, "an empty answer is not an answer");
        assert_eq!(a.handle_key(k(KeyCode::Esc)), Some(None));
    }

    #[test]
    fn several_choices_are_checked_and_sent_together_and_only_choices_when_free_text_is_off() {
        let (tx, rx) = std::sync::mpsc::channel();
        let q = Question { multi_select: true, ..Question::new("Which?", vec!["A".into(), "B".into(), "C".into()]) };
        let mut a = AskDialog::new(q.clone(), Reply(tx));
        assert_eq!(a.handle_key(kc(' ')), None, "Space checks the option under the cursor");
        assert_eq!(a.handle_key(kc('3')), None, "a number checks too");
        assert_eq!(a.checked, vec![true, false, true]);
        assert_eq!(a.handle_key(k(KeyCode::Enter)), Some(Some("A, C".into())));
        assert_eq!(rx.recv().unwrap(), Some("A, C".into()));
        // nothing checked: the option under the cursor
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut a = AskDialog::new(q.clone(), Reply(tx));
        a.handle_key(k(KeyCode::Down));
        assert_eq!(a.handle_key(k(KeyCode::Enter)), Some(Some("B".into())));
        // free text off: letters do nothing, a paste is ignored, a number still picks
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut a = AskDialog::new(Question { allow_free_input: false, ..Question::new("q", vec!["A".into(), "B".into()]) }, Reply(tx));
        assert_eq!(a.handle_key(kc('x')), None);
        a.paste("free words");
        assert!(!a.typing && a.input.text().is_empty());
        assert_eq!(a.handle_key(kc('2')), Some(Some("B".into())));
        let st = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::None });
        let a = AskDialog::new(q, Reply(std::sync::mpsc::channel().0));
        let text: Vec<String> = a.lines(&st, 100).iter().map(|l| l.spans.iter().map(|s| s.content.to_string()).collect()).collect();
        assert!(text.iter().any(|l| l.contains("1. [ ] A")), "{text:?}");
        assert!(text.last().unwrap().contains("Space or a number to check"), "{text:?}");
    }

    #[test]
    fn abandoning_answers_no_so_the_controller_never_hangs() {
        let (mut d, rx) = dialog_with_reply(req("run_command", "$ x", "", ToolKind::Command, false));
        d.abandon();
        assert_eq!(rx.recv().unwrap(), Approval::No(None));
    }
}
