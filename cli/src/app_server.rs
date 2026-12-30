//! `ainum app-server`: how the app reaches the command line's settings, keys and conversations.
//!
//! The app starts one `ainum app-server` and keeps it running; the two talk JSON-RPC 2.0 over the
//! server's standard input and output, one message per line. The server ends when its input closes
//! (the app ended). `ainum web` carries the same messages over a WebSocket (a [`Connection`] each,
//! sharing one turn [`Registry`]).
//!
//! Methods:
//!
//! * `initialize` → `{protocolVersion, version, settingsPath, dataDir, secretsBackend}`
//! * `settings/read` → `{path, text, revision}` (`text` and `revision` are null when there is no file)
//! * `settings/write` `{text, baseRevision}` → `{revision}`. The text must be TOML. The file is changed
//!   to read as it, keeping the comments and layout of the parts whose values did not change (the
//!   revision is the file's as written). When the file is no
//!   longer the one `baseRevision` names (null: no file), nothing is written and the error
//!   [`CONFLICT`] carries the file as it is now in `data` (`{text, revision}`).
//! * `secrets/backend` → `{backend}` (`keyring` or `file`)
//! * `secrets/list` → `{ids}`: the ids with a stored value (never a value)
//! * `secrets/get` `{ids}` → `{values}`: the stored values of those ids that have one (not in `ainum web`)
//! * `secrets/set` `{id, value, hosts?}` → `{}`
//! * `secrets/remove` `{id}` → `{removed}`
//!
//! The conversations, one JSONL file per session in the sessions folder (see [crate::session_files]).
//! A session id follows the command line's rule ([crate::session::valid_id]); any other id is invalid
//! params. A file's `revision` is `"<mtime in ms since the Unix epoch>:<size>"` and its `modified` the
//! mtime in ms; both are null when there is no file.
//!
//! * `sessions/list` → `{dir, sessions: [{id, revision, modified}]}`: the session files directly in
//!   the folder (not the trash, not sub-folders), in no particular order
//! * `sessions/read` `{id}` → `{text, revision, modified}`: the whole file (all null when there is
//!   none). A file that is not UTF-8 gets [INVALID_SESSION].
//! * `sessions/append` `{id, text, baseRevision}` → `{revision, modified}`. Every non-empty line of
//!   the text (at most 32 MiB) must be a JSON object, or nothing is written and the error is
//!   [INVALID_SESSION]. The lines are added at the end of the file, after a line end when the file
//!   lacks one. When the file is no longer at `baseRevision` (null: there must be no file; it is then
//!   made), nothing is written and the error [CONFLICT] carries `{revision, modified}` of the file as
//!   it is now.
//! * `sessions/rename` `{id, title}` → `{revision, modified}`: adds a title record when the file is
//!   there, whatever its revision; nothing is written (and both are null) when it is not.
//! * `sessions/delete` `{id}` → `{deleted}`: moves the file and the session's folder (its file backups)
//!   into `.trash` in the sessions folder, with the time in ms as a prefix when a name is taken there.
//!   `deleted` says whether the file was there.
//!
//! Notifications from the server: `settings/changed` `{revision}` when the settings file changed
//! (by anyone but this server), `secrets/changed` when the list of secrets changed,
//! `sessions/changed` `{changed: [{id, revision, modified}], gone: [id]}` when session files were
//! added, changed or removed since this server last saw them (what it listed, read or wrote itself is
//! not announced).
//!
//! Turns (protocol 3; see [crate::turns]). The server reads the next message while a turn runs, so
//! replies may come out of order; the methods above are still answered in the order they came.
//!
//! * `turn/start` `{sessionId, input, images?, model?, agent?, mode?, permissionMode?, cwd?, addDirs?}` → `{turnId}`; the
//!   turn follows as notifications. `images` are `data:` URLs, `model` is `provider/model` (or
//!   `provider|model`), `agent` an agent id or `auto`, `mode` `send` (the default), `regenerate` (the
//!   last reply dropped and written again) or `continue` (the last reply continued); `input` is not
//!   used by the last two. `permissionMode` (`ask`, `auto-edit`, `plan` or `yolo`) is what the tools
//!   may do without asking in this turn, as `--mode` says (left out: the settings' `mode`).
//!   `addDirs` are folders besides `cwd` the tools may use without asking in this turn (as `--add-dir`). A session without a file gets one, as the command line starts a session.
//!   [BUSY] when a turn already runs in the session; invalid params for a model whose provider does
//!   not exist.
//! * `turn/interrupt` `{sessionId}` → `{interrupted}`; the turn ends with status `interrupted`
//! * `turn/steer` `{sessionId, text}` → `{queued}`: the model reads the text at the next break
//!   between two tool rounds (or before the reply would end)
//! * `turns/active` → `{turns: [{sessionId, turnId, kind?}]}` (`kind` is `compact` for a compaction,
//!   `undo` while files are put back)
//! * `session/compact` `{sessionId}` → `{}` once the earlier conversation is summarized ([BUSY] while
//!   a turn runs; -32603 when it fails)
//! * `session/undo` `{sessionId}` → `{undone, turn, files}`: the files of the last turn that changed
//!   any are put back as they were before it, and the model is told (as `/undo`); `undone` is false
//!   (and `turn` null) when no turn changed a file. [BUSY] while a turn runs.
//! * `session/context` `{sessionId?, input?, model?, cwd?}` → `{model, instructions, tools, conversation,
//!   input, total, context, line}`: the tokens the next request would take, as `/context` counts them
//!   (`context` is the model's window, 0 when unknown; `error` in place of the counts when the model
//!   cannot be resolved). Nothing is written for a session without a file. [BUSY] while a turn runs.
//! * `session/approvals` `{sessionId}` → `{tools}`: the tools the user said not to ask about again in
//!   the session (`acceptForSession`), sorted; none for a session that is not loaded. [BUSY] while a turn runs.
//! * `session/revoke` `{sessionId, tools?}` → `{revoked}`: those tools (all, when left out or empty) ask again.
//! * `commands/list` `{cwd?}` → `{commands: [{name, description, kind}]}`: `/init` and `/memory` (`builtin`)
//!   and the custom commands of the project and the user (`custom`)
//! * `commands/expand` `{name, args?, cwd?}` → `{input}`: the message `/name args` sends
//! * `memory/add` `{text, cwd?}` → `{path}`: `- text` added to AGENTS.md at the project root (as `/memory`)
//! * `files/list` `{cwd?, query?, limit?}` → `{files, truncated}`: the files a message can name as `@path`
//! * `folder/info` `{cwd?, sessionId?}` → `{cwd, root, trusted, projectSettings}`: a folder (or the one a
//!   session works in) and its project
//! * `folder/trust` `{cwd, trusted}` → `{root, trusted}`: trusts the folder's project, or stops (as `ainum trust`)
//! * `doctor` `{ping?, cwd?}` → `{checks: [{level, text}]}`: what `ainum doctor` (with `--ping`) checks, one
//!   entry a line; `level` is `ok`, `warn`, `error` or `info`.
//!
//! A turn's notifications carry `sessionId` and `turnId`: `turn/started` `{model, agent}`, `turn/text`
//! `{delta}`, `turn/reasoning` `{delta}`, `turn/reasoningEnd` `{secs}`, `turn/toolStart` `{name, summary}`,
//! `turn/toolOutput` `{name, line}`, `turn/toolDiff` `{name, diff}`, `turn/toolEnd` `{name, ok, summary}`,
//! `turn/notice` `{level, message}`, `turn/status` `{message}`, `turn/plan` `{items}`, `turn/shown`
//! `{markdown}`, `turn/page` `{title, path, url?}`, and last `turn/completed` `{status, error?, meter}`.
//! `session/title` `{sessionId, title}` tells that a turn saved the session's title. A turn's own
//! writes to its session file are not announced in `sessions/changed` to the connection that started it.
//!
//! The server asks the client with requests of its own, whose ids are texts starting with `s`:
//! `turn/approve` `{sessionId, turnId, tool, title, detail, reason, canRemember, kind, outside, secret, canSave}`
//! → `{decision: accept | acceptForSession | acceptAlways | decline, reason?}` (`acceptAlways`, where `canSave`,
//! saves an allow rule or a trusted MCP tool so the call never asks again), and `turn/ask` `{sessionId, turnId,
//! question, options, multiSelect, allowFreeInput}` → `{answer}` (several choices joined with `, `). An error or a malformed answer counts as a no. When the turn is
//! interrupted first, the request is dropped and `serverRequest/resolved` `{id}` says so. A turn belongs
//! to the connection that started it; when that connection closes, its turns are interrupted.
//!
//! A value of a secret only ever travels in a reply to `secrets/get` and in `secrets/set`; it is
//! never written to the server's error output.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::rpc_ui::Peer;
use crate::secrets::SecretStore;
use crate::session_files::{self, Stamp};
use crate::settings::Paths;
use crate::turns::{self, Registry};

