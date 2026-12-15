import 'dart:async';
import 'dart:convert';

import '../core/generation.dart';
import 'model_hints.dart';
import 'provider.dart';
import 'provider_config.dart';
import 'thinking_config.dart';

/// What the public model catalog models.dev says about thinking, cut to what the app reads: for each
/// provider its API address and SDK package, and which of its models think.
///
/// The full catalog (`https://models.dev/api.json`) is a map of providers, each with `api` (the base
/// address of an OpenAI-compatible provider), `npm` (the AI SDK package that talks to it) and
/// `models`, each with `reasoning` (whether it thinks). [compact] keeps only those fields, so the copy
/// the app keeps is small.
class ModelsDevCatalog {
  const ModelsDevCatalog(this.providers);

  final List<ModelsDevProvider> providers;

  static const url = 'https://models.dev/api.json';

  bool get isEmpty => providers.isEmpty;

  /// Reads the full catalog or the compact form; null when [text] is neither.
  static ModelsDevCatalog? parse(String text) {
    Object? json;
    try {
      json = jsonDecode(text);
    } catch (_) {
      return null;
    }
    if (json is! Map) return null;
    if (json['compact'] == 1 && json['providers'] is List) {
      return ModelsDevCatalog([
        for (final p in json['providers'] as List)
          if (p is Map) ModelsDevProvider.fromCompact(p.cast()),
      ]);
    }
    final providers = <ModelsDevProvider>[];
    for (final entry in json.entries) {
      final p = entry.value;
      if (p is! Map || p['models'] is! Map) continue;
      final thinking = <String>[];
      final plain = <String>[];
      for (final m in (p['models'] as Map).entries) {
        final model = m.value;
        if (model is! Map) continue;
        final id = (model['id'] is String ? model['id'] as String : '${m.key}').trim();
        if (id.isEmpty) continue;
        if (model['reasoning'] == true) {
          thinking.add(id);
        } else if (model['reasoning'] == false) {
          plain.add(id);
        }
      }
      providers.add(ModelsDevProvider(
        id: '${p['id'] ?? entry.key}',
        api: p['api'] is String ? p['api'] as String : '',
        npm: p['npm'] is String ? p['npm'] as String : '',
        thinking: thinking,
        plain: plain,
      ));
    }
    return providers.isEmpty ? null : ModelsDevCatalog(providers);
  }

  /// The form the app keeps.
  String compact() => jsonEncode({
    'compact': 1,
    'providers': [for (final p in providers) p.toCompact()],
  });

  /// The provider whose API address has the host of [baseUrl], or whose id is in that host
  /// (`api.deepseek.com` is `deepseek`).
  ModelsDevProvider? providerFor(String baseUrl) {
    final host = _host(baseUrl);
    if (host.isEmpty) return null;
    for (final p in providers) {
      if (p.api.isNotEmpty && _host(p.api) == host) return p;
    }
    final labels = host.split('.');
    for (final p in providers) {
      final id = p.id.toLowerCase();
      if (id.length >= 4 && labels.any((l) => l == id || l == id.replaceAll('-', ''))) return p;
    }
    return null;
  }

  /// Whether [modelId] thinks, as the catalog says: first at [provider], then anywhere it is listed.
  /// Null when the catalog does not know the model.
  bool? thinks(String modelId, {ModelsDevProvider? provider}) {
    final own = provider?.thinks(modelId);
    if (own != null) return own;
    var plain = false;
    for (final p in providers) {
      final t = p.thinks(modelId);
      if (t == true) return true;
      if (t == false) plain = true;
    }
    return plain ? false : null;
  }

  static String _host(String url) => (Uri.tryParse(url.trim())?.host ?? '').toLowerCase();
}

class ModelsDevProvider {
  const ModelsDevProvider({required this.id, this.api = '', this.npm = '', this.thinking = const [], this.plain = const []});

  final String id;
  final String api;
  final String npm;

  /// The ids of the models that think, and of those that do not.
  final List<String> thinking;
  final List<String> plain;

  factory ModelsDevProvider.fromCompact(Map<String, Object?> json) => ModelsDevProvider(
    id: '${json['id'] ?? ''}',
    api: json['api'] is String ? json['api']! as String : '',
    npm: json['npm'] is String ? json['npm']! as String : '',
    thinking: [for (final m in (json['t'] as List? ?? const [])) '$m'],
    plain: [for (final m in (json['p'] as List? ?? const [])) '$m'],
  );

