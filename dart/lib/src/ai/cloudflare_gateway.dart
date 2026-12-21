import 'dart:convert';

import 'model_availability.dart';
import 'model_info.dart';
import 'provider_config.dart';

/// Cloudflare AI Gateway: one OpenAI-compatible address in front of many model providers (OpenAI, Anthropic,
/// Google, xAI, Workers AI ...), paid and logged through the user's Cloudflare account.
///
/// What is used here, from Cloudflare's documentation:
/// * The REST API's chat completions: `https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1`
///   as the OpenAI base URL, a Cloudflare API token with the permission Account > Workers AI > Read in
///   `Authorization: Bearer`, and models named `author/model` (`openai/gpt-4.1`) or, for Workers AI,
///   `@cf/author/model`. Third-party models are billed through Unified Billing (credits loaded in the account).
///   https://developers.cloudflare.com/ai-gateway/usage/rest-api/
/// * The header `cf-aig-gateway-id` picks the gateway; Workers AI models need it, and `default` is the
///   gateway Cloudflare makes by itself on the first request.
///   https://developers.cloudflare.com/ai-gateway/get-started/
/// * `GET https://api.cloudflare.com/client/v4/user/tokens/verify` says whether a token is valid and active.
///   https://developers.cloudflare.com/fundamentals/api/get-started/create-token/
///
/// The REST API documents no list of models, so none is read: the user writes the model names.
///
/// When the settings are loaded, a gateway provider is split into one provider per upstream ([split]), so the
/// pickers show OpenAI, Anthropic, Workers AI ... apart. The command line splits it the same way, with the same
/// ids, so a model reference like `cloudflare-ai-gateway--openai|openai/gpt-4.1` means the same model to both.
abstract final class CloudflareGateway {
  static const label = 'Cloudflare AI Gateway';

  /// The header that names the gateway, and the gateway Cloudflare creates by itself.
  static const gatewayHeader = 'cf-aig-gateway-id';
  static const defaultGateway = 'default';

  /// Where a token is checked (the token itself; not whether it may use Workers AI).
  static final verifyUri = Uri.parse(
    'https://api.cloudflare.com/client/v4/user/tokens/verify',
  );

  /// Model names as the documentation writes them, for the hints of the screen.
  static const exampleModels = [
    'openai/gpt-4.1',
    'anthropic/claude-sonnet-4',
    'google/gemini-3-flash',
    '@cf/moonshotai/kimi-k2.6',
  ];

  static final _base = RegExp(
    r'^https://api\.cloudflare\.com/client/v4/accounts/([A-Za-z0-9]+)/ai/v1/?$',
  );

  /// The base URL of the account [accountId] (spaces around it are dropped).
  static String baseUrl(String accountId) =>
      'https://api.cloudflare.com/client/v4/accounts/${accountId.trim()}/ai/v1';

  /// Whether [accountId] can go into the address: letters and digits only (an account ID is a hex string).
  static bool isAccountId(String accountId) =>
      RegExp(r'^[A-Za-z0-9]+$').hasMatch(accountId.trim());

  /// The account ID of a base URL that is this API's, or null for any other address.
  static String? accountOf(String baseUrl) =>
      _base.firstMatch(baseUrl.trim())?.group(1);

  static bool isGateway(String baseUrl) => accountOf(baseUrl) != null;

  /// The gateway the headers name, or [defaultGateway] when they name none.
  static String gatewayOf(Map<String, String> headers) {
    for (final entry in headers.entries) {
      if (entry.key.toLowerCase() == gatewayHeader &&
          entry.value.trim().isNotEmpty)
        return entry.value.trim();
    }
    return defaultGateway;
  }

  /// [headers] with the gateway header set to [gateway] ([defaultGateway] when empty). It is always sent: Workers
  /// AI models refuse a request without it, and for the other models it only says which gateway logs the call.
  static Map<String, String> withGateway(
    Map<String, String> headers,
    String gateway,
  ) => {
    for (final entry in headers.entries)
      if (entry.key.toLowerCase() != gatewayHeader) entry.key: entry.value,
    gatewayHeader: gateway.trim().isEmpty ? defaultGateway : gateway.trim(),
  };

