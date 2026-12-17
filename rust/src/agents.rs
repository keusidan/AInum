//! Agents are roles, not models: extra instructions, the tools they may call, and the words that
//! suggest them. Requests select one per message from the words (attachments steer towards file
//! analysis); the user can always pin one.

#[derive(Debug)]
pub struct Agent {
    pub id: &'static str,
    pub name: &'static str,
    pub instructions: &'static str,
    /// the tools it may use; `*` for every tool
    pub tools: &'static [&'static str],
    pub keywords: &'static [&'static str],
}

const READ_TOOLS: &[&str] = &["read_file", "list_dir", "glob", "grep", "ask_user", "update_plan", "get_settings", "update_settings"];

pub static GENERAL: Agent = Agent {
    id: "general",
    name: "General Chat",
    instructions: "Answer conversationally. Use tools only when they are clearly needed.",
    tools: &[
        "read_file",
        "list_dir",
        "glob",
        "grep",
        "ask_user",
        "web_search",
        "http_request",
        "get_settings",
        "update_settings",
        "update_plan",
    ],
    keywords: &[],
};

pub static CODING: Agent = Agent {
    id: "coding",
    name: "Coding",
    instructions: "You are working in the user's repository. Read the code before changing it, keep changes small and in the style of the surrounding code, and prefer edit_file over rewriting whole files. Run the project's own build and tests with run_command when they exist and report what passed. Ask with ask_user when a key choice (language, platform, scope) is missing instead of guessing.",
    tools: &["*"],
    keywords: &[
        "作って",
        "実装",
        "コード",
        "プログラム",
        "関数",
        "バグ",
        "エラー",
        "直して",
        "修正",
        "テスト",
        "ビルド",
        "リファクタ",
        "code",
        "implement",
        "function",
        "bug",
        "fix",
        "test",
        "build",
        "refactor",
        "compile",
        "python",
        "java",
        "javascript",
        "typescript",
        "rust",
        "c++",
        "go ",
        "script",
        "スクリプト",
        "cargo",
        "npm",
        "make",
    ],
};

pub static RESEARCH: Agent = Agent {
    id: "research",
    name: "Research / Search",
    instructions: "Research the question. Search first, compare sources, and cite the URLs you rely on.",
    tools: &[
        "web_search",
        "http_request",
        "read_file",
        "list_dir",
        "glob",
        "grep",
        "ask_user",
        "get_settings",
        "update_settings",
        "update_plan",
    ],
    keywords: &["調べ", "検索", "最新", "ニュース", "比較", "ソース", "出典", "search", "latest", "news", "compare", "source"],
};

pub static ARTIFACT: Agent = Agent {
    id: "artifact",
    name: "Artifact",
    instructions: "Build a self-contained web page. Put all HTML, CSS and JavaScript in ONE file (write it with write_file when the user wants a file, else one ```html block); do not load external scripts. Add a short usage note.",
    tools: &["write_file", "read_file", "list_dir", "ask_user", "get_settings", "update_settings", "update_plan"],
    keywords: &[
        "html",
        "css",
        "webページ",
        "ウェブページ",
        "サイト",
        "ゲーム",
        "プレビュー",
        "artifact",
        "アーティファクト",
        "page",
        "game",
    ],
};

pub static FILE_ANALYSIS: Agent = Agent {
    id: "file-analysis",
    name: "File Analysis",
    instructions: "The user attached or pointed at files. Base the answer on their contents and quote the relevant parts.",
    tools: READ_TOOLS,
    keywords: &["ファイル", "添付", "要約", "解析", "読んで", "file", "attached", "summarize", "analyze"],
};

pub fn all() -> [&'static Agent; 5] {
    [&GENERAL, &CODING, &RESEARCH, &ARTIFACT, &FILE_ANALYSIS]
}

pub fn by_id(id: &str) -> Option<&'static Agent> {
    all().into_iter().find(|a| a.id == id)
}

impl Agent {
    pub fn allows(&self, tool: &str) -> bool {
        self.tools.contains(&"*")
            || self.tools.contains(&tool)
            || (tool.starts_with("mcp_") && self.tools.iter().any(|t| *t == "*" || *t == "http_request"))
    }
}

