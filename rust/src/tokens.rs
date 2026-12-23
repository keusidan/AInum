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
        bg: Rgb(0x00, 0x00, 0x00),
        surface: Rgb(0x0D, 0x0D, 0x0D),
        surface2: Rgb(0x14, 0x14, 0x14),
        surface3: Rgb(0x1F, 0x1F, 0x1F),
        ink: Rgb(0xF2, 0xF2, 0xF2),
        muted: Rgb(0xA3, 0xA3, 0xA3),
        faint: Rgb(0x8A, 0x8A, 0x8A),
        line: Rgb(0x26, 0x26, 0x26),
        accent: Rgb(0x93, 0xA5, 0xE8),
        accent2: Rgb(0xB3, 0xC0, 0xF2),
        accent_soft: Rgb(0x17, 0x1B, 0x30),
        green: Rgb(0x2E, 0xE6, 0xA8),
        green_soft: Rgb(0x0F, 0x2A, 0x22),
        amber: Rgb(0xE2, 0xAD, 0x62),
        amber_soft: Rgb(0x2A, 0x21, 0x12),
        red: Rgb(0xFF, 0x6B, 0x81),
        user_bubble: Rgb(0x26, 0x26, 0x26),
    };
}

/// A colour theme: its id (what the settings store), the name shown, and its palettes. A theme without a light
/// palette is dark only: asked for light, it gives its dark one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeDef {
    pub id: &'static str,
    pub label: &'static str,
    pub dark: Palette,
    pub light: Option<Palette>,
}

impl ThemeDef {
    /// The palette for a light (`true`) or dark background; a dark-only theme gives its dark one either way.
    pub fn palette(&self, light: bool) -> Palette {
        if light { self.light.unwrap_or(self.dark) } else { self.dark }
    }
}

/// The id of the default theme ([Palette::DARK] and [Palette::LIGHT]).
pub const DEFAULT_THEME: &str = "ainum";

