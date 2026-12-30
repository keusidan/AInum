import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

/// Keeps `test/CASES.md` (the catalogue of what every feature of the app must do) and the tests in step:
///
/// - every case in the catalogue has at least one test whose description starts with its ID;
/// - every ID a test starts with is a case in the catalogue (no test points at a case that is gone);
/// - an ID is written once in the catalogue, and an area's IDs use the area's prefix.
///
/// A test names its cases at the start of its description, separated by spaces: `testWidgets('CHAT-012 CHAT-013 …')`.
/// Tests without an ID are allowed (helpers, regressions of one bug); a case is what the app promises the user.
final _id = RegExp(r'^[A-Z][A-Z0-9]*-\d{3}$');
final _row = RegExp(r'^\|\s*([A-Z][A-Z0-9]*-\d{3})\s*\|');
final _area = RegExp(r'^##\s+([A-Z][A-Z0-9]*)\s');
/// A string that starts with an ID: the description of a test (`testWidgets(`, `test(`, or a file's own wrapper).
final _testStart = RegExp(r'''(?:'|")((?:[A-Z][A-Z0-9]*-\d{3} )+[^'"]*)''');

/// The IDs of the catalogue, with the area each was listed under.
Map<String, String> catalogue(String text) {
  final cases = <String, String>{};
  String? area;
  for (final line in text.split('\n')) {
    final a = _area.firstMatch(line);
    if (a != null) area = a.group(1);
    final r = _row.firstMatch(line);
    if (r == null) continue;
    final id = r.group(1)!;
    expect(cases.containsKey(id), isFalse, reason: '$id is listed twice in test/CASES.md');
    expect(area, isNotNull, reason: '$id is listed before any "## AREA" heading');
    expect(id.startsWith('$area-'), isTrue, reason: '$id is listed under $area');
    cases[id] = area!;
  }
  return cases;
}

/// The IDs each test description starts with.
Iterable<String> leadingIds(String description) sync* {
  for (final word in description.split(' ')) {
    if (!_id.hasMatch(word)) return;
    yield word;
  }
}

void main() {
  test('the catalogue reader: rows under their area, IDs at the start of a description', () {
    expect(catalogue('## CHAT — x\n| ID | a |\n|---|---|\n| CHAT-001 | b |\n| CHAT-002 | c |\n'), {'CHAT-001': 'CHAT', 'CHAT-002': 'CHAT'});
    expect(leadingIds('CHAT-001 CHAT-002 sends the text').toList(), ['CHAT-001', 'CHAT-002']);
    expect(leadingIds('sends CHAT-001').toList(), isEmpty, reason: 'only at the start');
    expect(leadingIds('A11Y-004 the default theme').toList(), ['A11Y-004']);
  });

  test('every case in test/CASES.md has a test, and every test ID is a case', () {
    final cases = catalogue(File('test/CASES.md').readAsStringSync());
    expect(cases, isNotEmpty);
    final tested = <String, List<String>>{};
    final files = Directory('test').listSync(recursive: true).whereType<File>().where((f) => f.path.endsWith('_test.dart') && !f.path.endsWith('cases_catalog_test.dart'));
    for (final file in files) {
      for (final m in _testStart.allMatches(file.readAsStringSync())) {
        for (final id in leadingIds(m.group(1)!)) {
          (tested[id] ??= []).add(file.path);
        }
      }
    }
    final untested = cases.keys.where((id) => !tested.containsKey(id)).toList()..sort();
    final unknown = tested.keys.where((id) => !cases.containsKey(id)).map((id) => '$id (${tested[id]!.toSet().join(', ')})').toList()..sort();
    expect(untested, isEmpty, reason: 'cases in test/CASES.md with no test');
    expect(unknown, isEmpty, reason: 'tests that name a case test/CASES.md does not have');
  });
}
