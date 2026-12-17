//! `web_search`: the search sources the app has (a SearXNG server, search APIs the user set up, and
//! DuckDuckGo's instant answers), tried in the order the user chose, with the same answer the app gives
//! the model.
//!
//! Where the settings are: the command line's `[search]` table (`enabled`, `searxng_url`,
//! `max_results`, and besides them `apis`, `order` and `duckduckgo`), and, for what that table leaves
//! out, the app's own table `[gui]` of the same file (`searxngUrl`, `searchApis`, `searchOrder`,
//! `searchDuckDuckGo`). An API entry has the app's own form (`id`, `name`, `url`, `method`, `body`,
//! `headers`, `resultsPath`, `titleField`, `urlField`, `snippetField`, `maxCount`, `enabled`), so the
//! list can be copied between the two. Its key is the secret `gui.search.<id>`, the id the app keeps it
//! under, so a key typed in the app works here too.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use super::Output;
use super::app_ids;
use crate::settings::Settings;

pub const QUERY_MARK: &str = "{query}";
pub const COUNT_MARK: &str = "{count}";
pub const KEY_MARK: &str = "{key}";

/// The ids of the sources in [`SearchConfig::order`].
pub const SEARXNG: &str = "searxng";
pub const DUCKDUCKGO: &str = "duckduckgo";
pub const API_PREFIX: &str = "api:";

/// DuckDuckGo's Instant Answer API.
pub const DUCKDUCKGO_URL: &str = "https://api.duckduckgo.com/";

/// A search service the user set up: an address with `{query}` (and `{count}`, `{key}`) in it, GET or
/// POST with a JSON body, extra headers, and where the results are in the JSON answer.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchApi {
    pub id: String,
    pub name: String,
    pub url: String,
    pub method: String,
    pub body: String,
    pub headers: BTreeMap<String, String>,
    #[serde(alias = "results_path")]
    pub results_path: String,
    #[serde(alias = "title_field")]
    pub title_field: String,
    #[serde(alias = "url_field")]
    pub url_field: String,
    #[serde(alias = "snippet_field")]
    pub snippet_field: String,
    #[serde(alias = "max_count")]
    pub max_count: i64,
    pub enabled: bool,
}

impl Default for SearchApi {
    fn default() -> Self {
        SearchApi {
            id: String::new(),
            name: String::new(),
            url: String::new(),
            method: "GET".into(),
            body: String::new(),
            headers: BTreeMap::new(),
            results_path: String::new(),
            title_field: "title".into(),
            url_field: "url".into(),
            snippet_field: "description".into(),
            max_count: 50,
            enabled: true,
        }
    }
}

impl SearchApi {
    pub fn is_post(&self) -> bool {
        self.method.eq_ignore_ascii_case("POST")
    }

    /// True when a key has to be set for the service to work.
    pub fn needs_key(&self) -> bool {
        self.url.contains(KEY_MARK) || self.body.contains(KEY_MARK) || self.headers.values().any(|v| v.contains(KEY_MARK))
    }

    /// The secret its key is kept under.
    pub fn key_id(&self) -> String {
        app_ids::search_key(&self.id)
    }

    pub fn label(&self) -> &str {
        if self.name.is_empty() { &self.id } else { &self.name }
    }
}

/// Where `web_search` looks, and how much it brings back.
#[derive(Clone, Debug)]
pub struct SearchConfig {
    pub enabled: bool,
    pub searxng_url: String,
    /// the enabled APIs, as listed
    pub apis: Vec<SearchApi>,
    /// the order the user chose (ids: `searxng`, `api:<id>`, `duckduckgo`); a source left out comes after
    pub order: Vec<String>,
    pub duckduckgo: bool,
    /// results given to the model
    pub max_results: usize,
    /// tries after the first one, per source
    pub retries: u32,
    /// the key of each API that has one, by API id
    pub keys: BTreeMap<String, String>,
    /// added to a failed search when nothing better than DuckDuckGo's summaries is set up
    pub hint: Option<String>,
    pub duckduckgo_url: String,
    pub timeout: Duration,
}

