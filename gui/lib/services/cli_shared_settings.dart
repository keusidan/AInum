import 'dart:convert';

import 'package:arce_ai_base/ai.dart' show CliSettings;

/// One setting the app shows and the command line keeps under its own key of `settings.toml`.
class CliSharedKey {
  const CliSharedKey(this.app, this.path, this.cliDefault, {this.toApp, this.toCli, this.appFallback = false});

  /// The field of the app's settings (its JSON name).
  final String app;

  /// Where the command line keeps it (`['search', 'enabled']` is `search.enabled`).
  final List<String> path;

  /// The command line's own default, in the command line's words: what it uses while the file says nothing.
  final Object? cliDefault;

  /// The command line's value as the app's (null: the same value).
  final Object? Function(Object? cli)? toApp;

  /// The app's value as the command line's (null: the same value; a null result removes the key).
  final Object? Function(Object? app)? toCli;

  /// The command line itself falls back to the app's copy in the table `gui` while its own key is missing
  /// (keys added after the first move): reading does the same, and the next write moves the value into the
  /// command line's key.
  final bool appFallback;

  String get dotted => path.join('.');

  Object? appOf(Object? cli) => toApp == null ? cli : toApp!(cli);
  Object? cliOf(Object? app) => toCli == null ? app : toCli!(app);
}

/// The settings the app shows that the command line reads for every turn: when the app's chats run on the
/// command line (PC, Android), these live in the command line's own keys, not in the app's table `gui`, so a
/// change in the app reaches the chats, and the terminal and the app show the same value.
///
/// Reading: what the file says, or the command line's default when it says nothing. Writing: only what the
/// user changed in the app since it was read (a change made in the file meanwhile is not undone). The first
/// time, a value the user had changed in the app before (it is not the app's default) and the file says
/// nothing of is written into the file, so nobody loses a setting by the move.
abstract final class CliShared {
  static double _number(Object? v, double fallback) => v is num ? v.toDouble() : fallback;
  static int _int(Object? v, int fallback) => v is num ? v.round() : fallback;

  /// The app's 'secretOrWrite' asks for a request that carries a secret or writes; the command line's closest
  /// is `with_secrets`.
  static const _httpConfirm = {'all': 'always', 'secretOrWrite': 'with_secrets', 'never': 'never'};

  static final List<CliSharedKey> keys = [
    // thinking
    const CliSharedKey('thinking', ['thinking'], true),
    CliSharedKey('speedAccuracy', const ['effort'], 0.6, toApp: (v) => _number(v, 0.6).clamp(0.0, 1.0), toCli: (v) => _number(v, 0.6)),
    // answers
    const CliSharedKey('tone', ['tone'], ''),
    const CliSharedKey('onlinePrompt', ['extra_prompt'], ''),
    // sampling: the app's -1 / 0 mean "the model's own", which the command line writes as no key
    CliSharedKey('onlineTemperature', const ['online', 'temperature'], null, toApp: (v) => v is num ? v.toDouble() : -1.0, toCli: (v) => v is num && v >= 0 ? v.toDouble() : null),
    CliSharedKey('onlineTopP', const ['online', 'top_p'], null, toApp: (v) => v is num ? v.toDouble() : -1.0, toCli: (v) => v is num && v >= 0 ? v.toDouble() : null),
    CliSharedKey('onlineMaxTokens', const ['online', 'max_tokens'], null, toApp: (v) => v is num ? v.round() : 0, toCli: (v) => v is num && v > 0 ? v.round() : null),
    const CliSharedKey('onlineUseModelMax', ['online', 'use_model_max'], true),
    // search
    const CliSharedKey('searchEnabled', ['search', 'enabled'], true),
    CliSharedKey('searchResultCount', const ['search', 'max_results'], 6, toApp: (v) => _int(v, 6)),
    // summarizing the conversation, and the check before sending
    const CliSharedKey('compactEnabled', ['compaction', 'enabled'], true),
    const CliSharedKey('compactAtPercent', ['compaction', 'at_percent'], 80),
    const CliSharedKey('compactKeepTurns', ['compaction', 'keep_turns'], 4),
    const CliSharedKey('compactSummaryChars', ['compaction', 'summary_chars'], 3000),
    const CliSharedKey('compactToolResultChars', ['compaction', 'tool_result_chars'], 1500),
    const CliSharedKey('tokenPrecheck', ['token_precheck', 'enabled'], true),
    // 分担 (coding mode)
    const CliSharedKey('codingPlanEnabled', ['coding', 'enabled'], false),
    const CliSharedKey('codingPlannerFollows', ['coding', 'planner_follows_model'], true),
    const CliSharedKey('plannerModel', ['coding', 'planner'], ''),
    const CliSharedKey('codingMaxTasks', ['coding', 'max_tasks'], 8),
    const CliSharedKey('codingParallel', ['coding', 'parallel'], 4),
    const CliSharedKey('codingReviewRounds', ['coding', 'review_rounds'], 1),
    const CliSharedKey('codingDeveloperMaxTokens', ['coding', 'developer_max_tokens'], 0),
    const CliSharedKey('codingResultChars', ['coding', 'result_chars'], 12000),
    // the reply length cap, and 分担's investigation round and 分担数 cap
    const CliSharedKey('maxChars', ['max_reply_chars'], 0),
    const CliSharedKey('codingInvestigateFirst', ['coding', 'investigate_first'], true),
    const CliSharedKey('codingMaxWorkers', ['coding', 'max_workers'], 4),
    // limits
    const CliSharedKey('maxToolRounds', ['limits', 'max_tool_rounds'], 30),
    const CliSharedKey('toolRepeatLimit', ['limits', 'repeat_limit'], 3),
    const CliSharedKey('retryLimit', ['limits', 'retry_limit'], 2),
    const CliSharedKey('shellTimeoutSeconds', ['limits', 'command_timeout_secs'], 120),
    const CliSharedKey('shellMaxTimeoutSeconds', ['limits', 'command_max_timeout_secs'], 1800),
    const CliSharedKey('shellMaxOutputChars', ['limits', 'command_max_output_chars'], 30000),
    const CliSharedKey('mcpTimeoutSeconds', ['limits', 'mcp_timeout_secs'], 60),
    // tool details only when the model wants to call them
    const CliSharedKey('mcpOnDemand', ['tools', 'on_demand'], true),
    CliSharedKey('mcpOnDemandTokens', const ['tools', 'on_demand_tokens'], 0, toApp: (v) => _int(v, 0) < 0 ? 0 : _int(v, 0)),
    // the phone tool
    const CliSharedKey('phoneEnabled', ['phone', 'enabled'], false),
    const CliSharedKey('phoneAdb', ['phone', 'adb'], 'adb'),
    // http_request
    CliSharedKey(
      'httpRequestConfirm',
      const ['permissions', 'http_confirm'],
      'always',
      toApp: (v) => _httpConfirm.entries.firstWhere((e) => e.value == v, orElse: () => const MapEntry('all', 'always')).key,
      toCli: (v) => _httpConfirm[v] ?? 'always',
    ),
    const CliSharedKey('httpRequestAllowInsecure', ['permissions', 'http_allow_insecure'], false),
    const CliSharedKey('httpRequestMaxRedirects', ['permissions', 'http_max_redirects'], 5),
    const CliSharedKey('httpRequestTimeoutSeconds', ['permissions', 'http_timeout_secs'], 30),
    const CliSharedKey('httpRequestMaxResponseChars', ['permissions', 'http_max_response_chars'], 20000),
    // model-written titles and the model-based agent choice (the command line falls back to the table `gui`)
    const CliSharedKey('autoTitle', ['title', 'auto'], true, appFallback: true),
    const CliSharedKey('titleModel', ['title', 'model'], '', appFallback: true),
    const CliSharedKey('aiAgentSelection', ['agent_auto'], true, appFallback: true),
    // which secrets the model may not use
    CliSharedKey(
      'secretsOffForModel',
      const ['secrets_off_for_model'],
      const <String>[],
      toApp: (v) => [if (v is List) for (final e in v) if (e is String) e],
      toCli: (v) => [if (v is List) for (final e in v) if (e is String) e],
    ),
  ];

