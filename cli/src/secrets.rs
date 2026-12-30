//! Keys and tokens: where they live, how a model points at one without seeing it, where one may be
//! sent, and how a value is taken out of anything that goes back to the model or the screen.
//!
//! A value lives in the OS key store (service `AInum`, account = the secret id) when one works on this
//! machine, else in the secrets file (`secrets.json`, mode 0600, never in the settings), or in an
//! environment variable. The secrets file always keeps the list of ids and their allowed hosts; an entry
//! whose value is in the key store has an empty `value` there. A model writes `{{secret:ID}}`; the CLI
//! puts the value in at the moment of use, only in the arguments of `http_request` and `run_command`,
//! and only towards hosts bound to that secret.
//!
//! Lookup order: `AINUM_SECRET_<ID>` (or the older `ARCE_SECRET_<ID>`), then the key store, then `secrets.json`. Values already in
//! `secrets.json` stay there until they are set again; a new or changed value goes to the key store.
//!
//! The key store is detected once per process ([`backend`]). `AINUM_SECRET_BACKEND` (or the older
//! `ARCE_SECRET_BACKEND`) overrides the detection for tests and operations: `file` never touches the key
//! store, `keyring` uses it even when a home is set. Without it, a set `AINUM_HOME` (or `ARCE_HOME`) means `file`: the OS key store is one per user and
//! keyed by id alone, so separate homes (test runs, portable installs) would overwrite each other's keys.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use keyring_core::{CredentialStore, Entry, Error as KeyError};
use serde::{Deserialize, Serialize};

/// Placeholders, id normalization, allowed-host (SSRF) checks and redaction live in the
/// shared core (`arce_base::secrets`); they are re-exported here so the rest of the CLI keeps
/// using `crate::secrets::…`.
pub use arce_base::secrets::{env_name, hosts, legacy_env_name, placeholders, redaction, slug, valid_id};

/// The key store's service name; the account is the secret id.
pub const KEY_STORE_SERVICE: &str = "AInum";
/// Account used to check that the key store answers (never a valid secret id, so it cannot clash).
const PROBE_ACCOUNT: &str = ":probe";
/// Environment override of the backend (`file` or `keyring`), for tests and operations.
pub const BACKEND_ENV: &str = "AINUM_SECRET_BACKEND";
/// [`BACKEND_ENV`] before the command line was called `ainum`, read when the new one is not set.
pub const LEGACY_BACKEND_ENV: &str = "ARCE_SECRET_BACKEND";
/// How long a key store may take to answer the probe before it counts as missing.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StoredSecret {
    pub value: String,
    #[serde(default)]
    pub hosts: Vec<String>,
}

/// Where a stored value is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    KeyStore,
    File,
}

/// Where values are saved in this process: the OS key store or `secrets.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Keyring,
    File,
}

impl Backend {
    /// `keyring` or `file`, as `secrets backend` prints it.
    pub fn as_str(self) -> &'static str {
        match self {
            Backend::Keyring => "keyring",
            Backend::File => "file",
        }
    }
}

/// The value an id had when it was loaded or last saved, and where it was.
#[derive(Clone, Debug)]
struct Seen {
    location: Location,
    value: String,
}

/// The secrets file plus, when one works, the OS key store. Read once; the file is written with
/// owner-only permissions.
#[derive(Clone, Debug, Default)]
pub struct SecretStore {
    pub path: Option<PathBuf>,
    /// Every known id with its hosts. `value` is filled from the key store on load, so callers see the
    /// values wherever they live; [`SecretStore::save`] decides where each one is written.
    pub items: BTreeMap<String, StoredSecret>,
    keys: Option<KeyStore>,
    seen: BTreeMap<String, Seen>,
    /// ids whose value the key store could not give on load, with why (never secret bytes)
    unread: BTreeMap<String, String>,
}

impl SecretStore {
    pub fn load(path: PathBuf) -> SecretStore {
        SecretStore::load_with(path, os_key_store())
    }

