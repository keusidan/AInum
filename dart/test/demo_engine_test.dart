import 'package:arce_ai_base/core.dart';
import 'package:arce_ai_base/engine.dart';
import 'package:test/test.dart';

void main() {
  test('DemoEngine produces compliant fallback and sample responses', () {
    final fallback = DemoEngine.replyFor('こんにちは', canAsk: false);
    expect(fallback, contains('生成物'));
    expect(fallback, isNot(contains('Artifact')));

    final ask = DemoEngine.replyFor('質問して', canAsk: true);
    expect(ask, contains('<tool_call>'));
    expect(ask, contains('"Rust"'));

    final html = DemoEngine.replyFor('htmlページを作って', canAsk: false);
    expect(html, contains('```html'));

    final code = DemoEngine.replyFor('pythonのコードを書いて', canAsk: false);
    expect(code, contains('```python'));
  });

  test('DemoEngine streams thinking and finishes with eog', () async {
    final engine = DemoEngine();
    final prompt = ChatMlPromptBuilder.build(
      const [UserTurn('こんにちは')],
      const [],
      null,
      true,
    );
    final events = await engine
        .generate(
          GenerateRequest(
            prompt: prompt,
            toolCallSchema: null,
            thinking: true,
            maxTokens: 128,
            sampling: SamplingParams.qwen3NonThinking,
          ),
        )
        .toList();

    final text = events.whereType<Piece>().map((p) => p.text).join();
    expect(text, startsWith('<think>'));
    expect(text, contains('生成物'));
    expect(events.last, isA<Finished>());
    expect((events.last as Finished).reason, FinishReason.eog);
  });
}
