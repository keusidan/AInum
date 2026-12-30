import 'package:arce_ai_base/tokens.dart' as tokens;
import 'package:flutter/material.dart';

/// Design tokens of the AInum interface (light and dark), one set per theme.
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
    required this.sheet,
    required this.control,
    required this.controlBorder,
    required this.field,
    required this.selected,
    required this.scrim,
    required this.toggleOn,
    required this.composerTop,
    required this.composerBottom,
    required this.composerBorder,
    required this.focus,
    required this.divider,
    required this.switchOnStart,
    required this.switchOnEnd,
    required this.switchKnob,
    required this.source,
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

  /// The history drawer, the settings sheet and the header's backing: the surface that comes in front of the page.
  final Color sheet;

  /// A bordered text button of the header and the sheets, and its 1 px border.
  final Color control;
  final Color controlBorder;

  /// The search field of the history drawer.
  final Color field;

  /// The row of the history list that is open now.
  final Color selected;

  /// The dim layer behind the drawer and the sheet.
  final Color scrim;

  /// The text of a tool that is on (検索, 分担, the model's name ...): green, dark enough to read on the surface.
  final Color toggleOn;

  /// The composer's pill: its gradient from the top to the bottom, its border, and the border while it has the focus.
  final Color composerTop;
  final Color composerBottom;
  final Color composerBorder;
  final Color focus;

  /// The thin line between the header and the page, and between the rows of the drawer and the sheet.
  final Color divider;

  /// A switch that is on: its track's gradient from the left to the right, and its knob.
  final Color switchOnStart;
  final Color switchOnEnd;
  final Color switchKnob;

  /// Where a tool's result came from (the site's name before what it did).
  final Color source;

  /// Corner radius of buttons, fields and chips.
  static const double radius = 10;

  /// Corner radius of the larger surfaces (cards, tiles, banners, rows of a list).
  static const double cardRadius = 10;

  /// The user's message is a full pill; the composer is a rounder box.
  static const double bubbleRadius = 50;
  static const double composerRadius = 26;

  static const light = ArceColors(
    bg: Color(0xFFF6F7FA),
    surface: Color(0xFFFFFFFF),
    surface2: Color(0xFFF1F3F7),
    surface3: Color(0xFFE9ECF2),
    ink: Color(0xFF1C202B),
    muted: Color(0xFF556068),
    faint: Color(0xFF636F7D),
    line: Color(0xFFE4E7ED),
    accent: Color(0xFF525DE6),
    accent2: Color(0xFF7A82F3),
    accentSoft: Color(0xFFEEF0FF),
    green: Color(0xFF247B5D),
    greenSoft: Color(0xFFE7F6F0),
    amber: Color(0xFF986217),
    amberSoft: Color(0xFFFFF4E4),
    red: Color(0xFFBD434B),
    redSoft: Color(0xFFFCECED),
    nav: Color(0xFF171920),
    navText: Color(0xFFF5F6FB),
    navMuted: Color(0xFF9298A7),
    userBubble: Color(0xFFE9EBFF),
    assistantBubble: Color(0xFFFFFFFF),
    onAccent: Color(0xFFFFFFFF),
    userBubbleEnd: Color(0xFFE9EBFF),
    sheet: Color(0xFFFFFFFF),
    control: Color(0xFFF1F3F7),
    controlBorder: Color(0xFFCDD2DC),
    field: Color(0xFFF1F3F7),
    selected: Color(0xFFEEF0FF),
    scrim: Color(0x73000000),
    toggleOn: Color(0xFF17795A),
    composerTop: Color(0xFFFFFFFF),
    composerBottom: Color(0xFFF8F9FC),
    composerBorder: Color(0xFFCDD2DC),
    focus: Color(0xFF525DE6),
    divider: Color(0xFFE4E7ED),
    switchOnStart: Color(0xFF17795A),
    switchOnEnd: Color(0xFF1D7A6E),
    switchKnob: Color(0xFFFFFFFF),
    source: Color(0xFF1F6A9A),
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
    sheet: Color(0xFF0A0A0A),
    control: Color(0xFF141414),
    controlBorder: Color(0xFF333333),
    field: Color(0xFF050505),
    selected: Color(0xFF1A1A1A),
    scrim: Color(0xB8000000),
    toggleOn: Color(0xFF2EE6A8),
    composerTop: Color(0xFF1B1B1B),
    composerBottom: Color(0xFF141414),
    composerBorder: Color(0xFF3D3D3D),
    focus: Color(0xFF5B6EE1),
    divider: Color(0xFF1F1F1F),
    switchOnStart: Color(0xFF0F5132),
    switchOnEnd: Color(0xFF1D7A6E),
    switchKnob: Color(0xFFEAFFF6),
    source: Color(0xFF9FD8FF),
  );

  /// The colours of another theme ([tokens.ArceTheme]): the 17 shared tokens as the theme has them, and the GUI's own
  /// ones made from them the way [dark] and [light] make theirs (the navigation and the bubbles follow the page,
  /// soft colours are a little of the colour on the background, the switch is the theme's green).
  factory ArceColors.fromPalette(tokens.ArcePalette p, {required bool dark}) {
    Color c(tokens.ArceRgb v) => Color(v.argb);
    Color mix(Color a, Color b, double t) => Color.lerp(a, b, t)!;
    final bg = c(p.bg), surface = c(p.surface), ink = c(p.ink), accent = c(p.accent), green = c(p.green), red = c(p.red);
    final line = c(p.line), surface2 = c(p.surface2), surface3 = c(p.surface3), faint = c(p.faint);
    // what is written on the accent: the page's background or its text, whichever reads better
    double lum(Color x) => x.computeLuminance();
    double contrast(Color a, Color b) {
      final (hi, lo) = lum(a) > lum(b) ? (lum(a), lum(b)) : (lum(b), lum(a));
      return (hi + .05) / (lo + .05);
    }
    final onAccent = contrast(accent, bg) >= contrast(accent, ink) ? bg : ink;
    return ArceColors(
      bg: bg,
      surface: surface,
      surface2: surface2,
      surface3: surface3,
      ink: ink,
      muted: c(p.muted),
      faint: faint,
      line: line,
      accent: accent,
      accent2: c(p.accent2),
      accentSoft: c(p.accentSoft),
      green: green,
      greenSoft: c(p.greenSoft),
      amber: c(p.amber),
      amberSoft: c(p.amberSoft),
      red: red,
      redSoft: mix(bg, red, dark ? .15 : .12),
      // on a light page, the dark filled things (the send button, the primary button, notices) use the text colour
      nav: dark ? bg : ink,
      navText: dark ? ink : bg,
      navMuted: dark ? faint : mix(ink, bg, .45),
      userBubble: c(p.userBubble),
      assistantBubble: dark ? bg : surface,
      onAccent: onAccent,
      userBubbleEnd: mix(c(p.userBubble), bg, .35),
      sheet: dark ? mix(bg, surface, .5) : surface,
      control: surface2,
      controlBorder: mix(line, ink, .18),
      field: dark ? mix(bg, surface, .4) : surface2,
      selected: mix(surface2, surface3, .5),
      scrim: Color(dark ? 0xB8000000 : 0x73000000),
      toggleOn: green,
      composerTop: mix(surface2, surface3, .6),
      composerBottom: surface2,
      composerBorder: mix(line, ink, .15),
      focus: accent,
      divider: dark ? surface3 : line,
      switchOnStart: mix(bg, green, .45),
      switchOnEnd: mix(bg, green, .65),
      switchKnob: dark ? mix(ink, green, .1) : const Color(0xFFFFFFFF),
      source: c(p.accent2),
    );
  }

  /// The colours of theme [id] for a light or dark page. A theme with no light side is always dark (the caller
  /// builds a dark theme for it: [themeIsDark]).
  static ArceColors of(String id, {required bool dark}) {
    final theme = tokens.ArceTheme.byId(id);
    if (theme.id == tokens.ArceTheme.defaultId) return dark ? ArceColors.dark : ArceColors.light;
    final isDark = dark || theme.light == null;
    return ArceColors.fromPalette(theme.palette(light: !isDark), dark: isDark);
  }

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
      sheet: l(sheet, other.sheet),
      control: l(control, other.control),
      controlBorder: l(controlBorder, other.controlBorder),
      field: l(field, other.field),
      selected: l(selected, other.selected),
      scrim: l(scrim, other.scrim),
      toggleOn: l(toggleOn, other.toggleOn),
      composerTop: l(composerTop, other.composerTop),
      composerBottom: l(composerBottom, other.composerBottom),
      composerBorder: l(composerBorder, other.composerBorder),
      focus: l(focus, other.focus),
      divider: l(divider, other.divider),
      switchOnStart: l(switchOnStart, other.switchOnStart),
      switchOnEnd: l(switchOnEnd, other.switchOnEnd),
      switchKnob: l(switchKnob, other.switchKnob),
      source: l(source, other.source),
    );
  }
}