  Map<String, Object?> toCompact() => {
    'id': id,
    if (api.isNotEmpty) 'api': api,
    if (npm.isNotEmpty) 'npm': npm,
    't': thinking,
    'p': plain,
  };

  /// Whether [modelId] thinks here: an exact id, or the same name without the maker's prefix
  /// (`deepseek-ai/DeepSeek-V3.2` and `deepseek-v3.2`). Null when it is not listed.
  bool? thinks(String modelId) {
    final want = modelId.trim().toLowerCase();
    if (want.isEmpty) return null;
    final short = want.split('/').last;
    bool? hit(String id) {
      final have = id.toLowerCase();
      if (have == want) return true;
      return have.split('/').last == short ? true : null;
    }

    for (final id in thinking) {
      if (hit(id) == true) return true;
    }
    for (final id in plain) {
      if (hit(id) == true) return false;
    }
    return null;
  }

  /// The way this provider takes the thinking settings, from its SDK package or its id; null when
  /// it is a plain OpenAI-compatible provider whose fields the catalog does not tell.
  ThinkingFormat? get format {
    final key = '$npm $id'.toLowerCase();
    if (key.contains('openrouter')) return ThinkingFormat.openRouter;
    if (key.contains('deepseek')) return ThinkingFormat.deepseekApi;
    if (key.contains('zai') || key.contains('zhipu')) return ThinkingFormat.zaiApi;
    if (npm == '@ai-sdk/openai' || id == 'openai') return ThinkingFormat.openaiEffort;
    if (key.contains('deepinfra') || key.contains('together') || key.contains('fireworks')) return ThinkingFormat.chatTemplate;
    return null;
  }
}

/// Where a guess came from, for the line that explains it.
enum ThinkingGuessSource {
  /// The provider's address is one whose request shape the app knows.
  host,

  /// The catalog models.dev knows the provider (or says the model does not think).
  catalog,

  /// The model's name (DeepSeek, GLM).
  modelName,

  /// A short request was sent in each shape and the one that came back with thinking won.
  probe,
}

/// A guess of how thinking is sent for one model.
class ThinkingGuess {
  const ThinkingGuess(this.format, this.source, {this.thinks});

  /// [ThinkingFormat.none] when the model does not think.
  final ThinkingFormat format;
  final ThinkingGuessSource source;

  /// Whether the catalog says the model thinks; null when it does not know.
  final bool? thinks;

  String get sourceLabel => switch (source) {
    ThinkingGuessSource.host => '接続先のアドレスから',
    ThinkingGuessSource.catalog => 'models.dev のカタログから',
    ThinkingGuessSource.modelName => 'モデル名から',
    ThinkingGuessSource.probe => '試しに送った結果から',
  };
}

/// Works out how thinking is sent to a model when the user has not chosen it: the provider's address,
/// then the catalog models.dev, then the model's name. When none of them tells, the user is asked to
/// choose by hand ([unknownMessage]).
abstract final class ThinkingInference {
  static const unknownMessage = '思考の送り方を自動で推定できませんでした。モデルの設定の「思考」で、送り方を手動で選んでください。';

  /// The guess for [modelId] at [baseUrl]; null when nothing tells.
  static ThinkingGuess? infer({required String baseUrl, required String modelId, ModelsDevCatalog? catalog}) {
    final provider = catalog?.providerFor(baseUrl);
    final thinks = catalog?.thinks(modelId, provider: provider);
    // a model the catalog knows not to think gets nothing, whatever the host
    if (thinks == false) return const ThinkingGuess(ThinkingFormat.none, ThinkingGuessSource.catalog, thinks: false);
    final byHost = ThinkingRequest.suggestedFormatForHost(baseUrl);
    if (byHost != null) return ThinkingGuess(byHost, ThinkingGuessSource.host, thinks: thinks);
    final byCatalog = provider?.format;
    if (byCatalog != null) return ThinkingGuess(byCatalog, ThinkingGuessSource.catalog, thinks: thinks);
    final family = ModelHints.familyOf(modelId);
    final byName = ThinkingRequest.suggestedFormat(modelId, deepseek: family == ModelFamily.deepseek, glm: family == ModelFamily.glm);
    if (byName != ThinkingFormat.none) return ThinkingGuess(byName, ThinkingGuessSource.modelName, thinks: thinks);
    return null;
  }

