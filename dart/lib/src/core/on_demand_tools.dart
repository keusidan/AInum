import 'dart:convert';

import 'compaction.dart';
import 'protocol.dart';
import 'tool_runtime.dart';

/// What one request offers when the details of the less-used tools are held back (see [OnDemandTools.plan]).
class ToolPlan {
  const ToolPlan({
    required this.sent,
    required this.held,
    required this.callable,
    this.instructions = '',
  });

  /// Every tool sent in full, `tool_search` and `mcp_call` among them when something is held back: the
  /// tools of the request, of its grammar and of its count of tokens.
  final List<ToolDefinition> sent;

  /// The tools whose details are not sent (not loaded yet).
  final List<ToolDefinition> held;

  /// What a call of the model may name: [sent] and [held]. A held-back tool called by its name runs too.
  final List<ToolDefinition> callable;

  /// The section of the instructions that lists [held]; empty when nothing is held back.
  final String instructions;

  /// Whether anything is held back in this request.
  bool get onDemand => held.isNotEmpty;

  /// Whether [name] is one of [held].
  bool isHeld(String name) => held.any((t) => t.name == name);
}

/// What `tool_search` answers, and the tools it loaded.
class ToolSearchResult {
  const ToolSearchResult(this.outcome, this.loaded);

  /// The text the model reads, and the line the chat shows.
  final ToolOutcome outcome;

  /// The held-back tools that are sent in full from the next request on.
  final List<String> loaded;
}

/// Tool details only when the model wants to call them.
///
/// Every tool of an MCP server (unless its server is set to always send all its tools, see
/// [ToolDefinition.alwaysSend]) and the app's own tools that most replies do not use
/// ([Protocol.onDemandBuiltins]) are held back: the request carries one line per tool in the instructions
/// instead of its definition. The model loads a tool with `tool_search`, and from the next request on that
/// tool is sent as an ordinary tool with its full definition, so the model calls it directly. `mcp_call`
/// calls a held-back tool without loading it. A held-back tool the model calls by its name anyway is run
/// (with the same checks) and loaded. The chat keeps the loaded names with the conversation and forgets them
/// when the conversation is summarized.
abstract final class OnDemandTools {
  /// More tools than this, or a list longer than [listMaxTokens], and the instructions name each MCP server
  /// with its number of tools instead of every tool.
  static const listMaxTools = 100;
  static const listMaxTokens = 1500;

  /// How long a tool's line in the instructions may be, in characters.
  static const lineMaxChars = 80;

  /// How many tools a `query` of `tool_search` finds at most.
  static const searchMaxResults = 5;

  /// How many parameters a found tool's summary names.
  static const summaryMaxParameters = 8;

  static final toolSearch = ToolDefinition(
    name: Protocol.toolSearchName,
    description:
        'Load tools whose details are not in this request (the instructions list them). names: the exact names '
        'to load; query: words to look for in the names and descriptions (the best $searchMaxResults matches). '
        'It answers with each tool\'s description and parameters, and from your next request on those tools are '
        'offered in full: then call them directly.',
    parameters: Protocol.toolSearchParameters,
  );

  static final mcpCall = ToolDefinition(
    name: Protocol.mcpCallName,
    description:
        'Call a tool whose details are not in this request by its exact name, with arguments as its '
        'definition says, without loading it (prefer tool_search, then the tool itself). A tool that changes '
        'something outside the device is shown to the user for approval first.',
    parameters: Protocol.mcpCallParameters,
  );

  /// Whether [tool] may be held back: an MCP tool whose server does not send all its tools, or one of
  /// [Protocol.onDemandBuiltins].
  static bool canHoldBack(ToolDefinition tool) =>
      !tool.alwaysSend && Protocol.isOnDemandTool(tool.name);

