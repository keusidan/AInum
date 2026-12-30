import 'package:arce_ai/app.dart';
import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/engine.dart';
import 'package:arce_ai/core/generation.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show makeApp, setSize;

/// Writes [text], then ends the reply with [finish].
class _OneReply implements InferenceEngine {
  _OneReply(this.text, this.finish);
  final String text;
  final FinishReason finish;
  @override
  bool get isLoaded => true;
  @override
  Future<void> load(LoadParams params) async {}
  @override
  void cancel() {}
  @override
  Future<void> unload() async {}
  @override
  Stream<GenerationEvent> generate(GenerateRequest request) async* {
    yield Piece(text);
    yield Finished(finish);
  }
}

Future<ChatController> _shown(WidgetTester tester, FinishReason finish) async {
  setSize(tester, const Size(900, 900));
  final app = await makeApp(tester);
  await tester.pumpWidget(ArceApp(app: app));
  await tester.pump();
  final chat = ChatController(_OneReply('前半', finish));
  app.chat.show(chat);
  await tester.runAsync(() => chat.send('説明して'));
  await tester.pump();
  return chat;
}

void main() {
  testWidgets('CHAT-053 a reply the user stopped shows 途中から続行 and 最初から', (tester) async {
    final chat = await _shown(tester, FinishReason.cancelled);
    expect(chat.state.canContinue, isTrue);
    expect(find.text('返信を止めました'), findsOneWidget);
    expect(find.text('途中から続行'), findsOneWidget);
    expect(find.text('最初から'), findsOneWidget);
  });

  testWidgets('CHAT-054 a finished reply shows no 続行', (tester) async {
    final chat = await _shown(tester, FinishReason.eog);
    expect(chat.state.canContinue, isFalse);
    expect(find.text('返信を止めました'), findsNothing);
    expect(find.text('途中から続行'), findsNothing);
  });
}
