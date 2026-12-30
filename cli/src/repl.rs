//! The interactive loop: a line editor, slash commands, `!command` and `@file`.

use std::borrow::Cow;
use std::io::Write;

use anyhow::Result;
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::validate::Validator;
use rustyline::{Context, Editor, Helper};
use tokio_util::sync::CancellationToken;

use crate::agents;
use crate::app;
use crate::controller::{Controller, Outcome, Start};
use crate::llm::Message;
use crate::session::{self, Session};
use crate::settings::{self, PermissionMode};
use crate::theme::{Style, Token, accent, faint, muted, paint};
use crate::tools;
use crate::ui::{Level, pad};

pub const COMMANDS: &[(&str, &str)] = &[
    ("/help", "List commands"),
    ("/model", "Switch model (/model provider|model, or a number)"),
    ("/mode", "Approval mode (ask / auto-edit / plan / yolo)"),
    ("/agent", "Pin the agent (auto / general / coding / research / artifact / file-analysis)"),
    ("/think", "Thinking (on / off / 0-1 for speed <-> accuracy)"),
    ("/effort", "Thinking depth (off / low / medium / high / max; Ctrl+T)"),
    ("/coding", "Turn coding mode (task split) on / off"),
    ("/compact", "Summarize the earlier conversation now"),
    ("/context", "Token breakdown before sending"),
    ("/undo", "Restore the files changed in the last turn"),
    ("/retry", "Write the last reply again"),
    ("/continue", "Go on with the last reply from where it stopped"),
    ("/copy", "Copy the last reply (/copy <n>: its nth code block) to the clipboard"),
    ("/pages", "The pages shown in this session (/pages <n> opens one)"),
    ("/preview", "Open the last HTML or SVG block of the reply as a page (/preview <n>)"),
    ("/new", "Start a new session"),
    ("/sessions", "List sessions (/sessions <word> to search)"),
    ("/resume", "Open a session (/resume <id>; with no id, list them)"),
    ("/export", "Export the conversation as Markdown (/export file.md)"),
    ("/add-dir", "Add a working folder"),
    ("/permissions", "Show the mode and rules"),
    ("/settings", "Show or change settings (/settings key value, for this run only)"),
    ("/mcp", "MCP servers and tools"),
    ("/memory", "Add a line to AGENTS.md (/memory <text>)"),
    ("/init", "Have AGENTS.md written for this repository"),
    ("/status", "Current model, mode and session"),
    ("/update", "Update ainum and the GUI app (/update cli, /update gui, --check)"),
    ("/exit", "Exit"),
];

struct ArceHelper {
    names: Vec<String>,
}

impl Completer for ArceHelper {
    type Candidate = Pair;
    fn complete(&self, line: &str, pos: usize, _ctx: &Context<'_>) -> rustyline::Result<(usize, Vec<Pair>)> {
        let head = &line[..pos];
        if !head.starts_with('/') || head.contains(' ') {
            return Ok((0, vec![]));
        }
        let c =
            self.names.iter().filter(|n| n.starts_with(head)).map(|n| Pair { display: n.clone(), replacement: format!("{n} ") }).collect();
        Ok((0, c))
    }
}

impl Hinter for ArceHelper {
    type Hint = String;
}
impl Highlighter for ArceHelper {
    fn highlight_prompt<'b, 's: 'b, 'p: 'b>(&'s self, prompt: &'p str, _default: bool) -> Cow<'b, str> {
        Cow::Borrowed(prompt)
    }
}
impl Validator for ArceHelper {}
impl Helper for ArceHelper {}

fn banner(c: &Controller) {
    let logo = paint("AInum", Style::fg(Token::Accent).bold());
    println!("{logo} {}", faint(&format!("cli {}", env!("CARGO_PKG_VERSION"))));
    let mode = c.perms.mode;
    println!("{} {}  {} {}  {} {}", muted("Model"), c.settings.model, muted("Mode"), mode_badge(mode), muted("Folder"), c.cwd.display());
    if c.settings.model.starts_with("demo|") {
        println!("{}", faint("This is the demo model. Connect a real model with `ainum providers add --id <id> --url <address>`."));
    }
    if !c.instructions.is_empty() {
        let names: Vec<String> = c.instructions.iter().map(|(p, _)| tools::shown_path(&c.cwd, p)).collect();
        println!("{} {}", muted("Instruction files"), names.join(", "));
    }
    println!("{}", faint("/help for commands · Enter to send · \\ at line end for a newline · Ctrl-C stops the reply · Ctrl-D exits"));
    if let Some(note) = c.session.cut_off_note() {
        c.ui.notice(Level::Warn, &note);
    }
}