  /// What a request offers: [tools] (every tool the turn allows), with the ones that can be held back and are
  /// not in [loaded] held back, when [enabled] and, with [tokens] above 0, only when their definitions would
  /// be more than [tokens] tokens. Nothing is held back when there is nothing to hold back.
  static ToolPlan plan(
    List<ToolDefinition> tools, {
    bool enabled = true,
    int tokens = 0,
    Iterable<String> loaded = const [],
  }) {
    final everything = ToolPlan(sent: tools, held: const [], callable: tools);
    if (!enabled) return everything;
    final candidates = [
      for (final t in tools)
        if (canHoldBack(t)) t,
    ];
    if (candidates.isEmpty) return everything;
    if (tokens > 0 && definitionTokens(candidates) <= tokens) return everything;
    final keep = loaded.toSet();
    final held = [
      for (final t in candidates)
        if (!keep.contains(t.name)) t,
    ];
    if (held.isEmpty) return everything;
    final heldNames = {for (final t in held) t.name};
    final sent = [
      for (final t in tools)
        if (!heldNames.contains(t.name)) t,
      toolSearch,
      mcpCall,
    ];
    return ToolPlan(
      sent: sent,
      held: held,
      callable: [...sent, ...held],
      instructions: section(held),
    );
  }

  /// How many tokens the definitions of [tools] add to a request.
  static int definitionTokens(List<ToolDefinition> tools) =>
      Compaction.estimateTokens(
        [
          for (final t in tools)
            '${t.name} ${t.description} ${jsonEncode(t.parameters)}',
        ].join('\n'),
      );

  /// The first line of [text], cut to [max] characters.
  static String firstLine(String text, [int max = lineMaxChars]) {
    final line = text.trim().split('\n').first.trim();
    return line.length <= max ? line : '${line.substring(0, max - 1)}…';
  }

  static const _intro =
      'Tools whose details are not in this request, to keep it small. Load one with tool_search (names: the '
      'exact names, or query: words to look for) before you call it: from the next request on it is offered in '
      'full and you call it directly. mcp_call {"name", "arguments"} calls one without loading it.';

  /// The section of the instructions that lists [held]: `name: first line of its description` each, or, when
  /// that would be very long, each MCP server with its number of tools and the app's own held-back tools.
  static String section(List<ToolDefinition> held) {
    if (held.isEmpty) return '';
    final lines = [
      for (final t in held)
        firstLine(t.description).isEmpty
            ? '- ${t.name}'
            : '- ${t.name}: ${firstLine(t.description)}',
    ];
    final long = '$_intro\n${lines.join('\n')}';
    if (held.length <= listMaxTools &&
        Compaction.estimateTokens(long) <= listMaxTokens) {
      return long;
    }
    final servers = <String, int>{};
    final builtins = <String>[];
    for (final t in held) {
      final server = serverOf(t.name);
      if (server == null) {
        builtins.add(t.name);
      } else {
        servers[server] = (servers[server] ?? 0) + 1;
      }
    }
    return [
      '$_intro There are too many to list one by one; search them with tool_search (query).',
      for (final e in servers.entries)
        '- MCP server ${e.key}: ${e.value} tools (named mcp_${e.key}__<tool>)',
      if (builtins.isNotEmpty) '- the app\'s own: ${builtins.join(', ')}',
    ].join('\n');
  }

  /// The server id of an MCP tool's name (`mcp_<server>__<tool>`); null for any other tool.
  static String? serverOf(String name) {
    if (!Protocol.isServerTool(name)) return null;
    return name.substring(4, name.indexOf('__', 4));
  }

  /// A short summary of what [tool] takes: `owner (string, required), body (string)`.
  static String parameterSummary(ToolDefinition tool) {
    final properties = tool.parameters['properties'];
    if (properties is! Map || properties.isEmpty) return 'no parameters';
    final required = {
      for (final r in (tool.parameters['required'] as List?) ?? const []) '$r',
    };
    final parts = <String>[];
    for (final entry in properties.entries.take(summaryMaxParameters)) {
      final schema = entry.value;
      final type = schema is Map && schema['type'] is String
          ? schema['type'] as String
          : 'any';
      parts.add(
        '${entry.key} ($type${required.contains(entry.key) ? ', required' : ''})',
      );
    }
    final more = properties.length - parts.length;
    return '${parts.join(', ')}${more > 0 ? ', and $more more' : ''}';
  }

