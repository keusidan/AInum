//! What the user sees and answers: the terminal (REPL and `-p` text) and JSON lines for scripts.
//!
//! The controller only talks to [Ui]; how a reply looks is decided here. In the terminal a reply has
//! no name, icon or frame: thinking (folded to a line or streamed faintly), tool lines, the text, and
//! a faint summary line at the end.

use std::future::Future;
use std::io::{IsTerminal, Write};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::llm::Usage;
use crate::markdown::Renderer;
use crate::permissions::ToolKind;
use crate::settings::ShowThinking;
use crate::theme::{self, Style, Token, display_width, paint};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Approval {
    Yes,
    /// yes, and do not ask about this tool again in this session
    Always,
    /// yes, and saved so the same call never asks again ([ApprovalRequest::always])
    Saved,
    No(Option<String>),
}

#[derive(Clone, Debug)]
pub struct ApprovalRequest {
    pub tool: String,
    /// one line: `$ cargo test`, `Overwrite src/main.rs`
    pub title: String,
    /// the rest of the card (a diff, the arguments)
    pub detail: String,
    /// why it asks, when it is not the usual reason
    pub reason: String,
    /// whether "do not ask again" is offered (never for commands)
    pub can_remember: bool,
    /// what the call does (for a screen that shows how risky it is)
    pub kind: ToolKind,
    /// the call reaches outside the work folders
    pub outside: bool,
    /// the call carries a secret
    pub secret: bool,
    /// what "always" saves for this call (None: not offered)
    pub always: Option<crate::saved_rules::Always>,
}

/// An `ask_user` question: its text, the choices, whether several may be chosen, and whether an answer
/// of the user's own words is taken besides the choices (always when there are none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub question: String,
    pub options: Vec<String>,
    pub multi_select: bool,
    pub allow_free_input: bool,
}

impl Question {
    /// A question that takes one choice or any answer.
    pub fn new(question: impl Into<String>, options: Vec<String>) -> Question {
        Question { question: question.into(), options, multi_select: false, allow_free_input: true }
    }

    /// Whether the user's own words are taken (there are no choices, or the question allows it).
    pub fn free(&self) -> bool {
        self.allow_free_input || self.options.is_empty()
    }
}

/// What a typed line answers to a [Question].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typed {
    /// the answer as the model is told it (several choices joined with `, `)
    Answer(String),
    /// nothing was typed: no answer
    Empty,
    /// neither a choice nor an answer the question takes
    Invalid,
}