  /// [model] as it is sent: when the user has not chosen how thinking is sent, the guessed way.
  static ModelConfig resolve(ModelConfig model, {required String baseUrl, ModelsDevCatalog? catalog}) {
    if (model.thinking.manual || model.thinking.format != ThinkingFormat.none) return model;
    final guess = infer(baseUrl: baseUrl, modelId: model.id, catalog: catalog);
    if (guess == null || guess.format == ThinkingFormat.none) return model;
    return model.copyWith(thinking: model.thinking.copyWith(format: guess.format));
  }

  /// Whether the user has to choose by hand: the way is not chosen, nothing tells it, and the model
  /// may think (the catalog does not say it does not).
  static bool needsManual(ModelConfig model, {required String baseUrl, ModelsDevCatalog? catalog}) {
    if (model.thinking.manual || model.thinking.format != ThinkingFormat.none) return false;
    return infer(baseUrl: baseUrl, modelId: model.id, catalog: catalog) == null;
  }
}

/// What one try of [ThinkingProbe] found.
enum ThinkingProbeResult {
  /// The reply came with thinking.
  thought,

  /// The reply came, with no thinking in it.
  plain,

  /// The request was refused (an unknown field, most often) or failed.
  failed,
}

/// Finds out how a model takes thinking by sending it a short question in each way, only when the user
/// presses the button for it: every request is real and counts against the key's limits.
abstract final class ThinkingProbe {
  /// The question each try sends.
  static const question = '1+1 は？ 数字だけで答えてください。';

  /// The ways tried, [first] (the guess) first when there is one.
  static List<ThinkingFormat> candidates({ThinkingFormat? first}) => [
    if (first != null && first != ThinkingFormat.none) first,
    for (final f in const [
      ThinkingFormat.openRouter,
      ThinkingFormat.openaiEffort,
      ThinkingFormat.deepseekApi,
      ThinkingFormat.zaiApi,
      ThinkingFormat.chatTemplate,
    ])
      if (f != first) f,
  ];

  /// One try: [provider] asked [question] with the fields of [format] (thinking on).
  static Future<ThinkingProbeResult> tryOne(AiProvider provider, ThinkingFormat format, {Duration timeout = const Duration(seconds: 60)}) async {
    final stop = Completer<void>();
    final timer = Timer(timeout, () {
      if (!stop.isCompleted) stop.complete();
    });
    try {
      final request = AiRequest(
        messages: const [AiMessage(AiRole.user, text: question)],
        model: provider.modelId,
        maxTokens: 512,
        temperature: 0,
        topP: 1,
        extraBody: ThinkingRequest.fields(
          ThinkingConfig(format: format, mode: ThinkingMode.on, effort: 'low'),
          appThinking: true,
          speedAccuracy: 0.3,
        ),
        abort: stop.future,
      );
      var answered = false;
      await for (final delta in provider.stream(request)) {
        if (delta is ReasoningDelta && delta.text.trim().isNotEmpty) return ThinkingProbeResult.thought;
        if (delta is StopDelta && delta.reason == FinishReason.cancelled) return ThinkingProbeResult.failed;
        if (delta is TextDelta || delta is StopDelta) answered = true;
      }
      return answered ? ThinkingProbeResult.plain : ThinkingProbeResult.failed;
    } catch (_) {
      return ThinkingProbeResult.failed;
    } finally {
      timer.cancel();
    }
  }

  /// Tries the ways in [order] one after another and returns the first that came back with thinking;
  /// null when none did.
  static Future<ThinkingFormat?> run(
    AiProvider provider, {
    required List<ThinkingFormat> order,
    void Function(ThinkingFormat format)? onTry,
    Future<ThinkingProbeResult> Function(AiProvider provider, ThinkingFormat format)? attempt,
  }) async {
    for (final format in order) {
      onTry?.call(format);
      final result = await (attempt ?? tryOne)(provider, format);
      if (result == ThinkingProbeResult.thought) return format;
    }
    return null;
  }
}