    /// [`SecretStore::load`] with the given key store (`None`: the file only).
    fn load_with(path: PathBuf, keys: Option<KeyStore>) -> SecretStore {
        let mut items: BTreeMap<String, StoredSecret> =
            std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let mut seen = BTreeMap::new();
        let mut unread = BTreeMap::new();
        for (id, s) in items.iter_mut() {
            // A key store that fails for one id (locked, ambiguous) leaves that id to the file.
            match keys.as_ref().map(|k| k.get(id)) {
                Some(Ok(Some(v))) => {
                    s.value = v.clone();
                    seen.insert(id.clone(), Seen { location: Location::KeyStore, value: v });
                }
                other => {
                    if let Some(Err(e)) = other {
                        unread.insert(id.clone(), format!("{:#}", key_error(e, id)));
                    }
                    seen.insert(id.clone(), Seen { location: Location::File, value: s.value.clone() });
                }
            }
        }
        SecretStore { path: Some(path), items, keys, seen, unread }
    }

    /// The backend new values go to.
    pub fn backend(&self) -> Backend {
        if self.keys.is_some() { Backend::Keyring } else { Backend::File }
    }

    /// Writes the store. A new or changed value goes to the key store when there is one (and only an
    /// empty value is left in the file); if the key store refuses it, it goes to the file. A value that
    /// was in the file and did not change stays there. Values of removed ids leave the key store.
    pub fn save(&mut self) -> anyhow::Result<()> {
        let Some(path) = self.path.clone() else { return Ok(()) };
        let mut file = self.items.clone();
        let mut seen = BTreeMap::new();
        if let Some(keys) = &self.keys {
            for (id, s) in &self.items {
                let before = self.seen.get(id);
                let was_in_keys = before.is_some_and(|b| b.location == Location::KeyStore);
                if s.value.is_empty() {
                    if was_in_keys {
                        keys.delete(id).map_err(|e| key_error(e, id))?;
                    }
                    continue;
                }
                if before.is_some_and(|b| b.value == s.value) {
                    // unchanged: stays where it is
                    let location = before.map_or(Location::File, |b| b.location);
                    if location == Location::KeyStore
                        && let Some(f) = file.get_mut(id)
                    {
                        f.value.clear();
                    }
                    seen.insert(id.clone(), Seen { location, value: s.value.clone() });
                    continue;
                }
                match keys.set(id, &s.value) {
                    Ok(()) => {
                        if let Some(f) = file.get_mut(id) {
                            f.value.clear();
                        }
                        seen.insert(id.clone(), Seen { location: Location::KeyStore, value: s.value.clone() });
                    }
                    Err(_) => {
                        // The file keeps it. An older value in the key store would be read first, so it goes.
                        if was_in_keys {
                            keys.delete(id).map_err(|e| key_error(e, id))?;
                        }
                        seen.insert(id.clone(), Seen { location: Location::File, value: s.value.clone() });
                    }
                }
            }
            for (id, b) in &self.seen {
                if b.location == Location::KeyStore && !self.items.contains_key(id) {
                    keys.delete(id).map_err(|e| key_error(e, id))?;
                }
            }
        } else {
            for (id, s) in &self.items {
                seen.insert(id.clone(), Seen { location: Location::File, value: s.value.clone() });
            }
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(&file)?;
        let tmp = path.with_extension("tmp");
        write_private(&tmp, text.as_bytes())?;
        std::fs::rename(&tmp, &path)?;
        self.seen = seen;
        Ok(())
    }

    /// Sets the value of [id] and adds [hosts] to it (not saved yet). Unlike a direct change of
    /// `items`, the next [`SecretStore::save`] writes it to the key store even when the file already
    /// had this very value, so setting a key again moves it out of the file.
    pub fn put(&mut self, id: &str, value: String, hosts: &[String]) {
        let mut entry = self.items.remove(id).unwrap_or_default();
        entry.value = value;
        for h in hosts {
            if !entry.hosts.contains(h) {
                entry.hosts.push(h.clone());
            }
        }
        self.items.insert(id.to_string(), entry);
        if self.seen.get(id).is_some_and(|b| b.location == Location::File) {
            self.seen.remove(id);
        }
    }

    /// The value of [id]: `AINUM_SECRET_<ID>` (or `ARCE_SECRET_<ID>`) in the environment first, then the
    /// key store, then the file.
    pub fn value(&self, id: &str) -> Option<String> {
        if let Some(v) = crate::settings::env_value(&env_name(id), &legacy_env_name(id)) {
            return Some(v.to_string_lossy().into_owned());
        }
        self.items.get(id).map(|s| s.value.clone()).filter(|v| !v.is_empty())
    }

    /// Why [id] has no value although the secrets file lists it, for an error message: its value was
    /// kept in the OS key store (the file holds an empty value then), and the key store refused to give
    /// it, or is not used by this process. None when the id is unknown or has a value.
    pub fn missing_reason(&self, id: &str) -> Option<String> {
        let s = self.items.get(id)?;
        if !s.value.is_empty() {
            return None;
        }
        if let Some(why) = self.unread.get(id) {
            return Some(format!("its value is in the OS key store, which could not give it here: {why}"));
        }
        if self.keys.is_some() {
            // the key store answers and has no value for it: it was removed there
            return Some(format!(
                "the secrets file lists it, but the OS key store has no value for it (if the key store app changed, \
                 for example to KeePassXC, an entry moved there is often not shared with other apps: set it again \
                 with `ainum secrets set {id}`)"
            ));
        }
        Some(format!("its value is kept in the OS key store, which this process does not use: {}", no_key_store_reason()))
    }

    /// The stored value of [id] without the environment: the key store first, then the file. An id
    /// the file does not list is still looked up in the key store.
    pub fn stored_value(&self, id: &str) -> Option<String> {
        if let Some(v) = self.items.get(id).map(|s| s.value.clone()).filter(|v| !v.is_empty()) {
            return Some(v);
        }
        if self.items.contains_key(id) {
            return None;
        }
        self.keys.as_ref().and_then(|k| k.get(id).ok().flatten()).filter(|v| !v.is_empty())
    }

    /// Where the stored value of [id] is (`None`: no stored value).
    pub fn location(&self, id: &str) -> Option<Location> {
        let s = self.items.get(id)?;
        if s.value.is_empty() {
            return None;
        }
        match self.seen.get(id) {
            Some(b) if b.value == s.value => Some(b.location),
            _ => Some(Location::File),
        }
    }

    /// Removes [id] from the file and the key store and saves. `false` when it was in neither.
    pub fn remove(&mut self, id: &str) -> anyhow::Result<bool> {
        let in_file = self.items.remove(id).is_some();
        let in_keys = match &self.keys {
            Some(k) => k.delete(id).map_err(|e| key_error(e, id))?,
            None => false,
        };
        self.seen.remove(id);
        if !in_file && !in_keys {
            return Ok(false);
        }
        self.save()?;
        Ok(true)
    }

    /// Every known value, for redaction (environment ones included).
    pub fn all_values(&self, extra: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for id in self.items.keys() {
            if let Some(v) = self.value(id) {
                out.insert(id.clone(), v);
            }
        }
        for (k, v) in extra {
            if !v.is_empty() {
                out.insert(k.clone(), v.clone());
            }
        }
        out
    }
}

/// The OS key store for one service.
#[derive(Clone)]
struct KeyStore(Arc<CredentialStore>);

impl std::fmt::Debug for KeyStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyStore")
    }
}

