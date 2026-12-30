import 'package:arce_ai/core/tool_runtime.dart';
import 'package:arce_ai/ui/chat_widgets.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// A tool card that opens to what the tool did: the change, the output, the plan.
void main() {
  Future<void> pump(WidgetTester tester, ToolActivity activity, {Brightness brightness = Brightness.dark}) async {
    tester.view.physicalSize = const Size(411, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(brightness),
      home: Scaffold(body: SingleChildScrollView(child: ActivityView(activity: activity))),
    ));
    await tester.pump();
  }

  testWidgets('CHAT-086 a tool card with a change opens to the diff, added lines green and removed lines red', (tester) async {
    await pump(tester, const ToolActivity('edit_file', 'edited a.rs（+1 −1）', detail: '--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new'));
    expect(find.byKey(const ValueKey('activity-detail')), findsNothing, reason: 'folded at first');
    await tester.tap(find.text('edited a.rs（+1 −1）'));
    await tester.pump();
    expect(find.byKey(const ValueKey('activity-detail')), findsOneWidget);
    final text = tester.widget<SelectableText>(find.descendant(of: find.byKey(const ValueKey('activity-detail')), matching: find.byType(SelectableText)));
    final spans = (text.textSpan!.children!).cast<TextSpan>();
    final c = ArceColors.dark;
    Color? colour(String start) => spans.firstWhere((s) => s.text!.startsWith(start)).style?.color;
    expect(colour('+new'), c.green);
    expect(colour('-old'), c.red);
    expect(colour('@@'), c.accent);
    expect(colour('--- a'), c.muted);
    await tester.tap(find.text('edited a.rs（+1 −1）'));
    await tester.pump();
    expect(find.byKey(const ValueKey('activity-detail')), findsNothing);
  });

  testWidgets('CHAT-086 a command\'s card opens to all it printed; a card with nothing more does not open', (tester) async {
    await pump(tester, const ToolActivity('run_command', 'exit 0', detail: 'running 2 tests\ntest result: ok'), brightness: Brightness.light);
    await tester.tap(find.text('exit 0'));
    await tester.pump();
    expect(find.textContaining('test result: ok', findRichText: true), findsOneWidget);

    await pump(tester, const ToolActivity('read_file', 'read a.txt'));
    await tester.tap(find.text('read a.txt'));
    await tester.pump();
    expect(find.byKey(const ValueKey('activity-detail')), findsNothing);
  });
}
