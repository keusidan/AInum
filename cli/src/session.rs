//! Sessions: the conversation on disk, and the files as they were before a turn changed them.
//!
//! A session is one JSONL file (`sessions/<id>.jsonl`), appended to as the conversation goes; a
//! compaction appends the new history whole, so nothing earlier is rewritten. Before a tool changes a
//! file, its earlier content is copied to `sessions/<id>/checkpoints/<turn>/`, once per turn, so
//! `/undo` can put the files of the last turn back.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::llm::Message;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Record {
    Meta {
        id: String,
        created: String,
        cwd: String,
        model: String,
    },
    Msg {
        m: Message,
    },
    /// the whole history after a compaction or an undo
    Replace {
        history: Vec<Message>,
    },
    Title {
        title: String,
    },
    Turn {
        n: u32,
    },
    /// how a reply ended (see [ReplyRecord]); written once per turn, after the turn's messages
    Reply(Box<ReplyRecord>),
    /// the tools the model loaded with `tool_search` (or by calling one), the whole list each time it
    /// changes: they are sent in full for the rest of the conversation. Empty after a compaction. Older
    /// readers skip it as a kind they do not know.
    Tools {
        loaded: Vec<String>,
    },
}

/// What one reply was, written when its turn ends: who answered, how long the model thought, what the
/// reply used and how it ended. A reader puts it on the reply of turn [turn](ReplyRecord::turn) (the
/// messages after the `turn` record of that number). Older readers skip it as a kind they do not know.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ReplyRecord {
    /// the turn the reply belongs to: the `n` of the `turn` record written when it began
    pub turn: u32,
    /// when the turn began and ended (RFC 3339, as the meta record's `created`)
    pub started: String,
    pub ended: String,
    /// `completed`, `interrupted` or `failed`, as `turn/completed` says
    pub status: String,
    /// what went wrong, for a failed reply
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// the provider and model that answered last (a fallback may have replaced the first one)
    pub provider: String,
    pub model: String,
    /// the model the conversation keeps, as the app asked for it (`provider|model`); null: it follows
    /// the model in use. Left out when nothing said (a reply in the terminal), so a reader keeps what it had.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none", deserialize_with = "stated")]
    pub model_ref: Option<Option<String>>,
    /// the agent's id and its name
    pub agent: String,
    pub agent_name: String,
    /// how long the model thought, in seconds, over every request of the reply
    pub thinking_secs: f64,
    pub usage: ReplyUsage,
    /// the tool runs as the screen listed them, in order (left out when none)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolRun>,
    /// what the screen drew besides the text (a shown Markdown, a page), in order (left out when none)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<ShownBlock>,
}

/// One tool run of a reply, as `turn/toolEnd` (and `turn/toolDiff` before it) told the screen.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ToolRun {
    pub name: String,
    pub summary: String,
    pub ok: bool,
    /// lines the run added and removed, for a file tool that changed a file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<u32>,
}

/// A block the screen drew in a reply: a Markdown (`turn/shown`) or a page (`turn/page`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ShownBlock {
    /// how many characters (Unicode scalar values) of the reply's text had come before it
    pub after_chars: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<PageRef>,
}

/// A page the `show` tool made: its title, its file and, for a page a program serves, its address.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PageRef {
    pub title: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// What a reply used (the `meter` of `turn/completed`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ReplyUsage {
    pub requests: u32,
    pub developer_requests: u32,
    pub tools: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// left out when no provider said
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<u64>,
    pub ms: u64,
}

/// A value that is there (null or not) as `Some`; a missing one stays `None` through `default`.
fn stated<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Info {
    pub id: String,
    pub title: String,
    pub created: String,
    pub cwd: String,
    pub model: String,
    pub messages: usize,
    pub modified: Option<std::time::SystemTime>,
}