/// What the model is told to pass on when only DuckDuckGo's summaries are set up.
pub const CLI_HINT: &str = "No search server or search API is set up. Set search.searxng_url to a SearXNG server, or add a \
search API under [[search.apis]] in settings.toml, to get regular search results";

impl SearchConfig {
    /// From the command line's own settings alone: SearXNG and DuckDuckGo, no APIs.
    pub fn from_settings(s: &Settings) -> SearchConfig {
        let searxng_url = s.search.searxng_url.trim().to_string();
        SearchConfig {
            enabled: s.search.enabled,
            hint: searxng_url.is_empty().then(|| CLI_HINT.to_string()),
            searxng_url,
            apis: vec![],
            order: vec![],
            duckduckgo: true,
            max_results: s.search.max_results.clamp(1, 20),
            retries: s.limits.retry_limit.min(3),
            keys: BTreeMap::new(),
            duckduckgo_url: DUCKDUCKGO_URL.into(),
            timeout: Duration::from_secs(20),
        }
    }

    /// From the settings and the user's settings file as it is written ([user_doc], the file as JSON),
    /// with the keys of the APIs read through [secret].
    pub fn load(s: &Settings, user_doc: &Value, secret: &dyn Fn(&str) -> Option<String>) -> SearchConfig {
        let mut c = SearchConfig::from_settings(s);
        let own = user_doc.get("search");
        let app = user_doc.get(crate::settings_text::APP_TABLE);
        let pick = |own_key: &str, app_key: &str| -> Option<Value> {
            own.and_then(|o| o.get(own_key)).or_else(|| app.and_then(|a| a.get(app_key))).cloned()
        };
        if c.searxng_url.is_empty()
            && let Some(url) = app.and_then(|a| a.get("searxngUrl")).and_then(Value::as_str)
        {
            c.searxng_url = url.trim().to_string();
        }
        if let Some(Value::Array(list)) = pick("apis", "searchApis") {
            c.apis = list
                .into_iter()
                .filter_map(|v| serde_json::from_value::<SearchApi>(v).ok())
                .filter(|a| a.enabled && !a.id.trim().is_empty())
                .collect();
        }
        if let Some(Value::Array(list)) = pick("order", "searchOrder") {
            c.order = list.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        }
        if let Some(Value::Bool(on)) = pick("duckduckgo", "searchDuckDuckGo") {
            c.duckduckgo = on;
        }
        for api in &c.apis {
            if let Some(v) = secret(&api.key_id()).filter(|v| !v.trim().is_empty()) {
                c.keys.insert(api.id.clone(), v);
            }
        }
        c.hint = (c.searxng_url.is_empty() && c.apis.is_empty()).then(|| CLI_HINT.to_string());
        c
    }

    /// The ids of the sources in the order they are tried.
    pub fn resolved_order(&self) -> Vec<String> {
        let mut available = vec![];
        if !self.searxng_url.is_empty() {
            available.push(SEARXNG.to_string());
        }
        for api in &self.apis {
            available.push(format!("{API_PREFIX}{}", api.id));
        }
        if self.duckduckgo {
            available.push(DUCKDUCKGO.to_string());
        }
        let mut out: Vec<String> = vec![];
        for id in self.order.iter().chain(available.iter()) {
            if available.contains(id) && !out.contains(id) {
                out.push(id.clone());
            }
        }
        out
    }
}

/// One result.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

enum Source<'a> {
    SearXng(&'a str),
    Api(&'a SearchApi, String),
    DuckDuckGo,
}

impl Source<'_> {
    fn name(&self) -> String {
        match self {
            Source::SearXng(_) => "SearXNG".into(),
            Source::Api(api, _) => api.label().to_string(),
            Source::DuckDuckGo => "DuckDuckGo Instant Answer".into(),
        }
    }
}

