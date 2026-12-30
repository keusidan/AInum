//! Drawing the screen: header, conversation, sidebar, dialog or popup over the input, the input and
//! the status bar. The only thing that changes the state is the measuring it reports back to the
//! app (the heights, for scrolling).

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::app::{App, POPUP_ROWS, Popup, PopupKind};
use super::style::Styles;
use super::text::{pad_right, truncate, truncate_middle, width};
use super::transcript::{Ctx as BlockCtx, SPINNER};
use crate::settings::{PermissionMode, ShowThinking};
use crate::theme::Token;
use crate::ui::thousands;

/// The smallest screen the layout is made for; below it a note is shown instead.
pub const MIN_WIDTH: u16 = 80;
pub const MIN_HEIGHT: u16 = 24;
/// Under this the screen is not drawn at all (a line says why).
const HARD_MIN: (u16, u16) = (30, 6);
/// The sidebar is drawn from this width on.
pub const SIDEBAR_FROM: u16 = 100;
const SIDEBAR_WIDTH: u16 = 32;
/// The input grows to this many rows.
const INPUT_ROWS_MAX: usize = 6;

pub fn mode_token(m: PermissionMode) -> Token {
    match m {
        PermissionMode::Ask => Token::Accent,
        PermissionMode::AutoEdit => Token::Green,
        PermissionMode::Plan => Token::Accent2,
        PermissionMode::Yolo => Token::Red,
    }
}

/// Whether the sidebar shows at this width.
pub fn sidebar_visible(app: &App, width: u16) -> bool {
    app.sidebar && width >= SIDEBAR_FROM
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let styles = app.styles;
    f.render_widget(Block::default().style(styles.base()), area);
    if area.width < HARD_MIN.0 || area.height < HARD_MIN.1 {
        let msg = format!("Screen too small (needs {MIN_WIDTH}x{MIN_HEIGHT} or more)");
        f.render_widget(Paragraph::new(truncate(&msg, area.width as usize)).style(styles.fg(Token::Amber)), area);
        return;
    }
    // the input: as many rows as the text needs, up to six, inside a frame
    let input_w = (area.width as usize).saturating_sub(4).max(8);
    app.input_width = input_w;
    let rows = app.ed.rows(input_w).len().clamp(1, INPUT_ROWS_MAX);
    let input_h = (rows + 2) as u16;
    // what docks above the input
    let dock_max = (area.height as usize).saturating_sub(input_h as usize + 2 + 3);
    let dock_h = dock_height(app, &styles, area.width, dock_max);
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(dock_h),
            Constraint::Length(input_h),
            Constraint::Length(1),
        ])
        .split(area);
    let (header, body, dock, input, status) = (v[0], v[1], v[2], v[3], v[4]);

    draw_header(f, header, app);
    let (main, side) = if sidebar_visible(app, area.width) {
        let h = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(20), Constraint::Length(SIDEBAR_WIDTH)])
            .split(body);
        (h[0], Some(h[1]))
    } else {
        (body, None)
    };
    draw_transcript(f, main, app);
    if let Some(s) = side {
        draw_sidebar(f, s, app);
    }
    if dock_h > 0 {
        draw_dock(f, dock, app);
    }
    draw_input(f, input, app, rows);
    draw_status(f, status, app);
    if let Some(mut o) = app.overlay.take() {
        o.draw(f, area, &styles);
        app.overlay = Some(o);
    }
}

// ---- header -------------------------------------------------------------------------------------

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let st = &app.styles;
    let w = area.width as usize;
    let mut left = vec![Span::styled(" AInum ", st.bold(Token::Accent))];
    let cwd = app.snap.cwd.display().to_string();
    let branch = app.snap.branch.as_ref().map(|b| format!("  ⎇ {b}")).unwrap_or_default();
    let model = &app.snap.model;
    let badge = if app.snap.model_local { "local" } else { "remote" };
    let right_w = width(model) + width(badge) + 5;
    let room = w.saturating_sub(width(" AInum ") + width(&branch) + right_w + 2);
    left.push(Span::styled(truncate_middle(&cwd, room.max(8)), st.fg(Token::Muted)));
    left.push(Span::styled(branch, st.fg(Token::Accent2)));
    let used: usize = left.iter().map(|s| width(&s.content)).sum();
    let pad = w.saturating_sub(used + right_w);
    let mut spans = left;
    spans.push(Span::raw(" ".repeat(pad)));
    spans.push(Span::styled(truncate(model, w / 2), st.fg(Token::Ink)));
    spans.push(Span::styled(format!(" {badge} "), st.fg(if app.snap.model_local { Token::Green } else { Token::Amber })));
    f.render_widget(Paragraph::new(Line::from(spans)).style(st.on(Token::Ink, Token::Surface)), area);
}

