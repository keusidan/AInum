import 'package:toml/toml.dart';

import 'fallback.dart';
import 'provider_config.dart';
import 'thinking_config.dart';

/// The command line's settings file (`settings.toml`) could not be read as TOML, or one of the
/// shared keys has a shape the command line itself would refuse. The file is then left as it is.
class CliSettingsFormatException implements Exception {
  const CliSettingsFormatException(this.message);

  final String message;

  @override
  String toString() => 'CliSettingsFormatException: $message';
}

/// The model settings the app shares with the command line, inside the command line's own
/// settings file.
///
/// Four keys are shared: `model` (`provider|model`), `providers`, `fallback_enabled` and `fallback`.
/// The file is the source of truth for them; every other key belongs to the command line and is
/// written back exactly as it was read. A provider (and a model) that is already in the file keeps
/// the fields that only the command line has (`api_key_env`, `stream_usage`, …): writing starts
/// from the file's own table and replaces only the fields both sides know.
///
/// Fields that only the app has are not stored here (the command line rewrites `providers` from
/// its own types, so it would drop them); [providers] takes them from the app's saved list instead,
/// by provider id and model id.
class CliSettings {
  CliSettings._(this._doc);

  /// A file with nothing in it yet.
  factory CliSettings.empty() => CliSettings._(<String, dynamic>{});

  /// Reads [text]; throws a [CliSettingsFormatException] when it is not TOML, or when a shared key
  /// has the wrong type (a list that is not a list, …).
  factory CliSettings.parse(String text) {
    final Map<String, dynamic> doc;
    try {
      doc = TomlDocument.parse(text).toMap();
    } on TomlException catch (e) {
      throw CliSettingsFormatException(e.message);
    } catch (e) {
      throw CliSettingsFormatException('$e');
    }
    void expect(String key, bool Function(Object? v) ok, String what) {
      if (doc.containsKey(key) && !ok(doc[key])) {
        throw CliSettingsFormatException('$key must be $what');
      }
    }

    expect('model', (v) => v is String, 'a string');
    expect('fallback_enabled', (v) => v is bool, 'true or false');
    expect(
      'providers',
      (v) => v is List && v.every((e) => e is Map),
      'a list of tables',
    );
    expect(
      'fallback',
      (v) => v is List && v.every((e) => e is Map),
      'a list of tables',
    );
    return CliSettings._(doc);
  }

  final Map<String, dynamic> _doc;

  /// The provider id of the on-device model: never a provider of the file.
  static const _localId = ProviderList.localId;

  /// The provider id of the app's own local API for the device model (the Android app writes its table
  /// for the command line; the app itself reaches the device model directly, so it does not list it).
  static const deviceApiId = 'device';

  // ---------------------------------------------------------------------------------------------
  // Reading
  // ---------------------------------------------------------------------------------------------

  /// `provider|model` in use, or null when the file does not say.
  String? get model => _doc['model'] as String?;

  /// Whether the fallback rules are used; null when the file does not say (the command line's
  /// default is true).
  bool? get fallbackEnabled => _doc['fallback_enabled'] as bool?;

  /// The fallback rules, or null when the file has none. A rule without a usable target is left
  /// out (as the app's own list does).
  List<FallbackRule>? get fallback {
    final raw = _doc['fallback'];
    if (raw is! List) return null;
    return FallbackRule.decodeList(raw);
  }

  /// Whether the file has a `providers` list (an empty one included).
  bool get hasProviders => _doc['providers'] is List;

  /// The ids of the providers in the file, in order.
  List<String> get providerIds => [
    for (final table in _providerTables)
      if (table['id'] is String) table['id'] as String,
  ];

  /// The file's providers as the app keeps them, or null when the file has no `providers`. The
  /// fields only the app has come from the provider (and model) with the same id in [base]; a
  /// provider without an id or a base URL, or with the device model's id, is left out.
  List<ProviderConfig>? providers({List<ProviderConfig> base = const []}) {
    if (!hasProviders) return null;
    final byId = {for (final p in base) p.id: p};
    final out = <ProviderConfig>[];
    final seen = <String>{};
    for (final table in _providerTables) {
      final id = table['id'];
      if (id is! String ||
          id.trim().isEmpty ||
          id == _localId ||
          id == deviceApiId)
        continue;
      if (!seen.add(id)) continue;
      final config = providerFromCli(table, base: byId[id]);
      if (config.baseUrl.trim().isEmpty) continue;
      out.add(config);
    }
    return out;
  }