/// Reads [line] as an answer to [q]: a number picks a choice; with several allowed, numbers separated by
/// commas or spaces pick several; any other text is the user's own answer where the question takes one.
pub fn typed_answer(q: &Question, line: &str) -> Typed {
    let t = line.trim();
    if t.is_empty() {
        return Typed::Empty;
    }
    let picks: Option<Vec<usize>> = t
        .split(|c: char| c == ',' || c == '、' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .map(|w| w.parse::<usize>().ok().filter(|n| *n >= 1 && *n <= q.options.len()))
        .collect();
    if let Some(mut picks) = picks.filter(|p| !p.is_empty() && (q.multi_select || p.len() == 1)) {
        picks.dedup();
        let chosen: Vec<&str> = picks.iter().map(|n| q.options[n - 1].as_str()).collect();
        return Typed::Answer(chosen.join(", "));
    }
    if let Some(o) = q.options.iter().find(|o| o.eq_ignore_ascii_case(t)) {
        return Typed::Answer(o.clone());
    }
    if q.free() { Typed::Answer(t.to_string()) } else { Typed::Invalid }
}

#[derive(Clone, Debug)]
pub struct PlanItem {
    pub step: String,
    pub status: String,
}

/// Counts of one reply: requests to models, tools run, time, tokens.
#[derive(Clone, Debug)]
pub struct RunMeter {
    pub started: Instant,
    pub requests: u32,
    pub developer_requests: u32,
    pub tools: u32,
    pub usage: Usage,
    pub has_usage: bool,
}

impl Default for RunMeter {
    fn default() -> Self {
        RunMeter { started: Instant::now(), requests: 0, developer_requests: 0, tools: 0, usage: Usage::default(), has_usage: false }
    }
}

pub fn clock(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl RunMeter {
    pub fn add_usage(&mut self, u: &Usage) {
        self.usage.add(u);
        self.has_usage = true;
    }

    /// `requests 5 (planner 3, developers 2) · tools 1 · took 1:24 · input 12,340 tokens (cached 9,800) · output 512`
    pub fn line(&self) -> String {
        let mut parts = vec![];
        let total = self.requests + self.developer_requests;
        if self.developer_requests > 0 {
            parts.push(format!("requests {total} (planner {}, developers {})", self.requests, self.developer_requests));
        } else {
            parts.push(format!("requests {total}"));
        }
        if self.tools > 0 {
            parts.push(format!("tools {}", self.tools));
        }
        parts.push(format!("took {}", clock(self.started.elapsed())));
        if self.has_usage {
            let cache = self.usage.cached.map(|c| format!(" (cached {})", thousands(c))).unwrap_or_default();
            parts.push(format!("input {} tokens{cache}", thousands(self.usage.input)));
            parts.push(format!("output {}", thousands(self.usage.output)));
        }
        parts.join(" · ")
    }
}

/// The last headline a model wrote in its thinking (`**…**`, `## …`) or its last line.
pub fn thinking_headline(text: &str) -> String {
    for line in text.lines().rev() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("**").and_then(|r| r.strip_suffix("**")) {
            return h.trim().to_string();
        }
        if t.starts_with('#') {
            return t.trim_start_matches('#').trim().to_string();
        }
    }
    text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string()
}

/// An answer that is still to come (an approval, a question), waited on without holding a thread.
pub type Waiting<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

pub trait Ui: Send + Sync + 'static {
    fn interactive(&self) -> bool;
    /// a reply begins
    fn reply_start(&self) {}
    /// the model and the agent the reply uses, once they are chosen (after [reply_start]; a reply
    /// that fails before that never says)
    fn reply_info(&self, _model: &str, _agent: &str) {}
    /// the session's title was saved
    fn title(&self, _title: &str) {}
    /// a page the `show` tool made for the user to open ([url] when it is served)
    fn page(&self, _title: &str, _path: &str, _url: Option<&str>) {}
    fn text(&self, s: &str);
    fn reasoning(&self, s: &str);
    fn reasoning_end(&self, secs: f64);
    fn tool_start(&self, name: &str, summary: &str);
    /// a line of a tool's output while it runs (commands only); shown live
    fn tool_output(&self, _name: &str, _line: &str) {}
    fn tool_end(&self, name: &str, ok: bool, summary: &str);
    /// the change a file tool is about to make, as a unified diff (lines start with `+ `, `- `, `  `)
    fn tool_diff(&self, _name: &str, _diff: &str) {}
    fn notice(&self, level: Level, msg: &str);
    /// a passing line ("waiting for the model 12s"); None clears it
    fn status(&self, msg: Option<&str>);
    /// Asks the user and waits for the answer (a terminal reads a line).
    fn approve(&self, req: &ApprovalRequest) -> Approval;
    /// Asks the user and waits for the answer (a terminal reads a line).
    fn ask(&self, q: &Question) -> Option<String>;
    /// [approve] as the controller calls it: the wait holds no runtime thread. The default runs
    /// [approve] on the blocking pool; a screen that answers through messages waits for them instead.
    fn approve_async(self: Arc<Self>, req: ApprovalRequest) -> Waiting<Approval> {
        Box::pin(async move { tokio::task::spawn_blocking(move || self.approve(&req)).await.unwrap_or(Approval::No(None)) })
    }
    /// [ask] as the controller calls it (see [approve_async]).
    fn ask_async(self: Arc<Self>, q: Question) -> Waiting<Option<String>> {
        Box::pin(async move { tokio::task::spawn_blocking(move || self.ask(&q)).await.unwrap_or(None) })
    }
    fn plan(&self, items: &[PlanItem]);
    /// Markdown the user should see (a delegated plan, a file a developer wrote)
    fn shown(&self, markdown: &str);
    /// the model now reads the first [count] texts the user sent while the reply ran
    fn steered(&self, _count: usize) {}
    fn reply_end(&self, meter: &RunMeter, ok: bool);
}

