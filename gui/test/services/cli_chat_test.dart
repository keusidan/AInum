import 'dart:async';
import 'dart:convert';

import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/generation.dart';
import 'package:arce_ai/core/tool_runtime.dart';
import 'package:arce_ai/engine/demo_engine.dart';
import 'package:arce_ai/services/app_server.dart';
import 'package:arce_ai/services/cli_chat.dart';
import 'package:flutter_test/flutter_test.dart';

/// A command line in memory that runs turns as `ainum app-server` does (protocol 3): `turn/start` answers a
/// turn id, and the test then plays the turn's notifications and asks the app its questions.
class TurnServer implements AppServerLink {
  final _out = StreamController<String>.broadcast();
  final _done = Completer<String>();

  /// Every request the app sent, in order.
  final calls = <Map<String, dynamic>>[];

  /// The app's answers to the server's own requests, by id.
  final answers = <String, Completer<Map<String, dynamic>>>{};
  var _turns = 0;
  var _asked = 0;

  /// Answered instead of a turn id when set (e.g. a busy session).
  Map<String, Object?>? startError;

  /// The answers to the other methods, by name: the result, or `{'error': {...}}` for an error answer.
  final methods = <String, Object? Function(Map<String, dynamic> params)>{};

  /// Called with the session and the turn id when a turn starts, before the answer goes out: a test can
  /// send the turn's first notifications ahead of it, as the command line may.
  void Function(String session, String turn)? onStart;

  @override
  Stream<String> get lines => _out.stream;

  @override
  Future<String> get done => _done.future;

  @override
  Future<void> close() async {
    if (!_done.isCompleted) _done.complete('closed');
  }

  void notify(String method, Map<String, Object?> params) =>
      _out.add(jsonEncode({'jsonrpc': '2.0', 'method': method, 'params': params}));

  /// A notification of turn [turn] of [session].
  void event(String session, String turn, String method, [Map<String, Object?> params = const {}]) =>
      notify(method, {'sessionId': session, 'turnId': turn, ...params});

  /// Asks the app [method]; completes with its whole answer (`result` or `error`).
  Future<Map<String, dynamic>> ask(String method, Map<String, Object?> params) {
    final id = 's${++_asked}';
    final answer = Completer<Map<String, dynamic>>();
    answers[id] = answer;
    _out.add(jsonEncode({'jsonrpc': '2.0', 'id': id, 'method': method, 'params': params}));
    return answer.future;
  }

  String get lastAskId => 's$_asked';

  List<Map<String, dynamic>> callsOf(String method) => [for (final c in calls) if (c['method'] == method) c];

  @override
  void send(String line) {
    final m = (jsonDecode(line) as Map).cast<String, dynamic>();
    final id = m['id'];
    if (id is String && m['method'] == null) {
      answers[id]?.complete(m);
      return;
    }
    calls.add(m);
    final params = ((m['params'] as Map?) ?? {}).cast<String, dynamic>();
    Object? result;
    Map<String, Object?>? error;
    switch (m['method']) {
      case 'initialize':
        result = {'protocolVersion': appServerProtocol, 'version': 'test', 'settingsPath': '/x/settings.toml'};
      case 'turn/start':
        if (startError != null) {
          error = startError;
        } else {
          final turn = 't${++_turns}';
          onStart?.call(params['sessionId'] as String, turn);
          result = {'turnId': turn};
        }
      case 'turn/interrupt':
        result = {'interrupted': true};
      case 'turn/steer':
        result = {'queued': true};
      case 'turns/active':
        result = {
          'turns': [
            {'sessionId': 'a', 'turnId': 't1'},
            {'sessionId': 'b', 'turnId': 't2', 'kind': 'compact'},
          ],
        };
      case 'session/compact':
        result = {};
      default:
        final answer = methods[m['method']];
        if (answer == null) {
          error = {'code': -32601, 'message': 'unknown'};
        } else {
          final r = answer(params);
          if (r case {'error': final Map<String, Object?> e}) {
            error = e;
          } else {
            result = r;
          }
        }
    }
    _out.add(jsonEncode({'jsonrpc': '2.0', 'id': id, if (error != null) 'error': error else 'result': result}));
  }
}

Future<void> _settle() => Future<void>.delayed(const Duration(milliseconds: 80));

