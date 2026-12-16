import 'dart:collection';
import 'dart:convert';

/// The command line's session files (`<sessions>/<id>.jsonl`) and the app's conversations, turned
/// into each other.
///
/// A session file is a list of records, one JSON object per line, told apart by `t`. The command
/// line writes `meta`, `msg`, `replace`, `title` and `turn`, and skips every line it cannot read.
/// The app adds two kinds of its own, which the command line skips for that reason:
/// - `gui`: what the chat screen shows (its messages, as `UiMessage` JSON), from message `from` on,
///   and how many messages of the model history (`hist`) that covers;
/// - `gui_meta`: which provider and model answered, and the model the conversation keeps (`ref`).
///
/// Working on decoded JSON keeps this free of Flutter, as the database layer is.
class CliSessionCodec {
  const CliSessionCodec._();

  /// The record kinds only the app writes.
  static const guiKind = 'gui';
  static const guiMetaKind = 'gui_meta';

  /// Reads a whole session file. Lines that are not JSON objects, and kinds it does not know, are
  /// skipped (as the command line does).
  static CliSession parse(String text) {
    final s = CliSession();
    for (final line in const LineSplitter().convert(text)) {
      if (line.trim().isEmpty) continue;
      final Object? decoded;
      try {
        decoded = jsonDecode(line);
      } on FormatException {
        continue;
      }
      if (decoded is! Map) continue;
      final rec = decoded.cast<String, Object?>();
      switch (rec['t']) {
        case 'meta':
          s.id = _str(rec['id']);
          s.created = _str(rec['created']);
          s.cwd = _str(rec['cwd']);
          s.model = _str(rec['model']);
        case 'msg':
          final m = rec['m'];
          if (m is Map) s.history.add(m.cast<String, Object?>());
        case 'replace':
          final next = _maps(rec['history']);
          if (s.display != null) {
            // going back (the same messages, fewer of them) takes the shown ones back too; any other
            // rewrite (a summary of the conversation) keeps what is shown and starts after it
            s.covered = _isPrefix(next, s.history) ? (s.covered < next.length ? s.covered : next.length) : next.length;
          }
          s.history
            ..clear()
            ..addAll(next);
        case 'title':
          s.title = _str(rec['title']);
        case guiKind:
          final from = rec['from'];
          final hist = rec['hist'];
          final shown = s.display ?? <Map<String, Object?>>[];
          final keep = from is int && from >= 0 && from < shown.length ? from : shown.length;
          s.display = [...shown.take(keep), ..._maps(rec['messages'])];
          s.covered = hist is int && hist >= 0 ? hist : s.history.length;
        case guiMetaKind:
          s.provider = rec['provider'] as String?;
          s.modelId = rec['model'] as String?;
          s.modelRef = rec['ref'] as String?;
      }
    }
    if (s.covered > s.history.length) s.covered = s.history.length;
    return s;
  }

  /// The app's model history (`ChatMessage` JSON) for the command line's [history].
  ///
  /// The app's history holds one tool call per reply: a reply that made several calls becomes one
  /// reply per call, each followed by its result. Calls whose results never came are left out (as
  /// the command line does when it opens a session).
  static List<Map<String, Object?>> toGuiHistory(List<Map<String, Object?>> history) {
    final out = <Map<String, Object?>>[];
    final pending = Queue<Map<String, Object?>>();
    for (final m in history) {
      switch (m['role']) {
        case 'user':
          pending.clear();
          out.add({'type': 'user', 'text': _str(m['content'])});
        case 'assistant':
          pending.clear();
          final calls = _maps(m['tool_calls']);
          final reasoning = m['reasoning'];
          out.add({
            'type': 'assistant',
            'text': _str(m['content']),
            'toolCallJson': calls.isEmpty ? null : _callJson(calls.first),
            if (reasoning is String) 'reasoning': reasoning,
          });
          pending.addAll(calls.skip(1));
        case 'tool':
          out.add({'type': 'tool', 'text': _str(m['content'])});
          if (pending.isNotEmpty) {
            out.add({'type': 'assistant', 'text': '', 'toolCallJson': _callJson(pending.removeFirst())});
          }
      }
    }
    // a call at the end with no result
    if (out.isNotEmpty && out.last['type'] == 'assistant' && out.last['toolCallJson'] != null) {
      final last = out.removeLast();
      if (_str(last['text']).isNotEmpty) out.add({...last, 'toolCallJson': null});
    }
    return out;
  }

