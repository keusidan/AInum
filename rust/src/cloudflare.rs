//! Cloudflare AI Gateway: one OpenAI-compatible address in front of many model providers, paid and logged
//! through the user's Cloudflare account, as the app sets it up.
//!
//! The REST API's chat completions live at `https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1`
//! (a Cloudflare API token with the permission Account > Workers AI > Read goes in `Authorization: Bearer`);
//! models are named `author/model` (`openai/gpt-4.1`) or, for Workers AI, `@cf/author/model`. The header
//! `cf-aig-gateway-id` picks the gateway; Workers AI models refuse a request without it, and `default` is the
//! gateway Cloudflare makes by itself on the first request. The API documents no model list.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::provider::{ModelConfig, ProviderConfig};

pub const LABEL: &str = "Cloudflare AI Gateway";

/// The header that names the gateway, and the gateway Cloudflare creates by itself.
pub const GATEWAY_HEADER: &str = "cf-aig-gateway-id";
pub const DEFAULT_GATEWAY: &str = "default";

/// Where a token is checked (the token itself; not whether it may use Workers AI).
pub const VERIFY_URL: &str = "https://api.cloudflare.com/client/v4/user/tokens/verify";

static RE_BASE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^https://api\.cloudflare\.com/client/v4/accounts/([A-Za-z0-9]+)/ai/v1/?$").unwrap());

/// The base URL of the account `[account_id]`.
pub fn base_url(account_id: &str) -> String {
    format!("https://api.cloudflare.com/client/v4/accounts/{}/ai/v1", account_id.trim())
}

/// Whether `[account_id]` can go into the address: letters and digits only.
pub fn is_account_id(account_id: &str) -> bool {
    let a = account_id.trim();
    !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric())
}

/// The account of a base URL that is this API's, or None for any other address.
pub fn account_of(base_url: &str) -> Option<String> {
    RE_BASE.captures(base_url.trim()).map(|c| c[1].to_string())
}

pub fn is_gateway(base_url: &str) -> bool {
    account_of(base_url).is_some()
}

/// The gateway the headers name, or [`DEFAULT_GATEWAY`].
pub fn gateway_of(headers: &BTreeMap<String, String>) -> String {
    headers
        .iter()
        .find(|(k, v)| k.eq_ignore_ascii_case(GATEWAY_HEADER) && !v.trim().is_empty())
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_else(|| DEFAULT_GATEWAY.to_string())
}

/// `[headers]` with the gateway header set to `[gateway]` ([`DEFAULT_GATEWAY`] when empty). It is always
/// sent: Workers AI models refuse a request without it, and for other models it only says which gateway
/// logs the call.
pub fn with_gateway(headers: &BTreeMap<String, String>, gateway: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> =
        headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case(GATEWAY_HEADER)).map(|(k, v)| (k.clone(), v.clone())).collect();
    let g = gateway.trim();
    out.insert(GATEWAY_HEADER.into(), if g.is_empty() { DEFAULT_GATEWAY.into() } else { g.into() });
    out
}

/// The headers a request to `[base_url]` carries: `[headers]`, with the gateway header added when the
/// address is the gateway's and the headers name none.
pub fn request_headers(base_url: &str, headers: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    if is_gateway(base_url) { with_gateway(headers, &gateway_of(headers)) } else { headers.clone() }
}

/// The permissions of a Cloudflare API token, as the dashboard names them.
pub const PERM_WORKERS_AI_READ: &str = "Account > Workers AI > Read";
pub const PERM_GATEWAY_READ: &str = "Account > AI Gateway > Read";
pub const PERM_GATEWAY_RUN: &str = "Account > AI Gateway > Run";

/// Cloudflare's error codes in a refusal: `{"errors":[{"code":7028}]}` (the API) or `{"error":[{"code":2009}]}`
/// (the gateway).
pub fn error_codes(body: &str) -> Vec<i64> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return vec![] };
    ["errors", "error"]
        .iter()
        .filter_map(|k| v.get(*k).and_then(serde_json::Value::as_array))
        .flatten()
        .filter_map(|e| e.get("code").and_then(serde_json::Value::as_i64))
        .collect()
}

/// Codes Cloudflare answers when the token is valid but lacks a permission for the request: 10000
/// (authentication error), 7028 (not authorized for this request), 9109 (not authorized to access the
/// resource), 2009 (the gateway refused: no AI Gateway Run).
const PERMISSION_CODES: [i64; 4] = [10000, 7028, 9109, 2009];

