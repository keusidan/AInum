import 'package:arce_ai/services/app_server.dart';
import 'package:arce_ai/ui/doctor_sheet.dart';
import 'package:arce_ai/ui/settings_index.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/widgets.dart' show ArceSwitch;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// 診断: the checks of `ainum doctor`, asked of the command line the app carries.
void main() {
  testWidgets('SET-111 診断 runs the checks when it opens, marks each, and runs again with the connection checks', (tester) async {
    tester.view.physicalSize = const Size(411, 1000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final asked = <bool>[];
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(Brightness.dark),
      home: Scaffold(
        body: DoctorSheet(run: (ping) async {
          asked.add(ping);
          return [
            const DoctorCheck('ok', 'Settings loaded'),
            const DoctorCheck('info', 'Model groq|llama'),
            DoctorCheck('warn', ping ? 'groq: HTTP 401' : 'groq: no key (ainum secrets set groq)'),
            const DoctorCheck('error', 'model "x" is not in the form provider|model'),
          ];
        }),
      ),
    ));
    await tester.pumpAndSettle();
    expect(asked, [false], reason: 'it runs when it opens, without asking the providers');
    expect(find.text('Settings loaded'), findsOneWidget);
    for (final mark in ['✓', '·', '▲', '✕']) {
      expect(find.text(mark), findsOneWidget, reason: mark);
    }
    final c = ArceColors.dark;
    expect(tester.widget<Text>(find.text('✕')).style?.color, c.red);
    expect(tester.widget<Text>(find.text('▲')).style?.color, c.amber);
    expect(tester.widget<Text>(find.text('✓')).style?.color, c.green);
    // the switch says what it is to a screen reader, and is big enough for a finger
    final semantics = tester.getSemantics(find.byType(ArceSwitch));
    expect(semantics.label, '接続も確かめる');
    expect(semantics.rect.height, greaterThanOrEqualTo(48));
    await tester.tap(find.byType(ArceSwitch));
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('doctor-run')));
    await tester.pumpAndSettle();
    expect(asked, [false, true]);
    expect(find.text('groq: HTTP 401'), findsOneWidget);
    final copied = <String>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') copied.add((call.arguments as Map)['text'] as String);
      return null;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, null));
    await tester.tap(find.byKey(const ValueKey('doctor-copy')));
    await tester.pump(const Duration(seconds: 3));
    expect(copied.single, startsWith('✓ Settings loaded\n· Model groq|llama\n▲ groq: HTTP 401'));
  });

  testWidgets('SET-111 a command line that cannot be asked says so', (tester) async {
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(Brightness.light),
      home: Scaffold(body: DoctorSheet(run: (ping) async => throw AppServerException('the command line is not running'))),
    ));
    await tester.pumpAndSettle();
    expect(find.textContaining('調べられませんでした'), findsOneWidget);
  });

  test('SET-111 診断 and the rules are not searched for in the browser version (its chats do not run on the command line)', () {
    final doctor = settingsIndex.firstWhere((e) => e.title == '診断');
    expect(settingsEntryOnWeb(doctor), isFalse);
    expect(settingsEntryOnWeb(settingsIndex.firstWhere((e) => e.title == 'ルール（許可・確認・拒否）')), isFalse);
    expect(settingsEntryOnWeb(settingsIndex.firstWhere((e) => e.title == 'バージョン')), isTrue);
  });
}