struct TermState {
    md: Renderer,
    in_thinking: bool,
    thinking_buf: String,
    thinking_started: Option<Instant>,
    status_shown: bool,
    text_started: bool,
    /// the text so far ends with a new line
    at_line_start: bool,
}

/// The terminal: Markdown when stdout is a terminal, plain text otherwise.
pub struct TerminalUi {
    state: Mutex<TermState>,
    interactive: bool,
    markdown: bool,
    show_thinking: ShowThinking,
    run_summary: bool,
    /// progress goes to stderr when stdout is for the answer only (`-p`)
    progress_to_stderr: bool,
    stderr_tty: bool,
}

impl TerminalUi {
    pub fn new(
        interactive: bool,
        markdown: bool,
        show_thinking: ShowThinking,
        run_summary: bool,
        fold: usize,
        progress_to_stderr: bool,
    ) -> TerminalUi {
        let stdout_tty = std::io::stdout().is_terminal();
        TerminalUi {
            state: Mutex::new(TermState {
                md: Renderer::new(theme::term_width(), fold),
                in_thinking: false,
                thinking_buf: String::new(),
                thinking_started: None,
                status_shown: false,
                text_started: false,
                at_line_start: true,
            }),
            interactive,
            markdown: markdown && stdout_tty,
            show_thinking,
            run_summary,
            progress_to_stderr,
            stderr_tty: std::io::stderr().is_terminal(),
        }
    }

    /// Progress lines (tools, thinking, notices) go here.
    fn side(&self, s: &str) {
        if self.progress_to_stderr {
            if self.stderr_tty {
                eprint!("{s}");
            } else {
                eprint!("{}", theme::strip_ansi(s));
            }
            let _ = std::io::stderr().flush();
        } else {
            print!("{s}");
            let _ = std::io::stdout().flush();
        }
    }

    fn clear_status(&self, st: &mut TermState) {
        if st.status_shown {
            eprint!("\r\x1b[2K");
            st.status_shown = false;
        }
    }

    fn end_thinking(&self, st: &mut TermState) {
        if st.in_thinking {
            st.in_thinking = false;
            if self.show_thinking == ShowThinking::Full && !st.thinking_buf.ends_with('\n') {
                self.side("\n");
            }
        }
    }

    fn break_text_line(&self, st: &mut TermState) {
        // a tool line or notice after text that did not end its line
        if st.text_started && !st.at_line_start {
            let rest = if self.markdown { st.md.finish() } else { "\n".into() };
            print!("{rest}");
            let _ = std::io::stdout().flush();
            st.at_line_start = true;
        }
    }
}

impl Ui for TerminalUi {
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn reply_start(&self) {
        let mut st = self.state.lock().unwrap();
        st.text_started = false;
        st.at_line_start = true;
        st.thinking_buf.clear();
        st.md = Renderer::new(theme::term_width(), st.md.fold);
    }

    fn text(&self, s: &str) {
        let mut st = self.state.lock().unwrap();
        self.clear_status(&mut st);
        self.end_thinking(&mut st);
        if !st.text_started {
            st.text_started = true;
        }
        let out = if self.markdown { st.md.push(s) } else { s.to_string() };
        if !out.is_empty() {
            print!("{out}");
            let _ = std::io::stdout().flush();
        }
        if !s.is_empty() {
            st.at_line_start = s.ends_with('\n');
        }
    }

    fn reasoning(&self, s: &str) {
        let mut st = self.state.lock().unwrap();
        if self.show_thinking == ShowThinking::Hidden {
            return;
        }
        if !st.in_thinking {
            st.in_thinking = true;
            st.thinking_started.get_or_insert_with(Instant::now);
            if self.show_thinking == ShowThinking::Full {
                self.clear_status(&mut st);
                self.break_text_line(&mut st);
                self.side(&format!("{}\n", paint("◆ Thinking…", Style::fg(Token::Accent2))));
            }
        }
        st.thinking_buf.push_str(s);
        match self.show_thinking {
            ShowThinking::Full => self.side(&paint(s, Style::fg(Token::Faint))),
            ShowThinking::Summary => {
                let secs = st.thinking_started.map_or(0, |t| t.elapsed().as_secs());
                let head = thinking_headline(&st.thinking_buf);
                let width = theme::term_width().saturating_sub(24);
                let head: String = head
                    .chars()
                    .scan(0, |w, c| {
                        *w += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                        (*w <= width).then_some(c)
                    })
                    .collect();
                if self.stderr_tty {
                    eprint!(
                        "\r\x1b[2K{} {}",
                        paint(&format!("◆ Thinking… {secs}s"), Style::fg(Token::Accent2)),
                        paint(&head, Style::fg(Token::Faint))
                    );
                    st.status_shown = true;
                }
            }
            ShowThinking::Hidden => {}
        }
    }

