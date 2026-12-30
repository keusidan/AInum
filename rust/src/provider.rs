//! Providers (OpenAI-compatible endpoints), their models, how thinking is asked for, which failures
//! switch to another model, and what a failure means for the user.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// `provider|model`.
pub fn parse_ref(r: &str) -> Option<(&str, &str)> {
    let (p, m) = r.split_once('|')?;
    (!p.is_empty()).then_some((p, m))
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolMode {
    /// function calling when the provider supports it (the default), else the text form
    #[default]
    Auto,
    Native,
    /// `<tool_call>{json}</tool_call>` in the text; for servers without function calling
    Text,
}

/// Which endpoint a provider's turns go to.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderApi {
    /// `POST /chat/completions`, streamed (the default)
    #[default]
    ChatCompletions,
    /// `POST /responses` (the OpenAI Responses API), optionally in the background with polling
    Responses,
}

impl ProviderApi {
    fn is_default(&self) -> bool {
        *self == ProviderApi::ChatCompletions
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    /// The environment variable that holds the key; empty: `AINUM_SECRET_<ID>` (or the older `ARCE_SECRET_<ID>`) or secret storage.
    pub api_key_env: String,
    pub models: Vec<ModelConfig>,
    /// Extra headers (never a key: names that look like credentials are refused on load).
    pub headers: std::collections::BTreeMap<String, String>,
    /// Extra JSON fields merged into every request body (they win over generated ones).
    pub extra_body: Map<String, Value>,
    pub tool_mode: ToolMode,
    /// Whether the provider takes `tools` at all (false: the text form is used).
    pub supports_tools: bool,
    /// Send the same per-session cache key with every request of a conversation.
    pub prompt_cache: bool,
    pub prompt_cache_field: String,
    /// Ask for the usage at the end of the stream (`stream_options.include_usage`).
    pub stream_usage: bool,
    /// The endpoint the turns go to; the app keeps its choice in `[[gui_providers]]` (see [`merge_gui_providers`]).
    #[serde(skip_serializing_if = "ProviderApi::is_default")]
    pub api: ProviderApi,
    /// With [`ProviderApi::Responses`]: send `background: true` and poll `GET /responses/{id}` instead of
    /// keeping one connection open for the whole answer.
    #[serde(skip_serializing_if = "is_false")]
    pub background: bool,
    /// A provider made when the settings are loaded (see [`crate::cloudflare::split`]): the provider whose
    /// key it uses. Never read from or written to a file.
    #[serde(skip)]
    pub key_from: String,
    /// With [`Self::key_from`]: the part in front of its models' names (`openai/`), put on a model added to it.
    #[serde(skip)]
    pub split_prefix: String,
    /// With [`Self::key_from`]: the header the key goes in instead of `Authorization` (`cf-aig-authorization` for a
    /// provider the Cloudflare gateway reaches with a key stored in the gateway). The model is then sent without
    /// [`Self::split_prefix`].
    #[serde(skip)]
    pub key_header: String,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        ProviderConfig {
            id: String::new(),
            name: String::new(),
            base_url: String::new(),
            api_key_env: String::new(),
            models: vec![],
            headers: Default::default(),
            extra_body: Map::new(),
            tool_mode: ToolMode::Auto,
            supports_tools: true,
            prompt_cache: false,
            prompt_cache_field: "prompt_cache_key".into(),
            stream_usage: true,
            api: ProviderApi::ChatCompletions,
            background: false,
            key_from: String::new(),
            split_prefix: String::new(),
            key_header: String::new(),
        }
    }
}

