//! A small terminal: what a program wrote to its pseudo terminal, as the screen a person would see,
//! in text. A model cannot read raw terminal output (colour codes, a prompt redrawn with `\r`, a menu
//! that moves the cursor); it can read the screen those bytes make.
//!
//! It understands what interactive command-line programs actually use: printing with `\r \n \b \t`,
//! moving the cursor (`CSI A B C D E F G H f d`), erasing (`J K X`), inserting and deleting lines and
//! characters (`L M P @`), a scroll region (`r`), saving the cursor, reverse index. Colours and styles
//! (`m`), the window title and every other sequence are read and dropped. The alternate screen of a full
//! screen program is taken as the one screen (its picture is what the model should read).
//!
//! Lines that scroll off the top are kept (at most `max_scrollback`) and handed out once by
//! [`Screen::take_scrolled`], so a program that prints a lot is read from where the last read stopped.
//!
//! The app's terminal screen (`terminal_screen.dart`) does the same; the two read the same bytes the
//! same way.

const BLANK: char = ' ';

pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    max_scrollback: usize,
    grid: Vec<Vec<char>>,
    scrollback: std::collections::VecDeque<String>,
    unread: usize,
    row: usize,
    col: usize,
    top: usize,
    bottom: usize,
    saved_row: usize,
    saved_col: usize,
    /// The cursor is at the right edge and the next printable character goes to the next line.
    wrap_pending: bool,
    /// Bytes of a character cut in two between two chunks.
    partial: Vec<u8>,
    /// An escape sequence that is not complete yet.
    pending: Vec<char>,
}

impl Screen {
    pub fn new(cols: usize, rows: usize, max_scrollback: usize) -> Screen {
        let (cols, rows) = (cols.max(1), rows.max(1));
        Screen {
            cols,
            rows,
            max_scrollback,
            grid: vec![vec![BLANK; cols]; rows],
            scrollback: Default::default(),
            unread: 0,
            row: 0,
            col: 0,
            top: 0,
            bottom: rows - 1,
            saved_row: 0,
            saved_col: 0,
            wrap_pending: false,
            partial: vec![],
            pending: vec![],
        }
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    /// Feeds what the program wrote.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut data = std::mem::take(&mut self.partial);
        data.extend_from_slice(bytes);
        let text = decode_keeping_tail(&data, &mut self.partial);
        self.write(&text);
    }

