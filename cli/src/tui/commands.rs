//! Slash commands of the full-screen display. The ones that open a picker are handled by the screen;
//! the rest run in the worker next to the controller and give back text for the transcript.

use anyhow::Result;
use tokio_util::sync::CancellationToken;

use super::transcript::{Block, ToolState};
use crate::agents;
use crate::app;
use crate::compaction::FEEDBACK_PREFIX;
use crate::controller::Controller;
use crate::llm::Message;
use crate::session::{self, Session};
use crate::settings::{self, PermissionMode};
use crate::tools;

/// One entry of the slash popup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmdInfo {
    pub name: String,
    pub desc: String,
    /// the command wants an argument (the popup completes it with a space instead of running it)
    pub takes_arg: bool,
}

const TAKES_ARG: &[&str] = &["/agent", "/think", "/effort", "/coding", "/resume", "/export", "/add-dir", "/memory", "/mode"];

/// Built-in commands (the same set as the line display, plus the pickers of the full screen), then
/// the user's own.
pub fn catalogue(custom: &[(String, String)]) -> Vec<CmdInfo> {
    let mut out: Vec<CmdInfo> = crate::repl::COMMANDS
        .iter()
        .map(|(n, d)| CmdInfo { name: (*n).to_string(), desc: (*d).to_string(), takes_arg: TAKES_ARG.contains(n) })
        .collect();
    let extra = [
        ("/provider", "Providers (endpoints, keys, model lists)"),
        ("/share", "Sharing (approve requests, active grants, borrowed models)"),
        ("/sidebar", "Show or hide the right sidebar"),
    ];
    for (n, d) in extra {
        out.push(CmdInfo { name: n.into(), desc: d.into(), takes_arg: false });
    }
    for (n, d) in custom {
        out.push(CmdInfo { name: format!("/{n}"), desc: if d.is_empty() { "Custom command".into() } else { d.clone() }, takes_arg: true });
    }
    out
}

/// What a command produced.
pub enum Cmd {
    Text(String),
    Quiet,
    Exit,
    /// send this as a message (`/init`, a custom command)
    Send(String),
    /// write the last reply again (`/retry`)
    Retry,
    /// go on with the last reply (`/continue`)
    Continue,
    NewSession,
    Resumed,
    /// a new version was installed: show [text], then start [program] again on this session
    Restart {
        text: String,
        program: std::path::PathBuf,
    },
}

pub fn mode_text(m: PermissionMode) -> String {
    format!("{} ({})", m.as_str(), mode_label(m))
}

/// What a mode means, in a few words (the shared `PermissionMode::label` is the app's Japanese one).
pub fn mode_label(m: PermissionMode) -> &'static str {
    match m {
        PermissionMode::Ask => "ask first",
        PermissionMode::AutoEdit => "edits are automatic",
        PermissionMode::Plan => "plan only (read-only)",
        PermissionMode::Yolo => "allow everything",
    }
}

/// The first argument-ish value of a tool call, for a one-line summary.
fn call_summary(arguments: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(arguments).unwrap_or_default();
    for k in ["path", "command", "pattern", "url", "query", "question"] {
        if let Some(s) = v.get(k).and_then(|x| x.as_str()) {
            return s.lines().next().unwrap_or("").to_string();
        }
    }
    String::new()
}