impl ProviderConfig {
    /// The model name as this provider's endpoint takes it: without [`Self::split_prefix`] where the gateway
    /// routes the provider itself ([`Self::key_header`]), else [model] as it is.
    pub fn wire_model<'a>(&self, model: &'a str) -> &'a str {
        if self.key_header.is_empty() || self.split_prefix.is_empty() {
            return model;
        }
        model.strip_prefix(self.split_prefix.as_str()).unwrap_or(model)
    }

    /// Whether this provider was made from another when the settings were loaded.
    pub fn is_derived(&self) -> bool {
        !self.key_from.is_empty()
    }

    /// The id whose key this provider uses: its own, or the provider it was made from.
    pub fn key_id(&self) -> &str {
        if self.key_from.is_empty() { &self.id } else { &self.key_from }
    }

    pub fn label(&self) -> &str {
        if self.name.is_empty() { &self.id } else { &self.name }
    }

    pub fn model(&self, id: &str) -> Option<&ModelConfig> {
        self.models.iter().find(|m| m.id == id)
    }

    pub fn uses_native_tools(&self) -> bool {
        match self.tool_mode {
            ToolMode::Native => true,
            ToolMode::Text => false,
            ToolMode::Auto => self.supports_tools,
        }
    }

    /// Whether tools go to `[model]` as function calls: the model's own tool mode when it has one (the app
    /// keeps one per model), else the provider's. A model's `native` still needs a provider that takes tools,
    /// as in the app.
    pub fn uses_native_tools_for(&self, model: &str) -> bool {
        match self.model(model).and_then(|m| m.tool_mode) {
            None => self.uses_native_tools(),
            Some(ToolMode::Text) => false,
            Some(ToolMode::Native | ToolMode::Auto) => self.supports_tools,
        }
    }

    /// Whether this provider is Cloudflare's AI Gateway (see [`crate::cloudflare`]).
    pub fn is_cloudflare_gateway(&self) -> bool {
        crate::cloudflare::is_gateway(&self.base_url)
    }

    /// The header names that could carry a credential; they are not accepted in `headers`.
    pub fn sensitive_header(name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        n == "authorization"
            || n == "proxy-authorization"
            || n == "cookie"
            || n.contains("api-key")
            || n.contains("api_key")
            || n.contains("apikey")
            || n.contains("token")
            || n.contains("secret")
    }

    /// Problems of the configuration that make it unusable or unsafe.
    pub fn problems(&self) -> Vec<String> {
        let mut out = vec![];
        if self.id.is_empty() || !crate::secrets::valid_id(&self.id) {
            out.push(format!("provider id \"{}\" is not allowed (use lowercase letters, digits, - _ .)", self.id));
        }
        if url::Url::parse(&self.base_url).is_err() {
            out.push(format!("{}: base_url is not a URL", self.id));
        }
        if let Ok(u) = url::Url::parse(&self.base_url)
            && (!u.username().is_empty() || u.password().is_some() || u.query().is_some() || u.fragment().is_some())
        {
            out.push(format!("{}: do not put a user name, ? or # in base_url (store the key as a secret instead)", self.id));
        }
        for name in self.headers.keys() {
            if Self::sensitive_header(name) {
                out.push(format!("{}: header {name} may hold a secret, so it cannot go in headers", self.id));
            }
        }
        const RESERVED: [&str; 4] = ["model", "messages", "tools", "stream"];
        if self.prompt_cache
            && (RESERVED.contains(&self.prompt_cache_field.as_str())
                || !self.prompt_cache_field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        {
            out.push(format!("{}: prompt_cache_field \"{}\" is not allowed", self.id, self.prompt_cache_field));
        }
        out
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ModelConfig {
    pub id: String,
    pub name: String,
    /// Context window in tokens (0: unknown).
    pub context_tokens: u32,
    /// Longest reply the model can write (0: unknown).
    pub max_output_tokens: u32,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub max_tokens: Option<u32>,
    pub prompt: String,
    pub thinking: ThinkingConfig,
    /// The request's `service_tier` (`auto`, `default`, `flex`, `priority` …); empty sends none. `flex` is the
    /// cheaper, slower processing: on the Responses API it goes as `background: true` with
    /// `metadata.completion_window: flex`, as the app sends it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub service_tier: String,
    /// Whether the model takes images; None: guessed from its name ([`ModelConfig::supports_images`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    /// The model's own tool mode, over the provider's (the app keeps one per model).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_mode: Option<ToolMode>,
}

static RE_VISION_NAMES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"gpt-4o|gpt-4\.1|gpt-4-turbo|gpt-5|gemini|gemma-?3|llava|vision|pixtral|llama-?4|minicpm-v|internvl|molmo|qwen.*omni|(^|[-_/:.])vl([-_/:.]|$)",
    )
    .unwrap()
});

impl ModelConfig {
    pub fn is_flex(&self) -> bool {
        self.service_tier == "flex"
    }

    /// The tier word as it can go into a request (lower-case letters and `_`, at most 32), or empty.
    pub fn clean_tier(word: &str) -> String {
        let w = word.trim().to_lowercase();
        if !w.is_empty() && w.len() <= 32 && w.chars().all(|c| c.is_ascii_lowercase() || c == '_') { w } else { String::new() }
    }

    /// Whether the model takes images: what was set, else a guess from well-known model families (the app's guess).
    pub fn supports_images(&self) -> bool {
        self.vision.unwrap_or_else(|| RE_VISION_NAMES.is_match(&self.id.to_lowercase()))
    }

    /// Whether the model takes images, as the app decides it: what was set for it (by the user or the
    /// provider's own list), else what another listed model of the same family says ([`vision_evidence`]),
    /// else the guess from its name.
    pub fn takes_images(&self, provider: &ProviderConfig, all: &[ProviderConfig]) -> bool {
        self.vision.or_else(|| vision_evidence(provider, &self.id, all)).unwrap_or_else(|| self.supports_images())
    }

    /// Whether the thinking of the earlier replies goes back with the conversation (`reasoning_content`):
    /// as set, or by default only for DeepSeek and GLM models while the tools go as function calls.
    pub fn replays_reasoning(&self, native: bool) -> bool {
        match self.thinking.replay {
            ReasoningReplay::Always => true,
            ReasoningReplay::Never => false,
            ReasoningReplay::Auto => native && crate::model_hints::family_of(&self.id) != crate::model_hints::ModelFamily::Other,
        }
    }

    /// The model as it is sent to `[base_url]`: when the way thinking is sent was never chosen, the guessed
    /// one (see [`ThinkingConfig::inferred`]).
    pub fn with_inferred_thinking(&self, base_url: &str) -> ModelConfig {
        let mut m = self.clone();
        if let Some(format) = self.thinking.inferred(base_url, &self.id) {
            m.thinking.format = format;
        }
        m
    }
}

/// What the listed models say about whether model [id] of [provider] takes images, or None when nothing
/// does: its own entry, else the closest model of the same family in any provider's list (the same name, or
/// one name with a variant's suffix added to the other: `deepseek-ai/DeepSeek-V4.1-Flash` for
/// `deepseek-v4.1-flash-unc-fast`). A provider's own name for a model often says nothing about images, so
/// what another list says of its family is better evidence than the name.
pub fn vision_evidence(provider: &ProviderConfig, id: &str, all: &[ProviderConfig]) -> Option<bool> {
    if let Some(v) = provider.model(id).and_then(|m| m.vision) {
        return Some(v);
    }
    let target = vision_name(id);
    let mut best_score = 0usize;
    let mut best: Option<bool> = None;
    for p in std::iter::once(provider).chain(all.iter().filter(|p| p.id != provider.id)) {
        for m in &p.models {
            let Some(v) = m.vision else { continue };
            if p.id == provider.id && m.id == id {
                continue;
            }
            let score = family_score(&target, &vision_name(&m.id));
            if score == 0 || score < best_score {
                continue;
            }
            // the closest name wins; between two as close, a list that says images wins
            best = Some(if score > best_score { v } else { best == Some(true) || v });
            best_score = score;
        }
    }
    best
}