/// The version of these messages. The app and its command line ship together, so it changes only
/// when a message changes meaning.
pub const PROTOCOL_VERSION: u64 = 3;

/// The settings or session file changed since the revision the request named.
pub const CONFLICT: i64 = -32001;
/// The settings text is not TOML.
pub const INVALID_SETTINGS: i64 = -32002;
/// A secret id or value that cannot be stored.
pub const INVALID_SECRET: i64 = -32003;
/// Reading or writing failed.
pub const IO_ERROR: i64 = -32004;
/// A session text that is not JSONL of objects (or a session file that is not UTF-8).
pub const INVALID_SESSION: i64 = -32005;
/// A turn already runs in that session.
pub const BUSY: i64 = -32006;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
pub(crate) const INVALID_PARAMS: i64 = -32602;

/// The largest settings file accepted, as `ainum web` accepts.
const MAX_SETTINGS: usize = 1024 * 1024;

/// How often the files are looked at for changes made by others.
pub const WATCH_EVERY: Duration = Duration::from_millis(800);

pub(crate) struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    pub(crate) fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError { code, message: message.into(), data: None }
    }
}

/// What a file holds, as a short text that changes whenever its bytes change.
pub fn revision_of(bytes: &[u8]) -> String {
    // FNV-1a: the same everywhere and every run, which is all a revision needs
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:016x}-{}", hash, bytes.len())
}

pub(crate) fn file_revision(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| revision_of(&b))
}

/// Answers the requests of protocols 1 and 2 and watches the files; one per connection (what it last
/// saw is what that connection's notifications are measured against).
pub struct Handler {
    paths: Paths,
    /// Whether `secrets/get` may answer. `ainum web` says no: the page never sees a key, the server
    /// adds it to the requests it passes on.
    reveal_secrets: bool,
    /// The revisions this server last saw or wrote, so a change of its own is not announced.
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    settings: Option<String>,
    secrets: Option<String>,
    /// session id → revision, for the session files that were there
    sessions: HashMap<String, String>,
    /// sessions with a turn this connection started: how many run (their writes are not announced)
    held: HashMap<String, usize>,
}

impl Handler {
    pub fn new(paths: Paths) -> Handler {
        Handler::with(paths, true)
    }

    /// A handler whose `secrets/get` is refused when [reveal_secrets] is false.
    pub fn with(paths: Paths, reveal_secrets: bool) -> Handler {
        let seen = Seen {
            settings: file_revision(&paths.settings_file()),
            secrets: file_revision(&paths.secrets_file()),
            sessions: session_revisions(&paths.sessions_dir()).unwrap_or_default(),
            held: HashMap::new(),
        };
        Handler { paths, reveal_secrets, seen: Mutex::new(seen) }
    }