  /// The command line's messages for the app's history turns [turns]; [firstIndex] is where the first
  /// of them stands in the whole history (the made-up call ids are numbered by it).
  static List<Map<String, Object?>> toCliMessages(List<Map<String, Object?>> turns, {int firstIndex = 0}) {
    final out = <Map<String, Object?>>[];
    final pending = Queue<(String, String)>();
    for (var i = 0; i < turns.length; i++) {
      final t = turns[i];
      final text = _str(t['text']);
      switch (t['type']) {
        case 'assistant':
          pending.clear();
          final reasoning = t['reasoning'];
          final call = _decodeCall(t['toolCallJson']);
          final calls = <Map<String, Object?>>[];
          if (call != null) {
            final id = 'gui-${firstIndex + i}';
            calls.add({'id': id, 'name': call.$1, 'arguments': jsonEncode(call.$2)});
            pending.add((id, call.$1));
          }
          out.add({
            'role': 'assistant',
            'content': text,
            if (reasoning is String && reasoning.isNotEmpty) 'reasoning': reasoning,
            if (calls.isNotEmpty) 'tool_calls': calls,
          });
        case 'tool':
          if (pending.isNotEmpty) {
            final (id, name) = pending.removeFirst();
            out.add({'role': 'tool', 'tool_call_id': id, 'name': name, 'content': text});
          } else {
            // a result with no call before it cannot be a tool message; keep its text
            out.add({'role': 'user', 'content': text});
          }
        default:
          pending.clear();
          out.add({'role': 'user', 'content': text});
      }
    }
    return out;
  }

  /// Whether the command line's [history] ends with tool calls whose results have not all come.
  static bool hasOpenCalls(List<Map<String, Object?>> history) {
    for (var i = history.length - 1; i >= 0; i--) {
      final m = history[i];
      if (m['role'] != 'assistant') continue;
      final calls = _maps(m['tool_calls']);
      if (calls.isEmpty) return false;
      final answered = {
        for (final r in history.skip(i + 1))
          if (r['role'] == 'tool') r['tool_call_id'],
      };
      return calls.any((c) => !answered.contains(c['id']));
    }
    return false;
  }

  /// How many of [b]'s turns [a] starts with, compared as the model sees them (the text, the call,
  /// the reasoning; the call's JSON spelling does not count).
  static int commonTurns(List<Map<String, Object?>> a, List<Map<String, Object?>> b) {
    final n = a.length < b.length ? a.length : b.length;
    for (var i = 0; i < n; i++) {
      if (_turnKey(a[i]) != _turnKey(b[i])) return i;
    }
    return n;
  }

  /// The first place where the shown messages [a] and [b] differ (their ids do not count).
  static int commonMessages(List<Map<String, Object?>> a, List<Map<String, Object?>> b) {
    final n = a.length < b.length ? a.length : b.length;
    for (var i = 0; i < n; i++) {
      if (_messageKey(a[i]) != _messageKey(b[i])) return i;
    }
    return n;
  }

  /// Chat messages for the command line's messages [history] that the app has not shown yet: each
  /// question, and one reply for what followed it (its text, its thinking, a line per tool run).
  static List<Map<String, Object?>> showMessages(List<Map<String, Object?>> history, {required int timeMs}) {
    final out = <Map<String, Object?>>[];
    Map<String, Object?>? reply;
    for (final m in history) {
      switch (m['role']) {
        case 'user':
          reply = null;
          final images = m['images'];
          out.add({
            'role': 'user',
            'text': _str(m['content']),
            'attachments': [
              if (images is List)
                for (var i = 0; i < images.length; i++) '画像 ${i + 1}',
            ],
            'time': timeMs,
          });
        case 'assistant':
          if (reply == null) {
            reply = {'role': 'assistant', 'text': '', 'thinking': '', 'activities': <Map<String, Object?>>[], 'time': timeMs};
            out.add(reply);
          }
          final text = _str(m['content']).trim();
          if (text.isNotEmpty) reply['text'] = _join(reply['text'] as String, text);
          final reasoning = m['reasoning'];
          if (reasoning is String && reasoning.trim().isNotEmpty) {
            reply['thinking'] = _join(reply['thinking'] as String, reasoning.trim());
          }
          for (final c in _maps(m['tool_calls'])) {
            (reply['activities'] as List).add({
              'tool': _str(c['name']),
              'summary': _callSummary(c['arguments']),
              'links': const <Object?>[],
              'failed': false,
            });
          }
      }
    }
    return out;
  }