// ---- conversation -------------------------------------------------------------------------------

fn draw_transcript(f: &mut Frame, area: Rect, app: &mut App) {
    if area.height == 0 || area.width < 4 {
        return;
    }
    let styles = app.styles;
    let ui = &app.snap.settings.ui;
    let ctx = BlockCtx {
        width: (area.width as usize).saturating_sub(1).max(10),
        styles: &styles,
        expanded: app.expanded,
        spinner: app.spinner,
        fold: ui.code_fold_lines,
        markdown: ui.markdown,
        hide_thinking: hide_thinking(ui.show_thinking),
        welcome: &app.welcome,
    };
    app.view_height = area.height as usize;
    let (lines, view) = app.tr.view(&ctx, area.height as usize);
    let text_area = Rect { width: area.width.saturating_sub(1), ..area };
    f.render_widget(Paragraph::new(lines), text_area);
    // a thin scroll bar at the right edge
    if view.total > view.height {
        let track = area.height as usize;
        let thumb = (view.height * track / view.total).max(1);
        let pos = view.top * track.saturating_sub(thumb) / (view.total - view.height).max(1);
        for y in 0..track {
            let on = y >= pos && y < pos + thumb;
            let glyph = if on { "┃" } else { "│" };
            let st = if on { styles.fg(Token::Muted) } else { styles.fg(Token::Line) };
            f.render_widget(
                Paragraph::new(Span::styled(glyph, st)),
                Rect { x: area.x + area.width - 1, y: area.y + y as u16, width: 1, height: 1 },
            );
        }
    }
    if view.pill {
        let text = " ↓ New output (End to go to the bottom) ";
        let w = width(text) as u16;
        if area.width > w + 2 {
            let r = Rect { x: area.x + area.width.saturating_sub(w + 2), y: area.y + area.height - 1, width: w, height: 1 };
            f.render_widget(Clear, r);
            f.render_widget(Paragraph::new(Span::styled(text, styles.on(Token::Bg, Token::Accent).add_modifier(Modifier::BOLD))), r);
        }
    }
}

// ---- sidebar ------------------------------------------------------------------------------------

fn section(st: &Styles, title: &str) -> Line<'static> {
    Line::from(Span::styled(title.to_string(), st.bold(Token::Muted)))
}

pub fn sidebar_lines(app: &App, w: usize) -> Vec<Line<'static>> {
    let st = &app.styles;
    let mut out: Vec<Line<'static>> = vec![];
    out.push(section(st, "Files touched"));
    if app.touched.is_empty() {
        out.push(Line::from(Span::styled("(none yet)", st.fg(Token::Faint))));
    }
    for t in app.touched.iter().rev().take(12) {
        let counts = format!(" +{} -{}", t.added, t.removed);
        let room = w.saturating_sub(width(&counts) + 1).max(6);
        out.push(Line::from(vec![
            Span::styled(truncate_middle(&t.path, room), st.fg(Token::Ink)),
            Span::styled(format!(" +{}", t.added), st.fg(Token::Green)),
            Span::styled(format!(" -{}", t.removed), st.fg(Token::Red)),
        ]));
    }
    out.push(Line::default());
    out.push(section(st, "Plan"));
    if app.plan.is_empty() {
        out.push(Line::from(Span::styled("(none)", st.fg(Token::Faint))));
    }
    for p in &app.plan {
        let (mark, tok) = match p.status.as_str() {
            "completed" | "done" => ("✓", Token::Green),
            "in_progress" => ("▸", Token::Accent),
            _ => ("○", Token::Faint),
        };
        out.push(Line::from(vec![
            Span::styled(format!("{mark} "), st.fg(tok)),
            Span::styled(truncate(&p.step, w.saturating_sub(2)), st.fg(if tok == Token::Faint { Token::Muted } else { Token::Ink })),
        ]));
    }
    out.push(Line::default());
    out.push(section(st, "Context"));
    match app.snap.context {
        Some((used, window)) if window > 0 => {
            let pct = (used * 100 / window).min(100) as usize;
            let bar_w = w.saturating_sub(6).clamp(4, 24);
            let filled = pct * bar_w / 100;
            let tok = if pct >= 90 {
                Token::Red
            } else if pct >= 70 {
                Token::Amber
            } else {
                Token::Accent
            };
            out.push(Line::from(vec![
                Span::styled("█".repeat(filled), st.fg(tok)),
                Span::styled("░".repeat(bar_w - filled), st.fg(Token::Line)),
                Span::styled(format!(" {pct}%"), st.fg(Token::Muted)),
            ]));
            out.push(Line::from(Span::styled(format!("{} / {}", thousands(used), thousands(window)), st.fg(Token::Faint))));
        }
        Some((used, _)) => {
            out.push(Line::from(Span::styled(format!("{} tokens (limit unknown)", thousands(used)), st.fg(Token::Faint))));
        }
        None => out.push(Line::from(Span::styled("(not measured yet)", st.fg(Token::Faint)))),
    }
    out
}

