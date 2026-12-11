//! Canonical design color tokens for light and dark palettes.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }

    pub fn from_hex(s: &str) -> Option<Rgb> {
        let hex = s.trim().strip_prefix('#')?;
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Rgb(r, g, b))
    }
}

/// One set of design tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub bg: Rgb,
    pub surface: Rgb,
    pub surface2: Rgb,
    pub surface3: Rgb,
    pub ink: Rgb,
    pub muted: Rgb,
    pub faint: Rgb,
    pub line: Rgb,
    pub accent: Rgb,
    pub accent2: Rgb,
    pub accent_soft: Rgb,
    pub green: Rgb,
    pub green_soft: Rgb,
    pub amber: Rgb,
    pub amber_soft: Rgb,
    pub red: Rgb,
    pub user_bubble: Rgb,
}

impl Palette {
    pub const LIGHT: Palette = Palette {
        bg: Rgb(0xF6, 0xF7, 0xFA),
        surface: Rgb(0xFF, 0xFF, 0xFF),
        surface2: Rgb(0xF1, 0xF3, 0xF7),
        surface3: Rgb(0xE9, 0xEC, 0xF2),
        ink: Rgb(0x1C, 0x20, 0x2B),
        muted: Rgb(0x55, 0x60, 0x68),
        faint: Rgb(0x66, 0x72, 0x80),
        line: Rgb(0xE4, 0xE7, 0xED),
        accent: Rgb(0x5D, 0x67, 0xE8),
        accent2: Rgb(0x7A, 0x82, 0xF3),
        accent_soft: Rgb(0xEE, 0xF0, 0xFF),
        green: Rgb(0x2E, 0x9D, 0x76),
        green_soft: Rgb(0xE7, 0xF6, 0xF0),
        amber: Rgb(0xBD, 0x7A, 0x1D),
        amber_soft: Rgb(0xFF, 0xF4, 0xE4),
        red: Rgb(0xC0, 0x4B, 0x52),
        user_bubble: Rgb(0xE9, 0xEB, 0xFF),
    };

    pub const DARK: Palette = Palette {
        bg: Rgb(0x10, 0x11, 0x16),
        surface: Rgb(0x19, 0x1B, 0x22),
        surface2: Rgb(0x20, 0x23, 0x2C),
        surface3: Rgb(0x2B, 0x2F, 0x3A),
        ink: Rgb(0xF0, 0xF1, 0xF5),
        muted: Rgb(0xA2, 0xA7, 0xB3),
        faint: Rgb(0x80, 0x8B, 0xA6),
        line: Rgb(0x30, 0x33, 0x3E),
        accent: Rgb(0x8C, 0x93, 0xFF),
        accent2: Rgb(0xA4, 0xA9, 0xFF),
        accent_soft: Rgb(0x29, 0x2B, 0x49),
        green: Rgb(0x67, 0xC8, 0xA0),
        green_soft: Rgb(0x20, 0x3A, 0x33),
        amber: Rgb(0xE2, 0xAD, 0x62),
        amber_soft: Rgb(0x3C, 0x30, 0x21),
        red: Rgb(0xE0, 0x7A, 0x80),
        user_bubble: Rgb(0x29, 0x2B, 0x49),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_hex_round_trip() {
        let accent = Palette::LIGHT.accent;
        assert_eq!(accent.to_hex(), "#5D67E8");
        assert_eq!(Rgb::from_hex("#5D67E8"), Some(accent));
        assert_eq!(Rgb::from_hex("#5d67e8"), Some(accent));
        assert_eq!(Rgb::from_hex("5D67E8"), None);
        assert_eq!(Rgb::from_hex("#XYZ123"), None);
    }
}
