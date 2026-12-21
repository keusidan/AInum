import 'package:arce_ai/ai/cloudflare_gateway.dart';
import 'package:arce_ai/ai/model_info.dart';
import 'package:arce_ai/ai/openai_compatible.dart';
import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/services/provider_store.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

const gatewayId = 'cloudflare-ai-gateway';

ProviderConfig gateway() => ProviderConfig(
      id: gatewayId,
      label: 'Cloudflare AI Gateway',
      baseUrl: CloudflareGateway.baseUrl('0123456789abcdef0123456789abcdef'),
      models: const [
        ModelConfig(id: 'openai/gpt-4.1', name: 'openai/gpt-4.1'),
        ModelConfig(id: 'anthropic/claude-sonnet-4', name: 'anthropic/claude-sonnet-4'),
        ModelConfig(id: '@cf/meta/llama-3.1-8b-instruct', name: '@cf/meta/llama-3.1-8b-instruct'),
        ModelConfig(id: 'plain', name: 'plain'),
      ],
    );

const other = ProviderConfig(
  id: 'deepinfra',
  label: 'DeepInfra',
  baseUrl: 'https://deepinfra.example/v1',
  models: [ModelConfig(id: 'deepseek-ai/DeepSeek-V3', name: 'DeepSeek V3')],
);

Future<ProviderStore> store() async {
  SharedPreferences.setMockInitialValues({});
  final s = await ProviderStore.load();
  await s.save(gateway());
  await s.save(other);
  await s.setKey(gatewayId, 'cf-token');
  await s.setKey('deepinfra', 'di-key');
  return s;
}

