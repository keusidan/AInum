/// The split of a job as a graph: what has to be done (nodes) and what has to come first (arrows).
///
/// The planner writes it as a Mermaid flowchart because that is a form a model writes well, a person
/// reads at a glance, and other tools take as they are (a CLI agent such as opencode can be given the
/// same text). Only the part of Mermaid that says "this, then that" is read: `flowchart`/`graph`, nodes
/// (`a["title"]`, `a[title]`, `a(title)`, `a{title}`, `a`) and arrows (`-->`, `---`, `==>`, `-.->`, with or
/// without a label, `a --> b & c`, `a --> b --> c`). Styling, subgraphs and the rest are skipped.
///
/// An arrow `a --> b` means b starts after a. A task with no arrow into it starts at once, so the
/// more independent the tasks, the more run at the same time.
class PlanGraph {
  PlanGraph(this.labels, this.edges);

  /// Node id -> the text written for it ('' when it has none).
  final Map<String, String> labels;

  /// `(from, to)`: [to] starts after [from].
  final List<(String, String)> edges;

  static final _arrow = RegExp(r'(?:-{2,}>|={2,}>|-\.+->|-{3,}|--[xo]|~~~)');
  static final _id = RegExp(r'^[A-Za-z0-9_]+$');
  static final _classSuffix = RegExp(r':::[A-Za-z0-9_-]+\s*$');

  /// Reads [text]; null when no node is found in it.
  static PlanGraph? parse(String text) {
    final labels = <String, String>{};
    final edges = <(String, String)>[];
    final seen = <String>{};
    var inSubgraph = 0;

    void node(String raw) {
      final parsed = _node(raw);
      if (parsed == null) return;
      final (id, label) = parsed;
      if (label.isNotEmpty || !labels.containsKey(id))
        labels[id] = label.isNotEmpty ? label : (labels[id] ?? '');
    }

    for (var line in _splitStatements(text)) {
      line = line.trim();
      if (line.isEmpty || line.startsWith('%%') || line.startsWith('```'))
        continue;
      final lower = line.toLowerCase();
      if (lower.startsWith('flowchart') ||
          lower.startsWith('graph ') ||
          lower == 'graph')
        continue;
      if (lower.startsWith('subgraph')) {
        inSubgraph++;
        continue;
      }
      if (lower == 'end') {
        if (inSubgraph > 0) inSubgraph--;
        continue;
      }
      if (RegExp(
        r'^(classdef|class|style|linkstyle|click|direction)\b',
        caseSensitive: false,
      ).hasMatch(line))
        continue;
      final (maskedLine, prefix, originals) = _maskQuotes(line);
      // `a -- text --> b` and `a -->|text| b`: the label is not a node
      var cleaned = maskedLine.replaceAllMapped(
        RegExp(r'--\s+[^>\-][^>]*?\s+-->'),
        (_) => '-->',
      );
      cleaned = cleaned.replaceAll(RegExp(r'\|[^|]*\|'), ' ');
      final parts = cleaned.split(_arrow);
      List<String>? previous;
      for (final part in parts) {
        final group = [
          for (final piece in _splitAnd(part))
            if (piece.trim().isNotEmpty)
              _restoreQuotes(piece.trim(), prefix, originals).trim(),
        ];
        final ids = <String>[];
        for (final piece in group) {
          final parsed = _node(piece);
          if (parsed == null) continue;
          node(piece);
          ids.add(parsed.$1);
        }
        if (previous != null) {
          for (final from in previous) {
            for (final to in ids) {
              if (from != to && seen.add('$from>$to')) edges.add((from, to));
            }
          }
        }
        if (ids.isNotEmpty) previous = ids;
      }
    }
    if (labels.isEmpty) return null;
    return PlanGraph(labels, edges);
  }