/// Whether Cloudflare refused [status]/[body] because the token lacks a permission.
/// A 401 without any of Cloudflare's codes counts only when the body says nothing else: a provider behind the gateway
/// refusing the key stored for it answers 401 with its own error, which is about that key, not the token.
pub fn lacks_permission(status: u16, body: &str) -> bool {
    if !matches!(status, 401 | 403) {
        return false;
    }
    let codes = error_codes(body);
    codes.iter().any(|c| PERMISSION_CODES.contains(c))
        || (status == 401 && codes.is_empty() && crate::provider::provider_message(body, 1).is_none())
}

/// What to add when a provider behind the gateway refused the key stored for it in the gateway.
pub const STORED_KEY_REFUSED: &str =
    "The provider refused the key stored for it in the gateway: replace it under the gateway's Provider keys in the Cloudflare dashboard.";

/// What to add to the message of a chat request this API refused: which permission the token needs, when it
/// was refused for one; empty otherwise.
pub fn refused_hint(status: u16, body: &str) -> &'static str {
    if error_codes(body).contains(&2009) {
        "The Cloudflare API token lacks the permission Account > AI Gateway > Run (add it to the token in the Cloudflare dashboard)."
    } else if lacks_permission(status, body) {
        "The Cloudflare API token lacks a permission this request needs: Account > Workers AI > Read (an AI Gateway permission alone is refused). Add it to the token in the Cloudflare dashboard."
    } else {
        ""
    }
}

/// Said when the model list is asked for: this API has none.
pub const NO_MODEL_LIST: &str =
    "Cloudflare AI Gateway returns no model list. Add the model names by hand, such as openai/gpt-4.1 or @cf/moonshotai/kimi-k2.6";

/// The gateway's own address (`{GATEWAY_URL}/{account}/{gateway}/...`), where a provider whose key is stored in the
/// gateway is reached.
pub const GATEWAY_URL: &str = "https://gateway.ai.cloudflare.com/v1";

/// The header the Cloudflare token goes in on the gateway's own address (the provider's key is the one stored
/// in the gateway, so `Authorization` is left out).
pub const KEY_HEADER: &str = "cf-aig-authorization";

/// The prefix of a custom provider's group (`custom-{slug}`), as the gateway names its path.
pub const CUSTOM_PREFIX: &str = "custom-";

/// How the gateway reaches the provider of a group with the key stored in the gateway: the path of its
/// OpenAI-compatible API (`…/chat/completions` below it) and of its model list, below the gateway's address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub chat: String,
    pub models: String,
    /// The list is Gemini's own (`{"models":[{"name":"models/…"}]}`), read page by page.
    pub gemini: bool,
}

/// The [`Route`] of group [group] (a provider's slug as the gateway names it, or `custom-{slug}`); None for a
/// provider the gateway is not known to reach with an OpenAI-compatible API (its models stay on the REST API).
pub fn route(group: &str) -> Option<Route> {
    let r = |chat: &str, models: &str, gemini: bool| Some(Route { chat: chat.into(), models: models.into(), gemini });
    if let Some(slug) = group.strip_prefix(CUSTOM_PREFIX)
        && !slug.is_empty()
    {
        // a custom provider's address is its base URL; its OpenAI-compatible API is below /v1
        return r(&format!("{group}/v1"), &format!("{group}/v1/models"), false);
    }
    match group {
        "groq" => r("groq", "groq/models", false),
        "openrouter" => r("openrouter/v1", "openrouter/v1/models", false),
        "google-ai-studio" => r("google-ai-studio/v1beta/openai", "google-ai-studio/v1beta/models", true),
        "cerebras" => r("cerebras", "cerebras/models", false),
        _ => None,
    }
}

/// The gateway's own address for account [account] and gateway [gateway].
pub fn gateway_url(account: &str, gateway: &str) -> String {
    format!("{GATEWAY_URL}/{}/{}", account.trim(), gateway.trim())
}

/// The group of a stored key of provider [slug]: `custom-{slug}` when [slug] is one of the account's custom
/// providers [custom], else [slug].
pub fn key_group(slug: &str, custom: &[String]) -> String {
    if custom.iter().any(|c| c == slug) { format!("{CUSTOM_PREFIX}{slug}") } else { slug.to_string() }
}

/// Between a gateway's id and the group of a provider made from it (`cloudflare-ai-gateway--openai`).
pub const ID_SEPARATOR: &str = "--";