/// Every theme, the default first (`spec/tokens.json`: `dark` and `light`, then `themes`).
pub const THEMES: &[ThemeDef] = &[
    ThemeDef { id: DEFAULT_THEME, label: "AInum", dark: Palette::DARK, light: Some(Palette::LIGHT) },
    ThemeDef {
        id: "tokyonight",
        label: "Tokyo Night",
        dark: Palette {
            bg: Rgb(0x1A, 0x1B, 0x26),
            surface: Rgb(0x16, 0x16, 0x1E),
            surface2: Rgb(0x22, 0x24, 0x34),
            surface3: Rgb(0x29, 0x2E, 0x42),
            ink: Rgb(0xC0, 0xCA, 0xF5),
            muted: Rgb(0xA9, 0xB1, 0xD6),
            faint: Rgb(0x7B, 0x82, 0xA8),
            line: Rgb(0x35, 0x3B, 0x55),
            accent: Rgb(0x7A, 0xA2, 0xF7),
            accent2: Rgb(0xBB, 0x9A, 0xF7),
            accent_soft: Rgb(0x28, 0x2F, 0x45),
            green: Rgb(0x9E, 0xCE, 0x6A),
            green_soft: Rgb(0x2E, 0x36, 0x30),
            amber: Rgb(0xE0, 0xAF, 0x68),
            amber_soft: Rgb(0x38, 0x31, 0x30),
            red: Rgb(0xF7, 0x76, 0x8E),
            user_bubble: Rgb(0x29, 0x2E, 0x42),
        },
        light: Some(Palette {
            bg: Rgb(0xE1, 0xE2, 0xE7),
            surface: Rgb(0xEE, 0xEF, 0xF2),
            surface2: Rgb(0xD0, 0xD5, 0xE3),
            surface3: Rgb(0xC4, 0xC8, 0xDA),
            ink: Rgb(0x37, 0x60, 0xBF),
            muted: Rgb(0x53, 0x62, 0x97),
            faint: Rgb(0x5C, 0x63, 0x88),
            line: Rgb(0xC1, 0xC9, 0xDF),
            accent: Rgb(0x2E, 0x7D, 0xE9),
            accent2: Rgb(0x98, 0x54, 0xF1),
            accent_soft: Rgb(0xCC, 0xD6, 0xE7),
            green: Rgb(0x58, 0x75, 0x39),
            green_soft: Rgb(0xD1, 0xD5, 0xD2),
            amber: Rgb(0x8C, 0x6C, 0x3E),
            amber_soft: Rgb(0xD7, 0xD4, 0xD3),
            red: Rgb(0xF5, 0x2A, 0x65),
            user_bubble: Rgb(0xC4, 0xC8, 0xDA),
        }),
    },
    ThemeDef {
        id: "catppuccin",
        label: "Catppuccin",
        dark: Palette {
            bg: Rgb(0x1E, 0x1E, 0x2E),
            surface: Rgb(0x18, 0x18, 0x25),
            surface2: Rgb(0x31, 0x32, 0x44),
            surface3: Rgb(0x45, 0x47, 0x5A),
            ink: Rgb(0xCD, 0xD6, 0xF4),
            muted: Rgb(0xBA, 0xC2, 0xDE),
            faint: Rgb(0x93, 0x99, 0xB2),
            line: Rgb(0x31, 0x32, 0x44),
            accent: Rgb(0x89, 0xB4, 0xFA),
            accent2: Rgb(0xB4, 0xBE, 0xFE),
            accent_soft: Rgb(0x2E, 0x34, 0x4D),
            green: Rgb(0xA6, 0xE3, 0xA1),
            green_soft: Rgb(0x32, 0x3C, 0x3F),
            amber: Rgb(0xF9, 0xE2, 0xAF),
            amber_soft: Rgb(0x3F, 0x3B, 0x41),
            red: Rgb(0xF3, 0x8B, 0xA8),
            user_bubble: Rgb(0x31, 0x32, 0x44),
        },
        light: Some(Palette {
            bg: Rgb(0xEF, 0xF1, 0xF5),
            surface: Rgb(0xF9, 0xF9, 0xFB),
            surface2: Rgb(0xE6, 0xE9, 0xEF),
            surface3: Rgb(0xDC, 0xE0, 0xE8),
            ink: Rgb(0x4C, 0x4F, 0x69),
            muted: Rgb(0x5C, 0x5F, 0x77),
            faint: Rgb(0x6A, 0x6D, 0x82),
            line: Rgb(0xCC, 0xD0, 0xDA),
            accent: Rgb(0x1E, 0x66, 0xF5),
            accent2: Rgb(0x72, 0x87, 0xFD),
            accent_soft: Rgb(0xD6, 0xE0, 0xF5),
            green: Rgb(0x3F, 0x9D, 0x2A),
            green_soft: Rgb(0xDA, 0xE7, 0xDD),
            amber: Rgb(0xC0, 0x7A, 0x19),
            amber_soft: Rgb(0xE9, 0xE3, 0xDB),
            red: Rgb(0xD2, 0x0F, 0x39),
            user_bubble: Rgb(0xDC, 0xE0, 0xE8),
        }),
    },
    ThemeDef {
        id: "nord",
        label: "Nord",
        dark: Palette {
            bg: Rgb(0x2E, 0x34, 0x40),
            surface: Rgb(0x3B, 0x42, 0x52),
            surface2: Rgb(0x43, 0x4C, 0x5E),
            surface3: Rgb(0x4C, 0x56, 0x6A),
            ink: Rgb(0xEC, 0xEF, 0xF4),
            muted: Rgb(0xD8, 0xDE, 0xE9),
            faint: Rgb(0xAE, 0xB5, 0xC3),
            line: Rgb(0x43, 0x4C, 0x5E),
            accent: Rgb(0x88, 0xC0, 0xD0),
            accent2: Rgb(0x81, 0xA1, 0xC1),
            accent_soft: Rgb(0x3C, 0x49, 0x56),
            green: Rgb(0xA3, 0xBE, 0x8C),
            green_soft: Rgb(0x40, 0x49, 0x4B),
            amber: Rgb(0xEB, 0xCB, 0x8B),
            amber_soft: Rgb(0x4A, 0x4B, 0x4B),
            red: Rgb(0xC8, 0x77, 0x7F),
            user_bubble: Rgb(0x43, 0x4C, 0x5E),
        },
        light: Some(Palette {
            bg: Rgb(0xEC, 0xEF, 0xF4),
            surface: Rgb(0xF7, 0xF9, 0xFB),
            surface2: Rgb(0xE5, 0xE9, 0xF0),
            surface3: Rgb(0xD8, 0xDE, 0xE9),
            ink: Rgb(0x2E, 0x34, 0x40),
            muted: Rgb(0x3B, 0x42, 0x52),
            faint: Rgb(0x4C, 0x56, 0x6A),
            line: Rgb(0xD8, 0xDE, 0xE9),
            accent: Rgb(0x5E, 0x81, 0xAC),
            accent2: Rgb(0xB4, 0x8E, 0xAD),
            accent_soft: Rgb(0xDB, 0xE2, 0xEB),
            green: Rgb(0x7C, 0x90, 0x6A),
            green_soft: Rgb(0xDF, 0xE4, 0xE3),
            amber: Rgb(0xB7, 0x77, 0x63),
            amber_soft: Rgb(0xE6, 0xE1, 0xE3),
            red: Rgb(0xBF, 0x61, 0x6A),
            user_bubble: Rgb(0xD8, 0xDE, 0xE9),
        }),
    },
    ThemeDef {
        id: "gruvbox",
        label: "Gruvbox",
        dark: Palette {
            bg: Rgb(0x28, 0x28, 0x28),
            surface: Rgb(0x1D, 0x20, 0x21),
            surface2: Rgb(0x3C, 0x38, 0x36),
            surface3: Rgb(0x50, 0x49, 0x45),
            ink: Rgb(0xEB, 0xDB, 0xB2),
            muted: Rgb(0xD5, 0xC4, 0xA1),
            faint: Rgb(0x9B, 0x8D, 0x7F),
            line: Rgb(0x3C, 0x38, 0x36),
            accent: Rgb(0x83, 0xA5, 0x98),
            accent2: Rgb(0xD3, 0x86, 0x9B),
            accent_soft: Rgb(0x36, 0x3B, 0x39),
            green: Rgb(0xB8, 0xBB, 0x26),
            green_soft: Rgb(0x3E, 0x3E, 0x28),
            amber: Rgb(0xFA, 0xBD, 0x2F),
            amber_soft: Rgb(0x48, 0x3E, 0x29),
            red: Rgb(0xFB, 0x49, 0x34),
            user_bubble: Rgb(0x3C, 0x38, 0x36),
        },
        light: Some(Palette {
            bg: Rgb(0xFB, 0xF1, 0xC7),
            surface: Rgb(0xF9, 0xF5, 0xD7),
            surface2: Rgb(0xEB, 0xDB, 0xB2),
            surface3: Rgb(0xD5, 0xC4, 0xA1),
            ink: Rgb(0x3C, 0x38, 0x36),
            muted: Rgb(0x50, 0x49, 0x45),
            faint: Rgb(0x77, 0x6B, 0x60),
            line: Rgb(0xD5, 0xC4, 0xA1),
            accent: Rgb(0x07, 0x66, 0x78),
            accent2: Rgb(0x8F, 0x3F, 0x71),
            accent_soft: Rgb(0xDE, 0xE0, 0xBE),
            green: Rgb(0x79, 0x74, 0x0E),
            green_soft: Rgb(0xEB, 0xE2, 0xB1),
            amber: Rgb(0xB5, 0x76, 0x14),
            amber_soft: Rgb(0xF3, 0xE2, 0xB2),
            red: Rgb(0x9D, 0x00, 0x06),
            user_bubble: Rgb(0xEB, 0xDB, 0xB2),
        }),
    },
    ThemeDef {
        id: "dracula",
        label: "Dracula",
        dark: Palette {
            bg: Rgb(0x28, 0x2A, 0x36),
            surface: Rgb(0x20, 0x22, 0x2B),
            surface2: Rgb(0x36, 0x38, 0x48),
            surface3: Rgb(0x44, 0x47, 0x5A),
            ink: Rgb(0xF8, 0xF8, 0xF2),
            muted: Rgb(0xBC, 0xC2, 0xD3),
            faint: Rgb(0x85, 0x91, 0xB8),
            line: Rgb(0x44, 0x47, 0x5A),
            accent: Rgb(0xBD, 0x93, 0xF9),
            accent2: Rgb(0xFF, 0x79, 0xC6),
            accent_soft: Rgb(0x3E, 0x3A, 0x53),
            green: Rgb(0x50, 0xFA, 0x7B),
            green_soft: Rgb(0x2E, 0x49, 0x40),
            amber: Rgb(0xFF, 0xB8, 0x6C),
            amber_soft: Rgb(0x48, 0x3F, 0x3E),
            red: Rgb(0xFF, 0x55, 0x55),
            user_bubble: Rgb(0x44, 0x47, 0x5A),
        },
        light: None,
    },
    ThemeDef {
        id: "solarized",
        label: "Solarized",
        dark: Palette {
            bg: Rgb(0x00, 0x2B, 0x36),
            surface: Rgb(0x07, 0x36, 0x42),
            surface2: Rgb(0x1B, 0x44, 0x4F),
            surface3: Rgb(0x2B, 0x4F, 0x59),
            ink: Rgb(0x93, 0xA1, 0xA1),
            muted: Rgb(0x8D, 0x9D, 0x9E),
            faint: Rgb(0x8A, 0x9B, 0xA1),
            line: Rgb(0x1F, 0x47, 0x51),
            accent: Rgb(0x26, 0x8B, 0xD2),
            accent2: Rgb(0x6C, 0x71, 0xC4),
            accent_soft: Rgb(0x06, 0x39, 0x4D),
            green: Rgb(0x85, 0x99, 0x00),
            green_soft: Rgb(0x14, 0x3C, 0x2E),
            amber: Rgb(0xB5, 0x89, 0x00),
            amber_soft: Rgb(0x1B, 0x39, 0x2E),
            red: Rgb(0xDE, 0x3E, 0x3B),
            user_bubble: Rgb(0x07, 0x36, 0x42),
        },
        light: Some(Palette {
            bg: Rgb(0xFD, 0xF6, 0xE3),
            surface: Rgb(0xFE, 0xFA, 0xF1),
            surface2: Rgb(0xEE, 0xE8, 0xD5),
            surface3: Rgb(0xD7, 0xD6, 0xC8),
            ink: Rgb(0x58, 0x6E, 0x75),
            muted: Rgb(0x5F, 0x74, 0x7B),
            faint: Rgb(0x66, 0x73, 0x75),
            line: Rgb(0xEE, 0xE8, 0xD5),
            accent: Rgb(0x26, 0x8B, 0xD2),
            accent2: Rgb(0x6C, 0x71, 0xC4),
            accent_soft: Rgb(0xE3, 0xE9, 0xE1),
            green: Rgb(0x82, 0x96, 0x00),
            green_soft: Rgb(0xEE, 0xEA, 0xC8),
            amber: Rgb(0xB1, 0x86, 0x00),
            amber_soft: Rgb(0xF4, 0xE9, 0xC8),
            red: Rgb(0xDC, 0x32, 0x2F),
            user_bubble: Rgb(0xEE, 0xE8, 0xD5),
        }),
    },
];

/// The theme [id]; the default one for an id no theme has.
pub fn theme(id: &str) -> &'static ThemeDef {
    THEMES.iter().find(|t| t.id == id.trim()).unwrap_or(&THEMES[0])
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

    #[test]
    fn a_theme_is_found_by_id_and_an_unknown_one_is_the_default() {
        assert_eq!(theme("nord").label, "Nord");
        assert_eq!(theme("nope").id, DEFAULT_THEME);
        assert_eq!(theme(DEFAULT_THEME).palette(false), Palette::DARK);
        assert_eq!(theme(DEFAULT_THEME).palette(true), Palette::LIGHT);
        let dracula = theme("dracula");
        assert!(dracula.light.is_none());
        assert_eq!(dracula.palette(true), dracula.dark, "dark only: light gives the dark palette");
    }
}
