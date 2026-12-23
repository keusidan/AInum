import 'dart:convert';
import 'dart:io';
import 'dart:isolate';

import 'package:arce_ai_base/arce_ai_base.dart';
import 'package:arce_ai_base/core.dart' as core_lib show ToolCallDelta;
import 'package:path/path.dart' as p;
import 'package:test/test.dart';

Directory _resolveSpecDir() {
  final pkgUri = Isolate.resolvePackageUriSync(
    Uri.parse('package:arce_ai_base/arce_ai_base.dart'),
  );
  if (pkgUri != null && pkgUri.scheme == 'file') {
    final dartLibDir = p.dirname(pkgUri.toFilePath());
    final specDir = Directory(
      p.normalize(p.join(dartLibDir, '..', '..', 'spec')),
    );
    if (specDir.existsSync()) return specDir;
  }
  var dir = Directory.current;
  for (var i = 0; i < 4; i++) {
    final candidate = Directory(p.join(dir.path, 'spec'));
    if (candidate.existsSync()) return candidate;
    dir = dir.parent;
  }
  throw StateError(
    'Could not locate spec directory from ${Directory.current.path}',
  );
}

dynamic _readSpec(List<String> segments) {
  final file = File(p.joinAll([_resolveSpecDir().path, ...segments]));
  return jsonDecode(file.readAsStringSync());
}