/// The group of a model of the gateway and the part in front of its name as written: `@cf/...` is
/// `workers-ai` with `@cf/`, `author/model` is `author` (lower-cased) with `author/`, a name without `/` has none.
pub fn group_of(model: &str) -> Option<(String, String)> {
    if model.starts_with("@cf/") {
        return Some(("workers-ai".into(), "@cf/".into()));
    }
    let (author, _) = model.split_once('/')?;
    Some((author.to_lowercase(), format!("{author}/")))
}

/// The id part of a group: letters, digits and `_ . -` kept, anything else turned into `-`.
pub fn slug(group: &str) -> String {
    group.chars().map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-') { c } else { '-' }).collect()
}

/// How a group is named on the screen.
pub fn pretty(group: &str) -> String {
    match group {
        "openai" => "OpenAI",
        "anthropic" => "Anthropic",
        "google" => "Google",
        "google-ai-studio" => "Google AI Studio",
        "google-vertex-ai" => "Google Vertex AI",
        "xai" | "grok" => "xAI",
        "workers-ai" => "Workers AI",
        "mistral" => "Mistral",
        "deepseek" => "DeepSeek",
        "groq" => "Groq",
        "perplexity" => "Perplexity",
        "cohere" => "Cohere",
        "cerebras" => "Cerebras",
        "openrouter" => "OpenRouter",
        other => other,
    }
    .to_string()
}

/// The providers with each Cloudflare gateway split into one provider per upstream, as the settings are
/// loaded (never written back): for every group of the gateway's models ([`group_of`]), in the order the
/// groups first appear, a provider `{gateway}--{slug}` named `{pretty} · Cloudflare` comes right after the
/// gateway. It has everything else of the gateway, the gateway's models of that group with their ids
/// unchanged (shown without the part in front unless they have a name of their own), and the gateway's key
/// ([`ProviderConfig::key_from`]). The gateway keeps only its models of no group.
pub fn split(providers: Vec<ProviderConfig>) -> Vec<ProviderConfig> {
    let mut out = Vec::with_capacity(providers.len());
    for mut p in providers {
        if p.is_derived() || !p.is_cloudflare_gateway() {
            out.push(p);
            continue;
        }
        let mut groups: Vec<(String, String, Vec<ModelConfig>)> = Vec::new();
        let mut own = Vec::new();
        for m in std::mem::take(&mut p.models) {
            let Some((group, prefix)) = group_of(&m.id) else {
                own.push(m);
                continue;
            };
            let mut m = m;
            if m.name.is_empty() || m.name == m.id {
                m.name = m.id.strip_prefix(prefix.as_str()).unwrap_or(&m.id).to_string();
            }
            match groups.iter_mut().find(|(g, _, _)| *g == group) {
                Some((_, _, list)) => list.push(m),
                None => groups.push((group, prefix, vec![m])),
            }
        }
        p.models = own;
        let derived: Vec<ProviderConfig> = groups.into_iter().map(|(group, prefix, models)| derive(&p, &group, prefix, models)).collect();
        out.push(p);
        out.extend(derived);
    }
    out
}

/// The provider made from gateway [p] for the upstream [group], whose models start with [prefix].
fn derive(p: &ProviderConfig, group: &str, prefix: String, models: Vec<ModelConfig>) -> ProviderConfig {
    let mut d = ProviderConfig {
        id: format!("{}{ID_SEPARATOR}{}", p.id, slug(group)),
        name: format!("{} · Cloudflare", pretty(group)),
        models,
        key_from: p.id.clone(),
        split_prefix: prefix,
        ..p.clone()
    };
    // a provider the gateway reaches with its stored key goes to the gateway's own address
    if let (Some(r), Some(account)) = (route(group), account_of(&p.base_url)) {
        d.base_url = format!("{}/{}", gateway_url(&account, &gateway_of(&p.headers)), r.chat);
        d.key_header = KEY_HEADER.to_string();
    }
    d
}