    fn reasoning_end(&self, secs: f64) {
        let mut st = self.state.lock().unwrap();
        if self.show_thinking == ShowThinking::Hidden || st.thinking_buf.is_empty() {
            st.in_thinking = false;
            return;
        }
        self.clear_status(&mut st);
        self.end_thinking(&mut st);
        let chars = st.thinking_buf.chars().count();
        self.side(&format!("{}\n", paint(&format!("◇ Thought ({secs:.1}s · {} chars)", thousands(chars as u64)), Style::fg(Token::Faint))));
        st.thinking_buf.clear();
        st.thinking_started = None;
    }

    fn page(&self, title: &str, path: &str, url: Option<&str>) {
        let at = crate::tools::show::address((!path.is_empty()).then(|| std::path::Path::new(path)), url);
        if at.is_empty() {
            return;
        }
        {
            let mut st = self.state.lock().unwrap();
            self.clear_status(&mut st);
            self.end_thinking(&mut st);
            self.break_text_line(&mut st);
        }
        let name = if title.trim().is_empty() { "Page" } else { title.trim() };
        self.side(&format!(
            "{} {} {}\n",
            paint("◆", Style::fg(Token::Accent2)),
            paint(name, Style::fg(Token::Ink).bold()),
            paint(&at, Style::fg(Token::Accent))
        ));
        if crate::notify::configured().is_some_and(|ui| ui.open_pages)
            && let Err(e) = crate::tools::show::open_in_browser(&at)
        {
            self.side(&format!("  {}\n", paint(&format!("could not open it: {e}"), Style::fg(Token::Amber))));
        }
    }

    fn tool_start(&self, name: &str, summary: &str) {
        let mut st = self.state.lock().unwrap();
        self.clear_status(&mut st);
        self.end_thinking(&mut st);
        self.break_text_line(&mut st);
        self.side(&format!(
            "{} {} {}\n",
            paint("●", Style::fg(Token::Accent)),
            paint(name, Style::fg(Token::Ink).bold()),
            paint(summary, Style::fg(Token::Muted))
        ));
    }

    fn tool_output(&self, name: &str, line: &str) {
        if name != "run_command" {
            return;
        }
        self.side(&format!("  {line}\n"));
    }

    fn tool_end(&self, _name: &str, ok: bool, summary: &str) {
        let mut st = self.state.lock().unwrap();
        self.clear_status(&mut st);
        let mark = if ok { paint("⎿", Style::fg(Token::Faint)) } else { paint("⎿", Style::fg(Token::Red)) };
        let text = if ok { paint(summary, Style::fg(Token::Faint)) } else { paint(summary, Style::fg(Token::Red)) };
        self.side(&format!("  {mark} {text}\n"));
    }

    fn notice(&self, level: Level, msg: &str) {
        let mut st = self.state.lock().unwrap();
        self.clear_status(&mut st);
        self.end_thinking(&mut st);
        self.break_text_line(&mut st);
        let (mark, style) = match level {
            Level::Info => ("ℹ", Style::fg(Token::Muted)),
            Level::Warn => ("▲", Style::fg(Token::Amber)),
            Level::Error => ("✕", Style::fg(Token::Red)),
        };
        let line = format!("{} {}\n", paint(mark, style), paint(msg, style));
        if level == Level::Info {
            self.side(&line);
        } else {
            eprint!("{}", if self.stderr_tty { line } else { theme::strip_ansi(&line) });
        }
    }

    fn status(&self, msg: Option<&str>) {
        let mut st = self.state.lock().unwrap();
        if !self.stderr_tty {
            return;
        }
        match msg {
            Some(m) => {
                eprint!("\r\x1b[2K{}", paint(m, Style::fg(Token::Muted)));
                st.status_shown = true;
            }
            None => self.clear_status(&mut st),
        }
        let _ = std::io::stderr().flush();
    }

