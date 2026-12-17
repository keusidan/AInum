import 'dart:collection';
import 'dart:convert';

/// The command line's session files (`<sessions>/<id>.jsonl`) and the app's conversations, turned
/// into each other.
///
/// A session file is a list of records, one JSON object per line, told apart by `t`. The command
/// line writes `meta`, `msg`, `replace`, `title`, `turn` and `reply`, and skips every line it cannot
/// read. `reply` is written once per turn, after the turn's messages, and says how the reply of turn
/// `turn` went:
///
/// ```json
/// {"t":"reply","turn":3,"started":"2026-12-17T21:40:00.123+09:00","ended":"2026-12-17T21:40:12.456+09:00",
///  "status":"completed","provider":"openai","model":"gpt-5","ref":"openai|gpt-5","agent":"coding",
///  "agent_name":"Coding","thinking_secs":4.2,"usage":{"requests":3,"developer_requests":0,"tools":2,
///  "input_tokens":12340,"output_tokens":512,"cached_tokens":9800,"ms":12333}}
/// ```
///
/// `status` is `completed`, `interrupted` or `failed` (then with `error`); `provider` and `model`
/// answered last; `ref` is the model the conversation keeps (`provider|model`, null when it follows
/// the model in use, left out when the reply said nothing about it); `cached_tokens` is left out when
/// no provider said.
///
/// The app wrote two kinds of its own before the command line wrote whole conversations, and still
/// does for a conversation it answers itself; the command line skips them:
/// - `gui`: what the chat screen shows (its messages, as `UiMessage` JSON), from message `from` on,
///   and how many messages of the model history (`hist`) that covers;
/// - `gui_meta`: which provider and model answered, and the model the conversation keeps (`ref`).
///
/// What the command line wrote is shown as the lines came: each question, and one reply for what
/// followed it, which its `reply` record dates and names (see [showMessages]). A compaction keeps what
/// was shown before it; going back (the same messages, fewer of them) takes the shown ones back too.
///
/// Working on decoded JSON keeps this free of Flutter, as the database layer is.
class CliSessionCodec {
  const CliSessionCodec._();

  /// The record kinds only the app writes.
  static const guiKind = 'gui';
  static const guiMetaKind = 'gui_meta';

  /// The command line's record of how one reply went.
  static const replyKind = 'reply';

  /// The keys a shown reply gets from its `reply` record, besides the ones the app's messages have
  /// (`agent`, `thinkingMs`, `finish`, `time`): who answered, what went wrong, and what it used
  /// (`{requests, developerRequests, tools, inputTokens, outputTokens, cachedTokens?, ms}`, the meter
  /// of the protocol's `turn/completed`).
  static const providerKey = 'providerId';
  static const modelKey = 'modelId';
  static const errorKey = 'error';
  static const usageKey = 'usage';

  /// The pages a reopened reply showed (`title`, `path`, `url`, and the `placeholder` text that stands
  /// for each in the reply's text): the app swaps each placeholder for the page's block, which only it
  /// can make. Not stored.
  static const pagesKey = 'cliPages';

  /// What the command line writes as a user message that is not the user's (it asks the model to go
  /// on, or tells it something): such a message is not shown, and what the model wrote after it
  /// goes on in the same reply.
  static const _appNote = '[from the app]';
  static const _continueReply =
      '[from the app] Continue your previous reply exactly from where it stopped, without repeating the text you already wrote.';
  static const _lengthContinue =
      'The previous response was truncated due to length limits. Please continue exactly from where you stopped, without repeating the text you already wrote.';

