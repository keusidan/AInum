import 'package:arce_ai/core/markdown_lite.dart';
import 'package:arce_ai/ui/chat_widgets.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  Future<void> pump(WidgetTester tester, Widget child) async {
    await tester.pumpWidget(
      MaterialApp(
        theme: ArceTheme.light,
        home: Scaffold(body: Center(child: child)),
      ),
    );
  }

  testWidgets('CHAT-017 code block renders even while incomplete', (tester) async {
    await pump(tester, const CodeCard(block: CodeBlock('dart', 'void main() {', closed: false)));
    expect(find.textContaining('void main'), findsOneWidget);
  });
}