    /// The answer to one message (a request object or a batch), or `None` for a notification.
    pub fn handle_text(&self, text: &str) -> Option<String> {
        let message: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(_) => return Some(error_reply(Value::Null, RpcError::new(PARSE_ERROR, "not JSON")).to_string()),
        };
        match message {
            Value::Array(items) if !items.is_empty() => {
                let replies: Vec<Value> = items.iter().filter_map(|m| self.handle(m)).collect();
                if replies.is_empty() { None } else { Some(Value::Array(replies).to_string()) }
            }
            other => self.handle(&other).map(|v| v.to_string()),
        }
    }

    /// The answer to one request object, or `None` for a notification.
    pub fn handle(&self, message: &Value) -> Option<Value> {
        let Some(obj) = message.as_object() else {
            return Some(error_reply(Value::Null, RpcError::new(INVALID_REQUEST, "not a request")));
        };
        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return Some(error_reply(id.unwrap_or(Value::Null), RpcError::new(INVALID_REQUEST, "no method")));
        };
        let params = obj.get("params").cloned().unwrap_or(Value::Null);
        let result = self.call(method, &params);
        let id = id?;
        Some(match result {
            Ok(value) => json!({"jsonrpc": "2.0", "id": id, "result": value}),
            Err(e) => error_reply(id, e),
        })
    }

    fn call(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "version": env!("CARGO_PKG_VERSION"),
                "settingsPath": self.paths.settings_file().display().to_string(),
                "dataDir": self.paths.data_dir.display().to_string(),
                "secretsBackend": crate::secrets::backend().as_str(),
            })),
            "settings/read" => self.settings_read(),
            "settings/write" => self.settings_write(params),
            "secrets/backend" => Ok(json!({"backend": crate::secrets::checked_backend().as_str()})),
            "secrets/list" => {
                let store = SecretStore::load(self.paths.secrets_file());
                let ids: Vec<&String> = store.items.keys().filter(|id| store.stored_value(id).is_some()).collect();
                Ok(json!({"ids": ids}))
            }
            "secrets/get" if !self.reveal_secrets => Err(RpcError::new(METHOD_NOT_FOUND, "keys are not given out here")),
            "secrets/get" => {
                let ids = string_list(params.get("ids")).ok_or_else(|| RpcError::new(INVALID_PARAMS, "ids must be a list of texts"))?;
                let store = SecretStore::load(self.paths.secrets_file());
                let mut values = serde_json::Map::new();
                for id in ids {
                    if crate::secrets::valid_id(&id)
                        && let Some(v) = store.stored_value(&id)
                    {
                        values.insert(id, Value::String(v));
                    }
                }
                Ok(json!({"values": values}))
            }
            "secrets/set" => self.secrets_set(params),
            "secrets/remove" => {
                let id = secret_id(params)?;
                let mut store = SecretStore::load(self.paths.secrets_file());
                let removed = store.remove(&id).map_err(|e| RpcError::new(IO_ERROR, format!("{e:#}")))?;
                self.note_secrets();
                Ok(json!({"removed": removed}))
            }
            "sessions/list" => self.sessions_list(),
            "sessions/read" => self.sessions_read(params),
            "sessions/append" => self.sessions_append(params),
            "sessions/rename" => self.sessions_rename(params),
            "sessions/delete" => self.sessions_delete(params),
            "commands/list" => commands_list(&self.paths, params),
            "commands/expand" => commands_expand(&self.paths, params),
            "memory/add" => memory_add(params),
            "files/list" => files_list(params),
            "folder/info" => self.folder_info(params),
            "folder/trust" => self.folder_trust(params),
            _ => Err(RpcError::new(METHOD_NOT_FOUND, format!("no method {method}"))),
        }
    }

    fn sessions_list(&self) -> Result<Value, RpcError> {
        let dir = self.paths.sessions_dir();
        let found = session_files::scan(&dir).map_err(session_error)?;
        let mut ids: Vec<&String> = found.keys().collect();
        ids.sort();
        let sessions: Vec<Value> =
            ids.iter().map(|id| json!({"id": id, "revision": found[*id].revision(), "modified": found[*id].modified})).collect();
        self.seen().sessions = found.iter().map(|(id, s)| (id.clone(), s.revision())).collect();
        Ok(json!({"dir": dir.display().to_string(), "sessions": sessions}))
    }

    fn sessions_read(&self, params: &Value) -> Result<Value, RpcError> {
        let id = session_id(params)?;
        let read = session_files::read(&self.paths.sessions_dir(), &id).map_err(session_error)?;
        let (text, stamp) = match read {
            Some((text, stamp)) => (Value::String(text), Some(stamp)),
            None => (Value::Null, None),
        };
        self.note_session(&id, stamp.as_ref());
        let mut reply = stamp_json(stamp.as_ref());
        reply["text"] = text;
        Ok(reply)
    }

    fn sessions_append(&self, params: &Value) -> Result<Value, RpcError> {
        let id = session_id(params)?;
        let text = params.get("text").and_then(Value::as_str).ok_or_else(|| RpcError::new(INVALID_PARAMS, "text must be a text"))?;
        let base = match params.get("baseRevision") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => return Err(RpcError::new(INVALID_PARAMS, "baseRevision must be a text or null")),
        };
        let stamp = session_files::append(&self.paths.sessions_dir(), &id, text, base).map_err(session_error)?;
        self.note_session(&id, Some(&stamp));
        Ok(stamp_json(Some(&stamp)))
    }

    fn sessions_rename(&self, params: &Value) -> Result<Value, RpcError> {
        let id = session_id(params)?;
        let title = params.get("title").and_then(Value::as_str).ok_or_else(|| RpcError::new(INVALID_PARAMS, "title must be a text"))?;
        let stamp = session_files::rename(&self.paths.sessions_dir(), &id, title).map_err(session_error)?;
        self.note_session(&id, stamp.as_ref());
        Ok(stamp_json(stamp.as_ref()))
    }

    fn sessions_delete(&self, params: &Value) -> Result<Value, RpcError> {
        let id = session_id(params)?;
        let deleted = session_files::delete(&self.paths.sessions_dir(), &id).map_err(session_error)?;
        self.seen().sessions.remove(&id);
        Ok(json!({"deleted": deleted}))
    }

    /// `folder/info` `{cwd?, sessionId?}` → `{cwd, root, trusted, projectSettings}`: the folder (the one named, or
    /// the one the session's file says it works in; `cwd` null when that is not a folder), its project root,
    /// whether the root is trusted (`ainum trust`), and whether the project has its own `.ainum/settings.toml`.
    fn folder_info(&self, params: &Value) -> Result<Value, RpcError> {
        let named = match params.get("cwd") {
            None | Some(Value::Null) => None,
            Some(_) => Some(folder_param(params)?),
        };
        let folder = match named {
            Some(f) => Some(f),
            None => match params.get("sessionId") {
                None | Some(Value::Null) => None,
                Some(Value::String(id)) if crate::session::valid_id(id) => {
                    crate::session::Session::meta_cwd(&self.paths.sessions_dir(), id)
                        .and_then(|d| std::path::PathBuf::from(d).canonicalize().ok())
                        .filter(|p| p.is_dir())
                }
                Some(_) => return Err(RpcError::new(INVALID_PARAMS, "sessionId must be a session id")),
            },
        };
        let Some(folder) = folder else {
            return Ok(json!({"cwd": null, "root": null, "trusted": false, "projectSettings": false}));
        };
        let root = crate::settings::project_root(&folder);
        Ok(json!({
            "cwd": folder.display().to_string(),
            "root": root.display().to_string(),
            "trusted": crate::settings::is_trusted(&self.paths, &root),
            "projectSettings": crate::settings::project_settings_file(&root).is_file(),
        }))
    }

    /// `folder/trust` `{cwd, trusted}` → `{root, trusted}`: trusts the project of the folder (or stops), as
    /// `ainum trust [--off]` does; a trusted project's `.ainum/settings.toml` is read whole.
    fn folder_trust(&self, params: &Value) -> Result<Value, RpcError> {
        if !matches!(params.get("cwd"), Some(Value::String(_))) {
            return Err(RpcError::new(INVALID_PARAMS, "cwd must be a folder"));
        }
        let on = params.get("trusted").and_then(Value::as_bool).unwrap_or(true);
        let root = crate::settings::project_root(&folder_param(params)?);
        crate::settings::trust(&self.paths, &root, on).map_err(|e| RpcError::new(IO_ERROR, format!("{e:#}")))?;
        Ok(json!({"root": root.display().to_string(), "trusted": on}))
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A turn this connection started runs in session [id]: its changes are not announced until
    /// [release_session].
    pub fn hold_session(&self, id: &str) {
        *self.seen().held.entry(id.to_string()).or_default() += 1;
    }

    /// The turn in session [id] ended: the file as it is now counts as seen.
    pub fn release_session(&self, id: &str) {
        let stamp = session_files::stamp(&session_files::file_of(&self.paths.sessions_dir(), id)).ok().flatten();
        let mut seen = self.seen();
        if let Some(n) = seen.held.get_mut(id) {
            *n -= 1;
            if *n == 0 {
                seen.held.remove(id);
            }
        }
        match stamp {
            Some(s) => seen.sessions.insert(id.to_string(), s.revision()),
            None => seen.sessions.remove(id),
        };
    }

    /// Remembers session [id] as this server now knows it (none: no file), so it is not announced.
    fn note_session(&self, id: &str, stamp: Option<&Stamp>) {
        let mut seen = self.seen();
        match stamp {
            Some(s) => seen.sessions.insert(id.to_string(), s.revision()),
            None => seen.sessions.remove(id),
        };
    }

    fn settings_read(&self) -> Result<Value, RpcError> {
        let path = self.paths.settings_file();
        let (text, revision) = match std::fs::read(&path) {
            Ok(bytes) => {
                let revision = revision_of(&bytes);
                let text = String::from_utf8(bytes).map_err(|_| RpcError::new(INVALID_SETTINGS, "the settings file is not UTF-8"))?;
                (Value::String(text), Value::String(revision))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Value::Null, Value::Null),
            Err(e) => return Err(RpcError::new(IO_ERROR, format!("{}: {e}", path.display()))),
        };
        if let Value::String(r) = &revision {
            self.seen.lock().unwrap_or_else(|p| p.into_inner()).settings = Some(r.clone());
        }
        Ok(json!({"path": path.display().to_string(), "text": text, "revision": revision}))
    }

    fn settings_write(&self, params: &Value) -> Result<Value, RpcError> {
        let text = params.get("text").and_then(Value::as_str).ok_or_else(|| RpcError::new(INVALID_PARAMS, "text must be a text"))?;
        if text.len() > MAX_SETTINGS {
            return Err(RpcError::new(INVALID_SETTINGS, "the settings are too large"));
        }
        if let Err(e) = text.parse::<toml::Table>() {
            return Err(RpcError::new(INVALID_SETTINGS, format!("not TOML: {e}")));
        }
        let base = match params.get("baseRevision") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return Err(RpcError::new(INVALID_PARAMS, "baseRevision must be a text or null")),
        };
        let path = self.paths.settings_file();
        let now = file_revision(&path);
        if now != base {
            let current = std::fs::read_to_string(&path).ok();
            return Err(RpcError {
                code: CONFLICT,
                message: "the settings file changed".into(),
                data: Some(json!({"text": current, "revision": now})),
            });
        }
        // the file keeps its comments and layout where the values did not change
        let current = std::fs::read_to_string(&path).ok();
        let text =
            crate::settings_text::rewrite_text(current.as_deref(), text).map_err(|e| RpcError::new(INVALID_SETTINGS, format!("{e:#}")))?;
        write_atomic(&path, text.as_bytes()).map_err(|e| RpcError::new(IO_ERROR, format!("{}: {e}", path.display())))?;
        let revision = revision_of(text.as_bytes());
        self.seen.lock().unwrap_or_else(|p| p.into_inner()).settings = Some(revision.clone());
        Ok(json!({"revision": revision}))
    }

    fn secrets_set(&self, params: &Value) -> Result<Value, RpcError> {
        let id = secret_id(params)?;
        let value = params.get("value").and_then(Value::as_str).map(str::trim).unwrap_or_default();
        if value.is_empty() {
            return Err(RpcError::new(INVALID_SECRET, "the value is empty"));
        }
        let hosts = match params.get("hosts") {
            None | Some(Value::Null) => Vec::new(),
            other => string_list(other).ok_or_else(|| RpcError::new(INVALID_PARAMS, "hosts must be a list of texts"))?,
        };
        let mut store = SecretStore::load(self.paths.secrets_file());
        store.put(&id, value.to_string(), &hosts);
        store.save().map_err(|e| RpcError::new(IO_ERROR, format!("{e:#}")))?;
        self.note_secrets();
        Ok(json!({}))
    }

    fn note_secrets(&self) {
        self.seen.lock().unwrap_or_else(|p| p.into_inner()).secrets = file_revision(&self.paths.secrets_file());
    }

    /// The notifications for what changed since this server last looked (changes it made itself are
    /// not announced).
    pub fn changes(&self) -> Vec<Value> {
        let settings = file_revision(&self.paths.settings_file());
        let secrets = file_revision(&self.paths.secrets_file());
        // only the files' metadata; a folder that cannot be listed now is looked at again next time
        let sessions = session_files::scan(&self.paths.sessions_dir()).ok();
        let mut seen = self.seen();
        let mut out = Vec::new();
        if settings != seen.settings {
            seen.settings = settings.clone();
            out.push(json!({"jsonrpc": "2.0", "method": "settings/changed", "params": {"revision": settings}}));
        }
        if secrets != seen.secrets {
            seen.secrets = secrets;
            out.push(json!({"jsonrpc": "2.0", "method": "secrets/changed", "params": {}}));
        }
        if let Some(now) = sessions {
            let held = |id: &String| seen.held.contains_key(id);
            let mut changed: Vec<(&String, &Stamp)> =
                now.iter().filter(|(id, s)| !held(id) && seen.sessions.get(*id).is_none_or(|r| *r != s.revision())).collect();
            changed.sort_by(|a, b| a.0.cmp(b.0));
            let mut gone: Vec<&String> = seen.sessions.keys().filter(|id| !held(id) && !now.contains_key(*id)).collect();
            gone.sort();
            if !changed.is_empty() || !gone.is_empty() {
                let changed: Vec<Value> =
                    changed.iter().map(|(id, s)| json!({"id": id, "revision": s.revision(), "modified": s.modified})).collect();
                out.push(json!({"jsonrpc": "2.0", "method": "sessions/changed", "params": {"changed": changed, "gone": gone}}));
                // a held session keeps what was seen of it; [release_session] updates it
                let kept: HashMap<String, String> =
                    seen.sessions.iter().filter(|(id, _)| seen.held.contains_key(*id)).map(|(k, v)| (k.clone(), v.clone())).collect();
                let mut next: HashMap<String, String> =
                    now.iter().filter(|(id, _)| !seen.held.contains_key(*id)).map(|(id, s)| (id.clone(), s.revision())).collect();
                next.extend(kept);
                seen.sessions = next;
            }
        }
        out
    }
}