  static List<String> _splitStatements(String text) {
    final out = <String>[];
    for (final line in text.split('\n')) {
      var quoted = false;
      var inPipe = false;
      final stack = <String>[];
      var start = 0;
      for (var i = 0; i < line.length; i++) {
        final ch = line[i];
        if (ch == '"') {
          quoted = !quoted;
          continue;
        }
        if (quoted) continue;
        if (ch == '|' && stack.isEmpty) {
          inPipe = !inPipe;
          continue;
        }
        if (inPipe) continue;
        switch (ch) {
          case '[':
            stack.add(']');
          case '(':
            stack.add(')');
          case '{':
            stack.add('}');
          case '>'
              when stack.isEmpty &&
                  i > 0 &&
                  _isIdChar(line.codeUnitAt(i - 1)) &&
                  line.indexOf(']', i + 1) >= 0:
            stack.add(']');
          case ']' || ')' || '}':
            final idx = stack.lastIndexOf(ch);
            if (idx >= 0) stack.removeRange(idx, stack.length);
          case ';' when stack.isEmpty:
            out.add(line.substring(start, i));
            start = i + 1;
        }
      }
      out.add(line.substring(start));
    }
    return out;
  }

  static bool _isIdChar(int code) =>
      (code >= 0x41 && code <= 0x5a) ||
      (code >= 0x61 && code <= 0x7a) ||
      (code >= 0x30 && code <= 0x39) ||
      code == 0x5f;

  static (String, String, List<String>) _maskQuotes(String line) {
    var prefix = '\uFFFC';
    while (line.contains(prefix)) {
      prefix = '${prefix}_';
    }
    final masked = StringBuffer();
    final originals = <String>[];
    var i = 0;
    while (i < line.length) {
      if (line[i] != '"') {
        masked.write(line[i]);
        i++;
        continue;
      }
      final close = line.indexOf('"', i + 1);
      if (close < 0) {
        masked.write(line.substring(i));
        break;
      }
      final idx = originals.length;
      originals.add(line.substring(i, close + 1));
      masked.write('$prefix${idx}Q');
      i = close + 1;
    }
    return (masked.toString(), prefix, originals);
  }

  static String _restoreQuotes(
    String s,
    String prefix,
    List<String> originals,
  ) {
    if (originals.isEmpty) return s;
    var out = s;
    for (var i = 0; i < originals.length; i++) {
      final token = '$prefix${i}Q';
      if (out.contains(token)) {
        out = out.replaceAll(token, originals[i]);
      }
    }
    return out;
  }

  /// `b & c` -> `b`, `c`, without splitting inside quotes or brackets.
  static List<String> _splitAnd(String text) {
    final out = <String>[];
    var depth = 0;
    var quote = false;
    var start = 0;
    for (var i = 0; i < text.length; i++) {
      final ch = text[i];
      if (ch == '"') quote = !quote;
      if (quote) continue;
      if ('[({'.contains(ch)) depth++;
      if ('])}'.contains(ch) && depth > 0) depth--;
      if (ch == '&' && depth == 0) {
        out.add(text.substring(start, i));
        start = i + 1;
      }
    }
    out.add(text.substring(start));
    return out;
  }

  static const _delims = [
    ('((', '))'),
    ('([', '])'),
    ('[[', ']]'),
    ('[(', ')]'),
    ('{{', '}}'),
    ('[', ']'),
    ('(', ')'),
    ('{', '}'),
    ('>', ']'),
  ];

  /// `a["title"]`, `a(title)`, `a{title}`, `a((title))`, `a>title]`, `a` -> (id, label).
  static (String, String)? _node(String raw) {
    final trimmed = raw.trim();
    if (trimmed.isEmpty) return null;
    final text = trimmed.replaceAll(_classSuffix, '').trim();
    final shape = text.indexOf(RegExp(r'[\[({>]'));
    final id = (shape < 0 ? text : text.substring(0, shape)).trim();
    if (!_id.hasMatch(id)) return null;
    if (shape < 0) return (id, '');
    final shapeStr = text.substring(shape).trim();
    String? inner;
    for (final (open, close) in _delims) {
      if (shapeStr.startsWith(open) &&
          shapeStr.endsWith(close) &&
          shapeStr.length >= open.length + close.length) {
        inner = shapeStr.substring(open.length, shapeStr.length - close.length);
        break;
      }
    }
    inner ??= shapeStr
        .replaceAll(RegExp(r'^[\[({>]+'), '')
        .replaceAll(RegExp(r'[\])}]+$'), '');
    var label = inner.trim();
    if (label.length >= 2 && label.startsWith('"') && label.endsWith('"')) {
      label = label.substring(1, label.length - 1);
    }
    label = label.replaceAll('<br/>', ' ').replaceAll('<br>', ' ').trim();
    return (id, label);
  }