    /// The screen, one line per row, trailing blanks cut, empty rows at the bottom dropped.
    pub fn text(&self) -> String {
        let mut lines: Vec<String> = self.grid.iter().map(|r| r.iter().collect::<String>().trim_end().to_string()).collect();
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// All the lines that scrolled off and are kept.
    pub fn scrollback(&self) -> Vec<String> {
        self.scrollback.iter().cloned().collect()
    }

    /// The lines that scrolled off since the last call (what a reader has not seen yet), at most what is kept.
    pub fn take_scrolled(&mut self) -> Vec<String> {
        let count = self.unread.min(self.scrollback.len());
        self.unread = 0;
        self.scrollback.iter().skip(self.scrollback.len() - count).cloned().collect()
    }

    // ------------------------------------------------------------------ parsing

    fn write(&mut self, chunk: &str) {
        let mut runes = std::mem::take(&mut self.pending);
        runes.extend(chunk.chars());
        let mut i = 0;
        while i < runes.len() {
            let ch = runes[i];
            if ch == '\x1b' {
                match self.escape(&runes, i) {
                    None => {
                        // a sequence that is not complete: wait for the rest (but not forever)
                        if runes.len() - i < 256 {
                            self.pending = runes[i..].to_vec();
                            return;
                        }
                        i += 1;
                    }
                    Some(used) => i += used,
                }
                continue;
            }
            self.print(ch);
            i += 1;
        }
    }

    /// Handles the escape sequence at [at]; how many characters it took, or None when it is not complete yet.
    fn escape(&mut self, r: &[char], at: usize) -> Option<usize> {
        let next = *r.get(at + 1)?;
        match next {
            '[' => {
                let mut i = at + 2;
                let mut params = String::new();
                while i < r.len() && ('\x30'..='\x3f').contains(&r[i]) {
                    params.push(r[i]);
                    i += 1;
                }
                while i < r.len() && ('\x20'..='\x2f').contains(&r[i]) {
                    i += 1; // intermediate bytes
                }
                if i >= r.len() {
                    return None;
                }
                self.csi(r[i], &params);
                Some(i - at + 1)
            }
            ']' => {
                // OSC: up to BEL or ESC \
                let mut i = at + 2;
                while i < r.len() {
                    if r[i] == '\x07' {
                        return Some(i - at + 1);
                    }
                    if r[i] == '\x1b' {
                        let after = *r.get(i + 1)?;
                        if after == '\\' {
                            return Some(i - at + 2);
                        }
                    }
                    i += 1;
                }
                None
            }
            // charset designation: one more character
            '(' | ')' | '*' | '+' => {
                if at + 2 >= r.len() {
                    None
                } else {
                    Some(3)
                }
            }
            '7' => {
                self.saved_row = self.row;
                self.saved_col = self.col;
                Some(2)
            }
            '8' => {
                self.row = self.saved_row.min(self.rows - 1);
                self.col = self.saved_col.min(self.cols - 1);
                self.wrap_pending = false;
                Some(2)
            }
            'M' => {
                // reverse index
                if self.row == self.top {
                    self.scroll_down(1);
                } else if self.row > 0 {
                    self.row -= 1;
                }
                Some(2)
            }
            'D' => {
                self.line_feed();
                Some(2)
            }
            'E' => {
                self.col = 0;
                self.line_feed();
                Some(2)
            }
            'c' => {
                self.reset();
                Some(2)
            }
            _ => Some(2), // = > H ... : one character, nothing to do
        }
    }

    fn csi(&mut self, fin: char, raw: &str) {
        if raw.starts_with(['?', '>', '<', '=']) {
            return; // modes (cursor shown, alternate screen, mouse ...): the picture is what counts
        }
        let nums: Vec<Option<i64>> = raw.split(';').map(|p| p.parse::<i64>().ok()).collect();
        let p = |index: usize, fallback: i64| -> i64 {
            match nums.get(index) {
                Some(Some(n)) if *n > 0 => *n,
                _ => fallback,
            }
        };
        let mode = || if raw.is_empty() { 0 } else { nums.first().copied().flatten().unwrap_or(0) };
        let rows = self.rows as i64;
        let cols = self.cols as i64;
        let (row, col) = (self.row as i64, self.col as i64);
        let clamp = |v: i64, lo: i64, hi: i64| v.clamp(lo, hi.max(lo)) as usize;
        match fin {
            'A' => {
                self.row = clamp(row - p(0, 1), self.top as i64, rows - 1);
                self.wrap_pending = false;
            }
            'B' => {
                self.row = clamp(row + p(0, 1), 0, self.bottom as i64);
                self.wrap_pending = false;
            }
            'C' => {
                self.col = clamp(col + p(0, 1), 0, cols - 1);
                self.wrap_pending = false;
            }
            'D' => {
                self.col = clamp(col - p(0, 1), 0, cols - 1);
                self.wrap_pending = false;
            }
            'E' => {
                self.row = clamp(row + p(0, 1), 0, self.bottom as i64);
                self.col = 0;
                self.wrap_pending = false;
            }
            'F' => {
                self.row = clamp(row - p(0, 1), self.top as i64, rows - 1);
                self.col = 0;
                self.wrap_pending = false;
            }
            'G' => {
                self.col = clamp(p(0, 1) - 1, 0, cols - 1);
                self.wrap_pending = false;
            }
            'd' => {
                self.row = clamp(p(0, 1) - 1, 0, rows - 1);
                self.wrap_pending = false;
            }
            'H' | 'f' => {
                self.row = clamp(p(0, 1) - 1, 0, rows - 1);
                self.col = clamp(p(1, 1) - 1, 0, cols - 1);
                self.wrap_pending = false;
            }
            'J' => match mode() {
                0 => {
                    self.erase_line(self.row, self.col, None);
                    for r in self.row + 1..self.rows {
                        self.erase_line(r, 0, None);
                    }
                }
                1 => {
                    for r in 0..self.row {
                        self.erase_line(r, 0, None);
                    }
                    self.erase_line(self.row, 0, Some(self.col));
                }
                _ => {
                    for r in 0..self.rows {
                        self.erase_line(r, 0, None);
                    }
                }
            },
            'K' => match mode() {
                0 => self.erase_line(self.row, self.col, None),
                1 => self.erase_line(self.row, 0, Some(self.col)),
                _ => self.erase_line(self.row, 0, None),
            },
            'X' => {
                let to = (col + p(0, 1) - 1).max(0) as usize;
                self.erase_line(self.row, self.col, Some(to));
            }
            'L' => {
                if self.row >= self.top && self.row <= self.bottom {
                    self.insert_lines(p(0, 1) as usize);
                }
            }
            'M' => {
                if self.row >= self.top && self.row <= self.bottom {
                    self.delete_lines(p(0, 1) as usize);
                }
            }
            'P' => {
                let n = (p(0, 1) as usize).min(self.cols - self.col);
                let line = &mut self.grid[self.row];
                line.drain(self.col..self.col + n);
                line.extend(std::iter::repeat_n(BLANK, n));
            }
            '@' => {
                let n = (p(0, 1) as usize).min(self.cols - self.col);
                let line = &mut self.grid[self.row];
                for _ in 0..n {
                    line.insert(self.col, BLANK);
                }
                line.truncate(self.cols);
            }
            'S' => self.scroll_up(p(0, 1) as usize),
            'T' => self.scroll_down(p(0, 1) as usize),
            'r' => {
                let top = p(0, 1) - 1;
                let bottom = match nums.get(1) {
                    Some(Some(n)) if *n > 0 => *n,
                    _ => rows,
                } - 1;
                if top >= 0 && bottom < rows && top < bottom {
                    self.top = top as usize;
                    self.bottom = bottom as usize;
                } else {
                    self.top = 0;
                    self.bottom = self.rows - 1;
                }
                self.row = 0;
                self.col = 0;
                self.wrap_pending = false;
            }
            's' => {
                self.saved_row = self.row;
                self.saved_col = self.col;
            }
            'u' => {
                self.row = self.saved_row.min(self.rows - 1);
                self.col = self.saved_col.min(self.cols - 1);
                self.wrap_pending = false;
            }
            _ => {} // m (style), n, c, t, h, l ...: nothing to show
        }
    }

    // ------------------------------------------------------------------ printing

    fn print(&mut self, ch: char) {
        match ch {
            '\r' => {
                self.col = 0;
                self.wrap_pending = false;
            }
            // a terminal driver turns \n into \r\n; the program's own output did that already
            '\n' | '\x0b' | '\x0c' => self.line_feed(),
            '\x08' => {
                self.col = self.col.saturating_sub(1);
                self.wrap_pending = false;
            }
            '\t' => {
                self.col = ((self.col / 8 + 1) * 8).min(self.cols - 1);
                self.wrap_pending = false;
            }
            '\x07' | '\0' | '\x0e' | '\x0f' => {}
            c if (c as u32) < 0x20 || c == '\x7f' => {}
            c => {
                if self.wrap_pending {
                    self.col = 0;
                    self.line_feed();
                    self.wrap_pending = false;
                }
                self.grid[self.row][self.col] = c;
                if self.col == self.cols - 1 {
                    self.wrap_pending = true;
                } else {
                    self.col += 1;
                }
            }
        }
    }

    fn line_feed(&mut self) {
        if self.row == self.bottom {
            self.scroll_up(1);
        } else if self.row < self.rows - 1 {
            self.row += 1;
        }
    }

    fn scroll_up(&mut self, n: usize) {
        for _ in 0..n.min(self.rows) {
            let gone = self.grid.remove(self.top);
            if self.top == 0 {
                self.scrollback.push_back(gone.iter().collect::<String>().trim_end().to_string());
                self.unread += 1;
                if self.scrollback.len() > self.max_scrollback {
                    self.scrollback.pop_front();
                    self.unread = self.unread.min(self.scrollback.len());
                }
            }
            self.grid.insert(self.bottom, vec![BLANK; self.cols]);
        }
    }

    fn scroll_down(&mut self, n: usize) {
        for _ in 0..n.min(self.rows) {
            self.grid.remove(self.bottom);
            self.grid.insert(self.top, vec![BLANK; self.cols]);
        }
    }

    fn insert_lines(&mut self, n: usize) {
        for _ in 0..n.min(self.rows) {
            self.grid.remove(self.bottom);
            self.grid.insert(self.row, vec![BLANK; self.cols]);
        }
    }

    fn delete_lines(&mut self, n: usize) {
        for _ in 0..n.min(self.rows) {
            self.grid.remove(self.row);
            self.grid.insert(self.bottom, vec![BLANK; self.cols]);
        }
    }

    fn erase_line(&mut self, row: usize, from: usize, to: Option<usize>) {
        let end = to.unwrap_or(self.cols - 1).min(self.cols - 1);
        let line = &mut self.grid[row];
        for c in from.min(self.cols)..=end {
            if c < line.len() {
                line[c] = BLANK;
            }
        }
    }

    fn reset(&mut self) {
        for r in 0..self.rows {
            self.erase_line(r, 0, None);
        }
        self.row = 0;
        self.col = 0;
        self.top = 0;
        self.bottom = self.rows - 1;
        self.wrap_pending = false;
    }
}

/// [data] as text; an incomplete character at the very end is left in [tail] for the next chunk, and
/// any other byte that is not UTF-8 becomes U+FFFD.
fn decode_keeping_tail(data: &[u8], tail: &mut Vec<u8>) -> String {
    let mut out = String::new();
    let mut rest = data;
    loop {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.push_str(s);
                return out;
            }
            Err(e) => {
                let good = e.valid_up_to();
                out.push_str(std::str::from_utf8(&rest[..good]).unwrap_or_default());
                match e.error_len() {
                    Some(bad) => {
                        out.push('\u{fffd}');
                        rest = &rest[good + bad..];
                    }
                    None => {
                        // cut in two: the rest comes with the next chunk
                        tail.extend_from_slice(&rest[good..]);
                        return out;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(cols: usize, rows: usize) -> Screen {
        Screen::new(cols, rows, 100)
    }

    #[test]
    fn plain_lines_and_carriage_returns() {
        let mut s = screen(20, 5);
        s.feed(b"hello\r\nworld\r\nabc\rX");
        assert_eq!(s.text(), "hello\nworld\nXbc");
    }

    #[test]
    fn colours_and_titles_are_dropped() {
        let mut s = screen(20, 3);
        s.feed(b"\x1b]0;title\x07\x1b[1;31mred\x1b[0m done");
        assert_eq!(s.text(), "red done");
    }

    #[test]
    fn a_sequence_and_a_character_cut_between_chunks() {
        let mut s = screen(20, 3);
        s.feed(b"a\x1b[");
        s.feed(b"2Cb ");
        let bytes = "é".as_bytes();
        s.feed(&bytes[..1]);
        s.feed(&bytes[1..]);
        assert_eq!(s.text(), "a  b é");
    }

    #[test]
    fn cursor_moves_and_erases() {
        let mut s = screen(10, 4);
        s.feed(b"1111\r\n2222\r\n3333");
        s.feed(b"\x1b[2;2HX\x1b[K");
        assert_eq!(s.text(), "1111\n2X\n3333");
        s.feed(b"\x1b[2J\x1b[HZ");
        assert_eq!(s.text(), "Z");
    }

    #[test]
    fn lines_scroll_off_and_are_read_once() {
        let mut s = screen(10, 2);
        s.feed(b"a\r\nb\r\nc\r\nd");
        assert_eq!(s.text(), "c\nd");
        assert_eq!(s.take_scrolled(), vec!["a", "b"]);
        assert!(s.take_scrolled().is_empty());
        assert_eq!(s.scrollback(), vec!["a", "b"]);
    }

    #[test]
    fn a_long_line_wraps() {
        let mut s = screen(4, 3);
        s.feed(b"abcdef");
        assert_eq!(s.text(), "abcd\nef");
    }

    #[test]
    fn insert_and_delete_characters_and_lines() {
        let mut s = screen(8, 3);
        s.feed(b"abcdef\x1b[1;3H\x1b[2P");
        assert_eq!(s.text(), "abef");
        s.feed(b"\x1b[1;2H\x1b[1@");
        assert_eq!(s.text(), "a bef");
        s.feed(b"\r\nline2\x1b[1;1H\x1b[1L");
        assert_eq!(s.text(), "\na bef\nline2");
        s.feed(b"\x1b[1M");
        assert_eq!(s.text(), "a bef\nline2");
    }
}
