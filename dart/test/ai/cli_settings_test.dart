import 'dart:convert';
import 'dart:io';
import 'dart:isolate';

import 'package:arce_ai_base/src/ai/cli_settings.dart';
import 'package:arce_ai_base/src/ai/fallback.dart';
import 'package:arce_ai_base/src/ai/provider_config.dart';
import 'package:arce_ai_base/src/ai/thinking_config.dart';
import 'package:path/path.dart' as p;
import 'package:test/test.dart';
import 'package:toml/toml.dart';

Map<String, Object?> _vector() {
  final pkgUri = Isolate.resolvePackageUriSync(
    Uri.parse('package:arce_ai_base/arce_ai_base.dart'),
  );
  final candidates = <String>[
    if (pkgUri != null && pkgUri.scheme == 'file')
      p.normalize(p.join(p.dirname(pkgUri.toFilePath()), '..', '..', 'spec')),
    p.join(Directory.current.path, 'spec'),
    p.join(Directory.current.parent.path, 'spec'),
  ];
  for (final dir in candidates) {
    final file = File(p.join(dir, 'vectors', 'cli_settings_shared.json'));
    if (file.existsSync()) {
      return jsonDecode(file.readAsStringSync()) as Map<String, Object?>;
    }
  }
  throw StateError('spec/vectors/cli_settings_shared.json not found');
}

/// The vector's expected provider (the command line's shape) against the app's mapped one.
void _expectProvider(ProviderConfig got, Map<String, Object?> want) {
  final id = want['id'] as String;
  final name = want['name'] as String;
  expect(got.id, id);
  expect(got.label, name.isEmpty ? id : name, reason: 'name: $id');
  expect(got.baseUrl, want['base_url']);
  expect(got.headers, want['headers']);
  expect(got.body, want['extra_body']);
  expect(got.supportsTools, want['supports_tools']);
  expect(got.promptCache, want['prompt_cache']);
  expect(got.promptCacheField, want['prompt_cache_field']);
  final models = want['models'] as List;
  expect(got.models.length, models.length);
  final style = CliSettings.toolStyleOf(want['tool_mode']);
  for (var i = 0; i < models.length; i++) {
    final m = models[i] as Map<String, Object?>;
    final model = got.models[i];
    final modelName = m['name'] as String;
    expect(model.id, m['id']);
    expect(model.name, modelName.isEmpty ? m['id'] : modelName);
    int? positive(Object? v) => v is int && v > 0 ? v : null;
    expect(model.contextTokens, positive(m['context_tokens']));
    expect(model.maxOutputTokens, positive(m['max_output_tokens']));
    expect(model.param('temperature'), (m['temperature'] as num?)?.toDouble());
    expect(model.param('topP'), (m['top_p'] as num?)?.toDouble());
    expect(model.intParam('maxTokens'), m['max_tokens']);
    expect(model.prompt, m['prompt']);
    expect(model.toolStyle, style);
    final t = m['thinking'] as Map<String, Object?>;
    expect(model.thinking.format, CliSettings.thinkingFormatOf(t['format']));
    expect(CliSettings.thinkingFormatWord(model.thinking.format), t['format']);
    expect(CliSettings.thinkingSwitchWord(model.thinking.mode), t['switch']);
    expect(model.thinking.effort, t['effort']);
    expect(model.thinking.clearThinking, t['clear_thinking']);
  }
}

void _expectShared(CliSettings settings, Map<String, Object?> expected) {
  expect(settings.model, expected['model']);
  expect(settings.fallbackEnabled, expected['fallback_enabled']);
  final rules = settings.fallback!;
  final want = expected['fallback'] as List;
  expect(rules.length, want.length);
  for (var i = 0; i < want.length; i++) {
    final w = want[i] as Map<String, Object?>;
    expect(rules[i].from, w['from']);
    expect(rules[i].targets, w['targets']);
    expect(rules[i].statuses, (w['statuses'] as List).cast<int>().toSet());
  }
  final providers = settings.providers()!;
  final wantProviders = expected['providers'] as List;
  expect(providers.length, wantProviders.length);
  for (var i = 0; i < wantProviders.length; i++) {
    _expectProvider(providers[i], wantProviders[i] as Map<String, Object?>);
  }
}

