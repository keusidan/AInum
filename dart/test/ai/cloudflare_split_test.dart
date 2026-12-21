import 'dart:convert';

import 'package:arce_ai_base/src/ai/cloudflare_gateway.dart';
import 'package:arce_ai_base/src/ai/model_info.dart';
import 'package:arce_ai_base/src/ai/model_tree.dart';
import 'package:arce_ai_base/src/ai/openai_compatible.dart';
import 'package:arce_ai_base/src/ai/provider.dart';
import 'package:arce_ai_base/src/ai/provider_config.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:test/test.dart';

const account = '0123456789abcdef0123456789abcdef';

ModelConfig m(String id, [String? name]) =>
    ModelConfig(id: id, name: name ?? id);

ProviderConfig gateway(
  List<ModelConfig> models, {
  String id = 'cloudflare-ai-gateway',
}) => ProviderConfig(
  id: id,
  label: 'Cloudflare AI Gateway',
  baseUrl: CloudflareGateway.baseUrl(account),
  models: models,
  headers: const {'cf-aig-gateway-id': 'mine'},
  body: const {'x': 1},
  supportsTools: false,
  promptCache: true,
  autoFetchModels: false,
);

void main() {
  group('providers whose key is stored in the gateway', () {
    const rest = 'https://api.cloudflare.com/client/v4/accounts/abc123/ai/v1';
    const gw = 'https://gateway.ai.cloudflare.com/v1/abc123/mine';
    ProviderConfig stored({
      List<String> models = const [],
      List<String> catalog = const [],
    }) => ProviderConfig(
      id: 'cf',
      label: 'CF',
      baseUrl: rest,
      headers: const {'cf-aig-gateway-id': 'mine'},
      models: [for (final id in models) ModelConfig(id: id, name: id)],
      catalog: [for (final id in catalog) ModelInfo(id)],
    );

    test('are offered from the list and sent to their own path', () async {
      final list = CloudflareGateway.split([
        stored(
          models: ['openai/gpt-5'],
          catalog: ['custom-heabsy/qwen/q', 'groq/a', '@cf/x/y'],
        ),
      ]);
      ProviderConfig of(String id) => list.firstWhere((p) => p.id == id);
      final heabsy = of('cf--custom-heabsy');
      expect(heabsy.baseUrl, '$gw/custom-heabsy/v1');
      expect(heabsy.knownIds, ['custom-heabsy/qwen/q']);
      expect(ModelTrees.shownName(heabsy, 'custom-heabsy/qwen/q'), 'qwen/q');
      expect(of('cf--groq').baseUrl, '$gw/groq');
      for (final id in ['cf--openai', 'cf--workers-ai']) {
        expect(of(id).baseUrl, rest);
        expect(of(id).keyHeader, isEmpty);
      }
      expect(list.first.catalog, isEmpty);

      late http.Request sent;
      final provider = OpenAiCompatibleProvider(
        id: heabsy.id,
        label: heabsy.label,
        baseUrl: heabsy.baseUrl,
        model: 'custom-heabsy/qwen/q',
        apiKey: 'token',
        keyHeader: heabsy.keyHeader,
        modelPrefix: heabsy.splitPrefix,
        client: MockClient((request) async {
          sent = request;
          return http.Response('data: [DONE]\n\n', 200);
        }),
      );
      await provider
          .stream(
            const AiRequest(
              model: '',
              messages: [AiMessage(AiRole.user, text: 'hi')],
            ),
          )
          .toList();
      expect('${sent.url}', '$gw/custom-heabsy/v1/chat/completions');
      expect(jsonDecode(sent.body)['model'], 'qwen/q');
      expect(sent.headers['cf-aig-authorization'], 'Bearer token');
      expect(sent.headers.containsKey('Authorization'), isFalse);
    });

    OpenAiCompatibleProvider gateway({required int keysStatus}) =>
        OpenAiCompatibleProvider(
          id: 'cf',
          label: 'CF',
          baseUrl: rest,
          model: '',
          apiKey: 'token',
          headers: const {'cf-aig-gateway-id': 'mine'},
          client: MockClient((request) async {
            final url = '${request.url}';
            if (url.contains('/models/search'))
              return http.Response('{"data":[{"id":"@cf/x/y"}]}', 200);
            if (url.contains('/provider_configs'))
              return keysStatus == 200
                  ? http.Response(
                      '{"result":[{"provider_slug":"heabsy"},{"provider_slug":"google-ai-studio"},{"provider_slug":"google-ai-studio"},{"provider_slug":"cerebras"},{"provider_slug":"typesafe"}]}',
                      200,
                    )
                  : http.Response('{"errors":[{"code":7028}]}', keysStatus);
            if (url.contains('/custom-providers'))
              return http.Response('{"result":[{"slug":"heabsy"}]}', 200);
            expect(request.headers['cf-aig-authorization'], 'Bearer token');
            expect(request.headers.containsKey('Authorization'), isFalse);
            if (url == '$gw/custom-heabsy/v1/models')
              return http.Response('{"data":[{"id":"qwen/q"}]}', 200);
            if (url.startsWith('$gw/google-ai-studio/v1beta/models'))
              return http.Response('{"models":[{"name":"models/g"}]}', 200);
            return http.Response('{"message":"Wrong API Key"}', 401);
          }),
        );

    test('are listed, and the models that are gone are named', () async {
      final found = await gateway(keysStatus: 200).fetchGatewayModels();
      expect(
        [for (final m in found.models) m.id],
        ['@cf/x/y', 'custom-heabsy/qwen/q', 'google-ai-studio/g'],
      );
      expect(found.notes, hasLength(2));
      expect(
        found.notes,
        contains('Cerebras：${CloudflareGateway.storedKeyRefused}'),
      );
      final saved = stored(
        models: [
          'custom-heabsy/old',
          'custom-heabsy/qwen/q',
          'groq/no-key',
          'cerebras/unread',
          'openai/gpt-5',
          '@cf/old',
        ],
      ).models;
      expect(CloudflareGateway.goneModels(saved, found), {
        'custom-heabsy/old',
        'groq/no-key',
      });
    });

    test(
      'a token that cannot read the keys says so and removes nothing',
      () async {
        final found = await gateway(keysStatus: 403).fetchGatewayModels();
        expect(found.notes.single, contains(CloudflareGateway.permGatewayRead));
        expect(
          CloudflareGateway.goneModels(
            stored(models: ['groq/a']).models,
            found,
          ),
          isEmpty,
        );
      },
    );
  });

  group('the split of a gateway provider', () {
    test('one provider per upstream, right after the gateway, in the order the groups first appear', () {
      final other = const ProviderConfig(
        id: 'openai',
        label: 'OpenAI',
        baseUrl: 'https://api.openai.com/v1',
        models: [ModelConfig(id: 'gpt-4o', name: 'gpt-4o')],
      );
      final out = CloudflareGateway.split([
        gateway([
          m('anthropic/claude-sonnet-4'),
          m('openai/gpt-4.1'),
          m('@cf/meta/llama-3.1-8b-instruct'),
          m('anthropic/claude-opus-4'),
          m('plain-model'),
        ]),
        other,
      ]);
      expect(
        [for (final p in out) p.id],
        [
          'cloudflare-ai-gateway',
          'cloudflare-ai-gateway--anthropic',
          'cloudflare-ai-gateway--openai',
          'cloudflare-ai-gateway--workers-ai',
          'openai',
        ],
      );
      expect(
        [for (final p in out) p.label],
        [
          'Cloudflare AI Gateway',
          'Anthropic · Cloudflare',
          'OpenAI · Cloudflare',
          'Workers AI · Cloudflare',
          'OpenAI',
        ],
      );
      // the gateway keeps only the models without a group
      expect([for (final model in out[0].models) model.id], ['plain-model']);
      expect(
        [for (final model in out[1].models) model.id],
        ['anthropic/claude-sonnet-4', 'anthropic/claude-opus-4'],
      );
      expect([for (final model in out[2].models) model.id], ['openai/gpt-4.1']);
      // a provider that is not a gateway is the same object
      expect(identical(out[4], other), isTrue);
    });

    test(
      'the derived providers use the gateway key and copy every other field',
      () {
        final out = CloudflareGateway.split([
          gateway([m('openai/gpt-4.1')]),
        ]);
        final parent = out[0];
        final openai = out[1];
        expect(parent.keyFrom, isEmpty);
        expect(parent.isDerived, isFalse);
        expect(openai.keyFrom, 'cloudflare-ai-gateway');
        expect(openai.isDerived, isTrue);
        expect(openai.ownerId, 'cloudflare-ai-gateway');
        expect(openai.splitPrefix, 'openai/');
        expect(openai.baseUrl, parent.baseUrl);
        expect(openai.headers, {'cf-aig-gateway-id': 'mine'});
        expect(openai.body, {'x': 1});
        expect(openai.supportsTools, isFalse);
        expect(openai.promptCache, isTrue);
        expect(openai.autoFetchModels, isFalse);
        expect(openai.api, parent.api);
        // nothing of the split goes to the settings
        expect(openai.toJson().containsKey('keyFrom'), isFalse);
        expect(openai.toJson().containsKey('splitPrefix'), isFalse);
        // a gateway with no model left is still there: it holds the key
        expect(parent.models, isEmpty);
      },
    );

    test('model ids stay; the name is the user\'s own, else the id without the prefix', () {
      final out = CloudflareGateway.split([
        gateway([
          m('openai/gpt-4.1'),
          m('openai/gpt-4o-mini', 'My mini'),
          m('@cf/meta/llama-3.1-8b-instruct'),
          m('@cf/moonshotai/kimi-k2.6', ''),
        ]),
      ]);
      final openai = out[1];
      final workers = out[2];
      expect(
        [for (final model in openai.models) model.id],
        ['openai/gpt-4.1', 'openai/gpt-4o-mini'],
      );
      expect(
        [for (final model in openai.models) model.name],
        ['gpt-4.1', 'My mini'],
      );
      expect(workers.id, 'cloudflare-ai-gateway--workers-ai');
      expect(workers.splitPrefix, '@cf/');
      expect(
        [for (final model in workers.models) model.id],
        ['@cf/meta/llama-3.1-8b-instruct', '@cf/moonshotai/kimi-k2.6'],
      );
      expect(
        [for (final model in workers.models) model.name],
        ['meta/llama-3.1-8b-instruct', 'moonshotai/kimi-k2.6'],
      );
    });

    test('a group is the text before the first slash in lower case; the id takes its slug', () {
      final out = CloudflareGateway.split([
        gateway([
          m('OpenAI/gpt-4.1'),
          m('openai/gpt-4o'),
          m('google-ai-studio/gemini-2.5-flash'),
          m('Grok/grok-4'),
          m('some vendor+x/model/with/slashes'),
        ]),
      ]);
      expect(
        [for (final p in out.skip(1)) p.id],
        [
          'cloudflare-ai-gateway--openai',
          'cloudflare-ai-gateway--google-ai-studio',
          'cloudflare-ai-gateway--grok',
          'cloudflare-ai-gateway--some-vendor-x',
        ],
      );
      expect(
        [for (final p in out.skip(1)) p.label],
        [
          'OpenAI · Cloudflare',
          'Google AI Studio · Cloudflare',
          'xAI · Cloudflare',
          'some vendor+x · Cloudflare',
        ],
      );
      final openai = out[1];
      // both spellings are one group; the prefix is the first model's as written
      expect(
        [for (final model in openai.models) model.id],
        ['OpenAI/gpt-4.1', 'openai/gpt-4o'],
      );
      expect(
        [for (final model in openai.models) model.name],
        ['gpt-4.1', 'gpt-4o'],
      );
      expect(openai.splitPrefix, 'OpenAI/');
      expect(out[4].models.single.name, 'model/with/slashes');
    });

    test('every pretty name the spec lists', () {
      const names = {
        'openai': 'OpenAI',
        'anthropic': 'Anthropic',
        'google': 'Google',
        'google-ai-studio': 'Google AI Studio',
        'google-vertex-ai': 'Google Vertex AI',
        'xai': 'xAI',
        'grok': 'xAI',
        'workers-ai': 'Workers AI',
        'mistral': 'Mistral',
        'deepseek': 'DeepSeek',
        'groq': 'Groq',
        'perplexity': 'Perplexity',
        'cohere': 'Cohere',
        'cerebras': 'Cerebras',
        'openrouter': 'OpenRouter',
        'moonshotai': 'moonshotai',
      };
      for (final entry in names.entries) {
        expect(CloudflareGateway.pretty(entry.key), entry.value);
        expect(
          CloudflareGateway.derivedLabel(entry.key),
          '${entry.value} · Cloudflare',
        );
      }
      expect(CloudflareGateway.slug('a.b_c-9'), 'a.b_c-9');
      expect(CloudflareGateway.slug('ab c+日'), 'ab-c--');
    });

    test('a gateway whose models have no group, and other providers, are untouched', () {
      final plain = gateway([m('plain-model')]);
      final elsewhere = ProviderConfig(
        id: 'groq',
        label: 'Groq',
        baseUrl: 'https://api.groq.com/openai/v1',
        models: [m('openai/gpt-oss-120b')],
      );
      final out = CloudflareGateway.split([plain, elsewhere]);
      expect(out, hasLength(2));
      expect(identical(out[0], plain), isTrue);
      expect(identical(out[1], elsewhere), isTrue);
      expect(CloudflareGateway.split(const []), isEmpty);
    });

    test('a derived provider is not split again', () {
      final once = CloudflareGateway.split([
        gateway([m('openai/gpt-4.1'), m('anthropic/claude-sonnet-4')]),
      ]);
      final twice = CloudflareGateway.split(once);
      expect([for (final p in twice) p.id], [for (final p in once) p.id]);
    });

    test('the provider that holds a model after the split, and the prefix of a model added to it', () {
      final parent = gateway([m('openai/gpt-4.1')]);
      expect(
        CloudflareGateway.providerIdFor(parent, 'openai/gpt-4.1'),
        'cloudflare-ai-gateway--openai',
      );
      expect(
        CloudflareGateway.providerIdFor(parent, '@cf/meta/llama'),
        'cloudflare-ai-gateway--workers-ai',
      );
      expect(
        CloudflareGateway.providerIdFor(parent, 'plain'),
        'cloudflare-ai-gateway',
      );
      final other = ProviderConfig(
        id: 'groq',
        label: 'Groq',
        baseUrl: 'https://api.groq.com/openai/v1',
      );
      expect(
        CloudflareGateway.providerIdFor(other, 'openai/gpt-oss-120b'),
        'groq',
      );
      final openai = CloudflareGateway.split([parent])[1];
      expect(CloudflareGateway.withPrefix(openai, 'gpt-4o'), 'openai/gpt-4o');
      expect(
        CloudflareGateway.withPrefix(openai, 'openai/gpt-4o'),
        'openai/gpt-4o',
      );
      expect(CloudflareGateway.withPrefix(parent, 'gpt-4o'), 'gpt-4o');
    });
  });

  test('the pickers show a derived provider\'s models by their names, and pick them by their ids', () {
    final out = CloudflareGateway.split([
      gateway([m('openai/gpt-4.1'), m('openai/gpt-4o', 'Omni')]),
    ]);
    final tree = ModelTrees.forPicker(
      out,
      recent: const ['cloudflare-ai-gateway--openai|openai/gpt-4.1'],
    );
    final recent = tree.nodes
        .firstWhere((n) => n.key == 'recent')
        .leaves
        .single;
    expect(recent.key, 'cloudflare-ai-gateway--openai|openai/gpt-4.1');
    expect(recent.title, 'OpenAI · Cloudflare · gpt-4.1');
    final node = tree.nodes.firstWhere(
      (n) => n.key == 'p:cloudflare-ai-gateway--openai',
    );
    expect(node.label, 'OpenAI · Cloudflare');
    expect(
      [for (final leaf in node.leaves) leaf.key],
      [
        'cloudflare-ai-gateway--openai|openai/gpt-4.1',
        'cloudflare-ai-gateway--openai|openai/gpt-4o',
      ],
    );
    expect([for (final leaf in node.leaves) leaf.title], ['gpt-4.1', 'Omni']);
    // the gateway has no model left, so it is not offered
    expect(tree.nodes.any((n) => n.key == 'p:cloudflare-ai-gateway'), isFalse);
  });
}