/// A model's own name for comparing families: the last part of its id, in lower case.
fn vision_name(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).trim().to_lowercase()
}

/// How close two names are as one family: the length of the shorter when they are the same or one is the
/// other with a suffix after `-`, `_`, `.` or `:`; 0 otherwise, and for names too short to tell anything.
fn family_score(a: &str, b: &str) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    if a == b {
        return 1 << 20;
    }
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    if short.chars().count() < 8 || !long.starts_with(short) {
        return 0;
    }
    if matches!(long[short.len()..].chars().next(), Some('-' | '_' | '.' | ':')) { short.len() } else { 0 }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingFormat {
    /// nothing is sent; the provider's default decides
    #[default]
    None,
    Deepseek,
    Zai,
    ChatTemplate,
    Openai,
    Openrouter,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingSwitch {
    /// follows the session's thinking switch and effort
    #[default]
    Auto,
    On,
    Off,
}

/// Whether the thinking of earlier replies goes back to the provider with the conversation.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningReplay {
    /// DeepSeek and GLM models, while the tools go as function calls
    #[default]
    Auto,
    Always,
    Never,
}

impl ReasoningReplay {
    fn is_default(&self) -> bool {
        *self == ReasoningReplay::Auto
    }
}

/// How thinking is asked of one model.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ThinkingConfig {
    pub format: ThinkingFormat,
    pub switch: ThinkingSwitch,
    /// `low`, `medium`, `high`, `max`, a number 1–100 (DeepSeek's budget), or empty (from the effort slider).
    pub effort: String,
    /// GLM's `clear_thinking`.
    pub clear_thinking: Option<bool>,
    /// The user chose `format` by hand (even `none`); while not, the format is guessed ([`ThinkingConfig::inferred`]).
    #[serde(skip_serializing_if = "is_false")]
    pub manual: bool,
    /// Whether earlier thinking is sent back (the app keeps it in `[[gui_providers]]`).
    #[serde(skip_serializing_if = "ReasoningReplay::is_default")]
    pub replay: ReasoningReplay,
}

impl ThinkingConfig {
    /// The effort word for `[level]` (0..1) when none was written: below .5 low, below .85 high, else max.
    pub fn effort_for(&self, level: f64) -> String {
        if !self.effort.trim().is_empty() {
            return self.effort.trim().to_lowercase();
        }
        if level < 0.35 {
            "low".into()
        } else if level < 0.5 {
            "medium".into()
        } else if level < 0.85 {
            "high".into()
        } else {
            "max".into()
        }
    }

    /// Whether thinking is on for a request, given the session switch.
    pub fn is_on(&self, session_on: bool, level: f64) -> bool {
        match self.switch {
            ThinkingSwitch::On => true,
            ThinkingSwitch::Off => false,
            ThinkingSwitch::Auto => session_on && level >= 0.25,
        }
    }

    /// The effort as it goes into a request: a typed number stays a number (1–100, DeepSeek's budget), a typed
    /// word stays a word, and an empty one comes from the slider (see [`ThinkingConfig::effort_for`]).
    pub fn effort_value(&self, level: f64) -> Value {
        let typed = self.effort.trim().to_lowercase();
        if let Ok(n) = typed.parse::<i64>() {
            return json!(n.clamp(1, 100));
        }
        json!(self.effort_for(level))
    }

    /// `low` / `medium` / `high` for the forms that know only those: `max` is `high`, a number is cut into thirds.
    fn three_levels(effort: &Value) -> Value {
        if let Some(n) = effort.as_i64() {
            return json!(if n <= 33 {
                "low"
            } else if n <= 66 {
                "medium"
            } else {
                "high"
            });
        }
        match effort.as_str() {
            Some("max") => json!("high"),
            _ => effort.clone(),
        }
    }

    /// The fields to add to the request body.
    pub fn body_fields(&self, session_on: bool, level: f64) -> Map<String, Value> {
        let on = self.is_on(session_on, level);
        let effort = self.effort_value(level);
        let mut m = Map::new();
        let kind = if on { "enabled" } else { "disabled" };
        match self.format {
            ThinkingFormat::None => {}
            ThinkingFormat::Deepseek => {
                m.insert("thinking".into(), json!({ "type": kind }));
                if on {
                    m.insert("reasoning_effort".into(), effort);
                }
            }
            ThinkingFormat::Zai => {
                let mut t = Map::new();
                t.insert("type".into(), json!(kind));
                if let Some(c) = self.clear_thinking {
                    t.insert("clear_thinking".into(), json!(c));
                }
                m.insert("thinking".into(), Value::Object(t));
                if on {
                    m.insert("reasoning_effort".into(), effort);
                }
            }
            ThinkingFormat::ChatTemplate => {
                // each model's template reads the switch it knows; one it does not know is ignored
                let mut k = Map::new();
                k.insert("thinking".into(), json!(on));
                k.insert("enable_thinking".into(), json!(on));
                k.insert("thinking_mode".into(), json!(if on { "thinking" } else { "chat" }));
                if on {
                    k.insert("reasoning_effort".into(), effort);
                }
                if let Some(c) = self.clear_thinking {
                    k.insert("clear_thinking".into(), json!(c));
                }
                m.insert("chat_template_kwargs".into(), Value::Object(k));
            }
            ThinkingFormat::Openai => {
                if on {
                    let e = if effort == json!("max") { json!("high") } else { effort };
                    m.insert("reasoning_effort".into(), e);
                }
            }
            ThinkingFormat::Openrouter => {
                if on {
                    m.insert("reasoning".into(), json!({ "effort": Self::three_levels(&effort) }));
                } else {
                    m.insert("reasoning".into(), json!({ "enabled": false }));
                }
            }
        }
        m
    }