  /// id -> the ids that must be done before it (only ids in [labels]).
  Map<String, Set<String>> get dependencies {
    final out = {for (final id in labels.keys) id: <String>{}};
    for (final (from, to) in edges) {
      out[to]?.add(from);
    }
    return out;
  }

  /// All node ids belonging to a cycle (strongly connected component of size > 1 or self-loop),
  /// in declaration order, or null when the graph is acyclic. A plan with a cycle can never finish.
  List<String>? cycle() {
    final ids = labels.keys.toList();
    final n = ids.length;
    if (n == 0) return null;
    final idxOf = <String, int>{for (var i = 0; i < n; i++) ids[i]: i};
    final adj = List<List<int>>.generate(n, (_) => <int>[]);
    final selfLoop = List<bool>.filled(n, false);
    for (final (f, t) in edges) {
      final u = idxOf[f];
      final v = idxOf[t];
      if (u != null && v != null) {
        if (u == v) {
          selfLoop[u] = true;
        } else {
          adj[u].add(v);
        }
      }
    }
    var index = 0;
    final indices = List<int>.filled(n, -1);
    final lowlink = List<int>.filled(n, 0);
    final onStack = List<bool>.filled(n, false);
    final stack = <int>[];
    final inCycle = List<bool>.filled(n, false);

    void strongconnect(int v) {
      indices[v] = index;
      lowlink[v] = index;
      index++;
      stack.add(v);
      onStack[v] = true;
      for (final w in adj[v]) {
        if (indices[w] == -1) {
          strongconnect(w);
          if (lowlink[w] < lowlink[v]) lowlink[v] = lowlink[w];
        } else if (onStack[w]) {
          if (indices[w] < lowlink[v]) lowlink[v] = indices[w];
        }
      }
      if (lowlink[v] == indices[v]) {
        final scc = <int>[];
        while (true) {
          final w = stack.removeLast();
          onStack[w] = false;
          scc.add(w);
          if (w == v) break;
        }
        if (scc.length > 1) {
          for (final w in scc) {
            inCycle[w] = true;
          }
        }
      }
    }

    for (var v = 0; v < n; v++) {
      if (indices[v] == -1) strongconnect(v);
    }
    final cyc = <String>[
      for (var i = 0; i < n; i++)
        if (inCycle[i] || selfLoop[i]) ids[i],
    ];
    return cyc.isEmpty ? null : cyc;
  }

  /// The ids in rounds: everything in a round can run at the same time, and needs only earlier rounds.
  /// Empty for a graph with a cycle.
  List<List<String>> waves() {
    if (cycle() != null) return const [];
    final deps = dependencies;
    final done = <String>{};
    final out = <List<String>>[];
    while (done.length < labels.length) {
      final ready = [
        for (final id in labels.keys)
          if (!done.contains(id) && deps[id]!.every(done.contains)) id,
      ];
      if (ready.isEmpty) return const [];
      out.add(ready);
      done.addAll(ready);
    }
    return out;
  }

  /// The flowchart for [nodes] (`id`, title) and [dependencies] (id -> what it waits for), in the form
  /// the planner is asked to write, so a plan that was given as a list is shown the same way.
  static String build(
    List<(String, String)> nodes,
    Map<String, Iterable<String>> dependencies,
  ) {
    String clean(String s) =>
        s.replaceAll('"', "'").replaceAll(RegExp(r'[\r\n]+'), ' ').trim();
    final b = StringBuffer('flowchart TD\n');
    for (final (id, title) in nodes) {
      b.writeln('  $id["${clean(title)}"]');
    }
    for (final (id, _) in nodes) {
      for (final dep in dependencies[id] ?? const <String>[]) {
        b.writeln('  $dep --> $id');
      }
    }
    return b.toString().trimRight();
  }

  /// A Mermaid flowchart of tasks and their dependencies (`(id, title, dependsOn)`).
  static String fromTasks(List<(String, String, List<String>)> tasks) => build(
    [for (final (id, title, _) in tasks) (id, title)],
    {for (final (id, _, deps) in tasks) id: deps},
  );
}
