//! How the owner's commands reach a running agent: a folder of small JSON files.
//!
//! `share owner approve`, `revoke`, `pause` and the screen are separate from the process that runs
//! `share owner serve` (and the agent keeps its own copy of the grants, on purpose). A command that
//! changes a grant leaves one file here; the agent applies the files in order and deletes them. When no
//! agent is running the files wait and are applied before the agent connects. A file holds a grant
//! (public data) and never a key or a token.

use std::path::Path;

use anyhow::{Context, Result};
use arce_base::collab::grant::Grant;
use arce_base::collab::protocol::GrantUpdate;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SpoolOp {
    /// The owner approved this grant: record it (the agent checks it against the owner's limits again).
    AddGrant {
        grant: Grant,
    },
    Update {
        grant_id: String,
        update: GrantUpdate,
    },
    Revoke {
        grant_id: String,
    },
}

/// Leaves [op] for the agent. File names sort in the order the ops were made.
pub fn push(dir: &Path, op: &SpoolOp) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("Can't create {}", dir.display()))?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let name = format!("{nanos:039}-{:08x}.json", rand::random::<u32>());
    super::write_private(&dir.join(name), serde_json::to_string(op)?.as_bytes())
}

/// Takes every waiting op, oldest first. A file that cannot be read is dropped (it is reported in
/// the second part of the result).
pub fn take_all(dir: &Path) -> (Vec<SpoolOp>, Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return (vec![], vec![]) };
    let mut files: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    let (mut ops, mut bad) = (vec![], vec![]);
    for f in files {
        match std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<SpoolOp>(&t).ok()) {
            Some(op) => ops.push(op),
            None => bad.push(f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
        }
        let _ = std::fs::remove_file(&f);
    }
    (ops, bad)
}

/// How many ops wait.
pub fn waiting(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|rd| rd.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")).count()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_come_out_in_the_order_they_went_in_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        for id in ["a", "b", "c"] {
            push(dir.path(), &SpoolOp::Revoke { grant_id: id.into() }).unwrap();
        }
        assert_eq!(waiting(dir.path()), 3);
        let (ops, bad) = take_all(dir.path());
        let ids: Vec<String> = ops
            .iter()
            .map(|o| match o {
                SpoolOp::Revoke { grant_id } => grant_id.clone(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert!(bad.is_empty());
        assert_eq!(take_all(dir.path()).0.len(), 0);
    }

    #[test]
    fn a_broken_file_is_reported_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x.json"), "{nope").unwrap();
        let (ops, bad) = take_all(dir.path());
        assert!(ops.is_empty());
        assert_eq!(bad, vec!["x.json"]);
        assert_eq!(waiting(dir.path()), 0);
    }
}
