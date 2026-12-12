import 'package:flutter/material.dart';

/// Design tokens of the ARCE.AI interface (light and dark), one set per theme.
@immutable
class ArceColors extends ThemeExtension<ArceColors> {
  const ArceColors({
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
    required this.redSoft,
    required this.nav,
    required this.navText,
    required this.navMuted,
    required this.userBubble,
    required this.assistantBubble,
    required this.onAccent,
    required this.userBubbleEnd,
  });

  final Color bg;
  final Color surface;
  final Color surface2;
  final Color surface3;
  final Color ink;
  final Color muted;
  final Color faint;
  final Color line;
  final Color accent;
  final Color accent2;
  final Color accentSoft;
  final Color green;
  final Color greenSoft;
  final Color amber;
  final Color amberSoft;
  final Color red;
  final Color redSoft;
  final Color nav;
  final Color navText;
  final Color navMuted;
  final Color userBubble;
  final Color assistantBubble;

  /// The text and icons drawn on an [accent] fill (white on the light theme's blue, black on the dark
  /// theme's light periwinkle: both pass 4.5:1).
  final Color onAccent;

  /// The far end of the user bubble's gradient (equal to [userBubble] where there is no gradient).
  final Color userBubbleEnd;

  /// Corner radius of buttons, fields, chips and cards: the controls are nearly square.
  static const double radius = 2;

  /// Corner radius of the larger surfaces (cards, tiles, banners, rows of a list).
  static const double cardRadius = 4;

  /// The user's message in the black theme is a pill; the composer is a rounder box.
  static const double bubbleRadius = 50;
  static const double composerRadius = 26;

  static const light = ArceColors(
    bg: Color(0xFFF6F7FA),
    surface: Color(0xFFFFFFFF),
    surface2: Color(0xFFF1F3F7),
    surface3: Color(0xFFE9ECF2),
    ink: Color(0xFF1C202B),
    muted: Color(0xFF556068),
    faint: Color(0xFF667280),
    line: Color(0xFFE4E7ED),
    accent: Color(0xFF5D67E8),
    accent2: Color(0xFF7A82F3),
    accentSoft: Color(0xFFEEF0FF),
    green: Color(0xFF2E9D76),
    greenSoft: Color(0xFFE7F6F0),
    amber: Color(0xFFBD7A1D),
    amberSoft: Color(0xFFFFF4E4),
    red: Color(0xFFC04B52),
    redSoft: Color(0xFFFCECED),
    nav: Color(0xFF171920),
    navText: Color(0xFFF5F6FB),
    navMuted: Color(0xFF9298A7),
    userBubble: Color(0xFFE9EBFF),
    assistantBubble: Color(0xFFFFFFFF),
    onAccent: Color(0xFFFFFFFF),
    userBubbleEnd: Color(0xFFE9EBFF),
  );

  /// The black-based theme: the same values as `ArcePalette.dark` (`spec/tokens.json`), plus the four
  /// tokens only the GUI has (the navigation and the assistant bubble follow the black look).
  static const dark = ArceColors(
    bg: Color(0xFF000000),
    surface: Color(0xFF0D0D0D),
    surface2: Color(0xFF141414),
    surface3: Color(0xFF1F1F1F),
    ink: Color(0xFFF2F2F2),
    muted: Color(0xFFA3A3A3),
    faint: Color(0xFF8A8A8A),
    line: Color(0xFF262626),
    accent: Color(0xFF93A5E8),
    accent2: Color(0xFFB3C0F2),
    accentSoft: Color(0xFF171B30),
    green: Color(0xFF2EE6A8),
    greenSoft: Color(0xFF0F2A22),
    amber: Color(0xFFE2AD62),
    amberSoft: Color(0xFF2A2112),
    red: Color(0xFFFF6B81),
    redSoft: Color(0xFF2A1216),
    nav: Color(0xFF000000),
    navText: Color(0xFFF2F2F2),
    navMuted: Color(0xFF8A8A8A),
    userBubble: Color(0xFF333333),
    assistantBubble: Color(0xFF000000),
    onAccent: Color(0xFF000000),
    userBubbleEnd: Color(0xFF1C1C1C),
  );

  @override
  ArceColors copyWith() => this;

  @override
  ArceColors lerp(ThemeExtension<ArceColors>? other, double t) {
    if (other is! ArceColors) return this;
    Color l(Color a, Color b) => Color.lerp(a, b, t)!;
    return ArceColors(
      bg: l(bg, other.bg),
      surface: l(surface, other.surface),
      surface2: l(surface2, other.surface2),
      surface3: l(surface3, other.surface3),
      ink: l(ink, other.ink),
      muted: l(muted, other.muted),
      faint: l(faint, other.faint),
      line: l(line, other.line),
      accent: l(accent, other.accent),
      accent2: l(accent2, other.accent2),
      accentSoft: l(accentSoft, other.accentSoft),
      green: l(green, other.green),
      greenSoft: l(greenSoft, other.greenSoft),
      amber: l(amber, other.amber),
      amberSoft: l(amberSoft, other.amberSoft),
      red: l(red, other.red),
      redSoft: l(redSoft, other.redSoft),
      nav: l(nav, other.nav),
      navText: l(navText, other.navText),
      navMuted: l(navMuted, other.navMuted),
      userBubble: l(userBubble, other.userBubble),
      assistantBubble: l(assistantBubble, other.assistantBubble),
      onAccent: l(onAccent, other.onAccent),
      userBubbleEnd: l(userBubbleEnd, other.userBubbleEnd),
    );
  }
}