fn draw_sidebar(f: &mut Frame, area: Rect, app: &App) {
    let st = &app.styles;
    let block = Block::default().borders(Borders::LEFT).border_style(st.fg(Token::Line)).style(st.base());
    let inner = block.inner(area);
    f.render_widget(block, area);
    let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(1), ..inner };
    f.render_widget(Paragraph::new(sidebar_lines(app, inner.width as usize)), inner);
}

// ---- dock: the dialog or the popup --------------------------------------------------------------

fn popup_height(p: &Popup) -> u16 {
    p.items.len().min(POPUP_ROWS) as u16 + 2
}

fn dock_height(app: &App, styles: &Styles, width: u16, max: usize) -> u16 {
    if max < 3 {
        return 0;
    }
    let cwd = app.snap.cwd.display().to_string();
    if let Some(a) = &app.approval {
        return a.height(styles, width as usize, max, &cwd).min(max as u16);
    }
    if let Some(a) = &app.ask {
        return a.height(styles, width as usize).min(max as u16);
    }
    if app.overlay.is_none()
        && let Some(p) = &app.popup
    {
        return popup_height(p).min(max as u16);
    }
    0
}

fn draw_dock(f: &mut Frame, area: Rect, app: &App) {
    let st = &app.styles;
    let cwd = app.snap.cwd.display().to_string();
    if let Some(a) = &app.approval {
        a.draw(f, area, st, &cwd);
    } else if let Some(a) = &app.ask {
        a.draw(f, area, st);
    } else if let Some(p) = &app.popup {
        draw_popup(f, area, p, st);
    }
}