void main() {
  test('tokens_parity', () {
    final v = _readSpec(['tokens.json']) as Map<String, Object?>;
    void check(
      ArcePalette palette,
      Map<String, Object?> expectedMap,
      String label,
    ) {
      final actual = palette.toMap();
      expect(
        expectedMap.length,
        actual.length,
        reason: '$label token count mismatch',
      );
      for (final entry in actual.entries) {
        final expectedHex = expectedMap[entry.key] as String?;
        expect(expectedHex, isNotNull, reason: 'missing $label.${entry.key}');
        expect(entry.value.toHex(), expectedHex, reason: '$label.${entry.key}');
        expect(
          ArceRgb.tryFromHex(expectedHex!),
          entry.value,
          reason: 'tryFromHex $label.${entry.key}',
        );
      }
    }

    check(
      ArcePalette.light,
      (v['light']! as Map).cast<String, Object?>(),
      'light',
    );
    check(
      ArcePalette.dark,
      (v['dark']! as Map).cast<String, Object?>(),
      'dark',
    );
    // the other themes: the same ids in the same order, names and palettes; no light means dark only
    final themes = (v['themes']! as Map).cast<String, Object?>();
    final others = ArceTheme.all.skip(1).toList();
    expect(others.map((t) => t.id).toList(), themes.keys.toList());
    for (final t in others) {
      final spec = (themes[t.id]! as Map).cast<String, Object?>();
      expect(t.label, spec['label'], reason: '${t.id}.label');
      check(
        t.dark,
        (spec['dark']! as Map).cast<String, Object?>(),
        '${t.id}.dark',
      );
      final light = spec['light'] as Map?;
      expect(t.light == null, light == null, reason: '${t.id}: light');
      if (light != null)
        check(t.light!, light.cast<String, Object?>(), '${t.id}.light');
    }
    expect(ArceTheme.all.first.id, ArceTheme.defaultId);
    expect(ArceTheme.byId('nope').id, ArceTheme.defaultId);
    expect(
      ArceTheme.byId('dracula').palette(light: true),
      ArceTheme.byId('dracula').dark,
    );
  });

  test('agents_parity', () {
    final v = _readSpec(['agents.json']) as Map<String, Object?>;
    final bonus = (v['attachment_bonus']! as Map).cast<String, Object?>();
    expect(bonus['agent_id'], 'file-analysis');
    expect(bonus['points'], 2);

    final ranked = AgentSelector.rank('hello', true);
    expect(ranked.first.$1.id, 'file-analysis');
    expect(ranked.first.$2, 2);

    final fallback = ((v['empty_fallback']! as Map)['gui']! as String);
    expect(AgentSelector.select('hello', false, null).id, fallback);

    final roles = (v['roles']! as List).cast<Map<String, Object?>>();
    final all = Agents.all;
    expect(roles.length, all.length);

    for (var i = 0; i < roles.length; i++) {
      final specRole = roles[i];
      final codeRole = all[i];
      expect(specRole['id'], codeRole.id);
      expect(specRole['display_name'], codeRole.displayName);
      expect(
        (specRole['min_model_params_b']! as num).toDouble(),
        codeRole.minModelParamsB,
      );

      final gui = ((specRole['surfaces']! as Map)['gui']! as Map)
          .cast<String, Object?>();
      expect(
        gui['instructions'],
        codeRole.instructions,
        reason: 'instructions mismatch for ${codeRole.id}',
      );

      final specTools = (gui['tools']! as List).cast<String>();
      final codeTools = [for (final t in codeRole.tools) t.name];
      expect(codeTools, specTools, reason: 'tools mismatch for ${codeRole.id}');

      final expectedKeywords = <String>{
        ...(specRole['keywords']! as List).cast<String>(),
        ...(gui['extra_keywords']! as List).cast<String>(),
      };
      final actualKeywords = codeRole.keywords.toSet();
      expect(
        codeRole.keywords.length,
        expectedKeywords.length,
        reason: 'keyword count mismatch for ${codeRole.id}',
      );
      expect(
        actualKeywords,
        expectedKeywords,
        reason: 'keywords mismatch for ${codeRole.id}',
      );
    }
  });

  test('provider_defaults_parity', () {
    final v = _readSpec(['provider_defaults.json']) as Map<String, Object?>;
    final defaults = (v['defaults']! as Map).cast<String, Object?>();
    const probe = ProviderConfig(
      id: 'probe',
      label: 'Probe',
      baseUrl: 'https://probe.example/v1',
    );

    expect(ProviderDefaults.defaultApiKeyEnv, defaults['api_key_env']);
    expect(probe.models.length, (defaults['models']! as List).length);
    expect(ProviderDefaults.defaultToolStyle.name, defaults['tool_mode']);
    expect(probe.supportsTools, defaults['supports_tools']);
    expect(probe.promptCache, defaults['prompt_cache']);
    expect(probe.promptCacheField, defaults['prompt_cache_field']);
    expect(ProviderDefaults.defaultStreamUsage, defaults['stream_usage']);
  });

  test('settings_policy_parity', () {
    final v = _readSpec(['settings_policy.json']) as Map<String, Object?>;
    final blocked = (v['blocked']! as Map).cast<String, Object?>();
    final blockedGuiKeys = (blocked['gui_keys']! as List).cast<String>();

    expect(blockedGuiKeys.length, AgentSettings.blocked.length);
    for (final key in blockedGuiKeys) {
      expect(AgentSettings.blocked, contains(key));
      expect(
        AgentSettings.isEditable(key),
        isFalse,
        reason: '$key must not be editable',
      );
      final res = AgentSettings.normalize(key, 'x');
      expect(
        res,
        isA<SettingsChangeInvalid>(),
        reason: '$key must be rejected',
      );
      expect((res as SettingsChangeInvalid).reason, contains('チャットからは変更できません'));
    }

    // Keys where GUI intentionally applies a sentinel (-1) or GUI floor (256 / 500)
    // while remaining compatible with the shared settings policy.
    const guiMinOverrides = <String, num>{
      'shellMaxOutputChars': 500,
      'maxTokens': 256,
      'onlineTemperature': -1,
      'onlineTopP': -1,
    };

    final changeable = (v['chat_changeable']! as List)
        .cast<Map<String, Object?>>();
    for (final item in changeable) {
      final guiKey = item['gui_key'] as String?;
      if (guiKey == null) continue;
      final spec = AgentSettings.specs[guiKey];
      expect(spec, isNotNull, reason: 'missing GUI setting $guiKey');
      expect(
        AgentSettings.blocked.contains(guiKey),
        isFalse,
        reason: '$guiKey must not be blocked',
      );
      expect(AgentSettings.isEditable(guiKey), isTrue);

      if (guiKey == 'codingPlanEnabled') {
        expect(spec!.label, item['label']);
      }

      final kind = item['kind'] as String;
      final policyMin = item['min'] as num?;
      final policyMax = item['max'] as num?;
      final effectiveMin = guiMinOverrides[guiKey] ?? policyMin;

      if (effectiveMin != null) {
        expect(spec!.min, effectiveMin, reason: '$guiKey min mismatch');
        expect(
          AgentSettings.normalize(guiKey, effectiveMin),
          isA<SettingsChangeOk>(),
          reason: '$guiKey should accept min $effectiveMin',
        );
        final below = kind == 'decimal' ? effectiveMin - 0.1 : effectiveMin - 1;
        expect(
          AgentSettings.normalize(guiKey, below),
          isA<SettingsChangeInvalid>(),
          reason: '$guiKey should reject below min $below',
        );
      }
      if (policyMax != null) {
        expect(spec!.max, policyMax, reason: '$guiKey max mismatch');
        expect(
          AgentSettings.normalize(guiKey, policyMax),
          isA<SettingsChangeOk>(),
          reason: '$guiKey should accept max $policyMax',
        );
        final above = kind == 'decimal' ? policyMax + 0.1 : policyMax + 1;
        expect(
          AgentSettings.normalize(guiKey, above),
          isA<SettingsChangeInvalid>(),
          reason: '$guiKey should reject above max $above',
        );
      }
    }

    final sd = (v['shared_defaults']! as Map).cast<String, Object?>();
    const compact = CompactionSettings();
    final sdCompact = (sd['compaction']! as Map).cast<String, Object?>();
    expect(compact.enabled, sdCompact['enabled']);
    expect(compact.atPercent, sdCompact['at_percent']);
    expect(compact.keepTurns, sdCompact['keep_turns']);
    expect(compact.summaryChars, sdCompact['summary_chars']);
    expect(compact.toolResultChars, sdCompact['tool_result_chars']);

    const coding = CodingSettings();
    final sdCoding = (sd['coding']! as Map).cast<String, Object?>();
    expect(coding.enabled, sdCoding['enabled']);
    expect(coding.plannerFollowsModel, sdCoding['planner_follows_model']);
    expect(coding.maxTasks, sdCoding['max_tasks']);
    expect(coding.parallel, sdCoding['parallel']);
    expect(coding.reviewRounds, sdCoding['review_rounds']);
    expect(coding.developerMaxTokens, sdCoding['developer_max_tokens']);
    expect(coding.resultChars, sdCoding['result_chars']);

    const gen = GenerationSettings();
    final sdLimits = (sd['limits']! as Map).cast<String, Object?>();
    expect(gen.maxToolRounds, sdLimits['max_tool_rounds']);
    expect(gen.toolRepeatLimit, sdLimits['repeat_limit']);
    expect(gen.retryLimit, sdLimits['retry_limit']);

    const shell = ShellSettings();
    expect(shell.timeoutSeconds, sdLimits['command_timeout_secs']);

    const httpSettings = HttpRequestSettings();
    final sdHttp = (sd['http']! as Map).cast<String, Object?>();
    expect(httpSettings.allowInsecure, sdHttp['allow_insecure']);
    expect(httpSettings.maxRedirects, sdHttp['max_redirects']);
    expect(httpSettings.timeoutSeconds, sdHttp['timeout_secs']);
    expect(httpSettings.maxResponseChars, sdHttp['max_response_chars']);
  });

  test('redaction_vectors_parity', () {
    final v = _readSpec(['vectors', 'redaction.json']) as Map<String, Object?>;
    expect(SecretRedaction.minLength, v['min_length']);
    expect(SecretRedaction.minAlignedLength, v['min_aligned_length']);

    for (final rawCase in (v['cases']! as List).cast<Map<String, Object?>>()) {
      final name = rawCase['name'] as String;
      final secrets = (rawCase['secrets']! as Map).cast<String, String>();
      final input = rawCase['input'] as String;
      final trimTail = rawCase['trim_tail'] as bool;
      final expected = rawCase['expected'] as String;
      final forbidden = (rawCase['forbidden_substrings']! as List)
          .cast<String>();

      final actual = SecretRedaction.redact(input, secrets, trimTail: trimTail);
      expect(actual, expected, reason: 'redaction case $name');
      for (final f in forbidden) {
        expect(
          actual.contains(f),
          isFalse,
          reason: 'case $name leaked $f: $actual',
        );
      }
    }
  });

  test('hosts_ssrf_vectors_parity', () {
    final v = _readSpec(['vectors', 'hosts_ssrf.json']) as Map<String, Object?>;
    for (final c
        in (v['is_private_cases']! as List).cast<Map<String, Object?>>()) {
      final host = c['host'] as String;
      final expected = c['expected'] as bool;
      expect(SecretHosts.isPrivate(host), expected, reason: 'isPrivate($host)');
    }
    for (final c
        in (v['problem_cases']! as List).cast<Map<String, Object?>>()) {
      final url = c['url'] as String;
      final allowed = (c['allowed']! as List).cast<String>();
      final allowInsecure = c['allow_insecure'] as bool;
      final expectedAllowed = c['expected_allowed'] as bool;
      final actualAllowed =
          SecretHosts.problem(url, allowed, allowInsecure: allowInsecure) ==
          null;
      expect(
        actualAllowed,
        expectedAllowed,
        reason: 'problem($url, $allowed, allowInsecure: $allowInsecure)',
      );
    }
  });

  test('segmenter_vectors_parity', () {
    final v = _readSpec(['vectors', 'segmenter.json']) as Map<String, Object?>;
    for (final c in (v['cases']! as List).cast<Map<String, Object?>>()) {
      final name = c['name'] as String;
      final toolsAsText = c['tools_as_text'] as bool;
      final chunks = (c['chunks']! as List).cast<String>();
      final expected = (c['expected']! as List).cast<Map<String, Object?>>();
      final expectedInside =
          c['expected_inside_tool_call_before_finish'] as bool;

      final seg = StreamSegmenter(toolsAsText: toolsAsText);
      final actual = <(String, String)>[];

      void appendPiece(String kind, String value) {
        if (actual.isNotEmpty &&
            actual.last.$1 == kind &&
            (kind == 'text' || kind == 'thinking')) {
          actual[actual.length - 1] = (kind, actual.last.$2 + value);
        } else {
          actual.add((kind, value));
        }
      }

      void consume(List<StreamEvent> events) {
        for (final e in events) {
          switch (e) {
            case PlainText(:final text):
              appendPiece('text', text);
            case ThinkingText(:final text):
              appendPiece('thinking', text);
            case ToolCallEnd(:final json):
              appendPiece('tool_call', json);
            case ToolCallStart():
            case core_lib.ToolCallDelta():
              break;
          }
        }
      }

      for (final chunk in chunks) {
        consume(seg.feed(chunk));
      }
      expect(
        seg.isInsideToolCall,
        expectedInside,
        reason: 'isInsideToolCall $name',
      );
      consume(seg.finish());
      if (seg.isInsideToolCall && seg.currentToolCall.isNotEmpty) {
        appendPiece('tool_call', seg.currentToolCall);
      }

      final expectedPairs = [
        for (final e in expected) (e['kind'] as String, e['value'] as String),
      ];
      expect(actual, expectedPairs, reason: 'segmenter case $name');
    }
  });

  test('plan_graph_vectors_parity', () {
    final v = _readSpec(['vectors', 'plan_graph.json']) as Map<String, Object?>;
    for (final c in (v['parse_cases']! as List).cast<Map<String, Object?>>()) {
      final name = c['name'] as String;
      final input = c['input'] as String;
      final expectedNull = c['expected_null'] as bool;
      final parsed = PlanGraph.parse(input);
      if (expectedNull) {
        expect(parsed, isNull, reason: 'case $name expected null');
        continue;
      }
      expect(parsed, isNotNull, reason: 'case $name expected non-null');
      final g = parsed!;
      expect(
        g.labels.keys.toList(),
        (c['expected_ids']! as List).cast<String>(),
        reason: 'ids $name',
      );
      expect(
        g.labels,
        (c['expected_labels']! as Map).cast<String, String>(),
        reason: 'labels $name',
      );
      final expectedEdges = [
        for (final e in (c['expected_edges']! as List).cast<List<Object?>>())
          (e[0] as String, e[1] as String),
      ];
      expect(g.edges, expectedEdges, reason: 'edges $name');
      final cycle = g.cycle();
      expect(
        cycle != null,
        c['expected_has_cycle'] as bool,
        reason: 'has_cycle $name',
      );
      if (cycle != null) {
        expect(
          cycle.toSet(),
          (c['expected_cycle_nodes_set']! as List).cast<String>().toSet(),
          reason: 'cycle set $name',
        );
      }
    }

    for (final c
        in (v['from_tasks_cases']! as List).cast<Map<String, Object?>>()) {
      final name = c['name'] as String;
      final tasks = [
        for (final t in (c['tasks']! as List).cast<Map<String, Object?>>())
          (
            t['id'] as String,
            t['title'] as String,
            (t['depends_on']! as List).cast<String>(),
          ),
      ];
      final mermaid = PlanGraph.fromTasks(tasks);
      final g = PlanGraph.parse(mermaid);
      expect(g, isNotNull, reason: 'fromTasks $name failed parse');
      expect(
        g!.labels,
        (c['expected_labels']! as Map).cast<String, String>(),
        reason: 'fromTasks labels $name',
      );
      final expectedEdges = [
        for (final e in (c['expected_edges']! as List).cast<List<Object?>>())
          (e[0] as String, e[1] as String),
      ];
      expect(g.edges, expectedEdges, reason: 'fromTasks edges $name');
    }
  });

  test('compaction_vectors_parity', () {
    final v = _readSpec(['vectors', 'compaction.json']) as Map<String, Object?>;

    for (final c
        in (v['estimate_tokens_cases']! as List).cast<Map<String, Object?>>()) {
      expect(
        Compaction.estimateTokens(c['input'] as String),
        c['expected'] as int,
      );
    }

    List<ChatMessage> parseHistory(List<Map<String, Object?>> raw) {
      return [
        for (final m in raw)
          switch (m['role'] as String) {
            'user' => UserTurn(m['content'] as String),
            'assistant' => AssistantTurn(
              m['content'] as String,
              (m['tool_calls'] as List?)?.isNotEmpty == true
                  ? jsonEncode((m['tool_calls']! as List).first)
                  : null,
            ),
            'tool' => ToolResponseTurn(m['content'] as String),
            final other => throw StateError('unknown role $other'),
          },
      ];
    }

    for (final c
        in (v['cut_index_cases']! as List).cast<Map<String, Object?>>()) {
      final history = parseHistory(
        (c['history']! as List).cast<Map<String, Object?>>(),
      );
      for (final chk in (c['checks']! as List).cast<Map<String, Object?>>()) {
        final keep = chk['keep_turns'] as int;
        final expected = chk['expected'] as int?;
        expect(
          Compaction.cutIndex(history, keep),
          expected,
          reason: 'cutIndex keep=$keep',
        );
      }
    }

    for (final c
        in (v['clip_tool_results_cases']! as List)
            .cast<Map<String, Object?>>()) {
      final maxChars = c['max_chars'] as int;
      final upTo = c['up_to'] as int;
      final tools = (c['tool_contents']! as List).cast<Map<String, Object?>>();
      final history = [
        for (final t in tools) ToolResponseTurn('x' * (t['len'] as int)),
      ];
      final out = Compaction.clipToolResults(history, upTo, maxChars);
      final anyClipped = tools.any((t) => t['expected_clipped'] as bool);
      expect(
        identical(out, history),
        !anyClipped,
        reason: 'clip presence ${c['name']}',
      );
      if (anyClipped) {
        for (final t in tools) {
          final idx = t['index'] as int;
          final expectedClipped = t['expected_clipped'] as bool;
          if (expectedClipped) {
            final omitted = t['expected_omitted'] as int;
            final marker = '[… $omitted characters left out to save room]';
            expect((out[idx] as ToolResponseTurn).text, contains(marker));
          } else {
            expect(out[idx], same(history[idx]));
          }
        }
      }
    }

    for (final c in (v['chunks_cases']! as List).cast<Map<String, Object?>>()) {
      final lines = (c['lines']! as List).cast<String>();
      final maxChars = c['max_chars'] as int;
      final expected = (c['expected']! as List).cast<String>();
      expect(
        Compaction.chunks(lines, maxChars),
        expected,
        reason: 'chunks ${c['name']}',
      );
    }

    for (final c
        in (v['replace_cases']! as List).cast<Map<String, Object?>>()) {
      final history = parseHistory(
        (c['history']! as List).cast<Map<String, Object?>>(),
      );
      final cut = c['cut'] as int;
      final summary = c['summary'] as String;
      final out = Compaction.replace(history, cut, summary);
      expect(out.length, c['expected_len'] as int);
      final first = (out[0] as UserTurn).text;
      expect(first, startsWith(Compaction.summaryHeader));
      expect(first, endsWith(c['expected_first_ends_with'] as String));
    }

    for (final c in (v['clean_cases']! as List).cast<Map<String, Object?>>()) {
      final input = c['input'] as String;
      final expected = c['expected'] as String?;
      expect(Compaction.clean(input), expected, reason: 'clean($input)');
    }
  });

  test('tool_call_split_vectors_parity', () {
    final v =
        _readSpec(['vectors', 'tool_call_split.json']) as Map<String, Object?>;
    for (final c in (v['cases']! as List).cast<Map<String, Object?>>()) {
      final name = c['name'] as String;
      final input = c['input'] as String;
      final expected = (c['expected']! as List).cast<String>();
      expect(splitObjects(input), expected, reason: 'tool_call_split $name');
    }
  });

  test('safe_url_vectors_parity', () {
    final v = _readSpec(['vectors', 'safe_url.json']) as Map<String, Object?>;
    for (final c
        in (v['safe_web_url_cases']! as List).cast<Map<String, Object?>>()) {
      final rep = c['repeat_a'] as int?;
      final input = rep != null
          ? 'https://example.com/${'a' * rep}'
          : c['input'] as String?;
      final expectedAllowed = c['expected_allowed'] as bool;
      final expectedHost = c['expected_host'] as String?;
      final expectedUrl = c['expected_url'] as String?;

      final uri = safeWebUri(input);
      expect(uri != null, expectedAllowed, reason: 'safeWebUri($input)');
      if (uri != null) {
        expect(uri.host, expectedHost);
        if (expectedUrl != null) {
          expect(uri.toString(), expectedUrl);
        }
      }
    }

    for (final c
        in (v['cleartext_cases']! as List).cast<Map<String, Object?>>()) {
      final url = c['url'] as String;
      final expected = c['expected_cleartext'] as bool;
      expect(sendsSecretsInTheClear(url), expected, reason: 'cleartext($url)');
    }
  });

  test('tool_calls_vectors_parity', () {
    final spec =
        _readSpec(['vectors', 'tool_calls.json']) as Map<String, Object?>;
    for (final c in (spec['cases']! as List).cast<Map<String, Object?>>()) {
      final name = c['name']! as String;
      final input = c['input']! as String;
      final n = (c['n']! as num).toInt();
      final actual = parseTextToolCall(input, n);
      final expected = c['expected'];
      if (expected == null) {
        expect(actual, isNull, reason: 'tool_calls $name: expected null');
      } else {
        final exp = expected as Map<String, Object?>;
        expect(actual, isNotNull, reason: 'tool_calls $name: expected Some');
        expect(actual!['id'], exp['id'], reason: 'tool_calls $name id');
        expect(actual['name'], exp['name'], reason: 'tool_calls $name name');
        expect(
          actual['arguments'],
          exp['arguments'],
          reason: 'tool_calls $name arguments',
        );
      }
    }
  });
}