    /// The format that suits a provider's address, for the hosts whose request shape is known; None when the
    /// address says nothing.
    pub fn format_for_host(base_url: &str) -> Option<ThinkingFormat> {
        let host = url::Url::parse(base_url.trim()).ok()?.host_str()?.to_lowercase();
        if host.contains("openrouter") {
            Some(ThinkingFormat::Openrouter)
        } else if host.ends_with("deepseek.com") {
            Some(ThinkingFormat::Deepseek)
        } else if host.ends_with("z.ai") || host.ends_with("bigmodel.cn") {
            Some(ThinkingFormat::Zai)
        } else if host.ends_with("openai.com") {
            Some(ThinkingFormat::Openai)
        } else if host.contains("deepinfra") || host.contains("together") || host.contains("fireworks") {
            Some(ThinkingFormat::ChatTemplate)
        } else {
            None
        }
    }

    /// The format for a model by its name: DeepSeek and GLM models, by the maker's API for a bare name and by
    /// the chat template for a Hugging Face name (`zai-org/GLM-5.3`).
    pub fn format_for_model(model_id: &str) -> Option<ThinkingFormat> {
        let hub = model_id.contains('/');
        match crate::model_hints::family_of(model_id) {
            crate::model_hints::ModelFamily::Deepseek => Some(if hub { ThinkingFormat::ChatTemplate } else { ThinkingFormat::Deepseek }),
            crate::model_hints::ModelFamily::Glm => Some(if hub { ThinkingFormat::ChatTemplate } else { ThinkingFormat::Zai }),
            crate::model_hints::ModelFamily::Other => None,
        }
    }

    /// The guessed format for a model whose way of sending thinking was never chosen (not `manual` and
    /// `none`): the provider's address first, then the model's name, as the app guesses. The app also reads
    /// the public models.dev catalog in between; that step is not taken here. None: keep it as it is.
    pub fn inferred(&self, base_url: &str, model_id: &str) -> Option<ThinkingFormat> {
        if self.manual || self.format != ThinkingFormat::None {
            return None;
        }
        Self::format_for_host(base_url).or_else(|| Self::format_for_model(model_id))
    }
}

/// Lays the app's own fields of each provider (the list `gui_providers` of the user's settings file, which
/// the app writes and only it reads) onto `[providers]` (the `providers` list of the same file, as JSON before
/// it is read into [`ProviderConfig`]), matched by provider id and model id.
///
/// Only what the app keeps nowhere else is taken, and only where the provider's own table does not set it:
/// the endpoint (`api`), `background`, and each model's `service_tier`, `vision`, the thinking `replay`, and
/// its tool style when the app's models do not all share one (a shared one is already the provider's
/// `tool_mode`). Anything else in `gui_providers` is the app's and is left alone; values that do not fit are
/// skipped.
pub fn merge_gui_providers(providers: &mut Value, gui_providers: &Value) {
    let (Some(list), Some(gui)) = (providers.as_array_mut(), gui_providers.as_array()) else { return };
    for p in list.iter_mut() {
        let Some(id) = p.get("id").and_then(Value::as_str).map(str::to_string) else { continue };
        let Some(g) = gui.iter().find(|g| g.get("id").and_then(Value::as_str) == Some(id.as_str())) else { continue };
        let Some(table) = p.as_object_mut() else { continue };
        if !table.contains_key("api") {
            match g.get("api").and_then(Value::as_str) {
                Some("responses") => {
                    table.insert("api".into(), json!("responses"));
                }
                Some("chatCompletions") => {
                    table.insert("api".into(), json!("chat_completions"));
                }
                _ => {}
            }
        }
        if !table.contains_key("background")
            && let Some(b) = g.get("background").and_then(Value::as_bool)
        {
            table.insert("background".into(), json!(b));
        }
        let gui_models: Vec<&Value> = g.get("models").and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default();
        let style = |m: &Value| m.get("toolStyle").and_then(Value::as_str).unwrap_or("auto").to_string();
        let per_model_style = gui_models.windows(2).any(|w| style(w[0]) != style(w[1]));
        let Some(models) = table.get_mut("models").and_then(Value::as_array_mut) else { continue };
        for m in models.iter_mut() {
            let Some(mid) = m.get("id").and_then(Value::as_str).map(str::to_string) else { continue };
            let Some(gm) = gui_models.iter().find(|gm| gm.get("id").and_then(Value::as_str) == Some(mid.as_str())) else { continue };
            let Some(mt) = m.as_object_mut() else { continue };
            if !mt.contains_key("service_tier") {
                let tier = ModelConfig::clean_tier(gm.get("serviceTier").and_then(Value::as_str).unwrap_or(""));
                if !tier.is_empty() {
                    mt.insert("service_tier".into(), json!(tier));
                }
            }
            if !mt.contains_key("vision")
                && let Some(v) = gm.get("vision").and_then(Value::as_bool)
            {
                mt.insert("vision".into(), json!(v));
            }
            if per_model_style && !mt.contains_key("tool_mode") {
                let word = match style(gm).as_str() {
                    "native" => "native",
                    "text" => "text",
                    _ => "auto",
                };
                mt.insert("tool_mode".into(), json!(word));
            }
            if let Some(replay) = gm.get("thinking").and_then(|t| t.get("replay")).and_then(Value::as_str)
                && matches!(replay, "always" | "never")
            {
                let thinking = mt.entry("thinking").or_insert_with(|| json!({}));
                if let Some(t) = thinking.as_object_mut()
                    && !t.contains_key("replay")
                {
                    t.insert("replay".into(), json!(replay));
                }
            }
        }
    }
}

