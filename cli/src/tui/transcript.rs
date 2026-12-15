//! The scrolling conversation: blocks (what you said, what the model wrote, tool calls, notices)
//! drawn as wrapped lines, and the scroll position with "follow the bottom".

use std::time::Instant;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::ansi::{self, wrap_line, wrap_with_prefix};
use super::style::Styles;
use super::text::{truncate, width, wrap_plain};
use crate::markdown::Renderer;
use crate::theme::Token;
use crate::ui::{Level, PlanItem, thinking_headline, thousands};

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolState {
    Running,
    Ok,
    Failed,
}

#[derive(Clone, Debug)]
pub enum Block {
    Welcome,
    User { text: String, queued: bool },
    Assistant { text: String, streaming: bool },
    Reasoning { text: String, secs: Option<f64>, started: Instant },
    Tool { name: String, summary: String, state: ToolState, result: String, output: Vec<String>, diff: Option<String> },
    Notice { level: Level, text: String },
    System { text: String },
    Plan { items: Vec<PlanItem> },
    Shown { markdown: String },
    Summary { text: String },
}

impl Block {
    /// Still changing: drawn again on every frame (spinners, streaming text).
    fn active(&self) -> bool {
        match self {
            Block::Assistant { streaming, .. } => *streaming,
            Block::Reasoning { secs, .. } => secs.is_none(),
            Block::Tool { state, .. } => *state == ToolState::Running,
            _ => false,
        }
    }
}

/// What the splash shows.
#[derive(Clone, Debug, Default)]
pub struct Welcome {
    pub version: String,
    pub model: String,
    pub cwd: String,
    pub demo: bool,
    pub instructions: Vec<String>,
}

/// Everything a block needs to be drawn.
pub struct Ctx<'a> {
    pub width: usize,
    pub styles: &'a Styles,
    /// Ctrl+O: tool output, whole diffs and thinking shown in full
    pub expanded: bool,
    pub spinner: usize,
    /// code blocks longer than this fold (0: never)
    pub fold: usize,
    pub markdown: bool,
    pub hide_thinking: bool,
    pub welcome: &'a Welcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    width: usize,
    expanded: bool,
    rev: u64,
}

struct Entry {
    block: Block,
    rev: u64,
    cache: Option<(Key, Vec<Line<'static>>)>,
}

/// How far the view is from the bottom, and whether output arrived while it was away.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scroll {
    /// lines above the bottom (0: following the bottom)
    pub offset: usize,
    pub last_total: usize,
    /// new lines arrived while scrolled up
    pub unseen: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub total: usize,
    pub top: usize,
    pub height: usize,
    /// show the "new output" pill
    pub pill: bool,
    pub following: bool,
}

#[derive(Default)]
pub struct Transcript {
    entries: Vec<Entry>,
    pub scroll: Scroll,
    rev: u64,
}

impl Transcript {
    pub fn new() -> Transcript {
        Transcript::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.entries.iter().map(|e| &e.block)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.scroll = Scroll::default();
    }

    fn bump(&mut self) -> u64 {
        self.rev += 1;
        self.rev
    }

    pub fn push(&mut self, block: Block) {
        let rev = self.bump();
        self.entries.push(Entry { block, rev, cache: None });
    }

    /// Changes the last block through [f]; its cache is dropped.
    pub fn edit_last(&mut self, f: impl FnOnce(&mut Block)) {
        let rev = self.bump();
        if let Some(e) = self.entries.last_mut() {
            f(&mut e.block);
            e.rev = rev;
            e.cache = None;
        }
    }

    /// Changes the last block for which [pick] is true, going back from the end.
    pub fn edit_where(&mut self, pick: impl Fn(&Block) -> bool, f: impl FnOnce(&mut Block)) -> bool {
        let rev = self.bump();
        if let Some(e) = self.entries.iter_mut().rev().find(|e| pick(&e.block)) {
            f(&mut e.block);
            e.rev = rev;
            e.cache = None;
            return true;
        }
        false
    }

