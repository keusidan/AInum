import 'package:arce_ai/app.dart';
import 'package:arce_ai/services/app_controller.dart' show SettingsSection;
import 'package:arce_ai/services/settings.dart' show AppSettings, ThinkingStyle;
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/thinking_icon.dart';
import 'package:arce_ai_base/tokens.dart' as tokens;
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show makeApp, setSize;

Color _c(tokens.ArceRgb v) => Color(v.argb);

void main() {
  group('colour themes', () {
    test('NAV-026 AInum keeps its own colours; another theme takes its palette; a dark-only theme is dark on a light page', () {
      expect(ArceColors.of('ainum', dark: true).bg, ArceColors.dark.bg);
      expect(ArceColors.of('ainum', dark: false).bg, ArceColors.light.bg);
      final nord = tokens.ArceTheme.byId('nord');
      expect(ArceColors.of('nord', dark: true).bg, _c(nord.dark.bg));
      expect(ArceColors.of('nord', dark: false).ink, _c(nord.light!.ink));
      expect(themeIsDark('dracula', Brightness.light), isTrue);
      expect(buildTheme(Brightness.light, theme: 'dracula').brightness, Brightness.dark);
      expect(buildTheme(Brightness.light, theme: 'nord').brightness, Brightness.light);
      expect(ArceColors.of('nope', dark: true).bg, ArceColors.dark.bg, reason: 'an unknown id is AInum');
    });

    test('NAV-026 on a derived light page, the filled things are dark and readable', () {
      for (final t in tokens.ArceTheme.all.skip(1)) {
        final light = t.light;
        if (light == null) continue;
        final c = ArceColors.of(t.id, dark: false);
        expect(c.nav, _c(light.ink), reason: t.id);
        expect(c.nav.computeLuminance(), lessThan(c.bg.computeLuminance()), reason: t.id);
      }
    });

    testWidgets('NAV-025 SET-087 choosing a theme in the settings changes the page at once', (tester) async {
      setSize(tester, const Size(1280, 900));
      final app = await makeApp(tester);
      await app.settings.update((s) => s.copyWith(theme: ThemeMode.dark));
      await tester.pumpWidget(ArceApp(app: app));
      await tester.pump();
      Color page() => Theme.of(tester.element(find.byType(Scaffold).first)).scaffoldBackgroundColor;
      expect(page(), ArceColors.dark.bg);
      await app.settings.update((s) => s.copyWith(themeName: 'gruvbox'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400)); // the theme changes with a short fade
      expect(page(), _c(tokens.ArceTheme.byId('gruvbox').dark.bg));
      final saved = app.settings.value.toJson();
      expect(saved['themeName'], 'gruvbox');
    });
  });

  group('the X mark', () {
    test('its squares light one after another down one stroke, then the other; standing still, all are lit', () {
      double at(int row, int col, double phase) => XMarkPainter.light(row, col, phase);
      // at the start the top left square is the one just lit; the top right waits for the second stroke
      expect(at(0, 0, 0), 1);
      expect(at(0, 4, 0), lessThan(.5));
      // halfway, the second stroke starts at the top right
      expect(at(0, 4, .5), 1);
      // the middle square is lit on both strokes
      expect(at(2, 2, .2), 1);
      expect(at(2, 2, .7), 1);
      for (final (row, col) in XMarkPainter.cells) {
        expect(XMarkPainter.light(row, col, null), 1);
      }
      expect(XMarkPainter.colorAt(0), XMarkPainter.violet);
      expect(XMarkPainter.colorAt(.5), XMarkPainter.blue);
    });

    testWidgets('the logo style of the thinking icon draws the X mark, not the old picture', (tester) async {
      await tester.pumpWidget(MaterialApp(theme: buildTheme(Brightness.dark), home: const Scaffold(body: Center(child: ThinkingIcon(style: ThinkingStyle.brand)))));
      await tester.pump(const Duration(milliseconds: 100));
      expect(find.byKey(const ValueKey('x-mark')), findsOneWidget);
      expect(find.byType(Image), findsNothing);
    });
  });

  group('numbers typed in, with guide chips', () {
    testWidgets('NAV-028 SET-037 SET-043 SET-089 the text size is a percent typed freely (50 to 300), with chips; a typed size stays after a restart', (tester) async {
      setSize(tester, const Size(1280, 1000));
      final app = await makeApp(tester);
      await tester.pumpWidget(ArceApp(app: app));
      await tester.pump();
      app.openSettings(SettingsSection.display);
      // the page shows the thinking icons, which never stop moving
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }
      final field = find.byKey(const ValueKey('field-fontScale'));
      expect(field, findsOneWidget);
      await tester.enterText(field, '140');
      await tester.pump();
      expect(app.settings.value.fontScale, closeTo(1.4, 1e-9), reason: 'a size that is not a chip is kept');
      await tester.enterText(field, '900');
      await tester.pump();
      expect(app.settings.value.fontScale, closeTo(3.0, 1e-9), reason: 'only a size the screen cannot take is corrected');
      await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-fontScale')), matching: find.byKey(const ValueKey('chip-150'))));
      await tester.pump();
      expect(app.settings.value.fontScale, closeTo(1.5, 1e-9));
      expect(AppSettings.fromJson({...app.settings.value.toJson(), 'fontScale': 2.5}).fontScale, 2.5, reason: '250 % is read back as it was saved');
    });

    testWidgets('SET-043 SET-050 速度⇔精度 is typed in percent too, with a chip for each step of thinking', (tester) async {
      setSize(tester, const Size(1280, 1000));
      final app = await makeApp(tester);
      await tester.pumpWidget(ArceApp(app: app));
      await tester.pump();
      app.openSettings(SettingsSection.basic);
      await tester.pumpAndSettle();
      final field = find.byKey(const ValueKey('field-speedAccuracy'));
      expect(field, findsOneWidget);
      expect(find.byType(Slider), findsNothing, reason: 'the settings have a field, not a slider');
      await tester.enterText(field, '42');
      await tester.pump();
      expect(app.settings.value.speedAccuracy, closeTo(.42, 1e-9));
      await tester.enterText(field, '150');
      await tester.pump();
      expect(app.settings.value.speedAccuracy, closeTo(1, 1e-9));
      await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-speedAccuracy')), matching: find.byKey(const ValueKey('chip-0'))));
      await tester.pump();
      expect(app.settings.value.speedAccuracy, 0);
    });
  });
}