/// Every model of `[providers]` with the guessed way of sending thinking where none was chosen (see
/// [`ThinkingConfig::inferred`]), as the app sends them.
pub fn infer_thinking(providers: &mut [ProviderConfig]) {
    for p in providers.iter_mut() {
        for m in p.models.iter_mut() {
            if let Some(format) = m.thinking.inferred(&p.base_url, &m.id) {
                m.thinking.format = format;
            }
        }
    }
}

/// "When this model cannot be used, use these instead."
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FallbackRule {
    /// `provider|model`, `provider|*` or `*`.
    pub from: String,
    pub targets: Vec<String>,
    /// HTTP statuses that start the fallback; empty: the default set.
    pub statuses: Vec<u16>,
}

impl FallbackRule {
    pub fn specificity(&self) -> u8 {
        if self.from == "*" {
            0
        } else if self.from.ends_with("|*") {
            1
        } else {
            2
        }
    }

    pub fn covers(&self, provider: &str, model: &str) -> bool {
        if self.from == "*" {
            return true;
        }
        match parse_ref(&self.from) {
            Some((p, m)) => p == provider && (m == "*" || m == model),
            None => false,
        }
    }

    /// Whether a failure with `[status]` (None: no connection) starts this rule.
    pub fn triggers(&self, status: Option<u16>) -> bool {
        match status {
            None => true,
            Some(s) if self.statuses.is_empty() => DEFAULT_FALLBACK_STATUSES.contains(&s) || s >= 500,
            Some(s) => self.statuses.contains(&s),
        }
    }
}

pub const DEFAULT_FALLBACK_STATUSES: [u16; 5] = [401, 403, 404, 408, 429];

/// The models to try after `[provider|model]` failed with `[status]`, in order, most specific rule first.
pub fn fallback_targets(rules: &[FallbackRule], provider: &str, model: &str, status: Option<u16>) -> Vec<String> {
    let mut matching: Vec<&FallbackRule> = rules.iter().filter(|r| r.covers(provider, model) && r.triggers(status)).collect();
    matching.sort_by_key(|r| std::cmp::Reverse(r.specificity()));
    let me = format!("{provider}|{model}");
    let mut out: Vec<String> = vec![];
    for r in matching {
        for t in &r.targets {
            if parse_ref(t).is_some() && *t != me && !out.contains(t) {
                out.push(t.clone());
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Usable,
    Blocked,
    Temporary,
    KeyRejected,
    Unknown,
}

static RE_KEY_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"api[ _-]?key (is )?(not valid|invalid|missing|expired)|api_key_invalid|invalid[ _-]?api[ _-]?key|incorrect api key|invalid_api_key|authentication|unauthenticated|unauthorized|invalid (bearer )?token|no auth",
    )
    .unwrap()
});
static RE_PLAN_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"billing|paid plan|paid tier|upgrade|payment|credit|insufficient[ _]funds|insufficient_quota|not enabled|isn.t enabled|requires? (a )?(paid|pro|premium)",
    )
    .unwrap()
});
static RE_MODEL_WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"model|models/").unwrap());
static RE_LIMIT_ZERO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"limit:\s*0\b|"limit":\s*0\b|limit of 0\b"#).unwrap());
static RE_INSUFFICIENT_FUNDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"insufficient (credits|balance|funds)").unwrap());
static RE_FREE_NOT_AVAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"not (available|supported|allowed)|isn.t available|only available|requires? (a )?paid").unwrap());
static RE_DAILY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"per[ _-]?day|daily").unwrap());
static RE_PERMISSION_DENIED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"permission|not allowed|forbidden|access|not authorized|denied|region|country|territory").unwrap());
static RE_MODEL_NOT_FOUND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(model|models/[\w.\-:]+)[^.]{0,80}(not found|does not exist|not supported|unsupported|is not available|isn.t available|no longer available|deprecated|decommissioned|not enabled|not a valid model)",
    )
    .unwrap()
});
static RE_MODEL_INVALID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(invalid|unknown|unsupported) model").unwrap());
static RE_NOT_AVAILABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"not (available|supported|allowed)").unwrap());

