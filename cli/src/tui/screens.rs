//! The screen check: every screen drawn at a few terminal sizes, with long names, checked for what the
//! eye catches and unit tests miss (a key list cut off, a name no row can tell apart, a row wider than
//! the terminal). With `AINUM_SCREENS_DIR` set, each screen is also written there as `.txt` (what the
//! terminal shows) and `.svg` (with its colours), to look at (`scripts/check.sh`, the `TUI check` workflow).

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;

use super::app::App;
use super::bridge::{AppEvent, ModelInfo, ProviderInfo, Snapshot};
use super::style::Styles;
use super::text::{buffer_rows, width};
use super::view::draw;
use crate::theme::{ColorDepth, Palette, Theme};

/// The sizes every screen is drawn at: the smallest the screen supports, a common one, a wide one.
pub const SIZES: [(u16, u16); 3] = [(80, 24), (100, 30), (160, 50)];

/// The longest names the model list sees in use (a gateway's custom provider, a long upstream id).
pub const LONG_NAMES: [&str; 3] =
    ["deepseek/deepseek-v4.1-flash-1214-uncensored-abliterated-q8", "deepseek/deepseek-v4.1-flash-1214-uncensored", "openai/gpt-oss-120b"];

fn snapshot() -> Snapshot {
    let model = |id: &str| ModelInfo { id: id.into(), name: String::new(), context: 1_048_576, max_output: 0 };
    let gateway = ProviderInfo {
        id: "cloudflare-ai-gateway--custom-heabsy".into(),
        label: "custom-heabsy · Cloudflare".into(),
        key_id: "cloudflare-ai-gateway".into(),
        derived: true,
        split_prefix: "custom-heabsy/".into(),
        base_url: "https://api.cloudflare.com/client/v4/accounts/x/ai/v1".into(),
        has_key: true,
        models: LONG_NAMES.iter().map(|n| model(&format!("custom-heabsy/{n}"))).collect(),
        ..ProviderInfo::default()
    };
    let parent = ProviderInfo {
        id: "cloudflare-ai-gateway".into(),
        label: "Cloudflare AI Gateway (Sail research account)".into(),
        key_id: "cloudflare-ai-gateway".into(),
        base_url: gateway.base_url.clone(),
        has_key: true,
        ..ProviderInfo::default()
    };
    let demo = ProviderInfo {
        id: "demo".into(),
        label: "Demo (no network)".into(),
        key_id: "demo".into(),
        demo: true,
        local: true,
        models: vec![model("arce-demo")],
        ..ProviderInfo::default()
    };
    let mut s = Snapshot {
        model: format!("cloudflare-ai-gateway--custom-heabsy|custom-heabsy/{}", LONG_NAMES[0]),
        cwd: "/mnt/extssd/VS_VSCodeProjects/commoncore/M1/ft_printf".into(),
        branch: Some("main".into()),
        context: Some((12_000, 1_048_576)),
        providers: vec![parent, gateway, demo],
        session_id: "20261223-091800-abcd".into(),
        ..Snapshot::default()
    };
    s.settings.thinking = true;
    s.settings.effort = 0.6;
    s
}

fn app(theme: Theme) -> App {
    let mut a = App::new(Styles::new(theme), false);
    a.on_event(AppEvent::Snapshot(Box::new(snapshot())));
    a
}

/// How a screen is reached from a fresh app.
type Open = fn(&mut App);

/// The screens: a name and how to reach it from a fresh app.
pub fn screens() -> Vec<(&'static str, Open)> {
    fn key(a: &mut App, code: KeyCode, mods: KeyModifiers) {
        a.on_key(KeyEvent::new(code, mods));
    }
    vec![
        ("main", |_| {}),
        ("model", |a| {
            a.open_named("model");
        }),
        ("model-filtered", |a| {
            a.open_named("model");
            for c in "1214".chars() {
                key(a, KeyCode::Char(c), KeyModifiers::NONE);
            }
        }),
        ("provider", |a| {
            a.open_named("provider");
        }),
        ("settings", |a| {
            a.open_named("settings");
        }),
        ("help", |a| {
            a.open_named("help");
        }),
        ("palette", |a| {
            a.open_named("palette");
        }),
        ("slash-popup", |a| {
            for c in "/mod".chars() {
                key(a, KeyCode::Char(c), KeyModifiers::NONE);
            }
        }),
        ("effort-max", |a| {
            key(a, KeyCode::Char('t'), KeyModifiers::CONTROL);
        }),
    ]
}

/// Draws [a] at [w]×[h].
pub fn render(a: &mut App, w: u16, h: u16) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| draw(f, a)).unwrap();
    t.backend().buffer().clone()
}

