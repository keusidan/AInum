import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/data/cli_session_codec.dart';
import 'package:arce_ai/services/cli_sessions.dart';
import 'package:arce_ai/services/conversation_database.dart';
import 'package:flutter_test/flutter_test.dart';

Map<String, Object?> _ui(int id, String role, String text, {int time = 1700000000000}) =>
    {'id': id, 'role': role, 'text': text, 'time': time};

ConversationSnapshot _snapshot(List<Map<String, Object?>> messages, List<Map<String, Object?>> history) =>
    ConversationSnapshot.fromJson({'messages': messages, 'history': history, 'nextId': messages.length});

List<Map<String, Object?>> _records(File file) => [
      for (final line in file.readAsLinesSync())
        if (line.trim().isNotEmpty) (jsonDecode(line) as Map).cast<String, Object?>(),
    ];

void main() {
  group('resolvePath', () {
    test('follows the command line on each system', () {
      expect(CliSessions.resolvePath(os: 'linux', env: {'HOME': '/home/a'}), '/home/a/.local/share/ainum/sessions');
      expect(
        CliSessions.resolvePath(os: 'linux', env: {'HOME': '/home/a', 'XDG_DATA_HOME': '/data'}),
        '/data/ainum/sessions',
      );
      // a relative XDG_DATA_HOME is ignored
      expect(
        CliSessions.resolvePath(os: 'linux', env: {'HOME': '/home/a', 'XDG_DATA_HOME': 'rel'}),
        '/home/a/.local/share/ainum/sessions',
      );
      expect(CliSessions.resolvePath(os: 'linux', env: {'ARCE_HOME': '/ah'}), '/ah/data/sessions');
      expect(
        CliSessions.resolvePath(os: 'macos', env: {'HOME': '/Users/a'}),
        '/Users/a/Library/Application Support/ainum/sessions',
      );
      expect(
        CliSessions.resolvePath(os: 'windows', env: {'APPDATA': r'C:\Users\a\AppData\Roaming'}),
        r'C:\Users\a\AppData\Roaming\ainum\sessions',
      );
      expect(
        CliSessions.resolvePath(os: 'android', env: const {}, androidWorkspace: '/data/ws'),
        '/data/ws/home/.local/share/ainum/sessions',
      );
      expect(CliSessions.resolvePath(os: 'ios', env: const {}), isNull);
    });

    test('AINUM_HOME before ARCE_HOME, and the older arce folder until the command line moves it', () {
      expect(CliSessions.resolvePath(os: 'linux', env: {'AINUM_HOME': '/nh', 'ARCE_HOME': '/ah'}), '/nh/data/sessions');
      bool only(String dir, String path) => path == dir;
      expect(
        CliSessions.resolvePath(os: 'linux', env: {'HOME': '/home/a'}, exists: (p) => only('/home/a/.local/share/arce', p)),
        '/home/a/.local/share/arce/sessions',
      );
      expect(
        CliSessions.resolvePath(os: 'linux', env: {'HOME': '/home/a'}, exists: (p) => true),
        '/home/a/.local/share/ainum/sessions',
      );
    });
  });

  group('codec', () {
    test('a reply with several tool calls becomes one call per reply, and back', () {
      final cli = <Map<String, Object?>>[
        {'role': 'user', 'content': 'list files'},
        {
          'role': 'assistant',
          'content': 'checking',
          'reasoning': 'think',
          'tool_calls': [
            {'id': 'a', 'name': 'bash', 'arguments': '{"command":"ls"}'},
            {'id': 'b', 'name': 'read', 'arguments': '{"path":"x"}'},
          ],
        },
        {'role': 'tool', 'tool_call_id': 'a', 'name': 'bash', 'content': 'x'},
        {'role': 'tool', 'tool_call_id': 'b', 'name': 'read', 'content': 'hello'},
        {'role': 'assistant', 'content': 'done'},
      ];
      final gui = CliSessionCodec.toGuiHistory(cli);
      expect([for (final t in gui) t['type']], ['user', 'assistant', 'tool', 'assistant', 'tool', 'assistant']);
      expect(jsonDecode(gui[1]['toolCallJson'] as String), {'name': 'bash', 'arguments': {'command': 'ls'}});
      expect(gui[1]['reasoning'], 'think');
      expect(jsonDecode(gui[3]['toolCallJson'] as String), {'name': 'read', 'arguments': {'path': 'x'}});

      final back = CliSessionCodec.toCliMessages(gui);
      expect(back[1]['tool_calls'], [
        {'id': 'gui-1', 'name': 'bash', 'arguments': '{"command":"ls"}'},
      ]);
      expect(back[2], {'role': 'tool', 'tool_call_id': 'gui-1', 'name': 'bash', 'content': 'x'});
      // the same conversation, as the model sees it
      expect(CliSessionCodec.commonTurns(CliSessionCodec.toGuiHistory(back), gui), gui.length);
    });

    test('a call with no result at the end is left out', () {
      final gui = CliSessionCodec.toGuiHistory([
        {'role': 'user', 'content': 'q'},
        {
          'role': 'assistant',
          'content': '',
          'tool_calls': [
            {'id': 'a', 'name': 'bash', 'arguments': '{}'},
          ],
        },
      ]);
      expect(gui, [
        {'type': 'user', 'text': 'q'},
      ]);
      expect(
        CliSessionCodec.hasOpenCalls([
          {
            'role': 'assistant',
            'content': '',
            'tool_calls': [
              {'id': 'a', 'name': 'bash', 'arguments': '{}'},
            ],
          },
        ]),
        isTrue,
      );
    });

    test('the command line\'s own lines are shown as a question and one reply', () {
      final shown = CliSessionCodec.showMessages([
        {'role': 'user', 'content': 'hi', 'images': ['data:image/png;base64,AA']},
        {
          'role': 'assistant',
          'content': 'let me look',
          'tool_calls': [
            {'id': 'a', 'name': 'bash', 'arguments': '{"command":"ls -la\\npwd"}'},
          ],
        },
        {'role': 'tool', 'tool_call_id': 'a', 'name': 'bash', 'content': 'x'},
        {'role': 'assistant', 'content': 'here'},
      ], timeMs: 5);
      expect(shown, hasLength(2));
      expect(shown[0]['attachments'], ['画像 1']);
      expect(shown[1]['text'], 'let me look\n\nhere');
      expect(shown[1]['activities'], [
        {'tool': 'bash', 'summary': 'ls -la', 'links': <Object?>[], 'failed': false},
      ]);
      // they can be read as the app's messages
      final snapshot = ConversationSnapshot.fromJson({
        'messages': [for (var i = 0; i < shown.length; i++) {...shown[i], 'id': i}],
        'history': const <Object?>[],
        'nextId': 2,
      });
      expect(snapshot.messages[1].activities.single.summary, 'ls -la');
    });

    test('unknown and broken lines are skipped', () {
      final s = CliSessionCodec.parse('nope\n{"t":"what"}\n{"t":"msg","m":{"role":"user","content":"a"}}\n');
      expect(s.history, hasLength(1));
      expect(s.display, isNull);
    });
  });

  group('folder and database', () {
    late Directory tmp;
    late Directory sessions;
    late ConversationDatabase db;
    CliSessions makeCli(Directory support) =>
        CliSessions(sessions, stateFile: File('${support.path}/cli_sessions.json'), cwd: '/workspace');

    setUp(() async {
      tmp = await Directory.systemTemp.createTemp('cli_sessions_test');
      sessions = Directory('${tmp.path}/sessions');
      db = await ConversationDatabase.open(supportDirectory: Directory('${tmp.path}/support'), cli: makeCli);
    });

    tearDown(() async {
      db.close();
      await tmp.delete(recursive: true);
    });

    final first = _snapshot([
      _ui(0, 'user', 'hello there'),
      _ui(1, 'assistant', 'hi'),
    ], [
      {'type': 'user', 'text': 'hello there'},
      {'type': 'assistant', 'text': 'hi', 'toolCallJson': null},
    ]);

    test('a saved conversation is written as a session, and goes on by appending', () async {
      final id = await db.save(null, first, generating: false, providerId: 'p', modelId: 'm');
      final file = File('${sessions.path}/$id.jsonl');
      var records = _records(file);
      expect(records.first, containsPair('t', 'meta'));
      expect(records.first['id'], id);
      expect(records.first['cwd'], '/workspace');
      expect(RegExp(r'^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?[+-]\d\d:\d\d$').hasMatch(records.first['created'] as String), isTrue);
      expect([for (final r in records) r['t']], ['meta', 'title', 'msg', 'msg', 'gui_meta', 'gui']);
      expect(records[2]['m'], {'role': 'user', 'content': 'hello there'});

      await db.save(
        id,
        _snapshot([
          _ui(0, 'user', 'hello there'),
          _ui(1, 'assistant', 'hi'),
          _ui(2, 'user', 'more'),
          _ui(3, 'assistant', 'ok'),
        ], [
          {'type': 'user', 'text': 'hello there'},
          {'type': 'assistant', 'text': 'hi', 'toolCallJson': null},
          {'type': 'user', 'text': 'more'},
          {'type': 'assistant', 'text': 'ok', 'toolCallJson': null},
        ]),
        generating: false,
        providerId: 'p',
        modelId: 'm',
      );
      records = _records(file);
      final added = records.skip(6).toList();
      expect([for (final r in added) r['t']], ['msg', 'msg', 'gui']);
      expect(added.last['from'], 2);
      expect(added.last['hist'], 4);

      // nothing new: nothing written
      final length = file.lengthSync();
      await db.save(id, (await db.get(id))!, generating: false, providerId: 'p', modelId: 'm');
      expect(file.lengthSync(), length);
      // and nothing to take back in
      expect(await db.syncFromCli(), isEmpty);
    });

    test('a changed history is written over', () async {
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
      final last = _records(File('${sessions.path}/$id.jsonl')).where((r) => r['t'] == 'replace').single;
      expect((last['history'] as List).last, {'role': 'assistant', 'content': 'another answer'});
    });

    test('what the command line adds is taken in after what the app showed', () async {
      final id = await db.save(null, first, generating: false);
      final file = File('${sessions.path}/$id.jsonl');
      file.writeAsStringSync(
        '${jsonEncode({'t': 'turn', 'n': 1})}\n'
        '${jsonEncode({'t': 'msg', 'm': {'role': 'user', 'content': 'from cli'}})}\n'
        '${jsonEncode({'t': 'msg', 'm': {'role': 'assistant', 'content': 'cli answer'}})}\n',
        mode: FileMode.append,
      );
      expect(await db.syncFromCli(), {id});
      final got = (await db.get(id))!;
      expect([for (final m in got.messages) m.text], ['hello there', 'hi', 'from cli', 'cli answer']);
      expect(got.history, hasLength(4));

      // the app goes on: only the new turn is appended
      final before = _records(file).length;
      await db.save(
        id,
        _snapshot([
          ...[for (final m in got.messages) m.toJson()],
          _ui(4, 'user', 'back in app'),
        ], [
          ...[for (final h in got.history) h.toJson()],
          {'type': 'user', 'text': 'back in app'},
        ]),
        generating: false,
      );
      final after = _records(file).skip(before).toList();
      expect(after.first, {'t': 'msg', 'm': {'role': 'user', 'content': 'back in app'}});
      expect(after.any((r) => r['t'] == 'replace'), isFalse);
    });

    test('an app behind the command line does not cut the file', () async {
      final id = await db.save(null, first, generating: false);
      final file = File('${sessions.path}/$id.jsonl');
      file.writeAsStringSync(
        '${jsonEncode({'t': 'msg', 'm': {'role': 'user', 'content': 'from cli'}})}\n',
        mode: FileMode.append,
      );
      final length = file.lengthSync();
      // the app saves its older copy before reading the folder
      await db.save(id, first, generating: false);
      expect(file.lengthSync(), length);
    });

    test('a session only the command line wrote is taken in with its title', () async {
      await sessions.create(recursive: true);
      File('${sessions.path}/20261216-120000-abcd.jsonl').writeAsStringSync([
        jsonEncode({'t': 'meta', 'id': '20261216-120000-abcd', 'created': '2026-12-16T12:00:00+09:00', 'cwd': '/p', 'model': 'gpt'}),
        jsonEncode({'t': 'msg', 'm': {'role': 'user', 'content': 'question'}}),
        jsonEncode({'t': 'msg', 'm': {'role': 'assistant', 'content': 'answer'}}),
        jsonEncode({'t': 'title', 'title': 'CLI title'}),
      ].join('\n'));
      expect(await db.syncFromCli(), {'20261216-120000-abcd'});
      final list = await db.list();
      expect(list.single.title, 'CLI title');
      final got = (await db.get('20261216-120000-abcd'))!;
      expect(got.messages.first.time!.millisecondsSinceEpoch, DateTime.parse('2026-12-16T12:00:00+09:00').millisecondsSinceEpoch);
      expect(got.messages.last.text, 'answer');
    });

    test('a session the command line answered is taken in with who answered and how', () async {
      await sessions.create(recursive: true);
      const id = '20261217-210000-abcd';
      File('${sessions.path}/$id.jsonl').writeAsStringSync([
        jsonEncode({'t': 'meta', 'id': id, 'created': '2026-12-17T21:00:00+09:00', 'cwd': '/p', 'model': 'fake|m1'}),
        jsonEncode({'t': 'turn', 'n': 1}),
        jsonEncode({'t': 'title', 'title': 'question'}),
        jsonEncode({'t': 'msg', 'm': {'role': 'user', 'content': 'question'}}),
        jsonEncode({'t': 'msg', 'm': {'role': 'assistant', 'content': 'answer', 'reasoning': 'thought'}}),
        jsonEncode(CliSessionCodec.replyRecord(
          turn: 1,
          started: '2026-12-17T21:00:05+09:00',
          ended: '2026-12-17T21:00:09+09:00',
          provider: 'fake',
          model: 'm1',
          refStated: true,
          ref: 'fake|m1',
          agent: 'general',
          agentName: 'General Chat',
          thinkingSecs: 2.5,
          requests: 1,
          inputTokens: 10,
          outputTokens: 3,
          ms: 4000,
        )),
      ].join('\n'));
      expect(await db.syncFromCli(), {id});
      final row = db.store.db.conversation(id)!;
      expect((row.providerId, row.modelId), ('fake', 'm1'));
      final got = (await db.get(id))!;
      expect([for (final m in got.messages) m.text], ['question', 'answer']);
      final reply = got.messages.last;
      expect(reply.thinkingMs, 2500);
      expect(reply.agent, 'General Chat');
      expect(reply.finish?.name, 'eog');
      expect(reply.time!.millisecondsSinceEpoch, DateTime.parse('2026-12-17T21:00:05+09:00').millisecondsSinceEpoch);
      expect(got.messages.first.time!.millisecondsSinceEpoch, DateTime.parse('2026-12-17T21:00:05+09:00').millisecondsSinceEpoch);
    });

    test('a deleted conversation goes to the trash, and a removed file removes the conversation', () async {
      final a = await db.save(null, first, generating: false);
      Directory('${sessions.path}/$a/checkpoints').createSync(recursive: true);
      await db.delete(a);
      expect(File('${sessions.path}/$a.jsonl').existsSync(), isFalse);
      expect(File('${sessions.path}/.trash/$a.jsonl').existsSync(), isTrue);
      expect(Directory('${sessions.path}/.trash/$a/checkpoints').existsSync(), isTrue);

      final b = await db.save(null, first, generating: false);
      File('${sessions.path}/$b.jsonl').deleteSync();
      expect(await db.syncFromCli(), {b});
      expect(await db.get(b), isNull);
    });

    test('a rename is written as the title', () async {
      final id = await db.save(null, first, generating: false);
      await db.rename(id, 'New name');
      expect(_records(File('${sessions.path}/$id.jsonl')).last, {'t': 'title', 'title': 'New name'});
    });

    test('conversations from before the folder was shared are written there once', () async {
      // the same database, opened first without the command line
      db.close();
      final support = Directory('${tmp.path}/support2');
      final plain = await ConversationDatabase.open(supportDirectory: support);
      final id = await plain.save(null, first, generating: false);
      plain.close();
      db = await ConversationDatabase.open(supportDirectory: support, cli: makeCli);
      expect(File('${sessions.path}/$id.jsonl').existsSync(), isFalse);
      await db.syncFromCli();
      final file = File('${sessions.path}/$id.jsonl');
      expect(file.existsSync(), isTrue);
      expect(CliSessionCodec.parse(file.readAsStringSync()).history, hasLength(2));
    });

    test('a change in the folder is reported (where the system reports it)', () async {
      final cli = makeCli(Directory('${tmp.path}/support'));
      final event = cli.changed.first;
      // the folder is made first, so there is one to watch
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(sessions.existsSync(), isTrue);
      File('${sessions.path}/x.jsonl').writeAsStringSync('{}\n');
      await event.timeout(const Duration(seconds: 5));
      expect(await cli.ids(), {'x'});
    }, skip: Platform.isLinux || Platform.isMacOS || Platform.isWindows ? false : 'no folder events here');

    test('a conversation being answered is left for later', () async {
      final id = await db.save(null, first, generating: false);
      File('${sessions.path}/$id.jsonl').writeAsStringSync(
        '${jsonEncode({'t': 'msg', 'm': {'role': 'user', 'content': 'x'}})}\n',
        mode: FileMode.append,
      );
      expect(await db.syncFromCli(busy: {id}), isEmpty);
      expect(await db.syncFromCli(), {id});
    });
  });
}
