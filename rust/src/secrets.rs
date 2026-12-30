//! Keys and tokens: placeholders, id normalization, allowed destination host validation (SSRF
//! protection), and multi-encoding secret redaction.

use std::collections::BTreeMap;
use std::net::Ipv6Addr;
use std::sync::LazyLock;

use base64::Engine;
use regex::Regex;

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{\s*secret\s*:\s*([A-Za-z0-9][A-Za-z0-9_.\-]{0,63})\s*\}\}").unwrap());

/// `{{secret:NAME}}` placeholders in model-written text.
pub mod placeholders {
    use super::*;

    pub fn has_any(text: &str) -> bool {
        PLACEHOLDER.is_match(text)
    }

    /// The ids in `[text]`, lower-case, each once, in the order they appear.
    pub fn ids_in(text: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in PLACEHOLDER.captures_iter(text) {
            let id = c[1].to_lowercase();
            if !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    /// `[text]` with each placeholder replaced by what `[value_of]` says; an unknown id is left as written.
    pub fn substitute(text: &str, value_of: impl Fn(&str) -> Option<String>) -> String {
        PLACEHOLDER.replace_all(text, |c: &regex::Captures| value_of(&c[1].to_lowercase()).unwrap_or_else(|| c[0].to_string())).into_owned()
    }
}

/// Ids made from names (`Gemini (無料枠)` -> `gemini`).
pub fn slug(name: &str) -> String {
    let half: String = name
        .chars()
        .map(|c| match c as u32 {
            0xff01..=0xff5e => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            0x3000 => ' ',
            _ => c,
        })
        .collect();
    let lower = half.to_lowercase();
    let mut out = String::new();
    let mut dash = false;
    for c in lower.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

pub fn valid_id(id: &str) -> bool {
    static VALID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9_.\-]{0,63}$").unwrap());
    VALID.is_match(id)
}

/// `AINUM_SECRET_<ID>` with the id upper-cased and anything but letters and digits turned into `_`.
pub fn env_name(id: &str) -> String {
    format!("AINUM_SECRET_{}", env_body(id))
}

/// The name [`env_name`] had before the command line was called `ainum` (`ARCE_SECRET_<ID>`), still read
/// when the new one is not set.
pub fn legacy_env_name(id: &str) -> String {
    format!("ARCE_SECRET_{}", env_body(id))
}

fn env_body(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect()
}

/// Where a secret may be sent. Every rule refuses the way an attacker would write the address.
pub mod hosts {
    use super::*;

    /// Why `[url]` may not carry a secret to `[allowed]` hosts, or `None` when it may.
    pub fn problem(url: &str, allowed: &[String], allow_insecure: bool) -> Option<String> {
        let text = url.trim();
        if text.is_empty() {
            return Some("The address is empty".into());
        }
        if text.chars().any(|c| c.is_whitespace() || c == '\\' || c.is_control()) {
            return Some("The address contains whitespace, a backslash or a control character".into());
        }
        let Some(after_scheme) = text.split_once("://").map(|(_, rest)| rest) else {
            return Some("Not a full URL (https://…)".into());
        };
        let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('%') {
            return Some("The host contains encoded characters (%…)".into());
        }
        let Ok(parsed) = url::Url::parse(text) else {
            return Some("Cannot read it as a URL".into());
        };
        let scheme = parsed.scheme().to_ascii_lowercase();
        if scheme != "https" && !(allow_insecure && scheme == "http") {
            return Some(if scheme == "http" {
                "Secrets cannot be sent over http (unencrypted)".into()
            } else {
                "Secrets can only be sent to https addresses".into()
            });
        }
        if authority.contains('@') || !parsed.username().is_empty() || parsed.password().is_some() {
            return Some("The address contains a user name (user@host). The real destination differs from how it looks".into());
        }
        let raw_host = match parsed.host() {
            Some(url::Host::Domain(d)) => d.to_string(),
            Some(url::Host::Ipv4(a)) => a.to_string(),
            Some(url::Host::Ipv6(a)) => a.to_string(),
            None => String::new(),
        };
        // the URL parser turns `0x7f.1` into 127.0.0.1; read what was written as well
        let written = written_host(authority);
        let Some(host) = normalize(&raw_host) else {
            return Some("The host is empty or written in a form that is not accepted".into());
        };
        if let Some(w) = normalize(written)
            && is_private(&w)
        {
            return Some(format!("The host ({w}) is this device or its private network"));
        }
        if is_private(&host) {
            return Some(format!("The host ({host}) is this device or its private network"));
        }
        if !allows(&host, allowed) {
            let list = if allowed.is_empty() { "none".to_string() } else { allowed.join(", ") };
            return Some(format!("This secret cannot be sent to {host} (allowed hosts: {list})"));
        }
        None
    }

    /// The host as written in an authority (`host:port`, `[v6]:port`), without the port.
    fn written_host(authority: &str) -> &str {
        if let Some(rest) = authority.strip_prefix('[') {
            return rest.split(']').next().unwrap_or("");
        }
        match authority.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => h,
            _ => authority,
        }
    }

    /// The host in lower case without a trailing dot; None for an empty one or one with characters other
    /// than letters, digits, dots and hyphens (and the colons of an IPv6 literal).
    pub fn normalize(host: &str) -> Option<String> {
        let h = host.trim().to_lowercase();
        let h = h.trim_end_matches('.');
        if h.is_empty() {
            return None;
        }
        if h.contains(':') {
            return h.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.').then(|| h.to_string());
        }
        static NAME: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[a-z0-9]([a-z0-9\-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9\-]*[a-z0-9])?)*$").unwrap());
        NAME.is_match(h).then(|| h.to_string())
    }