fn mode_badge(m: PermissionMode) -> String {
    let style = match m {
        PermissionMode::Ask => Style::fg(Token::Green),
        PermissionMode::AutoEdit => Style::fg(Token::Accent),
        PermissionMode::Plan => Style::fg(Token::Accent2),
        PermissionMode::Yolo => Style::fg(Token::Amber).bold(),
    };
    paint(&format!("{} ({})", m.as_str(), crate::tui::commands::mode_label(m)), style)
}

/// Sends with Ctrl-C wired to stopping the reply.
pub async fn send(c: &mut Controller, text: &str) -> Outcome {
    start(c, Start::Send { input: text, images: vec![] }).await
}

/// Runs a reply ([Start]) with Ctrl-C wired to stopping it.
pub async fn start(c: &mut Controller, how: Start<'_>) -> Outcome {
    let cancel = CancellationToken::new();
    let watcher = {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                cancel.cancel();
            }
        })
    };
    let r = c.start(how, cancel).await;
    watcher.abort();
    match &r {
        Outcome::Done => crate::notify::tell(crate::notify::Event::Done, "The reply is ready"),
        Outcome::Failed(e) => crate::notify::tell(crate::notify::Event::Failed, &format!("The reply failed: {e}")),
        Outcome::Cancelled => {}
    }
    r
}

pub async fn run(mut c: Controller, first: Option<String>) -> Result<()> {
    banner(&c);
    crate::notify::configure(&c.settings.ui);
    // the look for a newer version runs beside the prompt; what it found shows before the next one
    let mut update = match crate::update_check::remembered(&c.paths, &c.settings.ui) {
        Some(line) => {
            if let Some(line) = line {
                c.ui.notice(Level::Info, &line);
            }
            None
        }
        None => {
            let (paths, ui) = (c.paths.clone(), c.settings.ui.clone());
            Some(tokio::spawn(async move { crate::update_check::check(&paths, &ui).await }))
        }
    };
    let mut names: Vec<String> = COMMANDS.iter().map(|(n, _)| n.to_string()).collect();
    for (n, _, _) in app::custom_commands(&c.paths, &c.root) {
        names.push(format!("/{n}"));
    }
    let mut ed: Editor<ArceHelper, rustyline::history::DefaultHistory> = Editor::new()?;
    ed.set_helper(Some(ArceHelper { names }));
    let history = c.paths.history_file();
    if let Some(dir) = history.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = ed.load_history(&history);
    if let Some(text) = first {
        println!("{} {text}", accent("›"));
        send(&mut c, &text).await;
    }
    loop {
        if update.as_ref().is_some_and(|h| h.is_finished())
            && let Some(h) = update.take()
            && let Ok(Some(line)) = h.await
        {
            c.ui.notice(Level::Info, &line);
        }
        println!();
        let prompt = paint("› ", Style::fg(Token::Accent).bold());
        let mut input = String::new();
        let mut first_line = true;
        let line = loop {
            let p = if first_line { prompt.clone() } else { paint("… ", Style::fg(Token::Faint)) };
            let read = tokio::task::block_in_place(|| ed.readline(&p));
            match read {
                Ok(l) => {
                    if let Some(stripped) = l.strip_suffix('\\') {
                        input.push_str(stripped);
                        input.push('\n');
                        first_line = false;
                        continue;
                    }
                    input.push_str(&l);
                    break Some(input);
                }
                Err(ReadlineError::Interrupted) => {
                    if input.is_empty() {
                        println!("{}", faint("(to exit: Ctrl-D or /exit)"));
                    }
                    break Some(String::new());
                }
                Err(ReadlineError::Eof) => break None,
                Err(e) => return Err(e.into()),
            }
        };
        let Some(line) = line else { break };
        let text = line.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let _ = ed.add_history_entry(text.as_str());
        let _ = ed.save_history(&history);
        if let Some(cmd) = text.strip_prefix('!') {
            shell(&mut c, cmd.trim()).await;
            continue;
        }
        if text.starts_with('/') {
            match command(&mut c, &text).await {
                Ok(true) => break,
                Ok(false) => {}
                Err(e) => c.ui.notice(Level::Error, &format!("{e:#}")),
            }
            continue;
        }
        if c.settings.ui.token_line {
            let agent = agents::select(&text, false, &c.settings.agent, c.last_agent);
            println!("{}", faint(&c.context_line(agent, &text)));
        }
        send(&mut c, &text).await;
    }
    println!("{}", faint(&format!("Session {} (continue with ainum -r {})", c.session.id, c.session.id)));
    Ok(())
}