  /// A copy of the file's own table of the provider [id] (every field, the command line's own too);
  /// null when the file has no such provider.
  Map<String, dynamic>? providerTable(String id) {
    for (final table in _providerTables) {
      if (table['id'] == id) return _copy(table) as Map<String, dynamic>;
    }
    return null;
  }

  /// A copy of the value of the top-level [key] as read (any key, not only the shared ones).
  Object? valueOf(String key) => _copy(_doc[key]);

  /// A copy of the value at [path] (`['search', 'enabled']` is `search.enabled`), or null when the file has
  /// none there (or a part of the path is not a table).
  Object? valueAt(List<String> path) {
    Object? at = _doc;
    for (final part in path) {
      if (at is! Map) return null;
      at = at[part];
    }
    return _copy(at);
  }

  /// Sets the value at [path], making the tables on the way; null removes it (TOML has no null). A part of
  /// the path that is a value, not a table, is left as it is and nothing is set.
  void setAt(List<String> path, Object? value) {
    var table = _doc;
    for (final part in path.take(path.length - 1)) {
      final next = table[part];
      if (next == null) {
        if (value == null) return;
        final made = <String, dynamic>{};
        table[part] = made;
        table = made;
      } else if (next is Map<String, dynamic>) {
        table = next;
      } else if (next is Map) {
        final cast = next.cast<String, dynamic>();
        table[part] = cast;
        table = cast;
      } else {
        return;
      }
    }
    if (value == null) {
      table.remove(path.last);
    } else {
      table[path.last] = _copy(value);
    }
  }

  /// The app's own settings (the table `gui`, which the command line does not read), or null when
  /// the file has none.
  Map<String, dynamic>? get gui {
    final raw = _doc['gui'];
    return raw is Map ? (_copy(raw) as Map).cast<String, dynamic>() : null;
  }

  /// The app's own fields of each provider (the list `gui_providers`, which the command line does not
  /// read), or null when the file has none.
  List<Map<String, dynamic>>? get guiProviders {
    final raw = _doc['gui_providers'];
    if (raw is! List) return null;
    return [
      for (final entry in raw)
        if (entry is Map) (_copy(entry) as Map).cast<String, dynamic>(),
    ];
  }

  List<Map<String, dynamic>> get _providerTables => [
    if (_doc['providers'] is List)
      for (final entry in _doc['providers'] as List)
        if (entry is Map) entry.cast<String, dynamic>(),
  ];

  // ---------------------------------------------------------------------------------------------
  // Writing
  // ---------------------------------------------------------------------------------------------

  set model(String? ref) {
    if (ref == null) {
      _doc.remove('model');
    } else {
      _doc['model'] = ref;
    }
  }

  set fallbackEnabled(bool? on) {
    if (on == null) {
      _doc.remove('fallback_enabled');
    } else {
      _doc['fallback_enabled'] = on;
    }
  }

  /// Replaces the table `gui` with [settings] (null removes it). Values that are null are left out:
  /// TOML has none, and the app reads a missing value as its default.
  set gui(Map<String, dynamic>? settings) {
    if (settings == null) {
      _doc.remove('gui');
    } else {
      _doc['gui'] = _withoutNulls(settings);
    }
  }

  /// Replaces the list `gui_providers` (null removes it).
  set guiProviders(List<Map<String, dynamic>>? tables) {
    if (tables == null) {
      _doc.remove('gui_providers');
    } else {
      _doc['gui_providers'] = _withoutNulls(tables);
    }
  }

  set fallback(List<FallbackRule>? rules) {
    if (rules == null) {
      _doc.remove('fallback');
      return;
    }
    _doc['fallback'] = [for (final rule in rules) fallbackToCli(rule)];
  }

  /// Replaces the provider with [config]'s id where it stands in the file, or adds it at the end.
  /// The fields only the command line has stay as the file had them.
  void upsertProvider(ProviderConfig config) {
    final tables = [
      if (_doc['providers'] is List) ...(_doc['providers'] as List),
    ];
    final at = tables.indexWhere((t) => t is Map && t['id'] == config.id);
    if (at < 0) {
      tables.add(providerToCli(config));
    } else {
      tables[at] = providerToCli(
        config,
        existing: (tables[at] as Map).cast<String, dynamic>(),
      );
    }
    _doc['providers'] = tables;
  }

