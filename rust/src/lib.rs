pub mod agents;
pub mod cloudflare;
pub mod collab;
pub mod compaction;
pub mod delegation;
pub mod diff;
pub mod http;
pub mod llm;
pub mod model_hints;
pub mod permissions;
pub mod plan_graph;
pub mod prompt;
pub mod proved;
pub mod provider;
pub mod responses;
pub mod safe_url;
pub mod secrets;
pub mod segmenter;
pub mod settings_spec;
#[cfg(test)]
pub(crate) mod test_server;
pub mod titles;
pub mod tokens;

/// `[text]` cut to `[max]` characters, keeping the start and the end.
pub fn clip_middle(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let head = max * 2 / 3;
    let tail = max - head;
    let h: String = text.chars().take(head).collect();
    let t: String = text.chars().skip(n - tail).collect();
    format!("{h}\n[… {} characters left out …]\n{t}", n - max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_keeps_both_ends() {
        let t = format!("{}{}", "a".repeat(100), "b".repeat(100));
        let c = clip_middle(&t, 30);
        assert!(c.starts_with("aaaa") && c.ends_with("bbbb") && c.contains("170 characters"));
    }

    #[test]
    fn clip_returns_short_text_unchanged() {
        assert_eq!(clip_middle("hello", 10), "hello");
    }
}