fn error_reply(id: Value, e: RpcError) -> Value {
    let mut error = json!({"code": e.code, "message": e.message});
    if let Some(data) = e.data {
        error["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

fn string_list(v: Option<&Value>) -> Option<Vec<String>> {
    v?.as_array()?.iter().map(|x| x.as_str().map(str::to_string)).collect()
}

/// The session `id` of [params], which must follow the session id rule.
fn session_id(params: &Value) -> Result<String, RpcError> {
    match params.get("id").and_then(Value::as_str) {
        Some(id) if crate::session::valid_id(id) => Ok(id.to_string()),
        _ => Err(RpcError::new(INVALID_PARAMS, "id must be a session id (lowercase letters, digits and - _ .)")),
    }
}

fn session_revisions(dir: &Path) -> Option<HashMap<String, String>> {
    let found = session_files::scan(dir).ok()?;
    Some(found.into_iter().map(|(id, s)| (id, s.revision())).collect())
}

/// `{revision, modified}` of a session file (both null when there is none).
fn stamp_json(stamp: Option<&Stamp>) -> Value {
    match stamp {
        Some(s) => json!({"revision": s.revision(), "modified": s.modified}),
        None => json!({"revision": null, "modified": null}),
    }
}

fn session_error(e: session_files::Error) -> RpcError {
    match e {
        session_files::Error::Conflict(now) => {
            RpcError { code: CONFLICT, message: "the session file changed".into(), data: Some(stamp_json(now.as_ref())) }
        }
        session_files::Error::Invalid(message) => RpcError::new(INVALID_SESSION, message),
        session_files::Error::Io(message) => RpcError::new(IO_ERROR, message),
    }
}

fn secret_id(params: &Value) -> Result<String, RpcError> {
    let id = params.get("id").and_then(Value::as_str).unwrap_or_default().to_lowercase();
    if !crate::secrets::valid_id(&id) {
        return Err(RpcError::new(INVALID_SECRET, "use lowercase letters, digits and - _ . for the id"));
    }
    Ok(id)
}

/// Replaces [path] with [bytes] in one step (a temporary file in the same folder, then a rename),
/// so a reader never sees half a file. The folder is made when missing.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// What `/init` asks the model, the same words the terminal sends.
pub const INIT_PROMPT: &str = "Look through this repository (its layout, build files, how it is built and tested, its conventions) and write AGENTS.md at the project root for coding agents: the commands to build, test and lint, the layout, the rules that are easy to break, and the style to follow. Keep it short and concrete. If AGENTS.md exists, improve it instead of replacing what the user wrote.";

/// The built-in commands the app can ask of the server: (name, description).
const BUILT_IN_COMMANDS: &[(&str, &str)] =
    &[("init", "Have AGENTS.md written for this repository"), ("memory", "Add a line to AGENTS.md (/memory <text>)")];

/// The folder of the `cwd` param (a folder that is there), or this process's.
fn folder_param(params: &Value) -> Result<std::path::PathBuf, RpcError> {
    match params.get("cwd") {
        None | Some(Value::Null) => std::env::current_dir().map_err(|e| RpcError::new(IO_ERROR, format!("no working folder: {e}"))),
        Some(Value::String(d)) => std::path::PathBuf::from(d)
            .canonicalize()
            .ok()
            .filter(|p| p.is_dir())
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, format!("{d} is not a folder"))),
        Some(_) => Err(RpcError::new(INVALID_PARAMS, "cwd must be a text")),
    }
}

/// `commands/list` `{cwd?}` → `{commands: [{name, description, kind}]}`: the built-in commands the server runs
/// (`kind` `builtin`) and the custom commands of the project and the user (`custom`, `.ainum/commands/*.md`).
fn commands_list(paths: &Paths, params: &Value) -> Result<Value, RpcError> {
    let root = crate::settings::project_root(&folder_param(params)?);
    let mut out: Vec<Value> = BUILT_IN_COMMANDS.iter().map(|(n, d)| json!({"name": n, "description": d, "kind": "builtin"})).collect();
    for (name, _, description) in crate::app::custom_commands(paths, &root) {
        if !BUILT_IN_COMMANDS.iter().any(|(n, _)| *n == name) {
            out.push(json!({"name": name, "description": description, "kind": "custom"}));
        }
    }
    Ok(json!({"commands": out}))
}

/// `commands/expand` `{name, args?, cwd?}` → `{input}`: the message `/name args` sends (`init`, or a custom
/// command with `$ARGUMENTS` filled in). Invalid params for a command that is not there.
fn commands_expand(paths: &Paths, params: &Value) -> Result<Value, RpcError> {
    let name = params.get("name").and_then(Value::as_str).map(|n| n.trim_start_matches('/')).unwrap_or_default();
    let args = params.get("args").and_then(Value::as_str).unwrap_or_default();
    if name == "init" {
        return Ok(json!({"input": INIT_PROMPT}));
    }
    let root = crate::settings::project_root(&folder_param(params)?);
    let Some((_, path, _)) = crate::app::custom_commands(paths, &root).into_iter().find(|(n, _, _)| n == name) else {
        return Err(RpcError::new(INVALID_PARAMS, format!("no command /{name}")));
    };
    let text = std::fs::read_to_string(&path).map_err(|e| RpcError::new(IO_ERROR, format!("{}: {e}", path.display())))?;
    let (_, body) = crate::app::split_frontmatter(&text);
    Ok(json!({"input": crate::app::expand_command(&body, args)}))
}

/// `memory/add` `{text, cwd?}` → `{path}`: adds `- text` to AGENTS.md at the project root, as `/memory` does.
/// The sessions read it again at their next turn.
fn memory_add(params: &Value) -> Result<Value, RpcError> {
    let text = params.get("text").and_then(Value::as_str).map(str::trim).unwrap_or_default();
    if text.is_empty() {
        return Err(RpcError::new(INVALID_PARAMS, "write the text to remember"));
    }
    let path = crate::settings::project_root(&folder_param(params)?).join("AGENTS.md");
    let mut body = std::fs::read_to_string(&path).unwrap_or_default();
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    body.push_str(&format!("- {text}\n"));
    std::fs::write(&path, body).map_err(|e| RpcError::new(IO_ERROR, format!("{}: {e}", path.display())))?;
    Ok(json!({"path": path.display().to_string()}))
}

/// The most files `files/list` walks through (a huge folder is cut there).
const FILES_WALKED: usize = 20_000;

/// `files/list` `{cwd?, query?, limit?}` → `{files, truncated}`: the files under the folder (relative, with `/`)
/// that a message can name as `@path`, as the terminal's `@` picker lists them (what `.gitignore` leaves out is
/// left out). [query] keeps those whose path holds it (any case), the ones whose name starts with it first;
/// at most [limit] (50, at most 500) come back, sorted.
fn files_list(params: &Value) -> Result<Value, RpcError> {
    let cwd = folder_param(params)?;
    let query = params.get("query").and_then(Value::as_str).unwrap_or_default().trim().to_lowercase();
    let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(50).clamp(1, 500) as usize;
    let mut found: Vec<(bool, String)> = vec![];
    let mut walked = 0;
    for entry in ignore::WalkBuilder::new(&cwd).max_depth(Some(10)).build().flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        walked += 1;
        if walked > FILES_WALKED {
            break;
        }
        let Ok(rel) = entry.path().strip_prefix(&cwd) else { continue };
        let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let rel = rel.join("/");
        let lower = rel.to_lowercase();
        if query.is_empty() || lower.contains(&query) {
            let name = lower.rsplit('/').next().unwrap_or_default();
            found.push((!query.is_empty() && name.starts_with(&query), rel));
        }
    }
    // a name that starts with the query first, then by path
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let truncated = found.len() > limit || walked > FILES_WALKED;
    let files: Vec<String> = found.into_iter().take(limit).map(|(_, f)| f).collect();
    Ok(json!({"files": files, "truncated": truncated}))
}

