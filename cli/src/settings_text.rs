//! Changing a settings file so that it reads as new values, without losing what a person wrote in it.
//!
//! The command line and the app both rewrite `settings.toml`. Writing the values out afresh would drop
//! the comments, the order of the keys and the quoting a person chose, so [`rewrite`] changes only the
//! parts whose values changed, in place. The app's own table ([`APP_TABLE`]) is kept last, below the
//! settings a person is more likely to edit by hand.

use anyhow::{Context, Result};
use serde_json::Value;
use toml_edit::{DocumentMut, Item, Table};

/// The table the app keeps its own settings in. It is written last in the file.
pub const APP_TABLE: &str = "gui";

/// [old] (the file's text, which may be empty) changed so that it reads as [new] (a TOML table as
/// JSON, without nulls). Keys and tables whose values did not change are kept exactly as written,
/// with their comments; a changed value keeps the comments around it.
pub fn rewrite(old: &str, new: &Value) -> Result<String> {
    let new = new.as_object().context("the settings must be a table")?;
    let mut doc: DocumentMut = old.parse().context("the settings file is not TOML")?;
    let gone: Vec<String> = doc.as_table().iter().map(|(k, _)| k.to_string()).filter(|k| !new.contains_key(k)).collect();
    for k in gone {
        doc.remove(&k);
    }
    let mut app: Option<Item> = None;
    for (key, value) in new {
        let fresh = item_of(key, value)?;
        if key == APP_TABLE {
            app = Some(fresh);
            continue;
        }
        match doc.get_mut(key) {
            Some(item) => merge(item, fresh),
            None => {
                doc.insert(key, fresh);
            }
        }
    }
    if let Some(fresh) = app {
        let last = doc.as_table().iter().last().is_some_and(|(k, _)| k == APP_TABLE);
        match doc.get_mut(APP_TABLE) {
            Some(item) if same(item, &fresh) && last => {}
            Some(item) => {
                // the table moves to the end with the comment above it
                let decor = match item {
                    Item::Table(t) => Some(t.decor().clone()),
                    _ => None,
                };
                doc.remove(APP_TABLE);
                let mut fresh = fresh;
                if let (Item::Table(t), Some(d)) = (&mut fresh, decor) {
                    *t.decor_mut() = d;
                }
                // a blank line above it, as above the other tables
                if let Item::Table(t) = &mut fresh {
                    let prefix = t.decor().prefix().and_then(|p| p.as_str()).unwrap_or("").to_string();
                    if !prefix.starts_with('\n') && !doc.as_table().is_empty() {
                        t.decor_mut().set_prefix(format!("\n{prefix}"));
                    }
                }
                doc.insert(APP_TABLE, fresh);
            }
            None => {
                doc.insert(APP_TABLE, fresh);
            }
        }
    }
    renumber(&mut doc);
    Ok(doc.to_string())
}

/// [current] (the file as it is now, if there is one) changed so that it reads as [text]. When the
/// file is not TOML, [text] replaces it as it is.
pub fn rewrite_text(current: Option<&str>, text: &str) -> Result<String> {
    let table: toml::Table = toml::from_str(text).context("not TOML")?;
    let value = serde_json::to_value(table)?;
    match current {
        Some(old) if old.parse::<DocumentMut>().is_ok() => rewrite(old, &value),
        Some(_) => Ok(text.to_string()),
        None => rewrite("", &value),
    }
}

/// `key = value` as a TOML item, written the way the `toml` crate writes it.
fn item_of(key: &str, value: &Value) -> Result<Item> {
    let mut one = serde_json::Map::new();
    one.insert(key.to_string(), value.clone());
    let table: toml::Table = serde_json::from_value(Value::Object(one)).with_context(|| format!("{key} cannot be written as TOML"))?;
    let text = toml::to_string(&table)?;
    let mut doc: DocumentMut = text.parse()?;
    doc.remove(key).context("the written value went missing")
}

/// The value of an item, to compare two items whatever their layout.
fn value_of(item: &Item) -> Option<toml::Value> {
    let mut doc = DocumentMut::new();
    doc.insert("v", item.clone());
    let mut table: toml::Table = toml::from_str(&doc.to_string()).ok()?;
    table.remove("v")
}

fn same(a: &Item, b: &Item) -> bool {
    value_of(a).is_some_and(|v| Some(v) == value_of(b))
}

/// Makes [old] read as [new], keeping [old]'s layout and comments where they still fit.
fn merge(old: &mut Item, new: Item) {
    if same(old, &new) {
        return;
    }
    match (old, new) {
        (Item::Table(o), Item::Table(n)) => merge_table(o, n),
        (Item::ArrayOfTables(o), Item::ArrayOfTables(n)) => {
            let count = n.len();
            for (i, t) in n.into_iter().enumerate() {
                match o.get_mut(i) {
                    Some(existing) => merge_table(existing, t),
                    None => o.push(t),
                }
            }
            while o.len() > count {
                o.remove(o.len() - 1);
            }
        }
        // written inline in the file: stays inline
        (Item::Value(o), Item::Table(n)) if o.is_inline_table() => set_value(o, toml_edit::Value::InlineTable(n.into_inline_table())),
        (Item::Value(o), Item::ArrayOfTables(n)) if o.is_array() => set_value(o, toml_edit::Value::Array(n.into_array())),
        (Item::Value(o), Item::Value(n)) => set_value(o, n),
        (old, new) => *old = new,
    }
}

/// Replaces a value, keeping the spaces and the comment around it.
fn set_value(old: &mut toml_edit::Value, new: toml_edit::Value) {
    let decor = old.decor().clone();
    *old = new;
    *old.decor_mut() = decor;
}