    /// Keeps the blocks for which [keep] is true.
    pub fn retain(&mut self, keep: impl Fn(&Block) -> bool) {
        self.entries.retain(|e| keep(&e.block));
        self.bump();
    }

    pub fn last(&self) -> Option<&Block> {
        self.entries.last().map(|e| &e.block)
    }

    /// Appends model text to the open assistant block (starting one when there is none).
    pub fn append_text(&mut self, s: &str) {
        if let Some(Block::Assistant { streaming: true, .. }) = self.last() {
            self.edit_last(|b| {
                if let Block::Assistant { text, .. } = b {
                    text.push_str(s);
                }
            });
        } else {
            self.push(Block::Assistant { text: s.to_string(), streaming: true });
        }
    }

    pub fn append_reasoning(&mut self, s: &str) {
        if let Some(Block::Reasoning { secs: None, .. }) = self.last() {
            self.edit_last(|b| {
                if let Block::Reasoning { text, .. } = b {
                    text.push_str(s);
                }
            });
        } else {
            self.push(Block::Reasoning { text: s.to_string(), secs: None, started: Instant::now() });
        }
    }

    /// Ends what is open: streaming text stops streaming, thinking that was never closed is closed.
    pub fn close_open(&mut self) {
        let rev = self.bump();
        for e in self.entries.iter_mut() {
            let changed = match &mut e.block {
                Block::Assistant { streaming, .. } if *streaming => {
                    *streaming = false;
                    true
                }
                Block::Reasoning { secs, started, .. } if secs.is_none() => {
                    *secs = Some(started.elapsed().as_secs_f64());
                    true
                }
                Block::Tool { state, .. } if *state == ToolState::Running => {
                    *state = ToolState::Failed;
                    true
                }
                _ => false,
            };
            if changed {
                e.rev = rev;
                e.cache = None;
            }
        }
    }

    /// Ends the open assistant text (a tool call or thinking follows).
    pub fn end_text(&mut self) {
        if let Some(Block::Assistant { streaming: true, .. }) = self.last() {
            self.edit_last(|b| {
                if let Block::Assistant { streaming, .. } = b {
                    *streaming = false;
                }
            });
        }
    }

    /// All lines of the conversation at [ctx.width].
    pub fn lines(&mut self, ctx: &Ctx) -> Vec<Line<'static>> {
        let mut out: Vec<Line<'static>> = vec![];
        let mut prev: Option<&Block> = None;
        for e in self.entries.iter_mut() {
            let key = Key { width: ctx.width, expanded: ctx.expanded, rev: e.rev };
            let fresh = !matches!(&e.cache, Some((k, _)) if *k == key && !e.block.active());
            if fresh {
                e.cache = Some((key, render_block(&e.block, ctx)));
            }
            let lines = &e.cache.as_ref().unwrap().1;
            if lines.is_empty() {
                continue;
            }
            let tight = matches!((prev, &e.block), (Some(Block::Tool { .. }), Block::Tool { .. }))
                || matches!((prev, &e.block), (Some(Block::Reasoning { .. }), Block::Tool { .. }))
                || matches!(&e.block, Block::Summary { .. })
                || matches!((prev, &e.block), (Some(Block::Notice { .. }), Block::Notice { .. }));
            if prev.is_some() && !tight {
                out.push(Line::default());
            }
            out.extend(lines.iter().cloned());
            prev = Some(&e.block);
        }
        out
    }

    /// The lines to show in a window of [height] rows, and the view's state; updates the scroll
    /// position (anchors the view while output arrives, clamps it).
    pub fn view(&mut self, ctx: &Ctx, height: usize) -> (Vec<Line<'static>>, View) {
        let all = self.lines(ctx);
        let v = self.scroll.layout(all.len(), height);
        let end = (v.top + height).min(all.len());
        (all[v.top..end].to_vec(), v)
    }
}

impl Scroll {
    pub fn up(&mut self, n: usize) {
        self.offset = self.offset.saturating_add(n);
    }

    pub fn down(&mut self, n: usize) {
        self.offset = self.offset.saturating_sub(n);
        if self.offset == 0 {
            self.unseen = false;
        }
    }

