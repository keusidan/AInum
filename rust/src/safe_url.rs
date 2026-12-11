//! Safe web URL filtering for links returned by models.

/// The address to show for a link that came from a model: only http(s), without a user name (a way
/// to make a bad host look like a good one).
pub fn safe_web_url(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() || text.len() > 4096 || text.chars().any(char::is_control) {
        return None;
    }
    if text.split_once("://").is_none_or(|(_, rest)| rest.starts_with('/') || rest.starts_with('\\')) {
        return None;
    }
    let u = url::Url::parse(text).ok()?;
    if !matches!(u.scheme(), "http" | "https")
        || u.host_str().is_none_or(str::is_empty)
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return None;
    }
    Some(u.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_http_and_https_urls() {
        assert_eq!(safe_web_url("https://a.test/").as_deref(), Some("https://a.test/"));
        assert_eq!(safe_web_url("  HTTPS://Example.com/x\n").as_deref(), Some("https://example.com/x"));
        assert_eq!(safe_web_url("http://192.168.0.10:8080/search?q=a b").as_deref(), Some("http://192.168.0.10:8080/search?q=a%20b"));
    }

    #[test]
    fn rejects_unsafe_or_malformed_urls() {
        assert!(safe_web_url("https://good.test@evil.test/").is_none());
        assert!(safe_web_url("https:///no-host").is_none());
        assert!(safe_web_url("https://\\no-host").is_none());
        assert!(safe_web_url("https://\\127.0.0.1/").is_none());
        assert!(safe_web_url("ja\tvascript:alert(1)").is_none());
        assert!(safe_web_url("https://a.test/\r\nx").is_none());
        assert!(safe_web_url("file:///etc/passwd").is_none());
        assert!(safe_web_url("javascript:alert(1)").is_none());
        assert!(safe_web_url("").is_none());
    }
}
