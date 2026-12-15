//! The keys the app shares with the command line (`spec/vectors/cli_settings_shared.json`): the
//! command line's own `Settings` must read the vector's TOML into exactly the expected values, in the
//! file's usual layout and in the layout the app writes. The app's side is checked against the same
//! vector in `dart/test/ai/cli_settings_test.dart`.

use std::path::PathBuf;

use serde_json::Value;

use arce_base::settings_spec::{Settings, merge};

fn vector() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("spec").join("vectors").join("cli_settings_shared.json");
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("failed to parse {}: {e}", path.display()))
}

/// What the command line does with its settings file: the TOML over the defaults, then the type.
fn load(text: &str) -> Settings {
    let doc: toml::Value = toml::from_str(text).expect("the vector's TOML reads");
    let mut value = serde_json::to_value(Settings::default()).unwrap();
    merge(&mut value, serde_json::to_value(doc).unwrap());
    serde_json::from_value(value).expect("the vector's TOML fits the settings type")
}

/// Every key of `[expected]` has the same value in `[actual]` (a key `[actual]` has beyond them is
/// not looked at); lists must have the same length. Numbers compare as numbers (`1` == `1.0`).
fn assert_subset(expected: &Value, actual: &Value, path: &str) {
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => {
            for (k, v) in e {
                let got = a.get(k).unwrap_or(&Value::Null);
                assert_subset(v, got, &format!("{path}.{k}"));
            }
        }
        (Value::Array(e), Value::Array(a)) => {
            assert_eq!(e.len(), a.len(), "{path}: length");
            for (i, (ev, av)) in e.iter().zip(a).enumerate() {
                assert_subset(ev, av, &format!("{path}[{i}]"));
            }
        }
        (Value::Number(e), Value::Number(a)) => {
            assert_eq!(e.as_f64(), a.as_f64(), "{path}");
        }
        (e, a) => assert_eq!(e, a, "{path}"),
    }
}

fn check(settings: &Settings, expected: &Value, sorted_statuses: bool) {
    assert_eq!(settings.model, expected["model"].as_str().unwrap());
    assert_eq!(settings.fallback_enabled, expected["fallback_enabled"].as_bool().unwrap());
    let mut fallback = serde_json::to_value(&settings.fallback).unwrap();
    let mut want_fallback = expected["fallback"].clone();
    if sorted_statuses {
        for list in [&mut fallback, &mut want_fallback] {
            for rule in list.as_array_mut().unwrap() {
                let statuses = rule["statuses"].as_array_mut().unwrap();
                statuses.sort_by_key(|s| s.as_u64());
            }
        }
    }
    assert_subset(&want_fallback, &fallback, "fallback");
    assert_subset(&expected["providers"], &serde_json::to_value(&settings.providers).unwrap(), "providers");
    assert_subset(&expected["untouched"], &serde_json::to_value(settings).unwrap(), "settings");
}

#[test]
fn the_shared_keys_read_as_expected() {
    let v = vector();
    check(&load(v["toml"].as_str().unwrap()), &v["expected"], false);
}

#[test]
fn the_layout_the_app_writes_reads_the_same() {
    let v = vector();
    check(&load(v["toml_app_order"].as_str().unwrap()), &v["expected"], true);
}

#[test]
fn every_shared_field_of_a_provider_is_in_the_vector() {
    // a field added to the command line's provider or model must be added to the vector (and to the
    // app's mapping, or to the list of fields only the command line has)
    let v = vector();
    let router = &v["expected"]["providers"][0];
    let defaults = serde_json::to_value(arce_base::provider::ProviderConfig::default()).unwrap();
    for key in defaults.as_object().unwrap().keys() {
        assert!(router.get(key).is_some(), "the vector's provider lacks {key}");
    }
    let model = serde_json::to_value(arce_base::provider::ModelConfig::default()).unwrap();
    for key in model.as_object().unwrap().keys() {
        assert!(router["models"][0].get(key).is_some(), "the vector's model lacks {key}");
    }
    let thinking = serde_json::to_value(arce_base::provider::ThinkingConfig::default()).unwrap();
    for key in thinking.as_object().unwrap().keys() {
        assert!(router["models"][0]["thinking"].get(key).is_some(), "the vector's thinking lacks {key}");
    }
}
