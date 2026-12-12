//! The multi-line input: a text buffer with a cursor, edited by grapheme and drawn by columns.
//!
//! Composed text from an input method (Japanese, Chinese, Korean) arrives as ordinary characters and
//! pasted text as one chunk; the cursor is placed by display width so the input method's own
//! candidate window follows it.

use unicode_segmentation::UnicodeSegmentation;

use super::text::width;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Editor {
    text: String,
    /// byte index of the cursor (always on a grapheme boundary)
    cursor: usize,
}

/// One row of the wrapped input: a byte range of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
}

impl Editor {
    pub fn new() -> Editor {
        Editor::default()
    }

    pub fn with_text(text: &str) -> Editor {
        let mut e = Editor::new();
        e.set_text(text);
        e
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn set_text(&mut self, text: &str) {
        self.text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.cursor = self.text.len();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }

    pub fn insert_char(&mut self, c: char) {
        if c == '\r' {
            self.insert_char('\n');
            return;
        }
        if c.is_control() && c != '\n' && c != '\t' {
            return;
        }
        let mut b = [0u8; 4];
        self.text.insert_str(self.cursor, c.encode_utf8(&mut b));
        self.cursor += c.len_utf8();
    }

    /// Pasted or composed text; line ends are normalized and control characters dropped.
    pub fn insert_str(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        let clean: String = s.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect();
        self.text.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
    }

    fn prev_boundary(&self, from: usize) -> usize {
        self.text[..from].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self, from: usize) -> usize {
        self.text[from..].graphemes(true).next().map_or(self.text.len(), |g| from + g.len())
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let p = self.prev_boundary(self.cursor);
        self.text.replace_range(p..self.cursor, "");
        self.cursor = p;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        let n = self.next_boundary(self.cursor);
        self.text.replace_range(self.cursor..n, "");
    }

    pub fn left(&mut self) {
        self.cursor = self.prev_boundary(self.cursor);
    }

    pub fn right(&mut self) {
        self.cursor = self.next_boundary(self.cursor);
    }

    fn word_start(&self, from: usize) -> usize {
        let mut i = from;
        while i > 0 {
            let p = self.prev_boundary(i);
            if self.text[p..i].chars().all(char::is_whitespace) { i = p } else { break }
        }
        while i > 0 {
            let p = self.prev_boundary(i);
            if self.text[p..i].chars().any(char::is_whitespace) { break } else { i = p }
        }
        i
    }

    fn word_end(&self, from: usize) -> usize {
        let mut i = from;
        while i < self.text.len() {
            let n = self.next_boundary(i);
            if self.text[i..n].chars().all(char::is_whitespace) { i = n } else { break }
        }
        while i < self.text.len() {
            let n = self.next_boundary(i);
            if self.text[i..n].chars().any(char::is_whitespace) { break } else { i = n }
        }
        i
    }

    pub fn word_left(&mut self) {
        self.cursor = self.word_start(self.cursor);
    }

    pub fn word_right(&mut self) {
        self.cursor = self.word_end(self.cursor);
    }

    pub fn delete_word_back(&mut self) {
        let s = self.word_start(self.cursor);
        self.text.replace_range(s..self.cursor, "");
        self.cursor = s;
    }

    fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self, at: usize) -> usize {
        self.text[at..].find('\n').map_or(self.text.len(), |i| at + i)
    }

    pub fn home(&mut self) {
        self.cursor = self.line_start(self.cursor);
    }

    pub fn end(&mut self) {
        self.cursor = self.line_end(self.cursor);
    }

    pub fn kill_to_end(&mut self) {
        let e = self.line_end(self.cursor);
        if e == self.cursor && e < self.text.len() {
            self.text.remove(e); // at the end of a line: join with the next
        } else {
            self.text.replace_range(self.cursor..e, "");
        }
    }

    pub fn kill_to_start(&mut self) {
        let s = self.line_start(self.cursor);
        self.text.replace_range(s..self.cursor, "");
        self.cursor = s;
    }

    /// The rows of the text wrapped to [max] columns (at least one row).
    pub fn rows(&self, max: usize) -> Vec<Row> {
        let max = max.max(2);
        let mut rows = vec![];
        let mut start = 0;
        for (n, line) in self.text.split('\n').enumerate() {
            if n > 0 {
                start += 1; // the '\n'
            }
            let mut row_start = start;
            let mut w = 0;
            for (i, g) in line.grapheme_indices(true) {
                let gw = width(g);
                if w + gw > max && w > 0 {
                    rows.push(Row { start: row_start, end: start + i });
                    row_start = start + i;
                    w = 0;
                }
                w += gw;
            }
            rows.push(Row { start: row_start, end: start + line.len() });
            start += line.len();
        }
        rows
    }

    /// (row, column) of the cursor in the rows of width [max].
    pub fn cursor_pos(&self, max: usize) -> (usize, usize) {
        let rows = self.rows(max);
        for (i, r) in rows.iter().enumerate() {
            let last = i + 1 == rows.len();
            let next_start = rows.get(i + 1).map(|n| n.start);
            // a cursor at a wrap point belongs to the next row; at the end of a line, to this one
            let inside = self.cursor >= r.start && (self.cursor < r.end || (self.cursor == r.end && (last || next_start != Some(r.end))));
            if inside {
                return (i, width(&self.text[r.start..self.cursor]));
            }
        }
        let r = rows.last().copied().unwrap_or(Row { start: 0, end: 0 });
        (rows.len().saturating_sub(1), width(&self.text[r.start..self.cursor.min(self.text.len()).max(r.start)]))
    }