/// `!command`: runs in the shell; the output is added to the conversation for the model to see.
async fn shell(c: &mut Controller, cmd: &str) {
    if cmd.is_empty() {
        return;
    }
    let mut command = if cfg!(windows) {
        let mut x = tokio::process::Command::new("cmd");
        x.arg("/C").arg(cmd);
        x
    } else {
        let mut x = tokio::process::Command::new("sh");
        x.arg("-c").arg(cmd);
        x
    };
    command.current_dir(&c.cwd);
    match command.output().await {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            print!("{stdout}");
            if !stderr.is_empty() {
                eprint!("{}", paint(&stderr, Style::fg(Token::Amber)));
            }
            let _ = std::io::stdout().flush();
            let code = out.status.code().map_or("-".into(), |x| x.to_string());
            let max = c.settings.limits.command_max_output_chars;
            let note = format!(
                "{} The user ran this in the shell: `{cmd}` (exit code {code})\n{}",
                crate::compaction::FEEDBACK_PREFIX,
                tools::clip_middle(&format!("{stdout}{stderr}"), max)
            );
            let _ = c.session.push(Message::user(c.book().redact(&note)));
            println!("{}", faint(&format!("Exit code {code} (output added to the conversation)")));
        }
        Err(e) => c.ui.notice(Level::Error, &format!("Cannot run: {e}")),
    }
}