    /// Whether `[host]` is one of `[allowed]`: the same name, `*.example.com` for names under it (not the
    /// name itself), or `*` for any. An entry may be written as a URL.
    pub fn allows(host: &str, allowed: &[String]) -> bool {
        let Some(host) = normalize(host) else {
            return false;
        };
        for raw in allowed {
            let mut entry = raw.trim().to_lowercase();
            if entry.is_empty() {
                continue;
            }
            if entry == "*" {
                return true;
            }
            if entry.contains("://") {
                entry = url::Url::parse(&entry).ok().and_then(|u| u.host_str().and_then(normalize)).unwrap_or_default();
            }
            if entry.is_empty() {
                continue;
            }
            if let Some(domain) = entry.strip_prefix("*.") {
                if let Some(dom) = normalize(domain) {
                    let suffix = format!(".{dom}");
                    if host.ends_with(&suffix) && host.len() > suffix.len() {
                        return true;
                    }
                }
            } else if normalize(&entry).as_deref() == Some(host.as_str()) {
                return true;
            }
        }
        false
    }

    /// Inside the device or the local network, or written so that it cannot be told.
    pub fn is_private(host: &str) -> bool {
        let h = host.trim().to_lowercase();
        let h = h.trim_end_matches('.');
        if h.is_empty() || h == "localhost" || h.ends_with(".localhost") {
            return true;
        }
        if h.contains(':') {
            return private_v6(h);
        }
        let parts: Vec<&str> = h.split('.').collect();
        let numeric_looking = !parts.is_empty()
            && parts.iter().all(|p| {
                !p.is_empty()
                    && (p.chars().all(|c| c.is_ascii_digit())
                        || p.strip_prefix("0x").is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_hexdigit())))
            });
        if numeric_looking {
            let plain = parts.len() == 4
                && parts.iter().all(|p| {
                    !p.is_empty()
                        && p.len() <= 3
                        && p.chars().all(|c| c.is_ascii_digit())
                        && (p.len() == 1 || !p.starts_with('0'))
                        && p.parse::<u16>().is_ok_and(|n| n <= 255)
                });
            if !plain {
                return true;
            }
            let o: Vec<u8> = parts.iter().map(|p| p.parse().unwrap()).collect();
            return private_v4(&o);
        }
        if !h.contains('.') {
            return true;
        }
        [".local", ".internal", ".lan", ".home", ".corp", ".intranet", ".private", ".home.arpa"].iter().any(|s| h.ends_with(s))
    }

    fn private_v4(o: &[u8]) -> bool {
        let (a, b) = (o[0], o[1]);
        a == 0
            || a == 10
            || a == 127
            || (a == 100 && (64..=127).contains(&b))
            || (a == 169 && b == 254)
            || (a == 172 && (16..=31).contains(&b))
            || (a == 192 && b == 0 && o[2] == 0)
            || (a == 192 && b == 168)
            || (a == 198 && (b == 18 || b == 19))
            || a >= 224
    }

    fn private_v6(h: &str) -> bool {
        let Ok(addr) = h.parse::<Ipv6Addr>() else {
            return true;
        };
        let b = addr.octets();
        if b.iter().all(|x| *x == 0) {
            return true;
        }
        if b[..15].iter().all(|x| *x == 0) && b[15] == 1 {
            return true;
        }
        // ULA fc00::/7, link-local fe80::/10, site-local fec0::/10, multicast ff00::/8
        if (b[0] & 0xfe) == 0xfc || (b[0] == 0xfe && (b[1] & 0x80) == 0x80) || b[0] == 0xff {
            return true;
        }
        // NAT64 64:ff9b::/96 and local-use NAT64 64:ff9b:1::/48
        if b[0] == 0x00
            && b[1] == 0x64
            && b[2] == 0xff
            && b[3] == 0x9b
            && (b[4..12].iter().all(|x| *x == 0) || (b[4] == 0x00 && b[5] == 0x01))
        {
            return true;
        }
        // 6to4 2002::/16, Teredo 2001::/32, Discard-Only 100::/64
        let seg = addr.segments();
        if seg[0] == 0x2002 || (seg[0] == 0x2001 && seg[1] == 0x0000) || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0) {
            return true;
        }
        // IPv4-translated ::ffff:0:0:0/96
        if b[..8].iter().all(|x| *x == 0) && b[8] == 0xff && b[9] == 0xff && b[10] == 0 && b[11] == 0 {
            return true;
        }
        let mapped = b[..10].iter().all(|x| *x == 0) && b[10] == 0xff && b[11] == 0xff;
        let compatible = b[..12].iter().all(|x| *x == 0);
        if mapped || compatible {
            return private_v4(&b[12..16]);
        }
        false
    }

    /// The hosts of `scheme://…` addresses written in `[text]`, each once.
    pub fn in_text(text: &str) -> Vec<String> {
        static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[a-zA-Z][a-zA-Z0-9+.\-]*://[^\s'"`<>)\]}|;,]+"#).unwrap());
        let mut out: Vec<String> = Vec::new();
        for m in URL.find_iter(text) {
            let raw = m.as_str();
            let host = url::Url::parse(raw)
                .ok()
                .and_then(|u| u.host_str().map(|h| normalize(h).unwrap_or_else(|| h.to_string())))
                .unwrap_or_else(|| raw.to_string());
            if !out.contains(&host) {
                out.push(host);
            }
        }
        out
    }
}