async fn get(client: &reqwest::Client, url: &str, headers: &BTreeMap<String, String>, timeout: Duration) -> Result<String, String> {
    let mut req = client.get(url).header("User-Agent", "AInum").timeout(timeout);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    answer(req.send().await, url).await
}

async fn post(
    client: &reqwest::Client,
    url: &str,
    headers: &BTreeMap<String, String>,
    body: String,
    timeout: Duration,
) -> Result<String, String> {
    let mut req = client.post(url).header("User-Agent", "AInum").timeout(timeout).body(body);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    answer(req.send().await, url).await
}

async fn answer(r: reqwest::Result<reqwest::Response>, url: &str) -> Result<String, String> {
    let r = r.map_err(|e| format!("cannot reach {}: {}", url.split('?').next().unwrap_or(url), without_url(&e)))?;
    let status = r.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(format!("HTTP {status} for {}", url.split('?').next().unwrap_or(url)));
    }
    let bytes = r.bytes().await.map_err(|e| format!("the answer broke off: {}", without_url(&e)))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// A reqwest error without the address in it (the address may carry a key in its query).
fn without_url(e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    if let Some(u) = e.url() {
        text = text.replace(u.as_str(), u.as_str().split('?').next().unwrap_or(""));
    }
    if e.is_timeout() { "timed out".into() } else { text }
}

fn encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

/// [text] as the inside of a JSON string.
fn json_text(text: &str) -> String {
    let quoted = serde_json::to_string(text).unwrap_or_default();
    quoted[1..quoted.len() - 1].to_string()
}

fn str_of(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_string)
}

/// `a.b.c` into nested objects; an empty path is the value itself.
fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for part in path.split('.') {
        if part.trim().is_empty() {
            continue;
        }
        cur = cur.as_object()?.get(part.trim())?;
    }
    Some(cur)
}

/// The snippets of some services mark the matched words with tags and entities; the model needs the text.
fn plain(html: Option<String>) -> Option<String> {
    let html = html?;
    let re = regex::Regex::new(r"<[^>]*>").expect("tag pattern");
    let text = re
        .replace_all(&html, "")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .trim()
        .to_string();
    (!text.is_empty()).then_some(text)
}

/// The hits of SearXNG's JSON answer.
pub fn parse_searxng(body: &str) -> Result<Vec<Hit>, String> {
    let root: Value = serde_json::from_str(body).map_err(|e| format!("not JSON: {e}"))?;
    Ok(root
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let url = str_of(r.get("url"))?;
            Some(Hit {
                title: str_of(r.get("title")).unwrap_or_else(|| url.clone()),
                snippet: str_of(r.get("content")).unwrap_or_default(),
                url,
            })
        })
        .collect())
}

/// The hits of DuckDuckGo's Instant Answer: the abstract, then the related topics (groups opened).
pub fn parse_duckduckgo(body: &str) -> Result<Vec<Hit>, String> {
    let root: Value = serde_json::from_str(body).map_err(|e| format!("not JSON: {e}"))?;
    let mut hits = vec![];
    if !root.is_object() {
        return Ok(hits);
    }
    if let Some(url) = str_of(root.get("AbstractURL")).filter(|u| !u.trim().is_empty()) {
        hits.push(Hit {
            title: str_of(root.get("Heading")).unwrap_or_else(|| url.clone()),
            snippet: str_of(root.get("AbstractText")).unwrap_or_default(),
            url,
        });
    }
    fn collect(topics: Option<&Value>, hits: &mut Vec<Hit>) {
        for t in topics.and_then(Value::as_array).into_iter().flatten() {
            if !t.is_object() {
                continue;
            }
            if t.get("Topics").is_some_and(|v| !v.is_null()) {
                collect(t.get("Topics"), hits);
                continue;
            }
            let Some(url) = str_of(t.get("FirstURL")) else { continue };
            let text = str_of(t.get("Text")).unwrap_or_default();
            let title = text.split(" - ").next().unwrap_or("").to_string();
            hits.push(Hit { title: if title.trim().is_empty() { url.clone() } else { title }, url, snippet: text });
        }
    }
    collect(root.get("RelatedTopics"), &mut hits);
    Ok(hits)
}

