import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/data/cli_session_codec.dart';
import 'package:arce_ai/services/app_server.dart';
import 'package:arce_ai/services/app_server_sessions.dart';
import 'package:arce_ai/services/cli_sessions.dart';
import 'package:arce_ai/services/conversation_database.dart';
import 'package:arce_ai/services/session_store.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// The session methods of `ainum app-server`, in memory: files as text, revisions as
/// `<mtime ms>:<size>`, and a write with an old revision refused as a conflict.
class FakeSessionServer implements AppServerLink {
  FakeSessionServer({this.dir = '/home/a/.local/share/ainum/sessions'});

  final String dir;
  final files = <String, String>{};
  final mtimes = <String, int>{};

  /// Revisions given outright (a file as an earlier version of the app noted it).
  final fixed = <String, String>{};
  final trashed = <String>[];
  final calls = <String>[];
  var appends = 0;
  var conflicts = 0;
  var _clock = 1700000000000;

  /// Runs just before the next append is checked, as the command line writing at that moment would.
  void Function()? beforeAppend;

  final _out = StreamController<String>.broadcast();
  final _done = Completer<String>();

  String? revisionOf(String id) {
    final text = files[id];
    if (text == null) return null;
    return fixed[id] ?? '${mtimes[id]}:${utf8.encode(text).length}';
  }

  /// The command line (or someone in a terminal) adds [text] to the file [id].
  void cliAppends(String id, String text) {
    files[id] = (files[id] ?? '') + text;
    mtimes[id] = ++_clock;
    fixed.remove(id);
  }

  void cliRemoves(String id) {
    files.remove(id);
    mtimes.remove(id);
  }

  void notifyChanged(List<String> ids) => _out.add(jsonEncode({
        'jsonrpc': '2.0',
        'method': 'sessions/changed',
        'params': {
          'changed': [
            for (final id in ids) {'id': id, 'revision': revisionOf(id), 'modified': mtimes[id]},
          ],
          'gone': <String>[],
        },
      }));

  List<Map<String, Object?>> records(String id) => [
        for (final line in const LineSplitter().convert(files[id] ?? ''))
          if (line.trim().isNotEmpty) (jsonDecode(line) as Map).cast<String, Object?>(),
      ];

  @override
  Stream<String> get lines => _out.stream;

  @override
  Future<String> get done => _done.future;

  @override
  Future<void> close() async {
    if (!_done.isCompleted) _done.complete('closed');
  }

  @override
  void send(String line) {
    final m = jsonDecode(line) as Map;
    final method = m['method'] as String;
    final params = (m['params'] as Map?) ?? {};
    calls.add(method);
    Object? result;
    Map<String, Object?>? error;
    final id = params['id'];
    if (method.startsWith('sessions/') && method != 'sessions/list' && (id is! String || !validSessionId(id))) {
      error = {'code': -32602, 'message': 'invalid session id'};
    } else {
      switch (method) {
        case 'initialize':
          result = {'protocolVersion': appServerProtocol, 'version': 'test'};
        case 'sessions/list':
          result = {
            'dir': dir,
            'sessions': [
              for (final id in files.keys) {'id': id, 'revision': revisionOf(id), 'modified': mtimes[id]},
            ],
          };
        case 'sessions/read':
          result = {'text': files[id], 'revision': revisionOf(id as String), 'modified': mtimes[id]};
        case 'sessions/append':
          final hook = beforeAppend;
          beforeAppend = null;
          hook?.call();
          final text = params['text'] as String;
          final bad = const LineSplitter().convert(text).any((l) {
            if (l.trim().isEmpty) return false;
            try {
              return jsonDecode(l) is! Map;
            } on FormatException {
              return true;
            }
          });
          if (bad) {
            error = {'code': -32005, 'message': 'not a session'};
          } else if (params['baseRevision'] != revisionOf(id as String)) {
            conflicts++;
            error = {
              'code': -32001,
              'message': 'changed',
              'data': {'revision': revisionOf(id), 'modified': mtimes[id]},
            };
          } else {
            appends++;
            final old = files[id] ?? '';
            files[id] = '$old${old.isEmpty || old.endsWith('\n') ? '' : '\n'}$text\n';
            mtimes[id] = ++_clock;
            fixed.remove(id);
            result = {'revision': revisionOf(id), 'modified': mtimes[id]};
          }
        case 'sessions/rename':
          if (files.containsKey(id)) {
            files[id as String] = '${files[id]}${jsonEncode({'t': 'title', 'title': params['title']})}\n';
            mtimes[id] = ++_clock;
            fixed.remove(id);
          }
          result = {'revision': revisionOf(id as String), 'modified': mtimes[id]};
        case 'sessions/delete':
          final had = files.remove(id) != null;
          mtimes.remove(id);
          if (had) trashed.add(id as String);
          result = {'deleted': had};
        default:
          error = {'code': -32601, 'message': 'no such method'};
      }
    }
    scheduleMicrotask(() => _out.add(jsonEncode({
          'jsonrpc': '2.0',
          'id': m['id'],
          if (error != null) 'error': error else 'result': result,
        })));
  }
}