  /// Replaces the provider table with [table]'s `id` where it stands in the file, or adds it at the end,
  /// as it is (a table written for the command line, such as the device model's local API).
  void upsertProviderTable(Map<String, dynamic> table) {
    final tables = [
      if (_doc['providers'] is List) ...(_doc['providers'] as List),
    ];
    final copy = _withoutNulls(_copy(table));
    final at = tables.indexWhere((t) => t is Map && t['id'] == table['id']);
    if (at < 0) {
      tables.add(copy);
    } else {
      tables[at] = copy;
    }
    _doc['providers'] = tables;
  }

  /// Removes the provider [id] from the file (nothing happens when it is not there). A default model that names
  /// it, or a provider split from it, goes with it: no other model is chosen in its place.
  void removeProvider(String id) {
    if (_doc['providers'] is! List) return;
    final named = FallbackRule.parseRef(model ?? '')?.$1;
    if (named == id ||
        (named != null &&
            named.startsWith('$id--') &&
            !providerIds.contains(named)))
      model = null;
    _doc['providers'] = [
      for (final t in _doc['providers'] as List)
        if (!(t is Map && t['id'] == id)) t,
    ];
  }

  /// Makes the file's list exactly [providers], in this order; a provider the file already has
  /// keeps its fields that only the command line knows.
  void setProviders(List<ProviderConfig> providers) {
    final existing = {
      for (final t in _providerTables)
        if (t['id'] is String) t['id'] as String: t,
    };
    _doc['providers'] = [
      for (final p in providers) providerToCli(p, existing: existing[p.id]),
    ];
  }

  /// The whole file as TOML text. Every key the app does not share is written as it was read.
  /// Comments and the order of the lines are not kept here; the command line, which writes the file,
  /// keeps them for every part whose values did not change.
  String encode() =>
      TomlDocument.fromMap(_withoutNulls(_doc) as Map).toString();

  // ---------------------------------------------------------------------------------------------
  // Field mapping
  // ---------------------------------------------------------------------------------------------

  /// The `tool_mode` words of the command line, for the app's [ToolStyle].
  static ToolStyle toolStyleOf(Object? word) => switch (word) {
    'native' => ToolStyle.native,
    'text' => ToolStyle.text,
    _ => ToolStyle.auto,
  };

  static String toolModeOf(ToolStyle style) => switch (style) {
    ToolStyle.auto => 'auto',
    ToolStyle.native => 'native',
    ToolStyle.text => 'text',
  };

  static ThinkingFormat thinkingFormatOf(Object? word) => switch (word) {
    'deepseek' => ThinkingFormat.deepseekApi,
    'zai' => ThinkingFormat.zaiApi,
    'chat_template' => ThinkingFormat.chatTemplate,
    'openai' => ThinkingFormat.openaiEffort,
    'openrouter' => ThinkingFormat.openRouter,
    _ => ThinkingFormat.none,
  };

  static String thinkingFormatWord(ThinkingFormat format) => switch (format) {
    ThinkingFormat.none => 'none',
    ThinkingFormat.deepseekApi => 'deepseek',
    ThinkingFormat.zaiApi => 'zai',
    ThinkingFormat.chatTemplate => 'chat_template',
    ThinkingFormat.openaiEffort => 'openai',
    ThinkingFormat.openRouter => 'openrouter',
  };

  static ThinkingMode thinkingModeOf(Object? word) => switch (word) {
    'on' => ThinkingMode.on,
    'off' => ThinkingMode.off,
    _ => ThinkingMode.auto,
  };

  static String thinkingSwitchWord(ThinkingMode mode) => switch (mode) {
    ThinkingMode.auto => 'auto',
    ThinkingMode.on => 'on',
    ThinkingMode.off => 'off',
  };

  /// The keys of [ModelConfig.params] that the command line has as fields of its own.
  static const sharedParams = {
    'temperature': 'temperature',
    'topP': 'top_p',
    'maxTokens': 'max_tokens',
  };

  /// The one tool style all models of [config] use; null when they differ (or there is no model).
  static ToolStyle? uniformToolStyle(ProviderConfig config) {
    if (config.models.isEmpty) return null;
    final first = config.models.first.toolStyle;
    return config.models.every((m) => m.toolStyle == first) ? first : null;
  }

