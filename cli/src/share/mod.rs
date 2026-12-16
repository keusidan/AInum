//! Sharing model access without sharing the API key (the collaboration feature), as the terminal
//! programs use it. `arce` and `ainum` both reach it through `arce share ...`.
//!
//! The protocol and the rules (scopes, metering, signatures, the owner agent) are in
//! `arce_base::collab`; the relay is the `ainum-relay` crate. This module is the part that touches the
//! world: the secret store, the settings, the files, the sockets and the screen.
//!
//! * [`forms`]: approval forms (what an owner types), validated by the library, never clamped.
//! * [`relay_http`]: the HTTP calls to the relay.
//! * [`owner`]: the owner's commands (register, approve, revoke, ...).
//! * [`upstream`]: the owner's provider call and the key lookup (the key is read at call time only).
//! * [`owner_socket`]: the production WebSocket driver of the owner agent.
//! * [`serve`]: the long-running owner agent.
//! * [`guest`]: joining, status and leaving.
//! * [`cmd`]: the `share` subcommands.

pub mod cmd;
pub mod forms;
pub mod guest;
pub mod owner;
pub mod owner_socket;
pub mod relay_http;
pub mod serve;
pub mod spool;
pub mod upstream;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::settings::{Paths, ShareSettings};

/// The secret-store id of the owner's Ed25519 seed.
pub const OWNER_SEED_SECRET: &str = "share-owner-seed";
/// Providers made by `share join` start with this; they have no key field and cannot be shared on.
pub const SHARED_PROVIDER_PREFIX: &str = "shared-";

pub fn is_shared_provider(id: &str) -> bool {
    id.starts_with(SHARED_PROVIDER_PREFIX)
}

/// Where the sharing state lives (`share.state_dir`, default `<data dir>/share`).
#[derive(Clone, Debug)]
pub struct SharePaths {
    pub dir: PathBuf,
}

impl SharePaths {
    pub fn new(paths: &Paths, settings: &ShareSettings) -> SharePaths {
        SharePaths { dir: settings.state_dir(paths) }
    }

    pub fn detect(paths: &Paths) -> SharePaths {
        SharePaths::new(paths, &ShareSettings::load(paths))
    }

    pub fn owner_file(&self) -> PathBuf {
        self.dir.join("owner.json")
    }

    pub fn agent_state_file(&self) -> PathBuf {
        self.dir.join("owner-state.json")
    }

    pub fn lock_file(&self) -> PathBuf {
        self.dir.join("owner.lock")
    }

    pub fn spool_dir(&self) -> PathBuf {
        self.dir.join("spool")
    }

    pub fn guests_dir(&self) -> PathBuf {
        self.dir.join("guests")
    }

    pub fn guest_file(&self, owner_id: &str) -> PathBuf {
        self.guests_dir().join(format!("{owner_id}.json"))
    }
}

/// The owner's public identity. The seed (the private key) is only in the secret store.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OwnerIdentity {
    pub relay_url: String,
    pub owner_id: String,
    pub name: String,
    pub public_key: String,
    pub created_at: u64,
}

impl OwnerIdentity {
    pub fn load(paths: &SharePaths) -> Result<Option<OwnerIdentity>> {
        read_json(&paths.owner_file())
    }

    pub fn save(&self, paths: &SharePaths) -> Result<()> {
        write_private_json(&paths.owner_file(), self)
    }
}

/// Reads a JSON file; a missing file is `None`, an unreadable one is an error.
pub fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(serde_json::from_str(&text).with_context(|| format!("Can't read {}", path.display()))?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Can't read {}", path.display())),
    }
}

pub fn write_private_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    write_private(path, serde_json::to_string_pretty(value)?.as_bytes())
}

/// Atomic write with owner-only permissions (Unix).
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("Can't create {}", dir.display()))?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    write_file_private(&tmp, bytes).with_context(|| format!("Can't write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("Can't write {}", path.display()))?;
    Ok(())
}

#[cfg(unix)]
fn write_file_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(bytes)
}

#[cfg(not(unix))]
fn write_file_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

/// Unix seconds.
pub fn now_secs() -> u64 {
    use arce_base::collab::clock::{Clock, SystemClock};
    SystemClock.now()
}

/// The name shown to the other side when the user has not set one: the login name, else "ainum".
pub fn default_display_name() -> String {
    ["USER", "USERNAME", "LOGNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
        .map(|v| v.trim().chars().take(arce_base::collab::protocol::MAX_OWNER_NAME_CHARS).collect())
        .unwrap_or_else(|| "ainum".to_string())
}

/// `https://relay.example.com/` -> `https://relay.example.com`. Only http and https, no user name,
/// query or fragment.
pub fn normalize_relay_url(raw: &str) -> Result<String> {
    let u = url::Url::parse(raw.trim()).map_err(|_| anyhow::anyhow!("The relay address is not a URL: {}", raw.trim()))?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none_or(str::is_empty) {
        anyhow::bail!("The relay address must start with http:// or https://");
    }
    if !u.username().is_empty() || u.password().is_some() || u.query().is_some() || u.fragment().is_some() {
        anyhow::bail!("The relay address can't contain a user name, ? or #");
    }
    Ok(u.as_str().trim_end_matches('/').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_urls_are_checked_and_normalized() {
        assert_eq!(normalize_relay_url(" https://relay.example.com/ ").unwrap(), "https://relay.example.com");
        assert_eq!(normalize_relay_url("http://127.0.0.1:8787").unwrap(), "http://127.0.0.1:8787");
        assert!(normalize_relay_url("ftp://x.test").is_err());
        assert!(normalize_relay_url("https://user:pw@x.test").is_err());
        assert!(normalize_relay_url("https://x.test/?a=1").is_err());
        assert!(normalize_relay_url("not a url").is_err());
    }

    #[test]
    fn private_files_round_trip_and_are_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a/b.json");
        write_private_json(&f, &serde_json::json!({"x": 1})).unwrap();
        let v: serde_json::Value = read_json(&f).unwrap().unwrap();
        assert_eq!(v["x"], 1);
        assert!(read_json::<serde_json::Value>(&dir.path().join("none.json")).unwrap().is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