void main() {
  late TurnServer server;
  late AppServerClient client;
  late CliTurns turns;

  setUp(() async {
    server = TurnServer();
    client = await AppServerClient.open(server);
    turns = CliTurns(client);
  });

  tearDown(() async {
    turns.dispose();
    await client.close();
  });

  CliChatController chat({
    String? id,
    void Function(String)? onNewId,
    List<String>? ended,
    Future<String?> Function(String, String, String?)? page,
    CliTurnOptions options = const CliTurnOptions(),
  }) {
    var session = id;
    final c = CliChatController(
      DemoEngine(),
      turns: turns,
      sessionId: () => session,
      newSessionId: () {
        session = 'new-session';
        onNewId?.call(session!);
        return session!;
      },
      options: () => options,
      onTurnEnded: (s, status) => ended?.add('$s:$status'),
      pageBlock: page,
    );
    addTearDown(c.dispose);
    return c;
  }

  group('AppServerClient (protocol 3)', () {
    test('starts, steers and stops a turn with the parameters the command line reads', () async {
      final id = await client.startTurn(
        'abc',
        input: 'hello',
        images: ['data:image/png;base64,AAAA'],
        model: 'groq|llama',
        agent: 'coding',
        cwd: '/w',
      );
      expect(id, 't1');
      expect(server.callsOf('turn/start').single['params'], {
        'sessionId': 'abc',
        'input': 'hello',
        'images': ['data:image/png;base64,AAAA'],
        'model': 'groq|llama',
        'agent': 'coding',
        'mode': 'send',
        'cwd': '/w',
      });
      await client.startTurn('abc', mode: TurnMode.resume);
      expect(server.callsOf('turn/start').last['params'], {'sessionId': 'abc', 'mode': 'continue'});
      // a conversation that follows the model in use says so; the thinking switch goes as it is
      await client.startTurn('abc', input: 'x', model: 'groq|llama', keepModel: false, thinking: false);
      expect(server.callsOf('turn/start').last['params'], {
        'sessionId': 'abc',
        'input': 'x',
        'model': 'groq|llama',
        'keepModel': false,
        'thinking': false,
        'mode': 'send',
      });
      expect(await client.steerTurn('abc', 'also this'), isTrue);
      expect(await client.interruptTurn('abc'), isTrue);
      final active = await client.activeTurns();
      expect([for (final t in active) '${t.sessionId}/${t.turnId}/${t.compaction}'], ['a/t1/false', 'b/t2/true']);
      await client.compactSession('abc');
      expect(server.callsOf('session/compact').single['params'], {'sessionId': 'abc'});
    });

    test('a busy session is an error with its code', () async {
      server.startError = {'code': appServerBusy, 'message': 'busy'};
      await expectLater(
        client.startTurn('abc', input: 'x'),
        throwsA(isA<AppServerException>().having((e) => e.code, 'code', appServerBusy)),
      );
    });

    test('a request of the command line waits for its handler while the rest is read as usual', () async {
      final turnsOff = CliTurns(client)..dispose(); // nothing answers now
      expect(turnsOff, isNotNull);
      final refused = await server.ask('turn/approve', {'sessionId': 'x'});
      expect(refused['error']['code'], -32601);

      final gate = Completer<Object?>();
      client.handle('turn/ask', (r) => gate.future);
      final answer = server.ask('turn/ask', {'sessionId': 'x', 'question': 'Which?'});
      final notices = <String>[];
      final sub = client.notices.listen((n) => notices.add(n.method));
      server.notify('turn/text', {'sessionId': 'x', 'turnId': 't', 'delta': 'a'});
      await _settle();
      expect(notices, ['turn/text'], reason: 'a question that waits holds nothing up');
      gate.complete({'answer': 'this one'});
      expect((await answer)['result'], {'answer': 'this one'});

      client.handle('turn/ask', (r) async => throw StateError('no'));
      expect((await server.ask('turn/ask', {}))['error']['code'], -32603);
      await sub.cancel();
    });
  });

  group('CliChatController', () {
    test('a turn the app refuses is never sent, and the chat says why', () async {
      final c = CliChatController(
        DemoEngine(),
        turns: turns,
        sessionId: () => 'abc',
        newSessionId: () => 'abc',
        options: () async => throw const CliTurnRefused('ローカルモデルを使う準備ができなかったため、送りませんでした。'),
      );
      addTearDown(c.dispose);
      await c.send('Hi').timeout(const Duration(seconds: 2));
      expect(server.callsOf('turn/start'), isEmpty, reason: 'the command line\'s own model must not answer instead');
      expect(c.state.error, contains('ローカルモデルを使う準備ができなかった'));
      expect(c.isRunning, isFalse);
    });

    test('one turn: the reply, its thinking, a tool, and the counts', () async {
      final ended = <String>[];
      String? created;
      final c = chat(ended: ended, onNewId: (id) => created = id, options: const CliTurnOptions(model: 'p|m', agent: 'coding'));
      final done = c.send('Hi');
      await _settle();
      expect(created, 'new-session');
      expect(server.callsOf('turn/start').single['params'], {
        'sessionId': 'new-session',
        'input': 'Hi',
        'model': 'p|m',
        'agent': 'coding',
        'thinking': true,
        'mode': 'send',
      });
      expect(c.isRunning, isTrue);
      expect(c.state.isGenerating, isTrue);
      const s = 'new-session';
      server
        ..event(s, 't1', 'turn/started', {'model': 'p|m', 'agent': 'coding'})
        ..event(s, 't1', 'turn/reasoning', {'delta': 'Let me look'})
        ..event(s, 't1', 'turn/reasoningEnd', {'secs': 1.5})
        ..event(s, 't1', 'turn/text', {'delta': 'Looking'})
        ..event(s, 't1', 'turn/toolStart', {'name': 'write_file', 'summary': 'a.txt'})
        ..event(s, 't1', 'turn/toolDiff', {'name': 'write_file', 'diff': '--- a\n+++ b\n+x\n+y\n-z\n'})
        ..event(s, 't1', 'turn/toolEnd', {'name': 'write_file', 'ok': true, 'summary': 'wrote a.txt'})
        ..event(s, 't1', 'turn/text', {'delta': 'Done.'})
        ..event(s, 't1', 'turn/shown', {'markdown': '| a |\n|---|'})
        ..event(s, 't1', 'turn/completed', {
          'status': 'completed',
          'meter': {'requests': 2, 'developerRequests': 0, 'tools': 1, 'inputTokens': 100, 'outputTokens': 20, 'ms': 5},
        });
      await done.timeout(const Duration(seconds: 2));
      final messages = c.state.messages;
      expect(messages, hasLength(2));
      expect(messages.first.role, Role.user);
      final reply = messages.last;
      expect(reply.role, Role.assistant);
      expect(reply.text, 'Looking\n\nDone.\n\n| a |\n|---|');
      expect(reply.thinking, 'Let me look');
      expect(reply.thinkingMs, 1500);
      expect(reply.thinkingSince, 0);
      expect(reply.agent, 'Coding');
      expect(reply.finish, FinishReason.eog);
      expect(reply.activities.single.summary, 'wrote a.txt（+2 −1）');
      expect(reply.activities.single.failed, isFalse);
      expect(c.state.task, TaskState.completed);
      expect(c.isRunning, isFalse);
      final p = c.state.progress!;
      expect(p.running, isFalse);
      expect(p.modelRequests, 2);
      expect(p.toolRuns, 1);
      expect(p.inputTokens, 100);
      expect(ended, ['new-session:completed']);
    });

    test('the notifications that come before the answer to turn/start are the turn\'s', () async {
      server.onStart = (s, t) => server
        ..event(s, t, 'turn/started', {'model': 'p|m', 'agent': null})
        ..event(s, t, 'turn/text', {'delta': 'early'});
      final c = chat(id: 'abc');
      final done = c.send('Hi');
      await _settle();
      server
        ..event('abc', 't9', 'turn/text', {'delta': ' other turn'})
        ..event('abc', 't1', 'turn/completed', {'status': 'completed', 'meter': {}});
      await done.timeout(const Duration(seconds: 2));
      expect(c.state.messages.last.text, 'early');
    });

    test('an approval: the card, the answer the command line gets, and a no with a reason', () async {
      final c = chat(id: 'abc');
      unawaited(c.send('run it'));
      await _settle();
      final approval = server.ask('turn/approve', {
        'sessionId': 'abc',
        'turnId': 't1',
        'tool': 'run_command',
        'title': r'$ cargo test',
        'detail': 'Runs in: /w',
        'reason': 'A command after reading external content',
        'canRemember': false,
        'kind': 'command',
        'outside': false,
        'secret': false,
      });
      await _settle();
      expect(c.state.task, TaskState.userWait);
      expect(c.state.pendingQuestion?.title, r'$ cargo test');
      expect(c.state.pendingQuestion?.options, [CliApprovalChoice.approve, CliApprovalChoice.reject, CliApprovalChoice.rejectAndStop]);
      expect(c.state.pendingTool?.name, 'run_command');
      expect(c.state.approval?.detail, 'Runs in: /w');
      expect(c.state.approval?.reason, 'A command after reading external content');
      expect(c.isRunning, isTrue, reason: 'the turn goes on while the card waits');
      await c.answer([CliApprovalChoice.reject], 'not now');
      expect((await approval)['result'], {'decision': 'decline', 'reason': 'not now'});
      expect(c.state.pendingQuestion, isNull);
      expect(c.state.approval, isNull);
      expect(c.state.task, TaskState.generation);

      final again = server.ask('turn/approve', {
        'sessionId': 'abc',
        'turnId': 't1',
        'tool': 'write_file',
        'title': 'Overwrite a.txt',
        'detail': '+x',
        'reason': '',
        'canRemember': true,
        'kind': 'write',
      });
      await _settle();
      expect(c.state.pendingQuestion?.options, contains(CliApprovalChoice.approveForSession));
      await c.answer([CliApprovalChoice.approveForSession], null);
      expect((await again)['result'], {'decision': 'acceptForSession'});
      server.event('abc', 't1', 'turn/completed', {'status': 'completed', 'meter': {}});
      await _settle();
      expect(c.state.messages.where((m) => m.role == Role.user), hasLength(1), reason: 'an approval is no message');
    });

    test('CHAT-083 「拒否して止める」 says no to the command line, with the reason, and then stops the reply', () async {
      final c = chat(id: 'abc');
      unawaited(c.send('run it'));
      await _settle();
      final approval = server.ask('turn/approve', {'sessionId': 'abc', 'turnId': 't1', 'tool': 'run_command', 'title': r'$ rm -rf build', 'kind': 'command'});
      await _settle();
      expect(c.state.pendingQuestion?.options.last, CliApprovalChoice.rejectAndStop);
      await c.answer([CliApprovalChoice.rejectAndStop], 'wrong folder');
      expect((await approval)['result'], {'decision': 'decline', 'reason': 'wrong folder'});
      await _settle();
      expect(server.callsOf('turn/interrupt'), hasLength(1), reason: 'the reply is stopped after the no');
      expect(server.callsOf('turn/interrupt').single['params'], {'sessionId': 'abc'});
      expect(c.state.pendingQuestion, isNull);
      server.event('abc', 't1', 'turn/completed', {'status': 'interrupted', 'meter': {}});
      await _settle();
      expect(c.isRunning, isFalse);
      expect(c.state.task, TaskState.cancelled);
    });

    test('CHAT-087 an approval the command line can save offers 「保存して今後は確認しない」, answered as acceptAlways', () async {
      final c = chat(id: 'abc');
      unawaited(c.send('run it'));
      await _settle();
      final saved = server.ask('turn/approve', {'sessionId': 'abc', 'turnId': 't1', 'tool': 'run_command', 'title': r'$ cargo test', 'kind': 'command', 'canSave': true});
      await _settle();
      expect(c.state.pendingQuestion?.options, contains(CliApprovalChoice.approveAlways));
      await c.answer([CliApprovalChoice.approveAlways], null);
      expect((await saved)['result'], {'decision': 'acceptAlways'});
      final plain = server.ask('turn/approve', {'sessionId': 'abc', 'turnId': 't1', 'tool': 'run_command', 'title': r'$ rm x', 'kind': 'command'});
      await _settle();
      expect(c.state.pendingQuestion?.options, isNot(contains(CliApprovalChoice.approveAlways)));
      await c.answer([CliApprovalChoice.reject], null);
      expect((await plain)['result'], {'decision': 'decline'});
    });

    test('CHAT-088 a question with several choices, or choices only, is shown as the command line asks it', () async {
      final c = chat(id: 'abc');
      unawaited(c.send('go'));
      await _settle();
      final multi = server.ask('turn/ask', {'sessionId': 'abc', 'turnId': 't1', 'question': 'Which tests?', 'options': ['unit', 'e2e', 'ui'], 'multiSelect': true, 'allowFreeInput': false});
      await _settle();
      final tile = c.state.pendingQuestion!;
      expect(tile.multiSelect, isTrue);
      expect(tile.allowFreeInput, isFalse);
      await c.answer(['unit', 'ui'], null);
      expect((await multi)['result'], {'answer': 'unit, ui'});
      final open = server.ask('turn/ask', {'sessionId': 'abc', 'turnId': 't1', 'question': 'Anything else?'});
      await _settle();
      expect(c.state.pendingQuestion?.allowFreeInput, isTrue, reason: 'no choices: a typed answer');
      expect(c.state.pendingQuestion?.multiSelect, isFalse);
      await c.answer(const [], 'no');
      expect((await open)['result'], {'answer': 'no'});
    });

    test('a card the command line no longer waits for goes; a question is answered as a message', () async {
      final c = chat(id: 'abc');
      unawaited(c.send('go'));
      await _settle();
      final first = server.ask('turn/approve', {'sessionId': 'abc', 'turnId': 't1', 'tool': 'run_command', 'title': r'$ ls', 'kind': 'command'});
      final firstId = server.lastAskId;
      final question = server.ask('turn/ask', {'sessionId': 'abc', 'turnId': 't1', 'question': 'Which file?', 'options': ['a', 'b']});
      await _settle();
      expect(c.state.pendingQuestion?.title, r'$ ls', reason: 'one card at a time, in order');
      server.notify('serverRequest/resolved', {'id': firstId});
      expect((await first)['result'], {'decision': 'decline'});
      await _settle();
      expect(c.state.approval, isNull);
      expect(c.state.pendingQuestion?.title, 'Which file?');
      expect(c.state.pendingQuestion?.options, ['a', 'b']);
      await c.answer(['b'], null);
      expect((await question)['result'], {'answer': 'b'});
      server
        ..event('abc', 't1', 'turn/text', {'delta': 'Reading b'})
        ..event('abc', 't1', 'turn/completed', {'status': 'completed', 'meter': {}});
      await _settle();
      final m = c.state.messages;
      expect([for (final x in m) '${x.role.name}:${x.text}'], ['user:go', 'assistant:', 'user:b', 'assistant:Reading b']);
      expect(c.userInputs, 2);
    });

    test('several chats ask at once; each card is its own chat\'s, and a session no chat runs gets a no', () async {
      final a = chat(id: 'a');
      final b = chat(id: 'b');
      unawaited(a.send('x'));
      await _settle();
      unawaited(b.send('y'));
      await _settle();
      final toA = server.ask('turn/approve', {'sessionId': 'a', 'turnId': 't1', 'tool': 'run_command', 'title': 'A'});
      final toB = server.ask('turn/ask', {'sessionId': 'b', 'turnId': 't2', 'question': 'B?', 'options': []});
      final nobody = await server.ask('turn/approve', {'sessionId': 'zzz', 'tool': 'run_command', 'title': 'Z'});
      expect(nobody['result'], {'decision': 'decline'});
      expect((await server.ask('turn/ask', {'sessionId': 'zzz', 'question': '?'}))['result'], {'answer': null});
      await _settle();
      expect(a.state.pendingQuestion?.title, 'A');
      expect(b.state.pendingQuestion?.title, 'B?');
      await b.answer(const [], 'free text');
      await a.answer([CliApprovalChoice.approve], null);
      expect((await toA)['result'], {'decision': 'accept'});
      expect((await toB)['result'], {'answer': 'free text'});
    });

    test('stop interrupts the turn; the stopped reply can go on', () async {
      final ended = <String>[];
      final c = chat(id: 'abc', ended: ended);
      final done = c.send('long');
      await _settle();
      server.event('abc', 't1', 'turn/text', {'delta': 'Part one'});
      await _settle();
      c.stop();
      await _settle();
      expect(server.callsOf('turn/interrupt').single['params'], {'sessionId': 'abc'});
      server
        ..event('abc', 't1', 'turn/notice', {'level': 'warn', 'message': 'Stopped'})
        ..event('abc', 't1', 'turn/completed', {'status': 'interrupted', 'meter': {}});
      await done.timeout(const Duration(seconds: 2));
      expect(c.state.task, TaskState.cancelled);
      expect(c.state.notice, isNull);
      expect(c.state.messages.last.finish, FinishReason.cancelled);
      expect(c.state.canContinue, isTrue);
      expect(ended, ['abc:interrupted']);

      final resumed = c.continueReply();
      await _settle();
      expect(server.callsOf('turn/start').last['params'], {'sessionId': 'abc', 'thinking': true, 'mode': 'continue'});
      server
        ..event('abc', 't2', 'turn/text', {'delta': 'part two'})
        ..event('abc', 't2', 'turn/completed', {'status': 'completed', 'meter': {}});
      await resumed.timeout(const Duration(seconds: 2));
      expect(c.state.messages, hasLength(2));
      expect(c.state.messages.last.text, 'Part one\n\npart two');
      expect(c.state.messages.last.finish, FinishReason.eog);

      final again = c.regenerate();
      await _settle();
      expect(server.callsOf('turn/start').last['params'], {'sessionId': 'abc', 'thinking': true, 'mode': 'regenerate'});
      expect(c.state.messages, hasLength(1));
      server
        ..event('abc', 't3', 'turn/text', {'delta': 'New'})
        ..event('abc', 't3', 'turn/completed', {'status': 'completed', 'meter': {}});
      await again.timeout(const Duration(seconds: 2));
      expect(c.state.messages.last.text, 'New');
    });

    test('a failed turn shows its error; a busy session says so', () async {
      final c = chat(id: 'abc');
      final done = c.send('x');
      await _settle();
      server
        ..event('abc', 't1', 'turn/notice', {'level': 'error', 'message': 'HTTP 401 from the provider'})
        ..event('abc', 't1', 'turn/completed', {'status': 'failed', 'error': 'HTTP 401 from the provider', 'meter': {}});
      await done.timeout(const Duration(seconds: 2));
      expect(c.state.task, TaskState.error);
      expect(c.state.error, 'HTTP 401 from the provider');
      expect(c.state.messages.last.role, Role.assistant);
      expect(c.state.messages.last.finish, FinishReason.error);

      server.startError = {'code': appServerBusy, 'message': 'busy'};
      final d = chat(id: 'abc');
      await d.send('y').timeout(const Duration(seconds: 2));
      expect(d.state.task, TaskState.error);
      expect(d.state.error, contains('別の返信'));
      expect(d.isRunning, isFalse);
    });

    test('a text written meanwhile reaches the reply at the next tool, and the rest is the next message', () async {
      final c = chat(id: 'abc');
      unawaited(c.send('first'));
      await _settle();
      expect(c.interject('and also this'), isTrue);
      expect(c.state.queued, ['and also this']);
      expect(server.callsOf('turn/steer'), isEmpty, reason: 'taken back until a tool runs');
      server.event('abc', 't1', 'turn/toolStart', {'name': 'read_file', 'summary': 'a'});
      await _settle();
      expect(server.callsOf('turn/steer').single['params'], {'sessionId': 'abc', 'text': 'and also this'});
      expect(c.state.queued, isEmpty);
      server
        ..event('abc', 't1', 'turn/toolEnd', {'name': 'read_file', 'ok': true, 'summary': 'read a'})
        ..event('abc', 't1', 'turn/text', {'delta': 'Sure'});
      await _settle();
      expect([for (final m in c.state.messages) '${m.role.name}:${m.text}'], ['user:first', 'assistant:', 'user:and also this', 'assistant:Sure']);
      expect(c.state.messages[1].activities.single.summary, 'read a');

      c.interject('one more');
      server.event('abc', 't1', 'turn/completed', {'status': 'completed', 'meter': {}});
      await _settle();
      expect(server.callsOf('turn/start'), hasLength(2), reason: 'what the reply did not read is sent next');
      expect(server.callsOf('turn/start').last['params']['input'], 'one more');
      expect(c.state.queued, isEmpty);
    });

    test('a page of the show tool becomes the block the chat draws', () async {
      final c = chat(id: 'abc', page: (title, path, url) async => '```arce-view\n{"port":$url}\n```');
      unawaited(c.send('show me'));
      await _settle();
      server
        ..event('abc', 't1', 'turn/page', {'title': 'Site', 'path': '/w/index.html', 'url': '8080'})
        ..event('abc', 't1', 'turn/completed', {'status': 'completed', 'meter': {}});
      await _settle();
      expect(c.state.messages.last.text, '```arce-view\n{"port":8080}\n```');
    });

    test('CHAT-084 「元に戻す」 has the command line put back the files of the last turn, and says which', () async {
      final ended = <String>[];
      final c = chat(id: 'abc', ended: ended);
      expect(c.canUndo, isFalse, reason: 'no reply yet');
      c.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'x'), UiMessage(id: 1, role: Role.assistant, text: 'y')],
        history: [],
        nextId: 2,
      ));
      expect(c.canUndo, isTrue);
      server.methods['session/undo'] = (p) => {'undone': true, 'turn': 2, 'files': ['src/a.rs', 'b.txt']};
      expect(await c.undoFiles(), '元に戻しました: src/a.rs、b.txt');
      expect(server.callsOf('session/undo').single['params'], {'sessionId': 'abc'});
      expect(ended, ['abc:completed'], reason: 'the app reads the session file again');
      server.methods['session/undo'] = (p) => {'undone': false, 'turn': null, 'files': []};
      expect(await c.undoFiles(), '元に戻すファイルの変更はありません');
      server.methods['session/undo'] = (p) => {'error': {'code': appServerBusy, 'message': 'busy'}};
      expect(await c.undoFiles(), '返信の最中は元に戻せません');
      expect(ended, hasLength(1));
    });

    test('CHAT-085 the token line of a chat on the command line counts its instructions, tools and conversation as it does', () async {
      server.methods['session/context'] = (p) =>
          {'model': 'p|m', 'instructions': 1500, 'tools': 2500, 'conversation': 800, 'input': 0, 'total': 4800, 'context': 131072, 'line': '~4,800 tokens'};
      final c = chat(id: 'abc', options: const CliTurnOptions(model: 'p|m', cwd: '/w'));
      final first = await c.commandLineContext();
      expect(first?.instructions, 1500);
      expect(first?.tools, 2500);
      expect(first?.conversation, 800);
      expect(first?.context, 131072);
      expect(server.callsOf('session/context').single['params'], {'sessionId': 'abc', 'model': 'p|m', 'cwd': '/w'});
      // the same conversation and model: counted once
      await c.commandLineContext();
      expect(server.callsOf('session/context'), hasLength(1));
      // a new conversation (no session yet) is counted too, without a session id
      final fresh = chat(options: const CliTurnOptions(cwd: '/w'));
      await fresh.commandLineContext();
      expect(server.callsOf('session/context').last['params'], {'cwd': '/w'});
      // a model the command line cannot resolve: no count (the app's own estimate stands)
      server.methods['session/context'] = (p) => {'model': 'x|y', 'error': 'no provider x'};
      final other = chat(id: 'zzz');
      expect(await other.commandLineContext(), isNull);
    });

    test('COMP-051 a turn of a chat on the command line carries the mode chosen in the chat bar', () async {
      final c = chat(id: 'abc', options: const CliTurnOptions(permissionMode: 'plan'));
      unawaited(c.send('look around'));
      await _settle();
      expect(server.callsOf('turn/start').single['params']['permissionMode'], 'plan');
      server.event('abc', 't1', 'turn/completed', {'status': 'completed', 'meter': {}});
      await _settle();
      // none chosen: the command line's own mode, so the key is left out
      final d = chat(id: 'def');
      unawaited(d.send('x'));
      await _settle();
      expect((server.callsOf('turn/start').last['params'] as Map).containsKey('permissionMode'), isFalse);
      server.event('def', 't2', 'turn/completed', {'status': 'completed', 'meter': {}});
      await _settle();
    });

    test('SET-110 the tools a conversation does not ask about again come from the command line, and go back to asking', () async {
      server.methods['session/approvals'] = (p) => {'tools': ['write_file']};
      server.methods['session/revoke'] = (p) => {'revoked': p['tools'] ?? ['write_file']};
      final c = chat(id: 'abc');
      expect(await c.approvedTools(), ['write_file']);
      await c.revokeApproved(['write_file']);
      await c.revokeApproved();
      expect([for (final call in server.callsOf('session/revoke')) call['params']], [
        {'sessionId': 'abc', 'tools': ['write_file']},
        {'sessionId': 'abc'},
      ]);
      expect(await chat().approvedTools(), isEmpty, reason: 'a new conversation has none');
    });

    test('CHAT-086 a tool card keeps the change it made, all a command printed, and the steps of a plan', () async {
      final c = chat(id: 'abc');
      unawaited(c.send('fix it'));
      await _settle();
      server
        ..event('abc', 't1', 'turn/toolStart', {'name': 'edit_file', 'summary': 'src/a.rs'})
        ..event('abc', 't1', 'turn/toolDiff', {'name': 'edit_file', 'diff': '--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-old\n+new\n'})
        ..event('abc', 't1', 'turn/toolEnd', {'name': 'edit_file', 'ok': true, 'summary': 'edited src/a.rs'})
        ..event('abc', 't1', 'turn/toolStart', {'name': 'run_command', 'summary': r'$ cargo test'})
        ..event('abc', 't1', 'turn/toolOutput', {'name': 'run_command', 'line': 'running 2 tests'})
        ..event('abc', 't1', 'turn/toolOutput', {'name': 'run_command', 'line': 'test result: ok'})
        ..event('abc', 't1', 'turn/toolEnd', {'name': 'run_command', 'ok': true, 'summary': 'exit 0'})
        ..event('abc', 't1', 'turn/toolStart', {'name': 'update_plan', 'summary': 'plan'})
        ..event('abc', 't1', 'turn/plan', {
          'items': [
            {'step': 'read the code', 'status': 'completed'},
            {'step': 'fix the bug', 'status': 'in_progress'},
            {'step': 'run the tests', 'status': 'pending'},
          ],
        })
        ..event('abc', 't1', 'turn/toolEnd', {'name': 'update_plan', 'ok': true, 'summary': 'Plan updated.'})
        ..event('abc', 't1', 'turn/completed', {'status': 'completed', 'meter': {}});
      await _settle();
      final a = c.state.messages.last.activities;
      expect(a.map((x) => x.summary), ['edited src/a.rs（+1 −1）', 'exit 0', 'Plan updated.']);
      expect(a[0].detail, '--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-old\n+new');
      expect(a[0].detailIsDiff, isTrue);
      expect(a[1].detail, 'running 2 tests\ntest result: ok');
      expect(a[1].detailIsDiff, isFalse);
      expect(a[2].detail, '✓ read the code\n▶ fix the bug\n・ run the tests');
      // kept with the conversation
      expect(ToolActivity.fromJson(a[0].toJson()).detail, a[0].detail);
    });

    test('COMP-055 a turn runs in the conversation\'s folder, with the folders it added; the folder and its trust are asked of the command line', () async {
      final c = chat(id: 'abc', options: const CliTurnOptions(cwd: '/home/me/project', addDirs: ['/home/me/shared']));
      unawaited(c.send('look'));
      await _settle();
      final params = server.callsOf('turn/start').single['params'] as Map;
      expect(params['cwd'], '/home/me/project');
      expect(params['addDirs'], ['/home/me/shared']);
      server.event('abc', 't1', 'turn/completed', {'status': 'completed', 'meter': {}});
      await _settle();
      server.methods['folder/info'] = (p) => {'cwd': '/home/me/project', 'root': '/home/me/project', 'trusted': false, 'projectSettings': true};
      server.methods['folder/trust'] = (p) => {'root': '/home/me/project', 'trusted': p['trusted']};
      final info = await client.folderInfo(sessionId: 'abc');
      expect(info.cwd, '/home/me/project');
      expect(info.projectSettings, isTrue);
      expect(await client.trustFolder('/home/me/project/src', trusted: true), '/home/me/project');
      expect(server.callsOf('folder/info').single['params'], {'sessionId': 'abc'});
      expect(server.callsOf('folder/trust').single['params'], {'cwd': '/home/me/project/src', 'trusted': true});
    });

    test('compaction runs on the command line', () async {
      final ended = <String>[];
      final c = chat(id: 'abc', ended: ended);
      c.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'x'), UiMessage(id: 1, role: Role.assistant, text: 'y')],
        history: [],
        nextId: 2,
      ));
      expect(c.canCompact, isTrue);
      expect(await c.compactNow(), contains('要約しました'));
      expect(server.callsOf('session/compact').single['params'], {'sessionId': 'abc'});
      expect(ended, ['abc:completed']);
    });
  });
}
