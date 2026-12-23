/// An immutable 24-bit RGB color token.
class ArceRgb {
  const ArceRgb(this.r, this.g, this.b);

  final int r;
  final int g;
  final int b;

  /// Packed 32-bit ARGB integer (`0xFFRRGGBB`) for UI layers.
  int get argb =>
      0xFF000000 | ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF);

  static String _hexByte(int value) =>
      (value & 0xFF).toRadixString(16).padLeft(2, '0').toUpperCase();

  /// Uppercase `#RRGGBB` hex representation matching `spec/tokens.json`.
  String toHex() => '#${_hexByte(r)}${_hexByte(g)}${_hexByte(b)}';

  /// Parses `#RRGGBB`, returning null when malformed.
  static ArceRgb? tryFromHex(String s) {
    final trimmed = s.trim();
    if (!RegExp(r'^#[0-9A-Fa-f]{6}$').hasMatch(trimmed)) return null;
    final r = int.parse(trimmed.substring(1, 3), radix: 16);
    final g = int.parse(trimmed.substring(3, 5), radix: 16);
    final b = int.parse(trimmed.substring(5, 7), radix: 16);
    return ArceRgb(r, g, b);
  }

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      (other is ArceRgb && other.r == r && other.g == g && other.b == b);

  @override
  int get hashCode => Object.hash(r, g, b);

  @override
  String toString() => 'ArceRgb(${toHex()})';
}

/// Canonical light and dark color palettes matching `spec/tokens.json`.
class ArcePalette {
  const ArcePalette({
    required this.bg,
    required this.surface,
    required this.surface2,
    required this.surface3,
    required this.ink,
    required this.muted,
    required this.faint,
    required this.line,
    required this.accent,
    required this.accent2,
    required this.accentSoft,
    required this.green,
    required this.greenSoft,
    required this.amber,
    required this.amberSoft,
    required this.red,
    required this.userBubble,
  });

  final ArceRgb bg;
  final ArceRgb surface;
  final ArceRgb surface2;
  final ArceRgb surface3;
  final ArceRgb ink;
  final ArceRgb muted;
  final ArceRgb faint;
  final ArceRgb line;
  final ArceRgb accent;
  final ArceRgb accent2;
  final ArceRgb accentSoft;
  final ArceRgb green;
  final ArceRgb greenSoft;
  final ArceRgb amber;
  final ArceRgb amberSoft;
  final ArceRgb red;
  final ArceRgb userBubble;

  static const light = ArcePalette(
    bg: ArceRgb(0xF6, 0xF7, 0xFA),
    surface: ArceRgb(0xFF, 0xFF, 0xFF),
    surface2: ArceRgb(0xF1, 0xF3, 0xF7),
    surface3: ArceRgb(0xE9, 0xEC, 0xF2),
    ink: ArceRgb(0x1C, 0x20, 0x2B),
    muted: ArceRgb(0x55, 0x60, 0x68),
    faint: ArceRgb(0x66, 0x72, 0x80),
    line: ArceRgb(0xE4, 0xE7, 0xED),
    accent: ArceRgb(0x5D, 0x67, 0xE8),
    accent2: ArceRgb(0x7A, 0x82, 0xF3),
    accentSoft: ArceRgb(0xEE, 0xF0, 0xFF),
    green: ArceRgb(0x2E, 0x9D, 0x76),
    greenSoft: ArceRgb(0xE7, 0xF6, 0xF0),
    amber: ArceRgb(0xBD, 0x7A, 0x1D),
    amberSoft: ArceRgb(0xFF, 0xF4, 0xE4),
    red: ArceRgb(0xC0, 0x4B, 0x52),
    userBubble: ArceRgb(0xE9, 0xEB, 0xFF),
  );