  /// The permissions of a Cloudflare API token, as the dashboard names them.
  static const permWorkersAiRead = 'Account > Workers AI > Read';
  static const permGatewayRead = 'Account > AI Gateway > Read';
  static const permGatewayRun = 'Account > AI Gateway > Run';

  /// Cloudflare's error codes in a refusal: `{"errors":[{"code":7028}]}` (the API) or
  /// `{"error":[{"code":2009}]}` (the gateway).
  static List<int> errorCodes(String body) {
    try {
      final decoded = jsonDecode(body);
      if (decoded is! Map) return const [];
      return [
        for (final key in const ['errors', 'error'])
          if (decoded[key] is List)
            for (final e in decoded[key] as List)
              if (e is Map && e['code'] is int) e['code'] as int,
      ];
    } catch (_) {
      return const [];
    }
  }

  /// Codes Cloudflare answers when the token is valid but lacks a permission for the request: 10000
  /// (authentication error), 7028 (not authorized for this request), 9109 (not authorized to access the
  /// resource), 2009 (the gateway refused: no AI Gateway Run).
  static const _permissionCodes = {10000, 7028, 9109, 2009};

  /// Whether Cloudflare refused [status]/[body] because the token lacks a permission.
  /// A 401 without any of Cloudflare's codes counts only when the body says nothing else: a provider behind the
  /// gateway refusing the key stored for it answers with its own error, which is not about the token.
  static bool lacksPermission(int status, String body) {
    if (status != 401 && status != 403) return false;
    final codes = errorCodes(body);
    return codes.any(_permissionCodes.contains) ||
        (status == 401 &&
            codes.isEmpty &&
            AvailabilityClassifier.providerMessage(body) == null);
  }

  /// What to tell the user when this API refused a request: which permission the token needs, when it was
  /// refused for one (a token with only an AI Gateway permission gets 401 from the chat API); empty otherwise.
  static String refusedHint(int status, [String body = '']) {
    if (errorCodes(body).contains(2009)) {
      return 'Cloudflare の API トークンに $permGatewayRun の権限がありません（Cloudflare のダッシュボードでトークンに足してください）。';
    }
    if (lacksPermission(status, body)) {
      return 'Cloudflare の API トークンに、この操作に要る権限がありません：$permWorkersAiRead が要ります（AI Gateway の権限だけでは断られます）。Cloudflare のダッシュボードでトークンに足してください。';
    }
    return '';
  }

  /// What to add when a provider behind the gateway refused the key stored for it in the gateway.
  static const storedKeyRefused =
      'ゲートウェイに保存したこのプロバイダのキーが断られました。Cloudflare のダッシュボードで、ゲートウェイの Provider keys のキーを入れ直してください。';

  /// The gateway's own address, where a provider whose key is stored in the gateway is reached.
  static const gatewayUrl = 'https://gateway.ai.cloudflare.com/v1';

  /// The header the Cloudflare token goes in there (the provider's key is the stored one, so `Authorization` is
  /// left out).
  static const keyHeader = 'cf-aig-authorization';

  /// The prefix of a custom provider's group (`custom-{slug}`), as the gateway names its path.
  static const customPrefix = 'custom-';

  /// How the gateway reaches the provider of [group] with the key stored in it: the paths of its
  /// OpenAI-compatible API and of its model list, below [gatewayBase]. Null for a provider the gateway is not
  /// known to reach that way (its models stay on the REST API).
  static ({String chat, String models})? route(String group) {
    if (group.startsWith(customPrefix) && group.length > customPrefix.length) {
      // a custom provider's address is its base URL; its OpenAI-compatible API is below /v1
      return (chat: '$group/v1', models: '$group/v1/models');
    }
    return switch (group) {
      'groq' => (chat: 'groq', models: 'groq/models'),
      'openrouter' => (chat: 'openrouter/v1', models: 'openrouter/v1/models'),
      // Gemini's OpenAI-compatible list is not reachable there; its own list is
      'google-ai-studio' => (
        chat: 'google-ai-studio/v1beta/openai',
        models: 'google-ai-studio/v1beta/models?pageSize=1000',
      ),
      'cerebras' => (chat: 'cerebras', models: 'cerebras/models'),
      _ => null,
    };
  }

