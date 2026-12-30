import 'dart:async';

import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/engine/demo_engine.dart';
import 'package:arce_ai/services/app_server.dart';
import 'package:arce_ai/services/cli_chat.dart';
import 'package:arce_ai/services/slash_commands.dart';
import 'package:flutter_test/flutter_test.dart';

import 'cli_chat_test.dart' show TurnServer;

void main() {
  test('COMP-052 a command is a / and a name at the start; the list follows what is typed until a space', () {
    expect(SlashCommands.parse('/init'), ('init', ''));
    expect(SlashCommands.parse('  /memory  use tabs \n and spaces '), ('memory', 'use tabs \n and spaces'));
    expect(SlashCommands.parse('/review src/a.rs'), ('review', 'src/a.rs'));
    expect(SlashCommands.parse('hello /init'), isNull);
    expect(SlashCommands.parse('/'), isNull);
    expect(SlashCommands.parse('/日本語'), isNull);
    final all = [...SlashCommands.app, ...SlashCommands.commandLineOnly];
    expect([for (final c in SlashCommands.matching('/', all)) c.name], ['new', 'compact', 'context', 'export', 'undo', 'mode']);
    expect([for (final c in SlashCommands.matching('/CO', all)) c.name], ['compact', 'context']);
    expect(SlashCommands.matching('/mode ', all), isEmpty);
    expect(SlashCommands.matching('mode', all), isEmpty);
    final listed = SlashCommands.fromCommandLine([
      {'name': 'init', 'description': 'Have AGENTS.md written', 'kind': 'builtin'},
      {'name': 'review', 'description': '', 'kind': 'custom'},
      {'name': '', 'kind': 'custom'},
      'junk',
    ]);
    expect([for (final c in listed) '${c.name}:${c.kind.name}'], ['init:builtIn', 'review:custom']);
  });

  group('COMP-053 the command line\'s commands', () {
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

    test('COMP-053 the list, a custom command\'s message and /memory are asked of the command line in the working folder', () async {
      server.methods['commands/list'] = (p) => {
            'commands': [
              {'name': 'init', 'description': 'Have AGENTS.md written', 'kind': 'builtin'},
            ],
          };
      server.methods['commands/expand'] = (p) => {'input': 'Review ${p['args']} carefully.'};
      server.methods['memory/add'] = (p) => {'path': '/w/AGENTS.md'};
      expect(await client.listCommands(cwd: '/w'), hasLength(1));
      expect(await client.expandCommand('review', 'a.rs', cwd: '/w'), 'Review a.rs carefully.');
      expect(await client.addMemory('use tabs', cwd: '/w'), '/w/AGENTS.md');
      expect([for (final c in server.calls.skip(1)) c['params']], [
        {'cwd': '/w'},
        {'name': 'review', 'args': 'a.rs', 'cwd': '/w'},
        {'text': 'use tabs', 'cwd': '/w'},
      ]);
    });

    test('COMP-053 a command\'s message goes to the command line while the chat shows what was typed', () async {
      final c = CliChatController(DemoEngine(), turns: turns, sessionId: () => 'abc', newSessionId: () => 'abc');
      addTearDown(c.dispose);
      unawaited(c.sendExpanded('/review a.rs', 'Review a.rs carefully.'));
      await Future<void>.delayed(const Duration(milliseconds: 80));
      expect(server.callsOf('turn/start').single['params']['input'], 'Review a.rs carefully.');
      expect(c.state.messages.first.role, Role.user);
      expect(c.state.messages.first.text, '/review a.rs');
      server.event('abc', 't1', 'turn/completed', {'status': 'completed', 'meter': {}});
      await Future<void>.delayed(const Duration(milliseconds: 80));
    });
  });
}