/// Stamps kept in memory, as the app keeps them in a file or the browser's storage.
class MemoryState implements SessionStateStorage {
  String? text;

  @override
  Future<String?> read() async => text;

  @override
  Future<void> write(String text) async => this.text = text;
}

Map<String, Object?> _ui(int id, String role, String text, {int time = 1700000000000}) =>
    {'id': id, 'role': role, 'text': text, 'time': time};

ConversationSnapshot _snapshot(List<Map<String, Object?>> messages, List<Map<String, Object?>> history) =>
    ConversationSnapshot.fromJson({'messages': messages, 'history': history, 'nextId': messages.length});

String _line(Map<String, Object?> record) => '${jsonEncode(record)}\n';

void main() {
  late Directory tmp;
  late FakeSessionServer server;
  late AppServerClient client;
  late MemoryState state;
  late ConversationDatabase db;

  AppServerSessions makeStore() => AppServerSessions(client, state: state, cwd: '/workspace');

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    tmp = await Directory.systemTemp.createTemp('app_server_sessions_test');
    server = FakeSessionServer();
    client = await AppServerClient.open(server);
    state = MemoryState();
    db = await ConversationDatabase.open(supportDirectory: Directory('${tmp.path}/support'), cli: (_) => makeStore());
  });

  tearDown(() async {
    db.close();
    await client.close();
    await tmp.delete(recursive: true);
  });

  final first = _snapshot([
    _ui(0, 'user', 'hello there'),
    _ui(1, 'assistant', 'hi'),
  ], [
    {'type': 'user', 'text': 'hello there'},
    {'type': 'assistant', 'text': 'hi', 'toolCallJson': null},
  ]);

  final longer = _snapshot([
    _ui(0, 'user', 'hello there'),
    _ui(1, 'assistant', 'hi'),
    _ui(2, 'user', 'more'),
    _ui(3, 'assistant', 'ok'),
  ], [
    {'type': 'user', 'text': 'hello there'},
    {'type': 'assistant', 'text': 'hi', 'toolCallJson': null},
    {'type': 'user', 'text': 'more'},
    {'type': 'assistant', 'text': 'ok', 'toolCallJson': null},
  ]);

  test('a saved conversation is created through the server, and goes on by appending', () async {
    final id = await db.save(null, first, generating: false, providerId: 'p', modelId: 'm');
    var records = server.records(id);
    expect([for (final r in records) r['t']], ['meta', 'title', 'msg', 'msg', 'gui_meta', 'gui']);
    expect(records.first['cwd'], '/workspace');
    expect(records[2]['m'], {'role': 'user', 'content': 'hello there'});
    expect(server.appends, 1);

    await db.save(id, longer, generating: false, providerId: 'p', modelId: 'm');
    records = server.records(id);
    final added = records.skip(6).toList();
    expect([for (final r in added) r['t']], ['msg', 'msg', 'gui']);
    expect(added.last['from'], 2);
    expect(added.last['hist'], 4);

    // nothing new: nothing written, and nothing to take back in
    final before = server.files[id];
    await db.save(id, (await db.get(id))!, generating: false, providerId: 'p', modelId: 'm');
    expect(server.files[id], before);
    expect(server.appends, 2);
    expect(await db.syncFromCli(), isEmpty);
  });

  test('a changed history is written as a replace record', () async {
    final id = await db.save(null, first, generating: false);
    await db.save(
      id,
      _snapshot([
        _ui(0, 'user', 'hello there'),
        _ui(1, 'assistant', 'another answer'),
      ], [
        {'type': 'user', 'text': 'hello there'},
        {'type': 'assistant', 'text': 'another answer', 'toolCallJson': null},
      ]),
      generating: false,
    );
    final replace = server.records(id).where((r) => r['t'] == 'replace').single;
    expect((replace['history'] as List).last, {'role': 'assistant', 'content': 'another answer'});
  });

  test('an app behind the command line does not cut the file', () async {
    final id = await db.save(null, first, generating: false);
    server.cliAppends(id, _line({'t': 'msg', 'm': {'role': 'user', 'content': 'from cli'}}));
    final text = server.files[id];
    // the app saves its older copy before reading the folder
    await db.save(id, first, generating: false, providerId: 'other');
    expect(server.files[id], text);

    // once read, the app's own change goes on after the command line's
    expect(await db.syncFromCli(), {id});
    final got = (await db.get(id))!;
    expect([for (final m in got.messages) m.text], ['hello there', 'hi', 'from cli']);
    await db.save(
      id,
      _snapshot([
        ...[for (final m in got.messages) m.toJson()],
        _ui(4, 'assistant', 'answer in app'),
      ], [
        ...[for (final h in got.history) h.toJson()],
        {'type': 'assistant', 'text': 'answer in app', 'toolCallJson': null},
      ]),
      generating: false,
    );
    final records = server.records(id);
    expect(records.any((r) => r['t'] == 'replace'), isFalse);
    expect(records.where((r) => r['t'] == 'msg').last, {'t': 'msg', 'm': {'role': 'assistant', 'content': 'answer in app'}});
  });

  test('a write that meets a change is decided again: an added turn goes through', () async {
    final id = await db.save(null, first, generating: false);
    // the command line notes a turn (no new message) just as the app writes
    server.beforeAppend = () => server.cliAppends(id, _line({'t': 'turn', 'n': 1}));
    await db.save(id, longer, generating: false);
    expect(server.conflicts, 1);
    expect(server.appends, 2);
    final records = server.records(id);
    expect(records.any((r) => r['t'] == 'turn'), isTrue, reason: 'nothing the command line wrote is lost');
    expect(records.any((r) => r['t'] == 'replace'), isFalse);
    expect(CliSessionCodec.parse(server.files[id]!).history, hasLength(4));
  });

  test('a page of a reply read back from the command line is drawn as the chat drew it', () async {
    final id = await db.save(null, first, generating: false);
    server.cliAppends(
      id,
      [
        _line({'t': 'turn', 'n': 1}),
        _line({'t': 'msg', 'm': {'role': 'user', 'content': 'a chart'}}),
        _line({'t': 'msg', 'm': {'role': 'assistant', 'content': 'Here.'}}),
        _line({
          ...CliSessionCodec.replyRecord(turn: 1, started: '2026-12-17T21:00:00+09:00', ended: '2026-12-17T21:00:05+09:00'),
          'blocks': [
            {'after_chars': 5, 'page': {'title': 'Chart', 'path': '/w/c.html'}},
          ],
        }),
      ].join(),
    );
    db.pageBlock = (title, path, url) async => '```arce-view\n$title $path\n```';
    expect(await db.syncFromCli(), {id});
    final got = (await db.get(id))!;
    expect(got.messages.last.text, 'Here.\n\n```arce-view\nChart /w/c.html\n```');
  });

  test('a write that meets a new message of the command line is held back until it is read', () async {
    final id = await db.save(null, first, generating: false);
    server.beforeAppend = () => server.cliAppends(id, _line({'t': 'msg', 'm': {'role': 'user', 'content': 'from cli'}}));
    final appends = server.appends;
    // the app has nothing past what the file had: it would only note who answered
    await db.save(id, first, generating: false, providerId: 'other');
    expect(server.conflicts, 1);
    expect(server.appends, appends, reason: 'nothing written over the command line\'s message');
    expect(server.records(id).last, {'t': 'msg', 'm': {'role': 'user', 'content': 'from cli'}});
    expect(await db.syncFromCli(), {id});
  });

  test('a second conflict in a row is given up (the next save tries again)', () async {
    final store = makeStore();
    await store.write(id0, first.toJson(), title: 't');
    var times = 0;
    void sneak() {
      times++;
      server.cliAppends(id0, _line({'t': 'turn', 'n': times}));
      if (times < 2) server.beforeAppend = sneak;
    }

    server.beforeAppend = sneak;
    await expectLater(
      store.write(id0, longer.toJson(), title: 't'),
      throwsA(isA<AppServerException>().having((e) => e.isConflict, 'conflict', isTrue)),
    );
    expect(server.conflicts, 2);
    await store.write(id0, longer.toJson(), title: 't');
    expect(CliSessionCodec.parse(server.files[id0]!).history, hasLength(4));
  });

  test('a rename is a title record; one with an unread change leaves it to be read', () async {
    final id = await db.save(null, first, generating: false);
    await db.rename(id, 'New name');
    expect(server.records(id).last, {'t': 'title', 'title': 'New name'});
    expect(await db.syncFromCli(), isEmpty, reason: 'the app\'s own title is not read back');

    server.cliAppends(id, _line({'t': 'msg', 'm': {'role': 'user', 'content': 'from cli'}}));
    await db.rename(id, 'Newer');
    expect(await db.syncFromCli(), {id});
    expect((await db.get(id))!.messages.last.text, 'from cli');

    // a conversation the folder does not have is not renamed there
    final calls = server.calls.length;
    await makeStore().rename('nothing-here', 'x');
    expect(server.calls.skip(calls), isNot(contains('sessions/rename')));
  });

  test('a deleted conversation goes to the trash; a removed file removes the conversation', () async {
    final a = await db.save(null, first, generating: false);
    await db.delete(a);
    expect(server.trashed, [a]);
    expect(server.files.containsKey(a), isFalse);
    expect(await db.syncFromCli(), isEmpty);

    final b = await db.save(null, first, generating: false);
    server.cliRemoves(b);
    expect(await db.syncFromCli(), {b});
    expect(await db.get(b), isNull);
  });

  test('a session only the command line wrote is taken in with its title and time', () async {
    const id = '20261216-120000-abcd';
    server.cliAppends(
        id,
        [
          _line({'t': 'meta', 'id': id, 'created': '2026-12-16T12:00:00+09:00', 'cwd': '/p', 'model': 'gpt'}),
          _line({'t': 'msg', 'm': {'role': 'user', 'content': 'question'}}),
          _line({'t': 'msg', 'm': {'role': 'assistant', 'content': 'answer'}}),
          _line({'t': 'title', 'title': 'CLI title'}),
        ].join());
    expect(await db.syncFromCli(), {id});
    final list = await db.list();
    expect(list.single.title, 'CLI title');
    expect(list.single.updatedAt.millisecondsSinceEpoch, server.mtimes[id]);
    expect((await db.get(id))!.messages.last.text, 'answer');
    expect(await db.syncFromCli(), isEmpty);
  });

  test('a conversation being answered is left for later, and is not taken for gone', () async {
    final id = await db.save(null, first, generating: false);
    server.cliAppends(id, _line({'t': 'msg', 'm': {'role': 'user', 'content': 'x'}}));
    expect(await db.syncFromCli(busy: {id}), isEmpty);
    expect(await db.get(id), isNotNull);
    expect(await db.syncFromCli(), {id});
  });

  test('the command line\'s notifications drive the changed stream', () async {
    final store = makeStore();
    var events = 0;
    final sub = store.changed.listen((_) => events++);
    addTearDown(sub.cancel);
    server.notifyChanged(['abc']);
    await pumpEventQueue();
    expect(events, 1);
  });

  test('the stamps are kept, read again on the next start, and dropped for another folder', () async {
    final id = await db.save(null, first, generating: false);
    final saved = jsonDecode(state.text!) as Map;
    expect(saved['dir'], server.dir);
    expect(saved['files'], {id: server.revisionOf(id)});
    expect(await db.syncFromCli(), isEmpty);
    expect((jsonDecode(state.text!) as Map)['exported'], isTrue);

    // the next start: nothing is read again
    db.close();
    db = await ConversationDatabase.open(supportDirectory: Directory('${tmp.path}/support'), cli: (_) => makeStore());
    final reads = server.calls.where((c) => c == 'sessions/read').length;
    expect(await db.syncFromCli(), isEmpty);
    expect(server.calls.where((c) => c == 'sessions/read').length, reads);

    // a command line with another folder: everything there is read once
    final other = FakeSessionServer(dir: '/elsewhere/sessions')
      ..files[id] = server.files[id]!
      ..mtimes[id] = server.mtimes[id]!;
    final otherClient = await AppServerClient.open(other);
    addTearDown(otherClient.close);
    final store = AppServerSessions(otherClient, state: state);
    expect([for (final c in (await store.changes()).changed) c.id], [id]);
  });

  test('the stamps the app kept for its direct file access carry over to the server', () async {
    // an earlier version of the app wrote the session itself, and noted its stamp
    final folder = Directory('${tmp.path}/sessions');
    final stateFile = File('${tmp.path}/state/cli_sessions.json');
    final direct = CliSessions(folder, stateFile: stateFile, cwd: '/workspace');
    await direct.write('s1', first.toJson(), title: 'old');
    await direct.save();
    final noted = (jsonDecode(stateFile.readAsStringSync()) as Map)['files'] as Map;

    // the command line now serves the same folder, with the same revision for the same file
    final served = FakeSessionServer(dir: folder.path)
      ..files['s1'] = File('${folder.path}/s1.jsonl').readAsStringSync()
      ..fixed['s1'] = noted['s1'] as String;
    final servedClient = await AppServerClient.open(served);
    addTearDown(servedClient.close);
    final store = AppServerSessions(servedClient, state: FileSessionState(stateFile));
    final found = await store.changes();
    expect(found.changed, isEmpty, reason: 'nothing is read again after the upgrade');
    expect(found.gone, isEmpty);
    expect(store.exported, direct.exported);
  });

  test('conversations from before the folder was shared are written there once, through the server', () async {
    db.close();
    final support = Directory('${tmp.path}/support2');
    final plain = await ConversationDatabase.open(supportDirectory: support);
    final id = await plain.save(null, first, generating: false);
    plain.close();
    db = await ConversationDatabase.open(supportDirectory: support, cli: (_) => makeStore());
    expect(server.files.containsKey(id), isFalse);
    await db.syncFromCli();
    expect(CliSessionCodec.parse(server.files[id]!).history, hasLength(2));
    final appends = server.appends;
    await db.syncFromCli();
    expect(server.appends, appends);
  });

  test('the browser keeps the stamps in its own storage', () async {
    final prefs = PrefsSessionState();
    expect(await prefs.read(), isNull);
    await prefs.write('{"dir":"/x"}');
    expect(await PrefsSessionState().read(), '{"dir":"/x"}');
    expect((await SharedPreferences.getInstance()).getString('cli_sessions'), '{"dir":"/x"}');
  });

  test('the write decision is the same for a file and for the server', () {
    final snapshot = longer.toJson();
    final created = SessionWrite.records('a', first.toJson(), old: null, changedOutside: false, title: 't', cwd: '');
    final old = created.map((r) => _line(r)).join();
    expect(
      [
        for (final r in SessionWrite.records('a', snapshot, old: old, changedOutside: false, title: 't', cwd: ''))
          r['t'],
      ],
      ['msg', 'msg', 'gui'],
    );
    expect(SessionWrite.records('a', first.toJson(), old: old, changedOutside: false, title: 't', cwd: ''), isEmpty);
    expect(SessionWrite.records('a', const {'messages': <Object?>[]}, old: null, changedOutside: false, title: 't', cwd: ''),
        isEmpty);
  });
}

const id0 = 'conflict-session';