    pub fn to_bottom(&mut self) {
        self.offset = 0;
        self.unseen = false;
    }

    pub fn to_top(&mut self) {
        self.offset = usize::MAX;
    }

    pub fn following(&self) -> bool {
        self.offset == 0
    }

    /// Fits the position to [total] lines in a window of [height].
    pub fn layout(&mut self, total: usize, height: usize) -> View {
        let max_off = total.saturating_sub(height);
        if self.offset > 0 && self.offset != usize::MAX && total > self.last_total {
            // output arrived while scrolled up: stay on the same text and tell the user
            self.offset += total - self.last_total;
            self.unseen = true;
        }
        self.offset = self.offset.min(max_off);
        if self.offset == 0 {
            self.unseen = false;
        }
        self.last_total = total;
        View { total, top: max_off - self.offset, height, pill: self.offset > 0 && self.unseen, following: self.offset == 0 }
    }
}

fn prefix(styles: &Styles, glyph: &str, tok: Token) -> (Span<'static>, Span<'static>) {
    (Span::styled(format!("{glyph} "), styles.bold(tok)), Span::raw("  "))
}

/// A line with the `+N` and `-N` tokens coloured (green, red).
pub fn count_spans(styles: &Styles, text: &str, base: Style) -> Vec<Span<'static>> {
    let mut spans = vec![];
    let mut buf = String::new();
    let flush = |buf: &mut String, spans: &mut Vec<Span<'static>>| {
        if !buf.is_empty() {
            spans.push(Span::styled(std::mem::take(buf), base));
        }
    };
    let words: Vec<&str> = text.split(' ').collect();
    for (i, w) in words.iter().enumerate() {
        let core = w.trim_matches(['(', ')', ',', '、']);
        let num = |p: char| core.strip_prefix(p).is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()));
        let tone = if num('+') {
            Some(Token::Green)
        } else if num('-') {
            Some(Token::Red)
        } else {
            None
        };
        match tone {
            Some(t) => {
                flush(&mut buf, &mut spans);
                spans.push(Span::styled((*w).to_string(), styles.fg(t)));
            }
            None => buf.push_str(w),
        }
        if i + 1 < words.len() {
            buf.push(' ');
        }
    }
    flush(&mut buf, &mut spans);
    spans
}

fn diff_lines(styles: &Styles, diff: &str, max_rows: usize, expanded: bool) -> Vec<Line<'static>> {
    let plain = crate::theme::strip_ansi(diff);
    let all: Vec<&str> = plain.lines().collect();
    let limit = if expanded { 400 } else { max_rows };
    let mut out: Vec<Line<'static>> = vec![];
    for l in all.iter().take(limit) {
        let st = if l.starts_with("+ ") || l.starts_with('+') && !l.starts_with("++") {
            styles.fg(Token::Green)
        } else if l.starts_with("- ") || l.starts_with('-') && !l.starts_with("--") {
            styles.fg(Token::Red)
        } else if l.starts_with("@@") {
            styles.fg(Token::Accent2)
        } else {
            styles.fg(Token::Faint)
        };
        out.push(Line::from(Span::styled((*l).to_string(), st)));
    }
    if all.len() > limit {
        out.push(Line::from(Span::styled(format!("… {} more lines (Ctrl+O for all)", all.len() - limit), styles.fg(Token::Faint))));
    }
    out
}

