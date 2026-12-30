//! Which models of each provider this key can use, as `ainum providers check` found out: the marks the model
//! list shows (a red "unavailable", or none).
//!
//! The file is `model_availability.json` in the data folder, one JSON object in the app's own form (its
//! store `models.availability.v1`): `{"provider|model": {"a": "usable" | "blocked", "r": "why", "t": ms}}`.
//! Only a verdict that stays true for a while is kept (usable or blocked); a mark is believed for the app's
//! number of days (`gui.modelAvailabilityTrustDays`, 7 by default) and older ones are dropped when the
//! file is written. No key, request or answer is kept.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::{Value, json};

use crate::provider::Availability;
use crate::settings::Paths;

/// The app's default number of days a mark is believed.
pub const DEFAULT_TRUST_DAYS: u32 = 7;

const DAY_MS: i64 = 86_400_000;

/// What is known of one model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    /// A request was answered (true) or this key or plan cannot use the model (false).
    pub usable: bool,
    /// One short line on why it cannot be used; empty when usable.
    pub reason: String,
    /// When it was found (milliseconds since 1970).
    pub at: i64,
}

impl Mark {
    /// Whether the mark is still believed at [now] (milliseconds) for [trust_days] days.
    pub fn is_fresh(&self, now: i64, trust_days: u32) -> bool {
        now - self.at <= trust_days.max(1) as i64 * DAY_MS
    }
}

/// The marks file of [paths].
pub fn file(paths: &Paths) -> PathBuf {
    paths.data_dir.join("model_availability.json")
}

/// The time now in milliseconds since 1970.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// `provider|model`, the key of a mark.
pub fn key(provider: &str, model: &str) -> String {
    format!("{provider}|{model}")
}

/// Every mark in [text]; a damaged or older document gives what can be read, never an error.
pub fn decode(text: &str) -> BTreeMap<String, Mark> {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) else { return BTreeMap::new() };
    map.into_iter()
        .filter_map(|(k, v)| {
            if !k.contains('|') {
                return None;
            }
            let usable = match v.get("a").and_then(Value::as_str)? {
                "usable" => true,
                "blocked" => false,
                _ => return None,
            };
            let at = v.get("t").and_then(Value::as_i64)?;
            let reason = v.get("r").and_then(Value::as_str).unwrap_or_default().to_string();
            Some((k, Mark { usable, reason, at }))
        })
        .collect()
}

/// [marks] as the file holds them.
pub fn encode(marks: &BTreeMap<String, Mark>) -> String {
    let map: serde_json::Map<String, Value> = marks
        .iter()
        .map(|(k, m)| (k.clone(), json!({ "a": if m.usable { "usable" } else { "blocked" }, "r": m.reason, "t": m.at })))
        .collect();
    Value::Object(map).to_string()
}

/// The marks in [path] still believed at [now] (none when there is no file).
pub fn load(path: &Path, now: i64, trust_days: u32) -> BTreeMap<String, Mark> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    decode(&text).into_iter().filter(|(_, m)| m.is_fresh(now, trust_days)).collect()
}

/// Keeps what [found] (model, verdict, why) says of the models of [provider] in [path]: a usable or blocked
/// verdict replaces the model's mark, anything else (a failure that passes, or says nothing) changes nothing.
/// Marks older than [trust_days] go. Returns how many marks were written.
pub fn record(path: &Path, provider: &str, found: &[(String, Availability, String)], now: i64, trust_days: u32) -> Result<usize> {
    let mut marks = decode(&std::fs::read_to_string(path).unwrap_or_default());
    let mut written = 0;
    for (model, verdict, why) in found {
        let usable = match verdict {
            Availability::Usable => true,
            Availability::Blocked => false,
            _ => continue,
        };
        let reason = if usable { String::new() } else { why.clone() };
        marks.insert(key(provider, model), Mark { usable, reason, at: now });
        written += 1;
    }
    marks.retain(|_, m| m.is_fresh(now, trust_days));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, encode(&marks))?;
    Ok(written)
}

/// The app's number of days a mark is believed (`gui.modelAvailabilityTrustDays` of the user's file).
pub fn trust_days(paths: &Paths) -> u32 {
    crate::settings::read_toml(&paths.settings_file())
        .ok()
        .flatten()
        .and_then(|doc| doc.pointer("/gui/modelAvailabilityTrustDays").and_then(Value::as_u64))
        .map_or(DEFAULT_TRUST_DAYS, |d| d.clamp(1, 365) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apps_form_is_read_and_written_and_only_lasting_verdicts_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.json");
        // what the app writes, with an entry of a kind it never keeps and a damaged one
        std::fs::write(
            &path,
            r#"{"g|old":{"a":"blocked","r":"x","t":1000},"g|a":{"a":"usable","r":"","t":5000},"g|t":{"a":"temporary","t":5000},"bad":{"a":"usable","t":1}}"#,
        )
        .unwrap();
        let now = 5000 + DAY_MS;
        let found = vec![
            ("b".to_string(), Availability::Blocked, "No such model".to_string()),
            ("c".to_string(), Availability::Temporary, "Rate limited".to_string()),
            ("d".to_string(), Availability::Usable, "Usable".to_string()),
        ];
        assert_eq!(record(&path, "g", &found, now, 1).unwrap(), 2);
        let all = decode(&std::fs::read_to_string(&path).unwrap());
        let keys: Vec<&str> = all.keys().map(String::as_str).collect();
        assert_eq!(keys, ["g|a", "g|b", "g|d"], "the old one went, the temporary one was never kept");
        assert_eq!(all["g|b"], Mark { usable: false, reason: "No such model".into(), at: now });
        assert_eq!(all["g|d"].reason, "", "a usable model has no reason");
        // a mark older than the days it is believed is not shown
        assert_eq!(load(&path, now + DAY_MS + 1, 1).len(), 0);
        assert_eq!(load(&path, now, 7).len(), 3);
        assert!(decode("not json").is_empty());
        assert!(load(&dir.path().join("none.json"), now, 7).is_empty());
    }

    #[test]
    fn the_days_come_from_the_apps_setting() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        assert_eq!(trust_days(&paths), DEFAULT_TRUST_DAYS);
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.settings_file(), "[gui]\nmodelAvailabilityTrustDays = 30\n").unwrap();
        assert_eq!(trust_days(&paths), 30);
        assert_eq!(file(&paths), paths.data_dir.join("model_availability.json"));
    }
}