  /// The gateway's own address for [account] and [gateway].
  static String gatewayBase(String account, String gateway) =>
      '$gatewayUrl/$account/$gateway';

  /// The groups of the keys stored in a gateway, each once, from the answers of the API: the stored keys and the
  /// account's custom providers (whose group is `custom-{slug}`).
  static List<String> keyGroups(Object? keys, Object? custom) {
    Iterable<String> slugs(Object? answer, String field) => [
      if (answer is Map && answer['result'] is List)
        for (final e in answer['result'] as List)
          if (e is Map && e[field] is String) e[field] as String,
    ];
    final own = slugs(custom, 'slug').toSet();
    return {
      for (final slug in slugs(keys, 'provider_slug'))
        own.contains(slug) ? '$customPrefix$slug' : slug,
    }.toList();
  }

  /// The saved models of a gateway provider that its providers no longer offer: a model of a provider reached with
  /// a stored key ([route]) whose key is gone, or whose list was read and does not have it. Others cannot be
  /// checked, so they stay.
  static Set<String> goneModels(List<ModelConfig> saved, GatewayModels found) {
    final stored = found.stored;
    if (stored == null) return const {};
    final listed = {for (final info in found.models) info.id};
    return {
      for (final model in saved)
        if (groupOf(model.id)?.$1 case final group?)
          if (route(group) != null &&
              (!stored.contains(group) ||
                  found.read.contains(group) && !listed.contains(model.id)))
            model.id,
    };
  }

  /// Said when the model list is asked for: this API has none.
  static const noModelList =
      'Cloudflare AI Gateway はモデル一覧を返しません。プロバイダの「モデル」→「追加」で、openai/gpt-4.1 や @cf/moonshotai/kimi-k2.6 のように名前を書いてください';

  /// The upstream of model [modelId] and its prefix as written: `@cf/...` is Workers AI (`workers-ai`, `@cf/`), and
  /// `author/model` is `author` in lower case (prefix `author/` as written). Null for a name without `/`: such a
  /// model stays in the gateway provider itself.
  static (String, String)? groupOf(String modelId) {
    if (modelId.startsWith(_workersPrefix))
      return (_workersGroup, _workersPrefix);
    final slash = modelId.indexOf('/');
    if (slash < 0) return null;
    final text = modelId.substring(0, slash);
    return (text.toLowerCase(), '$text/');
  }

  static const _workersGroup = 'workers-ai';
  static const _workersPrefix = '@cf/';

  /// Joins the gateway provider's id and the slug of a group into the id of the derived provider.
  static const idSeparator = '--';

  /// [group] as a part of a provider id: `a`-`z`, `0`-`9`, `_`, `.` and `-` stay, any other character becomes `-`.
  static String slug(String group) => String.fromCharCodes([
    for (final rune in group.runes) _slugKeeps(rune) ? rune : 0x2d,
  ]);

  static bool _slugKeeps(int c) =>
      (c >= 0x61 && c <= 0x7a) ||
      (c >= 0x30 && c <= 0x39) ||
      c == 0x5f ||
      c == 0x2e ||
      c == 0x2d;

  /// How a group is named on the screen; a group without a name of its own is shown as it is written.
  static String pretty(String group) => _pretty[group] ?? group;

  static const _pretty = {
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
  };

  /// The label of the provider derived for [group].
  static String derivedLabel(String group) => '${pretty(group)} · Cloudflare';

  /// Whether [config] is a gateway provider that [split] divides (a stored one, not one it made).
  static bool splits(ProviderConfig config) =>
      !config.isDerived && isGateway(config.baseUrl);

  /// The id of the provider that holds model [modelId] of [config] after [split]: the derived provider's id for a
  /// model of an upstream, else [config]'s own id.
  static String providerIdFor(ProviderConfig config, String modelId) {
    if (!splits(config)) return config.id;
    final group = groupOf(modelId);
    return group == null
        ? config.id
        : '${config.id}$idSeparator${slug(group.$1)}';
  }