/// A saved conversation as transcript blocks (what you said, what the model wrote, tool calls).
pub fn history_blocks(history: &[Message]) -> Vec<Block> {
    let mut out = vec![];
    for m in history {
        match m {
            Message::User { content, .. } if !content.starts_with(FEEDBACK_PREFIX) => {
                out.push(Block::User { text: content.clone(), queued: false });
            }
            Message::Assistant { content, tool_calls, .. } => {
                if !content.trim().is_empty() {
                    out.push(Block::Assistant { text: content.clone(), streaming: false });
                }
                for c in tool_calls {
                    out.push(Block::Tool {
                        name: c.name.clone(),
                        summary: call_summary(&c.arguments),
                        state: ToolState::Ok,
                        result: String::new(),
                        output: vec![],
                        diff: None,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// Runs `!command` in the shell for the user; the output goes into the conversation too.
pub async fn shell(c: &mut Controller, cmd: &str, cancel: &CancellationToken) -> String {
    let mut command = if cfg!(windows) {
        let mut x = tokio::process::Command::new("cmd");
        x.arg("/C").arg(cmd);
        x
    } else {
        let mut x = tokio::process::Command::new("sh");
        x.arg("-c").arg(cmd);
        x
    };
    command.current_dir(&c.cwd).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let run = command.output();
    let out = tokio::select! {
        r = run => r,
        _ = cancel.cancelled() => return "Stopped".into(),
    };
    match out {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            let code = out.status.code().map_or("-".into(), |x| x.to_string());
            let max = c.settings.limits.command_max_output_chars;
            let note = format!(
                "{FEEDBACK_PREFIX} The user ran this in the shell: `{cmd}` (exit code {code})\n{}",
                tools::clip_middle(&format!("{stdout}{stderr}"), max)
            );
            let _ = c.session.push(Message::user(c.book().redact(&note)));
            let shown = c.book().redact(&tools::clip_middle(&format!("{stdout}{stderr}"), 20_000));
            format!(
                "$ {cmd}\n{}exit code {code} (the output was added to the conversation)",
                if shown.trim().is_empty() { String::new() } else { format!("{}\n", shown.trim_end()) }
            )
        }
        Err(e) => format!("Cannot run: {e}"),
    }
}

/// A command that works on the controller. Commands that open a picker (`/model` alone, `/settings`
/// alone, `/permissions`, `/status`, `/sessions`, `/provider`, `/share`, `/help`) are the screen's.
pub async fn run(c: &mut Controller, text: &str, cancel: &CancellationToken) -> Result<Cmd> {
    let (name, rest) = text.split_once(char::is_whitespace).map_or((text, ""), |(a, b)| (a, b.trim()));
    let say = |s: String| Ok(Cmd::Text(s));
    match name {
        "/exit" | "/quit" => Ok(Cmd::Exit),
        "/model" => {
            let refs = c.model_refs();
            let chosen = rest.parse::<usize>().ok().and_then(|n| refs.get(n.wrapping_sub(1)).cloned()).unwrap_or_else(|| rest.to_string());
            c.resolve(&chosen).map_err(anyhow::Error::msg)?;
            c.settings.model = chosen.clone();
            say(format!("Model → {chosen}\n(for this run only. To make it the default, press Ctrl+S in the /model screen)"))
        }
        "/mode" => {
            let m = PermissionMode::parse(rest).ok_or_else(|| anyhow::anyhow!("No mode \"{rest}\" (ask / auto-edit / plan / yolo)"))?;
            c.set_mode(m);
            say(format!("Mode → {}", mode_text(m)))
        }
        "/agent" => {
            if rest.is_empty() {
                let list: Vec<String> = agents::all().iter().map(|a| format!("  {:<14} {}", a.id, a.name)).collect();
                return say(format!("Agent {}\n{}", c.settings.agent, list.join("\n")));
            }
            if rest != "auto" && agents::by_id(rest).is_none() {
                anyhow::bail!("No agent \"{rest}\"");
            }
            c.settings.agent = rest.to_string();
            say(format!("Agent → {rest}"))
        }
        "/think" => {
            match rest {
                "" => {}
                "on" => c.settings.thinking = true,
                "off" => c.settings.thinking = false,
                n => {
                    let v: f64 = n.parse().map_err(|_| anyhow::anyhow!("Enter on, off or a number from 0 to 1"))?;
                    c.settings.effort = v.clamp(0.0, 1.0);
                    c.settings.thinking = true;
                }
            }
            say(format!("Thinking {}  speed <-> accuracy {:.2}", if c.settings.thinking { "on" } else { "off" }, c.settings.effort))
        }
        "/effort" => say(crate::effort::command(&mut c.settings, rest).map_err(anyhow::Error::msg)?),
        "/coding" => {
            match rest {
                "on" => c.settings.coding.enabled = true,
                "off" => c.settings.coding.enabled = false,
                _ => {}
            }
            let devs = c.settings.coding.developer_refs();
            let mut s = format!(
                "Coding mode {}  developer models {}",
                if c.settings.coding.enabled { "on" } else { "off" },
                if devs.is_empty() { "(not set: coding.developers)".to_string() } else { devs.join(", ") }
            );
            if c.settings.coding.enabled && !c.coding_ready() {
                s.push_str("\nNo developer models are set, so tasks cannot be split yet ([coding] developers in settings.toml)");
            }
            say(s)
        }
        "/compact" => match c.compact_now(cancel).await {
            Ok(()) => say("Summarized".into()),
            Err(e) => say(format!("▲ {e}")),
        },
        "/context" => {
            let agent = c.last_agent.unwrap_or(&agents::CODING);
            say(c.context_line(agent, ""))
        }
        "/undo" => match c.undo()? {
            Some((turn, paths)) => {
                let list: Vec<String> = paths.iter().map(|p| format!("  {}", tools::shown_path(&c.cwd, p))).collect();
                say(format!("Restored the files of turn {turn}:\n{}", list.join("\n")))
            }
            None => say("Nothing to undo".into()),
        },
        "/retry" => Ok(Cmd::Retry),
        "/pages" => say(crate::tools::show::pages_command(&c.session.dir.join("pages"), rest, &crate::tools::show::open_in_browser)
            .map_err(anyhow::Error::msg)?),
        "/preview" => {
            let reply = crate::repl::last_reply(c);
            say(crate::tools::show::preview_command(&c.session.dir.join("pages"), &reply, rest, &crate::tools::show::open_in_browser)
                .map_err(anyhow::Error::msg)?)
        }
        "/continue" => Ok(Cmd::Continue),
        "/new" | "/clear" => {
            c.session = Session::create(&c.paths.sessions_dir(), &c.cwd, &c.settings.model, c.session.ephemeral)?;
            c.last_agent = None;
            Ok(Cmd::NewSession)
        }
        "/resume" => {
            let id = if rest.is_empty() {
                Session::latest(&c.paths.sessions_dir(), &c.cwd).ok_or_else(|| anyhow::anyhow!("No session for this folder"))?
            } else {
                rest.to_string()
            };
            c.session = Session::open(&c.paths.sessions_dir(), &id)?;
            Ok(Cmd::Resumed)
        }
        "/export" => {
            let file = if rest.is_empty() { format!("arce-{}.md", c.session.id) } else { rest.to_string() };
            let path = c.cwd.join(&file);
            std::fs::write(&path, session::to_markdown(&c.session.title, &c.session.history))?;
            say(format!("Exported: {}", path.display()))
        }
        "/add-dir" => {
            let p = c.add_dir(&c.cwd.join(rest))?;
            say(format!("Added to the working folders: {}", p.display()))
        }
        "/settings" => {
            // `/settings` alone is the screen's; with a key it reads or changes it for this run only
            let (key, value) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(a, b)| (a, b.trim()));
            if value.is_empty() {
                return say(settings::get_value(&c.settings, key).map(|v| v.to_string()).unwrap_or_else(|| "(not set)".into()));
            }
            c.settings = settings::set_value(&c.settings, key, value)?;
            c.reload_extras();
            if key == "mode" {
                c.perms.mode = c.settings.mode;
            }
            say(format!("For this run: {key} = {value}"))
        }
        "/mcp" => {
            if c.mcp.clients.is_empty() {
                return say("No MCP servers ([[mcp.servers]] in settings.toml)".into());
            }
            let mut lines = vec![];
            for client in &c.mcp.clients {
                lines.push(format!("{}  tools: {}", client.id, client.tools.len()));
                for t in &client.tools {
                    lines.push(format!("  {} {}", t.name, t.description.lines().next().unwrap_or("")));
                }
            }
            if c.mcp.lazy {
                lines.push("There are many tools, so the model gets them through mcp_find / mcp_describe / mcp_call".into());
            }
            say(lines.join("\n"))
        }
        "/memory" => {
            if rest.is_empty() {
                anyhow::bail!("Write the text to remember after /memory");
            }
            let path = c.root.join("AGENTS.md");
            let mut text = std::fs::read_to_string(&path).unwrap_or_default();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("- {rest}\n"));
            std::fs::write(&path, text)?;
            c.reload_instructions();
            say(format!("Added: {}", path.display()))
        }
        "/update" => {
            let u = crate::self_update::run(rest, cancel).await?;
            match u.restart {
                Some(program) => Ok(Cmd::Restart { text: u.text, program }),
                None => say(u.text),
            }
        }
        "/init" => Ok(Cmd::Send(
            "Look through this repository (its layout, build files, how it is built and tested, its conventions) and write AGENTS.md at the project root for coding agents: the commands to build, test and lint, the layout, the rules that are easy to break, and the style to follow. Keep it short and concrete. If AGENTS.md exists, improve it instead of replacing what the user wrote."
                .into(),
        )),
        other => {
            let name = other.trim_start_matches('/');
            match app::custom_commands(&c.paths, &c.root).into_iter().find(|(n, _, _)| n == name) {
                Some((_, path, _)) => {
                    let text = std::fs::read_to_string(&path)?;
                    let (_, body) = app::split_frontmatter(&text);
                    Ok(Cmd::Send(app::expand_command(&body, rest)))
                }
                None => anyhow::bail!("No command {other} (/help)"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_has_the_builtin_commands_the_pickers_and_the_users_own() {
        let c = catalogue(&[("review".into(), "Review".into()), ("plain".into(), String::new())]);
        for n in [
            "/help",
            "/model",
            "/mode",
            "/settings",
            "/permissions",
            "/status",
            "/sessions",
            "/provider",
            "/share",
            "/review",
            "/exit",
            "/retry",
            "/continue",
        ] {
            assert!(c.iter().any(|x| x.name == n), "{n}");
        }
        assert!(c.iter().find(|x| x.name == "/mode").unwrap().takes_arg);
        assert!(!c.iter().find(|x| x.name == "/status").unwrap().takes_arg);
        assert_eq!(c.iter().find(|x| x.name == "/plain").unwrap().desc, "Custom command");
        let mut names: Vec<&str> = c.iter().map(|x| x.name.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), c.len(), "no duplicates");
    }

    #[test]
    fn history_becomes_blocks_without_the_apps_own_notes() {
        let history = vec![
            Message::user("fix it"),
            Message::user(format!("{FEEDBACK_PREFIX} the user ran something")),
            Message::Assistant {
                content: "on it".into(),
                reasoning: None,
                tool_calls: vec![crate::llm::ToolCall {
                    id: "1".into(),
                    name: "edit_file".into(),
                    arguments: "{\"path\":\"src/a.rs\"}".into(),
                    extra: None,
                }],
            },
            Message::Tool { tool_call_id: "1".into(), name: "edit_file".into(), content: "ok".into() },
        ];
        let blocks = history_blocks(&history);
        assert_eq!(blocks.len(), 3);
        assert!(matches!(&blocks[0], Block::User { text, .. } if text == "fix it"));
        assert!(matches!(&blocks[2], Block::Tool { name, summary, .. } if name == "edit_file" && summary == "src/a.rs"));
    }

    #[test]
    fn mode_text_names_the_mode_and_its_meaning() {
        assert_eq!(mode_text(PermissionMode::Plan), "plan (plan only (read-only))");
    }
}