extension ArceContext on BuildContext {
  ArceColors get c => Theme.of(this).extension<ArceColors>()!;

  /// A control's height on a phone-width screen: at least a 48 dp touch target (the visible size is [base] elsewhere).
  double touch(double base) => MediaQuery.sizeOf(this).width < 600 && base < 48 ? 48 : base;

  /// Whether the black theme is on.
  bool get isDark => Theme.of(this).brightness == Brightness.dark;
}

/// Noto Sans JP is bundled (see pubspec.yaml); these system fonts only cover what it lacks.
const _fontFamily = 'NotoSansJP';

const _fontFallback = [
  'Noto Sans JP',
  'Noto Sans CJK JP',
  'Hiragino Kaku Gothic ProN',
  'Yu Gothic UI',
  'Meiryo',
];

ThemeData buildTheme(Brightness brightness) {
  final dark = brightness == Brightness.dark;
  final c = dark ? ArceColors.dark : ArceColors.light;
  final scheme = ColorScheme(
    brightness: brightness,
    primary: c.accent,
    onPrimary: c.onAccent,
    secondary: c.accent2,
    onSecondary: c.onAccent,
    error: c.red,
    onError: dark ? Colors.black : Colors.white,
    surface: c.surface,
    onSurface: c.ink,
    surfaceContainerHighest: c.surface3,
    outline: c.line,
  );
  const square = BorderRadius.all(Radius.circular(ArceColors.radius));
  OutlineInputBorder border(Color color) => OutlineInputBorder(borderRadius: square, borderSide: BorderSide(color: color));
  return ThemeData(
    useMaterial3: true,
    brightness: brightness,
    colorScheme: scheme,
    scaffoldBackgroundColor: c.bg,
    canvasColor: c.bg,
    dividerColor: c.line,
    fontFamily: _fontFamily,
    fontFamilyFallback: _fontFallback,
    splashFactory: InkRipple.splashFactory,
    textSelectionTheme: TextSelectionThemeData(cursorColor: c.accent, selectionColor: c.accent.withValues(alpha: .25)),
    scrollbarTheme: const ScrollbarThemeData(thickness: WidgetStatePropertyAll(4)),
    inputDecorationTheme: InputDecorationTheme(
      border: border(c.line),
      enabledBorder: border(c.line),
      focusedBorder: border(c.accent),
      errorBorder: border(c.red),
    ),
    // a sheet from below: the page behind goes dark (72 % black on the dark theme), the sheet has a 1 dp line
    bottomSheetTheme: BottomSheetThemeData(
      backgroundColor: c.surface,
      modalBackgroundColor: c.surface,
      modalBarrierColor: dark ? const Color(0xB8000000) : null,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: const BorderRadius.vertical(top: Radius.circular(14)),
        side: BorderSide(color: c.line),
      ),
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: c.surface,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(4), side: BorderSide(color: c.line)),
    ),
    popupMenuTheme: PopupMenuThemeData(
      color: c.surface,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(4), side: BorderSide(color: c.line)),
    ),
    chipTheme: ChipThemeData(
      shape: RoundedRectangleBorder(borderRadius: square, side: BorderSide(color: c.line)),
      backgroundColor: c.surface2,
      selectedColor: c.accentSoft,
      side: BorderSide(color: c.line),
    ),
    switchTheme: SwitchThemeData(
      thumbColor: WidgetStateProperty.resolveWith((states) => states.contains(WidgetState.selected) ? (dark ? Colors.black : Colors.white) : c.muted),
      trackColor: WidgetStateProperty.resolveWith((states) => states.contains(WidgetState.selected) ? (dark ? c.green : c.accent) : c.surface3),
      trackOutlineColor: WidgetStatePropertyAll(c.line),
    ),
    textButtonTheme: TextButtonThemeData(style: TextButton.styleFrom(shape: const RoundedRectangleBorder(borderRadius: square))),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(shape: const RoundedRectangleBorder(borderRadius: square), backgroundColor: c.accent, foregroundColor: c.onAccent),
    ),
    tooltipTheme: TooltipThemeData(
      decoration: BoxDecoration(color: c.surface3, borderRadius: square, border: Border.all(color: c.line)),
      textStyle: TextStyle(color: c.ink, fontSize: 11),
    ),
    extensions: [c],
  );
}

TextStyle ts(
  BuildContext context,
  double size, {
  FontWeight weight = FontWeight.w400,
  Color? color,
  double? height,
  double? letterSpacing,
  String? family,
}) {
  // A style made here is often put where nothing merges it with the theme's text (a drawer or a sidebar outside a
  // Material, a dropdown's selected item): without the family set it fell back to the platform's default font
  // instead of the bundled Noto Sans JP, so the same screen was drawn in two faces.
  final base = Theme.of(context).textTheme.bodyMedium;
  return TextStyle(
    fontSize: size,
    fontWeight: weight,
    color: color ?? context.c.ink,
    height: height,
    letterSpacing: letterSpacing,
    fontFamily: family ?? base?.fontFamily,
    fontFamilyFallback: family == null ? base?.fontFamilyFallback : null,
  );
}

/// Convenience theme accessors used by tests and simple callers.
class ArceTheme {
  static ThemeData get light => buildTheme(Brightness.light);
  static ThemeData get dark => buildTheme(Brightness.dark);
}
