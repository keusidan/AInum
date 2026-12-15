import 'dart:convert';

import 'package:arce_ai_base/src/ai/provider.dart';
import 'package:arce_ai_base/src/ai/provider_config.dart';
import 'package:arce_ai_base/src/ai/thinking_config.dart';
import 'package:arce_ai_base/src/ai/thinking_inference.dart';
import 'package:arce_ai_base/src/core/generation.dart';
import 'package:test/test.dart';

class _Answering implements AiProvider {
  _Answering(this.answer);

  /// Whether a request with these extra fields comes back with thinking, plainly, or fails.
  final ThinkingProbeResult Function(Map<String, Object?> extraBody) answer;
  final asked = <Map<String, Object?>>[];

  @override
  String get modelId => 'm';
  @override
  String get id => 'p';
  @override
  String get label => 'P';
  @override
  ModelConfig? get modelConfig => null;
  @override
  ProviderCapabilities get capabilities => const ProviderCapabilities();
  @override
  Future<void> verify() async {}
  @override
  Stream<Delta> stream(AiRequest request) async* {
    asked.add(request.extraBody);
    switch (answer(request.extraBody)) {
      case ThinkingProbeResult.failed:
        throw Exception('400 unknown field');
      case ThinkingProbeResult.plain:
        yield const TextDelta('2');
        yield const StopDelta(FinishReason.eog);
      case ThinkingProbeResult.thought:
        yield const ReasoningDelta('1 と 1 で 2');
        yield const TextDelta('2');
    }
  }
}