    fn approve(&self, req: &ApprovalRequest) -> Approval {
        if !self.interactive {
            return Approval::No(Some("cannot approve in non-interactive mode (allow it with --mode or permissions.allow)".into()));
        }
        {
            let mut st = self.state.lock().unwrap();
            self.clear_status(&mut st);
            self.end_thinking(&mut st);
            self.break_text_line(&mut st);
        }
        let edge = |s: &str| paint(s, Style::fg(Token::Amber));
        let mut card = format!("{} {}\n", edge("╭ Confirm"), paint(&req.tool, Style::fg(Token::Ink).bold()));
        card.push_str(&format!("{} {}\n", edge("│"), req.title));
        for line in req.detail.lines().take(60) {
            card.push_str(&format!("{} {line}\n", edge("│")));
        }
        if req.detail.lines().count() > 60 {
            card.push_str(&format!(
                "{} {}\n",
                edge("│"),
                paint(&format!("… {} more lines", req.detail.lines().count() - 60), Style::fg(Token::Faint))
            ));
        }
        if !req.reason.is_empty() {
            card.push_str(&format!("{} {}\n", edge("│"), paint(&format!("Reason: {}", req.reason), Style::fg(Token::Amber))));
        }
        let mut choices = format!("{} Run", paint("[y]", Style::fg(Token::Green).bold()));
        if req.can_remember {
            choices.push_str(&format!("  {} Don't ask again for this tool", paint("[a]", Style::fg(Token::Accent).bold())));
        }
        if req.always.is_some() {
            choices.push_str(&format!("  {} Always (saved)", paint("[A]", Style::fg(Token::Accent).bold())));
        }
        choices.push_str(&format!("  {} Deny (you can add a reason after it)", paint("[n]", Style::fg(Token::Red).bold())));
        card.push_str(&format!("{} {choices}\n", edge("╰")));
        crate::notify::tell(crate::notify::Event::NeedsYou, &format!("Waiting for your approval: {}", req.title));
        eprint!("{card}{} ", paint("›", Style::fg(Token::Accent)));
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).unwrap_or(0) == 0 {
            return Approval::No(None);
        }
        let t = line.trim();
        let lower = t.to_lowercase();
        if lower == "y" || lower == "yes" || t == "はい" {
            Approval::Yes
        } else if (t == "A" || lower == "save") && req.always.is_some() {
            Approval::Saved
        } else if (lower == "a" || lower == "always") && req.can_remember {
            Approval::Always
        } else {
            let reason = t.trim_start_matches(['n', 'N']).trim_start_matches([':', '：', ' ']).trim();
            Approval::No((!reason.is_empty()).then(|| reason.to_string()))
        }
    }

    fn ask(&self, q: &Question) -> Option<String> {
        if !self.interactive {
            return None;
        }
        {
            let mut st = self.state.lock().unwrap();
            self.clear_status(&mut st);
            self.end_thinking(&mut st);
            self.break_text_line(&mut st);
        }
        let mut card = format!("{} {}\n", paint("╭ Question", Style::fg(Token::Accent)), paint(&q.question, Style::fg(Token::Ink).bold()));
        for (i, o) in q.options.iter().enumerate() {
            card.push_str(&format!(
                "{} {} {o}\n",
                paint("│", Style::fg(Token::Accent)),
                paint(&format!("{}.", i + 1), Style::fg(Token::Accent))
            ));
        }
        card.push_str(&format!("{} {}\n", paint("╰", Style::fg(Token::Accent)), paint(ask_hint(q), Style::fg(Token::Faint))));
        eprint!("{card}");
        crate::notify::tell(crate::notify::Event::NeedsYou, &format!("A question waits for your answer: {}", q.question));
        loop {
            eprint!("{} ", paint("›", Style::fg(Token::Accent)));
            let _ = std::io::stderr().flush();
            let mut line = String::new();
            if std::io::stdin().read_line(&mut line).unwrap_or(0) == 0 {
                return None;
            }
            match typed_answer(q, &line) {
                Typed::Answer(a) => return Some(a),
                Typed::Empty => return None,
                Typed::Invalid => eprintln!("{}", paint("Choose by number", Style::fg(Token::Amber))),
            }
        }
    }

    fn plan(&self, items: &[PlanItem]) {
        let mut st = self.state.lock().unwrap();
        self.clear_status(&mut st);
        self.break_text_line(&mut st);
        let mut s = String::new();
        for it in items {
            let (mark, style) = match it.status.as_str() {
                "completed" => ("☑", Style::fg(Token::Green)),
                "in_progress" => ("◐", Style::fg(Token::Accent)),
                _ => ("☐", Style::fg(Token::Muted)),
            };
            let text = if it.status == "completed" {
                paint(&it.step, Style::fg(Token::Faint).strike())
            } else {
                paint(&it.step, Style::fg(Token::Ink))
            };
            s.push_str(&format!("  {} {text}\n", paint(mark, style)));
        }
        self.side(&s);
    }

    fn shown(&self, markdown: &str) {
        let mut st = self.state.lock().unwrap();
        self.clear_status(&mut st);
        self.break_text_line(&mut st);
        let out = if self.markdown {
            let mut r = Renderer::new(theme::term_width(), st.md.fold);
            let mut o = r.push(markdown);
            o.push_str(&r.push("\n"));
            o.push_str(&r.finish());
            o
        } else {
            format!("{markdown}\n")
        };
        self.side(&out);
    }

    fn reply_end(&self, meter: &RunMeter, ok: bool) {
        let mut st = self.state.lock().unwrap();
        self.clear_status(&mut st);
        self.end_thinking(&mut st);
        let rest = if self.markdown { st.md.finish() } else { String::new() };
        if !rest.is_empty() {
            print!("{rest}");
        } else if st.text_started && !st.at_line_start {
            println!();
        }
        let _ = std::io::stdout().flush();
        st.text_started = false;
        st.at_line_start = true;
        if self.run_summary && (self.interactive || self.stderr_tty) {
            let line = paint(&meter.line(), Style::fg(Token::Faint));
            let mark = if ok { "" } else { "✕ " };
            if self.progress_to_stderr {
                eprintln!("{mark}{line}");
            } else {
                println!("{mark}{line}");
            }
        }
    }
}