  static const dark = ArcePalette(
    bg: ArceRgb(0x00, 0x00, 0x00),
    surface: ArceRgb(0x0D, 0x0D, 0x0D),
    surface2: ArceRgb(0x14, 0x14, 0x14),
    surface3: ArceRgb(0x1F, 0x1F, 0x1F),
    ink: ArceRgb(0xF2, 0xF2, 0xF2),
    muted: ArceRgb(0xA3, 0xA3, 0xA3),
    faint: ArceRgb(0x8A, 0x8A, 0x8A),
    line: ArceRgb(0x26, 0x26, 0x26),
    accent: ArceRgb(0x93, 0xA5, 0xE8),
    accent2: ArceRgb(0xB3, 0xC0, 0xF2),
    accentSoft: ArceRgb(0x17, 0x1B, 0x30),
    green: ArceRgb(0x2E, 0xE6, 0xA8),
    greenSoft: ArceRgb(0x0F, 0x2A, 0x22),
    amber: ArceRgb(0xE2, 0xAD, 0x62),
    amberSoft: ArceRgb(0x2A, 0x21, 0x12),
    red: ArceRgb(0xFF, 0x6B, 0x81),
    userBubble: ArceRgb(0x26, 0x26, 0x26),
  );

  /// Returns all 17 palette tokens keyed by their canonical `spec/tokens.json` names.
  Map<String, ArceRgb> toMap() => {
    'bg': bg,
    'surface': surface,
    'surface2': surface2,
    'surface3': surface3,
    'ink': ink,
    'muted': muted,
    'faint': faint,
    'line': line,
    'accent': accent,
    'accent2': accent2,
    'accent_soft': accentSoft,
    'green': green,
    'green_soft': greenSoft,
    'amber': amber,
    'amber_soft': amberSoft,
    'red': red,
    'user_bubble': userBubble,
  };
}

/// A colour theme: its id (what the settings store), the name shown, and its palettes. A theme without a light
/// palette is dark only: asked for light, it gives its dark one.
class ArceTheme {
  const ArceTheme({
    required this.id,
    required this.label,
    required this.dark,
    this.light,
  });

  final String id;
  final String label;
  final ArcePalette dark;
  final ArcePalette? light;

  /// The palette for a light or dark background; a dark-only theme gives its dark one either way.
  ArcePalette palette({required bool light}) =>
      light ? (this.light ?? dark) : dark;

  /// The id of the default theme ([ArcePalette.dark] and [ArcePalette.light]).
  static const defaultId = 'ainum';