void main() {
  final full = jsonEncode({
    'deepseek': {
      'id': 'deepseek',
      'api': 'https://api.deepseek.com',
      'npm': '@ai-sdk/deepseek',
      'models': {
        'deepseek-reasoner': {'id': 'deepseek-reasoner', 'reasoning': true},
        'deepseek-chat': {'id': 'deepseek-chat', 'reasoning': false},
      },
    },
    'acme': {
      'id': 'acme',
      'api': 'https://llm.acme.example/v1',
      'npm': '@ai-sdk/openai-compatible',
      'models': {
        'acme/think-1': {'id': 'acme/think-1', 'reasoning': true},
      },
    },
    'my-router': {
      'id': 'my-router',
      'api': 'https://gateway.example/v1',
      'npm': '@openrouter/ai-sdk-provider',
      'models': {
        'qwen/qwen3-8b': {'id': 'qwen/qwen3-8b', 'reasoning': true},
      },
    },
  });

  group('models.dev catalog', () {
    test('reads the full catalog and keeps a compact copy that reads back the same', () {
      final catalog = ModelsDevCatalog.parse(full)!;
      expect(catalog.providers.map((p) => p.id), ['deepseek', 'acme', 'my-router']);
      final again = ModelsDevCatalog.parse(catalog.compact())!;
      expect(again.compact(), catalog.compact());
      expect(again.thinks('deepseek-reasoner'), isTrue);
      expect(again.thinks('deepseek-chat'), isFalse);
      expect(again.thinks('nobody-knows'), isNull);
    });

    test('finds the provider by its address, and a model without the maker prefix', () {
      final catalog = ModelsDevCatalog.parse(full)!;
      expect(catalog.providerFor('https://gateway.example/v1/')!.id, 'my-router');
      expect(catalog.providerFor('https://elsewhere.example')?.id, isNull);
      expect(catalog.thinks('Qwen/Qwen3-8B'), isTrue);
    });

    test('anything that is not a catalog is refused', () {
      expect(ModelsDevCatalog.parse('not json'), isNull);
      expect(ModelsDevCatalog.parse('[]'), isNull);
      expect(ModelsDevCatalog.parse('{}'), isNull);
    });
  });

  group('inference', () {
    final catalog = ModelsDevCatalog.parse(full)!;

    test('the address of a known host comes first', () {
      final g = ThinkingInference.infer(baseUrl: 'https://openrouter.ai/api/v1', modelId: 'x/y', catalog: catalog)!;
      expect(g.format, ThinkingFormat.openRouter);
      expect(g.source, ThinkingGuessSource.host);
    });

    test('a model the catalog says does not think gets nothing, whatever the host', () {
      final g = ThinkingInference.infer(baseUrl: 'https://api.deepseek.com', modelId: 'deepseek-chat', catalog: catalog)!;
      expect(g.format, ThinkingFormat.none);
      expect(g.thinks, isFalse);
    });

    test('an unknown host is found in the catalog by its address and SDK', () {
      final g = ThinkingInference.infer(baseUrl: 'https://gateway.example/v1', modelId: 'qwen/qwen3-8b', catalog: catalog)!;
      expect(g.format, ThinkingFormat.openRouter);
      expect(g.source, ThinkingGuessSource.catalog);
    });

    test('the model name decides when neither tells', () {
      final g = ThinkingInference.infer(baseUrl: 'https://my.server.example/v1', modelId: 'deepseek-ai/DeepSeek-V3.2')!;
      expect(g.source, ThinkingGuessSource.modelName);
      expect(g.format, isNot(ThinkingFormat.none));
    });

    test('nothing tells: the user is asked to choose by hand', () {
      const model = ModelConfig(id: 'acme/think-1', name: 'think');
      expect(ThinkingInference.infer(baseUrl: 'https://llm.acme.example/v1', modelId: model.id, catalog: catalog), isNull);
      expect(ThinkingInference.needsManual(model, baseUrl: 'https://llm.acme.example/v1', catalog: catalog), isTrue);
      expect(ThinkingInference.unknownMessage, contains('手動'));
    });

    test('resolve fills the guess only when the user has not chosen', () {
      const model = ModelConfig(id: 'x/y', name: 'y');
      expect(ThinkingInference.resolve(model, baseUrl: 'https://openrouter.ai/api/v1').thinking.format, ThinkingFormat.openRouter);
      final manual = model.copyWith(thinking: ThinkingRequest.withFormat(ThinkingConfig.none, ThinkingFormat.none));
      expect(manual.thinking.manual, isTrue);
      expect(ThinkingInference.resolve(manual, baseUrl: 'https://openrouter.ai/api/v1').thinking.format, ThinkingFormat.none);
      expect(ThinkingInference.needsManual(manual, baseUrl: 'https://nowhere.example'), isFalse);
    });

    test('the hand-chosen mark is saved and read back', () {
      final c = ThinkingRequest.withFormat(ThinkingConfig.none, ThinkingFormat.chatTemplate);
      expect(ThinkingConfig.fromJson(c.toJson()).manual, isTrue);
      expect(ThinkingConfig.fromJson(ThinkingConfig.none.toJson()).manual, isFalse);
      expect(c.isDefault, isFalse);
    });
  });

  group('the probe (only on the button)', () {
    test('tries the guess first, then the others, and stops at the first that thinks', () async {
      final provider = _Answering((body) {
        if (body.containsKey('chat_template_kwargs')) return ThinkingProbeResult.thought;
        if (body.containsKey('reasoning')) return ThinkingProbeResult.failed;
        return ThinkingProbeResult.plain;
      });
      final order = ThinkingProbe.candidates(first: ThinkingFormat.openRouter);
      expect(order.first, ThinkingFormat.openRouter);
      expect(order.toSet().length, order.length);
      final found = await ThinkingProbe.run(provider, order: order);
      expect(found, ThinkingFormat.chatTemplate);
      expect(provider.asked.last.containsKey('chat_template_kwargs'), isTrue);
    });

    test('none thinks: null', () async {
      final provider = _Answering((_) => ThinkingProbeResult.plain);
      expect(await ThinkingProbe.run(provider, order: ThinkingProbe.candidates()), isNull);
    });
  });
}
