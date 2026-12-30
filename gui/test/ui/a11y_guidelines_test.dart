import 'dart:async';

import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/ui/provider_widgets.dart' show pickAnyModel;
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:arce_ai/ui/theme.dart' show ArceColors, touchTarget;
import 'package:arce_ai_base/tokens.dart' as tokens show ArceTheme;
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'screen_fixture.dart';

/// Every screen against the accessibility rules that a test can measure (UI case catalogue: A11Y-001..A11Y-005).
///
/// - A11Y-001: on a phone-width screen everything tapped is at least 48 × 48 (Android's touch target; `touchTarget`).
/// - A11Y-002: on a wide screen everything tapped is at least 24 × 24 (WCAG 2.2, 2.5.8 Target Size (Minimum)).
/// - A11Y-003: everything tapped has a name a screen reader says.
/// - A11Y-004: the default theme's text colours stand out from its backgrounds by 4.5:1 or more (WCAG 2.2 1.4.3), dark
///   and light: ink, muted, faint, accent, green, amber and red on bg, surface and surface2.
/// - A11Y-005: the other colour themes are held to the same rule, except the pairs listed in [_knownLowContrast] (their
///   published colours), which must not get worse; a pair that passes must leave the list.
///
/// The contrast is computed from the colours the app draws with (`ArceColors.of`), not read back from pixels:
/// Flutter's `textContrastGuideline` samples the whole box of a text, border included, and failed a chip whose text
/// is 7:1 at 1.46 (measured 2026-12-30), so it is not used.
///
/// Sources: https://docs.flutter.dev/ui/accessibility/accessibility-testing ,
/// https://developer.android.com/design/ui/mobile/guides/foundations/accessibility ,
/// https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum ,
/// https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum
const _wideTarget = MinimumTapTargetGuideline(size: Size(24, 24), link: 'https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum');

const _phone = Size(390, 844);
const _wide = Size(1280, 800);

/// The rules for a screen of [size]; one failure names the screen and every control that breaks the rule.
Future<void> _check(WidgetTester tester, String screen, Size size) async {
  await tester.pump(const Duration(milliseconds: 300));
  final phone = size.width < 600;
  final rules = <(String, AccessibilityGuideline)>[
    if (phone) ('A11Y-001 48dp', androidTapTargetGuideline) else ('A11Y-002 24px', _wideTarget),
    ('A11Y-003 label', labeledTapTargetGuideline),
  ];
  for (final (name, rule) in rules) {
    final result = await rule.evaluate(tester);
    expect(result.passed, isTrue, reason: '$screen breaks $name:\n${result.reason}');
  }
}