pub struct Session {
    pub id: String,
    pub dir: PathBuf,
    pub file: PathBuf,
    pub history: Vec<Message>,
    pub title: String,
    pub turn: u32,
    /// sent as the provider's prompt cache key when the provider wants one
    pub cache_key: String,
    /// writes are skipped (tests, `--no-session`)
    pub ephemeral: bool,
    /// how the last reply ended (`completed`, `interrupted`, `failed`), as its `reply` record says; None
    /// before the first one
    pub last_status: Option<String>,
    /// the held-back tools the model has loaded, in the order it loaded them (see [Record::Tools])
    pub loaded: Vec<String>,
    /// how long the file was when it was last read or written here; a longer one means another
    /// program (the app) went on with the conversation
    seen: AtomicU64,
}

/// Whether [id] can name a session: lowercase letters, digits and `_ . -`, starting with a letter or
/// a digit, at most 64 characters (`^[a-z0-9][a-z0-9_.\-]{0,63}$`). The ids this command line makes
/// (`20261211-093000-1a2b`) are of this kind; the app checks the same rule.
pub fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    let Some(first) = bytes.first() else { return false };
    let plain = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    bytes.len() <= 64 && plain(first) && bytes[1..].iter().all(|b| plain(b) || matches!(b, b'_' | b'.' | b'-'))
}

fn new_id() -> String {
    let now = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let tail: u32 = rand::random::<u32>() % 0x10000;
    format!("{now}-{tail:04x}")
}

fn random_key() -> String {
    let n: u64 = rand::random();
    format!("arce-{n:016x}")
}

impl Session {
    pub fn create(sessions_dir: &Path, cwd: &Path, model: &str, ephemeral: bool) -> Result<Session> {
        Session::start(sessions_dir, new_id(), cwd, model, ephemeral)
    }

    /// A new session under [id] (which must follow [valid_id]), its meta record written as [create]
    /// writes it. The app names its sessions itself.
    pub fn create_with_id(sessions_dir: &Path, id: &str, cwd: &Path, model: &str) -> Result<Session> {
        anyhow::ensure!(valid_id(id), "{id} cannot name a session");
        Session::start(sessions_dir, id.to_string(), cwd, model, false)
    }

    fn start(sessions_dir: &Path, id: String, cwd: &Path, model: &str, ephemeral: bool) -> Result<Session> {
        let s = Session {
            dir: sessions_dir.join(&id),
            file: sessions_dir.join(format!("{id}.jsonl")),
            id: id.clone(),
            history: vec![],
            title: String::new(),
            turn: 0,
            cache_key: random_key(),
            ephemeral,
            last_status: None,
            loaded: vec![],
            seen: AtomicU64::new(0),
        };
        if !ephemeral {
            fs::create_dir_all(sessions_dir)?;
            s.append(&Record::Meta {
                id,
                created: chrono::Local::now().to_rfc3339(),
                cwd: cwd.display().to_string(),
                model: model.to_string(),
            })?;
        }
        Ok(s)
    }