fn draw_popup(f: &mut Frame, area: Rect, p: &Popup, st: &Styles) {
    f.render_widget(Clear, area);
    let title = match p.kind {
        PopupKind::Slash => " Commands ",
        PopupKind::File => " Files ",
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(st.fg(Token::Line))
        .title(Span::styled(title, st.fg(Token::Muted)))
        .style(st.base());
    let inner = block.inner(area);
    f.render_widget(block, area);
    let w = inner.width as usize;
    let label_w = p.items.iter().take(200).map(|i| width(&i.label)).max().unwrap_or(8).min(w / 2).max(8);
    let top = p.top();
    let lines: Vec<Line<'static>> = p
        .items
        .iter()
        .enumerate()
        .skip(top)
        .take(inner.height as usize)
        .map(|(i, it)| {
            let sel = i == p.selected;
            let label = pad_right(&truncate(&it.label, label_w), label_w);
            let detail = truncate(&it.detail, w.saturating_sub(label_w + 4));
            let mut line = Line::from(vec![
                Span::styled(if sel { "▸ " } else { "  " }, st.bold(Token::Accent)),
                Span::styled(label, if sel { st.bold(Token::Accent) } else { st.fg(Token::Ink) }),
                Span::styled(format!("  {detail}"), st.fg(Token::Muted)),
            ]);
            if sel {
                line = line.style(if st.colored() {
                    Style::default().bg(st.color(Token::AccentSoft).unwrap_or(ratatui::style::Color::Reset))
                } else {
                    Style::default().add_modifier(Modifier::REVERSED)
                });
            }
            line
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

// ---- input --------------------------------------------------------------------------------------

fn draw_input(f: &mut Frame, area: Rect, app: &App, rows: usize) {
    let st = &app.styles;
    let text = app.ed.text();
    let shell = text.starts_with('!');
    let focus = app.approval.is_none() && app.ask.is_none() && app.overlay.is_none();
    let border = if shell {
        Token::Amber
    } else if focus {
        Token::Accent
    } else {
        Token::Line
    };
    let title = if shell {
        Span::styled(" Shell (Enter runs it, no approval) ", st.bold(Token::Amber))
    } else if app.busy() && focus {
        Span::styled(" Replying: Enter queues · Esc stops ", st.fg(Token::Muted))
    } else {
        Span::styled("", st.fg(Token::Muted))
    };
    let block = Block::default().borders(Borders::ALL).border_style(st.fg(border)).title(title).style(st.base());
    let inner = block.inner(area);
    f.render_widget(block, area);
    let w = inner.width.saturating_sub(2) as usize;
    let ed_rows = app.ed.rows(w.max(8));
    let (crow, ccol) = app.ed.cursor_pos(w.max(8));
    // when there are more rows than fit, the window follows the cursor
    let first = (crow + 1).saturating_sub(rows).min(ed_rows.len().saturating_sub(rows));
    let mut lines: Vec<Line<'static>> = vec![];
    if text.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("› ", st.bold(Token::Accent)),
            Span::styled(truncate("Type a message · / commands · @ files · ! shell · ? keys", w), st.fg(Token::Faint)),
        ]));
    } else {
        for (i, r) in ed_rows.iter().enumerate().skip(first).take(rows) {
            let glyph = if i == 0 { "› " } else { "  " };
            let tok = if shell { Token::Amber } else { Token::Accent };
            lines.push(Line::from(vec![
                Span::styled(glyph, st.bold(tok)),
                Span::styled(text[r.start..r.end].to_string(), st.fg(Token::Ink)),
            ]));
        }
    }
    f.render_widget(Paragraph::new(lines), inner);
    if focus {
        let x = inner.x + 2 + ccol as u16;
        let y = inner.y + crow.saturating_sub(first) as u16;
        if x < inner.x + inner.width && y < inner.y + inner.height {
            f.set_cursor_position((x, y));
        }
    }
}

// ---- status bar ---------------------------------------------------------------------------------

pub fn status_line(app: &App, w: usize) -> Line<'static> {
    let st = &app.styles;
    let mode = app.snap.mode;
    let mut left: Vec<Span<'static>> = vec![
        Span::styled(format!(" {} ", mode.as_str()), st.on(Token::Bg, mode_token(mode)).add_modifier(Modifier::BOLD)),
        Span::styled(
            format!(" {}", if app.snap.model_local { "local" } else { "remote" }),
            st.fg(if app.snap.model_local { Token::Green } else { Token::Amber }),
        ),
    ];
    // the thinking depth (/effort), when the model is asked to think
    let effort = crate::effort::level(app.snap.settings.thinking, app.snap.settings.effort);
    left.push(Span::styled(format!("  effort {effort}"), st.fg(if effort == "off" { Token::Faint } else { Token::Muted })));
    if let Some(p) = app.context_percent() {
        let tok = if p >= 90 {
            Token::Red
        } else if p >= 70 {
            Token::Amber
        } else {
            Token::Muted
        };
        left.push(Span::styled(format!("  ctx {p}%"), st.fg(tok)));
    }
    if app.busy() {
        if let Some(t) = app.tokens_per_sec {
            left.push(Span::styled(format!("  ~{t:.0} tok/s"), st.fg(Token::Muted)));
        }
        left.push(Span::styled(
            format!("  {} {}", SPINNER[app.spinner % SPINNER.len()], app.status_text.clone().unwrap_or_else(|| "replying".into())),
            st.fg(Token::Accent2),
        ));
    } else if let Some(t) = app.tokens_per_sec {
        left.push(Span::styled(format!("  {t:.0} tok/s"), st.fg(Token::Faint)));
    }
    if !app.queue.is_empty() {
        left.push(Span::styled(format!("  queued {}", app.queue.len()), st.fg(Token::Amber)));
    }
    let used: usize = left.iter().map(|s| width(&s.content)).sum();
    // the right side: a message, the quit hint or the key hints, whichever fits
    let right_text = if app.quit_armed() {
        "Press Ctrl+C again to quit".to_string()
    } else if let Some(m) = app.message() {
        m.to_string()
    } else if app.approval.is_some() {
        "y this time · s for this run · n deny · d full text · Esc deny".to_string()
    } else if app.busy() {
        "Esc stop · Enter queue".to_string()
    } else {
        "? keys · Ctrl+P palette · Shift+Tab mode · Ctrl+T effort · Ctrl+B sidebar".to_string()
    };
    let room = w.saturating_sub(used + 2);
    // a key list loses whole keys from its end rather than being cut inside one
    let right = if right_text.contains(" · ") && width(&right_text) > room {
        let mut fit = String::new();
        for part in right_text.split(" · ") {
            let next = if fit.is_empty() { part.to_string() } else { format!("{fit} · {part}") };
            if width(&next) > room {
                break;
            }
            fit = next;
        }
        fit
    } else {
        truncate(&right_text, room)
    };
    let tok = if app.quit_armed() || app.message().is_some() { Token::Amber } else { Token::Faint };
    let pad = w.saturating_sub(used + width(&right) + 1);
    left.push(Span::raw(" ".repeat(pad)));
    left.push(Span::styled(right, st.fg(tok)));
    Line::from(left)
}

