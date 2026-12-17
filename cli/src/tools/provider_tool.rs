//! `add_provider`: a new OpenAI-compatible provider, proposed by the model. Nothing is saved until the user
//! approves it (the controller always asks: it is a [`ToolKind::Settings`] call), and it never carries an
//! API key: the user stores that afterwards.
//!
//! The provider goes into the user's `settings.toml` through the same in-place rewrite as every other
//! settings change ([`crate::settings::persist`], which keeps the comments and the layout), as one more
//! entry of `[[providers]]` with only the fields it sets.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::{Output, Prepared};
use crate::permissions::ToolKind;
use crate::provider::ProviderConfig;

pub const MAX_MODELS: usize = 20;
pub const MAX_NAME_CHARS: usize = 60;
pub const MAX_MODEL_ID_CHARS: usize = 200;

/// What the model proposed, checked.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderDraft {
    pub name: String,
    /// everything before `/chat/completions`
    pub base_url: String,
    pub models: Vec<String>,
    pub supports_tools: bool,
}

impl ProviderDraft {
    /// Checks the arguments the way the app does; Err is told to the model.
    pub fn parse(a: &Map<String, Value>) -> Result<ProviderDraft, String> {
        let name = a.get("name").and_then(Value::as_str).ok_or("name がありません")?;
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err("プロバイダの名前が空です".into());
        }
        if name.encode_utf16().count() > MAX_NAME_CHARS {
            return Err(format!("プロバイダの名前は{MAX_NAME_CHARS}文字までです"));
        }
        let raw = a.get("base_url").and_then(Value::as_str).ok_or("base_url がありません")?.trim();
        let url =
            url::Url::parse(raw).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| !h.is_empty()));
        let Some(url) = url else { return Err("base_url は http(s) のURLで指定してください".into()) };
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(
                "base_url にユーザー情報・クエリ・フラグメントは入れられません（APIキーは詳細設定の「APIキー」の欄に入れます）".into()
            );
        }
        let mut base_url = raw.trim_end_matches('/').to_string();
        // the app adds this itself; pasting the full endpoint is a common slip
        if let Some(b) = base_url.strip_suffix("/chat/completions") {
            base_url = b.to_string();
        }
        let list = a.get("models").and_then(Value::as_array).filter(|l| !l.is_empty()).ok_or("models が空です")?;
        let mut models: Vec<String> = vec![];
        for item in list {
            let id = item.as_str().ok_or("models の要素が文字列ではありません")?.trim();
            if id.is_empty() {
                return Err("models に空のモデル名があります".into());
            }
            if id.encode_utf16().count() > MAX_MODEL_ID_CHARS {
                return Err(format!("モデル名は{MAX_MODEL_ID_CHARS}文字までです"));
            }
            if !models.iter().any(|m| m == id) {
                models.push(id.to_string());
            }
        }
        if models.len() > MAX_MODELS {
            return Err(format!("一度に追加できるモデルは{MAX_MODELS}個までです"));
        }
        let supports_tools = match a.get("tools") {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s == "true",
            _ => true,
        };
        Ok(ProviderDraft { name, base_url, models, supports_tools })
    }

    /// What the approval card shows; the address is spelled out so the user sees where a key typed later goes.
    pub fn description(&self) -> String {
        format!(
            "プロバイダ「{}」を追加する（URL: {}、モデル: {}、ツール呼び出し: {}）",
            self.name,
            self.base_url,
            self.models.join("、"),
            if self.supports_tools { "あり" } else { "なし" }
        )
    }

    /// An id from the name, unique among [existing] (and never `local` or `demo`), as the app makes it.
    pub fn id_for(&self, existing: &[String]) -> String {
        let lower = self.name.to_lowercase();
        let stem: String = lower.chars().map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '-' }).collect();
        let stem = stem.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
        let base = if stem.is_empty() {
            "provider".to_string()
        } else {
            stem.chars().take(48).collect::<String>().trim_end_matches('-').to_string()
        };
        let taken = |id: &str| id == "local" || id == "demo" || existing.iter().any(|e| e == id);
        if !taken(&base) {
            return base;
        }
        (2..).map(|n| format!("{base}-{n}")).find(|c| !taken(c)).unwrap_or(base)
    }

    /// The entry written to `[[providers]]`: only what it sets.
    pub fn entry(&self, id: &str) -> Value {
        let mut v = json!({
            "id": id,
            "name": self.name,
            "base_url": self.base_url,
            "models": self.models.iter().map(|m| json!({"id": m, "name": m})).collect::<Vec<_>>(),
        });
        if !self.supports_tools {
            v["supports_tools"] = json!(false);
        }
        v
    }
}

/// The approval card and the screen line for [draft]: a settings change, which always asks.
pub fn prepare(draft: &ProviderDraft) -> Prepared {
    let mut p = Prepared::new(ToolKind::Settings, format!("{} ({})", draft.name, draft.base_url));
    p.title = format!("{}。追加しますか？（APIキーは追加後に入力します）", draft.description());
    p.detail =
        format!("name: {}\nbase_url: {}\nmodels: {}\ntools: {}", draft.name, draft.base_url, draft.models.join(", "), draft.supports_tools);
    p.subjects = vec![draft.base_url.clone()];
    p
}

/// The providers listed in the user's file as it is written ([`providers`] of the file's JSON).
fn written_providers(file: &Path) -> anyhow::Result<Vec<Value>> {
    let doc = crate::settings::read_toml(file)?.unwrap_or(Value::Null);
    Ok(doc.get("providers").and_then(Value::as_array).cloned().unwrap_or_default())
}