  /// The words of [text] for a search, in lower case.
  static List<String> _words(String text) => [
    for (final w in text.toLowerCase().split(RegExp(r'[\s,;]+')))
      if (w.isNotEmpty) w,
  ];

  /// How well [tool] fits [words]: a word in the name counts three, one in the description or a parameter
  /// name one.
  static int _score(ToolDefinition tool, List<String> words) {
    final name = tool.name.toLowerCase();
    final description = tool.description.toLowerCase();
    final properties = tool.parameters['properties'];
    final parameters = properties is Map
        ? properties.keys.map((k) => '$k'.toLowerCase()).join(' ')
        : '';
    var score = 0;
    for (final w in words) {
      if (name.contains(w)) score += 3;
      if (description.contains(w)) score += 1;
      if (parameters.contains(w)) score += 1;
    }
    return score;
  }

  /// Runs `tool_search` against [plan]: the tools named in [call] and the best matches of its query, each with
  /// its description and parameters. The held-back ones among them are loaded.
  static ToolSearchResult search(ToolPlan plan, ToolSearch call) {
    final candidates = [
      for (final t in plan.callable)
        if (canHoldBack(t)) t,
    ];
    final found = <ToolDefinition>[];
    final missing = <String>[];
    for (final name in call.names) {
      final match = plan.callable.where((t) => t.name == name);
      if (match.isEmpty) {
        missing.add(name);
      } else if (!found.contains(match.first)) {
        found.add(match.first);
      }
    }
    final query = call.query.trim();
    final words = _words(query);
    if (words.isNotEmpty) {
      final scored = [
        for (final t in candidates)
          if (_score(t, words) case final s when s > 0) (t, s),
      ];
      // the best first; tools that fit as well keep their order
      final ranked = [for (var i = 0; i < scored.length; i++) (scored[i], i)]
        ..sort((a, b) {
          final by = b.$1.$2.compareTo(a.$1.$2);
          return by != 0 ? by : a.$2.compareTo(b.$2);
        });
      for (final ((tool, _), _) in ranked.take(searchMaxResults)) {
        if (!found.contains(tool)) found.add(tool);
      }
    }
    final loaded = [
      for (final t in found)
        if (plan.isHeld(t.name)) t.name,
    ];
    final out = StringBuffer();
    if (call.names.isEmpty && words.isEmpty) {
      out.write(
        'Give names (the exact names of tools) or query (words to look for). The tools that can be loaded: '
        '${candidates.map((t) => t.name).join(', ')}.',
      );
    } else if (found.isEmpty) {
      out.write(
        'No tool matched${query.isEmpty ? '' : ' "$query"'}. Try other words, or names from the list in the instructions.',
      );
    } else {
      out.write(
        loaded.isEmpty
            ? 'These tools are offered in full already; call them directly:'
            : 'Loaded: from your next request on these tools are offered in full; call them directly '
                  '(mcp_call also works):',
      );
      for (final t in found) {
        out
          ..writeln()
          ..write(
            '- ${t.name}: ${firstLine(t.description, 200)} Parameters: ${parameterSummary(t)}.',
          );
      }
    }
    if (missing.isNotEmpty) {
      out
        ..writeln()
        ..write('No tool is named ${missing.join(', ')}.');
    }
    final what = [...call.names, if (query.isNotEmpty) query].join('、');
    return ToolSearchResult(
      ToolOutcome(
        out.toString(),
        ToolActivity(
          'Tools',
          found.isEmpty
              ? '道具を探しました（$what）: 見つかりません'
              : '道具を読み込みました（$what）: ${found.map((t) => t.name).join('、')}',
          failed: found.isEmpty,
        ),
      ),
      loaded,
    );
  }

  /// The name a tool call names, read from its JSON; `mcp_call`'s own name (it loads nothing). Null when it
  /// cannot be read.
  static String? calledName(String json) {
    try {
      final decoded = jsonDecode(json);
      return decoded is Map && decoded['name'] is String
          ? decoded['name'] as String
          : null;
    } on FormatException {
      return null;
    }
  }
}