/// The hits of a configured API's answer.
pub fn parse_api(api: &SearchApi, body: &str) -> Result<Vec<Hit>, String> {
    let root: Value = serde_json::from_str(body).map_err(|e| format!("not JSON: {e}"))?;
    Ok(at(&root, &api.results_path)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let link = str_of(at(r, &api.url_field)).filter(|l| !l.trim().is_empty())?;
            Some(Hit {
                title: plain(str_of(at(r, &api.title_field))).unwrap_or_else(|| link.clone()),
                snippet: plain(str_of(at(r, &api.snippet_field))).unwrap_or_default(),
                url: link,
            })
        })
        .collect())
}

async fn ask(source: &Source<'_>, query: &str, limit: usize, c: &SearchConfig, client: &reqwest::Client) -> Result<Vec<Hit>, String> {
    let mut hits = match source {
        Source::SearXng(base) => {
            let base = base.trim_end_matches('/');
            parse_searxng(&get(client, &format!("{base}/search?q={}&format=json", encode(query)), &BTreeMap::new(), c.timeout).await?)?
        }
        Source::DuckDuckGo => {
            let url = format!("{}?q={}&format=json&no_html=1&skip_disambig=1", c.duckduckgo_url, encode(query));
            parse_duckduckgo(&get(client, &url, &BTreeMap::new(), c.timeout).await?)?
        }
        Source::Api(api, key) => {
            if api.needs_key() && key.trim().is_empty() {
                return Err("APIキーが未設定です".into());
            }
            let key = key.trim();
            let count = limit.clamp(1, api.max_count.max(1) as usize);
            let url = api.url.replace(QUERY_MARK, &encode(query)).replace(COUNT_MARK, &count.to_string()).replace(KEY_MARK, &encode(key));
            let headers: BTreeMap<String, String> = api.headers.iter().map(|(k, v)| (k.clone(), v.replace(KEY_MARK, key))).collect();
            let body = if api.is_post() {
                let body = api
                    .body
                    .replace(QUERY_MARK, &json_text(query))
                    .replace(COUNT_MARK, &count.to_string())
                    .replace(KEY_MARK, &json_text(key));
                let mut with_type = headers.clone();
                if !with_type.keys().any(|k| k.eq_ignore_ascii_case("content-type")) {
                    with_type.insert("Content-Type".into(), "application/json".into());
                }
                post(client, &url, &with_type, body, c.timeout).await
            } else {
                get(client, &url, &headers, c.timeout).await
            };
            // a key that was put in the address is not repeated in an error
            let body = body.map_err(|e| if key.is_empty() { e } else { e.replace(key, "***") })?;
            parse_api(api, &body)?
        }
    };
    hits.truncate(limit);
    Ok(hits)
}

fn normalize(url: &str) -> String {
    let mut u = url.to_lowercase();
    if u.ends_with('/') {
        u.pop();
    }
    for p in ["https://www.", "http://www.", "https://", "http://"] {
        if let Some(rest) = u.strip_prefix(p) {
            return rest.to_string();
        }
    }
    u
}