  /// The app's JSON names of [keys] and of the developers (kept out of the table `gui`).
  static final Set<String> guiKeys = {for (final k in keys) k.app, 'developerModel', 'developerModelsMore'};

  /// What the file says of every key, in the app's words (the command line's default for a key it does not
  /// have), and whether it said it ([present]).
  static Map<String, Object?> read(CliSettings doc, {Set<String>? present}) {
    final out = <String, Object?>{};
    final gui = doc.gui;
    for (final k in keys) {
      final raw = doc.valueAt(k.path);
      if (raw != null) present?.add(k.app);
      if (raw == null && k.appFallback && gui != null && gui.containsKey(k.app)) {
        out[k.app] = gui[k.app];
        continue;
      }
      out[k.app] = k.appOf(raw ?? k.cliDefault);
    }
    final developers = doc.valueAt(const ['coding', 'developers']);
    if (developers != null) present?.addAll(const ['developerModel', 'developerModelsMore']);
    final list = [if (developers is List) for (final d in developers) if (d is String && d.trim().isNotEmpty) d.trim()];
    out['developerModel'] = list.isEmpty ? '' : list.first;
    out['developerModelsMore'] = list.skip(1).join('\n');
    return out;
  }

  /// Writes into [doc] every value of [app] (the app's JSON) that is not what [before] (what the file said
  /// when it was read, in the app's words) says: the user changed it in the app. Returns what the file says
  /// now, in the app's words.
  static Map<String, Object?> write(CliSettings doc, Map<String, Object?> app, Map<String, Object?> before) {
    final after = Map<String, Object?>.of(before);
    for (final k in keys) {
      final wanted = app[k.app];
      // a value still read from the app's copy goes into the command line's key, as the copy is not written again
      if (k.appFallback && doc.valueAt(k.path) == null && !same(k.cliOf(wanted), k.cliDefault)) {
        doc.setAt(k.path, k.cliOf(wanted));
        after[k.app] = wanted;
        continue;
      }
      if (same(wanted, before[k.app])) continue;
      doc.setAt(k.path, k.cliOf(wanted));
      after[k.app] = wanted;
    }
    final dev = '${app['developerModel'] ?? ''}';
    final more = '${app['developerModelsMore'] ?? ''}';
    if (!same(dev, before['developerModel']) || !same(more, before['developerModelsMore'])) {
      final list = [
        for (final m in [dev, ...more.split('\n')])
          if (m.trim().isNotEmpty) m.trim(),
      ];
      doc.setAt(const ['coding', 'developers'], list);
      after['developerModel'] = dev;
      after['developerModelsMore'] = more;
    }
    return after;
  }

  /// Equal as settings: numbers by value (1 and 1.0), lists and maps by their contents.
  static bool same(Object? a, Object? b) {
    if (a is num && b is num) return a.toDouble() == b.toDouble();
    return jsonEncode(a) == jsonEncode(b);
  }
}