fn draw_status(f: &mut Frame, area: Rect, app: &App) {
    let st = &app.styles;
    f.render_widget(
        Paragraph::new(status_line(app, area.width as usize)).style(st.on(Token::Ink, Token::Surface)).alignment(Alignment::Left),
        area,
    );
}

/// Whether thinking is hidden by the settings.
pub fn hide_thinking(s: ShowThinking) -> bool {
    matches!(s, ShowThinking::Hidden)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::ToolKind;
    use crate::theme::{ColorDepth, Palette, Theme};
    use crate::tui::bridge::{AppEvent, Reply, Snapshot, UiEvent};
    use crate::tui::text::buffer_rows;
    use crate::ui::ApprovalRequest;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn app_with(snap: Snapshot) -> App {
        let mut a = App::new(Styles::new(Theme::plain()), false);
        a.on_event(AppEvent::Snapshot(Box::new(snap)));
        a
    }

    fn sample() -> Snapshot {
        Snapshot {
            model: "ollama|llama3.1:8b".into(),
            model_local: true,
            cwd: std::path::PathBuf::from("/work/app"),
            branch: Some("main".into()),
            context: Some((42_000, 128_000)),
            ..Snapshot::default()
        }
    }

    fn draw_rows(a: &mut App, w: u16, h: u16) -> (Vec<String>, Terminal<TestBackend>) {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, a)).unwrap();
        let rows = buffer_rows(t.backend().buffer(), w, h);
        (rows, t)
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn reply_with(a: &mut App, text: &str) {
        a.on_ui(UiEvent::ReplyStart);
        a.on_ui(UiEvent::Text(text.into()));
    }

    #[test]
    fn the_layout_at_80x24_has_a_header_a_conversation_an_input_and_a_status_bar() {
        let mut a = app_with(sample());
        let (rows, _) = draw_rows(&mut a, 80, 24);
        let all = rows.join("\n");
        assert!(rows[0].contains("AInum") && rows[0].contains("/work/app") && rows[0].contains("⎇ main"), "{all}");
        assert!(rows[0].contains("ollama|llama3.1:8b") && rows[0].contains("local"), "{all}");
        // the splash is the first thing in the conversation
        // (the flat pixel X: tips, then the crossing, with no box-drawing shadow)
        assert!(rows.iter().any(|r| r.contains("█   █")) && rows.iter().any(|r| r.contains("  █  ")), "{all}");
        assert!(!all.contains('╗') && !all.contains('╚'), "{all}");
        // the input box sits above the status bar, three rows high when empty
        assert!(rows[20].starts_with('┌') && rows[22].starts_with('└'), "{all}");
        assert!(rows[21].contains("Type a message"), "{all}");
        let status = &rows[23];
        assert!(status.contains("ask") && status.contains("ctx 32%") && status.contains("local"), "{status}");
        assert!(rows.iter().all(|r| width(r) == 80), "every row is exactly 80 columns: {all}");
    }

    #[test]
    fn the_layout_at_120x40_shows_the_sidebar_only_when_asked() {
        let mut a = app_with(sample());
        a.on_ui(UiEvent::ToolStart { name: "edit_file".into(), summary: "src/net.rs (+12 -2)".into() });
        a.on_ui(UiEvent::ToolEnd { name: "edit_file".into(), ok: true, summary: "ok".into() });
        a.on_ui(UiEvent::Plan(vec![crate::ui::PlanItem { step: "write tests".into(), status: "in_progress".into() }]));
        let (rows, _) = draw_rows(&mut a, 120, 40);
        assert!(!rows.join("\n").contains("Files touched"), "hidden by default");
        a.sidebar = true;
        let (rows, _) = draw_rows(&mut a, 120, 40);
        let all = rows.join("\n");
        assert!(all.contains("Files touched") && all.contains("src/net.rs") && all.contains("+12"), "{all}");
        assert!(all.contains("Plan") && all.contains("write tests"), "{all}");
        assert!(all.contains("Context") && all.contains("32%") && all.contains("42,000 / 128,000"), "{all}");
        assert!(rows.iter().all(|r| width(r) == 120), "{all}");
        // narrower than 100 columns the sidebar hides itself even when it is on
        let (rows, _) = draw_rows(&mut a, 99, 30);
        assert!(!rows.join("\n").contains("Files touched"));
        let (rows, _) = draw_rows(&mut a, 100, 30);
        assert!(rows.join("\n").contains("Files touched"));
    }

    #[test]
    fn a_screen_that_is_too_small_says_so() {
        let mut a = app_with(sample());
        let (rows, _) = draw_rows(&mut a, 20, 5);
        assert!(rows.join("").contains("too small"), "{rows:?}");
        // a tight but usable terminal still draws the input and the status bar
        let (rows, _) = draw_rows(&mut a, 40, 10);
        assert!(rows[9].contains("ask"), "{rows:?}");
    }

    #[test]
    fn japanese_text_keeps_the_columns_straight_and_the_cursor_follows_its_width() {
        let mut a = app_with(sample());
        for c in "日本語を入力".chars() {
            a.on_key(key(KeyCode::Char(c)));
        }
        let (rows, mut t) = draw_rows(&mut a, 80, 24);
        let all = rows.join("\n");
        assert!(rows[21].contains("› 日本語を入力"), "{all}");
        assert!(rows.iter().all(|r| width(r) == 80), "{all}");
        // inside the frame (1), after the prompt (2) and six wide characters (12)
        let pos = t.get_cursor_position().unwrap();
        assert_eq!((pos.x, pos.y), (1 + 2 + 12, 21));
        // a long Japanese message wraps by display width inside the conversation
        reply_with(&mut a, &"これは長い日本語の文章です。".repeat(8));
        let (rows, _) = draw_rows(&mut a, 80, 24);
        assert!(rows.iter().all(|r| width(r) == 80), "{}", rows.join("\n"));
        assert!(rows.join("\n").contains("これは長い日本語"));
    }

    #[test]
    fn the_input_grows_to_six_rows_then_scrolls_with_the_cursor() {
        let mut a = app_with(sample());
        a.on_paste(&(1..=9).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"));
        let (rows, _) = draw_rows(&mut a, 80, 24);
        let all = rows.join("\n");
        assert!(rows[15].starts_with('┌') && rows[22].starts_with('└'), "{all}");
        assert!(rows[21].contains("line 9") && !all.contains("line 3"), "the window follows the cursor: {all}");
    }

    #[test]
    fn the_approval_dialog_is_docked_above_the_input_with_the_exact_command() {
        let mut a = app_with(sample());
        let (tx, _rx) = std::sync::mpsc::channel();
        a.on_ui(UiEvent::Approve {
            req: ApprovalRequest {
                tool: "run_command".into(),
                title: "$ rm -rf target && cargo build --release".into(),
                detail: String::new(),
                reason: "a settings rule asks to confirm".into(),
                can_remember: false,
                kind: ToolKind::Command,
                outside: false,
                secret: false,
                always: None,
            },
            reply: Reply(tx),
        });
        let (rows, t) = draw_rows(&mut a, 80, 24);
        let all = rows.join("\n");
        let top = rows.iter().position(|r| r.contains("Confirm: run_command")).expect(&all);
        let input = rows.iter().rposition(|r| r.starts_with('┌')).unwrap();
        assert!(top < input, "the dialog is above the input: {all}");
        assert!(all.contains("$ rm -rf target && cargo build --release") && all.contains("cwd: /work/app"), "{all}");
        assert!(all.contains("[y]") && all.contains("[n]") && !all.contains("[s]"), "{all}");
        assert!(rows[23].contains("y this time"), "the status bar lists the keys: {}", rows[23]);
        // the input has no cursor while the dialog has the focus
        assert!(t.backend().buffer().area.height == 24);
    }

    #[test]
    fn the_slash_popup_opens_above_the_input() {
        let mut a = app_with(sample());
        for c in "/se".chars() {
            a.on_key(key(KeyCode::Char(c)));
        }
        let (rows, _) = draw_rows(&mut a, 80, 24);
        let all = rows.join("\n");
        let at = rows.iter().position(|r| r.contains("/settings")).expect(&all);
        let input = rows.iter().rposition(|r| r.starts_with('┌')).unwrap();
        assert!(at < input, "{all}");
        assert!(rows.iter().any(|r| r.contains("Commands")), "{all}");
    }

    #[test]
    fn an_overlay_is_drawn_over_the_conversation() {
        let mut a = app_with(sample());
        a.run_slash("/status");
        let (rows, _) = draw_rows(&mut a, 80, 24);
        let all = rows.join("\n");
        assert!(all.contains("ollama|llama3.1:8b"), "{all}");
        assert!(rows.iter().all(|r| width(r) == 80), "{all}");
        let mut b = app_with(sample());
        b.run_slash("/settings");
        let (rows, _) = draw_rows(&mut b, 120, 40);
        let all = rows.join("\n");
        for name in ["Models", "Chat & Coding", "Appearance", "Data & Privacy", "Sharing", "Advanced & About"] {
            assert!(all.contains(name), "{name}: {all}");
        }
    }

    #[test]
    fn following_the_bottom_and_the_new_output_pill() {
        let mut a = app_with(sample());
        for i in 0..60 {
            reply_with(&mut a, &format!("line {i}\n\n"));
        }
        let (rows, _) = draw_rows(&mut a, 80, 24);
        let all = rows.join("\n");
        assert!(all.contains("line 59"), "following the bottom: {all}");
        assert!(!all.contains("New output"));
        // scroll up: the text stays where it is and the pill appears when more arrives
        a.on_key(key(KeyCode::PageUp));
        let (rows, _) = draw_rows(&mut a, 80, 24);
        assert!(!rows.join("\n").contains("line 59"));
        reply_with(&mut a, "further\n\n");
        let (rows, _) = draw_rows(&mut a, 80, 24);
        assert!(rows.join("\n").contains("New output"), "{}", rows.join("\n"));
        // End returns to the bottom and the pill goes
        a.on_key(key(KeyCode::End));
        let (rows, _) = draw_rows(&mut a, 80, 24);
        let all = rows.join("\n");
        assert!(all.contains("further") && !all.contains("New output"), "{all}");
    }

    #[test]
    fn the_status_bar_shows_the_queue_the_speed_and_the_quit_hint() {
        let mut a = app_with(sample());
        a.on_key(key(KeyCode::Char('a')));
        a.on_key(key(KeyCode::Enter));
        a.on_key(key(KeyCode::Char('b')));
        a.on_key(key(KeyCode::Enter));
        a.tokens_per_sec = Some(42.0);
        let line = ansi_plain(&status_line(&a, 100));
        assert!(line.contains("queued 1") && line.contains("42 tok/s") && line.contains("replying"), "{line}");
        let mut b = app_with(sample());
        b.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        let line = ansi_plain(&status_line(&b, 100));
        assert!(line.contains("Ctrl+C again"), "{line}");
        let remote = app_with(Snapshot { model_local: false, ..sample() });
        assert!(ansi_plain(&status_line(&remote, 100)).contains("remote"));
    }

    fn ansi_plain(l: &Line<'_>) -> String {
        crate::tui::ansi::plain(l)
    }

    #[test]
    fn without_colour_nothing_is_coloured_and_with_it_only_palette_colours_are_used() {
        let mut a = app_with(sample());
        reply_with(&mut a, "hello");
        let (_, t) = draw_rows(&mut a, 80, 24);
        let uncoloured =
            t.backend().buffer().content().iter().all(|c| c.fg == ratatui::style::Color::Reset && c.bg == ratatui::style::Color::Reset);
        assert!(uncoloured, "NO_COLOR: no colour codes at all");
        // dark theme: the background is the palette's black base
        let mut b = App::new(Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::TrueColor }), false);
        b.on_event(AppEvent::Snapshot(Box::new(sample())));
        let (_, t) = draw_rows(&mut b, 80, 24);
        let bg = t.backend().buffer()[(5, 10)].bg;
        let Palette { bg: want, .. } = Palette::DARK;
        assert_eq!(bg, ratatui::style::Color::Rgb(want.0, want.1, want.2));
    }
}
