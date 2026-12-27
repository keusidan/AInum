import 'package:arce_ai_base/ai.dart';
import 'package:test/test.dart';

ProviderConfig _p(
  String id, {
  List<ModelConfig> models = const [],
  List<ModelInfo> catalog = const [],
}) => ProviderConfig(
  id: id,
  label: id,
  baseUrl: 'https://$id.example/v1',
  models: models,
  catalog: catalog,
);

void main() {
  group('whether a model takes images', () {
    test("a provider's own name for a model takes what another provider's list says about the same family", () {
      final heabsy = _p(
        'heabsy',
        models: const [
          ModelConfig(id: 'deepseek-v4.1-flash-1017-unc-fast', name: 'x'),
        ],
      );
      final deepinfra = _p(
        'deepinfra',
        catalog: const [
          ModelInfo('deepseek-ai/DeepSeek-V4.1-Flash-1017', vision: true),
        ],
      );
      expect(
        ModelConfig.guessVision('deepseek-v4.1-flash-1017-unc-fast'),
        isFalse,
        reason: 'the name alone says nothing',
      );
      expect(
        VisionInference.evidence(heabsy, 'deepseek-v4.1-flash-1017-unc-fast', [
          heabsy,
          deepinfra,
        ]),
        isTrue,
      );
      expect(
        VisionInference.supports(heabsy, 'deepseek-v4.1-flash-1017-unc-fast', [
          heabsy,
          deepinfra,
        ]),
        isTrue,
      );
      final resolved = VisionInference.resolve(heabsy.models.single, heabsy, [
        heabsy,
        deepinfra,
      ]);
      expect(resolved.vision, isTrue);
      expect(resolved.supportsImages, isTrue);
    });

    test("the user's choice and the provider's own list come first", () {
      final mine = _p(
        'a',
        models: const [
          ModelConfig(
            id: 'deepseek-v4.1-flash-1017-unc',
            name: 'x',
            vision: false,
          ),
        ],
      );
      final other = _p(
        'b',
        catalog: const [ModelInfo('deepseek-v4.1-flash-1017', vision: true)],
      );
      expect(
        VisionInference.supports(mine, 'deepseek-v4.1-flash-1017-unc', [
          mine,
          other,
        ]),
        isFalse,
        reason: 'switched off by the user',
      );
      final listed = _p(
        'c',
        catalog: const [
          ModelInfo('deepseek-v4.1-flash-1017-unc', vision: false),
        ],
      );
      expect(
        VisionInference.evidence(listed, 'deepseek-v4.1-flash-1017-unc', [
          listed,
          other,
        ]),
        isFalse,
        reason: 'its own list says no',
      );
    });

    test('only the same family counts: a name that merely starts alike, or a short name, tells nothing', () {
      final target = _p(
        't',
        models: const [ModelConfig(id: 'qwen3.8-27b', name: 'x')],
      );
      final other = _p(
        'o',
        catalog: const [
          ModelInfo('qwen3.8-270b-vl', vision: true),
          ModelInfo('qwen', vision: true),
        ],
      );
      expect(
        VisionInference.evidence(target, 'qwen3.8-27b', [target, other]),
        isNull,
      );
      expect(
        VisionInference.supports(target, 'qwen3.8-27b', [target, other]),
        isFalse,
        reason: 'then the name guess',
      );
      expect(
        VisionInference.supports(target, 'gemini-4-hydrogen', [target]),
        isTrue,
        reason: 'the name guess still knows Gemini',
      );
    });

    test('the closest name wins', () {
      final target = _p(
        't',
        models: const [ModelConfig(id: 'model-family-v2-mini-q4', name: 'x')],
      );
      final other = _p(
        'o',
        catalog: const [
          ModelInfo('model-family-v2', vision: true),
          ModelInfo('model-family-v2-mini', vision: false),
        ],
      );
      expect(
        VisionInference.evidence(target, 'model-family-v2-mini-q4', [
          target,
          other,
        ]),
        isFalse,
      );
    });
  });
}