impl KeyStore {
    fn entry(&self, id: &str) -> Result<Entry, KeyError> {
        Entry::new_in_store(&self.0, KEY_STORE_SERVICE, id)
    }

    fn get(&self, id: &str) -> Result<Option<String>, KeyError> {
        match self.entry(id)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(KeyError::NoEntry) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn set(&self, id: &str, value: &str) -> Result<(), KeyError> {
        self.entry(id)?.set_password(value)
    }

    /// `false` when there was nothing to delete.
    fn delete(&self, id: &str) -> Result<bool, KeyError> {
        match self.entry(id)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(KeyError::NoEntry) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// A key store error as a message that never carries secret bytes.
fn key_error(e: KeyError, id: &str) -> anyhow::Error {
    let why = match &e {
        KeyError::BadEncoding(_) | KeyError::BadDataFormat(..) => "the stored data is malformed".to_string(),
        KeyError::Ambiguous(items) => format!("{} entries match", items.len()),
        other => other.to_string(),
    };
    anyhow::anyhow!("OS key store ({id}): {why}")
}

/// Whether the model may use a secret in its tools, as [`crate::controller::Controller::book`] decides: it needs a
/// value ([has_value]), must not be switched off for the model ([off_for_model], `secrets_off_for_model`), and
/// goes only to its hosts ([hosts]) or, as a provider's key ([provider_key]), to that provider. Ok: where it may
/// go; Err: why it cannot be used.
pub fn model_use(has_value: bool, provider_key: bool, hosts: &[String], off_for_model: bool) -> Result<String, String> {
    if !has_value {
        return Err("no value (ainum secrets set <id>)".into());
    }
    if off_for_model {
        return Err("switched off for the model (ainum secrets model on <id>)".into());
    }
    match (provider_key, hosts.is_empty()) {
        (true, true) => Ok("to its provider's address".into()),
        (true, false) => Ok(format!("to its provider's address and {}", hosts.join(", "))),
        (false, false) => Ok(format!("to {}", hosts.join(", "))),
        (false, true) => Err("no hosts: it cannot be sent anywhere (ainum secrets set <id> --host <host>)".into()),
    }
}

/// [off] (`secrets_off_for_model`) with [id] taken out ([on]: the model may use it) or put in, each id once.
pub fn switch_for_model(off: &[String], id: &str, on: bool) -> Vec<String> {
    let mut out: Vec<String> = off.iter().filter(|x| x.as_str() != id).cloned().collect();
    if !on {
        out.push(id.to_string());
    }
    out
}

/// The backend of this process, detected once (see the module docs).
pub fn backend() -> Backend {
    if os_key_store().is_some() { Backend::Keyring } else { Backend::File }
}

/// [`backend`], plus a write, read and delete of a probe entry when it is the key store, so `keyring`
/// means that saving works right now.
pub fn checked_backend() -> Backend {
    let Some(keys) = os_key_store() else { return Backend::File };
    let ok = with_timeout(move || {
        let value = "probe";
        let ok = keys.set(PROBE_ACCOUNT, value).is_ok() && keys.get(PROBE_ACCOUNT).ok().flatten().as_deref() == Some(value);
        let _ = keys.delete(PROBE_ACCOUNT);
        ok
    });
    if ok == Some(true) { Backend::Keyring } else { Backend::File }
}

/// Why this process saves to and reads from the file only (see [`detect`]).
fn no_key_store_reason() -> String {
    if let Some(v) = crate::settings::env_value(BACKEND_ENV, LEGACY_BACKEND_ENV) {
        return format!("{BACKEND_ENV} (or {LEGACY_BACKEND_ENV}) is set to '{}'", v.to_string_lossy().trim());
    }
    if crate::settings::env_value(crate::settings::HOME_ENV, crate::settings::LEGACY_HOME_ENV).is_some() {
        return format!(
            "{} (or {}) is set, and a separate home never uses the key store",
            crate::settings::HOME_ENV,
            crate::settings::LEGACY_HOME_ENV
        );
    }
    if cfg!(target_os = "linux") {
        let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
        let bus = if bus.is_empty() { "not set".to_string() } else { bus };
        return format!(
            "the key store did not answer (a Secret Service on the session D-Bus is needed; DBUS_SESSION_BUS_ADDRESS is {bus}). \
             In tmux or over ssh, the session's D-Bus address may be missing or out of date"
        );
    }
    "the key store did not answer".to_string()
}

fn os_key_store() -> Option<KeyStore> {
    static STORE: OnceLock<Option<KeyStore>> = OnceLock::new();
    STORE.get_or_init(detect).clone()
}

fn detect() -> Option<KeyStore> {
    // Unit tests never touch the user's key store.
    if cfg!(test) {
        return None;
    }
    let chosen = crate::settings::env_value(BACKEND_ENV, LEGACY_BACKEND_ENV).map(|v| v.to_string_lossy().trim().to_ascii_lowercase());
    match chosen.as_deref().unwrap_or_default() {
        "file" => return None,
        "keyring" => {}
        _ if crate::settings::env_value(crate::settings::HOME_ENV, crate::settings::LEGACY_HOME_ENV).is_some() => return None,
        _ => {}
    }
    // A read of an entry that does not exist answers at once where a key store works, and does not
    // ask to unlock anything. A D-Bus without a Secret Service can hang instead: hence the timeout.
    with_timeout(|| {
        let keys = KeyStore(native_store()?);
        keys.get(PROBE_ACCOUNT).ok().map(|_| keys)
    })
    .flatten()
}

/// Runs [f] on its own thread; `None` when it takes longer than [PROBE_TIMEOUT] (the thread is left).
fn with_timeout<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("key-store-probe".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.recv_timeout(PROBE_TIMEOUT).ok()
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
fn native_store() -> Option<Arc<CredentialStore>> {
    let store: Arc<CredentialStore> = zbus_secret_service_keyring_store::Store::new().ok()?;
    Some(store)
}

#[cfg(target_os = "macos")]
fn native_store() -> Option<Arc<CredentialStore>> {
    let store: Arc<CredentialStore> = apple_native_keyring_store::keychain::Store::new().ok()?;
    Some(store)
}

#[cfg(target_os = "windows")]
fn native_store() -> Option<Arc<CredentialStore>> {
    let store: Arc<CredentialStore> = windows_native_keyring_store::Store::new().ok()?;
    Some(store)
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android")))
)))]
fn native_store() -> Option<Arc<CredentialStore>> {
    None
}

/// Writes [bytes] to a new file readable and writable by the owner only.
#[cfg(unix)]
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(bytes)
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod model_use_tests {
    use super::*;

    #[test]
    fn a_secret_is_usable_with_a_value_somewhere_to_go_and_not_switched_off() {
        let hosts = vec!["api.test".to_string()];
        assert_eq!(model_use(true, false, &hosts, false), Ok("to api.test".into()));
        assert_eq!(model_use(true, true, &[], false), Ok("to its provider's address".into()));
        assert!(model_use(true, true, &hosts, false).unwrap().contains("api.test"));
        assert!(model_use(false, false, &hosts, false).unwrap_err().contains("no value"));
        assert!(model_use(true, false, &hosts, true).unwrap_err().contains("secrets model on"));
        assert!(model_use(true, false, &[], false).unwrap_err().contains("no hosts"));
    }

    #[test]
    fn switching_keeps_each_id_once() {
        let off = vec!["a".to_string(), "b".to_string()];
        assert_eq!(switch_for_model(&off, "a", true), ["b"]);
        assert_eq!(switch_for_model(&off, "c", false), ["a", "b", "c"]);
        assert_eq!(switch_for_model(&off, "b", false), ["a", "b"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock() -> KeyStore {
        KeyStore(keyring_core::mock::Store::new().unwrap())
    }

    fn file_json(path: &std::path::Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn unit_tests_never_use_the_os_key_store() {
        assert_eq!(backend(), Backend::File);
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(SecretStore::load(dir.path().join("secrets.json")).backend(), Backend::File);
    }

    #[test]
    fn file_backend_keeps_values_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let mut store = SecretStore::load_with(path.clone(), None);
        store.put("p1", "sk-test-123".into(), &["api.example.com".into()]);
        store.save().unwrap();
        assert_eq!(file_json(&path)["p1"]["value"], "sk-test-123");
        let again = SecretStore::load_with(path.clone(), None);
        assert_eq!(again.stored_value("p1").as_deref(), Some("sk-test-123"));
        assert_eq!(again.location("p1"), Some(Location::File));
        assert_eq!(again.items["p1"].hosts, vec!["api.example.com".to_string()]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn key_store_holds_values_and_the_file_keeps_ids_and_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let keys = mock();
        let mut store = SecretStore::load_with(path.clone(), Some(keys.clone()));
        store.put("p1", "sk-test-123".into(), &["api.example.com".into()]);
        store.save().unwrap();
        assert_eq!(file_json(&path)["p1"]["value"], "");
        assert_eq!(file_json(&path)["p1"]["hosts"][0], "api.example.com");
        assert_eq!(keys.get("p1").unwrap().as_deref(), Some("sk-test-123"));

        let again = SecretStore::load_with(path.clone(), Some(keys.clone()));
        assert_eq!(again.items["p1"].value, "sk-test-123");
        assert_eq!(again.stored_value("p1").as_deref(), Some("sk-test-123"));
        assert_eq!(again.location("p1"), Some(Location::KeyStore));
        // the same file without the key store: the id is known, its value is not
        assert_eq!(SecretStore::load_with(path, None).stored_value("p1"), None);
    }

    #[test]
    fn old_file_values_stay_until_set_again_and_the_key_store_wins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        std::fs::write(&path, r#"{"old":{"value":"sk-test-old","hosts":[]},"both":{"value":"sk-test-stale","hosts":[]}}"#).unwrap();
        let keys = mock();
        keys.set("both", "sk-test-fresh").unwrap();
        let mut store = SecretStore::load_with(path.clone(), Some(keys.clone()));
        assert_eq!(store.stored_value("old").as_deref(), Some("sk-test-old"));
        assert_eq!(store.location("old"), Some(Location::File));
        assert_eq!(store.stored_value("both").as_deref(), Some("sk-test-fresh"));

        // an unrelated save moves nothing
        store.put("new", "sk-test-new".into(), &[]);
        store.save().unwrap();
        assert_eq!(file_json(&path)["old"]["value"], "sk-test-old");
        assert_eq!(keys.get("old").unwrap(), None);
        assert_eq!(file_json(&path)["both"]["value"], "", "the stale file copy is dropped");

        // setting it again, even to the same value, moves it to the key store
        store.put("old", "sk-test-old".into(), &[]);
        store.save().unwrap();
        assert_eq!(file_json(&path)["old"]["value"], "");
        assert_eq!(keys.get("old").unwrap().as_deref(), Some("sk-test-old"));
    }

    #[test]
    fn direct_changes_of_items_are_saved_where_they_belong() {
        // the share code changes `items` directly and calls save()
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let keys = mock();
        let mut store = SecretStore::load_with(path.clone(), Some(keys.clone()));
        store.items.insert("seed".into(), StoredSecret { value: "sk-test-1".into(), hosts: vec![] });
        store.save().unwrap();
        assert_eq!(keys.get("seed").unwrap().as_deref(), Some("sk-test-1"));
        store.items.get_mut("seed").unwrap().value = "sk-test-2".into();
        store.save().unwrap();
        assert_eq!(keys.get("seed").unwrap().as_deref(), Some("sk-test-2"));
        assert_eq!(SecretStore::load_with(path.clone(), Some(keys.clone())).value("seed").as_deref(), Some("sk-test-2"));
        store.items.remove("seed");
        store.save().unwrap();
        assert_eq!(keys.get("seed").unwrap(), None);
        assert!(file_json(&path).get("seed").is_none());
    }

    #[test]
    fn a_refused_key_store_write_falls_back_to_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let keys = mock();
        keys.set("p1", "sk-test-old").unwrap();
        std::fs::write(&path, r#"{"p1":{"value":"","hosts":[]}}"#).unwrap();
        let mut store = SecretStore::load_with(path.clone(), Some(keys.clone()));
        assert_eq!(store.location("p1"), Some(Location::KeyStore));
        let entry = keys.entry("p1").unwrap();
        let cred: &keyring_core::mock::Cred = entry.as_any().downcast_ref().unwrap();
        cred.set_error(KeyError::NoStorageAccess("locked".to_string().into()));
        store.put("p1", "sk-test-new".into(), &[]);
        store.save().unwrap();
        assert_eq!(file_json(&path)["p1"]["value"], "sk-test-new");
        // the older value must not shadow the file
        assert_eq!(keys.get("p1").unwrap(), None);
        assert_eq!(SecretStore::load_with(path, Some(keys)).stored_value("p1").as_deref(), Some("sk-test-new"));
    }

    #[test]
    fn remove_clears_both_places() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let keys = mock();
        let mut store = SecretStore::load_with(path.clone(), Some(keys.clone()));
        store.put("p1", "sk-test-123".into(), &[]);
        store.save().unwrap();
        // an id only in the key store is found and removed too
        keys.set("orphan", "sk-test-orphan").unwrap();
        assert_eq!(store.stored_value("orphan").as_deref(), Some("sk-test-orphan"));
        assert!(store.remove("p1").unwrap());
        assert!(store.remove("orphan").unwrap());
        assert!(!store.remove("p1").unwrap());
        assert_eq!(keys.get("p1").unwrap(), None);
        assert_eq!(keys.get("orphan").unwrap(), None);
        assert!(file_json(&path).get("p1").is_none());
    }

    #[test]
    fn key_store_errors_never_carry_secret_bytes() {
        let e = key_error(KeyError::BadEncoding(b"sk-test-123".to_vec()), "p1");
        assert!(!format!("{e:#}").contains("sk-test-123"));
    }

    #[test]
    fn a_value_left_in_the_key_store_says_why_it_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        std::fs::write(&path, r#"{"heabsy":{"value":"","hosts":[]},"plain":{"value":"v","hosts":[]}}"#).unwrap();
        // no key store in this process (unit tests never use the OS one)
        let store = SecretStore::load_with(path.clone(), None);
        let why = store.missing_reason("heabsy").unwrap();
        assert!(why.contains("OS key store"), "{why}");
        assert_eq!(store.missing_reason("plain"), None);
        assert_eq!(store.missing_reason("unknown"), None);
        // a key store that answers but has nothing for it
        let store = SecretStore::load_with(path, Some(mock()));
        let why = store.missing_reason("heabsy").unwrap();
        assert!(why.contains("has no value") && why.contains("ainum secrets set heabsy"), "{why}");
    }
}