/// What is wrong with a drawn screen, in words; empty when nothing is.
pub fn problems(name: &str, rows: &[String], w: u16) -> Vec<String> {
    let mut out = vec![];
    for (i, r) in rows.iter().enumerate() {
        if width(r) != w as usize {
            out.push(format!("{name}: row {i} is {} columns wide, not {w}", width(r)));
        }
    }
    // a key list (a line of `·`-separated keys near the bottom of a box) must never end cut off
    for r in rows {
        let inner = r.trim_matches(|c: char| c == '│' || c == ' ');
        let keys = inner.matches(" · ").count();
        if keys >= 2 && inner.ends_with('…') && (inner.contains("Esc") || inner.contains("Ctrl+") || inner.contains("Enter")) {
            out.push(format!("{name}: a key list is cut off: {inner}"));
        }
    }
    // the model in use and a selected name are shown whole somewhere on the model screens
    // (a long name may run over several lines: they are read as one text)
    let joined: String = rows.iter().map(|r| r.trim_matches(|c: char| c == '│' || c == ' ')).collect();
    if name.starts_with("model") && !joined.contains(LONG_NAMES[0]) {
        out.push(format!("{name}: the selected long name is shown nowhere in full"));
    }
    out
}

/// `rgb(r,g,b)` of a cell colour, or [fallback].
fn css(c: Color, fallback: &str) -> String {
    match c {
        Color::Rgb(r, g, b) => format!("rgb({r},{g},{b})"),
        Color::Reset => fallback.into(),
        Color::Black => "#000".into(),
        Color::White | Color::Gray => "#ddd".into(),
        Color::DarkGray => "#777".into(),
        Color::Red | Color::LightRed => "#e66".into(),
        Color::Green | Color::LightGreen => "#6c6".into(),
        Color::Yellow | Color::LightYellow => "#dc6".into(),
        Color::Blue | Color::LightBlue => "#69e".into(),
        Color::Magenta | Color::LightMagenta => "#c6c".into(),
        Color::Cyan | Color::LightCyan => "#6cc".into(),
        Color::Indexed(i) => format!("hsl({},40%,60%)", (i as u32 * 37) % 360),
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The screen as an SVG picture (a monospace grid, 8×16 per column), with each cell's colours.
pub fn svg(buf: &Buffer) -> String {
    let (w, h) = (buf.area.width, buf.area.height);
    let (cw, ch) = (8u32, 16u32);
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" font-family=\"DejaVu Sans Mono,monospace\" font-size=\"13\">\n<rect width=\"100%\" height=\"100%\" fill=\"#0d0d10\"/>\n",
        w as u32 * cw,
        h as u32 * ch
    );
    for y in 0..h {
        let mut x = 0;
        while x < w {
            let cell = &buf[(x, y)];
            let sym = cell.symbol();
            let cols = width(sym).max(1) as u16;
            let bg = css(cell.bg, "none");
            if bg != "none" {
                out.push_str(&format!(
                    "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{ch}\" fill=\"{bg}\"/>",
                    x as u32 * cw,
                    y as u32 * ch,
                    cols as u32 * cw
                ));
            }
            if !sym.trim().is_empty() {
                out.push_str(&format!(
                    "<text x=\"{}\" y=\"{}\" fill=\"{}\">{}</text>",
                    x as u32 * cw,
                    y as u32 * ch + 12,
                    css(cell.fg, "#ddd"),
                    escape(sym)
                ));
            }
            x += cols;
        }
        out.push('\n');
    }
    out.push_str("</svg>\n");
    out
}

/// Draws every screen at every size; writes them to [dir] when given; returns the problems found.
pub fn check_all(dir: Option<&Path>) -> Vec<String> {
    let mut found = vec![];
    for (name, open) in screens() {
        for (w, h) in SIZES {
            let mut plain = app(Theme::plain());
            open(&mut plain);
            let buf = render(&mut plain, w, h);
            let rows = buffer_rows(&buf, w, h);
            found.extend(problems(&format!("{name} {w}x{h}"), &rows, w));
            if let Some(dir) = dir {
                let _ = std::fs::create_dir_all(dir);
                let _ = std::fs::write(dir.join(format!("{name}_{w}x{h}.txt")), rows.join("\n") + "\n");
                let mut coloured = app(Theme { palette: Palette::DARK, depth: ColorDepth::TrueColor });
                open(&mut coloured);
                let _ = std::fs::write(dir.join(format!("{name}_{w}x{h}.svg")), svg(&render(&mut coloured, w, h)));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_screen_at_every_size_shows_its_keys_and_names_whole() {
        let dir = std::env::var_os("AINUM_SCREENS_DIR").map(std::path::PathBuf::from);
        let found = check_all(dir.as_deref());
        assert!(found.is_empty(), "screen problems:\n{}", found.join("\n"));
    }

    #[test]
    fn a_cut_key_list_and_a_too_wide_row_are_found() {
        let rows = vec!["│/ filter · Ctrl+T test · Ctrl+K key · E…│".to_string(), "x".repeat(81)];
        let found = problems("provider", &rows, 80);
        assert!(found.iter().any(|p| p.contains("cut off")), "{found:?}");
        assert!(found.iter().any(|p| p.contains("81 columns")), "{found:?}");
        assert!(svg(&Buffer::empty(ratatui::layout::Rect::new(0, 0, 2, 1))).starts_with("<svg"));
    }
}
