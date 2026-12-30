import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/protocol.dart';
import 'package:arce_ai/services/cli_chat.dart';
import 'package:arce_ai/ui/chat_widgets.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

Future<List<List<String>>> pump(WidgetTester tester, McpCall call, {bool rememberable = true, String note = ''}) async {
  tester.view.physicalSize = const Size(411, 1400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final answers = <List<String>>[];
  await tester.pumpWidget(MaterialApp(
    theme: buildTheme(Brightness.light),
    home: Scaffold(
      body: SingleChildScrollView(
        child: ToolApprovalCard(
          call: call,
          tile: ToolApproval.tile(call, rememberable: rememberable, note: note),
          onAnswer: (selected, _) => answers.add(selected),
        ),
      ),
    ),
  ));
  return answers;
}

void main() {
  final long = '${'void main() {\n  print("長い内容");\n}\n' * 30}end';
  final push = McpCall('mcp_github__create_or_update_file', {'owner': 'keusidan', 'path': 'lib/a.dart', 'content': long});

  testWidgets('CHAT-038 a tool is shown by server and name, with the arguments one to a line, a long one folded', (tester) async {
    await pump(tester, push);
    expect(find.text('この道具を実行しますか？'), findsOneWidget);
    expect(find.text('github · create_or_update_file'), findsOneWidget);
    expect(find.text('owner'), findsOneWidget);
    expect(find.text('keusidan'), findsOneWidget);
    expect(find.text('lib/a.dart'), findsOneWidget);
    expect(find.textContaining('…（全部で ${long.length} 文字'), findsOneWidget, reason: 'the long content is cut, and says how long it is');
    expect(find.text('全文を見る（${long.length} 文字）'), findsOneWidget);

    await tester.tap(find.text('全文を見る（${long.length} 文字）'));
    await tester.pump();
    expect(find.text('閉じる'), findsOneWidget);
    expect(find.textContaining('print("長い内容");', findRichText: true), findsWidgets, reason: 'the whole text is in a scrollable box');
    expect(find.textContaining('…（全部で'), findsNothing);
    await tester.tap(find.text('閉じる'));
    await tester.pump();
    expect(find.text('全文を見る（${long.length} 文字）'), findsOneWidget);
  });

  testWidgets('CHAT-039 three buttons for a tool, and each answers once and only once', (tester) async {
    final answers = await pump(tester, push);
    expect(find.text(ToolApproval.approve), findsOneWidget);
    expect(find.text(ToolApproval.approveAlways), findsOneWidget);
    expect(find.text(ToolApproval.reject), findsOneWidget);

    await tester.tap(find.text(ToolApproval.approveAlways));
    await tester.pump();
    expect(answers, [
      [ToolApproval.approveAlways],
    ]);
    // the card turns to "running" and the buttons stop answering (a second tap used to start the tool twice)
    expect(find.text('実行しています…'), findsOneWidget);
    await tester.tap(find.text('実行しています…'), warnIfMissed: false);
    await tester.tap(find.text(ToolApproval.reject), warnIfMissed: false);
    await tester.pump();
    expect(answers, hasLength(1));
  });

  testWidgets('CHAT-040 pressing やめる does not claim anything is running', (tester) async {
    final answers = await pump(tester, push);
    await tester.tap(find.text(ToolApproval.reject));
    await tester.pump();
    expect(answers, [
      [ToolApproval.reject],
    ]);
    expect(find.text('実行しています…'), findsNothing);
    expect(find.text(ToolApproval.approve), findsOneWidget);
    await tester.tap(find.text(ToolApproval.approve), warnIfMissed: false);
    await tester.pump();
    expect(answers, hasLength(1), reason: 'the card is answered');
  });

  testWidgets('CHAT-041 pressing 実行する says it is running and cannot be pressed again', (tester) async {
    final answers = await pump(tester, push);
    await tester.tap(find.text(ToolApproval.approve));
    await tester.pump();
    expect(find.text('実行しています…'), findsOneWidget);
    await tester.tap(find.text('実行しています…'));
    await tester.pump();
    expect(answers, [
      [ToolApproval.approve],
    ]);
  });

  testWidgets('CHAT-042 a command is shown as the command, with where it runs, and the reason when it asks after reading from outside', (tester) async {
    const shell = McpCall(Protocol.runCommandName, {'command': 'pip install requests', 'cwd': '/workspace/app', 'timeout_seconds': 90});
    await pump(tester, shell, note: '検索や外部ツールの結果を読んだあとなので、確認します');
    expect(find.text('このコマンドを実行しますか？'), findsOneWidget);
    expect(find.textContaining('\$ pip install requests', findRichText: true), findsOneWidget);
    expect(find.text('場所: /workspace/app・最大 90 秒'), findsOneWidget);
    expect(find.text('検索や外部ツールの結果を読んだあとなので、確認します'), findsOneWidget);
    expect(find.text(ToolApproval.approveAlways), findsNothing, reason: 'a command cannot be remembered');
    expect(find.text(ToolApproval.approve), findsOneWidget);
    expect(find.text(ToolApproval.reject), findsOneWidget);
  });

  testWidgets('CHAT-043 a tool with no arguments says so', (tester) async {
    await pump(tester, const McpCall('mcp_x__list_things', {}), rememberable: false);
    expect(find.text('（引数なし）'), findsOneWidget);
    expect(find.text(ToolApproval.approveAlways), findsNothing);
  });

  testWidgets('CHAT-044 a card the command line asked for shows its title, detail and reason, and a no carries a reason', (tester) async {
    tester.view.physicalSize = const Size(411, 1400);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final answers = <(List<String>, String?)>[];
    const approval = CommandLineApproval(
      tool: 'run_command',
      title: r'$ cargo test',
      detail: 'Runs in: /home/me/w',
      reason: 'A command after reading external content',
      canRemember: false,
      kind: 'command',
      outside: true,
      secret: false,
    );
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(Brightness.light),
      home: Scaffold(
        body: SingleChildScrollView(
          child: ToolApprovalCard(
            call: const McpCall('run_command', {}),
            tile: const QuestionTile(
              title: r'$ cargo test',
              options: [CliApprovalChoice.approve, CliApprovalChoice.reject],
              allowFreeInput: false,
              multiSelect: false,
            ),
            approval: approval,
            onAnswer: (selected, free) => answers.add((selected, free)),
          ),
        ),
      ),
    ));
    expect(find.text('このコマンドを実行しますか？'), findsOneWidget);
    expect(find.text(r'$ cargo test'), findsOneWidget);
    expect(find.text('Runs in: /home/me/w'), findsOneWidget);
    expect(find.text('A command after reading external content'), findsOneWidget);
    expect(find.text('作業フォルダーの外に触れます'), findsOneWidget);
    expect(find.text(CliApprovalChoice.approveForSession), findsNothing);
    await tester.enterText(find.byKey(const ValueKey('approval-reason')), 'use the other test');
    await tester.tap(find.text(CliApprovalChoice.reject));
    await tester.pump();
    expect(answers, hasLength(1));
    expect(answers.single.$1, [CliApprovalChoice.reject]);
    expect(answers.single.$2, 'use the other test');
  });

  testWidgets('CHAT-083 the command line\'s card offers 「拒否して止める」, and the typed reason goes with it', (tester) async {
    tester.view.physicalSize = const Size(411, 1400);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final answers = <(List<String>, String?)>[];
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(Brightness.light),
      home: Scaffold(
        body: SingleChildScrollView(
          child: ToolApprovalCard(
            call: const McpCall('run_command', {}),
            tile: const QuestionTile(
              title: r'$ make',
              options: [CliApprovalChoice.approve, CliApprovalChoice.reject, CliApprovalChoice.rejectAndStop],
              allowFreeInput: false,
              multiSelect: false,
            ),
            approval: const CommandLineApproval(tool: 'run_command', title: r'$ make', kind: 'command'),
            onAnswer: (selected, free) => answers.add((selected, free)),
          ),
        ),
      ),
    ));
    expect(find.text(CliApprovalChoice.rejectAndStop), findsOneWidget);
    await tester.enterText(find.byKey(const ValueKey('approval-reason')), 'not this one');
    await tester.tap(find.text(CliApprovalChoice.rejectAndStop));
    await tester.pump();
    expect(answers.single.$1, [CliApprovalChoice.rejectAndStop]);
    expect(answers.single.$2, 'not this one');
    expect(find.text('実行しています…'), findsNothing, reason: 'a no is not shown as running');
  });
}