/// What a failed request says about the model, with a short reason.
pub fn classify(status: Option<u16>, body: &str) -> (Availability, String) {
    use Availability::*;
    let Some(status) = status else { return (Temporary, "Could not connect".into()) };
    if (200..300).contains(&status) {
        return (Usable, "Usable".into());
    }
    let text = body.to_lowercase();
    let has = |p: &str| text.contains(p);
    let key_words = RE_KEY_WORDS.is_match(&text);
    if status == 401 || ((status == 400 || status == 403) && key_words) {
        return (KeyRejected, "The API key was not accepted".into());
    }
    let free_tier = has("free tier") || has("free_tier") || has("free plan");
    let plan_words = RE_PLAN_WORDS.is_match(&text);
    let model_words = RE_MODEL_WORDS.is_match(&text);
    match status {
        402 => (Blocked, "Not enough balance (credits)".into()),
        429 => {
            if RE_LIMIT_ZERO.is_match(&text) {
                (Blocked, "This key (free tier) has a zero allowance for this model".into())
            } else if has("insufficient_quota") || RE_INSUFFICIENT_FUNDS.is_match(&text) {
                (Blocked, "The allowance (credits) is used up. Check your plan or billing".into())
            } else if free_tier && RE_FREE_NOT_AVAIL.is_match(&text) {
                (Blocked, "This model is not available on the free tier".into())
            } else if RE_DAILY.is_match(&text) {
                (Temporary, "Daily rate limit reached (resets tomorrow)".into())
            } else {
                (Temporary, "Rate limited (try again shortly)".into())
            }
        }
        403 => {
            if plan_words || free_tier || RE_PERMISSION_DENIED.is_match(&text) {
                let why = if free_tier {
                    "This model is not available on the free tier"
                } else if plan_words {
                    "Not available with this key (plan): billing or activation is needed"
                } else {
                    "This key has no permission to use this model"
                };
                (Blocked, why.into())
            } else {
                (Unknown, "Refused (HTTP 403)".into())
            }
        }
        404 => {
            if model_words || has("no endpoints") {
                (Blocked, "This model is not offered by this provider or key (or is no longer available)".into())
            } else {
                (Unknown, "Endpoint not found (check the URL)".into())
            }
        }
        400 | 422 => {
            if RE_MODEL_NOT_FOUND.is_match(&text) || RE_MODEL_INVALID.is_match(&text) {
                (Blocked, "This model cannot be used (the provider did not accept it)".into())
            } else if free_tier && RE_NOT_AVAILABLE.is_match(&text) {
                (Blocked, "This model is not available on the free tier".into())
            } else {
                (Unknown, format!("The request did not fit this model (HTTP {status})"))
            }
        }
        408 => (Temporary, "Timed out".into()),
        s if s >= 500 => (Temporary, format!("The provider failed on its side (HTTP {s}). Try again later")),
        s => (Unknown, format!("Failed (HTTP {s})")),
    }
}

/// The provider's own words from an error body (`error.message`, also inside a list), cut to `[max]`.
pub fn provider_message(body: &str, max: usize) -> Option<String> {
    let mut v: Value = serde_json::from_str(body).ok()?;
    if let Value::Array(a) = &v
        && let Some(first) = a.first()
    {
        v = first.clone();
    }
    let text = match v.get("error") {
        Some(Value::Object(e)) => e.get("message").and_then(Value::as_str),
        Some(Value::String(s)) => Some(s.as_str()),
        // Cloudflare's API answers `{"errors":[{"message":…}]}`
        _ => v.get("message").and_then(Value::as_str).or_else(|| {
            v.get("errors").and_then(Value::as_array).and_then(|a| a.first()).and_then(|e| e.get("message")).and_then(Value::as_str)
        }),
    }?;
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    Some(if flat.chars().count() <= max { flat } else { format!("{}…", flat.chars().take(max).collect::<String>()) })
}

