//! Width-aware text helpers for the full-screen display: columns, not characters.
//!
//! East Asian wide characters take two columns, combining marks none; every cut and every wrap here
//! is made on grapheme boundaries so a character is never split.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Columns [s] takes on the screen.
pub fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// [s] cut to at most [max] columns, with `…` when something was cut.
pub fn truncate(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut w = 0;
    for g in s.graphemes(true) {
        let gw = width(g);
        if w + gw + 1 > max {
            break;
        }
        out.push_str(g);
        w += gw;
    }
    out.push('…');
    out
}

/// [s] cut to at most [max] columns keeping the start and the end (`~/pro…/app`).
pub fn truncate_middle(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    if max <= 1 {
        return truncate(s, max);
    }
    let head_w = (max - 1) / 2;
    let tail_w = max - 1 - head_w;
    let mut head = String::new();
    let mut w = 0;
    for g in s.graphemes(true) {
        let gw = width(g);
        if w + gw > head_w {
            break;
        }
        head.push_str(g);
        w += gw;
    }
    let mut tail: Vec<&str> = vec![];
    let mut w = 0;
    for g in s.graphemes(true).rev() {
        let gw = width(g);
        if w + gw > tail_w {
            break;
        }
        tail.push(g);
        w += gw;
    }
    tail.reverse();
    format!("{head}…{}", tail.concat())
}

/// [s] padded with spaces on the right to [w] columns (not cut).
pub fn pad_right(s: &str, w: usize) -> String {
    let sw = width(s);
    if sw >= w { s.to_string() } else { format!("{s}{}", " ".repeat(w - sw)) }
}

/// Where a line may be broken: after a space, or after a wide character (Japanese has no spaces).
fn breaks_after(g: &str) -> bool {
    g == " " || width(g) == 2
}

/// [text] wrapped to [width] columns; explicit new lines are kept. A word longer than a line is cut.
pub fn wrap_plain(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut out = vec![];
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        let mut row = String::new();
        let mut row_w = 0;
        let mut last_break: Option<usize> = None; // byte index in row after which a break is allowed
        for g in line.graphemes(true) {
            let gw = width(g);
            if row_w + gw > max && row_w > 0 {
                if g == " " {
                    // the space would be the first thing of the next row: the row ends here
                    out.push(row.trim_end().to_string());
                    row.clear();
                    row_w = 0;
                    last_break = None;
                    continue;
                }
                match last_break {
                    Some(b) if b < row.len() => {
                        let tail = row.split_off(b);
                        out.push(row.trim_end().to_string());
                        row = tail;
                        row_w = width(&row);
                    }
                    _ => {
                        out.push(std::mem::take(&mut row).trim_end().to_string());
                        row_w = 0;
                    }
                }
                last_break = None;
                if g == " " && row.is_empty() {
                    continue;
                }
            }
            row.push_str(g);
            row_w += gw;
            if breaks_after(g) {
                last_break = Some(row.len());
            }
        }
        out.push(row);
    }
    out
}

/// The text of the first [h] rows of a drawn buffer: the cell after a wide character is skipped.
#[cfg(test)]
pub fn buffer_rows(buf: &ratatui::buffer::Buffer, w: u16, h: u16) -> Vec<String> {
    (0..h)
        .map(|y| {
            let mut row = String::new();
            let mut x = 0;
            while x < w {
                let sym = buf[(x, y)].symbol();
                x += if width(sym) >= 2 { 2 } else { 1 };
                row.push_str(sym);
            }
            row
        })
        .collect()
}

/// A subsequence match of [query] in [text], case-insensitive. Returns a score (higher is better)
/// and the char indices matched (for highlighting). Every word of the query must match.
pub fn fuzzy(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    let q: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    if q.is_empty() {
        return Some((0, vec![]));
    }
    let t: Vec<char> = text.chars().collect();
    let tl: Vec<char> = t.iter().flat_map(|c| c.to_lowercase()).collect();
    if tl.len() != t.len() {
        // lowercasing changed the length (rare); fall back to a plain containment test
        let lower = text.to_lowercase();
        return lower.contains(&q.iter().collect::<String>()).then_some((1, vec![]));
    }
    let mut pos = vec![];
    let mut qi = 0;
    let mut score = 0i32;
    let mut prev: Option<usize> = None;
    for (i, c) in tl.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            score += 10;
            if let Some(p) = prev
                && p + 1 == i
            {
                score += 15; // adjacent
            }
            if i == 0 || matches!(t[i - 1], '/' | '|' | '-' | '_' | '.' | ' ' | ':') {
                score += 12; // the start of a word
            }
            pos.push(i);
            prev = Some(i);
            qi += 1;
        }
    }
    if qi < q.len() {
        return None;
    }
    // shorter text and earlier matches rank higher
    score -= (t.len() as i32) / 8;
    score -= pos.first().copied().unwrap_or(0) as i32 / 2;
    Some((score, pos))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_count_columns() {
        assert_eq!(width("abc"), 3);
        assert_eq!(width("日本語"), 6);
        assert_eq!(width("aあb"), 4);
    }

    #[test]
    fn truncate_never_splits_a_wide_character() {
        assert_eq!(truncate("日本語です", 7), "日本語…");
        assert_eq!(truncate("日本語です", 6), "日本…");
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 4), "abc…");
        let m = truncate_middle("~/projects/long/app", 10);
        assert!(width(&m) <= 10, "{m}");
        assert!(m.contains('…'));
    }

    #[test]
    fn wrap_breaks_at_spaces_and_between_wide_characters() {
        assert_eq!(wrap_plain("hello world foo", 11), vec!["hello world", "foo"]);
        let rows = wrap_plain("これは長い日本語の文章です", 10);
        assert!(rows.iter().all(|r| width(r) <= 10), "{rows:?}");
        assert_eq!(rows.concat(), "これは長い日本語の文章です");
        assert_eq!(wrap_plain("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap_plain("a\n\nb", 10), vec!["a", "", "b"]);
    }

    #[test]
    fn fuzzy_matches_subsequences_and_ranks() {
        assert!(fuzzy("gpt", "openai/gpt-4o").is_some());
        assert!(fuzzy("xyz", "openai/gpt-4o").is_none());
        let a = fuzzy("gpt", "openai/gpt-4o").unwrap().0;
        let b = fuzzy("gpt", "g-p-t-something-long-here").unwrap().0;
        assert!(a > b);
        assert_eq!(fuzzy("モデ", "モデルを替える").unwrap().1, vec![0, 1]);
        assert!(fuzzy("", "anything").is_some());
    }
}
