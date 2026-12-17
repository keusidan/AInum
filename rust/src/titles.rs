//! Has a model write the title of a conversation from its first question and answer, as the app does.

use std::time::Duration;

use std::sync::LazyLock;

use regex::Regex;
use tokio_util::sync::CancellationToken;

use crate::llm::{self, ChatRequest, Message};
use crate::provider::{ModelConfig, ProviderConfig};

/// How much of the question and of the answer the model reads: the start says what it is about.
pub const READ_CHARS: usize = 600;

/// How long the model may take; a title is a nicety and the conversation has one without it.
pub const TIMEOUT: Duration = Duration::from_secs(45);

/// The longest reply asked for: a title is a few words, but a reasoning model that cannot be told not to
/// think still needs room.
pub const MAX_TOKENS: u32 = 1024;

/// The title the app uses when none is set (`titleMaxChars`).
pub const DEFAULT_MAX_CHARS: usize = 30;

/// What the model is told. It answers with the title only.
pub fn instruction(max_chars: usize) -> String {
    format!(
        "Write a short title for this conversation, in the language the user wrote in. At most {max_chars} characters. Reply with the title only: no quotes, no \"Title:\", no full stop."
    )
}

fn cut(text: &str) -> String {
    let t = text.trim();
    if t.chars().count() > READ_CHARS { t.chars().take(READ_CHARS).collect() } else { t.to_string() }
}

/// The user message the model reads.
pub fn request_text(question: &str, answer: &str) -> String {
    format!("User:\n{}\n\nAssistant:\n{}", cut(question), cut(answer))
}