void main() {
  setUp(ArceDisclosure.memory.clear);
  setUpAll(() => expect(touchTarget, 48, reason: 'A11Y-001 is written for 48 dp'));

  for (final dark in [true, false]) {
    final d = dark ? 'dark' : 'light';

    testWidgets('A11Y-001 A11Y-003 phone screens ($d): chat, history, settings sheet, empty chat, model picker', (tester) async {
      final handle = tester.ensureSemantics();
      await loadScreenFonts();
      final key = GlobalKey();
      var app = await openScreen(tester, key, _phone, dark: dark, saved: 4);
      await _check(tester, 'chat (phone, $d)', _phone);
      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      await _check(tester, 'history drawer (phone, $d)', _phone);
      await tester.tap(find.byKey(const ValueKey('drawer-close')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('nav-settings')));
      await tester.pumpAndSettle();
      await _check(tester, 'settings sheet (phone, $d)', _phone);

      app = await openScreen(tester, key, _phone, dark: dark, conversation: false);
      await _check(tester, 'empty chat (phone, $d)', _phone);
      unawaited(pickAnyModel(tester.element(find.byType(Scaffold).first), app));
      await tester.pumpAndSettle();
      await _check(tester, 'model picker (phone, $d)', _phone);
      Navigator.of(tester.element(find.text('モデルを選ぶ'))).pop();
      await tester.pumpAndSettle();

      app = await openScreen(tester, key, _phone, dark: dark, conversation: false);
      app.openSettings(SettingsSection.providers);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('provider-tile-fireworks')));
      await tester.pumpAndSettle();
      await _check(tester, 'a provider (phone, $d)', _phone);
      handle.dispose();
    });

    testWidgets('A11Y-001 A11Y-003 every settings section on a phone ($d)', (tester) async {
      final handle = tester.ensureSemantics();
      await loadScreenFonts();
      final key = GlobalKey();
      for (final section in SettingsSection.values) {
        final app = await openScreen(tester, key, _phone, dark: dark, conversation: false);
        app.openSettings(section);
        for (var i = 0; i < 10; i++) {
          await tester.pump(const Duration(milliseconds: 100));
        }
        await _check(tester, 'settings ${section.name} (phone, $d)', _phone);
      }
      handle.dispose();
    });

    testWidgets('A11Y-002 A11Y-003 wide screens ($d): chat, history, models, every settings section', (tester) async {
      final handle = tester.ensureSemantics();
      await loadScreenFonts();
      final key = GlobalKey();
      var app = await openScreen(tester, key, _wide, dark: dark, saved: 4);
      await _check(tester, 'chat (wide, $d)', _wide);
      app.goTo(AppPage.models);
      await tester.pumpAndSettle();
      await _check(tester, 'models page (wide, $d)', _wide);
      for (final section in SettingsSection.values) {
        app = await openScreen(tester, key, _wide, dark: dark, conversation: false);
        app.openSettings(section);
        for (var i = 0; i < 10; i++) {
          await tester.pump(const Duration(milliseconds: 100));
        }
        await _check(tester, 'settings ${section.name} (wide, $d)', _wide);
      }
      handle.dispose();
    });
  }

  test('A11Y-004 the default theme: every text colour on every background is 4.5:1 or more, dark and light', () {
    for (final dark in [true, false]) {
      final c = ArceColors.of(tokens.ArceTheme.defaultId, dark: dark);
      for (final (fg, bg, ratio) in _pairs(c)) {
        expect(ratio, greaterThanOrEqualTo(4.5), reason: 'ainum/${dark ? 'dark' : 'light'}: $fg on $bg is ${ratio.toStringAsFixed(2)}:1');
      }
    }
  });

  test('A11Y-005 the other themes: no text colour gets less readable than it is, and a pair that passes leaves the list', () {
    final seen = <String>{};
    for (final theme in tokens.ArceTheme.all) {
      if (theme.id == tokens.ArceTheme.defaultId) continue;
      for (final dark in [true, false]) {
        if (!dark && theme.light == null) continue;
        final c = ArceColors.of(theme.id, dark: dark);
        for (final (fg, bg, ratio) in _pairs(c)) {
          final key = '${theme.id}/${dark ? 'dark' : 'light'}/$fg/$bg';
          final floor = _knownLowContrast[key];
          if (floor == null) {
            expect(ratio, greaterThanOrEqualTo(4.5), reason: '$key is ${ratio.toStringAsFixed(2)}:1');
          } else {
            seen.add(key);
            expect(ratio, greaterThanOrEqualTo(floor), reason: '$key got less readable: ${ratio.toStringAsFixed(2)}:1 (was $floor)');
            expect(ratio, lessThan(4.5), reason: '$key passes now: take it off _knownLowContrast');
          }
        }
      }
    }
    expect(_knownLowContrast.keys.toSet().difference(seen), isEmpty, reason: 'pairs listed for a theme or colour that is gone');
  });
}

double _contrast(Color a, Color b) {
  final la = a.computeLuminance(), lb = b.computeLuminance();
  return ((la > lb ? la : lb) + .05) / ((la > lb ? lb : la) + .05);
}

/// Every text colour on every background a text sits on, with its contrast.
List<(String, String, double)> _pairs(ArceColors c) {
  final texts = {'ink': c.ink, 'muted': c.muted, 'faint': c.faint, 'accent': c.accent, 'green': c.green, 'amber': c.amber, 'red': c.red};
  final grounds = {'bg': c.bg, 'surface': c.surface, 'surface2': c.surface2};
  return [
    for (final t in texts.entries)
      for (final g in grounds.entries) (t.key, g.key, _contrast(t.value, g.value)),
  ];
}