  /// A provider table of the file as the app keeps it. [base] is the app's own saved provider with
  /// the same id, for the fields only the app has (and the models' own ones).
  static ProviderConfig providerFromCli(
    Map<String, dynamic> table, {
    ProviderConfig? base,
  }) {
    String text(String key) => table[key] is String ? table[key] as String : '';
    bool flag(String key, bool fallback) =>
        table[key] is bool ? table[key] as bool : fallback;
    final id = text('id');
    final name = text('name');
    final rawHeaders = table['headers'];
    final rawBody = table['extra_body'];
    final toolMode = toolStyleOf(table['tool_mode']);
    // the app keeps a tool style per model, the command line one per provider: while the app's
    // models all agree, the file's word is theirs; once they differ, each keeps its own
    final perModel =
        base != null &&
        base.models.isNotEmpty &&
        uniformToolStyle(base) == null;
    final cacheField = text('prompt_cache_field').trim();
    return ProviderConfig(
      id: id,
      label: name.trim().isEmpty ? id : name,
      baseUrl: text('base_url'),
      models: [
        if (table['models'] is List)
          for (final entry in table['models'] as List)
            if (entry is Map &&
                entry['id'] is String &&
                (entry['id'] as String).trim().isNotEmpty)
              modelFromCli(
                entry.cast<String, dynamic>(),
                base: base?.modelById(entry['id'] as String),
                toolStyle: toolMode,
                keepToolStyle: perModel,
              ),
      ],
      headers: {
        if (rawHeaders is Map)
          for (final entry in rawHeaders.entries)
            if (entry.key is String && entry.value is String)
              entry.key as String: entry.value as String,
      },
      body: rawBody is Map ? _plain(rawBody) as Map<String, Object?> : const {},
      supportsTools: flag('supports_tools', true),
      promptCache: flag('prompt_cache', false),
      promptCacheField: ProviderConfig.isValidCacheField(cacheField)
          ? cacheField
          : ProviderConfig.defaultPromptCacheField,
      catalog: base?.catalog ?? const [],
      catalogAt: base?.catalogAt,
      autoFetchModels: base?.autoFetchModels ?? true,
      api: base?.api ?? ProviderApi.chatCompletions,
      background: base?.background ?? false,
    );
  }

  /// A model table of the file as the app keeps it; [base] is the app's model with the same id.
  static ModelConfig modelFromCli(
    Map<String, dynamic> table, {
    ModelConfig? base,
    ToolStyle toolStyle = ToolStyle.auto,
    bool keepToolStyle = false,
  }) {
    final id = table['id'] as String;
    final name = table['name'] is String ? table['name'] as String : '';
    final params = <String, double>{
      // the numbers only the app knows stay; the shared ones are the file's
      if (base != null)
        for (final entry in base.params.entries)
          if (!sharedParams.containsKey(entry.key)) entry.key: entry.value,
    };
    for (final entry in sharedParams.entries) {
      final value = table[entry.value];
      if (entry.key == 'maxTokens') {
        if (value is int && value > 0) params[entry.key] = value.toDouble();
      } else if (value is num && value.isFinite) {
        params[entry.key] = value.toDouble();
      }
    }
    final thinking = table['thinking'];
    final t = thinking is Map ? thinking : const <String, dynamic>{};
    final effort = t['effort'];
    final clear = t['clear_thinking'];
    return ModelConfig(
      id: id,
      name: name.trim().isEmpty ? id : name,
      params: params,
      prompt: table['prompt'] is String ? table['prompt'] as String : '',
      vision: base?.vision,
      contextTokens: _positive(table['context_tokens']),
      maxOutputTokens: _positive(table['max_output_tokens']),
      thinking: ThinkingConfig(
        mode: thinkingModeOf(t['switch']),
        format: thinkingFormatOf(t['format']),
        effort: effort is String ? effort.trim() : '',
        clearThinking: clear is bool ? clear : null,
        replay: base?.thinking.replay ?? ReasoningReplay.auto,
        manual: t['manual'] == true,
      ),
      toolStyle: keepToolStyle && base != null ? base.toolStyle : toolStyle,
      serviceTier: base?.serviceTier ?? '',
    );
  }

  /// [config] as a provider table of the file. [existing] is the file's table for the same id: what
  /// only the command line has is kept from it.
  static Map<String, dynamic> providerToCli(
    ProviderConfig config, {
    Map<String, dynamic>? existing,
  }) {
    final out = <String, dynamic>{...?_copy(existing) as Map<String, dynamic>?};
    final oldModels = {
      if (out['models'] is List)
        for (final m in out['models'] as List)
          if (m is Map && m['id'] is String)
            m['id'] as String: m.cast<String, dynamic>(),
    };
    out['id'] = config.id;
    // a name the file leaves empty reads as the id: it stays empty while the app shows the id
    if (!(config.label == config.id && '${out['name'] ?? ''}'.isEmpty))
      out['name'] = config.label;
    out['base_url'] = config.baseUrl;
    if (config.headers.isEmpty) {
      out.remove('headers');
    } else {
      out['headers'] = Map<String, dynamic>.of(config.headers);
    }
    if (config.body.isEmpty) {
      out.remove('extra_body');
    } else {
      out['extra_body'] = _plain(config.body);
    }
    out['supports_tools'] = config.supportsTools;
    out['prompt_cache'] = config.promptCache;
    out['prompt_cache_field'] = config.promptCacheField;
    final style = uniformToolStyle(config);
    if (style != null) out['tool_mode'] = toolModeOf(style);
    out['models'] = [
      for (final model in config.models)
        modelToCli(model, existing: oldModels[model.id]),
    ];
    return out;
  }