/// Agents with at least one hit, best first; ties keep the order of `[all]`.
pub fn rank(request: &str, has_attachments: bool) -> Vec<(&'static Agent, usize)> {
    let text = request.to_lowercase();
    let mut scored: Vec<(usize, &'static Agent, usize)> = all()
        .into_iter()
        .enumerate()
        .map(|(i, a)| {
            let hits =
                a.keywords.iter().filter(|k| text.contains(*k)).count() + if has_attachments && a.id == FILE_ANALYSIS.id { 2 } else { 0 };
            (i, a, hits)
        })
        .filter(|(_, _, h)| *h > 0)
        .collect();
    scored.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    scored.into_iter().map(|(_, a, h)| (a, h)).collect()
}

/// The agent for `[request]`: the pinned one, else the best by words, else `[fallback]` (the agent of the
/// session so far, so a short follow-up such as "続けて" keeps the role).
pub fn select(request: &str, has_attachments: bool, pinned: &str, fallback: Option<&'static Agent>) -> &'static Agent {
    if pinned != "auto"
        && let Some(a) = by_id(pinned)
    {
        return a;
    }
    match rank(request, has_attachments).first() {
        Some((a, _)) => a,
        None => fallback.unwrap_or(&CODING),
    }
}

/// Whether the words leave the choice open: nothing matched in a real sentence (20 characters or more), or
/// the best two tie. A short greeting is plainly general chat and needs no model.
pub fn is_ambiguous(request: &str, has_attachments: bool) -> bool {
    let ranked = rank(request, has_attachments);
    match ranked.as_slice() {
        [] => request.trim().chars().count() >= 20,
        [a, b, ..] => a.1 == b.1,
        _ => false,
    }
}

/// The longest answer the router may write, and how long it may take.
pub const ROUTER_MAX_TOKENS: u32 = 32;
pub const ROUTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// The strict JSON schema of the router's answer: `{"agent": "<id>"}` with one of the agents' ids.
pub fn router_schema() -> serde_json::Value {
    let ids: Vec<&str> = all().iter().map(|a| a.id).collect();
    serde_json::json!({
        "type": "object",
        "properties": { "agent": { "type": "string", "enum": ids } },
        "required": ["agent"],
        "additionalProperties": false,
    })
}

/// What the router model is told: the roles, and to answer with JSON only.
pub fn router_system() -> String {
    let mut b = String::from("Pick the one assistant role that fits the user's request best. Roles:\n");
    for a in all() {
        b.push_str(&format!("- {}: {}. {}\n", a.id, a.name, a.instructions));
    }
    b.push_str("Reply only with JSON like {\"agent\": \"general\"}.");
    b
}

/// The request as the router model reads it (its first 1000 characters).
pub fn router_user(request: &str, has_attachments: bool) -> String {
    let mut b = String::new();
    if has_attachments {
        b.push_str("(files attached)\n");
    }
    b.extend(request.chars().take(1000));
    b
}

/// The agent the router named, or None when its answer names none.
pub fn parse_router_answer(answer: &str) -> Option<&'static Agent> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#""agent"\s*:\s*"([a-z-]+)""#).unwrap());
    by_id(RE.captures(answer)?.get(1)?.as_str())
}

/// Asks `[model]` of `[provider]` which agent fits `[request]`: thinking off, at most [`ROUTER_MAX_TOKENS`],
/// within [`ROUTER_TIMEOUT`], with the strict schema as `response_format` (sent once more without it when the
/// provider refuses the request with 400 or 422). None on any failure or an answer that names no agent.
pub async fn route_with_model(
    client: &reqwest::Client,
    provider: &crate::provider::ProviderConfig,
    model: &str,
    api_key: Option<String>,
    request: &str,
    has_attachments: bool,
    timeout: std::time::Duration,
) -> Option<&'static Agent> {
    use crate::llm::{ChatRequest, Message, stream_chat};
    let m = provider.model(model).cloned().unwrap_or_else(|| crate::provider::ModelConfig { id: model.to_string(), ..Default::default() });
    let thinking = m.with_inferred_thinking(&provider.base_url).thinking;
    let messages = [Message::user(router_user(request, has_attachments))];
    let deadline = tokio::time::Instant::now() + timeout;
    let cancel = tokio_util::sync::CancellationToken::new();
    let mut with_schema = true;
    loop {
        let mut extra = thinking.body_fields(false, 0.0);
        if with_schema {
            extra.insert(
                "response_format".into(),
                serde_json::json!({ "type": "json_schema", "json_schema": { "name": "agent", "strict": true, "schema": router_schema() } }),
            );
        }
        let req = ChatRequest {
            provider,
            model,
            api_key: api_key.clone(),
            system: router_system(),
            messages: &messages,
            tools: &[],
            temperature: Some(m.temperature.unwrap_or(0.1)),
            top_p: Some(m.top_p.unwrap_or(1.0)),
            max_tokens: Some(ROUTER_MAX_TOKENS),
            extra,
            cache_key: None,
            pass_reasoning: false,
        };
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        let mut ignore = |_e: crate::llm::StreamEvent| {};
        let done = tokio::time::timeout(left, stream_chat(client, &req, &mut ignore, &cancel, left)).await;
        match done {
            Ok(Ok(c)) => return parse_router_answer(&c.text),
            Ok(Err(e)) if with_schema && matches!(e.status, Some(400) | Some(422)) => with_schema = false,
            _ => {
                cancel.cancel();
                return None;
            }
        }
    }
}