/// JSON for scripts: one object at the end (`json`), or one line per event (`stream-json`).
pub struct JsonUi {
    pub stream: bool,
    pub text: Mutex<String>,
    pub events: Mutex<Vec<Value>>,
}

impl JsonUi {
    pub fn new(stream: bool) -> JsonUi {
        JsonUi { stream, text: Mutex::new(String::new()), events: Mutex::new(vec![]) }
    }

    fn emit(&self, v: Value) {
        if self.stream {
            println!("{v}");
            let _ = std::io::stdout().flush();
        } else {
            self.events.lock().unwrap().push(v);
        }
    }
}

impl Ui for JsonUi {
    fn interactive(&self) -> bool {
        false
    }
    fn text(&self, s: &str) {
        self.text.lock().unwrap().push_str(s);
        if self.stream {
            self.emit(json!({ "type": "text", "text": s }));
        }
    }
    fn reasoning(&self, s: &str) {
        if self.stream {
            self.emit(json!({ "type": "reasoning", "text": s }));
        }
    }
    fn reasoning_end(&self, secs: f64) {
        if self.stream {
            self.emit(json!({ "type": "reasoning_end", "seconds": secs }));
        }
    }
    fn tool_start(&self, name: &str, summary: &str) {
        self.emit(json!({ "type": "tool_call", "name": name, "summary": summary }));
    }
    fn tool_output(&self, name: &str, line: &str) {
        if self.stream {
            self.emit(json!({ "type": "tool_progress", "name": name, "text": line }));
        }
    }
    fn tool_end(&self, name: &str, ok: bool, summary: &str) {
        self.emit(json!({ "type": "tool_result", "name": name, "ok": ok, "summary": summary }));
    }
    fn notice(&self, level: Level, msg: &str) {
        let l = match level {
            Level::Info => "info",
            Level::Warn => "warning",
            Level::Error => "error",
        };
        self.emit(json!({ "type": "notice", "level": l, "message": msg }));
    }
    fn status(&self, _msg: Option<&str>) {}
    fn approve(&self, req: &ApprovalRequest) -> Approval {
        self.emit(json!({ "type": "approval_refused", "tool": req.tool, "title": req.title }));
        Approval::No(Some("cannot approve in non-interactive mode (allow it with --mode or permissions.allow)".into()))
    }
    fn ask(&self, q: &Question) -> Option<String> {
        self.emit(json!({ "type": "question_unanswered", "question": q.question }));
        None
    }
    fn plan(&self, items: &[PlanItem]) {
        self.emit(
            json!({ "type": "plan", "items": items.iter().map(|i| json!({"step": i.step, "status": i.status})).collect::<Vec<_>>() }),
        );
    }
    fn shown(&self, markdown: &str) {
        self.emit(json!({ "type": "shown", "markdown": markdown }));
    }
    fn reply_end(&self, meter: &RunMeter, ok: bool) {
        if self.stream {
            self.emit(
                json!({ "type": "reply_end", "ok": ok, "requests": meter.requests + meter.developer_requests, "tools": meter.tools }),
            );
        }
    }
}

