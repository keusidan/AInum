import 'dart:convert';

import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/data/cli_session_codec.dart';
import 'package:flutter_test/flutter_test.dart';

String _lines(List<Map<String, Object?>> records) => records.map(jsonEncode).join('\n');

Map<String, Object?> _msg(String role, String content, {List<Map<String, Object?>>? calls, String? callId}) => {
      't': 'msg',
      'm': {
        'role': role,
        'content': content,
        'tool_calls': ?calls,
        if (callId != null) ...{'tool_call_id': callId, 'name': 'read_file'},
      },
    };

Map<String, Object?> _turn(int n) => {'t': 'turn', 'n': n};

const _meta = {'t': 'meta', 'id': 's', 'created': '2026-12-17T21:00:00+09:00', 'cwd': '/w', 'model': 'fake|m1'};

Map<String, Object?> _reply(
  int turn, {
  String status = 'completed',
  String? error,
  bool refStated = true,
  String? ref,
  double thinkingSecs = 0,
  int requests = 1,
  int inputTokens = 10,
  int outputTokens = 3,
  int? cachedTokens,
  String started = '2026-12-17T21:00:10+09:00',
}) =>
    CliSessionCodec.replyRecord(
      turn: turn,
      started: started,
      ended: '2026-12-17T21:00:20+09:00',
      status: status,
      error: error,
      provider: 'fake',
      model: 'm1',
      refStated: refStated,
      ref: ref,
      agent: 'coding',
      agentName: 'Coding',
      thinkingSecs: thinkingSecs,
      requests: requests,
      inputTokens: inputTokens,
      outputTokens: outputTokens,
      cachedTokens: cachedTokens,
      ms: 10000,
    );

int _ms(String time) => DateTime.parse(time).millisecondsSinceEpoch;

/// How the app read a session before the command line wrote `reply` records: what the app showed
/// (its `gui` records), then what the command line added after it, all dated the file's time.
Map<String, Object?>? _readBefore(String text, {required int modifiedMs}) {
  final history = <Map<String, Object?>>[];
  List<Map<String, Object?>>? display;
  var covered = 0;
  var created = '';
  List<Map<String, Object?>> maps(Object? v) => [for (final e in (v as List? ?? const [])) if (e is Map) e.cast<String, Object?>()];
  bool isPrefix(List<Map<String, Object?>> a, List<Map<String, Object?>> b) =>
      a.length <= b.length && [for (var i = 0; i < a.length; i++) jsonEncode(a[i]) == jsonEncode(b[i])].every((x) => x);
  for (final line in const LineSplitter().convert(text)) {
    final rec = (jsonDecode(line) as Map).cast<String, Object?>();
    switch (rec['t']) {
      case 'meta':
        created = rec['created'] as String;
      case 'msg':
        history.add((rec['m'] as Map).cast());
      case 'replace':
        final next = maps(rec['history']);
        if (display != null) covered = isPrefix(next, history) ? (covered < next.length ? covered : next.length) : next.length;
        history
          ..clear()
          ..addAll(next);
      case 'gui':
        final from = rec['from'] as int;
        final shown = display ?? <Map<String, Object?>>[];
        display = [...shown.take(from < shown.length ? from : shown.length), ...maps(rec['messages'])];
        covered = rec['hist'] as int;
    }
  }
  if (covered > history.length) covered = history.length;
  final added = CliSessionCodec.showMessages(history.sublist(display == null ? 0 : covered), timeMs: modifiedMs);
  if (display == null && added.isNotEmpty) added.first['time'] = DateTime.parse(created).millisecondsSinceEpoch;
  final shown = [...?display, ...added];
  if (shown.isEmpty) return null;
  return {
    'messages': [for (var i = 0; i < shown.length; i++) {...shown[i], 'id': i}],
    'history': CliSessionCodec.toGuiHistory(history),
    'nextId': shown.length,
  };
}