/// One line of `doctor`: how it went (`ok`, `warn`, `error`, or `info` for a plain fact) and what it says.
fn check(level: &str, text: impl Into<String>) -> Value {
    json!({"level": level, "text": text.into()})
}

/// `doctor` `{ping?, cwd?}` → `{checks: [{level, text}]}`: what `ainum doctor` prints, one entry a line (the
/// settings, the project, the key store, the model, each provider's key and, with [ping], whether its
/// `/models` answers and what a Cloudflare token may do, the MCP servers, the sessions).
pub(crate) async fn doctor(paths: &Paths, params: &Value) -> Result<Value, RpcError> {
    let ping = params.get("ping").and_then(Value::as_bool).unwrap_or(false);
    let cwd = match params.get("cwd").and_then(Value::as_str) {
        Some(d) => std::path::PathBuf::from(d),
        None => std::env::current_dir().or_else(|_| dirs::home_dir().ok_or(std::io::ErrorKind::NotFound)).unwrap_or_default(),
    };
    let mut out = vec![check("info", format!("Settings {}", paths.settings_file().display()))];
    let loaded = match crate::settings::load(paths, &cwd) {
        Ok(l) => {
            out.push(check("ok", "Settings loaded"));
            l
        }
        Err(e) => {
            out.push(check("error", format!("{e:#}")));
            return Ok(json!({"checks": out}));
        }
    };
    out.extend(loaded.warnings.iter().map(|w| check("warn", w.clone())));
    let root = crate::settings::project_root(&cwd);
    out.push(check("info", format!("Project {} ({})", root.display(), if loaded.trusted { "trusted" } else { "untrusted" })));
    let store = SecretStore::load(paths.secrets_file());
    out.push(match crate::secrets::checked_backend() {
        crate::secrets::Backend::Keyring => check("ok", "Secrets backend: keyring (OS key store; secrets.json keeps ids and hosts)"),
        crate::secrets::Backend::File => check("info", "Secrets backend: file (secrets.json)"),
    });
    #[cfg(unix)]
    if let Ok(md) = std::fs::metadata(paths.secrets_file()) {
        use std::os::unix::fs::PermissionsExt;
        out.push(if md.permissions().mode() & 0o077 != 0 {
            check("warn", "secrets.json is readable by others besides the owner (run chmod 600 on it)")
        } else {
            check("ok", "secrets.json is readable by the owner only")
        });
    }
    out.push(check("info", format!("Model {}", loaded.settings.model)));
    if let Some(problem) = crate::cli::model_problem(&loaded.settings.model, &loaded.settings.providers) {
        out.push(check("error", problem));
    }
    for p in &loaded.settings.providers {
        let key = if !p.api_key_env.is_empty() { std::env::var(&p.api_key_env).ok() } else { None }.or_else(|| store.value(p.key_id()));
        out.push(if key.is_some() {
            check("ok", format!("{}: key set", p.id))
        } else {
            check("warn", format!("{}: no key (ainum secrets set {})", p.id, p.id))
        });
        if ping {
            // a gateway's token is checked once per permission (the providers made from it share it)
            if p.is_cloudflare_gateway()
                && p.key_id() == p.id
                && let Some(k) = &key
            {
                for (permission, result) in crate::cli::cloudflare_access(p, k).await {
                    out.push(match result {
                        Ok(()) => check("ok", format!("{}: token has {permission}", p.id)),
                        Err(why) => check("error", format!("{}: {why}", p.id)),
                    });
                }
            }
            out.push(match crate::cli::fetch_models(p, key).await {
                Ok(list) => check("ok", format!("{}: /models lists {}", p.id, list.len())),
                Err(e) => check("warn", format!("{}: {e:#}", p.id)),
            });
        }
    }
    for s in &loaded.settings.mcp.servers {
        out.push(check("info", format!("MCP {}: {} {}", s.id, s.command, s.args.join(" "))));
    }
    let sessions = crate::session::list(&paths.sessions_dir());
    out.push(check("info", format!("Sessions {} ({})", sessions.len(), paths.sessions_dir().display())));
    Ok(json!({"checks": out}))
}

/// The methods that run on their own task (they take long, or wait on a turn), so the next message is
/// read meanwhile.
fn runs_apart(method: &str) -> bool {
    matches!(
        method,
        "turn/start"
            | "turn/interrupt"
            | "turn/steer"
            | "turns/active"
            | "session/compact"
            | "session/undo"
            | "session/context"
            | "session/approvals"
            | "session/revoke"
            | "doctor"
    )
}

/// One client of the server: standard input and output, or one WebSocket of `ainum web`. The turn
/// [Registry] is the process's, shared by every connection.
pub struct Connection {
    registry: Arc<Registry>,
    handler: Arc<Handler>,
    peer: Arc<Peer>,
}

impl Connection {
    /// A client whose messages from the server go to [out], one JSON text each.
    pub fn new(registry: Arc<Registry>, handler: Handler, out: mpsc::UnboundedSender<String>) -> Arc<Connection> {
        Arc::new(Connection { registry, handler: Arc::new(handler), peer: Peer::new(out) })
    }

    pub fn handler(&self) -> &Arc<Handler> {
        &self.handler
    }