/// The provider of [providers] (as [`split`] left them) that sends [model] for the reference `{id}|{model}`. A model
/// of an upstream named with the gateway itself goes to the provider made for that upstream, which is made here when
/// the settings hold no model of it yet.
pub fn find(providers: &[ProviderConfig], id: &str, model: &str) -> Option<ProviderConfig> {
    let named = providers.iter().find(|p| p.id == id);
    if let Some(p) = named
        && !p.is_cloudflare_gateway()
    {
        return Some(p.clone());
    }
    let parent = match named {
        Some(p) if p.is_derived() => return Some(p.clone()),
        Some(p) => p,
        None => {
            providers.iter().find(|p| !p.is_derived() && p.is_cloudflare_gateway() && id.starts_with(&format!("{}{ID_SEPARATOR}", p.id)))?
        }
    };
    let made = group_of(model).map(|(group, prefix)| derive(parent, &group, prefix, vec![]));
    let made = made.map(|d| providers.iter().find(|p| p.id == d.id).cloned().unwrap_or(d));
    if named.is_some() { Some(made.unwrap_or_else(|| parent.clone())) } else { made.filter(|d| d.id == id) }
}

/// [model] as it is kept in the gateway for the provider [derived]: with the part in front of its name.
pub fn with_prefix(derived: &ProviderConfig, model: &str) -> String {
    if derived.split_prefix.is_empty() || model.to_lowercase().starts_with(&derived.split_prefix.to_lowercase()) {
        model.to_string()
    } else {
        format!("{}{model}", derived.split_prefix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gateway(models: &[&str]) -> ProviderConfig {
        ProviderConfig {
            id: "cloudflare-ai-gateway".into(),
            name: LABEL.into(),
            base_url: base_url("abc123"),
            models: models.iter().map(|m| ModelConfig { id: (*m).into(), ..Default::default() }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_gateway_is_split_by_the_part_in_front_of_its_model_names() {
        let other = ProviderConfig { id: "openai".into(), base_url: "https://api.openai.com/v1".into(), ..Default::default() };
        let mut gw = gateway(&["openai/gpt-4.1", "@cf/meta/llama-3.1-8b-instruct", "plain", "anthropic/claude-sonnet-4", "OpenAI/gpt-5"]);
        gw.models[3].name = "Sonnet".into();
        let list = split(vec![other.clone(), gw]);
        let ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "openai",
                "cloudflare-ai-gateway",
                "cloudflare-ai-gateway--openai",
                "cloudflare-ai-gateway--workers-ai",
                "cloudflare-ai-gateway--anthropic"
            ]
        );
        assert_eq!(list[0], other, "another provider is left as it is");
        let parent = &list[1];
        assert_eq!(parent.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["plain"]);
        assert!(!parent.is_derived());
        let openai = &list[2];
        assert_eq!(openai.name, "OpenAI · Cloudflare");
        assert_eq!(openai.key_from, "cloudflare-ai-gateway");
        assert_eq!(openai.key_id(), "cloudflare-ai-gateway");
        assert_eq!(openai.split_prefix, "openai/");
        assert_eq!(openai.base_url, parent.base_url);
        let shown: Vec<(&str, &str)> = openai.models.iter().map(|m| (m.id.as_str(), m.name.as_str())).collect();
        assert_eq!(shown, [("openai/gpt-4.1", "gpt-4.1"), ("OpenAI/gpt-5", "gpt-5")]);
        assert_eq!(list[3].name, "Workers AI · Cloudflare");
        assert_eq!(list[3].models[0].name, "meta/llama-3.1-8b-instruct");
        assert_eq!(list[4].models[0].name, "Sonnet", "a name of its own is kept");
        // splitting again changes nothing
        assert_eq!(split(list.clone()), list);
    }

    #[test]
    fn a_stored_key_provider_is_sent_through_the_gateway_even_without_saved_models() {
        let list = split(vec![gateway(&["custom-heabsy/qwen/q", "openai/gpt-5"])]);
        let id = list[0].id.clone();
        let account = account_of(&list[0].base_url).unwrap();
        let at = |chat: &str| format!("{}/{chat}", gateway_url(&account, &gateway_of(&list[0].headers)));
        // saved
        let h = find(&list, &id, "custom-heabsy/qwen/q").unwrap();
        assert_eq!((h.base_url.clone(), h.key_header.as_str()), (at("custom-heabsy/v1"), KEY_HEADER));
        assert_eq!(h.wire_model("custom-heabsy/qwen/q"), "qwen/q");
        assert_eq!(h.key_id(), id);
        // no model of it saved yet, named with the gateway or with the provider made for it
        for pid in [id.clone(), format!("{id}--groq")] {
            let g = find(&list, &pid, "groq/qwen/q").unwrap();
            assert_eq!((g.id, g.base_url), (format!("{id}--groq"), at("groq")));
        }
        // a provider without a route stays on the REST API with the whole name
        let o = find(&list, &id, "openai/gpt-5").unwrap();
        assert!(o.is_cloudflare_gateway() && o.key_header.is_empty());
        assert_eq!(o.wire_model("openai/gpt-5"), "openai/gpt-5");
        assert!(find(&list, "gone", "groq/x").is_none() && find(&list, &format!("{id}--groq"), "openai/x").is_none());
    }

    #[test]
    fn a_model_added_to_a_split_provider_gets_the_part_in_front() {
        let list = split(vec![gateway(&["openai/gpt-4.1"])]);
        assert_eq!(with_prefix(&list[1], "gpt-5"), "openai/gpt-5");
        assert_eq!(with_prefix(&list[1], "openai/gpt-5"), "openai/gpt-5");
        assert_eq!(slug("a b/C"), "a-b--");
    }

    #[test]
    fn the_address_names_the_account() {
        let url = base_url(" abc123 ");
        assert_eq!(url, "https://api.cloudflare.com/client/v4/accounts/abc123/ai/v1");
        assert_eq!(account_of(&url).as_deref(), Some("abc123"));
        assert_eq!(account_of(&format!("{url}/")).as_deref(), Some("abc123"));
        assert!(!is_gateway("https://api.cloudflare.com/client/v4/accounts/a-b/ai/v1"));
        assert!(!is_gateway("https://api.openai.com/v1"));
        assert!(is_account_id("abc123") && !is_account_id("a/b") && !is_account_id(""));
    }

    #[test]
    fn the_gateway_header_is_always_sent() {
        let mut h = BTreeMap::new();
        h.insert("X-Title".to_string(), "t".to_string());
        let gw = "https://api.cloudflare.com/client/v4/accounts/abc/ai/v1";
        assert_eq!(request_headers(gw, &h).get(GATEWAY_HEADER).map(String::as_str), Some("default"));
        h.insert("CF-AIG-Gateway-ID".into(), " mine ".into());
        let out = request_headers(gw, &h);
        assert_eq!(out.get(GATEWAY_HEADER).map(String::as_str), Some("mine"));
        assert!(!out.contains_key("CF-AIG-Gateway-ID"));
        assert_eq!(out.get("X-Title").map(String::as_str), Some("t"));
        // another address keeps its headers as they are
        assert_eq!(request_headers("https://api.openai.com/v1", &h), h);
        assert!(!refused_hint(401, "").is_empty() && refused_hint(403, "").is_empty());
        // routes: custom providers below /v1, known providers by table, others not routed
        assert_eq!(route("custom-heabsy").unwrap().chat, "custom-heabsy/v1");
        assert_eq!(route("groq").unwrap().models, "groq/models");
        assert!(route("google-ai-studio").unwrap().gemini);
        assert!(route("openai").is_none() && route("custom-").is_none() && route("workers-ai").is_none());
        assert_eq!(key_group("heabsy", &["heabsy".into()]), "custom-heabsy");
        assert_eq!(key_group("groq", &["heabsy".into()]), "groq");
    }

    #[test]
    fn a_refusal_for_a_missing_permission_says_which_one() {
        // as the API answered a token without AI Gateway permissions (2026-12-21)
        let api = r#"{"errors":[{"code":7028,"message":"The token is not authorized for this request"}],"success":false,"result":{}}"#;
        let auth = r#"{"success":false,"errors":[{"code":10000,"message":"Authentication error"}],"messages":[],"result":null}"#;
        let gateway = r#"{"success":false,"result":[],"messages":[],"error":[{"code":2009,"message":"Unauthorized"}]}"#;
        assert!(lacks_permission(403, api) && lacks_permission(403, auth) && lacks_permission(401, gateway));
        assert!(refused_hint(401, gateway).contains(PERM_GATEWAY_RUN));
        assert!(refused_hint(403, api).contains(PERM_WORKERS_AI_READ));
        // a model that is not found, or a plan that does not include it, is not about the token
        assert!(!lacks_permission(404, r#"{"errors":[{"code":2003,"message":"Model not found"}]}"#));
        assert!(!lacks_permission(403, r#"{"errors":[{"code":5018,"message":"not available on the free tier"}]}"#));
        assert_eq!(error_codes("not json"), Vec::<i64>::new());
        // a provider behind the gateway refusing its stored key (Cerebras, 2026-12-21) is not the token
        let upstream = r#"{"message":"Wrong API Key","type":"invalid_request_error","param":"api_key","code":"wrong_api_key"}"#;
        assert!(!lacks_permission(401, upstream) && refused_hint(401, upstream).is_empty());
    }
}
