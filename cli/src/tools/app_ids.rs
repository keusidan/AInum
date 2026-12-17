//! The ids under which the app keeps its own secrets in the command line's store (`gui.github`,
//! `gui.search.<id>`, `gui.mcp.<id>`), made exactly as the app makes them, so a key typed in the app is
//! the key the tools of the command line read.

/// FNV-1a (32 bits) of the UTF-8 bytes of [s], as 8 hex digits.
fn fnv32(s: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.as_bytes() {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{h:08x}")
}

/// `[prefix][name]` as a valid secret id: the name as it is when it already is one, else cleaned and
/// followed by a short hash (so two names never meet), cut to 64 characters in all.
fn part(prefix: &str, name: &str) -> String {
    let lower = name.to_lowercase();
    let cleaned: String =
        lower.chars().map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-') { c } else { '-' }).collect();
    let mut body = if cleaned == name && !cleaned.is_empty() { cleaned.clone() } else { format!("{cleaned}-{}", fnv32(name)) };
    let room = 64 - prefix.len();
    if body.chars().count() > room {
        let keep: String = body.chars().take(room - 9).collect();
        body = format!("{keep}-{}", fnv32(name));
    }
    format!("{prefix}{body}")
}

/// The key of the search service [id] of the app's list (`gui.search.<id>`).
pub fn search_key(id: &str) -> String {
    part("gui.search.", id)
}

/// The token of the app's MCP server [id] (`gui.mcp.<id>`).
pub fn mcp_token(id: &str) -> String {
    part("gui.mcp.", id)
}

/// The app's read-only GitHub token (the one its updates read releases with).
pub const GITHUB_TOKEN: &str = "gui.github";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_the_apps_own() {
        // a name that already is an id stays as it is
        assert_eq!(search_key("brave"), "gui.search.brave");
        assert_eq!(mcp_token("github"), "gui.mcp.github");
        // anything else is cleaned and gets the hash of the name
        let id = search_key("Brave Search");
        assert!(id.starts_with("gui.search.brave-search-"), "{id}");
        assert_eq!(id.len(), "gui.search.brave-search-".len() + 8);
        assert_eq!(fnv32(""), "811c9dc5");
        assert_eq!(fnv32("a"), "e40c292c");
        // a long name is cut to 64 characters with the hash at the end
        let long = search_key(&"x".repeat(100));
        assert_eq!(long.len(), 64);
    }
}