/// The other themes' pairs below 4.5:1 as of 2026-12-30, with the contrast they have (floored to 0.01). These are
/// the themes' published colours, kept as published by the user's choice (2026-12-30): a theme looks like the
/// original it is named after, and the default theme is the one held to 4.5:1. The test only keeps them from getting
/// worse.
const _knownLowContrast = <String, double>{
    'tokyonight/dark/faint/surface2': 4.08,
    'tokyonight/light/ink/surface2': 3.98,
    'tokyonight/light/muted/surface2': 4.01,
    'tokyonight/light/faint/surface2': 3.97,
    'tokyonight/light/accent/bg': 3.10,
    'tokyonight/light/accent/surface': 3.49,
    'tokyonight/light/accent/surface2': 2.73,
    'tokyonight/light/green/bg': 4.03,
    'tokyonight/light/green/surface2': 3.56,
    'tokyonight/light/amber/bg': 3.74,
    'tokyonight/light/amber/surface': 4.21,
    'tokyonight/light/amber/surface2': 3.30,
    'tokyonight/light/red/bg': 3.00,
    'tokyonight/light/red/surface': 3.38,
    'tokyonight/light/red/surface2': 2.64,
    'catppuccin/dark/faint/surface2': 4.45,
    'catppuccin/light/faint/surface2': 4.18,
    'catppuccin/light/accent/bg': 4.34,
    'catppuccin/light/accent/surface2': 4.03,
    'catppuccin/light/green/bg': 3.06,
    'catppuccin/light/green/surface': 3.29,
    'catppuccin/light/green/surface2': 2.84,
    'catppuccin/light/amber/bg': 3.07,
    'catppuccin/light/amber/surface': 3.30,
    'catppuccin/light/amber/surface2': 2.85,
    'catppuccin/light/red/surface2': 4.46,
    'nord/dark/faint/surface2': 4.18,
    'nord/dark/accent/surface2': 4.31,
    'nord/dark/green/surface2': 4.23,
    'nord/dark/red/bg': 3.80,
    'nord/dark/red/surface': 3.06,
    'nord/dark/red/surface2': 2.62,
    'nord/light/accent/bg': 3.49,
    'nord/light/accent/surface': 3.81,
    'nord/light/accent/surface2': 3.30,
    'nord/light/green/bg': 3.00,
    'nord/light/green/surface': 3.28,
    'nord/light/green/surface2': 2.84,
    'nord/light/amber/bg': 3.12,
    'nord/light/amber/surface': 3.41,
    'nord/light/amber/surface2': 2.95,
    'nord/light/red/bg': 3.54,
    'nord/light/red/surface': 3.87,
    'nord/light/red/surface2': 3.35,
    'gruvbox/dark/faint/surface2': 3.59,
    'gruvbox/dark/accent/surface2': 4.30,
    'gruvbox/dark/red/bg': 4.28,
    'gruvbox/dark/red/surface2': 3.37,
    'gruvbox/light/faint/surface2': 3.77,
    'gruvbox/light/green/bg': 4.28,
    'gruvbox/light/green/surface': 4.41,
    'gruvbox/light/green/surface2': 3.54,
    'gruvbox/light/amber/bg': 3.32,
    'gruvbox/light/amber/surface': 3.42,
    'gruvbox/light/amber/surface2': 2.75,
    'dracula/dark/faint/surface2': 3.71,
    'dracula/dark/red/surface2': 3.67,
    'solarized/dark/ink/surface2': 3.95,
    'solarized/dark/muted/surface2': 3.75,
    'solarized/dark/faint/surface2': 3.66,
    'solarized/dark/accent/bg': 4.07,
    'solarized/dark/accent/surface': 3.53,
    'solarized/dark/accent/surface2': 2.87,
    'solarized/dark/green/surface': 4.05,
    'solarized/dark/green/surface2': 3.29,
    'solarized/dark/amber/surface': 4.05,
    'solarized/dark/amber/surface2': 3.29,
    'solarized/dark/red/bg': 3.47,
    'solarized/dark/red/surface': 3.00,
    'solarized/dark/red/surface2': 2.44,
    'solarized/light/ink/surface2': 4.39,
    'solarized/light/muted/surface2': 4.01,
    'solarized/light/faint/surface2': 4.00,
    'solarized/light/accent/bg': 3.41,
    'solarized/light/accent/surface': 3.53,
    'solarized/light/accent/surface2': 3.00,
    'solarized/light/green/bg': 3.08,
    'solarized/light/green/surface': 3.19,
    'solarized/light/green/surface2': 2.71,
    'solarized/light/amber/bg': 3.10,
    'solarized/light/amber/surface': 3.21,
    'solarized/light/amber/surface2': 2.72,
    'solarized/light/red/bg': 4.28,
    'solarized/light/red/surface': 4.43,
    'solarized/light/red/surface2': 3.77,
};