  /// The conversation in the shape the app's store saves (`messages`, `history`, `nextId`), or null
  /// when it has no message to show. What the app wrote is shown as it was; what the command line
  /// added after it is shown by [showMessages], dated [modifiedMs] (the first question of a session
  /// the app never saw gets the time the session started).
  static Map<String, Object?>? toSnapshot(CliSession s, {required int modifiedMs}) {
    final fromCli = s.display == null;
    final added = showMessages(s.history.sublist(fromCli ? 0 : s.covered), timeMs: modifiedMs);
    if (fromCli && added.isNotEmpty) {
      final created = DateTime.tryParse(s.created);
      if (created != null) added.first['time'] = created.millisecondsSinceEpoch;
    }
    final shown = [...?s.display, ...added];
    if (shown.isEmpty) return null;
    return {
      'messages': [
        for (var i = 0; i < shown.length; i++) {...shown[i], 'id': i},
      ],
      'history': toGuiHistory(s.history),
      'nextId': shown.length,
    };
  }

  /// A record line (no newline at the end).
  static String line(Map<String, Object?> record) => jsonEncode(record);

  static Map<String, Object?> metaRecord({required String id, required String created, required String cwd, required String model}) =>
      {'t': 'meta', 'id': id, 'created': created, 'cwd': cwd, 'model': model};

  static Map<String, Object?> msgRecord(Map<String, Object?> m) => {'t': 'msg', 'm': m};

  static Map<String, Object?> replaceRecord(List<Map<String, Object?>> history) => {'t': 'replace', 'history': history};

  static Map<String, Object?> titleRecord(String title) => {'t': 'title', 'title': title};

  static Map<String, Object?> guiRecord({required int from, required int hist, required List<Map<String, Object?>> messages}) =>
      {'t': guiKind, 'from': from, 'hist': hist, 'messages': messages};

  static Map<String, Object?> guiMetaRecord({String? provider, String? model, String? ref}) =>
      {'t': guiMetaKind, 'provider': provider, 'model': model, 'ref': ref};

  static String _callJson(Map<String, Object?> call) {
    Object? args = call['arguments'];
    if (args is String) {
      try {
        args = jsonDecode(args);
      } on FormatException {
        args = null;
      }
    }
    return jsonEncode({'name': _str(call['name']), 'arguments': args is Map ? args : const <String, Object?>{}});
  }

  static (String, Map<String, Object?>)? _decodeCall(Object? json) {
    if (json is! String) return null;
    try {
      final decoded = jsonDecode(json);
      if (decoded is! Map || decoded['name'] is! String) return null;
      final args = decoded['arguments'];
      return (decoded['name'] as String, args is Map ? args.cast<String, Object?>() : <String, Object?>{});
    } on FormatException {
      return null;
    }
  }

  /// A short line for a tool run: its first text argument (a command, a path, a query).
  static String _callSummary(Object? arguments) {
    Object? args = arguments;
    if (args is String) {
      try {
        args = jsonDecode(args);
      } on FormatException {
        return _short(args as String);
      }
    }
    if (args is Map) {
      for (final v in args.values) {
        if (v is String && v.trim().isNotEmpty) return _short(v.trim());
      }
    }
    return '';
  }

  static String _short(String s) {
    final firstLine = s.split('\n').first;
    return firstLine.length > 80 ? '${firstLine.substring(0, 80)}…' : firstLine;
  }

  static String _join(String a, String b) => a.isEmpty ? b : '$a\n\n$b';

  static String _turnKey(Map<String, Object?> t) {
    final call = _decodeCall(t['toolCallJson']);
    return jsonEncode([
      t['type'],
      _str(t['text']),
      call == null ? null : [call.$1, call.$2],
      t['type'] == 'assistant' ? (t['reasoning'] ?? '') : '',
    ]);
  }

  static String _messageKey(Map<String, Object?> m) => jsonEncode({...m, 'id': null});

  static bool _isPrefix(List<Map<String, Object?>> a, List<Map<String, Object?>> b) {
    if (a.length > b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (jsonEncode(a[i]) != jsonEncode(b[i])) return false;
    }
    return true;
  }

  static String _str(Object? v) => v is String ? v : '';

  static List<Map<String, Object?>> _maps(Object? value) => [
        for (final entry in (value as List? ?? const []))
          if (entry is Map) entry.cast<String, Object?>(),
      ];
}

/// One session file, as [CliSessionCodec.parse] read it.
class CliSession {
  String id = '';
  String created = '';
  String cwd = '';
  String model = '';
  String title = '';

  /// The model history, in the command line's message JSON (`role`, `content`, ...).
  final List<Map<String, Object?>> history = [];

  /// What the app showed last (`UiMessage` JSON), or null when the app never wrote this session.
  List<Map<String, Object?>>? display;

  /// How many messages of [history] [display] shows; the rest came from the command line after it.
  int covered = 0;

  String? provider;
  String? modelId;
  String? modelRef;
}
