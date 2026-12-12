//! Turns the text of the line display (Markdown, diffs, with ANSI colour codes) into ratatui lines,
//! and wraps lines to the width of the screen.
//!
//! The Markdown renderer of the line display is reused as it is: it draws headings, lists, code
//! blocks and tables with colour codes, and this module reads those codes back into styles.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use super::text::width;

/// ANSI text to lines (one per `\n`). Unknown escape sequences are dropped.
pub fn parse(text: &str) -> Vec<Line<'static>> {
    let mut lines = vec![];
    let mut spans: Vec<Span<'static>> = vec![];
    let mut cur = String::new();
    let mut style = Style::default();
    let mut chars = text.chars().peekable();
    let flush = |cur: &mut String, spans: &mut Vec<Span<'static>>, style: Style| {
        if !cur.is_empty() {
            spans.push(Span::styled(std::mem::take(cur), style));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    let mut params = String::new();
                    let mut fin = None;
                    for n in chars.by_ref() {
                        if n.is_ascii_alphabetic() {
                            fin = Some(n);
                            break;
                        }
                        params.push(n);
                    }
                    if fin == Some('m') {
                        flush(&mut cur, &mut spans, style);
                        style = apply_sgr(style, &params);
                    }
                }
            }
            '\n' => {
                flush(&mut cur, &mut spans, style);
                lines.push(Line::from(std::mem::take(&mut spans)));
            }
            '\r' => {}
            '\t' => cur.push_str("    "),
            c if c.is_control() => {}
            c => cur.push(c),
        }
    }
    flush(&mut cur, &mut spans, style);
    if !spans.is_empty() {
        lines.push(Line::from(spans));
    }
    lines
}

