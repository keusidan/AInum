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
    bg: ArceRgb(0x10, 0x11, 0x16),
    surface: ArceRgb(0x19, 0x1B, 0x22),
    surface2: ArceRgb(0x20, 0x23, 0x2C),
    surface3: ArceRgb(0x2B, 0x2F, 0x3A),
    ink: ArceRgb(0xF0, 0xF1, 0xF5),
    muted: ArceRgb(0xA2, 0xA7, 0xB3),
    faint: ArceRgb(0x80, 0x8B, 0xA6),
    line: ArceRgb(0x30, 0x33, 0x3E),
    accent: ArceRgb(0x8C, 0x93, 0xFF),
    accent2: ArceRgb(0xA4, 0xA9, 0xFF),
    accentSoft: ArceRgb(0x29, 0x2B, 0x49),
    green: ArceRgb(0x67, 0xC8, 0xA0),
    greenSoft: ArceRgb(0x20, 0x3A, 0x33),
    amber: ArceRgb(0xE2, 0xAD, 0x62),
    amberSoft: ArceRgb(0x3C, 0x30, 0x21),
    red: ArceRgb(0xE0, 0x7A, 0x80),
    userBubble: ArceRgb(0x29, 0x2B, 0x49),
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