    pub fn open(sessions_dir: &Path, id: &str) -> Result<Session> {
        let file = sessions_dir.join(format!("{id}.jsonl"));
        let text = fs::read_to_string(&file).with_context(|| format!("session {id} not found"))?;
        let mut s = Session {
            dir: sessions_dir.join(id),
            file,
            id: id.to_string(),
            history: vec![],
            title: String::new(),
            turn: 0,
            cache_key: format!("arce-{id}"),
            ephemeral: false,
            last_status: None,
            loaded: vec![],
            seen: AtomicU64::new(text.len() as u64),
        };
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(rec) = serde_json::from_str::<Record>(line) else { continue };
            match rec {
                Record::Msg { m } => s.history.push(m),
                Record::Replace { history } => s.history = history,
                Record::Title { title } => s.title = title,
                Record::Turn { n } => s.turn = n,
                Record::Reply(r) => s.last_status = Some(r.status),
                Record::Tools { loaded } => s.loaded = loaded,
                Record::Meta { .. } => {}
            }
        }
        // a reply cut off in the middle may have left calls without results: drop the dangling tail
        s.history = without_dangling_calls(std::mem::take(&mut s.history));
        Ok(s)
    }

    /// The working folder in the meta record of session [id], when it has one.
    pub fn meta_cwd(sessions_dir: &Path, id: &str) -> Option<String> {
        let text = fs::read_to_string(sessions_dir.join(format!("{id}.jsonl"))).ok()?;
        text.lines().find_map(|l| match serde_json::from_str::<Record>(l) {
            Ok(Record::Meta { cwd, .. }) if !cwd.is_empty() => Some(cwd),
            _ => None,
        })
    }

    /// The newest session of [cwd] (for `--continue`).
    pub fn latest(sessions_dir: &Path, cwd: &Path) -> Option<String> {
        let cwd = cwd.display().to_string();
        list(sessions_dir).into_iter().find(|i| i.cwd == cwd).map(|i| i.id)
    }

    fn append(&self, rec: &Record) -> Result<()> {
        if self.ephemeral {
            return Ok(());
        }
        let before = file_len(&self.file);
        let mut f = OpenOptions::new().create(true).append(true).open(&self.file)?;
        // the line and its end in one write, so another program appending to the same file (the app,
        // through `ainum app-server`) never lands between the two
        let mut line = serde_json::to_string(rec)?;
        line.push('\n');
        f.write_all(line.as_bytes())?;
        drop(f);
        // only our own line was added: the file is still the one read; otherwise leave it to be read again
        if before == self.seen.load(Ordering::Relaxed) {
            self.seen.store(file_len(&self.file), Ordering::Relaxed);
        }
        Ok(())
    }

    /// Reads the session again when another program (the app) wrote to it since it was read or
    /// written here; returns whether it did.
    pub fn reload_if_changed(&mut self) -> Result<bool> {
        if self.ephemeral || !self.file.is_file() || file_len(&self.file) == self.seen.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let dir = self.file.parent().map(Path::to_path_buf).unwrap_or_default();
        let fresh = Session::open(&dir, &self.id)?;
        self.history = fresh.history;
        self.title = fresh.title;
        self.last_status = fresh.last_status;
        self.loaded = fresh.loaded;
        self.turn = self.turn.max(fresh.turn);
        self.seen.store(fresh.seen.load(Ordering::Relaxed), Ordering::Relaxed);
        Ok(true)
    }

    pub fn push(&mut self, m: Message) -> Result<()> {
        self.append(&Record::Msg { m: m.clone() })?;
        self.history.push(m);
        Ok(())
    }

    pub fn replace(&mut self, history: Vec<Message>) -> Result<()> {
        self.append(&Record::Replace { history: history.clone() })?;
        self.history = history;
        Ok(())
    }

    /// Adds [names] to the loaded tools (those already there are not added again) and notes the new list;
    /// returns the names that were new.
    pub fn load_tools(&mut self, names: &[String]) -> Result<Vec<String>> {
        let mut fresh: Vec<String> = vec![];
        for n in names {
            if !self.loaded.contains(n) && !fresh.contains(n) {
                fresh.push(n.clone());
            }
        }
        if fresh.is_empty() {
            return Ok(fresh);
        }
        self.loaded.extend(fresh.iter().cloned());
        self.append(&Record::Tools { loaded: self.loaded.clone() })?;
        Ok(fresh)
    }

    /// Forgets the loaded tools (after a compaction the model searches again) and notes it.
    pub fn clear_loaded_tools(&mut self) -> Result<()> {
        if self.loaded.is_empty() {
            return Ok(());
        }
        self.loaded.clear();
        self.append(&Record::Tools { loaded: vec![] })
    }

    pub fn set_title(&mut self, title: &str) -> Result<()> {
        self.title = title.to_string();
        self.append(&Record::Title { title: title.to_string() })
    }

    /// Notes how the reply of a turn ended (see [ReplyRecord]).
    pub fn record_reply(&mut self, reply: &ReplyRecord) -> Result<()> {
        self.last_status = Some(reply.status.clone());
        self.append(&Record::Reply(Box::new(reply.clone())))
    }

    /// What to tell the user when the last reply did not finish: a reply that was stopped can go on
    /// (`/continue`, when some of it was written) or be written again (`/retry`); a failed one can be
    /// written again. None when it finished, or when there is nothing to answer.
    pub fn cut_off_note(&self) -> Option<String> {
        let wrote = matches!(self.history.last(), Some(Message::Assistant { .. }));
        let asked = self.history.iter().any(|m| matches!(m, Message::User { .. }));
        match self.last_status.as_deref() {
            Some("interrupted") if wrote => {
                Some("The last reply of this session was cut off: /continue goes on from where it stopped, /retry writes it again".into())
            }
            Some("interrupted") if asked => Some("The last reply of this session was stopped before it began: /retry writes it".into()),
            Some("failed") if asked => Some("The last reply of this session failed: /retry writes it again".into()),
            _ => None,
        }
    }

    pub fn next_turn(&mut self) -> Result<u32> {
        self.turn += 1;
        self.append(&Record::Turn { n: self.turn })?;
        Ok(self.turn)
    }

    fn checkpoint_dir(&self, turn: u32) -> PathBuf {
        self.dir.join("checkpoints").join(format!("{turn:06}"))
    }

    /// Keeps [path] as it is now, once per turn (the first change of a turn is the one to undo).
    pub fn checkpoint(&self, path: &Path) -> Result<()> {
        let dir = self.checkpoint_dir(self.turn);
        let manifest_path = dir.join("manifest.json");
        let mut manifest: Vec<Saved> =
            fs::read_to_string(&manifest_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if manifest.iter().any(|s| s.path == path) {
            return Ok(());
        }
        fs::create_dir_all(&dir)?;
        let existed = path.is_file();
        let backup = format!("{}.bak", manifest.len());
        if existed {
            fs::copy(path, dir.join(&backup)).with_context(|| format!("cannot back up {}", path.display()))?;
        }
        manifest.push(Saved { path: path.to_path_buf(), existed, backup });
        fs::write(manifest_path, serde_json::to_string_pretty(&manifest)?)?;
        Ok(())
    }

    /// Puts back the files of the newest turn that changed any; returns the turn and the paths.
    pub fn undo(&self) -> Result<Option<(u32, Vec<PathBuf>)>> {
        let root = self.dir.join("checkpoints");
        let Ok(entries) = fs::read_dir(&root) else { return Ok(None) };
        let mut turns: Vec<(u32, PathBuf)> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()).map(|n| (n, e.path())))
            .collect();
        turns.sort();
        let Some((turn, dir)) = turns.pop() else { return Ok(None) };
        let manifest: Vec<Saved> = serde_json::from_str(&fs::read_to_string(dir.join("manifest.json"))?)?;
        let mut restored = vec![];
        for s in manifest.iter().rev() {
            if s.existed {
                if let Some(parent) = s.path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(dir.join(&s.backup), &s.path)?;
            } else if s.path.is_file() {
                fs::remove_file(&s.path)?;
            }
            restored.push(s.path.clone());
        }
        fs::remove_dir_all(&dir)?;
        Ok(Some((turn, restored)))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
    path: PathBuf,
    existed: bool,
    backup: String,
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// [history] without assistant tool calls whose results never came (and anything after them).
pub fn without_dangling_calls(mut history: Vec<Message>) -> Vec<Message> {
    loop {
        let Some(pos) = history.iter().rposition(|m| matches!(m, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty())) else {
            return history;
        };
        let Message::Assistant { tool_calls, .. } = &history[pos] else { unreachable!() };
        let answered = tool_calls
            .iter()
            .all(|c| history[pos + 1..].iter().any(|m| matches!(m, Message::Tool { tool_call_id, .. } if *tool_call_id == c.id)));
        if answered {
            return history;
        }
        history.truncate(pos);
    }
}