  /// [model] as a model table of the file, starting from the file's own table for it.
  static Map<String, dynamic> modelToCli(
    ModelConfig model, {
    Map<String, dynamic>? existing,
  }) {
    final out = <String, dynamic>{...?_copy(existing) as Map<String, dynamic>?};
    out['id'] = model.id;
    if (!(model.name == model.id && '${out['name'] ?? ''}'.isEmpty))
      out['name'] = model.name;
    void number(String key, num? value) {
      if (value == null) {
        out.remove(key);
      } else {
        out[key] = value;
      }
    }

    number('context_tokens', model.contextTokens);
    number('max_output_tokens', model.maxOutputTokens);
    final temperature = model.param('temperature');
    final topP = model.param('topP');
    final maxTokens = model.param('maxTokens');
    number(
      'temperature',
      temperature != null && temperature.isFinite ? temperature : null,
    );
    number('top_p', topP != null && topP.isFinite ? topP : null);
    // an integer: the command line reads it as a whole number and refuses a float
    final whole = maxTokens != null && maxTokens.isFinite
        ? maxTokens.round()
        : 0;
    number('max_tokens', whole > 0 && whole <= 0xFFFFFFFF ? whole : null);
    out['prompt'] = model.prompt;
    final t = model.thinking;
    final plain =
        t.mode == ThinkingMode.auto &&
        t.format == ThinkingFormat.none &&
        t.effort.isEmpty &&
        t.clearThinking == null &&
        !t.manual;
    if (plain && out['thinking'] is! Map) {
      out.remove('thinking');
    } else {
      final thinking = <String, dynamic>{
        if (out['thinking'] is Map)
          ...(out['thinking'] as Map).cast<String, dynamic>(),
      };
      thinking['format'] = thinkingFormatWord(t.format);
      thinking['switch'] = thinkingSwitchWord(t.mode);
      thinking['effort'] = t.effort;
      if (t.clearThinking == null) {
        thinking.remove('clear_thinking');
      } else {
        thinking['clear_thinking'] = t.clearThinking;
      }
      // the user chose the way by hand (even "none"): the app does not guess it again
      if (t.manual) {
        thinking['manual'] = true;
      } else {
        thinking.remove('manual');
      }
      out['thinking'] = thinking;
    }
    return out;
  }

  static Map<String, dynamic> fallbackToCli(FallbackRule rule) => {
    'from': rule.from,
    'targets': List<String>.of(rule.targets),
    'statuses': rule.statuses.toList()..sort(),
  };

  static int? _positive(Object? value) =>
      value is int && value > 0 ? value : null;

  /// A value read from TOML as plain JSON-like data (a date becomes its text).
  static Object? _plain(Object? value) {
    if (value is Map) {
      return <String, Object?>{
        for (final entry in value.entries) '${entry.key}': _plain(entry.value),
      };
    }
    if (value is List) return [for (final v in value) _plain(v)];
    if (value is String || value is num || value is bool || value == null)
      return value;
    return '$value';
  }

  /// A deep copy, so a table read from the file is never changed in place.
  static Object? _copy(Object? value) {
    if (value is Map) {
      return <String, dynamic>{
        for (final entry in value.entries) '${entry.key}': _copy(entry.value),
      };
    }
    if (value is List) return [for (final v in value) _copy(v)];
    return value;
  }

  /// TOML has no null: a null in a table is left out, in a list it is dropped.
  static Object? _withoutNulls(Object? value) {
    if (value is Map) {
      return <String, dynamic>{
        for (final entry in value.entries)
          if (entry.value != null) '${entry.key}': _withoutNulls(entry.value),
      };
    }
    if (value is List) {
      return [
        for (final v in value)
          if (v != null) _withoutNulls(v),
      ];
    }
    return value;
  }
}