fn merge_table(old: &mut Table, new: Table) {
    let gone: Vec<String> = old.iter().map(|(k, _)| k.to_string()).filter(|k| !new.contains_key(k)).collect();
    for k in gone {
        old.remove(&k);
    }
    for (key, item) in new {
        match old.get_mut(&key) {
            Some(existing) => merge(existing, item),
            None => {
                old.insert(&key, item);
            }
        }
    }
}

/// Puts the tables in the order of the keys: each table right after its parent, so a table that was
/// replaced or added stays with the rest of its key.
fn renumber(doc: &mut DocumentMut) {
    let mut n = 1;
    for (_, item) in doc.as_table_mut().iter_mut() {
        number(item, &mut n);
    }
}

fn number(item: &mut Item, n: &mut isize) {
    match item {
        Item::Table(t) => number_table(t, n),
        Item::ArrayOfTables(a) => {
            for t in a.iter_mut() {
                number_table(t, n);
            }
        }
        _ => {}
    }
}

fn number_table(t: &mut Table, n: &mut isize) {
    t.set_position(Some(*n));
    *n += 1;
    for (_, item) in t.iter_mut() {
        number(item, n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn json_of(text: &str) -> Value {
        serde_json::to_value(toml::from_str::<toml::Table>(text).unwrap()).unwrap()
    }

    const FILE: &str = r#"# my settings
model = "groq|llama"  # the one I use

# the providers
[[providers]]
id = 'groq'
base_url = "https://api.groq.com/openai/v1"

[[providers.models]]
id = "llama"

[ui]
tui = true # full screen
"#;

    #[test]
    fn nothing_changed_keeps_the_text() {
        assert_eq!(rewrite(FILE, &json_of(FILE)).unwrap(), FILE);
    }

    #[test]
    fn a_changed_value_keeps_its_comments_and_everything_else() {
        let mut v = json_of(FILE);
        v["model"] = json!("groq|other");
        let out = rewrite(FILE, &v).unwrap();
        assert_eq!(out, FILE.replace("\"groq|llama\"", "\"groq|other\""));
    }

    #[test]
    fn the_app_table_is_added_last() {
        let mut v = json_of(FILE);
        v["gui"] = json!({"theme": "dark", "search": {"engine": "x"}});
        let out = rewrite(FILE, &v).unwrap();
        assert!(out.starts_with(FILE), "{out}");
        assert!(out.ends_with("[gui]\ntheme = \"dark\"\n\n[gui.search]\nengine = \"x\"\n"), "{out}");
        assert_eq!(json_of(&out), v);
    }

    #[test]
    fn an_app_table_above_the_rest_moves_to_the_end() {
        // as 2.1.0 wrote it: after the top-level keys, above the providers
        let (top, rest) = FILE.split_at(FILE.find("# the providers").unwrap());
        let file = format!("{top}[gui]\ntheme = 'light'\nwide = true\n\n{rest}");
        let mut v = json_of(&file);
        v["gui"] = json!({"theme": "dark"});
        let out = rewrite(&file, &v).unwrap();
        assert!(out.starts_with(FILE), "{out}");
        assert!(out.ends_with("full screen\n\n[gui]\ntheme = \"dark\"\n"), "{out}");
        assert_eq!(json_of(&out), v);
    }

    #[test]
    fn a_changed_provider_keeps_the_layout_of_the_rest() {
        let mut v = json_of(FILE);
        v["providers"][0]["base_url"] = json!("https://example.com/v1");
        v["providers"][0]["models"].as_array_mut().unwrap().push(json!({"id": "second"}));
        let out = rewrite(FILE, &v).unwrap();
        assert!(out.contains("# the providers\n[[providers]]\nid = 'groq'\nbase_url = \"https://example.com/v1\""), "{out}");
        assert!(out.contains("tui = true # full screen"), "{out}");
        assert_eq!(json_of(&out), v);
        // the models stay under their provider, before [ui]
        assert!(out.find("second").unwrap() < out.find("[ui]").unwrap(), "{out}");
    }

    #[test]
    fn keys_that_went_away_are_removed() {
        let mut v = json_of(FILE);
        v.as_object_mut().unwrap().remove("ui");
        v["providers"][0].as_object_mut().unwrap().remove("models");
        let out = rewrite(FILE, &v).unwrap();
        assert!(!out.contains("[ui]") && !out.contains("providers.models"), "{out}");
        assert_eq!(json_of(&out), v);
    }

    #[test]
    fn inline_tables_stay_inline() {
        let file = "limits = { max_tool_rounds = 5 }\n";
        let out = rewrite(file, &json!({"limits": {"max_tool_rounds": 9}})).unwrap();
        assert_eq!(out, "limits = { max_tool_rounds = 9 }\n");
    }

    #[test]
    fn a_new_text_is_written_into_the_file_as_it_is() {
        let new = FILE.replace("tui = true # full screen", "tui = false").replace('\'', "\"");
        let out = rewrite_text(Some(FILE), &new).unwrap();
        assert_eq!(out, FILE.replace("tui = true", "tui = false"));
        assert_eq!(rewrite_text(Some("[broken"), "model = \"a\"\n").unwrap(), "model = \"a\"\n");
    }

    #[test]
    fn an_empty_file_gets_the_values() {
        let v = json!({"model": "a|b", "gui": {"theme": "dark"}, "providers": [{"id": "x", "base_url": "http://h/v1"}]});
        let out = rewrite("", &v).unwrap();
        assert_eq!(json_of(&out), v);
        assert!(out.trim_end().ends_with("theme = \"dark\""), "{out}");
    }
}