/// Every session, newest first.
pub fn list(sessions_dir: &Path) -> Vec<Info> {
    let Ok(entries) = fs::read_dir(sessions_dir) else { return vec![] };
    let mut out: Vec<Info> = vec![];
    for e in entries.flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("jsonl") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let mut info = Info { modified: e.metadata().and_then(|m| m.modified()).ok(), ..Default::default() };
        for line in text.lines() {
            match serde_json::from_str::<Record>(line) {
                Ok(Record::Meta { id, created, cwd, model }) => {
                    info.id = id;
                    info.created = created;
                    info.cwd = cwd;
                    info.model = model;
                }
                Ok(Record::Title { title }) => info.title = title,
                Ok(Record::Msg { m }) => {
                    info.messages += 1;
                    if info.title.is_empty()
                        && let Message::User { content, .. } = &m
                    {
                        info.title = content.chars().take(40).collect();
                    }
                }
                Ok(Record::Replace { history }) => info.messages = history.len(),
                _ => {}
            }
        }
        if !info.id.is_empty() {
            out.push(info);
        }
    }
    out.sort_by_key(|i| std::cmp::Reverse(i.modified));
    out
}

/// Sessions whose title or text holds every word of [query] (case does not matter).
pub fn search(sessions_dir: &Path, query: &str) -> Vec<(Info, String)> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return vec![];
    }
    let mut out = vec![];
    for info in list(sessions_dir) {
        let Ok(text) = fs::read_to_string(sessions_dir.join(format!("{}.jsonl", info.id))) else { continue };
        let lower = text.to_lowercase();
        if !words.iter().all(|w| lower.contains(w.as_str()) || info.title.to_lowercase().contains(w.as_str())) {
            continue;
        }
        // the first message that holds the first word, as the hit to show
        let hit = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Record>(l).ok())
            .filter_map(|r| if let Record::Msg { m } = r { Some(m.text().to_string()) } else { None })
            .find(|t| t.to_lowercase().contains(words[0].as_str()))
            .map(|t| {
                let flat = t.split_whitespace().collect::<Vec<_>>().join(" ");
                flat.chars().take(80).collect()
            })
            .unwrap_or_default();
        out.push((info, hit));
    }
    out
}