/// Takes the values of secrets out of a text, in the forms they turn up in: as they are, URL-encoded,
/// escaped for JSON, as `\uXXXX`, as HTML entities, in hex and in base64 (both alphabets, with and
/// without padding, and at the three alignments a value may have inside a longer base64 text).
pub mod redaction {
    use super::*;

    pub const MIN_LENGTH: usize = 4;
    pub const MIN_ALIGNED_LENGTH: usize = 8;

    fn percent(value: &str, plus_for_space: bool) -> String {
        let mut out = String::new();
        for b in value.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
                b' ' if plus_for_space => out.push('+'),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    }

    fn aligned(engine: &base64::engine::GeneralPurpose, bytes: &[u8], offset: usize) -> String {
        let mut padded = vec![0u8; offset];
        padded.extend_from_slice(bytes);
        let text = engine.encode(&padded).replace('=', "");
        let head = [0, 2, 3][offset];
        let tail = if (bytes.len() + offset).is_multiple_of(3) { 0 } else { 1 };
        if text.len() <= head + tail {
            return String::new();
        }
        text[head..text.len() - tail].to_string()
    }

    /// The forms of `[value]` that are looked for, longest first.
    pub fn variants(value: &str) -> Vec<String> {
        if value.chars().count() < MIN_LENGTH {
            return vec![];
        }
        let bytes = value.as_bytes();
        let std = base64::engine::general_purpose::STANDARD.encode(bytes);
        let url = base64::engine::general_purpose::URL_SAFE.encode(bytes);
        let json = serde_json::to_string(value).unwrap();
        let escaped = json[1..json.len() - 1].to_string();
        let mut forms: Vec<String> = vec![
            value.to_string(),
            percent(value, false),
            percent(value, true),
            escaped.replace('/', "\\/"),
            escaped,
            std.replace('=', ""),
            std,
            url.replace('=', ""),
            url,
            value.encode_utf16().map(|u| format!("\\u{u:04x}")).collect(),
            value.encode_utf16().map(|u| format!("\\u{u:04X}")).collect(),
            bytes.iter().map(|b| format!("{b:02x}")).collect(),
            bytes.iter().map(|b| format!("{b:02X}")).collect(),
            value.chars().map(|c| format!("&#{};", c as u32)).collect(),
            value.chars().map(|c| format!("&#x{:x};", c as u32)).collect(),
        ];
        for engine in [&base64::engine::general_purpose::STANDARD, &base64::engine::general_purpose::URL_SAFE] {
            for offset in 0..3 {
                let piece = aligned(engine, bytes, offset);
                if piece.len() >= MIN_ALIGNED_LENGTH {
                    forms.push(piece);
                }
            }
        }
        forms.retain(|f| f.chars().count() >= MIN_LENGTH);
        forms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        forms.dedup();
        forms
    }