void main() {
  final vector = _vector();
  final expected = vector['expected'] as Map<String, Object?>;

  group('the vector shared with the command line', () {
    test('its TOML maps to the same values the command line reads', () {
      _expectShared(CliSettings.parse(vector['toml'] as String), expected);
    });

    test('the layout the app writes reads the same', () {
      _expectShared(
        CliSettings.parse(vector['toml_app_order'] as String),
        expected,
      );
    });

    test('written back unchanged, every key and every field only the command line has stays', () {
      final settings = CliSettings.parse(vector['toml'] as String);
      settings.setProviders(settings.providers()!);
      settings.fallback = settings.fallback;
      final text = settings.encode();
      final again = TomlDocument.parse(text).toMap();
      final original = TomlDocument.parse(vector['toml'] as String).toMap();
      for (final key in (expected['untouched'] as Map).keys) {
        expect(again[key], original[key], reason: key as String);
      }
      final router = (again['providers'] as List).first as Map;
      expect(router['api_key_env'], 'ROUTER_TEST_KEY');
      expect(router['stream_usage'], false);
      expect(router['tool_mode'], 'native');
      // and the shared keys still read as the command line expects
      _expectShared(CliSettings.parse(text), expected);
    });
  });

  group('CliSettings', () {
    test('a file that is not TOML, or a shared key of the wrong type, is refused', () {
      expect(() => CliSettings.parse('providers = ['), throwsA(isA<CliSettingsFormatException>()));
      expect(() => CliSettings.parse('providers = "x"'), throwsA(isA<CliSettingsFormatException>()));
      expect(() => CliSettings.parse('model = 3'), throwsA(isA<CliSettingsFormatException>()));
      expect(() => CliSettings.parse('fallback_enabled = "yes"'), throwsA(isA<CliSettingsFormatException>()));
      expect(CliSettings.parse('').hasProviders, isFalse);
      expect(CliSettings.parse('').providers(), isNull);
      expect(CliSettings.parse('providers = []').providers(), isEmpty);
    });

    test('fields only the app has come from its own saved provider, by id', () {
      final settings = CliSettings.parse(vector['toml'] as String);
      final saved = ProviderConfig(
        id: 'router',
        label: 'old name',
        baseUrl: 'https://old.example/v1',
        api: ProviderApi.responses,
        background: true,
        autoFetchModels: false,
        catalogAt: 42,
        models: const [
          ModelConfig(
            id: 'vendor/model-a',
            name: 'old',
            params: {'temperature': 0.1, 'presence_penalty': 0.5},
            vision: true,
            serviceTier: 'flex',
            thinking: ThinkingConfig(replay: ReasoningReplay.never),
            toolStyle: ToolStyle.text,
          ),
        ],
      );
      final router = settings.providers(base: [saved])!.first;
      expect(router.label, 'Router', reason: 'the file wins for a shared field');
      expect(router.baseUrl, 'https://router.example/v1');
      expect((router.api, router.background, router.autoFetchModels, router.catalogAt), (ProviderApi.responses, true, false, 42));
      final a = router.modelById('vendor/model-a')!;
      expect(a.param('temperature'), 0.7);
      expect(a.param('presence_penalty'), 0.5);
      expect((a.vision, a.serviceTier, a.thinking.replay), (true, 'flex', ReasoningReplay.never));
      expect(a.toolStyle, ToolStyle.native, reason: "one model only: the file's tool_mode");
      final b = router.modelById('vendor/model-b')!;
      expect((b.vision, b.serviceTier), (null, ''));
    });

    test("models whose tool styles differ keep their own; models that agree follow the file's tool_mode", () {
      final settings = CliSettings.parse(vector['toml'] as String);
      const mixed = ProviderConfig(
        id: 'router',
        label: 'Router',
        baseUrl: 'https://router.example/v1',
        models: [
          ModelConfig(id: 'vendor/model-a', name: 'a', toolStyle: ToolStyle.text),
          ModelConfig(id: 'vendor/model-b', name: 'b'),
        ],
      );
      final read = settings.providers(base: [mixed])!.first;
      expect(read.models.map((m) => m.toolStyle), [ToolStyle.text, ToolStyle.auto]);

      // writing mixed styles leaves the file's word alone; agreeing ones become it
      settings.upsertProvider(mixed);
      expect(TomlDocument.parse(settings.encode()).toMap()['providers'][0]['tool_mode'], 'native');
      settings.upsertProvider(mixed.copyWith(models: [
        for (final m in mixed.models) m.copyWith(toolStyle: ToolStyle.text),
      ]));
      expect(TomlDocument.parse(settings.encode()).toMap()['providers'][0]['tool_mode'], 'text');
    });

    test('a new provider is written in the command line shape, numbers with their own types', () {
      final settings = CliSettings.empty();
      settings.upsertProvider(
        const ProviderConfig(
          id: 'p',
          label: 'P',
          baseUrl: 'https://p.example/v1',
          headers: {'X-Title': 'app'},
          body: {'reasoning': {'effort': 'low'}, 'drop': null},
          models: [
            ModelConfig(
              id: 'm',
              name: 'M',
              params: {'temperature': 1, 'topP': 0.9, 'maxTokens': 2048.4},
              contextTokens: 8192,
              thinking: ThinkingConfig(format: ThinkingFormat.deepseekApi, mode: ThinkingMode.off, effort: 'max', clearThinking: false),
            ),
          ],
        ),
      );
      settings.model = 'p|m';
      settings.fallbackEnabled = true;
      settings.fallback = [const FallbackRule(from: 'p|m', targets: ['q|n'], statuses: {500, 429})];
      final doc = TomlDocument.parse(settings.encode()).toMap();
      expect(doc['model'], 'p|m');
      expect(doc['fallback_enabled'], true);
      expect(doc['fallback'], [
        {'from': 'p|m', 'targets': ['q|n'], 'statuses': [429, 500]},
      ]);
      final p = (doc['providers'] as List).single as Map;
      expect(p['name'], 'P');
      expect(p['base_url'], 'https://p.example/v1');
      expect(p['headers'], {'X-Title': 'app'});
      expect(p['extra_body'], {'reasoning': {'effort': 'low'}}, reason: 'TOML has no null');
      expect(p['tool_mode'], 'auto');
      expect(p.containsKey('api_key_env'), isFalse, reason: "the command line's default");
      final m = (p['models'] as List).single as Map;
      expect(m['temperature'], isA<double>());
      expect(m['temperature'], 1.0);
      expect(m['top_p'], 0.9);
      expect(m['max_tokens'], 2048);
      expect(m['max_tokens'], isA<int>());
      expect(m['context_tokens'], 8192);
      expect(m.containsKey('max_output_tokens'), isFalse);
      expect(m['thinking'], {'format': 'deepseek', 'switch': 'off', 'effort': 'max', 'clear_thinking': false});
    });

    test('a model without thinking settings gets no thinking table; a name equal to the id is not written', () {
      final settings = CliSettings.empty()
        ..upsertProvider(const ProviderConfig(id: 'p', label: 'p', baseUrl: 'https://p.example/v1', models: [ModelConfig(id: 'm', name: 'm')]));
      final p = (TomlDocument.parse(settings.encode()).toMap()['providers'] as List).single as Map;
      expect(p.containsKey('name'), isFalse);
      final m = (p['models'] as List).single as Map;
      expect(m.containsKey('thinking'), isFalse);
      expect(m.containsKey('name'), isFalse);
      // and it reads back with the id as its name
      expect(CliSettings.parse(settings.encode()).providers()!.single.label, 'p');
    });

    test('upsert keeps the place in the file, remove takes the provider out, other providers are not touched', () {
      final settings = CliSettings.parse(vector['toml'] as String);
      final router = settings.providers()!.first;
      settings.upsertProvider(router.copyWith(label: 'Renamed'));
      settings.upsertProvider(const ProviderConfig(id: 'new', label: 'New', baseUrl: 'https://new.example/v1'));
      expect(settings.providerIds, ['router', 'local-llm', 'new']);
      expect(settings.providers()!.first.label, 'Renamed');
      settings.removeProvider('local-llm');
      expect(settings.providerIds, ['router', 'new']);
      final doc = TomlDocument.parse(settings.encode()).toMap();
      expect(((doc['providers'] as List).first as Map)['api_key_env'], 'ROUTER_TEST_KEY');
    });

    test('removing a provider clears the default model that names it, and no other', () {
      for (final (model, cleared) in const [
        ('cf|m', true),
        ('cf--custom-heabsy|custom-heabsy/m', true),
        ('cf--own|m', false),
        ('cfx|m', false),
        ('other|m', false),
      ]) {
        final settings = CliSettings.parse('''
model = "$model"

[[providers]]
id = "cf"
base_url = "https://x.example/v1"

[[providers]]
id = "cf--own"
base_url = "https://y.example/v1"
''');
        settings.removeProvider('cf');
        expect(settings.model, cleared ? isNull : model, reason: model);
        expect(settings.providerIds, ['cf--own']);
      }
    });

    test("a provider without an id or a base URL, or with the device model's id, is not taken", () {
      final settings = CliSettings.parse('''
[[providers]]
id = "local"
base_url = "https://x.example/v1"

[[providers]]
id = "nourl"

[[providers]]
base_url = "https://y.example/v1"

[[providers]]
id = "ok"
base_url = "https://ok.example/v1"
''');
      expect(settings.providers()!.map((p) => p.id), ['ok']);
    });

    test("the device model's local API is written as its own table and not listed by the app", () {
      final settings = CliSettings.parse('''
[[providers]]
id = "ok"
base_url = "https://ok.example/v1"
''');
      final table = {
        'id': CliSettings.deviceApiId,
        'name': 'On-device model',
        'base_url': 'http://127.0.0.1:4100/v1',
        'tool_mode': 'native',
        'prompt_cache_field': 'prompt_cache_key',
        'models': [
          {'id': 'device', 'context_tokens': 8192, 'thinking': {'format': 'chat_template', 'switch': 'auto'}},
        ],
      };
      settings.upsertProviderTable(table);
      expect(settings.providerIds, ['ok', 'device']);
      expect(settings.providers()!.map((p) => p.id), ['ok']);
      // a new address replaces the table where it stands
      settings.upsertProviderTable({...table, 'base_url': 'http://127.0.0.1:4200/v1'});
      final doc = TomlDocument.parse(settings.encode()).toMap();
      final tables = doc['providers'] as List;
      expect(tables.length, 2);
      expect((tables[1] as Map)['base_url'], 'http://127.0.0.1:4200/v1');
      expect((((tables[1] as Map)['models'] as List).first as Map)['context_tokens'], 8192);
      expect(settings.providerTable('device')!['prompt_cache_field'], 'prompt_cache_key');
    });

    test('a shared parameter removed in the app is removed from the file too', () {
      final settings = CliSettings.parse(vector['toml'] as String);
      final router = settings.providers()!.first;
      final a = router.models.first;
      settings.upsertProvider(router.copyWith(models: [
        a.copyWith(params: const {}).withLimits(),
        ...router.models.skip(1),
      ]));
      final m = ((TomlDocument.parse(settings.encode()).toMap()['providers'] as List).first as Map)['models'][0] as Map;
      for (final key in ['temperature', 'top_p', 'max_tokens', 'context_tokens', 'max_output_tokens']) {
        expect(m.containsKey(key), isFalse, reason: key);
      }
    });
  });
}
