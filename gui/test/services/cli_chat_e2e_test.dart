import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/generation.dart';
import 'package:arce_ai/data/cli_session_codec.dart';
import 'package:arce_ai/engine/demo_engine.dart';
import 'package:arce_ai/services/app_server.dart';
import 'package:arce_ai/services/cli_chat.dart';
import 'package:flutter_test/flutter_test.dart';

/// A model that answers as an OpenAI-compatible server does (streamed), with [replies] in order.
class _FakeModel {
  _FakeModel(this.replies);

  final List<List<Map<String, Object?>>> replies;
  final bodies = <Map<String, dynamic>>[];
  late final HttpServer _server;

  String get url => 'http://127.0.0.1:${_server.port}/v1';

  Future<void> start() async {
    _server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    var n = 0;
    _server.listen((request) async {
      final body = await utf8.decoder.bind(request).join();
      try {
        bodies.add((jsonDecode(body) as Map).cast<String, dynamic>());
      } catch (_) {}
      final chunks = replies[n < replies.length ? n : replies.length - 1];
      n++;
      request.response.headers.contentType = ContentType('text', 'event-stream');
      for (final c in chunks) {
        request.response.write('data: ${jsonEncode(c)}\n\n');
      }
      request.response.write('data: [DONE]\n\n');
      await request.response.close();
    });
  }

  Future<void> stop() => _server.close(force: true);

  static List<Map<String, Object?>> text(String t) => [
    {
      'choices': [
        {'delta': {'content': t}},
      ],
    },
    {
      'choices': [
        {'delta': {}, 'finish_reason': 'stop'},
      ],
      'usage': {'prompt_tokens': 10, 'completion_tokens': 3},
    },
  ];

  static List<Map<String, Object?>> tool(String name, Map<String, Object?> args) => [
    {
      'choices': [
        {
          'delta': {
            'tool_calls': [
              {'index': 0, 'id': 'call_1', 'function': {'name': name, 'arguments': ''}},
            ],
          },
        },
      ],
    },
    {
      'choices': [
        {
          'delta': {
            'tool_calls': [
              {'index': 0, 'function': {'arguments': jsonEncode(args)}},
            ],
          },
        },
      ],
    },
    {
      'choices': [
        {'delta': {}, 'finish_reason': 'tool_calls'},
      ],
    },
  ];
}

class _RealLink implements AppServerLink {
  _RealLink(this._p) : lines = _p.stdout.transform(utf8.decoder).transform(const LineSplitter()).asBroadcastStream();

  final Process _p;

  @override
  final Stream<String> lines;

  @override
  Future<String> get done => _p.exitCode.then((c) => 'exit $c');

  @override
  void send(String line) => _p.stdin.writeln(line);

  @override
  Future<void> close() async {
    await _p.stdin.close();
    await _p.exitCode;
  }
}

Future<void> _until(bool Function() ok, {Duration within = const Duration(seconds: 30)}) async {
  final end = DateTime.now().add(within);
  while (!ok()) {
    if (DateTime.now().isAfter(end)) throw TimeoutException('waited $within');
    await Future<void>.delayed(const Duration(milliseconds: 50));
  }
}

void main() {
  // a real `ainum` when AINUM_TEST_APP_SERVER names one (the app's CI builds none), with its own home
  final real = Platform.environment['AINUM_TEST_APP_SERVER'] ?? '';

  test('a chat runs one turn on the real command line, with a tool the user approves', () async {
    final model = _FakeModel([
      _FakeModel.tool('write_file', {'path': 'a.txt', 'content': 'one\n'}),
      _FakeModel.text('wrote a.txt'),
    ]);
    await model.start();
    addTearDown(model.stop);
    final home = Directory.systemTemp.createTempSync('ainum_cli_chat');
    addTearDown(() => home.deleteSync(recursive: true));
    final work = Directory('${home.path}/work')..createSync();
    Directory('${home.path}/config').createSync();
    File('${home.path}/config/settings.toml').writeAsStringSync(
      'model = "fake|m1"\n[[providers]]\nid = "fake"\nbase_url = "${model.url}"\n[[providers.models]]\nid = "m1"\n'
      'context_tokens = 100000\n[gui]\nautoTitle = false\naiAgentSelection = false\n',
    );
    final env = {...Platform.environment, 'AINUM_HOME': home.path, 'AINUM_SECRET_BACKEND': 'file'};
    final process = await Process.start(real, ['app-server'], environment: env);
    unawaited(process.stderr.drain<void>());
    final client = await AppServerClient.open(_RealLink(process));
    addTearDown(client.close);
    final turns = CliTurns(client);
    addTearDown(turns.dispose);

    String? session;
    final ended = <String>[];
    final chat = CliChatController(
      DemoEngine(),
      turns: turns,
      sessionId: () => session,
      newSessionId: () => session = 'e2e-1',
      options: () => CliTurnOptions(cwd: work.path),
      onTurnEnded: (id, status) => ended.add('$id:$status'),
    );
    addTearDown(chat.dispose);

    final done = chat.send('write a.txt');
    await _until(() => chat.state.approval != null);
    expect(chat.state.task, TaskState.userWait);
    expect(chat.state.approval!.tool, 'write_file');
    expect(chat.state.approval!.kind, 'write');
    expect(chat.state.approval!.title, contains('a.txt'));
    expect(chat.state.pendingQuestion?.options, contains(CliApprovalChoice.approve));
    expect(File('${work.path}/a.txt').existsSync(), isFalse, reason: 'nothing is written before the yes');
    await chat.answer([CliApprovalChoice.approve], null);
    await done.timeout(const Duration(seconds: 30));

    expect(chat.state.task, TaskState.completed, reason: '${chat.state.error}');
    expect(File('${work.path}/a.txt').readAsStringSync(), 'one\n');
    final reply = chat.state.messages.last;
    expect(reply.role, Role.assistant);
    expect(reply.text, contains('wrote a.txt'));
    expect(reply.finish, FinishReason.eog);
    expect(reply.activities.map((a) => a.tool), contains('write_file'));
    expect(chat.state.progress?.modelRequests, 2);
    expect(ended, ['e2e-1:completed']);
    expect(model.bodies, hasLength(2));

    // the conversation's stored form is the session file the command line wrote
    final file = File('${home.path}/data/sessions/e2e-1.jsonl');
    expect(file.existsSync(), isTrue);
    final stored = CliSessionCodec.toSnapshot(CliSessionCodec.parse(file.readAsStringSync()), modifiedMs: 0);
    final texts = [for (final m in (stored!['messages'] as List).cast<Map>()) '${m['role']}:${m['text']}'];
    expect(texts.first, 'user:write a.txt');
    expect(texts.last, contains('wrote a.txt'));
  }, skip: real.isEmpty ? 'AINUM_TEST_APP_SERVER is not set' : false, timeout: const Timeout(Duration(minutes: 2)));
}
