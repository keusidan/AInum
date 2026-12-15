//! Colours of the full-screen display: only the shared design tokens (`arce_base::tokens`), through
//! the same [`Theme`] the line display uses, so `NO_COLOR`, the 256-colour fallback and the
//! `theme` setting apply here too.

use ratatui::style::{Color, Modifier, Style};

use crate::theme::{ColorDepth, Rgb, Theme, Token};

/// The brand gradient of the X mark, as on the app icon: violet to blue (truecolor only).
pub const BRAND_FROM: Rgb = Rgb(0xC9, 0x95, 0xEA);
pub const BRAND_TO: Rgb = Rgb(0x10, 0x90, 0xFF);

#[derive(Clone, Copy, Debug)]
pub struct Styles {
    pub theme: Theme,
}

impl Styles {
    pub fn new(theme: Theme) -> Styles {
        Styles { theme }
    }

    /// The theme of this run (set once at start from the settings and the terminal).
    pub fn current() -> Styles {
        Styles::new(*crate::theme::theme())
    }

    pub fn colored(&self) -> bool {
        self.theme.depth != ColorDepth::None
    }

    pub fn truecolor(&self) -> bool {
        self.theme.depth == ColorDepth::TrueColor
    }

    pub fn rgb(&self, c: Rgb) -> Option<Color> {
        match self.theme.depth {
            ColorDepth::None => None,
            ColorDepth::TrueColor => Some(Color::Rgb(c.0, c.1, c.2)),
            ColorDepth::Ansi256 => Some(Color::Indexed(crate::theme::to_ansi256(c))),
        }
    }

    pub fn color(&self, t: Token) -> Option<Color> {
        self.rgb(t.of(&self.theme.palette))
    }

    /// A foreground token. Without colour, faint things are dimmed so the hierarchy stays.
    pub fn fg(&self, t: Token) -> Style {
        match self.color(t) {
            Some(c) => Style::default().fg(c),
            None => match t {
                Token::Faint | Token::Muted | Token::Line => Style::default().add_modifier(Modifier::DIM),
                _ => Style::default(),
            },
        }
    }

    pub fn bold(&self, t: Token) -> Style {
        self.fg(t).add_modifier(Modifier::BOLD)
    }

    /// A background token.
    pub fn on(&self, fg: Token, bg: Token) -> Style {
        match (self.color(fg), self.color(bg)) {
            (Some(f), Some(b)) => Style::default().fg(f).bg(b),
            _ => Style::default().add_modifier(Modifier::REVERSED),
        }
    }

    /// The whole screen: the background colour and the text colour.
    pub fn base(&self) -> Style {
        match (self.color(Token::Ink), self.color(Token::Bg)) {
            (Some(f), Some(b)) => Style::default().fg(f).bg(b),
            _ => Style::default(),
        }
    }

    /// The colour of column [i] of [n] on the brand gradient; None unless truecolor.
    pub fn brand(&self, i: usize, n: usize) -> Option<Color> {
        self.brand_at(if n <= 1 { 0.0 } else { i as f32 / (n - 1) as f32 })
    }

    /// The colour at [t] (0 = violet, 1 = blue, clamped) on the brand gradient; None unless truecolor.
    pub fn brand_at(&self, t: f32) -> Option<Color> {
        if !self.truecolor() {
            return None;
        }
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Some(Color::Rgb(mix(BRAND_FROM.0, BRAND_TO.0), mix(BRAND_FROM.1, BRAND_TO.1), mix(BRAND_FROM.2, BRAND_TO.2)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Palette;

    #[test]
    fn colours_come_from_the_shared_tokens() {
        let s = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::TrueColor });
        // dark is black based and the accent is the shared one (#93A5E8)
        assert_eq!(s.color(Token::Bg), Some(Color::Rgb(0, 0, 0)));
        assert_eq!(s.color(Token::Accent), Some(Color::Rgb(0x93, 0xA5, 0xE8)));
        let s = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::Ansi256 });
        assert!(matches!(s.color(Token::Accent), Some(Color::Indexed(_))));
    }

    #[test]
    fn no_colour_keeps_the_hierarchy_with_attributes_only() {
        let s = Styles::new(Theme::plain());
        assert_eq!(s.color(Token::Accent), None);
        assert!(s.fg(Token::Faint).add_modifier.contains(Modifier::DIM));
        assert_eq!(s.base(), Style::default());
        assert_eq!(s.brand(0, 5), None);
    }

    #[test]
    fn brand_gradient_runs_violet_to_blue_in_truecolor_only() {
        let s = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::TrueColor });
        assert_eq!(s.brand(0, 8), Some(Color::Rgb(0xC9, 0x95, 0xEA)));
        assert_eq!(s.brand(7, 8), Some(Color::Rgb(0x10, 0x90, 0xFF)));
        assert_eq!(s.brand_at(0.0), Some(Color::Rgb(0xC9, 0x95, 0xEA)));
        assert_eq!(s.brand_at(1.0), Some(Color::Rgb(0x10, 0x90, 0xFF)));
        assert_eq!(s.brand_at(-3.0), s.brand_at(0.0));
        assert_eq!(s.brand_at(9.0), s.brand_at(1.0));
        let s256 = Styles::new(Theme { palette: Palette::DARK, depth: ColorDepth::Ansi256 });
        assert_eq!(s256.brand(3, 8), None);
        assert_eq!(s256.brand_at(0.5), None);
    }
}