  /// [providers] with every gateway provider split into one provider per upstream, for the pickers and for
  /// sending; the stored list stays as it is. A derived provider comes right after its gateway provider, in the
  /// order its first model appears there, with:
  /// * the id `{gateway id}--{slug(group)}` and the label `{pretty(group)} · Cloudflare`;
  /// * everything else copied from the gateway provider (address, headers, request fields, switches ...);
  /// * the gateway's models of that group, with their ids unchanged and, as name, the model's own name when the
  ///   user gave one, else the id without the prefix (`gpt-4.1`, `meta/llama-3.1-8b-instruct`);
  /// * the part of the gateway's catalog that is of that group (a group only the catalog has gets a provider too);
  /// * for an upstream the gateway reaches with a stored key ([route]), the gateway's own address and
  ///   [ProviderConfig.keyHeader];
  /// * [ProviderConfig.keyFrom] set to the gateway's id (it has no key of its own) and
  ///   [ProviderConfig.splitPrefix] set to the prefix of the group as its first model writes it.
  ///
  /// The gateway provider keeps only its models without a group. Any other provider is left as it is.
  static List<ProviderConfig> split(List<ProviderConfig> providers) => [
    for (final config in providers)
      if (!splits(config)) config else ..._splitOne(config),
  ];

  static List<ProviderConfig> _splitOne(ProviderConfig config) {
    final own = <ModelConfig>[];
    // group -> (prefix of its first model, its models), in the order the groups first appear
    final groups = <String, (String, List<ModelConfig>)>{};
    for (final model in config.models) {
      final group = groupOf(model.id);
      if (group == null) {
        own.add(model);
        continue;
      }
      final (name, prefix) = group;
      groups.putIfAbsent(name, () => (prefix, <ModelConfig>[])).$2.add(model);
    }
    final ownCatalog = <ModelInfo>[];
    final catalogs = <String, List<ModelInfo>>{};
    for (final info in config.catalog) {
      final group = groupOf(info.id);
      if (group == null) {
        ownCatalog.add(info);
        continue;
      }
      groups.putIfAbsent(group.$1, () => (group.$2, <ModelConfig>[]));
      catalogs.putIfAbsent(group.$1, () => []).add(info);
    }
    final account = accountOf(config.baseUrl)!;
    if (groups.isEmpty) return [config];
    return [
      config.copyWith(models: own, catalog: ownCatalog),
      for (final MapEntry(key: group, value: (prefix, models))
          in groups.entries)
        config
            .copyWith(
              models: [for (final model in models) _shown(model)],
              keyFrom: config.id,
              splitPrefix: prefix,
              label: derivedLabel(group),
              catalog: catalogs[group] ?? const [],
              // a provider the gateway reaches with its stored key goes to the gateway's own address
              baseUrl: switch (route(group)) {
                final r? =>
                  '${gatewayBase(account, gatewayOf(config.headers))}/${r.chat}',
                null => null,
              },
              keyHeader: route(group) == null ? null : keyHeader,
            )
            .withId('${config.id}$idSeparator${slug(group)}'),
    ];
  }

  /// [model] named for a derived provider: the user's own name, or the id without its prefix.
  static ModelConfig _shown(ModelConfig model) {
    final named = model.name.trim().isNotEmpty && model.name != model.id;
    if (named) return model;
    final group = groupOf(model.id);
    return model.copyWith(
      name: group == null ? model.id : model.id.substring(group.$2.length),
    );
  }

  /// [modelId] as it is stored for a model added to the derived provider [config]: with the provider's prefix
  /// in front when it lacks it. Any other provider takes the name as it is.
  static String withPrefix(ProviderConfig config, String modelId) {
    final prefix = config.splitPrefix;
    if (prefix.isEmpty ||
        modelId.toLowerCase().startsWith(prefix.toLowerCase()))
      return modelId;
    return '$prefix$modelId';
  }
}

/// What a Cloudflare gateway provider's model list was made of.
class GatewayModels {
  const GatewayModels({
    required this.models,
    required this.stored,
    required this.read,
    this.notes = const [],
  });

  /// The models, named as the gateway provider keeps them (`{group}/{model}`, `@cf/...`).
  final List<ModelInfo> models;

  /// The groups that have a key stored in the gateway; null when the keys could not be read.
  final List<String>? stored;

  /// The groups whose list was read.
  final List<String> read;

  /// What could not be listed, one line each.
  final List<String> notes;
}