fn render_block(b: &Block, ctx: &Ctx) -> Vec<Line<'static>> {
    let st = ctx.styles;
    let w = ctx.width.max(8);
    match b {
        Block::Welcome => welcome_lines(st, ctx.welcome, w),
        Block::User { text, queued } => {
            let mut lines: Vec<Line<'static>> =
                text.split('\n').map(|l| Line::from(Span::styled(l.to_string(), st.fg(Token::Ink)))).collect();
            if *queued && let Some(first) = lines.first_mut() {
                first.spans.push(Span::styled("  (queued)", st.fg(Token::Faint)));
            }
            let (a, r) = prefix(st, "›", Token::Accent);
            wrap_with_prefix(&lines, w, &a, &r)
        }
        Block::Assistant { text, .. } => {
            if text.trim().is_empty() {
                return vec![];
            }
            let inner = w.saturating_sub(2).max(4);
            let lines: Vec<Line<'static>> = if ctx.markdown {
                let mut r = Renderer::new(inner, ctx.fold);
                let mut s = r.push(text);
                s.push_str(&r.finish());
                ansi::parse(&s)
            } else {
                text.split('\n').map(|l| Line::from(l.to_string())).collect()
            };
            let (a, r) = prefix(st, "◆", Token::Accent2);
            wrap_with_prefix(&lines, w, &a, &r)
        }
        Block::Reasoning { text, secs, started } => {
            if ctx.hide_thinking {
                return vec![];
            }
            let mut out = vec![];
            match secs {
                None => {
                    let spin = SPINNER[ctx.spinner % SPINNER.len()];
                    let head = thinking_headline(text);
                    let line = format!("{spin} Thinking… {}s", started.elapsed().as_secs());
                    let mut spans = vec![Span::styled(line, st.fg(Token::Accent2))];
                    if !head.is_empty() {
                        spans.push(Span::styled(format!("  {}", truncate(&head, w.saturating_sub(28).max(8))), st.fg(Token::Faint)));
                    }
                    out.push(Line::from(spans));
                }
                Some(s) => {
                    let chars = text.chars().count();
                    out.push(Line::from(Span::styled(
                        format!("◇ Thought for {s:.1}s · {} chars", thousands(chars as u64)),
                        st.fg(Token::Faint),
                    )));
                }
            }
            if ctx.expanded && !text.trim().is_empty() {
                let body: Vec<Line<'static>> =
                    text.split('\n').map(|l| Line::from(Span::styled(l.to_string(), st.fg(Token::Faint)))).collect();
                out.extend(wrap_with_prefix(&body, w, &Span::raw("  "), &Span::raw("  ")));
            }
            out
        }
        Block::Tool { name, summary, state, result, output, diff } => {
            let (glyph, gst) = match state {
                ToolState::Running => (SPINNER[ctx.spinner % SPINNER.len()], st.fg(Token::Accent)),
                ToolState::Ok => ("✓", st.fg(Token::Green)),
                ToolState::Failed => ("✕", st.fg(Token::Red)),
            };
            let mut spans = vec![Span::styled(format!("{glyph} "), gst), Span::styled(name.clone(), st.bold(Token::Ink))];
            let tail = if result.is_empty() || summary.contains(result.as_str()) { String::new() } else { format!("  ⎿ {result}") };
            let room = w.saturating_sub(width(name) + 4);
            let summary_text = truncate(&summary.replace('\n', " "), room.max(10));
            spans.push(Span::raw("  "));
            spans.extend(count_spans(st, &summary_text, st.fg(Token::Muted)));
            if !tail.is_empty() {
                let left = w.saturating_sub(width(name) + 4 + width(&summary_text));
                let rstyle = if *state == ToolState::Failed { st.fg(Token::Red) } else { st.fg(Token::Faint) };
                if left > 6 {
                    spans.extend(count_spans(st, &truncate(&tail.replace('\n', " "), left), rstyle));
                }
            }
            let mut out = vec![Line::from(spans)];
            // a command's output while it runs (the last lines), all of it when expanded
            let shown: Vec<&String> = if ctx.expanded {
                output.iter().rev().take(200).rev().collect()
            } else if *state == ToolState::Running {
                output.iter().rev().take(3).rev().collect()
            } else {
                vec![]
            };
            for l in shown {
                out.push(Line::from(vec![
                    Span::styled("  │ ", st.fg(Token::Line)),
                    Span::styled(truncate(l, w.saturating_sub(4)), st.fg(Token::Faint)),
                ]));
            }
            if let Some(d) = diff {
                let n = d.lines().count();
                let rows = if n <= 40 { n } else { 12 };
                for l in diff_lines(st, d, rows, ctx.expanded) {
                    let mut line = vec![Span::styled("  ", Style::default())];
                    line.extend(l.spans);
                    out.push(Line::from(line));
                }
            }
            if ctx.expanded && !result.is_empty() && result.lines().count() > 1 {
                for l in wrap_plain(result, w.saturating_sub(4)) {
                    out.push(Line::from(Span::styled(format!("  ⎿ {l}"), st.fg(Token::Faint))));
                }
            }
            out
        }
        Block::Notice { level, text } => {
            let (mark, tok) = match level {
                Level::Info => ("ℹ", Token::Muted),
                Level::Warn => ("▲", Token::Amber),
                Level::Error => ("✕", Token::Red),
            };
            let lines: Vec<Line<'static>> = text.split('\n').map(|l| Line::from(Span::styled(l.to_string(), st.fg(tok)))).collect();
            wrap_with_prefix(&lines, w, &Span::styled(format!("{mark} "), st.fg(tok)), &Span::raw("  "))
        }
        Block::System { text } => {
            let lines: Vec<Line<'static>> =
                text.split('\n').map(|l| Line::from(Span::styled(l.to_string(), st.fg(Token::Muted)))).collect();
            wrap_with_prefix(&lines, w, &Span::styled("│ ", st.fg(Token::Line)), &Span::styled("│ ", st.fg(Token::Line)))
        }
        Block::Plan { items } => {
            let mut out = vec![Line::from(Span::styled("Plan", st.bold(Token::Accent)))];
            for it in items {
                let (mark, tok) = match it.status.as_str() {
                    "completed" => ("☑", Token::Green),
                    "in_progress" => ("◐", Token::Accent),
                    _ => ("☐", Token::Muted),
                };
                let mut tstyle = st.fg(if it.status == "completed" { Token::Faint } else { Token::Ink });
                if it.status == "completed" {
                    tstyle = tstyle.add_modifier(Modifier::CROSSED_OUT);
                }
                let text = Line::from(Span::styled(it.step.clone(), tstyle));
                out.extend(wrap_with_prefix(&[text], w, &Span::styled(format!("  {mark} "), st.fg(tok)), &Span::raw("    ")));
            }
            out
        }
        Block::Shown { markdown } => {
            let mut r = Renderer::new(w.saturating_sub(2).max(4), ctx.fold);
            let mut s = r.push(markdown);
            s.push_str(&r.push("\n"));
            s.push_str(&r.finish());
            let lines = ansi::parse(&s);
            wrap_with_prefix(&lines, w, &Span::raw("  "), &Span::raw("  "))
        }
        Block::Summary { text } => wrap_line(&Line::from(Span::styled(text.clone(), st.fg(Token::Faint))), w)
            .into_iter()
            .map(|mut l| {
                l.spans.insert(0, Span::raw("  "));
                l
            })
            .collect(),
    }
}

