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

const TAKES_ARG: &[&str] = &["/agent", "/think", "/coding", "/resume", "/export", "/add-dir", "/memory", "/mode"];

/// Built-in commands (the same set as the line display, plus the pickers of the full screen), then
/// the user's own.
pub fn catalogue(custom: &[(String, String)]) -> Vec<CmdInfo> {
    let mut out: Vec<CmdInfo> = crate::repl::COMMANDS
        .iter()
        .map(|(n, d)| CmdInfo { name: (*n).to_string(), desc: (*d).to_string(), takes_arg: TAKES_ARG.contains(n) })
        .collect();
    let extra = [
        ("/provider", "プロバイダ（接続先・キー・モデル一覧）"),
        ("/share", "共有（依頼の承認・共有中の許可・借りているモデル）"),
        ("/sidebar", "右のサイドバーを出す・隠す"),
    ];
    for (n, d) in extra {
        out.push(CmdInfo { name: n.into(), desc: d.into(), takes_arg: false });
    }
    for (n, d) in custom {
        out.push(CmdInfo {
            name: format!("/{n}"), desc: if d.is_empty() { "自作のコマンド".into() } else { d.clone() }, takes_arg: true
        });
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
    NewSession,
    Resumed,
}

pub fn mode_text(m: PermissionMode) -> String {
    format!("{}（{}）", m.as_str(), m.label())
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
        _ = cancel.cancelled() => return "止めました".into(),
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
                "$ {cmd}\n{}終了コード {code}（出力は会話に入りました）",
                if shown.trim().is_empty() { String::new() } else { format!("{}\n", shown.trim_end()) }
            )
        }
        Err(e) => format!("実行できません: {e}"),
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
            say(format!("モデル → {chosen}\n（この実行の間だけ。既定にするには /model の画面で Ctrl+S）"))
        }
        "/mode" => {
            let m = PermissionMode::parse(rest).ok_or_else(|| anyhow::anyhow!("モード「{rest}」はありません（ask / auto-edit / plan / yolo）"))?;
            c.set_mode(m);
            say(format!("モード → {}", mode_text(m)))
        }
        "/agent" => {
            if rest.is_empty() {
                let list: Vec<String> = agents::all().iter().map(|a| format!("  {:<14} {}", a.id, a.name)).collect();
                return say(format!("エージェント {}\n{}", c.settings.agent, list.join("\n")));
            }
            if rest != "auto" && agents::by_id(rest).is_none() {
                anyhow::bail!("エージェント「{rest}」はありません");
            }
            c.settings.agent = rest.to_string();
            say(format!("エージェント → {rest}"))
        }
        "/think" => {
            match rest {
                "" => {}
                "on" => c.settings.thinking = true,
                "off" => c.settings.thinking = false,
                n => {
                    let v: f64 = n.parse().map_err(|_| anyhow::anyhow!("on / off / 0〜1 で書いてください"))?;
                    c.settings.effort = v.clamp(0.0, 1.0);
                    c.settings.thinking = true;
                }
            }
            say(format!("思考 {}  速度⇔精度 {:.2}", if c.settings.thinking { "on" } else { "off" }, c.settings.effort))
        }
        "/coding" => {
            match rest {
                "on" => c.settings.coding.enabled = true,
                "off" => c.settings.coding.enabled = false,
                _ => {}
            }
            let devs = c.settings.coding.developer_refs();
            let mut s = format!(
                "コーディングモード {}  開発モデル {}",
                if c.settings.coding.enabled { "on" } else { "off" },
                if devs.is_empty() { "（未設定: coding.developers）".to_string() } else { devs.join(", ") }
            );
            if c.settings.coding.enabled && !c.coding_ready() {
                s.push_str("\n開発モデルが決まっていないので、まだ分担できません（settings.toml の [coding] developers）");
            }
            say(s)
        }
        "/compact" => match c.compact_now(cancel).await {
            Ok(()) => say("要約しました".into()),
            Err(e) => say(format!("▲ {e}")),
        },
        "/context" => {
            let agent = c.last_agent.unwrap_or(&agents::CODING);
            say(c.context_line(agent, ""))
        }
        "/undo" => match c.undo()? {
            Some((turn, paths)) => {
                let list: Vec<String> = paths.iter().map(|p| format!("  {}", tools::shown_path(&c.cwd, p))).collect();
                say(format!("ターン {turn} のファイルを元に戻しました:\n{}", list.join("\n")))
            }
            None => say("元に戻せる変更はありません".into()),
        },
        "/new" | "/clear" => {
            c.session = Session::create(&c.paths.sessions_dir(), &c.cwd, &c.settings.model, c.session.ephemeral)?;
            c.last_agent = None;
            Ok(Cmd::NewSession)
        }
        "/resume" => {
            let id = if rest.is_empty() {
                Session::latest(&c.paths.sessions_dir(), &c.cwd).ok_or_else(|| anyhow::anyhow!("このフォルダのセッションがありません"))?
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
            say(format!("書き出しました: {}", path.display()))
        }
        "/add-dir" => {
            let p = c.add_dir(&c.cwd.join(rest))?;
            say(format!("作業フォルダに足しました: {}", p.display()))
        }
        "/settings" => {
            // `/settings` alone is the screen's; with a key it reads or changes it for this run only
            let (key, value) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(a, b)| (a, b.trim()));
            if value.is_empty() {
                return say(settings::get_value(&c.settings, key).map(|v| v.to_string()).unwrap_or_else(|| "（ありません）".into()));
            }
            c.settings = settings::set_value(&c.settings, key, value)?;
            if key == "mode" {
                c.perms.mode = c.settings.mode;
            }
            say(format!("この実行の間: {key} = {value}"))
        }
        "/mcp" => {
            if c.mcp.clients.is_empty() {
                return say("MCP サーバーはありません（settings.toml の [[mcp.servers]]）".into());
            }
            let mut lines = vec![];
            for client in &c.mcp.clients {
                lines.push(format!("{}  {} 個の道具", client.id, client.tools.len()));
                for t in &client.tools {
                    lines.push(format!("  {} {}", t.name, t.description.lines().next().unwrap_or("")));
                }
            }
            if c.mcp.lazy {
                lines.push("道具が多いので、モデルには mcp_find / mcp_describe / mcp_call で渡しています".into());
            }
            say(lines.join("\n"))
        }
        "/memory" => {
            if rest.is_empty() {
                anyhow::bail!("/memory のあとに、覚えさせる文を書いてください");
            }
            let path = c.root.join("AGENTS.md");
            let mut text = std::fs::read_to_string(&path).unwrap_or_default();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("- {rest}\n"));
            std::fs::write(&path, text)?;
            c.reload_instructions();
            say(format!("足しました: {}", path.display()))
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
                None => anyhow::bail!("{other} というコマンドはありません（/help）"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_has_the_builtin_commands_the_pickers_and_the_users_own() {
        let c = catalogue(&[("review".into(), "レビュー".into()), ("plain".into(), String::new())]);
        for n in
            ["/help", "/model", "/mode", "/settings", "/permissions", "/status", "/sessions", "/provider", "/share", "/review", "/exit"]
        {
            assert!(c.iter().any(|x| x.name == n), "{n}");
        }
        assert!(c.iter().find(|x| x.name == "/mode").unwrap().takes_arg);
        assert!(!c.iter().find(|x| x.name == "/status").unwrap().takes_arg);
        assert_eq!(c.iter().find(|x| x.name == "/plain").unwrap().desc, "自作のコマンド");
        let mut names: Vec<&str> = c.iter().map(|x| x.name.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), c.len(), "no duplicates");
    }

    #[test]
    fn history_becomes_blocks_without_the_apps_own_notes() {
        let history = vec![
            Message::user("直して"),
            Message::user(format!("{FEEDBACK_PREFIX} the user ran something")),
            Message::Assistant {
                content: "やります".into(),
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
        assert!(matches!(&blocks[0], Block::User { text, .. } if text == "直して"));
        assert!(matches!(&blocks[2], Block::Tool { name, summary, .. } if name == "edit_file" && summary == "src/a.rs"));
    }

    #[test]
    fn mode_text_names_the_mode_and_its_meaning() {
        assert_eq!(mode_text(PermissionMode::Plan), "plan（計画だけ（読み取り専用））");
    }
}