    /// Takes one message from the client. The methods of protocols 1 and 2 are answered before this
    /// returns, in the order they came; the turn methods run on their own and answer when done; a
    /// reply to one of the server's requests goes to the turn that waits for it.
    pub async fn receive(self: &Arc<Self>, text: String) {
        let message: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => {
                self.peer.send(&error_reply(Value::Null, RpcError::new(PARSE_ERROR, "not JSON")));
                return;
            }
        };
        match message {
            Value::Array(items) if !items.is_empty() => {
                let this = self.clone();
                tokio::spawn(async move {
                    let mut replies = vec![];
                    for item in items {
                        if let Some(r) = this.reply(item).await {
                            replies.push(r);
                        }
                    }
                    if !replies.is_empty() {
                        this.peer.send(&Value::Array(replies));
                    }
                });
            }
            message => {
                let apart = message.get("method").and_then(Value::as_str).is_some_and(runs_apart);
                if apart {
                    let this = self.clone();
                    tokio::spawn(async move {
                        if let Some(r) = this.reply(message).await {
                            this.peer.send(&r);
                        }
                    });
                } else if let Some(r) = self.reply(message).await {
                    self.peer.send(&r);
                }
            }
        }
    }

    /// The answer to one message (None: a notification, or a reply to the server's own request).
    async fn reply(self: &Arc<Self>, message: Value) -> Option<Value> {
        let Some(obj) = message.as_object() else {
            return Some(error_reply(Value::Null, RpcError::new(INVALID_REQUEST, "not a request")));
        };
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            if obj.contains_key("id") && (obj.contains_key("result") || obj.contains_key("error")) {
                // an answer to `turn/approve` or `turn/ask` (one to an unknown id is ignored)
                self.peer.answer(&message);
                return None;
            }
            return Some(error_reply(obj.get("id").cloned().unwrap_or(Value::Null), RpcError::new(INVALID_REQUEST, "no method")));
        };
        if !runs_apart(method) {
            let handler = self.handler.clone();
            return tokio::task::spawn_blocking(move || handler.handle(&message)).await.unwrap_or(None);
        }
        let id = obj.get("id").cloned();
        let params = obj.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "turn/start" => turns::turn_start(&self.registry, &self.peer, &self.handler, &params),
            "turn/interrupt" => turns::turn_interrupt(&self.registry, &params),
            "turn/steer" => turns::turn_steer(&self.registry, &params),
            "turns/active" => Ok(turns::turns_active(&self.registry)),
            "session/compact" => turns::session_compact(&self.registry, &self.peer, &self.handler, &params).await,
            "session/undo" => turns::session_undo(&self.registry, &self.peer, &self.handler, &params).await,
            "session/context" => turns::session_context(&self.registry, &params).await,
            "session/approvals" => turns::session_approvals(&self.registry, &params).await,
            "session/revoke" => turns::session_revoke(&self.registry, &params).await,
            "doctor" => doctor(self.registry.paths(), &params).await,
            _ => Err(RpcError::new(METHOD_NOT_FOUND, format!("no method {method}"))),
        };
        let id = id?;
        Some(match result {
            Ok(value) => json!({"jsonrpc": "2.0", "id": id, "result": value}),
            Err(e) => error_reply(id, e),
        })
    }

    /// The notifications for files that changed since this connection last looked.
    pub async fn changes(&self) -> Vec<Value> {
        let handler = self.handler.clone();
        tokio::task::spawn_blocking(move || handler.changes()).await.unwrap_or_default()
    }

    /// How many of the server's requests wait for this client's answer.
    pub fn waiting(&self) -> usize {
        self.peer.waiting()
    }

    /// The client is gone: its turns are interrupted and what waits for its answers ends.
    pub fn close(&self) {
        self.registry.close_peer(self.peer.id);
        self.peer.close();
    }
}