/// The X mark of the brand: the app icon's 5 x 5 pixel X, one terminal cell per pixel (a cell is
/// about twice as tall as wide, like the icon's pixels). Flat, with no shadow strokes.
const X_MARK: [&str; 5] = ["█   █", " █ █ ", "  █  ", " █ █ ", "█   █"];

/// Where half-row [h] of the mark sits on the icon's gradient: blue (1) across the middle row,
/// violet (0) at the four tips.
fn mark_gradient(h: usize) -> f32 {
    let halves = (X_MARK.len() * 2) as f32;
    let from_middle = ((h as f32 + 0.5) - halves / 2.0).abs() - 0.5;
    1.0 - from_middle / (halves / 2.0 - 1.0)
}

/// One pixel of the mark. In truecolor it is an upper half block whose two halves take the colours
/// of their own half-rows, so the gradient runs in half-row steps; otherwise a full block in one colour.
fn mark_pixel(st: &Styles, row: usize) -> Span<'static> {
    match (st.brand_at(mark_gradient(row * 2)), st.brand_at(mark_gradient(row * 2 + 1))) {
        (Some(top), Some(bottom)) => Span::styled("▀", Style::default().fg(top).bg(bottom)),
        _ => Span::styled("█", st.fg(Token::Accent)),
    }
}

