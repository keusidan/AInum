//! Turns a terminal screen with its colours (`tmux capture-pane -e -p`) into an SVG picture, so the
//! screen of the real program can be looked at as an image (`rsvg-convert` makes a PNG of it).
//!
//! `cargo run -q -p ainum --example ansi2svg -- <columns> <rows> < screen.ansi > screen.svg`
//!
//! Understands the colour and style codes a full-screen program leaves in a captured pane: reset, bold,
//! dim, italic, underline, reverse, the 8/16 colours, 256 colours and 24-bit colours.

use std::io::Read;

use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Default, PartialEq)]
struct Style {
    fg: Option<(u8, u8, u8)>,
    bg: Option<(u8, u8, u8)>,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    reverse: bool,
}

#[derive(Clone)]
pub struct Cell {
    ch: char,
    wide: bool,
    style: Style,
}

const BLANK: Cell = Cell {
    ch: ' ',
    wide: false,
    style: Style { fg: None, bg: None, bold: false, dim: false, italic: false, underline: false, reverse: false },
};
const DEFAULT_FG: (u8, u8, u8) = (0xf2, 0xf2, 0xf2);
const DEFAULT_BG: (u8, u8, u8) = (0, 0, 0);

fn base16(n: u8) -> (u8, u8, u8) {
    const T: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 49, 49),
        (13, 188, 121),
        (229, 229, 16),
        (36, 114, 200),
        (188, 63, 188),
        (17, 168, 205),
        (229, 229, 229),
        (102, 102, 102),
        (241, 76, 76),
        (35, 209, 139),
        (245, 245, 67),
        (59, 142, 234),
        (214, 112, 214),
        (41, 184, 219),
        (255, 255, 255),
    ];
    T[(n & 15) as usize]
}

fn color256(n: u8) -> (u8, u8, u8) {
    match n {
        0..=15 => base16(n),
        16..=231 => {
            let n = n - 16;
            let v = |c: u8| if c == 0 { 0 } else { 55 + c * 40 };
            (v(n / 36), v((n / 6) % 6), v(n % 6))
        }
        _ => {
            let g = 8 + (n - 232) * 10;
            (g, g, g)
        }
    }
}

/// Applies one `ESC [ … m` sequence.
fn sgr(style: &mut Style, params: &str) {
    let p: Vec<u16> = if params.is_empty() { vec![0] } else { params.split(';').map(|s| s.parse().unwrap_or(0)).collect() };
    let mut i = 0;
    while i < p.len() {
        let extended = |i: &mut usize| -> Option<(u8, u8, u8)> {
            match p.get(*i + 1) {
                Some(5) => {
                    *i += 2;
                    p.get(*i).map(|&n| color256(n as u8))
                }
                Some(2) => {
                    *i += 4;
                    Some((*p.get(*i - 2)? as u8, *p.get(*i - 1)? as u8, *p.get(*i)? as u8))
                }
                _ => None,
            }
        };
        match p[i] {
            0 => *style = Style::default(),
            1 => style.bold = true,
            2 => style.dim = true,
            3 => style.italic = true,
            4 => style.underline = true,
            7 => style.reverse = true,
            22 => (style.bold, style.dim) = (false, false),
            23 => style.italic = false,
            24 => style.underline = false,
            27 => style.reverse = false,
            n @ 30..=37 => style.fg = Some(base16((n - 30) as u8)),
            38 => style.fg = extended(&mut i),
            39 => style.fg = None,
            n @ 40..=47 => style.bg = Some(base16((n - 40) as u8)),
            48 => style.bg = extended(&mut i),
            49 => style.bg = None,
            n @ 90..=97 => style.fg = Some(base16((n - 90 + 8) as u8)),
            n @ 100..=107 => style.bg = Some(base16((n - 100 + 8) as u8)),
            _ => {}
        }
        i += 1;
    }
}

/// The screen as cells: [cols] x [rows], filled from the captured text.
pub fn parse(text: &str, cols: usize, rows: usize) -> Vec<Vec<Cell>> {
    let mut grid = vec![vec![BLANK; cols]; rows];
    let mut style = Style::default();
    for (y, line) in text.split('\n').take(rows).enumerate() {
        let mut x = 0;
        let mut it = line.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\x1b' {
                if it.peek() == Some(&'[') {
                    it.next();
                    let mut params = String::new();
                    for d in it.by_ref() {
                        if d.is_ascii_alphabetic() {
                            if d == 'm' {
                                sgr(&mut style, &params);
                            }
                            break;
                        }
                        params.push(d);
                    }
                }
                continue;
            }
            let w = c.width().unwrap_or(0);
            if w == 0 || x >= cols {
                continue;
            }
            grid[y][x] = Cell { ch: c, wide: w == 2, style };
            if w == 2 && x + 1 < cols {
                grid[y][x + 1] = Cell { ch: '\0', wide: false, style };
            }
            x += w;
        }
        // tmux leaves out the blanks at the end of a line; they keep the last background
        for cell in grid[y].iter_mut().skip(x) {
            cell.style = Style { bg: style.bg, ..Style::default() };
        }
    }
    grid
}

fn hex((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn escape(c: char) -> String {
    match c {
        '&' => "&amp;".into(),
        '<' => "&lt;".into(),
        '>' => "&gt;".into(),
        c => c.to_string(),
    }
}

pub fn svg(grid: &[Vec<Cell>]) -> String {
    let (cw, ch) = (8usize, 16usize);
    let cols = grid.first().map_or(0, Vec::len);
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" font-family=\"DejaVu Sans Mono,Noto Sans CJK JP,monospace\" font-size=\"13\">\n<rect width=\"100%\" height=\"100%\" fill=\"{}\"/>\n",
        cols * cw,
        grid.len() * ch,
        hex(DEFAULT_BG)
    );
    for (y, row) in grid.iter().enumerate() {
        for (x, cell) in row.iter().enumerate() {
            if cell.ch == '\0' {
                continue;
            }
            let s = cell.style;
            let (mut fg, mut bg) = (s.fg.unwrap_or(DEFAULT_FG), s.bg);
            if s.reverse {
                (fg, bg) = (bg.unwrap_or(DEFAULT_BG), Some(fg));
            }
            let width = if cell.wide { 2 } else { 1 } * cw;
            if let Some(bg) = bg {
                out.push_str(&format!("<rect x=\"{}\" y=\"{}\" width=\"{width}\" height=\"{ch}\" fill=\"{}\"/>", x * cw, y * ch, hex(bg)));
            }
            if !cell.ch.is_whitespace() {
                let mut attrs = String::new();
                if s.bold {
                    attrs.push_str(" font-weight=\"bold\"");
                }
                if s.italic {
                    attrs.push_str(" font-style=\"italic\"");
                }
                if s.underline {
                    attrs.push_str(" text-decoration=\"underline\"");
                }
                if s.dim {
                    attrs.push_str(" opacity=\"0.6\"");
                }
                out.push_str(&format!(
                    "<text x=\"{}\" y=\"{}\" fill=\"{}\"{attrs}>{}</text>",
                    x * cw,
                    y * ch + 12,
                    hex(fg),
                    escape(cell.ch)
                ));
            }
        }
        out.push('\n');
    }
    out.push_str("</svg>\n");
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(cols), Some(rows)) = (args.get(1).and_then(|s| s.parse().ok()), args.get(2).and_then(|s| s.parse().ok())) else {
        eprintln!("usage: ansi2svg <columns> <rows> < screen.ansi > screen.svg");
        std::process::exit(2);
    };
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).expect("stdin");
    print!("{}", svg(&parse(&text, cols, rows)));
}
