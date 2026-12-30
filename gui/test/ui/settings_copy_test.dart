import 'package:arce_ai/app.dart';
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:arce_ai/ui/settings_pages.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/widgets.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show makeApp, setSize;

/// The copy rules of the settings: a title is short, a note is one short line, and a page is not a wall of rows.
/// The rules are read from the screen itself (the rows that are shown), so a new row cannot slip past them.
void main() {
  setUp(ArceDisclosure.memory.clear);

  /// The most rows one page may show while its 詳細 are closed.
  const maxRowsPerPage = 25;

  Future<void> open(WidgetTester tester, String page, {Size size = const Size(411, 6000)}) async {
    setSize(tester, size);
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    app.openSettings(settingsPage(page).section);
    // the thinking icons of the look page never stop moving
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pump(const Duration(milliseconds: 300));
  }

  List<SettingRow> rowsOnScreen(WidgetTester tester) => tester.widgetList<SettingRow>(find.byType(SettingRow, skipOffstage: false)).toList();

  for (final page in settingsPages) {
    testWidgets('SET-048 page ${page.id}: titles at most ${SettingRow.maxTitleChars} characters, notes one line, and not too many rows with 詳細 closed', (tester) async {
      await open(tester, page.id);
      final rows = rowsOnScreen(tester);
      final problems = <String>[];
      for (final row in rows) {
        if (row.title.runes.length > SettingRow.maxTitleChars) problems.add('title too long (${row.title.runes.length}): ${row.title}');
        if (!row.dynamicNote && row.subtitle.runes.length > SettingRow.maxNoteChars) {
          problems.add('note too long (${row.subtitle.runes.length}): ${row.subtitle}');
        }
        if (row.subtitle.contains('\n')) problems.add('note on more than one line: ${row.title}');
      }
      expect(problems, isEmpty, reason: problems.join('\n'));
      expect(rows.length, lessThanOrEqualTo(maxRowsPerPage), reason: '${page.title} shows ${rows.length} rows with 詳細 closed');
      // notes are rare: about one row in seven at most
      final notes = rows.where((r) => r.subtitle.isNotEmpty && !r.dynamicNote).length;
      expect(notes, lessThanOrEqualTo((rows.length * 0.15).ceil() + 1), reason: 'too many rows carry a note on ${page.title}');

      // every 詳細 opened: the same two rules hold for the rows inside (the count is not limited there)
      final more = find.byWidgetPredicate((w) => w.key is ValueKey<String> && (w.key! as ValueKey<String>).value.startsWith('disclosure-'), skipOffstage: false);
      if (page.id == 'chat' || page.id == 'adv') expect(more, findsWidgets, reason: 'the rarely changed rows are behind 詳細');
      for (final e in more.evaluate().toList()) {
        await tester.ensureVisible(find.byWidget(e.widget));
        await tester.tap(find.byWidget(e.widget));
        await tester.pump(const Duration(milliseconds: 300));
      }
      final inside = <String>[];
      for (final row in rowsOnScreen(tester)) {
        if (row.title.runes.length > SettingRow.maxTitleChars) inside.add('title too long (${row.title.runes.length}): ${row.title}');
        if (!row.dynamicNote && row.subtitle.runes.length > SettingRow.maxNoteChars) inside.add('note too long: ${row.subtitle}');
      }
      expect(inside, isEmpty, reason: inside.join('\n'));
    });
  }

  testWidgets('a note longer than the limit is caught by the rule (the rule itself is not empty)', (tester) async {
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(Brightness.dark),
      home: Scaffold(body: Column(children: [
        SettingRow(title: 'a', subtitle: 'x' * (SettingRow.maxNoteChars + 1), trailing: const SizedBox()),
        const SettingRow(title: 'b', subtitle: 'short', trailing: SizedBox()),
      ])),
    ));
    final long = tester.widgetList<SettingRow>(find.byType(SettingRow)).where((r) => r.subtitle.runes.length > SettingRow.maxNoteChars);
    expect(long, hasLength(1));
  });

  testWidgets('MODEL-090 the Models pages: the list, the common settings and a provider keep the same rules', (tester) async {
    await open(tester, 'models', size: const Size(1280, 6000));
    for (final key in ['provider-tile-local', 'provider-tile-common']) {
      await tester.tap(find.byKey(ValueKey(key)));
      await tester.pumpAndSettle();
      final rows = rowsOnScreen(tester);
      for (final row in rows) {
        expect(row.title.runes.length, lessThanOrEqualTo(SettingRow.maxTitleChars), reason: row.title);
        if (!row.dynamicNote) expect(row.subtitle.runes.length, lessThanOrEqualTo(SettingRow.maxNoteChars), reason: row.subtitle);
      }
      expect(rows.length, lessThanOrEqualTo(maxRowsPerPage), reason: '$key shows ${rows.length} rows');
    }
  });
}