/// The line under a question that says how to answer it.
pub fn ask_hint(q: &Question) -> &'static str {
    match (q.options.is_empty(), q.multi_select, q.free()) {
        (true, _, _) => "Type your answer",
        (false, true, true) => "Numbers separated by commas, or any answer",
        (false, true, false) => "Numbers separated by commas",
        (false, false, true) => "A number, or any answer",
        (false, false, false) => "A number",
    }
}

/// Pads [text] to [width] columns.
pub fn pad(text: &str, width: usize) -> String {
    let w = display_width(text);
    if w >= width { text.to_string() } else { format!("{text}{}", " ".repeat(width - w)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_line_reads_like_the_app() {
        let mut m = RunMeter { requests: 3, developer_requests: 2, tools: 1, ..Default::default() };
        m.add_usage(&Usage { input: 12340, output: 512, cached: Some(9800) });
        let line = m.line();
        assert!(line.starts_with("requests 5 (planner 3, developers 2) · tools 1 · took 0:00"), "{line}");
        assert!(line.ends_with("input 12,340 tokens (cached 9,800) · output 512"), "{line}");
    }

    #[test]
    fn headline_prefers_bold_and_headings() {
        assert_eq!(thinking_headline("**Plan**\nstep one\n"), "Plan");
        assert_eq!(thinking_headline("a\n## Check tests\nb"), "Check tests");
        assert_eq!(thinking_headline("first\nlast\n"), "last");
    }

    #[test]
    fn a_typed_line_picks_one_or_several_choices_or_is_the_users_own_answer() {
        let mut q = Question::new("Which?", vec!["Rust".into(), "Go".into(), "Dart".into()]);
        assert_eq!(typed_answer(&q, " 2 "), Typed::Answer("Go".into()));
        assert_eq!(typed_answer(&q, "dart"), Typed::Answer("Dart".into()));
        assert_eq!(typed_answer(&q, "1,3"), Typed::Answer("1,3".into()), "one choice only: the words are the answer");
        assert_eq!(typed_answer(&q, ""), Typed::Empty);
        q.multi_select = true;
        assert_eq!(typed_answer(&q, "1, 3"), Typed::Answer("Rust, Dart".into()));
        assert_eq!(typed_answer(&q, "3 1"), Typed::Answer("Dart, Rust".into()));
        assert_eq!(typed_answer(&q, "Zig"), Typed::Answer("Zig".into()));
        q.allow_free_input = false;
        assert_eq!(typed_answer(&q, "Zig"), Typed::Invalid);
        assert_eq!(typed_answer(&q, "4"), Typed::Invalid, "out of range");
        assert_eq!(ask_hint(&q), "Numbers separated by commas");
        // with no choices, any answer is taken whatever the flag says
        let open = Question { allow_free_input: false, ..Question::new("Name?", vec![]) };
        assert_eq!(typed_answer(&open, "Ada"), Typed::Answer("Ada".into()));
        assert_eq!(ask_hint(&open), "Type your answer");
    }

    #[test]
    fn clock_and_thousands() {
        assert_eq!(clock(Duration::from_secs(84)), "1:24");
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(thousands(12), "12");
    }
}