void main() {
  test('保存したキーのモデルは一覧から選べて、ゲートウェイの経路で送る。提供が終わったモデルは消える', () async {
    final s = await store();
    await s.save(gateway().copyWith(autoFetchModels: false, models: [
      ...gateway().models,
      const ModelConfig(id: 'groq/old', name: 'groq/old'),
    ]));
    await s.setActiveModel('$gatewayId--groq', 'groq/old');
    expect(s.activeId, '$gatewayId--groq');
    await s.updateCatalog(
      gatewayId,
      const [ModelInfo('groq/qwen/q'), ModelInfo('custom-heabsy/m')],
      gone: {'groq/old'},
      autoFetch: true,
    );
    expect(s.providers.firstWhere((p) => p.id == gatewayId).autoFetchModels, isTrue);
    expect(s.byId(gatewayId)!.modelById('groq/old'), isNull);
    expect(s.byId(gatewayId)!.models, hasLength(4));
    expect(s.byId('$gatewayId--custom-heabsy')!.knownIds, ['custom-heabsy/m']);

    // one that is only in the list is set up in the gateway when it is chosen
    expect(await s.selectModel('$gatewayId--groq', 'groq/qwen/q'), isTrue);
    expect((s.activeId, s.activeModelId), ('$gatewayId--groq', 'groq/qwen/q'));
    expect(s.storedById(gatewayId)!.modelById('groq/qwen/q'), isNotNull);
    final built = s.build(s.active!) as OpenAiCompatibleProvider;
    expect(built.baseUrl, startsWith(CloudflareGateway.gatewayUrl));
    expect(built.wireModel(built.modelId), 'qwen/q');
    expect(built.requestHeaders[CloudflareGateway.keyHeader], 'Bearer cf-token');
    expect(built.requestHeaders.containsKey('Authorization'), isFalse);
  });

  test('編集画面の一覧は分けず、モデルを選ぶ一覧は上流ごとに分ける', () async {
    final s = await store();
    expect([for (final p in s.providers) p.id], [gatewayId, 'deepinfra']);
    expect(s.providers.first.models, hasLength(4), reason: 'the stored gateway keeps every model');
    expect([for (final p in s.expandedProviders) p.id], [
      gatewayId,
      '$gatewayId--openai',
      '$gatewayId--anthropic',
      '$gatewayId--workers-ai',
      'deepinfra',
    ]);
    expect([for (final m in s.expandedProviders.first.models) m.id], ['plain']);
    expect(s.expandedProviders[1].label, 'OpenAI · Cloudflare');
    // byId finds a derived provider for using it; the screens that edit a provider never get one
    expect(s.byId('$gatewayId--openai')!.models.single.id, 'openai/gpt-4.1');
    expect(s.byId(gatewayId)!.models, hasLength(4));
    expect(s.storedById('$gatewayId--openai'), isNull);
    expect(s.ownerOf('$gatewayId--openai'), gatewayId);
    expect(s.ownerOf('deepinfra'), 'deepinfra');
    expect(s.modelNameOf('$gatewayId--openai', 'openai/gpt-4.1'), 'gpt-4.1');
    expect(s.modelNameOf(gatewayId, 'openai/gpt-4.1'), 'openai/gpt-4.1');
  });

  test('分けたプロバイダのキーは、ゲートウェイのキー', () async {
    final s = await store();
    expect(s.keyOf('$gatewayId--openai'), 'cf-token');
    expect(s.keyOf('$gatewayId--workers-ai'), 'cf-token');
    expect(s.hasKey('$gatewayId--anthropic'), isTrue);
    expect(s.keyOf('deepinfra'), 'di-key');
    final derived = s.byId('$gatewayId--anthropic')!;
    final built = s.build(derived) as OpenAiCompatibleProvider;
    expect(built.apiKey, 'cf-token');
    expect(built.id, '$gatewayId--anthropic');
    expect(built.modelId, 'anthropic/claude-sonnet-4');
    // a key set through a derived id is the gateway's
    await s.setKey('$gatewayId--openai', 'new-token');
    expect(s.keyOf(gatewayId), 'new-token');
    expect(s.keyOf('$gatewayId--anthropic'), 'new-token');
  });

  test('分けたプロバイダのモデルを選ぶと、そのプロバイダが使用中になり、再起動しても残る', () async {
    final s = await store();
    await s.setActiveModel('$gatewayId--openai', 'openai/gpt-4.1');
    expect(s.activeId, '$gatewayId--openai');
    expect(s.activeModelId, 'openai/gpt-4.1');
    expect(s.active!.keyFrom, gatewayId);
    expect((s.buildActive() as OpenAiCompatibleProvider).apiKey, 'cf-token');

    final again = await ProviderStore.load();
    expect(again.activeId, '$gatewayId--openai');
    expect(again.activeModelId, 'openai/gpt-4.1');
  });

  test('ゲートウェイ自身の一覧から上流のモデルを選んでも、分けたプロバイダで答える', () async {
    final s = await store();
    await s.setActiveModel(gatewayId, '@cf/meta/llama-3.1-8b-instruct');
    expect(s.activeId, '$gatewayId--workers-ai');
    expect(s.activeModelId, '@cf/meta/llama-3.1-8b-instruct');
    await s.setActiveModel(gatewayId, 'plain');
    expect(s.activeId, gatewayId, reason: 'a model without an upstream stays in the gateway');
  });

  test('分けたプロバイダの保存は、ゲートウェイのモデルに書き戻す（分けたものは保存しない）', () async {
    final s = await store();
    final derived = s.byId('$gatewayId--openai')!;
    await s.save(derived.copyWith(models: [
      for (final m in derived.models) m.copyWith(prompt: 'be brief'),
      const ModelConfig(id: 'gpt-4o', name: 'gpt-4o'),
    ]));
    expect([for (final p in s.providers) p.id], containsAll([gatewayId, 'deepinfra']));
    expect(s.providers, hasLength(2));
    final stored = s.storedById(gatewayId)!;
    final changed = stored.modelById('openai/gpt-4.1')!;
    expect(changed.prompt, 'be brief');
    expect(changed.name, 'openai/gpt-4.1', reason: 'the shorter name is only shown');
    expect(stored.modelById('openai/gpt-4o')!.name, 'openai/gpt-4o', reason: 'a new model gets the prefix');
    expect([for (final m in s.byId('$gatewayId--openai')!.models) m.id], ['openai/gpt-4.1', 'openai/gpt-4o']);
  });

  test('ゲートウェイを消すと、分けたプロバイダも使用中でなくなる', () async {
    final s = await store();
    await s.setActiveModel('$gatewayId--anthropic', 'anthropic/claude-sonnet-4');
    await s.remove(gatewayId);
    expect(s.isCloud, isFalse);
    expect(s.byId('$gatewayId--anthropic'), isNull);
    expect([for (final p in s.expandedProviders) p.id], ['deepinfra']);
  });
}
