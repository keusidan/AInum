import 'package:arce_ai/core/tool_runtime.dart';
import 'package:arce_ai/ui/chat_widgets.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/thinking_icon.dart';
import 'package:arce_ai/ui/widgets.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

Future<void> _pump(WidgetTester tester, Widget child, {Brightness brightness = Brightness.dark}) async {
  tester.view.physicalSize = const Size(800, 900);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(
    theme: buildTheme(brightness),
    home: Scaffold(body: Padding(padding: const EdgeInsets.all(16), child: child)),
  ));
}

/// The style a text is drawn in (its own style merged with the surrounding one).
TextStyle _styleOf(WidgetTester tester, String text) => tester.widget<RichText>(find.text(text, findRichText: true).first).text.style!;

void main() {
  testWidgets('NAV-033 the main button is the light fill with black text, the other button is bordered', (tester) async {
    await _pump(tester, Row(children: [
      PrimaryButton(label: '保存', onTap: () {}),
      SoftButton(label: 'やめる', onTap: () {}),
    ]));
    final c = ArceColors.dark;
    final primary = tester.widget<Material>(find.ancestor(of: find.text('保存'), matching: find.byType(Material)).first);
    expect(primary.color, c.ink);
    expect(_styleOf(tester, '保存').color, Colors.black);
    expect(_styleOf(tester, '保存').fontSize, 13);
    final soft = tester.widget<Material>(find.ancestor(of: find.text('やめる'), matching: find.byType(Material)).first);
    expect(soft.color, c.control);
    expect((soft.shape as RoundedRectangleBorder).side.color, c.controlBorder);
    expect(_styleOf(tester, 'やめる').fontSize, 13);
  });

  testWidgets('a status label is a small bordered pill', (tester) async {
    await _pump(tester, const StatusLabel('使用中'));
    final box = tester.widget<Container>(find.ancestor(of: find.text('使用中'), matching: find.byType(Container)).first);
    final decoration = box.decoration! as BoxDecoration;
    expect(decoration.borderRadius, BorderRadius.circular(999));
    expect(decoration.border, isNotNull);
    expect(_styleOf(tester, '使用中').fontSize, 11);
  });

  testWidgets('NAV-039 a switch that is on is the dark green gradient with the pale knob, 52 x 30', (tester) async {
    await _pump(tester, Center(child: ArceSwitch(value: true, onChanged: (_) {})));
    final track = tester.widget<AnimatedContainer>(find.byType(AnimatedContainer));
    final decoration = track.decoration! as BoxDecoration;
    expect((decoration.gradient! as LinearGradient).colors, [ArceColors.dark.switchOnStart, ArceColors.dark.switchOnEnd]);
    expect(ArceColors.dark.switchOnStart, const Color(0xFF0F5132));
    expect(ArceColors.dark.switchKnob, const Color(0xFFEAFFF6));
    expect(tester.getSize(find.byType(AnimatedContainer)), const Size(52, 30));
  });

  testWidgets('CHAT-026 the thinking is the logo mark and a plain label with an arrow, not a rainbow or a card', (tester) async {
    await _pump(tester, const ThinkingBlock(text: '27B 前後のモデルを探す。', live: false, thinkingMs: 15000, expanded: false));
    expect(find.text('思考（15秒）'), findsOneWidget);
    expect(find.descendant(of: find.byType(ThinkingBlock), matching: find.byType(ShaderMask)), findsNothing, reason: 'no rainbow letters');
    final mark = tester.widget<ThinkingIcon>(find.byKey(const ValueKey('thinking-mark')));
    expect(mark.style, ThinkingStyle.brand);
    expect(mark.animate, isFalse, reason: 'the mark stands still once the thinking has ended');
    expect(_styleOf(tester, '思考（15秒）').color, ArceColors.dark.muted);
    expect(_styleOf(tester, '思考（15秒）').fontSize, 13);
    expect(find.textContaining('文字'), findsNothing, reason: 'no count of characters beside the label');
    final boxes = tester.widgetList<Container>(find.descendant(of: find.byType(ThinkingBlock), matching: find.byType(Container)));
    expect(boxes.where((b) => (b.decoration as BoxDecoration?)?.border is Border && ((b.decoration! as BoxDecoration).border! as Border).top.width > 0), isEmpty,
        reason: 'the folded label has no frame');
  });

  testWidgets('CHAT-034 the tools a reply used fold into one line: open while it writes, folded afterwards, a tap opens them', (tester) async {
    const uses = [ToolActivity('read_file', 'Cargo.toml を読みました'), ToolActivity('web_search', '検索に失敗しました', failed: true)];
    await _pump(tester, const ActivityGroup(activities: uses, live: true));
    expect(find.text('ツールを使っています（2 回・失敗 1）'), findsOneWidget);
    expect(find.byType(ActivityView), findsNWidgets(2), reason: 'open while the reply is written');

    await _pump(tester, const ActivityGroup(key: ValueKey('done'), activities: uses, live: false));
    expect(find.text('ツールを 2 回使いました（失敗 1）'), findsOneWidget);
    expect(find.byType(ActivityView), findsNothing, reason: 'folded once the reply is written');
    await tester.tap(find.byKey(const ValueKey('activity-group')));
    await tester.pump();
    expect(find.byType(ActivityView), findsNWidgets(2));
    expect(find.textContaining('Cargo.toml を読みました', findRichText: true), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('activity-group')));
    await tester.pump();
    expect(find.byType(ActivityView), findsNothing);
  });

  testWidgets('CHAT-036 a tool result names the site first, in its own colour, with no icon', (tester) async {
    await _pump(
      tester,
      const ActivityView(activity: ToolActivity('Search', 'モデル一覧 API で 27B 前後を取得', links: [Link('Models', 'https://www.huggingface.co/models')])),
    );
    final rich = tester.widget<RichText>(find.textContaining('モデル一覧', findRichText: true).first);
    final root = rich.text as TextSpan;
    final spans = <TextSpan>[];
    void walk(InlineSpan span) {
      if (span is TextSpan) {
        if (span.text != null) spans.add(span);
        span.children?.forEach(walk);
      }
    }

    walk(root);
    expect(spans.first.text, 'huggingface.co · ');
    expect(spans.first.style!.color, ArceColors.dark.source);
    expect(root.style!.fontSize, 13);
    expect(find.byType(ArceIcon).evaluate().length, 1, reason: 'only the arrow that opens the sources');
    expect(ActivityView.siteOf('not a url'), isNull);
  });

  testWidgets('CHAT-008 the reply is written at 15 px, semi-bold, with a line height of 1.75', (tester) async {
    await _pump(tester, const RichReply(text: '補足: この環境では検索 API が未設定です。'));
    final style = _styleOf(tester, '補足: この環境では検索 API が未設定です。');
    expect(style.fontSize, 15);
    expect(style.height, 1.75);
    expect(style.fontWeight, FontWeight.w600);
  });
}
