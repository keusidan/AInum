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

/// What to add to a refused request's message (401: a token with only an AI Gateway permission gets it);
/// empty for any other status.
pub fn refused_hint(status: u16) -> &'static str {
    if status == 401 {
        "The Cloudflare API token needs the permission Account > Workers AI > Read (an AI Gateway permission alone is refused)."
    } else {
        ""
    }
}

/// Said when the model list is asked for: this API has none.
pub const NO_MODEL_LIST: &str =
    "Cloudflare AI Gateway returns no model list. Add the model names by hand, such as openai/gpt-4.1 or @cf/moonshotai/kimi-k2.6";

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!refused_hint(401).is_empty() && refused_hint(403).is_empty());
    }
}