extension ArceContext on BuildContext {
  ArceColors get c => Theme.of(this).extension<ArceColors>()!;

  /// A control's height on a phone-width screen: at least a 48 dp touch target (the visible size is [base] elsewhere).
  /// `touch(0)` is the least size of something tapped: [touchTarget] on a phone, nothing more elsewhere.
  double touch(double base) => MediaQuery.sizeOf(this).width < phoneBreakpoint && base < touchTarget ? touchTarget : base;

  /// Whether the black theme is on.
  bool get isDark => Theme.of(this).brightness == Brightness.dark;

  /// Whether the screen is as narrow as a phone: the header shows 履歴 and 設定 only, 設定 is a sheet from below,
  /// and every control is at least [touchTarget] tall and wide.
  bool get isPhone => MediaQuery.sizeOf(this).width < phoneBreakpoint;

  /// How much larger than normal the text is drawn (the system's size times the app's own setting).
  double get textScale => MediaQuery.textScalerOf(this).scale(100) / 100;
}

/// Width below which the phone layout is used.
const phoneBreakpoint = 600.0;

/// The least size of anything tapped on a phone-width screen, in both directions (Android's 48 dp; Apple asks
/// 44 pt). Wide screens keep their denser controls. `test/ui/a11y_guidelines_test.dart` checks every screen.
const touchTarget = 48.0;