/// A slash command; Ok(true) ends the loop.
pub async fn command(c: &mut Controller, text: &str) -> Result<bool> {
    let (name, rest) = text.split_once(char::is_whitespace).map_or((text, ""), |(a, b)| (a, b.trim()));
    match name {
        "/exit" | "/quit" => return Ok(true),
        "/help" => {
            for (n, d) in COMMANDS {
                println!("  {} {}", accent(&pad(n, 14)), muted(d));
            }
            let custom = app::custom_commands(&c.paths, &c.root);
            if !custom.is_empty() {
                println!("{}", muted("Custom commands"));
                for (n, _, d) in custom {
                    println!("  {} {}", accent(&pad(&format!("/{n}"), 14)), muted(&d));
                }
            }
            println!("  {} {}", accent(&pad("!command", 14)), muted("Run in the shell (output goes into the conversation)"));
            println!("  {} {}", accent(&pad("@path", 14)), muted("Attach a file or folder"));
        }
        "/model" => {
            if rest.is_empty() {
                list_models(c);
                return Ok(false);
            }
            let refs = c.model_refs();
            let chosen = rest.parse::<usize>().ok().and_then(|n| refs.get(n.wrapping_sub(1)).cloned()).unwrap_or_else(|| rest.to_string());
            c.resolve(&chosen).map_err(anyhow::Error::msg)?;
            c.settings.model = chosen.clone();
            println!("{} {}", muted("Model →"), chosen);
            println!("{}", faint("(for this run only. To save it: ainum config set model \"…\")"));
        }
        "/mode" => {
            if rest.is_empty() {
                println!("{} {}", muted("Mode"), mode_badge(c.perms.mode));
                for m in [PermissionMode::Ask, PermissionMode::AutoEdit, PermissionMode::Plan, PermissionMode::Yolo] {
                    println!("  {} {}", accent(&pad(m.as_str(), 10)), muted(crate::tui::commands::mode_label(m)));
                }
                return Ok(false);
            }
            let m = PermissionMode::parse(rest).ok_or_else(|| anyhow::anyhow!("no mode \"{rest}\""))?;
            c.set_mode(m);
            println!("{} {}", muted("Mode →"), mode_badge(m));
        }
        "/agent" => {
            if rest.is_empty() {
                println!("{} {}", muted("Agent"), c.settings.agent);
                for a in agents::all() {
                    println!("  {} {}", accent(&pad(a.id, 14)), muted(a.name));
                }
                return Ok(false);
            }
            if rest != "auto" && agents::by_id(rest).is_none() {
                anyhow::bail!("no agent \"{rest}\"");
            }
            c.settings.agent = rest.to_string();
            println!("{} {rest}", muted("Agent →"));
        }
        "/effort" => match crate::effort::command(&mut c.settings, rest) {
            Ok(text) => println!("{}", muted(&text)),
            Err(e) => c.ui.notice(Level::Error, &e),
        },
        "/think" => {
            match rest {
                "" => {}
                "on" => c.settings.thinking = true,
                "off" => c.settings.thinking = false,
                n => {
                    let v: f64 = n.parse().map_err(|_| anyhow::anyhow!("use on / off / 0-1"))?;
                    c.settings.effort = v.clamp(0.0, 1.0);
                    c.settings.thinking = true;
                }
            }
            println!(
                "{} {}  {} {:.2}",
                muted("Thinking"),
                if c.settings.thinking { "on" } else { "off" },
                muted("Speed <-> accuracy"),
                c.settings.effort
            );
        }
        "/coding" => {
            match rest {
                "on" => c.settings.coding.enabled = true,
                "off" => c.settings.coding.enabled = false,
                _ => {}
            }
            let devs = c.settings.coding.developer_refs();
            println!(
                "{} {}  {} {}",
                muted("Coding mode"),
                if c.settings.coding.enabled { "on" } else { "off" },
                muted("Developer models"),
                if devs.is_empty() { "(not set: coding.developers)".to_string() } else { devs.join(", ") }
            );
            if c.settings.coding.enabled && !c.coding_ready() {
                c.ui.notice(Level::Warn, "No developer models are set, so work cannot be split yet ([coding] developers in settings.toml)");
            }
        }
        "/compact" => {
            let cancel = CancellationToken::new();
            if let Err(e) = c.compact_now(&cancel).await {
                c.ui.notice(Level::Warn, &e);
            }
        }
        "/context" => {
            let agent = c.last_agent.unwrap_or(&agents::CODING);
            println!("{}", c.context_line(agent, ""));
        }
        "/undo" => match c.undo()? {
            Some((turn, paths)) => {
                println!("{} {turn} {}", muted("Files from turn"), muted("restored:"));
                for p in paths {
                    println!("  {}", tools::shown_path(&c.cwd, &p));
                }
            }
            None => println!("{}", muted("No changes to undo")),
        },
        "/retry" => {
            start(c, Start::Regenerate).await;
        }
        "/pages" => match crate::tools::show::pages_command(&c.session.dir.join("pages"), rest, &crate::tools::show::open_in_browser) {
            Ok(text) => println!("{text}"),
            Err(e) => c.ui.notice(Level::Warn, &e),
        },
        "/preview" => {
            let reply = last_reply(c);
            match crate::tools::show::preview_command(&c.session.dir.join("pages"), &reply, rest, &crate::tools::show::open_in_browser) {
                Ok(text) => println!("{}", muted(&text)),
                Err(e) => c.ui.notice(Level::Warn, &e),
            }
        }
        "/copy" => {
            let reply = c.session.history.iter().rev().find_map(|m| match m {
                Message::Assistant { content, .. } if !content.trim().is_empty() => Some(content.as_str()),
                _ => None,
            });
            match crate::clip::pick(reply.unwrap_or(""), rest) {
                Ok((text, said)) => {
                    crate::notify::write(&crate::clip::osc52(&text));
                    println!("{}", muted(&said));
                }
                Err(e) => c.ui.notice(Level::Warn, &e),
            }
        }
        "/continue" => {
            start(c, Start::Continue).await;
        }
        "/new" | "/clear" => {
            c.session = Session::create(&c.paths.sessions_dir(), &c.cwd, &c.settings.model, c.session.ephemeral)?;
            c.last_agent = None;
            println!("{} {}", muted("New session"), c.session.id);
        }
        "/sessions" => {
            let dir = c.paths.sessions_dir();
            if rest.is_empty() {
                for i in session::list(&dir).into_iter().take(20) {
                    println!("  {} {} {}", accent(&i.id), pad(&i.title, 40), faint(&format!("messages: {} · {}", i.messages, i.cwd)));
                }
            } else {
                for (i, hit) in session::search(&dir, rest).into_iter().take(20) {
                    println!("  {} {}\n      {}", accent(&i.id), i.title, faint(&hit));
                }
            }
        }
        "/resume" if rest.is_empty() => {
            // every session to pick from (the app's too), not just this folder's newest
            let list = session::list(&c.paths.sessions_dir());
            if list.is_empty() {
                println!("{}", muted("No sessions yet"));
            }
            for i in list.into_iter().take(20) {
                println!("  {} {} {}", accent(&i.id), pad(&i.title, 40), faint(&format!("messages: {} · {}", i.messages, i.cwd)));
            }
            println!("{}", faint("Open one with /resume <id>"));
        }
        "/resume" => {
            c.session = Session::open(&c.paths.sessions_dir(), rest)?;
            println!("{} {} (messages: {})", muted("Session"), c.session.title, c.session.history.len());
            for m in c.session.history.iter().rev().take(4).collect::<Vec<_>>().into_iter().rev() {
                let (who, t) = match m {
                    Message::User { content, .. } => ("›", content.as_str()),
                    Message::Assistant { content, .. } => ("◆", content.as_str()),
                    Message::Tool { .. } => continue,
                };
                let line: String = t.lines().next().unwrap_or("").chars().take(100).collect();
                println!("  {} {}", accent(who), faint(&line));
            }
            if let Some(note) = c.session.cut_off_note() {
                c.ui.notice(Level::Warn, &note);
            }
        }
        "/export" => {
            let file = if rest.is_empty() { format!("arce-{}.md", c.session.id) } else { rest.to_string() };
            let path = c.cwd.join(&file);
            std::fs::write(&path, session::to_markdown(&c.session.title, &c.session.history))?;
            println!("{} {}", muted("Exported:"), path.display());
        }
        "/add-dir" => {
            let p = c.add_dir(&c.cwd.join(rest))?;
            println!("{} {}", muted("Added working folder:"), p.display());
        }
        "/permissions" => {
            println!("{} {}", muted("Mode"), mode_badge(c.perms.mode));
            for (label, rules) in [("allow", &c.perms.allow), ("ask", &c.perms.ask), ("deny", &c.perms.deny)] {
                let list: Vec<&str> = rules.iter().map(|r| r.text.as_str()).collect();
                println!("  {} {}", accent(&pad(label, 6)), if list.is_empty() { faint("none") } else { list.join(", ") });
            }
            let roots: Vec<String> = c.perms.roots.iter().map(|p| p.display().to_string()).collect();
            println!("  {} {}", accent(&pad("folders", 6)), roots.join(", "));
            let approved: Vec<&String> = c.perms.approved.iter().collect();
            if !approved.is_empty() {
                println!("  {} {:?}", accent("Tools approved for this run"), approved);
            }
        }
        "/settings" => {
            if rest.is_empty() {
                for (k, _) in settings::CHAT_CHANGEABLE {
                    let v = settings::get_value(&c.settings, k).map(|v| v.to_string()).unwrap_or_default();
                    println!("  {} {} {}", accent(&pad(k, 34)), pad(&v, 14), faint(settings::chat_label(k)));
                }
                println!("{}", faint(&format!("File: {}", c.paths.settings_file().display())));
                return Ok(false);
            }
            let (key, value) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(a, b)| (a, b.trim()));
            if value.is_empty() {
                println!("{}", settings::get_value(&c.settings, key).map(|v| v.to_string()).unwrap_or_else(|| "(not set)".into()));
            } else {
                c.settings = settings::set_value(&c.settings, key, value)?;
                c.reload_extras();
                crate::notify::configure(&c.settings.ui);
                if key == "mode" {
                    c.perms.mode = c.settings.mode;
                }
                println!("{} {key} = {value}", muted("For this run:"));
            }
        }
        "/mcp" => {
            if c.mcp.clients.is_empty() {
                println!("{}", muted("No MCP servers ([[mcp.servers]] in settings.toml)"));
            }
            for client in &c.mcp.clients {
                println!("  {} {}", accent(&client.id), faint(&format!("tools: {}", client.tools.len())));
                for t in &client.tools {
                    println!("    {} {}", t.name, faint(t.description.lines().next().unwrap_or("")));
                }
            }
            if c.mcp.lazy {
                println!("{}", faint("There are many tools, so the model gets them through mcp_find / mcp_describe / mcp_call"));
            }
        }
        "/memory" => {
            if rest.is_empty() {
                anyhow::bail!("write the text to remember after /memory");
            }
            let path = c.root.join("AGENTS.md");
            let mut text = std::fs::read_to_string(&path).unwrap_or_default();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("- {rest}\n"));
            std::fs::write(&path, text)?;
            c.reload_instructions();
            println!("{} {}", muted("Added:"), path.display());
        }
        "/init" => {
            let prompt = "Look through this repository (its layout, build files, how it is built and tested, its conventions) and write AGENTS.md at the project root for coding agents: the commands to build, test and lint, the layout, the rules that are easy to break, and the style to follow. Keep it short and concrete. If AGENTS.md exists, improve it instead of replacing what the user wrote.";
            send(c, prompt).await;
            c.reload_instructions();
        }
        "/update" => {
            let cancel = tokio_util::sync::CancellationToken::new();
            match crate::self_update::run(rest, &cancel).await {
                Ok(u) => {
                    println!("{}", u.text);
                    // nothing runs between lines here: the new version takes over this session now
                    if let Some(program) = u.restart {
                        let e = crate::self_update::restart_into(&program, &c.session.id);
                        c.ui.notice(Level::Error, &format!("could not start {}: {e}", program.display()));
                    }
                }
                Err(e) => c.ui.notice(Level::Error, &format!("{e:#}")),
            }
        }
        "/status" => {
            println!("{} {}", muted("Model"), c.settings.model);
            println!("{} {}", muted("Mode"), mode_badge(c.perms.mode));
            println!("{} {} (messages: {})", muted("Session"), c.session.id, c.session.history.len());
            println!("{} {}", muted("Agent"), c.last_agent.map_or(c.settings.agent.clone(), |a| a.id.to_string()));
            if let Some(m) = &c.last_meter {
                println!("{} {}", muted("Last reply"), m.line());
            }
        }
        other => {
            let name = other.trim_start_matches('/');
            match app::custom_commands(&c.paths, &c.root).into_iter().find(|(n, _, _)| n == name) {
                Some((_, path, _)) => {
                    let text = std::fs::read_to_string(&path)?;
                    let (_, body) = app::split_frontmatter(&text);
                    let msg = app::expand_command(&body, rest);
                    send(c, &msg).await;
                }
                None => anyhow::bail!("no command {other} (see /help)"),
            }
        }
    }
    Ok(false)
}

/// The text of the model's last reply ("" before the first).
pub fn last_reply(c: &Controller) -> String {
    c.session
        .history
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::Assistant { content, .. } if !content.trim().is_empty() => Some(content.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn list_models(c: &Controller) {
    for (i, r) in c.model_refs().iter().enumerate() {
        let mark = if *r == c.settings.model { paint("●", Style::fg(Token::Accent)) } else { " ".into() };
        println!("  {mark} {} {r}", faint(&format!("{:>2}.", i + 1)));
    }
    println!("{}", faint("Switch with /model <number> or /model provider|model. Models not listed also work as provider|model"));
}