  /// Reads a whole session file. Lines that are not JSON objects, and kinds it does not know, are
  /// skipped (as the command line does).
  static CliSession parse(String text) {
    final s = CliSession();
    final shown = s._shown;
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
          if (m is Map) {
            s.history.add(m.cast<String, Object?>());
            shown.add(s.history, s.history.length - 1);
          }
        case 'replace':
          final next = _maps(rec['history']);
          final back = _isPrefix(next, s.history);
          if (s.display != null) {
            // going back (the same messages, fewer of them) takes the shown ones back too; any other
            // rewrite (a summary of the conversation) keeps what is shown and starts after it
            s.covered = back ? (s.covered < next.length ? s.covered : next.length) : next.length;
          }
          s.history
            ..clear()
            ..addAll(next);
          if (back) {
            shown.back(s.history);
          } else {
            shown.keep();
          }
        case 'title':
          s.title = _str(rec['title']);
        case 'turn':
          final n = rec['n'];
          if (n is int) shown.turn(n);
        case replyKind:
          final reply = CliReply.fromRecord(rec);
          if (reply == null) break;
          s.lastReply = reply;
          s.provider = reply.provider;
          s.modelId = reply.model;
          if (reply.refStated) {
            s.modelRef = reply.ref;
            s._refStated = true;
          }
          shown.reply(reply);
        case guiKind:
          final from = rec['from'];
          final hist = rec['hist'];
          final display = s.display ?? <Map<String, Object?>>[];
          final keep = from is int && from >= 0 && from < display.length ? from : display.length;
          s.display = [...display.take(keep), ..._maps(rec['messages'])];
          s.covered = hist is int && hist >= 0 ? hist : s.history.length;
          // what the app shows covers the history up to there; the command line's lines after it are
          // shown after it
          shown.restart(s.history, s.covered < s.history.length ? s.covered : s.history.length);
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
  /// question, and one reply for what followed it (its text, its thinking, a line per tool run). A
  /// message the command line wrote for the model rather than the user wrote (a request to go on, a
  /// note) is not shown, and the reply goes on after it. Every message is dated [timeMs].
  static List<Map<String, Object?>> showMessages(List<Map<String, Object?>> history, {required int timeMs}) {
    final shown = _Shown();
    for (var i = 0; i < history.length; i++) {
      shown.add(history, i);
    }
    return [
      for (final m in shown.messages) {...m, 'time': timeMs},
    ];
  }

  /// The conversation in the shape the app's store saves (`messages`, `history`, `nextId`), or null
  /// when it has no message to show. What the app wrote is shown as it was; what the command line
  /// added after it is shown as its lines came (see [showMessages]), with what its `reply` records
  /// say. A message no record dates gets [modifiedMs] (the first question of a session the app never
  /// saw gets the time the session started).
  static Map<String, Object?>? toSnapshot(CliSession s, {required int modifiedMs}) {
    final fromCli = s.display == null;
    final added = [for (final m in s._shown.messages) Map<String, Object?>.of(m)];
    if (fromCli && added.isNotEmpty && added.first['time'] == null) {
      final created = DateTime.tryParse(s.created);
      if (created != null) added.first['time'] = created.millisecondsSinceEpoch;
    }
    for (final m in added) {
      m['time'] ??= modifiedMs;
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

  /// A `reply` record as the command line writes it (for tests, and for anything that has to write
  /// one in its place). [ref] is written only when [refStated].
  static Map<String, Object?> replyRecord({
    required int turn,
    required String started,
    required String ended,
    String status = 'completed',
    String? error,
    String provider = '',
    String model = '',
    bool refStated = false,
    String? ref,
    String agent = '',
    String agentName = '',
    double thinkingSecs = 0,
    int requests = 0,
    int developerRequests = 0,
    int tools = 0,
    int inputTokens = 0,
    int outputTokens = 0,
    int? cachedTokens,
    int ms = 0,
  }) =>
      {
        't': replyKind,
        'turn': turn,
        'started': started,
        'ended': ended,
        'status': status,
        'error': ?error,
        'provider': provider,
        'model': model,
        if (refStated) 'ref': ref,
        'agent': agent,
        'agent_name': agentName,
        'thinking_secs': thinkingSecs,
        'usage': {
          'requests': requests,
          'developer_requests': developerRequests,
          'tools': tools,
          'input_tokens': inputTokens,
          'output_tokens': outputTokens,
          'cached_tokens': ?cachedTokens,
          'ms': ms,
        },
      };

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

  /// The newest `reply` record, or null when there is none.
  CliReply? lastReply;

  bool _refStated = false;

  /// What the command line's lines after [display] show, built as they came.
  final _Shown _shown = _Shown();

  /// Whether the command line answered in this session: it wrote a `reply` record, and with it the
  /// whole conversation. Where the app runs its chats through the command line, it writes no `gui`
  /// or `gui_meta` record of its own for such a session.
  bool get ranOnCli => lastReply != null;

  /// Whether [modelRef] says which model the conversation keeps (null: it follows the model in use):
  /// a `gui_meta` record said so, or a `reply` record of a turn the app started. Otherwise the session
  /// says nothing about it and the app keeps what it had.
  bool get knowsModelRef => display != null || _refStated;

  /// What the command line's lines show after [display] (or all there is, when the app never wrote
  /// this session), as [CliSessionCodec.toSnapshot] shows it but with no time where no record gave one.
  List<Map<String, Object?>> get shown => [for (final m in _shown.messages) Map<String, Object?>.of(m)];
}

/// One `reply` record of a session file: how the reply of a turn went.
class CliReply {
  const CliReply({
    required this.turn,
    this.started,
    this.ended,
    required this.status,
    this.error,
    required this.provider,
    required this.model,
    this.refStated = false,
    this.ref,
    required this.agent,
    required this.agentName,
    this.thinkingSecs = 0,
    this.requests = 0,
    this.developerRequests = 0,
    this.tools = 0,
    this.inputTokens = 0,
    this.outputTokens = 0,
    this.cachedTokens,
    this.ms = 0,
    this.toolRuns = const [],
    this.blocks = const [],
  });

  final int turn;
  final DateTime? started;
  final DateTime? ended;

  /// `completed`, `interrupted` or `failed`.
  final String status;
  final String? error;
  final String provider;
  final String model;

  /// Whether the record said which model the conversation keeps ([ref], null: the model in use).
  final bool refStated;
  final String? ref;
  final String agent;
  final String agentName;
  final double thinkingSecs;
  final int requests;
  final int developerRequests;
  final int tools;
  final int inputTokens;
  final int outputTokens;
  final int? cachedTokens;
  final int ms;

  /// The tool runs as the screen listed them, as a shown message keeps them (`tool`, `summary`,
  /// `links`, `failed`); empty when the record keeps none (an older command line).
  final List<Map<String, Object?>> toolRuns;

  /// What the screen drew besides the text, in order: `afterChars` (characters of the reply's text
  /// before it), then `markdown`, or `title`, `path` and `url` for a page.
  final List<Map<String, Object?>> blocks;

  /// The finish reason the app stores for [status] (`eog`, `cancelled`, `error`).
  String get finish => switch (status) {
        'completed' => 'eog',
        'interrupted' => 'cancelled',
        _ => 'error',
      };

  /// What the reply used, as a shown message keeps it (the protocol's meter).
  Map<String, Object?> get usage => {
        'requests': requests,
        'developerRequests': developerRequests,
        'tools': tools,
        'inputTokens': inputTokens,
        'outputTokens': outputTokens,
        if (cachedTokens != null) 'cachedTokens': cachedTokens,
        'ms': ms,
      };

  /// [rec] read, or null when it names no turn.
  static CliReply? fromRecord(Map<String, Object?> rec) {
    final turn = rec['turn'];
    if (turn is! int) return null;
    final usage = rec['usage'] is Map ? (rec['usage'] as Map).cast<String, Object?>() : const <String, Object?>{};
    int whole(Object? v) => v is num ? v.toInt() : 0;
    final error = rec['error'];
    final ref = rec['ref'];
    final cached = usage['cached_tokens'];
    final secs = rec['thinking_secs'];
    final toolRuns = <Map<String, Object?>>[
      for (final t in CliSessionCodec._maps(rec['tools']))
        if (CliSessionCodec._str(t['name']).isNotEmpty)
          {
            'tool': CliSessionCodec._str(t['name']),
            'summary': _withDiff(CliSessionCodec._str(t['summary']), t['added'], t['removed']),
            'links': const <Object?>[],
            'failed': t['ok'] != true,
          },
    ];
    final blocks = <Map<String, Object?>>[];
    for (final b in CliSessionCodec._maps(rec['blocks'])) {
      final after = b['after_chars'];
      final at = after is num && after > 0 ? after.toInt() : 0;
      final markdown = b['markdown'];
      final page = b['page'];
      if (markdown is String && markdown.trim().isNotEmpty) {
        blocks.add({'afterChars': at, 'markdown': markdown.trim()});
      } else if (page is Map) {
        final url = page['url'];
        blocks.add({
          'afterChars': at,
          'title': CliSessionCodec._str(page['title']),
          'path': CliSessionCodec._str(page['path']),
          if (url is String && url.isNotEmpty) 'url': url,
        });
      }
    }
    return CliReply(
      turn: turn,
      started: DateTime.tryParse(CliSessionCodec._str(rec['started'])),
      ended: DateTime.tryParse(CliSessionCodec._str(rec['ended'])),
      status: CliSessionCodec._str(rec['status']),
      error: error is String && error.isNotEmpty ? error : null,
      provider: CliSessionCodec._str(rec['provider']),
      model: CliSessionCodec._str(rec['model']),
      refStated: rec.containsKey('ref') && (ref == null || ref is String),
      ref: ref is String ? ref : null,
      agent: CliSessionCodec._str(rec['agent']),
      agentName: CliSessionCodec._str(rec['agent_name']),
      thinkingSecs: secs is num && secs > 0 ? secs.toDouble() : 0,
      requests: whole(usage['requests']),
      developerRequests: whole(usage['developer_requests']),
      tools: whole(usage['tools']),
      inputTokens: whole(usage['input_tokens']),
      outputTokens: whole(usage['output_tokens']),
      cachedTokens: cached is num ? cached.toInt() : null,
      ms: whole(usage['ms']),
      toolRuns: toolRuns,
      blocks: blocks,
    );
  }

  /// A tool run's line with the lines it changed, as the screen showed it (`a.txt（+2 −1）`).
  static String _withDiff(String summary, Object? added, Object? removed) {
    final a = added is num ? added.toInt() : 0;
    final r = removed is num ? removed.toInt() : 0;
    if (a == 0 && r == 0) return summary;
    return '$summary（+$a −$r）';
  }
}

/// One shown message and the messages of the history it was made from (`start` to `end`, not
/// counting `end`); `start` is null once a compaction rewrote the history it came from.
class _Entry {
  _Entry(this.message, this.start, this.end);

  final Map<String, Object?> message;
  int? start;
  int end;

  /// For each message of the command line this reply was made from: its turn, the characters the
  /// turn's replies had written once it was in ([_Shown._chars]), and the length of [message]'s text then.
  final List<(int, int, int)> marks = [];

  /// The turn each of the reply's `activities` came in.
  final List<int> activityTurns = [];

  bool get isReply => message['role'] == 'assistant';
}

/// The chat messages the command line's lines show, built line by line: each question, and one reply
/// for what followed it; the `reply` records add to the replies of their turn.
class _Shown {
  final List<_Entry> _entries = [];

  /// The turn the last `turn` record began, and where its shown messages start: [_born] is the first
  /// message made in it, [_touched] the first one it changed (a reply it went on with comes before).
  int? _turn;

  /// Characters of reply text the turn's messages hold so far (as the command line counts them).
  int _chars = 0;
  int _born = 0;
  int _touched = 0;

  /// The model was asked to go on from where its reply stopped: its next words follow the reply's text
  /// as they are, not as a new paragraph.
  bool _goesOn = false;

  List<Map<String, Object?>> get messages => [for (final e in _entries) e.message];

  /// Shows message [i] of [history].
  void add(List<Map<String, Object?>> history, int i) {
    final m = history[i];
    switch (m['role']) {
      case 'user':
        final content = CliSessionCodec._str(m['content']);
        // a note for the model: the reply goes on after it
        if (content == CliSessionCodec._continueReply || content == CliSessionCodec._lengthContinue) {
          _goesOn = true;
          return;
        }
        if (content.startsWith(CliSessionCodec._appNote)) return;
        _goesOn = false;
        final images = m['images'];
        _entries.add(_Entry({
          'role': 'user',
          'text': content,
          'attachments': [
            if (images is List)
              for (var i = 0; i < images.length; i++) '画像 ${i + 1}',
          ],
        }, i, i + 1));
      case 'assistant':
        if (_entries.isEmpty || !_entries.last.isReply) {
          _entries.add(_Entry({'role': 'assistant', 'text': '', 'thinking': '', 'activities': <Map<String, Object?>>[]}, i, i + 1));
        }
        final entry = _entries.last;
        entry.end = i + 1;
        if (_entries.length - 1 < _touched) _touched = _entries.length - 1;
        final reply = entry.message;
        final content = CliSessionCodec._str(m['content']);
        final before = reply['text'] as String;
        if (_goesOn && before.isNotEmpty && content.trim().isNotEmpty) {
          reply['text'] = '$before${content.trimRight()}';
        } else if (content.trim().isNotEmpty) {
          reply['text'] = CliSessionCodec._join(before, content.trim());
        }
        _goesOn = false;
        final reasoning = m['reasoning'];
        if (reasoning is String && reasoning.trim().isNotEmpty) {
          reply['thinking'] = CliSessionCodec._join(reply['thinking'] as String, reasoning.trim());
        }
        _chars += content.runes.length;
        entry.marks.add((_turn ?? -1, _chars, (reply['text'] as String).length));
        for (final c in CliSessionCodec._maps(m['tool_calls'])) {
          entry.activityTurns.add(_turn ?? -1);
          (reply['activities'] as List).add({
            'tool': CliSessionCodec._str(c['name']),
            'summary': CliSessionCodec._callSummary(c['arguments']),
            'links': const <Object?>[],
            'failed': false,
          });
        }
      case 'tool':
        // a result belongs to the reply that asked for it
        if (_entries.isNotEmpty && _entries.last.isReply) _entries.last.end = i + 1;
    }
  }

  /// The history went back to [history], which the one before started with: what was shown of the
  /// messages that are gone is taken back (a reply cut in the middle is shown again up to there).
  void back(List<Map<String, Object?>> history) {
    final length = history.length;
    while (_entries.isNotEmpty) {
      final last = _entries.last;
      final start = last.start;
      if (start == null || last.end <= length) break;
      _entries.removeLast();
      if (start < length) {
        for (var i = start; i < length; i++) {
          add(history, i);
        }
        break;
      }
    }
    _clamp();
  }

  /// The history was rewritten (a compaction): what is shown stays, and what comes next is shown after it.
  void keep() {
    for (final e in _entries) {
      e.start = null;
    }
  }

  /// What the app showed covers [history] up to [from]: what is shown here starts again after it.
  void restart(List<Map<String, Object?>> history, int from) {
    _entries.clear();
    _turn = null;
    _goesOn = false;
    for (var i = from; i < history.length; i++) {
      add(history, i);
    }
    _clamp();
  }

  void turn(int n) {
    _turn = n;
    _chars = 0;
    _born = _touched = _entries.length;
  }

  /// Puts what [reply] says on the replies of its turn: who answered on each, and on the last one how
  /// long the model thought, what the reply used and how it ended (added to what the reply had, when
  /// the turn went on with a reply of an earlier one). A failed turn that wrote no reply gets an
  /// empty one, to show how it ended.
  void reply(CliReply reply) {
    if (reply.turn != _turn) return;
    _clamp();
    final time = reply.started?.millisecondsSinceEpoch;
    if (time != null) {
      for (var i = _born; i < _entries.length; i++) {
        _entries[i].message['time'] ??= time;
      }
    }
    var entries = [
      for (var i = _touched; i < _entries.length; i++)
        if (_entries[i].isReply) _entries[i],
    ];
    if (entries.isEmpty) {
      if (reply.status != 'failed') return;
      final at = _entries.isEmpty ? 0 : _entries.last.end;
      final failed = <String, Object?>{'role': 'assistant', 'text': '', 'thinking': '', 'activities': <Map<String, Object?>>[], 'time': time};
      _entries.add(_Entry(failed, at, at));
      entries = [_entries.last];
    }
    final replies = [for (final e in entries) e.message];
    _putToolRuns(entries, reply);
    _putBlocks(entries, reply);
    for (final m in replies) {
      if (reply.agentName.isNotEmpty) m['agent'] = reply.agentName;
      m[CliSessionCodec.providerKey] = reply.provider;
      m[CliSessionCodec.modelKey] = reply.model;
    }
    final last = replies.last;
    final earlierMs = last['thinkingMs'];
    last['thinkingMs'] = (earlierMs is num ? earlierMs.toInt() : 0) + (reply.thinkingSecs * 1000).round();
    final earlier = last[CliSessionCodec.usageKey];
    last[CliSessionCodec.usageKey] = earlier is Map ? _sum(earlier.cast<String, Object?>(), reply.usage) : reply.usage;
    last['finish'] = reply.finish;
    if (reply.status == 'failed' && reply.error != null) {
      last[CliSessionCodec.errorKey] = reply.error;
    } else {
      last.remove(CliSessionCodec.errorKey);
    }
  }

  /// The tool runs of [reply]'s record take the place of the lines its messages' tool calls made (the
  /// record has what the screen showed: the tool's own line, the lines a file tool changed, whether it
  /// failed). Each reply keeps as many lines as it had; any more go on the last one.
  void _putToolRuns(List<_Entry> entries, CliReply reply) {
    if (reply.toolRuns.isEmpty) return;
    var next = 0;
    for (final e in entries) {
      final activities = (e.message['activities'] as List?) ?? <Object?>[];
      final kept = <Object?>[];
      final keptTurns = <int>[];
      for (var i = 0; i < activities.length; i++) {
        final turn = i < e.activityTurns.length ? e.activityTurns[i] : -1;
        if (turn != reply.turn) {
          kept.add(activities[i]);
          keptTurns.add(turn);
        } else if (next < reply.toolRuns.length) {
          kept.add(Map<String, Object?>.of(reply.toolRuns[next++]));
          keptTurns.add(turn);
        }
      }
      e.message['activities'] = kept;
      e.activityTurns
        ..clear()
        ..addAll(keptTurns);
    }
    final last = entries.last;
    final rest = reply.toolRuns.skip(next).toList();
    if (rest.isEmpty) return;
    (last.message['activities'] as List).addAll([for (final r in rest) Map<String, Object?>.of(r)]);
    last.activityTurns.addAll([for (final _ in rest) reply.turn]);
  }

  /// The blocks of [reply]'s record go into the text where they came: after the message of the command
  /// line whose text they followed, or at the end of the last reply when no message reached that far.
  /// A page goes in as a placeholder the app swaps for the page ([CliSessionCodec.pagesKey]).
  void _putBlocks(List<_Entry> entries, CliReply reply) {
    if (reply.blocks.isEmpty) return;
    final inserts = Map<_Entry, List<(int, String)>>.identity();
    for (final b in reply.blocks) {
      final after = b['afterChars'] as int;
      _Entry? at;
      var pos = 0;
      for (final e in entries) {
        for (final (turn, chars, length) in e.marks) {
          if (turn == reply.turn && chars >= after) {
            at = e;
            pos = length;
            break;
          }
        }
        if (at != null) break;
      }
      if (at == null) {
        at = entries.last;
        pos = (at.message['text'] as String).length;
      }
      final markdown = b['markdown'];
      String text;
      if (markdown is String) {
        text = markdown;
      } else {
        final title = b['title'] as String;
        final path = b['path'] as String;
        text = '（ページ: ${title.isNotEmpty ? title : path}）';
        final pages = (at.message[CliSessionCodec.pagesKey] as List?) ?? <Object?>[];
        pages.add({'placeholder': text, 'title': title, 'path': path, if (b['url'] != null) 'url': b['url']});
        at.message[CliSessionCodec.pagesKey] = pages;
      }
      (inserts[at] ??= []).add((pos, text));
    }
    for (final MapEntry(key: e, value: list) in inserts.entries) {
      final old = e.message['text'] as String;
      final out = StringBuffer();
      var from = 0;
      // the same place keeps the blocks' order
      final sorted = [for (var i = 0; i < list.length; i++) (list[i].$1, i, list[i].$2)]
        ..sort((a, b) => a.$1 != b.$1 ? a.$1.compareTo(b.$1) : a.$2.compareTo(b.$2));
      for (final (pos, _, block) in sorted) {
        final at = pos.clamp(from, old.length);
        final before = '$out${old.substring(from, at)}';
        out
          ..clear()
          ..write(before.trim().isEmpty ? block : '${before.trimRight()}\n\n$block');
        from = at;
      }
      final rest = old.substring(from);
      if (rest.trim().isNotEmpty) {
        out.write(rest.startsWith('\n') ? '\n\n${rest.trimLeft()}' : '\n\n$rest');
      }
      e.message['text'] = out.toString();
    }
  }

  void _clamp() {
    if (_born > _entries.length) _born = _entries.length;
    if (_touched > _entries.length) _touched = _entries.length;
  }

  static Map<String, Object?> _sum(Map<String, Object?> a, Map<String, Object?> b) => {
        for (final key in {...a.keys, ...b.keys})
          key: (a[key] is num ? (a[key] as num).toInt() : 0) + (b[key] is num ? (b[key] as num).toInt() : 0),
      };
}