void main() {
  const modified = 1800000000000;

  group('files without reply records', () {
    final appShown = [
      {'id': 0, 'role': 'user', 'text': 'hello', 'time': 1700000000000},
      {'id': 1, 'role': 'assistant', 'text': 'hi', 'thinkingMs': 1200, 'finish': 'eog', 'agent': 'General Chat', 'time': 1700000001000},
    ];
    final files = <String, List<Map<String, Object?>>>{
      'written by the app': [
        _meta,
        {'t': 'title', 'title': 'T'},
        _msg('user', 'hello'),
        _msg('assistant', 'hi'),
        CliSessionCodec.guiMetaRecord(provider: 'p', model: 'm', ref: 'p|m'),
        CliSessionCodec.guiRecord(from: 0, hist: 2, messages: appShown),
      ],
      'the app, then the command line': [
        _meta,
        _msg('user', 'hello'),
        _msg('assistant', 'hi'),
        CliSessionCodec.guiMetaRecord(provider: 'p', model: 'm'),
        CliSessionCodec.guiRecord(from: 0, hist: 2, messages: appShown),
        _turn(1),
        _msg('user', 'from cli'),
        _msg('assistant', '', calls: [
          {'id': 'c', 'name': 'read_file', 'arguments': '{"path":"a"}'},
        ]),
        _msg('tool', 'x', callId: 'c'),
        _msg('assistant', 'cli answer'),
      ],
      'the app went back over the command line': [
        _meta,
        _msg('user', 'hello'),
        _msg('assistant', 'hi'),
        CliSessionCodec.guiRecord(from: 0, hist: 2, messages: appShown),
        _msg('user', 'from cli'),
        _msg('assistant', 'cli answer'),
        CliSessionCodec.replaceRecord([
          {'role': 'user', 'content': 'hello'},
          {'role': 'assistant', 'content': 'hi'},
          {'role': 'user', 'content': 'from cli'},
        ]),
        _msg('assistant', 'again'),
        CliSessionCodec.guiRecord(from: 1, hist: 4, messages: [
          {'id': 1, 'role': 'assistant', 'text': 'changed', 'time': 1700000002000},
        ]),
        _msg('user', 'last'),
      ],
      'only the command line, before reply records': [
        _meta,
        _turn(1),
        {'t': 'title', 'title': 'q'},
        _msg('user', 'q'),
        _msg('assistant', 'a'),
        _turn(2),
        _msg('user', 'q2'),
        _msg('assistant', 'a2'),
      ],
      'only the command line, going back': [
        _meta,
        _msg('user', 'q'),
        _msg('assistant', 'a'),
        CliSessionCodec.replaceRecord([
          {'role': 'user', 'content': 'q'},
        ]),
        _msg('assistant', 'b'),
      ],
    };
    for (final MapEntry(key: name, value: records) in files.entries) {
      test('read as before: $name', () {
        final text = _lines(records);
        final s = CliSessionCodec.parse(text);
        expect(CliSessionCodec.toSnapshot(s, modifiedMs: modified), _readBefore(text, modifiedMs: modified));
        expect(s.ranOnCli, isFalse);
        expect(s.knowsModelRef, s.display != null);
      });
    }

    test('what the app wrote keeps its provider, model and kept model', () {
      final s = CliSessionCodec.parse(_lines(files['written by the app']!));
      expect((s.provider, s.modelId, s.modelRef, s.knowsModelRef), ('p', 'm', 'p|m', true));
      expect(s.display, hasLength(2));
      expect(s.covered, 2);
    });
  });

  group('reply records', () {
    // a session as the command line writes it through the app's turns: a reply with a tool, that reply
    // again, then continued with a model the conversation keeps, then a new question
    final written = [
      _meta,
      _turn(1),
      {'t': 'title', 'title': 'question'},
      _msg('user', 'question'),
      _msg('assistant', '', calls: [
        {'id': 'call_1', 'name': 'read_file', 'arguments': '{"path":"a.txt"}'},
      ]),
      _msg('tool', '1│x', callId: 'call_1'),
      _msg('assistant', 'first answer'),
      _reply(1, requests: 2, started: '2026-12-17T21:00:10+09:00'),
      CliSessionCodec.replaceRecord([
        {'role': 'user', 'content': 'question'},
      ]),
      _turn(2),
      {'t': 'msg', 'm': {'role': 'assistant', 'content': 'second answer', 'reasoning': 'hmm'}},
      _reply(2, thinkingSecs: 1.5, cachedTokens: 4, started: '2026-12-17T21:01:00+09:00'),
      _msg('user', '[from the app] Continue your previous reply exactly from where it stopped, without repeating the text you already wrote.'),
      _turn(3),
      _msg('assistant', ' and the rest'),
      _reply(3, ref: 'fake|m1', thinkingSecs: 0.5, started: '2026-12-17T21:02:00+09:00'),
      _turn(4),
      _msg('user', 'next'),
      _msg('assistant', 'summary'),
      _reply(4, started: '2026-12-17T21:03:00+09:00'),
    ];

    test('each reply is named, dated and measured by its record', () {
      final s = CliSessionCodec.parse(_lines(written));
      expect(s.ranOnCli, isTrue);
      expect((s.provider, s.modelId), ('fake', 'm1'));
      // the last turn followed the model in use
      expect((s.modelRef, s.knowsModelRef), (null, true));
      expect(s.lastReply!.turn, 4);
      final snap = CliSessionCodec.toSnapshot(s, modifiedMs: modified)!;
      final shown = (snap['messages'] as List).cast<Map<String, Object?>>();
      expect([for (final m in shown) m['text']], ['question', 'second answer and the rest', 'next', 'summary']);
      // the first reply went with going back; its question keeps the time of the turn that asked it
      expect(shown[0]['time'], _ms('2026-12-17T21:00:10+09:00'));
      final again = shown[1];
      expect(again['time'], _ms('2026-12-17T21:01:00+09:00'));
      expect(again['agent'], 'Coding');
      expect((again[CliSessionCodec.providerKey], again[CliSessionCodec.modelKey]), ('fake', 'm1'));
      expect(again['thinking'], 'hmm');
      // the continued reply adds the second turn's thinking and usage to the first's
      expect(again['thinkingMs'], 2000);
      expect(again[CliSessionCodec.usageKey], {
        'requests': 2,
        'developerRequests': 0,
        'tools': 0,
        'inputTokens': 20,
        'outputTokens': 6,
        'cachedTokens': 4,
        'ms': 20000,
      });
      expect(again['finish'], 'eog');
      expect(again.containsKey(CliSessionCodec.errorKey), isFalse);
      expect(shown[2]['time'], _ms('2026-12-17T21:03:00+09:00'));
      expect((shown[3][CliSessionCodec.usageKey] as Map).containsKey('cachedTokens'), isFalse);
      // the history is the model's, whole
      expect((snap['history'] as List).length, 6);
      // and the app reads the messages as its own
      final back = ConversationSnapshot.fromJson(snap);
      expect(back.messages[1].thinkingMs, 2000);
      expect(back.messages[1].agent, 'Coding');
      expect(back.messages[1].time, DateTime.fromMillisecondsSinceEpoch(_ms('2026-12-17T21:01:00+09:00')));
    });

    test('a failed turn with no reply shows one with its error, and an interrupted one its end', () {
      final s = CliSessionCodec.parse(_lines([
        _meta,
        _turn(1),
        _msg('user', 'q'),
        _reply(1, status: 'failed', error: 'no API key for fake', requests: 0, inputTokens: 0, outputTokens: 0),
        _turn(2),
        _msg('user', 'q again'),
        _msg('assistant', 'partial\n\n(stopped here)'),
        _reply(2, status: 'interrupted'),
      ]));
      final shown = (CliSessionCodec.toSnapshot(s, modifiedMs: modified)!['messages'] as List).cast<Map<String, Object?>>();
      expect([for (final m in shown) m['role']], ['user', 'assistant', 'user', 'assistant']);
      expect(shown[1]['text'], '');
      expect(shown[1]['finish'], 'error');
      expect(shown[1][CliSessionCodec.errorKey], 'no API key for fake');
      expect(shown[3]['finish'], 'cancelled');
      expect(shown[3].containsKey(CliSessionCodec.errorKey), isFalse);
      expect(s.lastReply!.finish, 'cancelled');
    });

    test('a reply that went on after a failure is no longer failed', () {
      final s = CliSessionCodec.parse(_lines([
        _meta,
        _turn(1),
        _msg('user', 'q'),
        _reply(1, status: 'failed', error: 'down'),
        // answered again: nothing after the question to drop, so no replace
        _turn(2),
        _msg('assistant', 'fine now'),
        _reply(2),
      ]));
      final shown = (CliSessionCodec.toSnapshot(s, modifiedMs: modified)!['messages'] as List).cast<Map<String, Object?>>();
      expect(shown, hasLength(2));
      expect(shown[1]['text'], 'fine now');
      expect(shown[1]['finish'], 'eog');
      expect(shown[1].containsKey(CliSessionCodec.errorKey), isFalse);
    });

    test('a compaction keeps what was shown, and text sent meanwhile is a question of its own', () {
      final s = CliSessionCodec.parse(_lines([
        _meta,
        _turn(1),
        _msg('user', 'one'),
        _msg('assistant', 'answer one'),
        _reply(1),
        _turn(2),
        _msg('user', 'two'),
        _msg('assistant', 'working', calls: [
          {'id': 'c', 'name': 'read_file', 'arguments': '{}'},
        ]),
        _msg('tool', 'x', callId: 'c'),
        // the history grew too long in the middle of the reply
        CliSessionCodec.replaceRecord([
          {'role': 'user', 'content': '[from the app] summary of the conversation'},
          {'role': 'user', 'content': 'two'},
        ]),
        _msg('assistant', 'went on'),
        _msg('user', 'also this'),
        _msg('assistant', 'and that'),
        _reply(2, thinkingSecs: 2),
      ]));
      final shown = (CliSessionCodec.toSnapshot(s, modifiedMs: modified)!['messages'] as List).cast<Map<String, Object?>>();
      expect([for (final m in shown) m['text']], ['one', 'answer one', 'two', 'working\n\nwent on', 'also this', 'and that']);
      // who answered is on both replies of the turn; how long it thought and what it used on the last
      expect(shown[3]['agent'], 'Coding');
      expect(shown[3].containsKey('thinkingMs'), isFalse);
      expect(shown[5]['thinkingMs'], 2000);
      expect(shown[4]['time'], _ms('2026-12-17T21:00:10+09:00'));
      expect(s.history, hasLength(5));
    });

    test('a record of another turn, or of a turn the app wrote over, is not put anywhere', () {
      final s = CliSessionCodec.parse(_lines([
        _meta,
        _turn(1),
        _msg('user', 'q'),
        _msg('assistant', 'a'),
        _reply(7),
      ]));
      final shown = CliSessionCodec.toSnapshot(s, modifiedMs: modified)!['messages'] as List;
      expect((shown[1] as Map).containsKey(CliSessionCodec.providerKey), isFalse);
      expect(s.ranOnCli, isTrue);
    });

    test('a terminal reply says nothing about the kept model, an app turn does', () {
      final base = [_meta, CliSessionCodec.guiMetaRecord(provider: 'p', model: 'm', ref: 'p|m'), _turn(1), _msg('user', 'q'), _msg('assistant', 'a')];
      var s = CliSessionCodec.parse(_lines([...base, _reply(1, refStated: false)]));
      expect((s.modelRef, s.provider), ('p|m', 'fake'));
      expect(s.lastReply!.refStated, isFalse);
      s = CliSessionCodec.parse(_lines([...base, _reply(1, ref: 'fake|m1')]));
      expect((s.modelRef, s.knowsModelRef), ('fake|m1', true));
      s = CliSessionCodec.parse(_lines([...base, _reply(1)]));
      expect((s.modelRef, s.knowsModelRef), (null, true));
    });

    test('the record is read as the command line writes it', () {
      // a line written by the command line (cli/src/session.rs ReplyRecord)
      const line = '{"t":"reply","turn":1,"started":"2026-12-17T12:48:02.315324554+00:00","ended":"2026-12-17T12:48:02.330163090+00:00",'
          '"status":"failed","error":"boom","provider":"fake","model":"m1","ref":null,"agent":"coding","agent_name":"Coding",'
          '"thinking_secs":0.25,"usage":{"requests":2,"developer_requests":1,"tools":1,"input_tokens":10,"output_tokens":3,"cached_tokens":2,"ms":14}}';
      final r = CliSessionCodec.parse(line).lastReply!;
      expect((r.turn, r.status, r.error, r.provider, r.model, r.refStated, r.ref), (1, 'failed', 'boom', 'fake', 'm1', true, null));
      expect((r.agent, r.agentName, r.thinkingSecs), ('coding', 'Coding', 0.25));
      expect(r.usage, {'requests': 2, 'developerRequests': 1, 'tools': 1, 'inputTokens': 10, 'outputTokens': 3, 'cachedTokens': 2, 'ms': 14});
      expect(r.started, DateTime.parse('2026-12-17T12:48:02.315324Z'));
      // and the builder writes the same keys
      expect(
        CliSessionCodec.replyRecord(
          turn: 1,
          started: '2026-12-17T12:48:02.315324554+00:00',
          ended: '2026-12-17T12:48:02.330163090+00:00',
          status: 'failed',
          error: 'boom',
          provider: 'fake',
          model: 'm1',
          refStated: true,
          agent: 'coding',
          agentName: 'Coding',
          thinkingSecs: 0.25,
          requests: 2,
          developerRequests: 1,
          tools: 1,
          inputTokens: 10,
          outputTokens: 3,
          cachedTokens: 2,
          ms: 14,
        ),
        jsonDecode(line),
      );
    });
  });

  test('a reopened reply gets back the tool runs and the blocks the screen showed', () {
    final reply = _reply(1)
      ..['tools'] = [
        {'name': 'edit_file', 'summary': 'a.txt', 'ok': true, 'added': 2, 'removed': 1},
        {'name': 'show', 'summary': 'Chart', 'ok': false},
      ]
      ..['blocks'] = [
        {'after_chars': 6, 'markdown': '**plan**'},
        {'after_chars': 6, 'page': {'title': 'Chart', 'path': '/w/c.html'}},
        {'after_chars': 99, 'markdown': 'late'},
      ];
    final text = _lines([
      _meta,
      _turn(1),
      _msg('user', 'do it'),
      _msg('assistant', 'First ', calls: [
        {'id': 'c1', 'name': 'edit_file', 'arguments': '{"path":"a.txt"}'},
      ]),
      _msg('tool', 'ok', callId: 'c1'),
      _msg('assistant', 'Then.', calls: [
        {'id': 'c2', 'name': 'show', 'arguments': '{"title":"Chart"}'},
      ]),
      _msg('tool', 'ok', callId: 'c2'),
      _msg('assistant', 'Done.'),
      reply,
    ]);
    final snap = CliSessionCodec.toSnapshot(CliSessionCodec.parse(text), modifiedMs: 0)!;
    final answer = (snap['messages'] as List).cast<Map<String, Object?>>().last;
    expect(answer['text'], 'First\n\n**plan**\n\n（ページ: Chart）\n\nThen.\n\nDone.\n\nlate');
    expect(answer[CliSessionCodec.pagesKey], [
      {'placeholder': '（ページ: Chart）', 'title': 'Chart', 'path': '/w/c.html'},
    ]);
    final activities = (answer['activities'] as List).cast<Map>();
    expect([for (final a in activities) a['summary']], ['a.txt（+2 −1）', 'Chart']);
    expect([for (final a in activities) a['failed']], [false, true]);
  });
}