    /// `[text]` with every form of every value replaced by `[secret:<id>]`. With `[trim_tail]`, a tail that is
    /// the start of a form (a value still being written) is removed too.
    pub fn redact(text: &str, id_to_value: &BTreeMap<String, String>, trim_tail: bool) -> String {
        let mut all: Vec<(String, &str)> = Vec::new();
        for (id, value) in id_to_value {
            for form in variants(value) {
                all.push((form, id.as_str()));
            }
        }
        all.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.1.cmp(b.1)));

        let mut spans: Vec<(usize, usize, &str)> = Vec::new();
        for (form, id) in &all {
            let mut search_from = 0;
            while let Some(rel) = text[search_from..].find(form.as_str()) {
                let start = search_from + rel;
                let end = start + form.len();
                spans.push((start, end, *id));
                let step = text[start..].chars().next().map_or(1, char::len_utf8);
                search_from = start + step;
            }
        }
        spans.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)).then_with(|| a.2.cmp(b.2)));

        let mut merged: Vec<(usize, usize, Vec<&str>)> = Vec::new();
        for (s, e, id) in spans {
            if let Some(last) = merged.last_mut()
                && s < last.1
            {
                if e > last.1 {
                    last.1 = e;
                    if !last.2.contains(&id) {
                        last.2.push(id);
                    }
                }
                continue;
            }
            merged.push((s, e, vec![id]));
        }

        let mut out = String::with_capacity(text.len());
        let mut cursor = 0usize;
        let mut protected_end = 0usize;
        for (start, end, ids) in merged {
            out.push_str(&text[cursor..start]);
            for id in ids {
                out.push_str(&format!("[secret:{id}]"));
            }
            protected_end = out.len();
            cursor = end;
        }
        out.push_str(&text[cursor..]);

        if !trim_tail {
            return out;
        }
        let tail = &out[protected_end..];
        let mut cut = 0usize;
        for (form, _) in &all {
            let char_offsets: Vec<usize> = form.char_indices().map(|(idx, _)| idx).collect();
            if char_offsets.len() <= MIN_LENGTH {
                continue;
            }
            for &byte_len in char_offsets[MIN_LENGTH..].iter().rev() {
                if byte_len <= cut {
                    break;
                }
                if byte_len <= tail.len() && tail.ends_with(&form[..byte_len]) {
                    cut = byte_len;
                    break;
                }
            }
        }
        if cut == 0 { out } else { out[..out.len() - cut].to_string() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn placeholders_are_found_once_and_lowercased() {
        let t = "a {{secret:Gem}} b {{ secret : gem }} {{secret:other.key}}";
        assert_eq!(placeholders::ids_in(t), vec!["gem", "other.key"]);
        let out = placeholders::substitute(t, |id| (id == "gem").then(|| "V".to_string()));
        assert_eq!(out, "a V b V {{secret:other.key}}");
    }

    #[test]
    fn slug_makes_ids_from_names() {
        assert_eq!(slug("Gemini (無料枠)"), "gemini");
        assert_eq!(slug("ＯｐｅｎＡＩ　Key"), "openai-key");
        assert_eq!(slug("日本語"), "");
    }

    #[test]
    fn hosts_accept_only_bound_https_hosts() {
        let a = allowed(&["api.example.com"]);
        assert!(hosts::problem("https://api.example.com/v1?key=x", &a, false).is_none());
        assert!(hosts::problem("http://api.example.com/", &a, false).is_some());
        assert!(hosts::problem("http://api.example.com/", &a, true).is_none());
        assert!(hosts::problem("https://evil.example/", &a, false).is_some());
        assert!(hosts::problem("https://api.example.com@evil.example/", &a, false).is_some());
        assert!(hosts::problem("https://api%2eexample.com/", &a, false).is_some());
        assert!(hosts::problem("https://api.example.com /", &a, false).is_some());
    }

    #[test]
    fn wildcard_covers_subdomains_only() {
        let a = allowed(&["*.example.com"]);
        assert!(hosts::allows("api.example.com", &a));
        assert!(!hosts::allows("example.com", &a));
        assert!(!hosts::allows("evil-example.com", &a));
        assert!(hosts::allows("anything.test", &allowed(&["*"])));
    }

    #[test]
    fn private_addresses_are_refused_in_every_spelling() {
        let any = allowed(&["*"]);
        for url in [
            "https://localhost/",
            "https://127.0.0.1/",
            "https://10.1.2.3/",
            "https://192.168.0.1/",
            "https://172.16.0.1/",
            "https://169.254.169.254/",
            "https://[::1]/",
            "https://[::ffff:127.0.0.1]/",
            "https://[fd00::1]/",
            "https://2130706433/",
            "https://0x7f000001/",
            "https://0177.0.0.1/",
            "https://printer/",
            "https://nas.local/",
            "https://metadata.internal/",
            "https://nas.home.arpa/",
        ] {
            assert!(hosts::problem(url, &any, false).is_some(), "{url} should be refused");
        }
        assert!(hosts::problem("https://8.8.8.8/", &any, false).is_none());
    }

    #[test]
    fn hosts_in_text_finds_written_addresses() {
        let h = hosts::in_text("curl -s https://API.example.com/x && wget 'http://other.test/y'");
        assert_eq!(h, vec!["api.example.com", "other.test"]);
    }

    #[test]
    fn redaction_covers_encodings() {
        let mut m = BTreeMap::new();
        m.insert("k".to_string(), "s3cr3t/value+x".to_string());
        let b64 = base64::engine::general_purpose::STANDARD.encode("s3cr3t/value+x");
        let text = format!(
            "raw s3cr3t/value+x url s3cr3t%2Fvalue%2Bx json s3cr3t\\/value+x b64 {b64} hex {}",
            "s3cr3t/value+x".bytes().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let out = redaction::redact(&text, &m, false);
        assert!(!out.contains("s3cr3t"), "{out}");
        assert!(!out.contains(&b64));
        assert_eq!(out.matches("[secret:k]").count(), 5);
    }

    #[test]
    fn redaction_finds_values_inside_longer_base64() {
        let mut m = BTreeMap::new();
        m.insert("k".to_string(), "token-123456".to_string());
        for prefix in ["", "a", "ab"] {
            let whole = base64::engine::general_purpose::STANDARD.encode(format!("{prefix}token-123456 and more"));
            let out = redaction::redact(&whole, &m, false);
            assert!(out.contains("[secret:k]"), "prefix {prefix:?}: {out}");
        }
    }

    #[test]
    fn redaction_trims_a_cut_tail() {
        let mut m = BTreeMap::new();
        m.insert("k".to_string(), "abcdefghij".to_string());
        assert_eq!(redaction::redact("value: abcdef", &m, true), "value: ");
        assert_eq!(redaction::redact("value: abc", &m, true), "value: abc");
    }

    #[test]
    fn short_values_are_not_redacted() {
        let mut m = BTreeMap::new();
        m.insert("k".to_string(), "abc".to_string());
        assert_eq!(redaction::redact("abc abc", &m, false), "abc abc");
    }

    #[test]
    fn env_names_are_upper_snake() {
        assert_eq!(env_name("open-router.key"), "AINUM_SECRET_OPEN_ROUTER_KEY");
        assert_eq!(legacy_env_name("open-router.key"), "ARCE_SECRET_OPEN_ROUTER_KEY");
    }

    #[test]
    fn hosts_block_extended_v6_and_allow_hex_tlds_and_dot_wildcards() {
        let any = allowed(&["*"]);
        for url in [
            "https://[64:ff9b::127.0.0.1]/",
            "https://[64:ff9b::169.254.169.254]/",
            "https://[2002:7f00:0001::1]/",
            "https://[2001:0:4136:e378:8000:63bf:3fff:fdd2]/",
            "https://[2001:0:7f00:1::1]/",
            "https://[100::1]/",
            "https://[fec0::1]/",
            "https://[::ffff:0:127.0.0.1]/",
        ] {
            assert!(hosts::problem(url, &any, false).is_some(), "{url} should be refused");
        }
        assert!(hosts::problem("https://[2001:4860:4860::8888]/", &any, false).is_none());
        assert!(!hosts::is_private("2001:4860:4860::8888"));
        assert!(hosts::is_private("2001:0:7f00:1::1"));
        assert!(hosts::is_private("100::1"));
        assert!(hosts::problem("https://42.be/", &any, false).is_none());
        assert!(hosts::problem("https://1234.de/", &any, false).is_none());
        assert!(!hosts::is_private("42.be"));
        assert!(!hosts::is_private("1234.de"));
        assert!(hosts::is_private("0x7f.1"));
        assert!(!hosts::allows("badexample.com", &allowed(&["*example.com"])));
    }

    #[test]
    fn redaction_merges_overlaps_protects_markers_and_counts_chars() {
        let mut m = BTreeMap::new();
        m.insert("k1".to_string(), "12345".to_string());
        m.insert("k2".to_string(), "56789".to_string());
        assert_eq!(redaction::redact("tok=123456789", &m, false), "tok=[secret:k1][secret:k2]");

        let mut col = BTreeMap::new();
        col.insert("abcd".to_string(), "wxyz1234".to_string());
        col.insert("k1".to_string(), "abcd".to_string());
        assert_eq!(redaction::redact("val=wxyz1234", &col, false), "val=[secret:abcd]");

        let mut sec = BTreeMap::new();
        sec.insert("k1".to_string(), "secret".to_string());
        sec.insert("k2".to_string(), "mysecretval".to_string());
        assert_eq!(redaction::redact("mysecretval", &sec, false), "[secret:k2]");

        let mut trim_m = BTreeMap::new();
        trim_m.insert("k".to_string(), "wxyz".to_string());
        trim_m.insert("m".to_string(), "ret:k]1234".to_string());
        assert_eq!(redaction::redact("val=wxyz", &trim_m, true), "val=[secret:k]");

        let mut astral = BTreeMap::new();
        astral.insert("k".to_string(), "🔑abcdef".to_string());
        assert_eq!(redaction::redact("val=🔑", &astral, true), "val=🔑");
        assert_eq!(redaction::redact("val=🔑abc", &astral, true), "val=");

        let mut upper_u16 = BTreeMap::new();
        upper_u16.insert("emoji".to_string(), "🔑🔒🗝🛡".to_string());
        assert_eq!(redaction::redact("u=\\uD83D\\uDD11\\uD83D\\uDD12\\uD83D\\uDDDD\\uD83D\\uDEE1", &upper_u16, false), "u=[secret:emoji]");
    }
}