  /// Every theme, the default first (`spec/tokens.json`: `dark` and `light`, then `themes`).
  static const all = <ArceTheme>[
    ArceTheme(
      id: defaultId,
      label: 'AInum',
      dark: ArcePalette.dark,
      light: ArcePalette.light,
    ),
    ArceTheme(
      id: 'tokyonight',
      label: 'Tokyo Night',
      dark: ArcePalette(
        bg: ArceRgb(0x1A, 0x1B, 0x26),
        surface: ArceRgb(0x16, 0x16, 0x1E),
        surface2: ArceRgb(0x22, 0x24, 0x34),
        surface3: ArceRgb(0x29, 0x2E, 0x42),
        ink: ArceRgb(0xC0, 0xCA, 0xF5),
        muted: ArceRgb(0xA9, 0xB1, 0xD6),
        faint: ArceRgb(0x7B, 0x82, 0xA8),
        line: ArceRgb(0x35, 0x3B, 0x55),
        accent: ArceRgb(0x7A, 0xA2, 0xF7),
        accent2: ArceRgb(0xBB, 0x9A, 0xF7),
        accentSoft: ArceRgb(0x28, 0x2F, 0x45),
        green: ArceRgb(0x9E, 0xCE, 0x6A),
        greenSoft: ArceRgb(0x2E, 0x36, 0x30),
        amber: ArceRgb(0xE0, 0xAF, 0x68),
        amberSoft: ArceRgb(0x38, 0x31, 0x30),
        red: ArceRgb(0xF7, 0x76, 0x8E),
        userBubble: ArceRgb(0x29, 0x2E, 0x42),
      ),
      light: ArcePalette(
        bg: ArceRgb(0xE1, 0xE2, 0xE7),
        surface: ArceRgb(0xEE, 0xEF, 0xF2),
        surface2: ArceRgb(0xD0, 0xD5, 0xE3),
        surface3: ArceRgb(0xC4, 0xC8, 0xDA),
        ink: ArceRgb(0x37, 0x60, 0xBF),
        muted: ArceRgb(0x53, 0x62, 0x97),
        faint: ArceRgb(0x5C, 0x63, 0x88),
        line: ArceRgb(0xC1, 0xC9, 0xDF),
        accent: ArceRgb(0x2E, 0x7D, 0xE9),
        accent2: ArceRgb(0x98, 0x54, 0xF1),
        accentSoft: ArceRgb(0xCC, 0xD6, 0xE7),
        green: ArceRgb(0x58, 0x75, 0x39),
        greenSoft: ArceRgb(0xD1, 0xD5, 0xD2),
        amber: ArceRgb(0x8C, 0x6C, 0x3E),
        amberSoft: ArceRgb(0xD7, 0xD4, 0xD3),
        red: ArceRgb(0xF5, 0x2A, 0x65),
        userBubble: ArceRgb(0xC4, 0xC8, 0xDA),
      ),
    ),
    ArceTheme(
      id: 'catppuccin',
      label: 'Catppuccin',
      dark: ArcePalette(
        bg: ArceRgb(0x1E, 0x1E, 0x2E),
        surface: ArceRgb(0x18, 0x18, 0x25),
        surface2: ArceRgb(0x31, 0x32, 0x44),
        surface3: ArceRgb(0x45, 0x47, 0x5A),
        ink: ArceRgb(0xCD, 0xD6, 0xF4),
        muted: ArceRgb(0xBA, 0xC2, 0xDE),
        faint: ArceRgb(0x93, 0x99, 0xB2),
        line: ArceRgb(0x31, 0x32, 0x44),
        accent: ArceRgb(0x89, 0xB4, 0xFA),
        accent2: ArceRgb(0xB4, 0xBE, 0xFE),
        accentSoft: ArceRgb(0x2E, 0x34, 0x4D),
        green: ArceRgb(0xA6, 0xE3, 0xA1),
        greenSoft: ArceRgb(0x32, 0x3C, 0x3F),
        amber: ArceRgb(0xF9, 0xE2, 0xAF),
        amberSoft: ArceRgb(0x3F, 0x3B, 0x41),
        red: ArceRgb(0xF3, 0x8B, 0xA8),
        userBubble: ArceRgb(0x31, 0x32, 0x44),
      ),
      light: ArcePalette(
        bg: ArceRgb(0xEF, 0xF1, 0xF5),
        surface: ArceRgb(0xF9, 0xF9, 0xFB),
        surface2: ArceRgb(0xE6, 0xE9, 0xEF),
        surface3: ArceRgb(0xDC, 0xE0, 0xE8),
        ink: ArceRgb(0x4C, 0x4F, 0x69),
        muted: ArceRgb(0x5C, 0x5F, 0x77),
        faint: ArceRgb(0x6A, 0x6D, 0x82),
        line: ArceRgb(0xCC, 0xD0, 0xDA),
        accent: ArceRgb(0x1E, 0x66, 0xF5),
        accent2: ArceRgb(0x72, 0x87, 0xFD),
        accentSoft: ArceRgb(0xD6, 0xE0, 0xF5),
        green: ArceRgb(0x3F, 0x9D, 0x2A),
        greenSoft: ArceRgb(0xDA, 0xE7, 0xDD),
        amber: ArceRgb(0xC0, 0x7A, 0x19),
        amberSoft: ArceRgb(0xE9, 0xE3, 0xDB),
        red: ArceRgb(0xD2, 0x0F, 0x39),
        userBubble: ArceRgb(0xDC, 0xE0, 0xE8),
      ),
    ),
    ArceTheme(
      id: 'nord',
      label: 'Nord',
      dark: ArcePalette(
        bg: ArceRgb(0x2E, 0x34, 0x40),
        surface: ArceRgb(0x3B, 0x42, 0x52),
        surface2: ArceRgb(0x43, 0x4C, 0x5E),
        surface3: ArceRgb(0x4C, 0x56, 0x6A),
        ink: ArceRgb(0xEC, 0xEF, 0xF4),
        muted: ArceRgb(0xD8, 0xDE, 0xE9),
        faint: ArceRgb(0xAE, 0xB5, 0xC3),
        line: ArceRgb(0x43, 0x4C, 0x5E),
        accent: ArceRgb(0x88, 0xC0, 0xD0),
        accent2: ArceRgb(0x81, 0xA1, 0xC1),
        accentSoft: ArceRgb(0x3C, 0x49, 0x56),
        green: ArceRgb(0xA3, 0xBE, 0x8C),
        greenSoft: ArceRgb(0x40, 0x49, 0x4B),
        amber: ArceRgb(0xEB, 0xCB, 0x8B),
        amberSoft: ArceRgb(0x4A, 0x4B, 0x4B),
        red: ArceRgb(0xC8, 0x77, 0x7F),
        userBubble: ArceRgb(0x43, 0x4C, 0x5E),
      ),
      light: ArcePalette(
        bg: ArceRgb(0xEC, 0xEF, 0xF4),
        surface: ArceRgb(0xF7, 0xF9, 0xFB),
        surface2: ArceRgb(0xE5, 0xE9, 0xF0),
        surface3: ArceRgb(0xD8, 0xDE, 0xE9),
        ink: ArceRgb(0x2E, 0x34, 0x40),
        muted: ArceRgb(0x3B, 0x42, 0x52),
        faint: ArceRgb(0x4C, 0x56, 0x6A),
        line: ArceRgb(0xD8, 0xDE, 0xE9),
        accent: ArceRgb(0x5E, 0x81, 0xAC),
        accent2: ArceRgb(0xB4, 0x8E, 0xAD),
        accentSoft: ArceRgb(0xDB, 0xE2, 0xEB),
        green: ArceRgb(0x7C, 0x90, 0x6A),
        greenSoft: ArceRgb(0xDF, 0xE4, 0xE3),
        amber: ArceRgb(0xB7, 0x77, 0x63),
        amberSoft: ArceRgb(0xE6, 0xE1, 0xE3),
        red: ArceRgb(0xBF, 0x61, 0x6A),
        userBubble: ArceRgb(0xD8, 0xDE, 0xE9),
      ),
    ),
    ArceTheme(
      id: 'gruvbox',
      label: 'Gruvbox',
      dark: ArcePalette(
        bg: ArceRgb(0x28, 0x28, 0x28),
        surface: ArceRgb(0x1D, 0x20, 0x21),
        surface2: ArceRgb(0x3C, 0x38, 0x36),
        surface3: ArceRgb(0x50, 0x49, 0x45),
        ink: ArceRgb(0xEB, 0xDB, 0xB2),
        muted: ArceRgb(0xD5, 0xC4, 0xA1),
        faint: ArceRgb(0x9B, 0x8D, 0x7F),
        line: ArceRgb(0x3C, 0x38, 0x36),
        accent: ArceRgb(0x83, 0xA5, 0x98),
        accent2: ArceRgb(0xD3, 0x86, 0x9B),
        accentSoft: ArceRgb(0x36, 0x3B, 0x39),
        green: ArceRgb(0xB8, 0xBB, 0x26),
        greenSoft: ArceRgb(0x3E, 0x3E, 0x28),
        amber: ArceRgb(0xFA, 0xBD, 0x2F),
        amberSoft: ArceRgb(0x48, 0x3E, 0x29),
        red: ArceRgb(0xFB, 0x49, 0x34),
        userBubble: ArceRgb(0x3C, 0x38, 0x36),
      ),
      light: ArcePalette(
        bg: ArceRgb(0xFB, 0xF1, 0xC7),
        surface: ArceRgb(0xF9, 0xF5, 0xD7),
        surface2: ArceRgb(0xEB, 0xDB, 0xB2),
        surface3: ArceRgb(0xD5, 0xC4, 0xA1),
        ink: ArceRgb(0x3C, 0x38, 0x36),
        muted: ArceRgb(0x50, 0x49, 0x45),
        faint: ArceRgb(0x77, 0x6B, 0x60),
        line: ArceRgb(0xD5, 0xC4, 0xA1),
        accent: ArceRgb(0x07, 0x66, 0x78),
        accent2: ArceRgb(0x8F, 0x3F, 0x71),
        accentSoft: ArceRgb(0xDE, 0xE0, 0xBE),
        green: ArceRgb(0x79, 0x74, 0x0E),
        greenSoft: ArceRgb(0xEB, 0xE2, 0xB1),
        amber: ArceRgb(0xB5, 0x76, 0x14),
        amberSoft: ArceRgb(0xF3, 0xE2, 0xB2),
        red: ArceRgb(0x9D, 0x00, 0x06),
        userBubble: ArceRgb(0xEB, 0xDB, 0xB2),
      ),
    ),
    ArceTheme(
      id: 'dracula',
      label: 'Dracula',
      dark: ArcePalette(
        bg: ArceRgb(0x28, 0x2A, 0x36),
        surface: ArceRgb(0x20, 0x22, 0x2B),
        surface2: ArceRgb(0x36, 0x38, 0x48),
        surface3: ArceRgb(0x44, 0x47, 0x5A),
        ink: ArceRgb(0xF8, 0xF8, 0xF2),
        muted: ArceRgb(0xBC, 0xC2, 0xD3),
        faint: ArceRgb(0x85, 0x91, 0xB8),
        line: ArceRgb(0x44, 0x47, 0x5A),
        accent: ArceRgb(0xBD, 0x93, 0xF9),
        accent2: ArceRgb(0xFF, 0x79, 0xC6),
        accentSoft: ArceRgb(0x3E, 0x3A, 0x53),
        green: ArceRgb(0x50, 0xFA, 0x7B),
        greenSoft: ArceRgb(0x2E, 0x49, 0x40),
        amber: ArceRgb(0xFF, 0xB8, 0x6C),
        amberSoft: ArceRgb(0x48, 0x3F, 0x3E),
        red: ArceRgb(0xFF, 0x55, 0x55),
        userBubble: ArceRgb(0x44, 0x47, 0x5A),
      ),
    ),
    ArceTheme(
      id: 'solarized',
      label: 'Solarized',
      dark: ArcePalette(
        bg: ArceRgb(0x00, 0x2B, 0x36),
        surface: ArceRgb(0x07, 0x36, 0x42),
        surface2: ArceRgb(0x1B, 0x44, 0x4F),
        surface3: ArceRgb(0x2B, 0x4F, 0x59),
        ink: ArceRgb(0x93, 0xA1, 0xA1),
        muted: ArceRgb(0x8D, 0x9D, 0x9E),
        faint: ArceRgb(0x8A, 0x9B, 0xA1),
        line: ArceRgb(0x1F, 0x47, 0x51),
        accent: ArceRgb(0x26, 0x8B, 0xD2),
        accent2: ArceRgb(0x6C, 0x71, 0xC4),
        accentSoft: ArceRgb(0x06, 0x39, 0x4D),
        green: ArceRgb(0x85, 0x99, 0x00),
        greenSoft: ArceRgb(0x14, 0x3C, 0x2E),
        amber: ArceRgb(0xB5, 0x89, 0x00),
        amberSoft: ArceRgb(0x1B, 0x39, 0x2E),
        red: ArceRgb(0xDE, 0x3E, 0x3B),
        userBubble: ArceRgb(0x07, 0x36, 0x42),
      ),
      light: ArcePalette(
        bg: ArceRgb(0xFD, 0xF6, 0xE3),
        surface: ArceRgb(0xFE, 0xFA, 0xF1),
        surface2: ArceRgb(0xEE, 0xE8, 0xD5),
        surface3: ArceRgb(0xD7, 0xD6, 0xC8),
        ink: ArceRgb(0x58, 0x6E, 0x75),
        muted: ArceRgb(0x5F, 0x74, 0x7B),
        faint: ArceRgb(0x66, 0x73, 0x75),
        line: ArceRgb(0xEE, 0xE8, 0xD5),
        accent: ArceRgb(0x26, 0x8B, 0xD2),
        accent2: ArceRgb(0x6C, 0x71, 0xC4),
        accentSoft: ArceRgb(0xE3, 0xE9, 0xE1),
        green: ArceRgb(0x82, 0x96, 0x00),
        greenSoft: ArceRgb(0xEE, 0xEA, 0xC8),
        amber: ArceRgb(0xB1, 0x86, 0x00),
        amberSoft: ArceRgb(0xF4, 0xE9, 0xC8),
        red: ArceRgb(0xDC, 0x32, 0x2F),
        userBubble: ArceRgb(0xEE, 0xE8, 0xD5),
      ),
    ),
  ];

  /// The theme [id]; the default one for an id no theme has.
  static ArceTheme byId(String id) =>
      all.firstWhere((t) => t.id == id.trim(), orElse: () => all.first);
}