/// A title from the first message: its first line, cut to [max] characters.
pub fn title_from(text: &str, max: usize) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if line.chars().count() <= max { line.to_string() } else { format!("{}…", line.chars().take(max).collect::<String>()) }
}

/// The conversation as Markdown (for `/export`).
pub fn to_markdown(title: &str, history: &[Message]) -> String {
    let mut b = format!("# {}\n\n", if title.is_empty() { "AInum" } else { title });
    for m in history {
        match m {
            Message::User { content, .. } => b.push_str(&format!("## User\n\n{content}\n\n")),
            Message::Assistant { content, tool_calls, .. } => {
                if !content.trim().is_empty() {
                    b.push_str(&format!("## AInum\n\n{content}\n\n"));
                }
                for c in tool_calls {
                    b.push_str(&format!("> Tool `{}` {}\n\n", c.name, c.arguments.chars().take(200).collect::<String>()));
                }
            }
            Message::Tool { name, content, .. } => {
                let head: String = content.chars().take(600).collect();
                b.push_str(&format!("<details><summary>{name} result</summary>\n\n```\n{head}\n```\n\n</details>\n\n"));
            }
        }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::ToolCall;

    #[test]
    fn the_loaded_tools_are_kept_with_the_session_and_cleared_by_a_compaction() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::create(dir.path(), Path::new("/w"), "p|m", false).unwrap();
        assert_eq!(s.load_tools(&["show".into(), "mcp_a__b".into(), "show".into()]).unwrap(), ["show", "mcp_a__b"]);
        assert!(s.load_tools(&["show".into()]).unwrap().is_empty(), "nothing new, nothing written");
        let again = Session::open(dir.path(), &s.id).unwrap();
        assert_eq!(again.loaded, ["show", "mcp_a__b"], "a resumed conversation still has them");
        s.clear_loaded_tools().unwrap();
        assert!(Session::open(dir.path(), &s.id).unwrap().loaded.is_empty());
        let text = std::fs::read_to_string(&s.file).unwrap();
        assert_eq!(text.matches("\"t\":\"tools\"").count(), 2, "{text}");
    }

    #[test]
    fn a_session_reads_back_with_replacements() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::create(dir.path(), Path::new("/w"), "demo|m", false).unwrap();
        s.push(Message::user("hello")).unwrap();
        s.push(Message::Assistant { content: "hi".into(), reasoning: None, tool_calls: vec![] }).unwrap();
        s.replace(vec![Message::user("summary")]).unwrap();
        s.push(Message::user("again")).unwrap();
        s.set_title("Title").unwrap();
        let back = Session::open(dir.path(), &s.id).unwrap();
        assert_eq!(back.history, vec![Message::user("summary"), Message::user("again")]);
        assert_eq!(back.title, "Title");
        assert_eq!(Session::latest(dir.path(), Path::new("/w")), Some(s.id.clone()));
        assert_eq!(list(dir.path())[0].title, "Title");
        assert_eq!(search(dir.path(), "AGAIN").len(), 1);
        assert!(search(dir.path(), "again nothing").is_empty());
    }

    #[test]
    fn what_another_program_appends_is_read_before_the_next_turn() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::create(dir.path(), Path::new("/w"), "m", false).unwrap();
        s.push(Message::user("hello")).unwrap();
        assert!(!s.reload_if_changed().unwrap(), "our own lines are not a change");
        // the app's lines: messages in the same format, and records of its own that are skipped
        let mut f = OpenOptions::new().append(true).open(&s.file).unwrap();
        writeln!(f, r#"{{"t":"msg","m":{{"role":"assistant","content":"","tool_calls":[{{"id":"gui-1","name":"run_command","arguments":"{{\"command\":\"ls\"}}"}}]}}}}"#).unwrap();
        writeln!(f, r#"{{"t":"msg","m":{{"role":"tool","tool_call_id":"gui-1","name":"run_command","content":"a.txt"}}}}"#).unwrap();
        writeln!(f, r#"{{"t":"gui","from":0,"hist":3,"messages":[{{"id":0,"role":"user","text":"hello"}}]}}"#).unwrap();
        writeln!(f, r#"{{"t":"gui_meta","provider":null,"model":null,"ref":null}}"#).unwrap();
        writeln!(f, r#"{{"t":"title","title":"From the app"}}"#).unwrap();
        drop(f);
        assert!(s.reload_if_changed().unwrap());
        assert_eq!(s.history.len(), 3);
        assert!(matches!(&s.history[1], Message::Assistant { tool_calls, .. } if tool_calls[0].arguments == r#"{"command":"ls"}"#));
        assert_eq!(s.title, "From the app");
        assert!(!s.reload_if_changed().unwrap());
        s.push(Message::user("next")).unwrap();
        assert!(!s.reload_if_changed().unwrap());
        assert_eq!(Session::open(dir.path(), &s.id).unwrap().history.len(), 4);
        assert_eq!(list(dir.path())[0].messages, 4);
    }

    #[test]
    fn reply_records_round_trip_and_leave_the_conversation_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::create(dir.path(), Path::new("/w"), "p|m", false).unwrap();
        s.next_turn().unwrap();
        s.push(Message::user("hi")).unwrap();
        let mut reply = ReplyRecord {
            turn: 1,
            started: "2026-12-17T21:00:00+09:00".into(),
            ended: "2026-12-17T21:00:05+09:00".into(),
            status: "completed".into(),
            provider: "p".into(),
            model: "m".into(),
            agent: "general".into(),
            agent_name: "General Chat".into(),
            thinking_secs: 1.5,
            usage: ReplyUsage { requests: 1, input_tokens: 10, output_tokens: 3, cached_tokens: Some(4), ms: 5000, ..Default::default() },
            ..Default::default()
        };
        // not said, null and a model: three different records
        let said = |r: &ReplyRecord| serde_json::to_value(Record::Reply(Box::new(r.clone()))).unwrap();
        assert!(said(&reply).get("ref").is_none());
        reply.model_ref = Some(None);
        assert!(said(&reply)["ref"].is_null() && said(&reply).as_object().unwrap().contains_key("ref"));
        for r in [None, Some(None), Some(Some("p|m".to_string()))] {
            reply.model_ref = r;
            let line = serde_json::to_string(&Record::Reply(Box::new(reply.clone()))).unwrap();
            assert_eq!(serde_json::from_str::<Record>(&line).unwrap(), Record::Reply(Box::new(reply.clone())), "{line}");
        }
        assert_eq!(said(&reply)["t"], "reply");
        assert_eq!(said(&reply)["usage"]["cached_tokens"], 4);
        s.record_reply(&reply).unwrap();
        let back = Session::open(dir.path(), &s.id).unwrap();
        assert_eq!(back.history, vec![Message::user("hi")]);
        assert_eq!(back.turn, 1);
        assert_eq!(list(dir.path())[0].messages, 1);
    }

    #[test]
    fn a_reply_that_did_not_finish_is_noticed_when_the_session_opens_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::create(dir.path(), dir.path(), "p|m", false).unwrap();
        assert_eq!(s.cut_off_note(), None);
        s.push(Message::user("write a story")).unwrap();
        let reply = |status: &str| ReplyRecord { turn: 1, status: status.into(), ..Default::default() };
        s.record_reply(&reply("interrupted")).unwrap();
        let back = Session::open(dir.path(), &s.id).unwrap();
        assert_eq!(back.last_status.as_deref(), Some("interrupted"));
        assert!(back.cut_off_note().unwrap().contains("/retry writes it"), "stopped before a word: only retry");
        s.push(Message::Assistant { content: "Once upon".into(), reasoning: None, tool_calls: vec![] }).unwrap();
        s.record_reply(&reply("interrupted")).unwrap();
        let note = Session::open(dir.path(), &s.id).unwrap().cut_off_note().unwrap();
        assert!(note.contains("/continue") && note.contains("/retry"), "{note}");
        s.record_reply(&reply("failed")).unwrap();
        assert!(Session::open(dir.path(), &s.id).unwrap().cut_off_note().unwrap().contains("failed"));
        s.record_reply(&reply("completed")).unwrap();
        assert_eq!(Session::open(dir.path(), &s.id).unwrap().cut_off_note(), None);
    }

    #[test]
    fn undo_puts_back_changed_and_removes_new_files() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("w");
        fs::create_dir_all(&work).unwrap();
        let old = work.join("old.txt");
        let new = work.join("sub/new.txt");
        fs::write(&old, "before").unwrap();
        let mut s = Session::create(&dir.path().join("s"), &work, "m", false).unwrap();
        s.next_turn().unwrap();
        s.checkpoint(&old).unwrap();
        s.checkpoint(&new).unwrap();
        fs::write(&old, "after").unwrap();
        s.checkpoint(&old).unwrap(); // a second change in the same turn keeps the first copy
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::write(&new, "x").unwrap();
        let (turn, paths) = s.undo().unwrap().unwrap();
        assert_eq!(turn, 1);
        assert_eq!(paths.len(), 2);
        assert_eq!(fs::read_to_string(&old).unwrap(), "before");
        assert!(!new.exists());
        assert!(s.undo().unwrap().is_none());
    }

    #[test]
    fn dangling_calls_are_dropped() {
        let call = |id: &str| ToolCall { id: id.into(), name: "x".into(), arguments: "{}".into(), extra: None };
        let h = vec![
            Message::user("a"),
            Message::Assistant { content: String::new(), reasoning: None, tool_calls: vec![call("1")] },
            Message::Tool { tool_call_id: "1".into(), name: "x".into(), content: "r".into() },
            Message::Assistant { content: String::new(), reasoning: None, tool_calls: vec![call("2"), call("3")] },
            Message::Tool { tool_call_id: "2".into(), name: "x".into(), content: "r".into() },
        ];
        assert_eq!(without_dangling_calls(h).len(), 3);
    }

    #[test]
    fn session_ids_follow_the_rule() {
        assert!(valid_id(&new_id()));
        assert!(valid_id("a"));
        assert!(valid_id("0.b_c-d"));
        assert!(valid_id(&"a".repeat(64)));
        assert!(!valid_id(&"a".repeat(65)));
        for bad in ["", "-a", ".a", "_a", "A", "a/b", "a b", "..", "a\\b", "é"] {
            assert!(!valid_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn titles_are_the_first_line() {
        assert_eq!(title_from("\n  fix it\nmore", 10), "fix it");
        assert_eq!(title_from("abcdefghijk", 3), "abc…");
    }
}