static RE_THINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<think>[\s\S]*?</think>").unwrap());
static RE_LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(title|タイトル)\s*[:：]\s*").unwrap());
static RE_HASHES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#+\s*").unwrap());
static RE_MARKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*_`]").unwrap());
static RE_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[。．.!！]+$").unwrap());

/// The title in a model's answer: the first line, without the quotes, the "Title:" label and the Markdown
/// marks around it, cut to `[max_chars]` characters; None when nothing is left.
pub fn clean(answer: &str, max_chars: usize) -> Option<String> {
    let without = RE_THINK.replace_all(answer, "");
    let mut text = without.trim().to_string();
    if let Some(line) = text.split('\n').find(|l| !l.trim().is_empty()) {
        text = line.trim().to_string();
    }
    text = RE_LABEL.replace(&text, "").to_string();
    text = RE_HASHES.replace(&text, "").to_string();
    text = RE_MARKS.replace_all(&text, "").trim().to_string();
    // quotes (ASCII, curly, Japanese brackets) around the whole title
    const PAIRS: [(char, char); 7] = [('"', '"'), ('\'', '\''), ('“', '”'), ('「', '」'), ('『', '』'), ('【', '】'), ('《', '》')];
    loop {
        let chars: Vec<char> = text.chars().collect();
        if chars.len() < 2 {
            break;
        }
        let (first, last) = (chars[0], chars[chars.len() - 1]);
        if !PAIRS.iter().any(|(a, b)| *a == first && *b == last) {
            break;
        }
        text = chars[1..chars.len() - 1].iter().collect::<String>().trim().to_string();
    }
    text = RE_END.replace(&text, "").trim().to_string();
    if text.is_empty() {
        return None;
    }
    Some(if text.chars().count() > max_chars { text.chars().take(max_chars).collect() } else { text })
}

/// The title `[model]` of `[provider]` gives the conversation that began with `[question]` and `[answer]`,
/// or None when it gave nothing usable (an error, silence, an empty line, or no answer within [`TIMEOUT`]).
/// Thinking is asked to be off; the reply is at most [`MAX_TOKENS`] at temperature 0.3.
pub async fn make_title(
    client: &reqwest::Client,
    provider: &ProviderConfig,
    model: &str,
    api_key: Option<String>,
    question: &str,
    answer: &str,
    max_chars: usize,
) -> Option<String> {
    make_title_within(client, provider, model, api_key, question, answer, max_chars, TIMEOUT).await
}

/// [`make_title`] with the time limit given.
#[allow(clippy::too_many_arguments)]
pub async fn make_title_within(
    client: &reqwest::Client,
    provider: &ProviderConfig,
    model: &str,
    api_key: Option<String>,
    question: &str,
    answer: &str,
    max_chars: usize,
    timeout: Duration,
) -> Option<String> {
    let m = provider.model(model).cloned().unwrap_or_else(|| ModelConfig { id: model.to_string(), ..Default::default() });
    let thinking = m.with_inferred_thinking(&provider.base_url).thinking;
    let messages = [Message::user(request_text(question, answer))];
    let req = ChatRequest {
        provider,
        model,
        api_key,
        system: instruction(max_chars),
        messages: &messages,
        tools: &[],
        temperature: Some(0.3),
        top_p: None,
        max_tokens: Some(MAX_TOKENS),
        extra: thinking.body_fields(false, 0.0),
        cache_key: None,
        pass_reasoning: false,
    };
    let cancel = CancellationToken::new();
    let mut ignore = |_e: llm::StreamEvent| {};
    let done = tokio::time::timeout(timeout, llm::stream_chat(client, &req, &mut ignore, &cancel, timeout)).await;
    cancel.cancel();
    match done {
        Ok(Ok(c)) => clean(&c.text, max_chars),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{Reply, Server};
    use serde_json::json;

    #[test]
    fn clean_takes_the_first_line_without_marks() {
        assert_eq!(clean("Title: \"Rust の非同期\"", 30).as_deref(), Some("Rust の非同期"));
        // the full stop is taken off after the quotes, as the app does, so the brackets stay here
        assert_eq!(clean("<think>hmm</think>\n\n## **「猫の名前」**。\nmore", 30).as_deref(), Some("「猫の名前」"));
        assert_eq!(clean("## **「猫の名前」**", 30).as_deref(), Some("猫の名前"));
        assert_eq!(clean("タイトル：『旅行の計画』", 30).as_deref(), Some("旅行の計画"));
        assert_eq!(clean("A very long title indeed", 6).as_deref(), Some("A very"));
        assert_eq!(clean("  \n", 30), None);
        assert_eq!(clean("\"\"", 30), None);
    }

    #[test]
    fn the_request_reads_the_start_of_both() {
        let long = "あ".repeat(700);
        let t = request_text(&long, " ok ");
        assert!(t.starts_with("User:\n") && t.ends_with("\n\nAssistant:\nok"));
        assert_eq!(t.chars().filter(|c| *c == 'あ').count(), READ_CHARS);
        assert!(instruction(30).contains("At most 30 characters"));
    }

    #[tokio::test]
    async fn a_title_is_asked_for_and_cleaned() {
        let server = Server::start(|_, _| {
            Reply::sse(&[json!({"choices": [{"delta": {"content": "Title: \"Tea history\"\nExtra"}, "finish_reason": "stop"}]})])
        });
        let p = ProviderConfig { id: "t".into(), base_url: server.base.clone(), ..Default::default() };
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let t = make_title(&client, &p, "deepseek-chat", Some("k".into()), "Tell me about tea", "Tea is old.", 30).await;
        assert_eq!(t.as_deref(), Some("Tea history"));
        let sent = &server.requests()[0];
        let body = sent.json();
        assert_eq!(body["temperature"], 0.3);
        assert_eq!(body["max_tokens"], MAX_TOKENS);
        assert_eq!(body["messages"][0]["content"], instruction(30));
        assert_eq!(body["messages"][1]["content"], request_text("Tell me about tea", "Tea is old."));
        assert_eq!(body["thinking"]["type"], "disabled");
        assert_eq!(sent.header("authorization"), Some("Bearer k"));
    }

    #[tokio::test]
    async fn no_title_from_an_error_or_a_slow_model() {
        let failing = Server::start(|_, _| Reply::json(500, json!({"error": "down"})));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let p = ProviderConfig { base_url: failing.base.clone(), ..Default::default() };
        assert!(make_title(&client, &p, "m", None, "q", "a", 30).await.is_none());
        let slow = Server::start(|_, _| {
            let mut r = Reply::sse(&[json!({"choices": [{"delta": {"content": "late"}}]})]);
            r.delay = Duration::from_secs(3);
            r
        });
        let p = ProviderConfig { base_url: slow.base.clone(), ..Default::default() };
        let started = std::time::Instant::now();
        assert!(make_title_within(&client, &p, "m", None, "q", "a", 30, Duration::from_millis(300)).await.is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