/// The sources tried in order, each up to `retries` more times; the first with results answers, with
/// the same page only once. Err lists what every source said.
pub async fn search(query: &str, c: &SearchConfig, client: &reqwest::Client) -> Result<(String, Vec<Hit>), Vec<String>> {
    let mut errors = vec![];
    let sources: Vec<Source> = c
        .resolved_order()
        .iter()
        .filter_map(|id| {
            if id == SEARXNG {
                Some(Source::SearXng(&c.searxng_url))
            } else if id == DUCKDUCKGO {
                Some(Source::DuckDuckGo)
            } else {
                let api_id = id.strip_prefix(API_PREFIX)?;
                let api = c.apis.iter().find(|a| a.id == api_id)?;
                Some(Source::Api(api, c.keys.get(api_id).cloned().unwrap_or_default()))
            }
        })
        .collect();
    'sources: for source in &sources {
        for _ in 0..=c.retries {
            match ask(source, query, c.max_results * 2, c, client).await {
                Ok(hits) => {
                    let mut seen = std::collections::HashSet::new();
                    let hits: Vec<Hit> = hits.into_iter().filter(|h| seen.insert(normalize(&h.url))).take(c.max_results).collect();
                    if !hits.is_empty() {
                        return Ok((source.name(), hits));
                    }
                    // an empty answer is not an error; asking the same source again would not help
                    errors.push(format!("{}: no results", source.name()));
                    continue 'sources;
                }
                Err(e) => errors.push(format!("{}: {e}", source.name())),
            }
        }
    }
    Err(errors)
}