/// Adds [draft] to the user's settings file [file] after the user approved it; the id it got.
/// [also_taken] are ids in use elsewhere (a project's providers), which the new one must not take.
pub fn add(file: &Path, draft: &ProviderDraft, also_taken: &[String]) -> anyhow::Result<String> {
    let mut list = written_providers(file)?;
    let mut taken: Vec<String> = list.iter().filter_map(|p| p.get("id").and_then(Value::as_str).map(str::to_string)).collect();
    taken.extend(also_taken.iter().cloned());
    let id = draft.id_for(&taken);
    let entry = draft.entry(&id);
    let config: ProviderConfig = serde_json::from_value(entry.clone())?;
    if let Some(p) = config.problems().first() {
        anyhow::bail!("{p}");
    }
    list.push(entry);
    crate::settings::persist(file, "providers", Value::Array(list))?;
    Ok(id)
}

/// What the model is told after the user answered.
pub fn answer(draft: &ProviderDraft, result: Result<String, String>) -> Output {
    match result {
        Ok(id) => Output::ok(
            format!(
                "The user approved it and the provider \"{}\" (id={id}) was added with the models {}. It has no API key yet and is not in use. \
Tell the user to store the API key (`ainum secrets set {id}`, or the provider's API key field in the app's settings) and then pick it in the model menu.",
                draft.name,
                draft.models.join(", ")
            ),
            format!("added {id}"),
        ),
        Err(e) => Output::err(e),
    }
}

/// What the model is told when the user declined.
pub const DECLINED: &str = "The user declined to add the provider. Nothing was added. Do not propose it again unless they ask for it.";

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn drafts_are_checked_like_the_app_checks_them() {
        let d = ProviderDraft::parse(&args(
            json!({"name": "  My   Cloud ", "base_url": "https://api.example.com/v1/chat/completions/", "models": ["a", "b", "a"], "tools": false}),
        ))
        .unwrap();
        assert_eq!(
            d,
            ProviderDraft {
                name: "My Cloud".into(),
                base_url: "https://api.example.com/v1".into(),
                models: vec!["a".into(), "b".into()],
                supports_tools: false
            }
        );
        assert_eq!(
            d.description(),
            "プロバイダ「My Cloud」を追加する（URL: https://api.example.com/v1、モデル: a、b、ツール呼び出し: なし）"
        );
        for (bad, why) in [
            (json!({"base_url": "https://x", "models": ["a"]}), "name がありません"),
            (json!({"name": " ", "base_url": "https://x", "models": ["a"]}), "プロバイダの名前が空です"),
            (json!({"name": "n", "base_url": "ftp://x", "models": ["a"]}), "base_url は http(s) のURLで指定してください"),
            (json!({"name": "n", "base_url": "https://u:p@x/v1", "models": ["a"]}), "base_url にユーザー情報"),
            (json!({"name": "n", "base_url": "https://x/v1?key=1", "models": ["a"]}), "base_url にユーザー情報"),
            (json!({"name": "n", "base_url": "https://x", "models": []}), "models が空です"),
            (json!({"name": "n", "base_url": "https://x", "models": [" "]}), "models に空のモデル名があります"),
        ] {
            let e = ProviderDraft::parse(&args(bad)).unwrap_err();
            assert!(e.starts_with(why), "{e}");
        }
        let many: Vec<String> = (0..21).map(|i| format!("m{i}")).collect();
        assert!(ProviderDraft::parse(&args(json!({"name": "n", "base_url": "https://x", "models": many}))).is_err());
    }

    #[test]
    fn ids_are_made_from_the_name() {
        let d = ProviderDraft { name: "My Cloud!".into(), base_url: String::new(), models: vec![], supports_tools: true };
        assert_eq!(d.id_for(&[]), "my-cloud");
        assert_eq!(d.id_for(&["my-cloud".into(), "my-cloud-2".into()]), "my-cloud-3");
        let d = ProviderDraft { name: "日本語".into(), ..d };
        assert_eq!(d.id_for(&[]), "provider");
        let d = ProviderDraft { name: "Demo".into(), ..d };
        assert_eq!(d.id_for(&[]), "demo-2");
    }

    #[test]
    fn a_provider_is_added_to_the_file_keeping_what_a_person_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        std::fs::write(
            &file,
            "# my settings\nmodel = \"x|y\" # the one I use\n\n[[providers]]\n# the first one\nid = \"x\"\nbase_url = \"https://x.example/v1\"\n\n[gui]\ntheme = \"dark\"\n",
        )
        .unwrap();
        let d = ProviderDraft {
            name: "Example AI".into(),
            base_url: "https://api.example.ai/v1".into(),
            models: vec!["big".into()],
            supports_tools: false,
        };
        let id = add(&file, &d, &[]).unwrap();
        assert_eq!(id, "example-ai");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# my settings"), "{text}");
        assert!(text.contains("# the one I use"), "{text}");
        assert!(text.contains("# the first one"), "{text}");
        let v = crate::settings::read_toml(&file).unwrap().unwrap();
        let p = &v["providers"][1];
        assert_eq!(p["id"], "example-ai");
        assert_eq!(p["name"], "Example AI");
        assert_eq!(p["models"][0]["id"], "big");
        assert_eq!(p["supports_tools"], false);
        assert!(p.get("api_key_env").is_none());
        // the app's table stays last
        assert!(text.trim_end().ends_with("theme = \"dark\""), "{text}");
        // the same name again gets a new id
        assert_eq!(add(&file, &d, &[]).unwrap(), "example-ai-2");
        let out = answer(&d, Ok("example-ai".into()));
        assert!(out.content.contains("(id=example-ai) was added with the models big"));
    }
}
