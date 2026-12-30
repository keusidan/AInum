import 'package:arce_ai/services/cli_permissions.dart';
import 'package:arce_ai/ui/cli_rules_sheet.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// The editor of the command line's rules, and the tools a conversation does not ask about again.
void main() {
  Future<void> pump(WidgetTester tester, Widget sheet, {Size size = const Size(411, 1200)}) async {
    tester.view.physicalSize = size;
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(theme: buildTheme(Brightness.dark), home: Scaffold(body: sheet)));
    await tester.pump();
  }

  testWidgets('SET-109 the rules show one to a line, a rule that cannot be read is refused, and 保存 writes the three lists', (tester) async {
    final saved = <CliRules>[];
    final told = <String>[];
    await pump(
      tester,
      CliRulesSheet(
        rules: const CliRules(allow: ['read_file', 'run_command(git status*)'], deny: ['run_command(rm*)']),
        onSave: (r) async {
          saved.add(r);
          return null;
        },
        onSaved: told.add,
      ),
    );
    expect(find.text('read_file\nrun_command(git status*)'), findsOneWidget);
    expect(find.text('run_command(rm*)'), findsOneWidget);
    expect(find.text('この会話で「次から確認しない」にしたもの'), findsNothing, reason: 'no conversation on the command line');

    await tester.enterText(find.byKey(const ValueKey('rules-ask')), 'write file');
    await tester.tap(find.byKey(const ValueKey('rules-save')));
    await tester.pump();
    expect(saved, isEmpty);
    expect(find.byKey(const ValueKey('rules-error')), findsOneWidget);
    expect(find.textContaining('「write file」はルールとして読めません'), findsOneWidget);

    await tester.enterText(find.byKey(const ValueKey('rules-ask')), '  write_file(src/**)\n\n  http_request ');
    await tester.tap(find.byKey(const ValueKey('rules-save')));
    await tester.pumpAndSettle();
    expect(saved.single.allow, ['read_file', 'run_command(git status*)']);
    expect(saved.single.ask, ['write_file(src/**)', 'http_request']);
    expect(saved.single.deny, ['run_command(rm*)']);
    expect(told, ['ルールを保存しました']);
  });

  testWidgets('SET-109 an error of the save is shown and the sheet stays', (tester) async {
    await pump(tester, CliRulesSheet(rules: const CliRules(), onSave: (r) async => '保存できませんでした: busy'));
    await tester.tap(find.byKey(const ValueKey('rules-save')));
    await tester.pumpAndSettle();
    expect(find.text('保存できませんでした: busy'), findsOneWidget);
  });

  testWidgets('SET-110 the tools the conversation does not ask about again are listed and go back to asking, one or all', (tester) async {
    var approved = ['run_command', 'write_file'];
    final revoked = <List<String>?>[];
    await pump(
      tester,
      CliRulesSheet(
        rules: const CliRules(),
        onSave: (r) async => null,
        approvals: () async => approved,
        onRevoke: ([tools]) async {
          revoked.add(tools);
          approved = tools == null ? [] : [for (final t in approved) if (!tools.contains(t)) t];
        },
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('この会話で「次から確認しない」にしたもの'), findsOneWidget);
    expect(find.text('run_command'), findsOneWidget);
    expect(find.text('write_file'), findsOneWidget);
    await tester.ensureVisible(find.byKey(const ValueKey('revoke-write_file')));
    // a finger can hit it on a phone
    final size = tester.getSize(find.byKey(const ValueKey('revoke-write_file')));
    expect(size.height, greaterThanOrEqualTo(48));
    await tester.tap(find.byKey(const ValueKey('revoke-write_file')));
    await tester.pumpAndSettle();
    expect(revoked, [
      ['write_file'],
    ]);
    expect(find.text('write_file'), findsNothing);
    await tester.tap(find.byKey(const ValueKey('revoke-all')));
    await tester.pumpAndSettle();
    expect(revoked.last, isNull);
    expect(find.byKey(const ValueKey('approved-none')), findsOneWidget);
  });
}