/// The tool: what the model is told and the line on the screen.
pub async fn run(query: &str, c: &SearchConfig, client: &reqwest::Client) -> Output {
    if !c.enabled {
        return Output {
            content: "Web search is turned off. Answer from your own knowledge and say so.".into(),
            ok: false,
            summary: "search is off".into(),
            external: false,
        };
    }
    match search(query, c, client).await {
        Ok((provider, hits)) => {
            let mut b = format!("Results for \"{query}\" from {provider}:\n");
            for (i, h) in hits.iter().enumerate() {
                b.push_str(&format!("{}. {}\n   {}\n", i + 1, h.title, h.url));
                if !h.snippet.trim().is_empty() {
                    let snippet: String = h.snippet.chars().take(300).collect();
                    b.push_str(&format!("   {snippet}\n"));
                }
            }
            b.push_str("Cite the URLs you use.");
            Output { content: b, ok: true, summary: format!("{} results ({provider})", hits.len()), external: true }
        }
        Err(errors) => {
            let hint = c.hint.as_deref().map(|h| format!(" Also tell the user: {h}")).unwrap_or_default();
            Output {
                content: format!(
                    "Web search failed. Answer from your own knowledge and tell the user the answer was not checked online.{hint}"
                ),
                ok: false,
                summary: format!("search failed: {}", errors.last().map(String::as_str).unwrap_or("no source is set up")),
                external: false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testserver::{Reply, serve};
    use serde_json::json;

    fn config(base: &str) -> SearchConfig {
        let mut c = SearchConfig::from_settings(&Settings::default());
        c.duckduckgo_url = format!("{base}/ddg/");
        c.timeout = Duration::from_secs(5);
        c
    }

    #[test]
    fn the_order_follows_the_users_choice_and_adds_the_rest() {
        let mut c = SearchConfig::from_settings(&Settings::default());
        c.searxng_url = "http://localhost:8080".into();
        c.apis = vec![SearchApi { id: "brave".into(), ..Default::default() }, SearchApi { id: "exa".into(), ..Default::default() }];
        c.order = vec!["duckduckgo".into(), "api:exa".into(), "api:gone".into()];
        assert_eq!(c.resolved_order(), ["duckduckgo", "api:exa", "searxng", "api:brave"]);
        c.duckduckgo = false;
        assert_eq!(c.resolved_order(), ["api:exa", "searxng", "api:brave"]);
    }

    #[test]
    fn settings_come_from_the_search_table_then_the_apps_table() {
        let doc = json!({
            "gui": {
                "searxngUrl": "http://10.0.0.2:8888",
                "searchApis": [
                    {"id": "brave", "name": "Brave Search", "url": "https://api.search.brave.com/res/v1/web/search?q={query}&count={count}",
                     "headers": {"X-Subscription-Token": "{key}"}, "resultsPath": "web.results", "maxCount": 20, "enabled": true},
                    {"id": "off", "url": "https://x.example/?q={query}", "enabled": false}
                ],
                "searchOrder": ["api:brave", "searxng"],
                "searchDuckDuckGo": false
            }
        });
        let c = SearchConfig::load(&Settings::default(), &doc, &|id| (id == "gui.search.brave").then(|| "K".to_string()));
        assert_eq!(c.searxng_url, "http://10.0.0.2:8888");
        assert_eq!(c.apis.len(), 1);
        assert_eq!(c.apis[0].results_path, "web.results");
        assert_eq!(c.apis[0].max_count, 20);
        assert_eq!(c.keys.get("brave").map(String::as_str), Some("K"));
        assert_eq!(c.resolved_order(), ["api:brave", "searxng"]);
        assert!(c.hint.is_none());
        // the command line's own table wins, and takes the same entries (snake_case too)
        let doc = json!({
            "search": {"apis": [{"id": "tav", "url": "https://api.tavily.com/search", "method": "POST", "results_path": "results"}], "duckduckgo": true},
            "gui": {"searchApis": [{"id": "brave", "url": "https://b/?q={query}"}], "searchDuckDuckGo": false}
        });
        let c = SearchConfig::load(&Settings::default(), &doc, &|_| None);
        assert_eq!(c.apis.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["tav"]);
        assert_eq!(c.apis[0].results_path, "results");
        assert!(c.apis[0].is_post());
        assert!(c.duckduckgo);
    }

    #[test]
    fn answers_of_the_services_are_read_like_the_app_reads_them() {
        let searx =
            r#"{"results":[{"title":"Rust","url":"https://www.rust-lang.org/","content":"A language"},{"url":"https://x.example/"}]}"#;
        let hits = parse_searxng(searx).unwrap();
        assert_eq!(hits[0], Hit { title: "Rust".into(), url: "https://www.rust-lang.org/".into(), snippet: "A language".into() });
        assert_eq!(hits[1].title, "https://x.example/");
        let ddg = r#"{"Heading":"Tokyo","AbstractText":"Capital of Japan","AbstractURL":"https://en.wikipedia.org/wiki/Tokyo",
            "RelatedTopics":[{"FirstURL":"https://duckduckgo.com/Edo","Text":"Edo - the old name"},
                             {"Name":"Group","Topics":[{"FirstURL":"https://duckduckgo.com/Kanto","Text":"Kanto region"}]}]}"#;
        let hits = parse_duckduckgo(ddg).unwrap();
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].title, "Tokyo");
        assert_eq!(hits[1].title, "Edo");
        assert_eq!(hits[1].snippet, "Edo - the old name");
        assert_eq!(hits[2].url, "https://duckduckgo.com/Kanto");
        // Brave's answer (the shape of its documentation), with the tags it puts around matched words
        let api = SearchApi { results_path: "web.results".into(), ..Default::default() };
        let brave = r#"{"web":{"results":[{"title":"<strong>Rust</strong> &amp; Cargo","url":"https://doc.rust-lang.org/cargo/","description":"The &quot;package&quot; manager"},{"title":"no link"}]}}"#;
        let hits = parse_api(&api, brave).unwrap();
        assert_eq!(
            hits,
            vec![Hit {
                title: "Rust & Cargo".into(),
                url: "https://doc.rust-lang.org/cargo/".into(),
                snippet: "The \"package\" manager".into()
            }]
        );
        // Serper: results under organic, the link in "link"
        let api =
            SearchApi { results_path: "organic".into(), url_field: "link".into(), snippet_field: "snippet".into(), ..Default::default() };
        let hits = parse_api(&api, r#"{"organic":[{"title":"A","link":"https://a.example","snippet":"s"}]}"#).unwrap();
        assert_eq!(hits[0].url, "https://a.example");
    }

    #[tokio::test]
    async fn sources_are_tried_in_order_until_one_answers() {
        let server = serve(|req| {
            if req.path.starts_with("/searx/search") {
                Reply::status(503, "down")
            } else if req.path.starts_with("/api") {
                assert_eq!(req.method, "POST");
                assert_eq!(req.header("authorization").as_deref(), Some("Bearer KEY"));
                let body: Value = serde_json::from_str(&req.body).unwrap();
                assert_eq!(body["query"], "rust \"lang\"");
                assert_eq!(body["max_results"], 10);
                Reply::json(r#"{"results":[{"title":"Rust","url":"https://www.rust-lang.org/","content":"fast"},{"title":"dup","url":"http://rust-lang.org"}]}"#)
            } else {
                Reply::status(404, "")
            }
        })
        .await;
        let mut c = config(&server.base);
        c.searxng_url = format!("{}/searx", server.base);
        c.retries = 1;
        c.max_results = 5;
        c.apis = vec![SearchApi {
            id: "tavily".into(),
            name: "Tavily".into(),
            url: format!("{}/api/search", server.base),
            method: "POST".into(),
            body: r#"{"query": "{query}", "max_results": {count}}"#.into(),
            headers: [("Authorization".to_string(), "Bearer {key}".to_string())].into(),
            results_path: "results".into(),
            snippet_field: "content".into(),
            max_count: 20,
            ..Default::default()
        }];
        c.keys.insert("tavily".into(), "KEY".into());
        let client = reqwest::Client::new();
        let out = run("rust \"lang\"", &c, &client).await;
        assert!(out.ok, "{}", out.content);
        assert!(out.external);
        assert_eq!(
            out.content,
            "Results for \"rust \"lang\"\" from Tavily:\n1. Rust\n   https://www.rust-lang.org/\n   fast\nCite the URLs you use."
        );
        // SearXNG was asked twice (one retry), then the API once
        let seen = server.requests();
        assert_eq!(seen.iter().filter(|r| r.path.starts_with("/searx")).count(), 2);
        assert!(seen[0].path.contains("q=rust+%22lang%22&format=json"), "{}", seen[0].path);
    }

    #[tokio::test]
    async fn a_failure_tells_the_model_to_answer_alone_and_passes_on_the_hint() {
        let server =
            serve(|req| if req.path.starts_with("/ddg/") { Reply::json(r#"{"RelatedTopics":[]}"#) } else { Reply::status(404, "") }).await;
        let c = config(&server.base);
        let out = run("nothing", &c, &reqwest::Client::new()).await;
        assert!(!out.ok);
        assert!(out.content.starts_with("Web search failed. Answer from your own knowledge"), "{}", out.content);
        assert!(out.content.contains("Also tell the user: No search server"), "{}", out.content);
        assert!(out.summary.contains("DuckDuckGo Instant Answer: no results"), "{}", out.summary);
        // the DuckDuckGo request has the app's parameters
        assert!(server.requests()[0].path.contains("format=json&no_html=1&skip_disambig=1"));
        // a key that is missing is said, without a request
        let mut c = config(&server.base);
        c.duckduckgo = false;
        c.apis = vec![SearchApi { id: "b".into(), url: format!("{}/b?q={{query}}&key={{key}}", server.base), ..Default::default() }];
        c.hint = None;
        let out = run("x", &c, &reqwest::Client::new()).await;
        assert!(out.summary.contains("APIキーが未設定です"), "{}", out.summary);
        assert!(!out.content.contains("Also tell the user"));
    }

    #[tokio::test]
    async fn search_that_is_off_says_so() {
        let mut c = SearchConfig::from_settings(&Settings::default());
        c.enabled = false;
        let out = run("x", &c, &reqwest::Client::new()).await;
        assert_eq!(out.content, "Web search is turned off. Answer from your own knowledge and say so.");
    }
}