/// Width from which the conversation is one centred column with a line at each side; below it, it is full width.
const columnBreakpoint = 900.0;

/// The widest the conversation column gets.
const columnMaxWidth = 820.0;

/// Width from which the history stays open as a sidebar at the left instead of a drawer behind the menu button.
const sidebarBreakpoint = 1200.0;

/// The width of that sidebar; the column keeps its width in the rest.
const sidebarWidth = 300.0;

/// Noto Sans JP is bundled (see pubspec.yaml); these system fonts only cover what it lacks.
const _fontFamily = 'NotoSansJP';

const _fontFallback = [
  'Noto Sans JP',
  'Noto Sans CJK JP',
  'Hiragino Kaku Gothic ProN',
  'Yu Gothic UI',
  'Meiryo',
];

/// Whether theme [id] asked for [brightness] draws a dark page: a theme with no light side always does.
bool themeIsDark(String id, Brightness brightness) => brightness == Brightness.dark || tokens.ArceTheme.byId(id).light == null;

/// The look of the app for [brightness], in the colour theme [theme] (a [tokens.ArceTheme] id; AInum by default).
ThemeData buildTheme(Brightness brightness, {String theme = tokens.ArceTheme.defaultId}) {
  final dark = themeIsDark(theme, brightness);
  brightness = dark ? Brightness.dark : Brightness.light;
  final c = ArceColors.of(theme, dark: dark);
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
      focusedBorder: border(c.focus),
      errorBorder: border(c.red),
    ),
    // a sheet from below: the page behind goes dark (72 % black on the dark theme), the sheet has a 1 dp line
    bottomSheetTheme: BottomSheetThemeData(
      backgroundColor: c.sheet,
      modalBackgroundColor: c.sheet,
      modalBarrierColor: c.scrim,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: const BorderRadius.vertical(top: Radius.circular(ArceColors.cardRadius)),
        side: BorderSide(color: dark ? c.controlBorder : c.line),
      ),
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: c.surface,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(ArceColors.cardRadius), side: BorderSide(color: c.line)),
    ),
    popupMenuTheme: PopupMenuThemeData(
      color: c.surface,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(ArceColors.cardRadius), side: BorderSide(color: c.line)),
    ),
    chipTheme: ChipThemeData(
      shape: RoundedRectangleBorder(borderRadius: square, side: BorderSide(color: c.line)),
      backgroundColor: c.surface2,
      selectedColor: c.selected,
      side: BorderSide(color: c.line),
    ),
    switchTheme: SwitchThemeData(
      thumbColor: WidgetStateProperty.resolveWith((states) => states.contains(WidgetState.selected) ? c.switchKnob : c.muted),
      trackColor: WidgetStateProperty.resolveWith((states) => states.contains(WidgetState.selected) ? c.switchOnEnd : c.control),
      trackOutlineColor: WidgetStateProperty.resolveWith((states) => states.contains(WidgetState.selected) ? c.switchOnEnd : c.controlBorder),
    ),
    drawerTheme: DrawerThemeData(
      backgroundColor: c.sheet,
      surfaceTintColor: Colors.transparent,
      scrimColor: c.scrim,
      shape: const RoundedRectangleBorder(),
      shadowColor: Colors.black,
      elevation: 0,
    ),
    textButtonTheme: TextButtonThemeData(style: TextButton.styleFrom(shape: const RoundedRectangleBorder(borderRadius: square))),
    filledButtonTheme: FilledButtonThemeData(
      // the main button: the light fill with black text on the dark theme (the dark fill with white text on the light one)
      style: FilledButton.styleFrom(
        shape: const RoundedRectangleBorder(borderRadius: square),
        backgroundColor: dark ? c.ink : c.nav,
        foregroundColor: dark ? Colors.black : Colors.white,
        textStyle: const TextStyle(fontSize: 13, fontWeight: FontWeight.w800),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        shape: const RoundedRectangleBorder(borderRadius: square),
        backgroundColor: c.control,
        foregroundColor: c.ink,
        side: BorderSide(color: c.controlBorder),
        textStyle: const TextStyle(fontSize: 13, fontWeight: FontWeight.w700),
      ),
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