fn apply_sgr(mut style: Style, params: &str) -> Style {
    let nums: Vec<u32> = if params.is_empty() { vec![0] } else { params.split(';').map(|p| p.parse().unwrap_or(0)).collect() };
    let mut i = 0;
    while i < nums.len() {
        match nums[i] {
            0 => style = Style::default(),
            1 => style = style.add_modifier(Modifier::BOLD),
            2 => style = style.add_modifier(Modifier::DIM),
            3 => style = style.add_modifier(Modifier::ITALIC),
            4 => style = style.add_modifier(Modifier::UNDERLINED),
            9 => style = style.add_modifier(Modifier::CROSSED_OUT),
            22 => style = style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => style = style.remove_modifier(Modifier::ITALIC),
            24 => style = style.remove_modifier(Modifier::UNDERLINED),
            29 => style = style.remove_modifier(Modifier::CROSSED_OUT),
            39 => style.fg = None,
            49 => style.bg = None,
            n @ (38 | 48) => {
                let color = match nums.get(i + 1) {
                    Some(2) if i + 4 < nums.len() => {
                        let c = Color::Rgb(nums[i + 2] as u8, nums[i + 3] as u8, nums[i + 4] as u8);
                        i += 4;
                        Some(c)
                    }
                    Some(5) if i + 2 < nums.len() => {
                        let c = Color::Indexed(nums[i + 2] as u8);
                        i += 2;
                        Some(c)
                    }
                    _ => None,
                };
                if let Some(c) = color {
                    if n == 38 {
                        style.fg = Some(c);
                    } else {
                        style.bg = Some(c);
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    style
}

/// The plain text of a line.
pub fn plain(line: &Line<'_>) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// [line] wrapped to [max] columns. Breaks go after a space or after a wide character; a word longer
/// than a row is cut. Styles are kept.
pub fn wrap_line(line: &Line<'static>, max: usize) -> Vec<Line<'static>> {
    let max = max.max(1);
    if line.spans.iter().map(|s| width(&s.content)).sum::<usize>() <= max {
        return vec![line.clone()];
    }
    type Cell = (String, Style, usize);
    let mut rows: Vec<Vec<Cell>> = vec![];
    let mut row: Vec<Cell> = vec![];
    let mut row_w = 0;
    let mut last_break: Option<usize> = None;
    for span in &line.spans {
        for g in span.content.graphemes(true) {
            let gw = width(g);
            if row_w + gw > max && row_w > 0 {
                if g == " " {
                    while row.last().is_some_and(|c| c.0 == " ") {
                        row.pop();
                    }
                    rows.push(std::mem::take(&mut row));
                    row_w = 0;
                    last_break = None;
                    continue;
                }
                match last_break {
                    Some(b) if b < row.len() => {
                        let tail = row.split_off(b);
                        while row.last().is_some_and(|c| c.0 == " ") {
                            row.pop();
                        }
                        rows.push(std::mem::replace(&mut row, tail));
                        row_w = row.iter().map(|c| c.2).sum();
                    }
                    _ => {
                        while row.last().is_some_and(|c| c.0 == " ") {
                            row.pop();
                        }
                        rows.push(std::mem::take(&mut row));
                        row_w = 0;
                    }
                }
                last_break = None;
                if g == " " && row.is_empty() {
                    continue;
                }
            }
            row.push((g.to_string(), span.style, gw));
            row_w += gw;
            if g == " " || gw == 2 {
                last_break = Some(row.len());
            }
        }
    }
    rows.push(row);
    rows.into_iter()
        .map(|cells| {
            let mut spans: Vec<Span<'static>> = vec![];
            for (g, st, _) in cells {
                match spans.last_mut() {
                    Some(last) if last.style == st => last.content.to_mut().push_str(&g),
                    _ => spans.push(Span::styled(g, st)),
                }
            }
            Line::from(spans)
        })
        .collect()
}

/// [lines] wrapped to [max] columns, each row given [prefix_first] (first row of a line) or
/// [prefix_rest] (the others) at its start. The prefixes count against the width.
pub fn wrap_with_prefix(
    lines: &[Line<'static>],
    max: usize,
    prefix_first: &Span<'static>,
    prefix_rest: &Span<'static>,
) -> Vec<Line<'static>> {
    let pw = width(&prefix_first.content).max(width(&prefix_rest.content));
    let inner = max.saturating_sub(pw).max(1);
    let mut out = vec![];
    for (n, l) in lines.iter().enumerate() {
        for (k, mut row) in wrap_line(l, inner).into_iter().enumerate() {
            let p = if n == 0 && k == 0 { prefix_first } else { prefix_rest };
            row.spans.insert(0, p.clone());
            out.push(row);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_codes_become_styles() {
        let lines = parse("\x1b[38;2;1;2;3mred\x1b[0m plain\n\x1b[1mbold\x1b[0m");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].spans[0].content, "red");
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(lines[0].spans[1].content, " plain");
        assert_eq!(lines[0].spans[1].style, Style::default());
        assert!(lines[1].spans[0].style.add_modifier.contains(Modifier::BOLD));
        let l = parse("\x1b[38;5;196mx\x1b[0m");
        assert_eq!(l[0].spans[0].style.fg, Some(Color::Indexed(196)));
    }

    #[test]
    fn plain_text_and_other_escapes_pass_through() {
        assert_eq!(plain(&parse("a\x1b[2Kb\tc")[0]), "ab    c");
        assert_eq!(parse("").len(), 0);
        assert_eq!(parse("a\n").len(), 1);
    }

    #[test]
    fn wrapping_keeps_styles_and_never_exceeds_the_width() {
        let red = Style::default().fg(Color::Red);
        let line = Line::from(vec![Span::styled("hello ", red), Span::raw("world of text")]);
        let rows = wrap_line(&line, 8);
        assert!(rows.iter().all(|r| width(&plain(r)) <= 8), "{rows:?}");
        assert_eq!(plain(&rows[0]), "hello");
        assert_eq!(rows[0].spans[0].style, red);
        let ja = Line::from("日本語の文章がここにあります");
        let rows = wrap_line(&ja, 9);
        assert!(rows.iter().all(|r| width(&plain(r)) <= 9), "{rows:?}");
        assert_eq!(rows.iter().map(plain).collect::<String>(), "日本語の文章がここにあります");
    }

    #[test]
    fn prefixes_count_against_the_width() {
        let lines = vec![Line::from("one two three four")];
        let rows = wrap_with_prefix(&lines, 10, &Span::raw("> "), &Span::raw("  "));
        assert_eq!(rows.iter().map(plain).collect::<Vec<_>>(), vec!["> one two", "  three", "  four"]);
    }
}