/// Runs the server on standard input and output until the input closes; the turns still running
/// then are interrupted (and get a few seconds to save what they have).
pub async fn serve(paths: Paths) -> anyhow::Result<()> {
    let registry = Registry::new(paths.clone());
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let connection = Connection::new(registry.clone(), Handler::new(paths), tx);
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        while let Some(line) = rx.recv().await {
            if out.write_all(line.as_bytes()).await.is_err() || out.write_all(b"\n").await.is_err() || out.flush().await.is_err() {
                return;
            }
        }
    });
    let watcher = {
        let connection = connection.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(WATCH_EVERY);
            tick.tick().await;
            loop {
                tick.tick().await;
                for note in connection.changes().await {
                    connection.peer.send(&note);
                }
            }
        })
    };
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let read = async {
        while let Some(line) = lines.next_line().await? {
            if !line.trim().is_empty() {
                connection.receive(line).await;
            }
        }
        anyhow::Ok(())
    }
    .await;
    watcher.abort();
    // the turns of the app that left are stopped; what they wrote so far is kept
    registry.close_peer(connection.peer.id);
    registry.wait_idle(Duration::from_secs(5)).await;
    connection.peer.close();
    drop(connection);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
    read
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn handler(dir: &Path) -> Handler {
        Handler::new(Paths { config_dir: dir.join("config"), data_dir: dir.join("data") })
    }

    fn call(h: &Handler, method: &str, params: Value) -> Value {
        h.handle(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})).unwrap()
    }

    #[test]
    fn settings_round_trip_with_revisions() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        let read = call(&h, "settings/read", json!({}));
        assert_eq!(read["result"]["text"], Value::Null);
        let wrote = call(&h, "settings/write", json!({"text": "model = \"a|b\"\n", "baseRevision": null}));
        let rev = wrote["result"]["revision"].as_str().unwrap().to_string();
        let read = call(&h, "settings/read", json!({}));
        assert_eq!(read["result"]["text"], "model = \"a|b\"\n");
        assert_eq!(read["result"]["revision"], rev);
        // a write from an older revision is refused and gets the file as it is
        let stale = call(&h, "settings/write", json!({"text": "model = \"c|d\"\n", "baseRevision": null}));
        assert_eq!(stale["error"]["code"], CONFLICT);
        assert_eq!(stale["error"]["data"]["text"], "model = \"a|b\"\n");
        // its own write is not announced as a change
        assert!(h.changes().is_empty());
        std::fs::write(dir.path().join("config/settings.toml"), "model = \"x|y\"\n").unwrap();
        let notes = h.changes();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0]["method"], "settings/changed");
    }

    #[test]
    fn settings_that_are_not_toml_are_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        let r = call(&h, "settings/write", json!({"text": "model = ", "baseRevision": null}));
        assert_eq!(r["error"]["code"], INVALID_SETTINGS);
        assert!(!dir.path().join("config/settings.toml").exists());
    }

    #[test]
    fn requests_that_are_wrong_get_errors_and_notifications_get_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        assert!(h.handle_text("{").unwrap().contains("-32700"));
        assert!(h.handle_text(r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#).unwrap().contains("-32601"));
        assert!(h.handle_text(r#"{"jsonrpc":"2.0","method":"initialize"}"#).is_none());
        let init = call(&h, "initialize", json!({}));
        assert_eq!(init["result"]["protocolVersion"], PROTOCOL_VERSION);
        let bad = call(&h, "secrets/set", json!({"id": "Bad Id", "value": "x"}));
        assert_eq!(bad["error"]["code"], INVALID_SECRET);
        let web = Handler::with(Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") }, false);
        assert_eq!(call(&web, "secrets/get", json!({"ids": ["a"]}))["error"]["code"], METHOD_NOT_FOUND);
    }

    fn sessions_dir(dir: &Path) -> std::path::PathBuf {
        Paths { config_dir: dir.join("config"), data_dir: dir.join("data") }.sessions_dir()
    }

    /// The session changes among [notes], as (changed ids, gone ids).
    fn session_notes(notes: &[Value]) -> Option<(Vec<String>, Vec<String>)> {
        let note = notes.iter().find(|n| n["method"] == "sessions/changed")?;
        let ids = |v: &Value| v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>();
        let changed: Vec<Value> = note["params"]["changed"].as_array().unwrap().iter().map(|c| c["id"].clone()).collect();
        Some((ids(&Value::Array(changed)), ids(&note["params"]["gone"])))
    }

    fn append_outside(path: &Path, text: &str) {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
        f.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn a_session_is_made_with_a_null_base_and_appended_to_from_its_revision() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        let made = call(&h, "sessions/append", json!({"id": "s1", "text": "{\"t\":\"meta\"}\n{\"t\":\"gui\"}", "baseRevision": null}));
        let rev = made["result"]["revision"].as_str().unwrap().to_string();
        let file = sessions_dir(dir.path()).join("s1.jsonl");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"t\":\"meta\"}\n{\"t\":\"gui\"}\n");
        // the revision is the file's mtime in ms and its size
        let meta = std::fs::metadata(&file).unwrap();
        let ms = meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
        assert_eq!(rev, format!("{ms}:{}", meta.len()));
        assert_eq!(made["result"]["modified"], json!(ms as i64));

        let read = call(&h, "sessions/read", json!({"id": "s1"}));
        assert_eq!(read["result"]["text"], "{\"t\":\"meta\"}\n{\"t\":\"gui\"}\n");
        assert_eq!(read["result"]["revision"], rev);
        let list = call(&h, "sessions/list", json!({}));
        assert_eq!(list["result"]["sessions"], json!([{"id": "s1", "revision": rev, "modified": ms as i64}]));
        assert_eq!(list["result"]["dir"], sessions_dir(dir.path()).display().to_string());

        // from the revision read: added at the end
        let next = call(&h, "sessions/append", json!({"id": "s1", "text": "{\"t\":\"title\",\"title\":\"x\"}\r\n\n", "baseRevision": rev}));
        let rev2 = next["result"]["revision"].as_str().unwrap().to_string();
        assert_ne!(rev2, rev);
        assert!(std::fs::read_to_string(&file).unwrap().ends_with("{\"t\":\"gui\"}\n{\"t\":\"title\",\"title\":\"x\"}\n"));
        let before = std::fs::read(&file).unwrap();

        // from an older revision: refused, with the file's revision now
        let stale = call(&h, "sessions/append", json!({"id": "s1", "text": "{}", "baseRevision": rev}));
        assert_eq!(stale["error"]["code"], CONFLICT);
        assert_eq!(stale["error"]["data"]["revision"], rev2);
        assert!(stale["error"]["data"]["modified"].is_i64());
        assert!(stale["error"]["data"].get("text").is_none());
        // a null base when the file is there, and a base when it is not, are refused too
        let taken = call(&h, "sessions/append", json!({"id": "s1", "text": "{}", "baseRevision": null}));
        assert_eq!(taken["error"]["code"], CONFLICT);
        assert_eq!(taken["error"]["data"]["revision"], rev2);
        let missing = call(&h, "sessions/append", json!({"id": "s2", "text": "{}", "baseRevision": rev2}));
        assert_eq!(missing["error"]["code"], CONFLICT);
        assert_eq!(missing["error"]["data"], json!({"revision": null, "modified": null}));
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert!(!sessions_dir(dir.path()).join("s2.jsonl").exists());

        // what it wrote itself is not announced
        assert!(session_notes(&h.changes()).is_none());
    }

    #[test]
    fn a_text_that_is_not_jsonl_of_objects_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        for text in ["{\"a\":1}\nnot json", "{\"a\":1}\n[1]", "\"x\"", "", "\n  \n"] {
            let r = call(&h, "sessions/append", json!({"id": "s", "text": text, "baseRevision": null}));
            assert_eq!(r["error"]["code"], INVALID_SESSION, "{text:?}");
        }
        assert!(!sessions_dir(dir.path()).join("s.jsonl").exists());
        let rev = call(&h, "sessions/append", json!({"id": "s", "text": "{\"a\":1}", "baseRevision": null}))["result"]["revision"].clone();
        let r = call(&h, "sessions/append", json!({"id": "s", "text": "{\"b\":2}\n{\"c\":", "baseRevision": rev}));
        assert_eq!(r["error"]["code"], INVALID_SESSION);
        assert_eq!(std::fs::read_to_string(sessions_dir(dir.path()).join("s.jsonl")).unwrap(), "{\"a\":1}\n");
        // too large
        let big = format!("{{\"a\":\"{}\"}}", "x".repeat(crate::session_files::MAX_APPEND));
        assert_eq!(call(&h, "sessions/append", json!({"id": "s", "text": big, "baseRevision": rev}))["error"]["code"], INVALID_SESSION);
        // ids outside the rule, and missing params, are invalid params
        for id in [json!("../x"), json!("Bad"), json!(""), json!(".trash"), json!(3), Value::Null] {
            for method in ["sessions/read", "sessions/append", "sessions/rename", "sessions/delete"] {
                let r = call(&h, method, json!({"id": id, "text": "{}", "title": "t", "baseRevision": null}));
                assert_eq!(r["error"]["code"], INVALID_PARAMS, "{method} {id}");
            }
        }
        assert_eq!(call(&h, "sessions/append", json!({"id": "s"}))["error"]["code"], INVALID_PARAMS);
        assert_eq!(call(&h, "sessions/append", json!({"id": "s", "text": "{}", "baseRevision": 1}))["error"]["code"], INVALID_PARAMS);
        assert_eq!(call(&h, "sessions/rename", json!({"id": "s"}))["error"]["code"], INVALID_PARAMS);
    }

    #[test]
    fn a_file_without_a_last_line_end_gets_one_before_the_new_lines() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        let sessions = sessions_dir(dir.path());
        std::fs::create_dir_all(&sessions).unwrap();
        let file = sessions.join("s.jsonl");
        std::fs::write(&file, "{\"a\":1}").unwrap();
        let rev = call(&h, "sessions/read", json!({"id": "s"}))["result"]["revision"].clone();
        let r = call(&h, "sessions/append", json!({"id": "s", "text": "{\"b\":2}\n", "baseRevision": rev}));
        assert!(r["result"]["revision"].is_string(), "{r}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"a\":1}\n{\"b\":2}\n");
        // the same for a title
        std::fs::write(&file, "{\"a\":1}").unwrap();
        call(&h, "sessions/rename", json!({"id": "s", "title": "T"}));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"a\":1}\n{\"t\":\"title\",\"title\":\"T\"}\n");
    }

    #[test]
    fn a_title_is_added_only_to_a_file_that_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        let none = call(&h, "sessions/rename", json!({"id": "s", "title": "T"}));
        assert_eq!(none["result"], json!({"revision": null, "modified": null}));
        assert!(!sessions_dir(dir.path()).exists());
        call(&h, "sessions/append", json!({"id": "s", "text": "{\"t\":\"meta\"}", "baseRevision": null}));
        // whatever the revision: someone else's line first
        append_outside(&sessions_dir(dir.path()).join("s.jsonl"), "{\"t\":\"turn\",\"n\":1}\n");
        let r = call(&h, "sessions/rename", json!({"id": "s", "title": "Ein \"Titel\" ✓"}));
        let text = call(&h, "sessions/read", json!({"id": "s"}));
        assert_eq!(r["result"]["revision"], text["result"]["revision"]);
        let last = text["result"]["text"].as_str().unwrap().lines().last().unwrap().to_string();
        assert_eq!(last, serde_json::to_string(&crate::session::Record::Title { title: "Ein \"Titel\" ✓".into() }).unwrap());
        // the command line reads it as the title
        let opened = crate::session::Session::open(&sessions_dir(dir.path()), "s").unwrap();
        assert_eq!(opened.title, "Ein \"Titel\" ✓");
    }

    #[test]
    fn a_deleted_session_goes_to_the_trash_with_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        let sessions = sessions_dir(dir.path());
        assert_eq!(call(&h, "sessions/delete", json!({"id": "s"}))["result"], json!({"deleted": false}));
        for round in 0..2 {
            call(&h, "sessions/append", json!({"id": "s", "text": format!("{{\"round\":{round}}}"), "baseRevision": null}));
            std::fs::create_dir_all(sessions.join("s/checkpoints/000001")).unwrap();
            std::fs::write(sessions.join("s/checkpoints/000001/a.txt"), format!("{round}")).unwrap();
            assert_eq!(call(&h, "sessions/delete", json!({"id": "s"}))["result"], json!({"deleted": true}));
            assert!(!sessions.join("s.jsonl").exists());
            assert!(!sessions.join("s").exists());
        }
        let trash = sessions.join(".trash");
        assert_eq!(std::fs::read_to_string(trash.join("s.jsonl")).unwrap(), "{\"round\":0}\n");
        assert_eq!(std::fs::read_to_string(trash.join("s/checkpoints/000001/a.txt")).unwrap(), "0");
        // the second time the names were taken: they got the time in ms as a prefix
        let mut names: Vec<String> = std::fs::read_dir(&trash).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names.len(), 4, "{names:?}");
        let file = names.iter().find(|n| n.ends_with("-s.jsonl")).unwrap();
        let folder = names.iter().find(|n| n.ends_with("-s") && *n != "s").unwrap();
        for name in [file, folder] {
            let prefix = name.split('-').next().unwrap();
            assert!(prefix.len() >= 13 && prefix.bytes().all(|b| b.is_ascii_digit()), "{name}");
        }
        assert_eq!(std::fs::read_to_string(trash.join(file)).unwrap(), "{\"round\":1}\n");
        assert_eq!(std::fs::read_to_string(trash.join(folder).join("checkpoints/000001/a.txt")).unwrap(), "1");
        // its own delete is not announced, and the trash is not a session
        assert!(session_notes(&h.changes()).is_none());
        assert_eq!(call(&h, "sessions/list", json!({}))["result"]["sessions"], json!([]));
    }

    #[test]
    fn the_list_has_only_session_files_directly_in_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        // no folder yet
        let list = call(&h, "sessions/list", json!({}));
        assert_eq!(list["result"]["sessions"], json!([]));
        let sessions = sessions_dir(dir.path());
        std::fs::create_dir_all(sessions.join(".trash")).unwrap();
        std::fs::create_dir_all(sessions.join("folder.jsonl")).unwrap();
        std::fs::create_dir_all(sessions.join("b")).unwrap();
        for name in ["a.jsonl", "b/c.jsonl", ".trash/d.jsonl", "Bad.jsonl", "e.txt", "-f.jsonl", ".jsonl"] {
            std::fs::write(sessions.join(name), "{}\n").unwrap();
        }
        let list = call(&h, "sessions/list", json!({}));
        let ids: Vec<&str> = list["result"]["sessions"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["a"]);
    }

    #[test]
    fn reading_a_missing_or_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        assert_eq!(call(&h, "sessions/read", json!({"id": "s"}))["result"], json!({"text": null, "revision": null, "modified": null}));
        let sessions = sessions_dir(dir.path());
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join("s.jsonl"), b"{\"a\":\"\xff\"}\n").unwrap();
        assert_eq!(call(&h, "sessions/read", json!({"id": "s"}))["error"]["code"], INVALID_SESSION);
    }

    #[test]
    fn changes_from_outside_are_announced_and_its_own_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = sessions_dir(dir.path());
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join("old.jsonl"), "{}\n").unwrap();
        // what was there when the handler was made is not news
        let h = handler(dir.path());
        assert!(session_notes(&h.changes()).is_none());

        // the command line adds to a file, makes one, removes one
        append_outside(&sessions.join("old.jsonl"), "{\"t\":\"turn\",\"n\":1}\n");
        std::fs::write(sessions.join("new.jsonl"), "{}\n").unwrap();
        let notes = h.changes();
        assert_eq!(session_notes(&notes), Some((vec!["new".to_string(), "old".to_string()], vec![])));
        let note = notes.iter().find(|n| n["method"] == "sessions/changed").unwrap();
        let old = note["params"]["changed"].as_array().unwrap().iter().find(|c| c["id"] == "old").unwrap();
        assert_eq!(old["revision"], call(&h, "sessions/read", json!({"id": "old"}))["result"]["revision"]);
        assert!(old["modified"].is_i64());
        // announced once
        assert!(session_notes(&h.changes()).is_none());
        std::fs::remove_file(sessions.join("new.jsonl")).unwrap();
        assert_eq!(session_notes(&h.changes()), Some((vec![], vec!["new".to_string()])));

        // its own writes are not news, nor is a change it already read
        let rev = call(&h, "sessions/read", json!({"id": "old"}))["result"]["revision"].clone();
        call(&h, "sessions/append", json!({"id": "old", "text": "{\"t\":\"gui\"}", "baseRevision": rev}));
        call(&h, "sessions/append", json!({"id": "mine", "text": "{}", "baseRevision": null}));
        call(&h, "sessions/rename", json!({"id": "mine", "title": "T"}));
        assert!(session_notes(&h.changes()).is_none());
        append_outside(&sessions.join("old.jsonl"), "{}\n");
        call(&h, "sessions/read", json!({"id": "old"}));
        assert!(session_notes(&h.changes()).is_none());
        append_outside(&sessions.join("old.jsonl"), "{}\n");
        call(&h, "sessions/list", json!({}));
        assert!(session_notes(&h.changes()).is_none());
        call(&h, "sessions/delete", json!({"id": "mine"}));
        assert!(session_notes(&h.changes()).is_none());

        // a file it wrote that someone else then removed is gone
        std::fs::remove_file(sessions.join("old.jsonl")).unwrap();
        assert_eq!(session_notes(&h.changes()), Some((vec![], vec!["old".to_string()])));
    }

    #[test]
    fn commands_are_listed_and_expanded_and_memory_is_added() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::create_dir_all(project.join(".ainum/commands")).unwrap();
        std::fs::write(project.join(".ainum/commands/review.md"), "---\ndescription: Review the diff\n---\nReview $ARGUMENTS carefully.\n")
            .unwrap();
        std::fs::write(project.join(".ainum/commands/memory.md"), "not this one").unwrap();
        let cwd = project.display().to_string();
        let list = call(&h, "commands/list", json!({"cwd": cwd}));
        let names: Vec<(String, String)> = list["result"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["name"].as_str().unwrap().to_string(), c["kind"].as_str().unwrap().to_string()))
            .collect();
        assert_eq!(names, [("init".into(), "builtin".into()), ("memory".into(), "builtin".into()), ("review".into(), "custom".into())]);
        let review = &list["result"]["commands"][2];
        assert_eq!(review["description"], "Review the diff");
        let r = call(&h, "commands/expand", json!({"cwd": cwd, "name": "review", "args": "src/main.rs"}));
        assert_eq!(r["result"]["input"], "Review src/main.rs carefully.\n");
        assert_eq!(call(&h, "commands/expand", json!({"name": "/init"}))["result"]["input"], INIT_PROMPT);
        assert_eq!(call(&h, "commands/expand", json!({"cwd": cwd, "name": "nope"}))["error"]["code"], INVALID_PARAMS);
        assert_eq!(call(&h, "commands/list", json!({"cwd": "/no/such/folder"}))["error"]["code"], INVALID_PARAMS);
        // memory: a line in AGENTS.md at the project's root, from a folder inside it
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("AGENTS.md"), "# Rules").unwrap();
        let r = call(&h, "memory/add", json!({"cwd": project.join("src").display().to_string(), "text": " use tabs "}));
        assert!(r["result"]["path"].as_str().unwrap().ends_with("AGENTS.md"), "{r}");
        assert_eq!(std::fs::read_to_string(project.join("AGENTS.md")).unwrap(), "# Rules\n- use tabs\n");
        assert_eq!(call(&h, "memory/add", json!({"cwd": cwd, "text": "  "}))["error"]["code"], INVALID_PARAMS);
    }

    #[test]
    fn the_files_a_message_can_name_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        let w = dir.path().join("w");
        std::fs::create_dir_all(w.join(".git")).unwrap();
        std::fs::create_dir_all(w.join("src/deep")).unwrap();
        std::fs::create_dir_all(w.join("target")).unwrap();
        for f in ["README.md", "src/main.rs", "src/deep/readme_notes.txt", "target/big.bin", "Cargo.toml"] {
            std::fs::write(w.join(f), "x").unwrap();
        }
        std::fs::write(w.join(".gitignore"), "target/\n").unwrap();
        let cwd = w.display().to_string();
        let all = call(&h, "files/list", json!({"cwd": cwd}));
        assert_eq!(all["result"]["files"], json!(["Cargo.toml", "README.md", "src/deep/readme_notes.txt", "src/main.rs"]), "{all}");
        assert_eq!(all["result"]["truncated"], false);
        // a name that starts with the query comes first
        let r = call(&h, "files/list", json!({"cwd": cwd, "query": "READ"}));
        assert_eq!(r["result"]["files"], json!(["README.md", "src/deep/readme_notes.txt"]));
        let r = call(&h, "files/list", json!({"cwd": cwd, "query": "src/", "limit": 1}));
        assert_eq!(r["result"]["files"], json!(["src/deep/readme_notes.txt"]));
        assert_eq!(r["result"]["truncated"], true);
    }

    #[test]
    fn a_folder_and_its_project_are_told_and_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let h = handler(dir.path());
        let project = dir.path().join("p");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::create_dir_all(project.join(".ainum")).unwrap();
        std::fs::write(project.join(".ainum/settings.toml"), "").unwrap();
        let src = project.join("src").canonicalize().unwrap().display().to_string();
        let root = project.canonicalize().unwrap().display().to_string();
        let info = call(&h, "folder/info", json!({"cwd": src}));
        assert_eq!(info["result"], json!({"cwd": src, "root": root, "trusted": false, "projectSettings": true}));
        let r = call(&h, "folder/trust", json!({"cwd": src, "trusted": true}));
        assert_eq!(r["result"], json!({"root": root, "trusted": true}));
        assert_eq!(call(&h, "folder/info", json!({"cwd": src}))["result"]["trusted"], true);
        call(&h, "folder/trust", json!({"cwd": src, "trusted": false}));
        assert_eq!(call(&h, "folder/info", json!({"cwd": src}))["result"]["trusted"], false);
        // a session's own folder, from its file
        let meta = json!({"t": "meta", "id": "s", "created": "x", "cwd": src, "model": "a|b"});
        call(&h, "sessions/append", json!({"id": "s", "text": meta.to_string(), "baseRevision": null}));
        assert_eq!(call(&h, "folder/info", json!({"sessionId": "s"}))["result"]["cwd"], src);
        assert_eq!(call(&h, "folder/info", json!({"sessionId": "none"}))["result"]["cwd"], Value::Null);
        assert_eq!(call(&h, "folder/trust", json!({}))["error"]["code"], INVALID_PARAMS);
        assert_eq!(call(&h, "folder/info", json!({"cwd": "/no/such"}))["error"]["code"], INVALID_PARAMS);
    }
}