/// The space left of the welcome block, so the mark does not touch the terminal's edge.
const WELCOME_INDENT: &str = "  ";

fn welcome_lines(st: &Styles, w: &Welcome, width_: usize) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = vec![];
    let info: Vec<Line<'static>> = vec![
        Line::from(vec![Span::styled("AInum", st.bold(Token::Ink)), Span::styled(format!("  cli {}", w.version), st.fg(Token::Faint))]),
        Line::from(Span::styled(format!("Model   {}", w.model), st.fg(Token::Muted))),
        Line::from(Span::styled(format!("Folder  {}", w.cwd), st.fg(Token::Muted))),
        Line::from(Span::styled("/ commands · @ files · ! shell · ? keys", st.fg(Token::Faint))),
        Line::default(),
    ];
    for (i, row) in X_MARK.iter().enumerate() {
        let mut spans: Vec<Span<'static>> = vec![Span::raw(WELCOME_INDENT)];
        for ch in row.chars() {
            spans.push(if ch == ' ' { Span::raw(" ") } else { mark_pixel(st, i) });
        }
        spans.push(Span::raw("   "));
        if let Some(l) = info.get(i) {
            spans.extend(l.spans.iter().cloned());
        }
        out.push(Line::from(spans));
    }
    if w.demo {
        out.push(Line::default());
        out.push(Line::from(vec![
            Span::raw(WELCOME_INDENT),
            Span::styled("This is the demo model. Connect a real model with Ctrl+L or /provider", st.fg(Token::Amber)),
        ]));
    }
    if !w.instructions.is_empty() {
        out.push(Line::from(vec![
            Span::raw(WELCOME_INDENT),
            Span::styled(format!("Instruction files  {}", w.instructions.join(", ")), st.fg(Token::Faint)),
        ]));
    }
    out.into_iter().flat_map(|l| wrap_line(&l, width_)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorDepth, Palette, Theme};

    fn styles() -> Styles {
        Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::TrueColor })
    }

    fn ctx<'a>(st: &'a Styles, w: usize, welcome: &'a Welcome) -> Ctx<'a> {
        Ctx { width: w, styles: st, expanded: false, spinner: 0, fold: 0, markdown: true, hide_thinking: false, welcome }
    }

    fn texts(lines: &[Line<'static>]) -> Vec<String> {
        lines.iter().map(ansi::plain).collect()
    }

    #[test]
    fn user_and_assistant_have_role_gutters() {
        let st = styles();
        let wl = Welcome::default();
        let mut t = Transcript::new();
        t.push(Block::User { text: "hello\nsecond line".into(), queued: false });
        t.push(Block::Assistant { text: "**yes**, go ahead".into(), streaming: false });
        let lines = texts(&t.lines(&ctx(&st, 40, &wl)));
        assert_eq!(lines, vec!["› hello", "  second line", "", "◆ yes, go ahead"]);
    }

    #[test]
    fn long_lines_wrap_by_display_width() {
        let st = styles();
        let wl = Welcome::default();
        let mut t = Transcript::new();
        t.push(Block::User { text: "あ".repeat(30), queued: false });
        let lines = t.lines(&ctx(&st, 20, &wl));
        assert!(lines.len() >= 3);
        assert!(texts(&lines).iter().all(|l| width(l) <= 20), "{:?}", texts(&lines));
    }

    #[test]
    fn tool_lines_are_collapsed_with_status_and_counts() {
        let st = styles();
        let wl = Welcome::default();
        let mut t = Transcript::new();
        t.push(Block::Tool {
            name: "edit_file".into(),
            summary: "src/net.rs (+12 -2)".into(),
            state: ToolState::Ok,
            result: "+12 -2".into(),
            output: vec!["noise".into()],
            diff: None,
        });
        let lines = t.lines(&ctx(&st, 80, &wl));
        assert_eq!(lines.len(), 1);
        assert_eq!(ansi::plain(&lines[0]), "✓ edit_file  src/net.rs (+12 -2)");
        // the counts are coloured green and red
        let colours: Vec<_> = lines[0].spans.iter().filter_map(|s| s.style.fg).collect();
        assert!(colours.len() >= 3);
    }

    #[test]
    fn small_diffs_are_inline_and_big_ones_fold() {
        let st = styles();
        let wl = Welcome::default();
        let small = "@@ -1 +1 @@\n- old\n+ new";
        let big: String = (0..60).map(|i| format!("+ line {i}\n")).collect();
        let mut t = Transcript::new();
        t.push(Block::Tool {
            name: "edit_file".into(),
            summary: "a".into(),
            state: ToolState::Ok,
            result: String::new(),
            output: vec![],
            diff: Some(small.into()),
        });
        t.push(Block::Tool {
            name: "write_file".into(),
            summary: "b".into(),
            state: ToolState::Ok,
            result: String::new(),
            output: vec![],
            diff: Some(big),
        });
        let lines = texts(&t.lines(&ctx(&st, 80, &wl)));
        assert!(lines.iter().any(|l| l.trim() == "- old"));
        assert!(lines.iter().any(|l| l.contains("48 more lines")), "{lines:?}");
        let mut c = ctx(&st, 80, &wl);
        c.expanded = true;
        let lines = texts(&t.lines(&c));
        assert!(lines.iter().any(|l| l.trim() == "+ line 59"));
    }

    #[test]
    fn reasoning_is_one_line_with_a_spinner_until_it_ends() {
        let st = styles();
        let wl = Welcome::default();
        let mut t = Transcript::new();
        t.append_reasoning("**Plan the edit**\nmore");
        let lines = texts(&t.lines(&ctx(&st, 80, &wl)));
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("⠋ Thinking… 0s"));
        assert!(lines[0].contains("Plan the edit"));
        t.close_open();
        let lines = texts(&t.lines(&ctx(&st, 80, &wl)));
        assert!(lines[0].starts_with("◇ Thought"));
    }

    #[test]
    fn streaming_text_extends_one_block() {
        let mut t = Transcript::new();
        t.append_text("ab");
        t.append_text("cd");
        assert_eq!(t.len(), 1);
        t.end_text();
        t.append_text("ef");
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn scroll_follows_the_bottom_until_the_user_scrolls() {
        let mut s = Scroll::default();
        let v = s.layout(100, 20);
        assert_eq!((v.top, v.following, v.pill), (80, true, false));
        s.up(5);
        let v = s.layout(100, 20);
        assert_eq!((v.top, v.following), (75, false));
        // new output while scrolled up: the view stays on the same text and the pill shows
        let v = s.layout(110, 20);
        assert_eq!(v.top, 75);
        assert!(v.pill);
        s.to_bottom();
        let v = s.layout(110, 20);
        assert_eq!((v.top, v.pill, v.following), (90, false, true));
        s.to_top();
        assert_eq!(s.layout(110, 20).top, 0);
        s.down(3);
        assert_eq!(s.layout(110, 20).top, 3);
        s.down(100);
        assert!(s.following());
    }

    #[test]
    fn short_content_never_scrolls() {
        let mut s = Scroll::default();
        s.up(10);
        let v = s.layout(5, 20);
        assert_eq!((v.top, v.following), (0, true));
    }

    #[test]
    fn welcome_shows_the_mark_with_a_gradient_only_in_truecolor() {
        use ratatui::style::Color;
        let wl = Welcome { version: "0.1.0".into(), model: "demo|arce-demo".into(), cwd: "~/p".into(), demo: true, instructions: vec![] };
        let tc = styles();
        let lines = welcome_lines(&tc, &wl, 80);
        assert!(lines.len() >= 5);
        let width_of_mark = X_MARK[0].chars().count();
        // the first span is the space left of the mark
        let mark = |l: &Line<'static>| l.spans.iter().skip(1).take(width_of_mark).cloned().collect::<Vec<_>>();
        // the tips are violet (#c995ea) on top, the middle row blue (#1090ff) in both halves
        let top = mark(&lines[0]);
        assert_eq!(top[0].style.fg, Some(Color::Rgb(0xC9, 0x95, 0xEA)));
        assert_eq!(top[4].style.fg, Some(Color::Rgb(0xC9, 0x95, 0xEA)));
        let middle = mark(&lines[2]);
        assert_eq!(middle[2].style.fg, Some(Color::Rgb(0x10, 0x90, 0xFF)));
        assert_eq!(middle[2].style.bg, Some(Color::Rgb(0x10, 0x90, 0xFF)));
        let bottom = mark(&lines[4]);
        assert_eq!(bottom[0].style.bg, Some(Color::Rgb(0xC9, 0x95, 0xEA)));
        // the gradient changes from row to row, symmetric around the middle
        assert_ne!(top[0].style.bg, middle[2].style.fg);
        assert_eq!(top[0].style.fg, bottom[0].style.bg);
        assert_eq!(top[0].style.bg, bottom[0].style.fg);
        let plain = Styles::new(Theme::plain());
        let lines = welcome_lines(&plain, &wl, 80);
        assert!(lines[0].spans.iter().all(|s| s.style.fg.is_none() && s.style.bg.is_none()));
        assert!(texts(&lines).join("\n").contains("AInum"));
    }

    #[test]
    fn the_mark_is_a_flat_pixel_x_without_shadow_strokes() {
        let wl = Welcome { version: "0.1.0".into(), model: "m".into(), cwd: "~".into(), demo: false, instructions: vec![] };
        for st in [styles(), Styles::new(Theme::plain()), Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::Ansi256 })] {
            let lines = welcome_lines(&st, &wl, 80);
            let indent = WELCOME_INDENT.chars().count();
            let marks: Vec<String> = texts(&lines).iter().take(X_MARK.len()).map(|l| l.chars().skip(indent).take(5).collect()).collect();
            assert!(texts(&lines).iter().take(X_MARK.len()).all(|l| l.starts_with(WELCOME_INDENT)));
            for m in &marks {
                assert!(m.chars().all(|c| matches!(c, '█' | '▀' | '▄' | ' ')), "{m:?}");
                assert!(!m.chars().any(|c| "╗╚═╔╝║".contains(c)), "{m:?}");
            }
            // the X: tips in the corners, the crossing in the middle
            let filled = |r: usize, c: usize| marks[r].chars().nth(c).is_some_and(|ch| ch != ' ');
            for (r, c) in [(0, 0), (0, 4), (1, 1), (1, 3), (2, 2), (3, 1), (3, 3), (4, 0), (4, 4)] {
                assert!(filled(r, c), "pixel {r},{c} of {marks:?}");
            }
            assert!(!filled(0, 2) && !filled(2, 0) && !filled(2, 4) && !filled(4, 2));
        }
        for row in X_MARK {
            assert_eq!(row.chars().count(), 5);
        }
        assert_eq!(mark_gradient(0), 0.0);
        assert_eq!(mark_gradient(4), 1.0);
        assert_eq!(mark_gradient(5), 1.0);
        assert_eq!(mark_gradient(9), 0.0);
    }

    #[test]
    fn the_mark_test_backend_render_has_no_box_drawing() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::widgets::Paragraph;
        let wl = Welcome { version: "0.1.0".into(), model: "m".into(), cwd: "~".into(), demo: false, instructions: vec![] };
        let st = styles();
        let lines = welcome_lines(&st, &wl, 60);
        let mut term = Terminal::new(TestBackend::new(60, 8)).unwrap();
        term.draw(|f| f.render_widget(Paragraph::new(lines.clone()), f.area())).unwrap();
        let buf = term.backend().buffer().clone();
        let screen: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(!screen.chars().any(|c| "╗╚═╔╝".contains(c)), "{screen}");
        // two cells of space, then the mark
        assert_eq!(buf[(0, 0)].symbol(), " ");
        assert_eq!(buf[(1, 0)].symbol(), " ");
        assert_eq!(buf[(2, 0)].symbol(), "▀");
        assert_eq!(buf[(4, 2)].symbol(), "▀");
        assert_eq!(buf[(4, 2)].fg, ratatui::style::Color::Rgb(0x10, 0x90, 0xFF));
    }
}