/// Whether a key sent to `[url]` would travel in the clear (http to a host outside the house).
pub fn sends_secrets_in_the_clear(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url.trim()) else { return false };
    if u.scheme() != "http" {
        return false;
    }
    let Some(host) = u.host_str() else { return false };
    let raw = host.trim_start_matches('[').trim_end_matches(']');
    let Some(h) = crate::secrets::hosts::normalize(raw) else { return false };
    if h == "localhost" || h.ends_with(".local") || h.ends_with(".lan") || h.ends_with(".home.arpa") {
        return false;
    }
    !crate::secrets::hosts::is_private(&h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_prefers_specific_rules_and_skips_itself() {
        let rules = vec![
            FallbackRule { from: "*".into(), targets: vec!["c|z".into()], statuses: vec![] },
            FallbackRule { from: "a|*".into(), targets: vec!["b|y".into(), "a|x".into()], statuses: vec![] },
            FallbackRule { from: "a|x".into(), targets: vec!["d|w".into()], statuses: vec![429] },
        ];
        assert_eq!(fallback_targets(&rules, "a", "x", Some(429)), vec!["d|w", "b|y", "c|z"]);
        assert_eq!(fallback_targets(&rules, "a", "x", Some(403)), vec!["b|y", "c|z"]);
        assert!(fallback_targets(&rules, "a", "x", Some(400)).is_empty());
        assert_eq!(fallback_targets(&rules, "a", "x", None).len(), 3);
        assert_eq!(fallback_targets(&rules, "q", "x", Some(503)), vec!["c|z"]);
    }

    #[test]
    fn classify_tells_plan_from_rate_limit() {
        assert_eq!(classify(Some(429), r#"{"error":{"message":"Quota exceeded ... limit: 0"}}"#).0, Availability::Blocked);
        assert_eq!(classify(Some(429), "You exceeded your current quota, please retry").0, Availability::Temporary);
        assert_eq!(classify(Some(429), r#"{"error":{"code":"insufficient_quota"}}"#).0, Availability::Blocked);
        assert_eq!(classify(Some(401), "").0, Availability::KeyRejected);
        assert_eq!(classify(Some(404), "model foo not found").0, Availability::Blocked);
        assert_eq!(classify(Some(404), "").0, Availability::Unknown);
        assert_eq!(classify(Some(503), "").0, Availability::Temporary);
        assert_eq!(classify(None, "").0, Availability::Temporary);
    }

    #[test]
    fn provider_message_reads_lists_and_objects() {
        assert_eq!(provider_message(r#"[{"error":{"message":"bad  thing"}}]"#, 50).unwrap(), "bad thing");
        assert_eq!(provider_message(r#"{"error":"nope"}"#, 50).unwrap(), "nope");
        assert!(provider_message("not json", 50).is_none());
        // Cloudflare's API wraps it in a list of errors; the hint after the first words must survive
        let cf = r#"{"errors":[{"message":"Model not found: custom-x/m. Did you mean \"custom-x/M\"?","code":2003}],"success":false}"#;
        assert_eq!(provider_message(cf, 300).unwrap(), "Model not found: custom-x/m. Did you mean \"custom-x/M\"?");
        assert!(provider_message(r#"{"errors":[]}"#, 50).is_none());
    }

    #[test]
    fn thinking_fields_follow_the_format() {
        let c = ThinkingConfig { format: ThinkingFormat::Deepseek, ..Default::default() };
        let on = c.body_fields(true, 0.9);
        assert_eq!(on["thinking"]["type"], "enabled");
        assert_eq!(on["reasoning_effort"], "max");
        let off = c.body_fields(false, 0.9);
        assert_eq!(off["thinking"]["type"], "disabled");
        assert!(!off.contains_key("reasoning_effort"));
        let o = ThinkingConfig { format: ThinkingFormat::Openai, ..Default::default() }.body_fields(true, 0.9);
        assert_eq!(o["reasoning_effort"], "high");
        let r = ThinkingConfig { format: ThinkingFormat::Openrouter, ..Default::default() }.body_fields(false, 0.5);
        assert_eq!(r["reasoning"]["enabled"], false);
        assert!(ThinkingConfig::default().body_fields(true, 1.0).is_empty());
    }

    #[test]
    fn provider_problems_catch_keys_in_the_wrong_place() {
        let mut p = ProviderConfig { id: "x".into(), base_url: "https://u:p@api.test/v1".into(), ..Default::default() };
        p.headers.insert("X-Api-Key".into(), "v".into());
        let probs = p.problems();
        assert_eq!(probs.len(), 2, "{probs:?}");
    }

    #[test]
    fn clear_text_warning_skips_the_house() {
        assert!(sends_secrets_in_the_clear("http://api.example.com/v1"));
        assert!(sends_secrets_in_the_clear("http://fc.example.com/v1"));
        assert!(sends_secrets_in_the_clear("http://42.be/v1"));
        assert!(!sends_secrets_in_the_clear("http://127.0.0.1:8080/v1"));
        assert!(!sends_secrets_in_the_clear("http://localhost./v1"));
        assert!(!sends_secrets_in_the_clear("http://nas.local./v1"));
        assert!(!sends_secrets_in_the_clear("http://nas.home.arpa./v1"));
        assert!(!sends_secrets_in_the_clear("http://[64:ff9b::127.0.0.1]/v1"));
        assert!(!sends_secrets_in_the_clear("https://api.example.com/v1"));
    }

    #[test]
    fn efforts_keep_numbers_and_fit_each_form() {
        let num = |format, effort: &str| ThinkingConfig { format, effort: effort.into(), ..Default::default() };
        let d = num(ThinkingFormat::Deepseek, "250").body_fields(true, 0.9);
        assert_eq!(d["reasoning_effort"], 100);
        let t = num(ThinkingFormat::ChatTemplate, "").body_fields(true, 0.3);
        assert_eq!(t["chat_template_kwargs"]["thinking_mode"], "thinking");
        assert_eq!(t["chat_template_kwargs"]["reasoning_effort"], "low");
        let t = num(ThinkingFormat::ChatTemplate, "").body_fields(false, 0.9);
        assert_eq!(t["chat_template_kwargs"]["thinking_mode"], "chat");
        assert_eq!(t["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(num(ThinkingFormat::Openrouter, "max").body_fields(true, 0.9)["reasoning"]["effort"], "high");
        assert_eq!(num(ThinkingFormat::Openrouter, "50").body_fields(true, 0.9)["reasoning"]["effort"], "medium");
        assert_eq!(num(ThinkingFormat::Openrouter, "10").body_fields(true, 0.9)["reasoning"]["effort"], "low");
        assert_eq!(num(ThinkingFormat::Openai, "medium").body_fields(true, 0.9)["reasoning_effort"], "medium");
    }

    #[test]
    fn the_thinking_form_is_guessed_until_chosen() {
        let auto = ThinkingConfig::default();
        assert_eq!(auto.inferred("https://openrouter.ai/api/v1", "deepseek-chat"), Some(ThinkingFormat::Openrouter));
        assert_eq!(auto.inferred("https://api.deepseek.com", "x"), Some(ThinkingFormat::Deepseek));
        assert_eq!(auto.inferred("https://open.bigmodel.cn/api/paas/v4", "x"), Some(ThinkingFormat::Zai));
        assert_eq!(auto.inferred("http://127.0.0.1:8080/v1", "glm-5"), Some(ThinkingFormat::Zai));
        assert_eq!(auto.inferred("http://127.0.0.1:8080/v1", "zai-org/GLM-5.3"), Some(ThinkingFormat::ChatTemplate));
        assert_eq!(auto.inferred("http://127.0.0.1:8080/v1", "llama-3"), None);
        let chosen = ThinkingConfig { manual: true, ..Default::default() };
        assert_eq!(chosen.inferred("https://api.deepseek.com", "deepseek-chat"), None);
        let set = ThinkingConfig { format: ThinkingFormat::Openai, ..Default::default() };
        assert_eq!(set.inferred("https://api.deepseek.com", "deepseek-chat"), None);
        let mut ps = vec![ProviderConfig {
            base_url: "https://api.deepseek.com".into(),
            models: vec![ModelConfig { id: "deepseek-chat".into(), ..Default::default() }],
            ..Default::default()
        }];
        infer_thinking(&mut ps);
        assert_eq!(ps[0].models[0].thinking.format, ThinkingFormat::Deepseek);
    }

    #[test]
    fn model_settings_from_the_app() {
        let m = |id: &str| ModelConfig { id: id.into(), ..Default::default() };
        assert!(m("gpt-4o-mini").supports_images());
        assert!(m("Qwen2.5-VL-7B").supports_images());
        assert!(!m("deepseek-chat").supports_images());
        assert!(!ModelConfig { vision: Some(false), ..m("gpt-4o") }.supports_images());
        assert!(m("deepseek-v4").replays_reasoning(true));
        assert!(!m("deepseek-v4").replays_reasoning(false));
        assert!(!m("llama").replays_reasoning(true));
        let always = ModelConfig { thinking: ThinkingConfig { replay: ReasoningReplay::Always, ..Default::default() }, ..m("llama") };
        assert!(always.replays_reasoning(false));
        assert_eq!(ModelConfig::clean_tier(" Flex "), "flex");
        assert_eq!(ModelConfig::clean_tier("priority; drop"), "");
        let mut p =
            ProviderConfig { models: vec![ModelConfig { tool_mode: Some(ToolMode::Text), ..m("a") }, m("b")], ..Default::default() };
        assert!(!p.uses_native_tools_for("a"));
        assert!(p.uses_native_tools_for("b"));
        p.supports_tools = false;
        p.models[0].tool_mode = Some(ToolMode::Native);
        assert!(!p.uses_native_tools_for("a"));
    }

    #[test]
    fn images_go_by_the_setting_then_the_family_in_the_lists_then_the_name() {
        let model = |id: &str, vision: Option<bool>| ModelConfig { id: id.into(), vision, ..Default::default() };
        let mine =
            ProviderConfig { id: "mine".into(), models: vec![model("deepseek-v4.1-flash-1017-unc-fast", None)], ..Default::default() };
        let other = ProviderConfig {
            id: "other".into(),
            models: vec![model("deepseek-ai/DeepSeek-V4.1-Flash-1017", Some(true)), model("gpt-4o-mini", Some(false))],
            ..Default::default()
        };
        let all = vec![mine.clone(), other.clone()];
        let m = &mine.models[0];
        // the name says nothing; the other list's model of the same family takes images
        assert!(!m.supports_images());
        assert_eq!(vision_evidence(&mine, &m.id, &all), Some(true));
        assert!(m.takes_images(&mine, &all));
        // the user's own choice wins over the family
        let off = model("deepseek-v4.1-flash-1017-unc-fast", Some(false));
        assert!(!off.takes_images(&mine, &all));
        // a list's no wins over the name's guess
        let mini = model("gpt-4o-mini", None);
        assert!(mini.supports_images());
        assert!(!mini.takes_images(&mine, &all));
        // nothing in the lists: the name decides; short names tell nothing
        assert!(model("llava-13b", None).takes_images(&mine, &all));
        assert!(!model("qwen3-8b", None).takes_images(&mine, &all));
        assert_eq!(family_score("gpt-4", "gpt-4-turbo"), 0, "too short to tell");
        assert_eq!(family_score("deepseek-v4", "deepseek-v4x"), 0, "not a variant's suffix");
    }

    #[test]
    fn the_apps_provider_fields_fill_only_what_is_unset() {
        let mut providers = json!([
            {"id": "oa", "base_url": "https://api.openai.com/v1", "models": [{"id": "gpt-5"}, {"id": "o3", "service_tier": "priority"}]},
            {"id": "ds", "base_url": "https://api.deepseek.com", "api": "chat_completions", "models": [{"id": "deepseek-chat"}]},
            {"id": "solo", "base_url": "http://127.0.0.1/v1"}
        ]);
        let gui = json!([
            {"id": "oa", "api": "responses", "background": true, "models": [
                {"id": "gpt-5", "serviceTier": "flex", "vision": true, "toolStyle": "native", "thinking": {"replay": "never"}},
                {"id": "o3", "serviceTier": "default", "toolStyle": "text"}
            ]},
            {"id": "ds", "api": "responses", "models": [{"id": "deepseek-chat", "serviceTier": "x y", "toolStyle": "auto"}]},
            {"id": "unknown", "api": "responses"}
        ]);
        merge_gui_providers(&mut providers, &gui);
        let read: Vec<ProviderConfig> = serde_json::from_value(providers).unwrap();
        assert_eq!(read[0].api, ProviderApi::Responses);
        assert!(read[0].background);
        let gpt5 = read[0].model("gpt-5").unwrap();
        assert!(gpt5.is_flex());
        assert_eq!(gpt5.vision, Some(true));
        assert_eq!(gpt5.tool_mode, Some(ToolMode::Native));
        assert_eq!(gpt5.thinking.replay, ReasoningReplay::Never);
        // the provider's own table wins
        assert_eq!(read[0].model("o3").unwrap().service_tier, "priority");
        assert_eq!(read[0].model("o3").unwrap().tool_mode, Some(ToolMode::Text));
        assert_eq!(read[1].api, ProviderApi::ChatCompletions);
        // a tier that does not fit is skipped; one shared tool style stays the provider's
        assert_eq!(read[1].models[0].service_tier, "");
        assert_eq!(read[1].models[0].tool_mode, None);
        assert_eq!(read[2], ProviderConfig { id: "solo".into(), base_url: "http://127.0.0.1/v1".into(), ..Default::default() });
    }
}
