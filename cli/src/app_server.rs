//! `ainum app-server`: how the app reaches the command line's settings and keys.
//!
//! The app starts one `ainum app-server` and keeps it running; the two talk JSON-RPC 2.0 over the
//! server's standard input and output, one message per line. The server ends when its input closes
//! (the app ended). `ainum web` carries the same messages over a WebSocket ([`Handler`] is shared).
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
//! Notifications from the server: `settings/changed` `{revision}` when the settings file changed
//! (by anyone but this server), `secrets/changed` when the list of secrets changed.
//!
//! A value of a secret only ever travels in a reply to `secrets/get` and in `secrets/set`; it is
//! never written to the server's error output.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::secrets::SecretStore;
use crate::settings::Paths;

/// The version of these messages. The app and its command line ship together, so it changes only
/// when a message changes meaning.
pub const PROTOCOL_VERSION: u64 = 1;

/// The settings file changed since the revision the request named.
pub const CONFLICT: i64 = -32001;
/// The settings text is not TOML.
pub const INVALID_SETTINGS: i64 = -32002;
/// A secret id or value that cannot be stored.
pub const INVALID_SECRET: i64 = -32003;
/// Reading or writing failed.
pub const IO_ERROR: i64 = -32004;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// The largest settings file accepted, as `ainum web` accepts.
const MAX_SETTINGS: usize = 1024 * 1024;

/// How often the files are looked at for changes made by others.
pub const WATCH_EVERY: Duration = Duration::from_millis(800);

struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> RpcError {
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

fn file_revision(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| revision_of(&b))
}

/// Answers requests; one per server, shared by the stdio loop and the file watcher.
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
}

impl Handler {
    pub fn new(paths: Paths) -> Handler {
        Handler::with(paths, true)
    }

    /// A handler whose `secrets/get` is refused when [reveal_secrets] is false.
    pub fn with(paths: Paths, reveal_secrets: bool) -> Handler {
        let seen = Seen { settings: file_revision(&paths.settings_file()), secrets: file_revision(&paths.secrets_file()) };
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
            _ => Err(RpcError::new(METHOD_NOT_FOUND, format!("no method {method}"))),
        }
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
        let mut seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        if settings != seen.settings {
            seen.settings = settings.clone();
            out.push(json!({"jsonrpc": "2.0", "method": "settings/changed", "params": {"revision": settings}}));
        }
        if secrets != seen.secrets {
            seen.secrets = secrets;
            out.push(json!({"jsonrpc": "2.0", "method": "secrets/changed", "params": {}}));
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

/// Runs the server on standard input and output until the input closes.
pub fn run(paths: Paths) -> anyhow::Result<()> {
    let handler = Arc::new(Handler::new(paths));
    let out = Arc::new(Mutex::new(std::io::stdout()));
    {
        let handler = handler.clone();
        let out = out.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(WATCH_EVERY);
                for note in handler.changes() {
                    if send(&out, &note.to_string()).is_err() {
                        return;
                    }
                }
            }
        });
    }
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handler.handle_text(&line) {
            send(&out, &reply)?;
        }
    }
    Ok(())
}

fn send(out: &Mutex<std::io::Stdout>, line: &str) -> std::io::Result<()> {
    let mut out = out.lock().unwrap_or_else(|p| p.into_inner());
    out.write_all(line.as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