    /// Moves the cursor one row up (or down) keeping the column; false when there is no such row.
    pub fn move_vertical(&mut self, max: usize, down: bool) -> bool {
        let rows = self.rows(max);
        let (row, col) = self.cursor_pos(max);
        let target = if down {
            if row + 1 >= rows.len() {
                return false;
            }
            row + 1
        } else {
            if row == 0 {
                return false;
            }
            row - 1
        };
        let r = rows[target];
        let mut w = 0;
        let mut at = r.start;
        for (i, g) in self.text[r.start..r.end].grapheme_indices(true) {
            let gw = width(g);
            if w + gw > col {
                break;
            }
            w += gw;
            at = r.start + i + g.len();
        }
        self.cursor = at;
        true
    }

    pub fn is_on_first_row(&self, max: usize) -> bool {
        self.cursor_pos(max).0 == 0
    }

    pub fn is_on_last_row(&self, max: usize) -> bool {
        self.cursor_pos(max).0 + 1 >= self.rows(max).len()
    }

    /// The `@word` the cursor is in (start byte, word without the `@`), when it starts a word.
    pub fn at_token(&self) -> Option<(usize, &str)> {
        let before = &self.text[..self.cursor];
        let start = before.rfind(|c: char| c.is_whitespace()).map_or(0, |i| i + 1);
        let word = &before[start..];
        word.strip_prefix('@').map(|w| (start, w))
    }

    /// Replaces the `@word` at the cursor with [with].
    pub fn replace_at_token(&mut self, with: &str) {
        if let Some((start, _)) = self.at_token() {
            self.text.replace_range(start..self.cursor, with);
            self.cursor = start + with.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_delete_by_grapheme() {
        let mut e = Editor::new();
        e.insert_str("aあ🇯🇵e\u{301}");
        assert_eq!(e.text(), "aあ🇯🇵e\u{301}");
        e.backspace(); // the accented e is one character for the user
        assert_eq!(e.text(), "aあ🇯🇵");
        e.backspace(); // so is the flag
        assert_eq!(e.text(), "aあ");
        e.left();
        e.delete();
        assert_eq!(e.text(), "a");
    }

    #[test]
    fn cursor_column_is_in_display_width() {
        let mut e = Editor::new();
        e.insert_str("日本a");
        assert_eq!(e.cursor_pos(20), (0, 5));
        e.left();
        assert_eq!(e.cursor_pos(20), (0, 4));
        e.left();
        assert_eq!(e.cursor_pos(20), (0, 2));
    }

    #[test]
    fn wrapping_is_by_columns_and_never_splits_a_wide_character() {
        let mut e = Editor::new();
        e.insert_str("あいうえお"); // 10 columns
        let rows = e.rows(5);
        assert_eq!(rows.len(), 3); // 2 + 2 + 1 characters
        for r in &rows {
            assert!(width(&e.text()[r.start..r.end]) <= 5);
        }
        assert_eq!(e.cursor_pos(5), (2, 2));
        let mut e = Editor::new();
        e.insert_str("abcd");
        assert_eq!(e.cursor_pos(4), (0, 4)); // the end of the last row stays on it
    }

    #[test]
    fn lines_and_vertical_movement() {
        let mut e = Editor::with_text("one\ntwo three\nx");
        assert_eq!(e.rows(40).len(), 3);
        assert!(e.is_on_last_row(40));
        assert!(e.move_vertical(40, false)); // up from "x"
        assert_eq!(e.cursor_pos(40).0, 1);
        e.end();
        assert!(e.move_vertical(40, false));
        assert_eq!(e.cursor_pos(40).0, 0);
        assert!(!e.move_vertical(40, false));
        assert!(e.is_on_first_row(40));
    }

    #[test]
    fn words_and_kills() {
        let mut e = Editor::with_text("foo bar baz");
        e.delete_word_back();
        assert_eq!(e.text(), "foo bar ");
        e.word_left();
        assert_eq!(e.cursor(), 4);
        e.kill_to_end();
        assert_eq!(e.text(), "foo ");
        e.kill_to_start();
        assert_eq!(e.text(), "");
    }

    #[test]
    fn paste_normalizes_line_ends_and_drops_controls() {
        let mut e = Editor::new();
        e.insert_str("a\r\nb\rc\x1b[31m");
        assert_eq!(e.text(), "a\nb\nc[31m");
    }

    #[test]
    fn at_token_finds_the_word_being_typed() {
        let mut e = Editor::with_text("look at @src/ma");
        assert_eq!(e.at_token(), Some((8, "src/ma")));
        e.replace_at_token("@src/main.rs ");
        assert_eq!(e.text(), "look at @src/main.rs ");
        assert_eq!(e.at_token(), None);
        let e = Editor::with_text("mail me@x");
        assert_eq!(e.at_token(), None);
    }
}