/// The agent for `[request]` with the model's help: the pinned one; else the words' choice when they are
/// clear (see [`is_ambiguous`]), when `[use_model]` is off, or when nothing matched and the session already
/// has an agent (a follow-up keeps its role); else the model's choice ([`route_with_model`]), falling back to
/// the words' choice ([`select`]) on any failure.
#[allow(clippy::too_many_arguments)]
pub async fn select_with_model(
    client: &reqwest::Client,
    provider: &crate::provider::ProviderConfig,
    model: &str,
    api_key: Option<String>,
    request: &str,
    has_attachments: bool,
    pinned: &str,
    fallback: Option<&'static Agent>,
    use_model: bool,
) -> &'static Agent {
    let by_rules = select(request, has_attachments, pinned, fallback);
    if (pinned != "auto" && by_id(pinned).is_some()) || !use_model || !is_ambiguous(request, has_attachments) {
        return by_rules;
    }
    if fallback.is_some() && rank(request, has_attachments).is_empty() {
        return by_rules;
    }
    route_with_model(client, provider, model, api_key, request, has_attachments, ROUTER_TIMEOUT).await.unwrap_or(by_rules)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{Reply, Server};
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn words_pick_the_agent() {
        assert_eq!(select("このバグを直して", false, "auto", None).id, "coding");
        assert_eq!(select("最新のニュースを調べて", false, "auto", None).id, "research");
        assert_eq!(select("これを読んで", true, "auto", None).id, "file-analysis");
        assert_eq!(select("こんにちは", false, "auto", Some(&GENERAL)).id, "general");
    }

    #[test]
    fn a_pinned_agent_wins() {
        assert_eq!(select("バグ", false, "research", None).id, "research");
    }

    #[test]
    fn ties_keep_the_listed_order() {
        // one coding word, one research word: coding is listed first
        assert_eq!(select("code search", false, "auto", None).id, "coding");
    }

    #[test]
    fn the_router_is_asked_only_when_the_words_leave_it_open() {
        assert!(!is_ambiguous("こんにちは", false));
        assert!(is_ambiguous("I would like to know more about the history of tea", false));
        assert!(is_ambiguous("code search", false));
        assert!(!is_ambiguous("fix the bug in this code", false));
    }

    #[test]
    fn the_router_prompt_and_answer() {
        let sys = router_system();
        assert!(sys.starts_with("Pick the one assistant role"));
        assert!(sys.contains("- coding: Coding. You are working"));
        assert!(sys.ends_with("Reply only with JSON like {\"agent\": \"general\"}."));
        assert_eq!(router_user("hi", true), "(files attached)\nhi");
        assert_eq!(router_user(&"x".repeat(1500), false).len(), 1000);
        assert_eq!(parse_router_answer("{\"agent\": \"research\"}").map(|a| a.id), Some("research"));
        assert!(parse_router_answer("{\"agent\": \"nobody\"}").is_none());
        let schema = router_schema();
        assert_eq!(schema["properties"]["agent"]["enum"].as_array().unwrap().len(), all().len());
        assert_eq!(schema["additionalProperties"], false);
    }

    #[test]
    fn coding_allows_everything_and_research_cannot_write() {
        assert!(CODING.allows("run_command"));
        assert!(!RESEARCH.allows("write_file"));
        assert!(RESEARCH.allows("mcp_x__y"));
        assert!(!FILE_ANALYSIS.allows("mcp_x__y"));
    }

    fn router_provider(base: &str) -> crate::provider::ProviderConfig {
        crate::provider::ProviderConfig { id: "r".into(), base_url: base.into(), ..Default::default() }
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    fn answer(text: &str) -> Reply {
        Reply::sse(&[json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]})])
    }

    #[tokio::test]
    async fn the_router_asks_for_the_strict_schema_and_reads_the_answer() {
        let server = Server::start(|_, _| answer("{\"agent\": \"research\"}"));
        let p = router_provider(&server.base);
        let got = route_with_model(&client(), &p, "deepseek-chat", None, "tell me about tea", false, ROUTER_TIMEOUT).await;
        assert_eq!(got.map(|a| a.id), Some("research"));
        let body = server.requests()[0].json();
        assert_eq!(body["max_tokens"], ROUTER_MAX_TOKENS);
        assert_eq!(body["temperature"], 0.1);
        assert_eq!(body["response_format"]["type"], "json_schema");
        assert_eq!(body["response_format"]["json_schema"]["strict"], true);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["content"], "tell me about tea");
        // a DeepSeek model is told not to think
        assert_eq!(body["thinking"]["type"], "disabled");
    }

    #[tokio::test]
    async fn a_refused_schema_is_dropped_and_a_slow_router_is_given_up() {
        let server = Server::start(|req, _| {
            if req.body.contains("response_format") {
                Reply::json(400, json!({"error": {"message": "response_format is not supported"}}))
            } else {
                answer("```json\n{\"agent\":\"artifact\"}\n```")
            }
        });
        let p = router_provider(&server.base);
        let got = route_with_model(&client(), &p, "m", None, "something open", false, ROUTER_TIMEOUT).await;
        assert_eq!(got.map(|a| a.id), Some("artifact"));
        assert_eq!(server.requests().len(), 2);

        let slow = Server::start(|_, _| {
            let mut r = answer("{\"agent\": \"coding\"}");
            r.delay = Duration::from_secs(3);
            r
        });
        let p = router_provider(&slow.base);
        let started = std::time::Instant::now();
        assert!(route_with_model(&client(), &p, "m", None, "x", false, Duration::from_millis(300)).await.is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn the_model_is_asked_only_when_the_words_leave_it_open() {
        let server = Server::start(|_, _| answer("{\"agent\": \"research\"}"));
        let p = router_provider(&server.base);
        let c = client();
        // clear words: no request
        assert_eq!(select_with_model(&c, &p, "m", None, "fix the bug in this code", false, "auto", None, true).await.id, "coding");
        // pinned, or the model's help switched off: no request
        let open = "I would like to know more about the history of tea";
        assert_eq!(select_with_model(&c, &p, "m", None, open, false, "artifact", None, true).await.id, "artifact");
        assert_eq!(select_with_model(&c, &p, "m", None, open, false, "auto", None, false).await.id, "coding");
        // a follow-up with no matching words keeps the session's agent
        assert_eq!(select_with_model(&c, &p, "m", None, open, false, "auto", Some(&ARTIFACT), true).await.id, "artifact");
        assert!(server.requests().is_empty());
        // open words: the model decides
        assert_eq!(select_with_model(&c, &p, "m", None, open, false, "auto", None, true).await.id, "research");
        assert_eq!(server.requests().len(), 1);
        // a broken router falls back to the words (with nothing matched, the coding agent)
        let broken = Server::start(|_, _| Reply::json(500, json!({"error": "down"})));
        let p = router_provider(&broken.base);
        assert_eq!(select_with_model(&c, &p, "m", None, open, false, "auto", None, true).await.id, "coding");
    }
}
