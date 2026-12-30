import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/compaction.dart';
import 'package:arce_ai/core/engine.dart';
import 'package:arce_ai/core/generation.dart';
import 'package:arce_ai/core/protocol.dart';
import 'package:arce_ai/core/tool_runtime.dart';
import 'package:flutter_test/flutter_test.dart';

import 'chat_controller_test.dart' show ScriptedEngine;

/// Runs every call by answering with its kind, and records what ran.
class _Runtime implements ToolRuntime {
  final ran = <String>[];

  @override
  Future<ToolOutcome> run(ToolCall call) async {
    final name = switch (call) {
      McpCall() => call.name,
      GetWeather() => 'get_weather:${call.location}',
      _ => call.runtimeType.toString(),
    };
    ran.add(name);
    return ToolOutcome('ran $name', ToolActivity('Tool', name));
  }
}

const _issues = ToolDefinition(
  name: 'mcp_gh__list_issues',
  description: 'List the issues of a repository.',
  parameters: {
    'type': 'object',
    'properties': {
      'repo': {'type': 'string'},
    },
    'required': ['repo'],
  },
);

String _call(String name, String arguments) =>
    '<tool_call>\n{"name":"$name","arguments":$arguments}\n</tool_call>';

List<String> _sent(GenerateRequest request) => [
  for (final t in request.tools) t.name,
];

void main() {
  group('tool details on demand in the chat', () {
    test('CHAT-089 tool_search loads a tool: the next request sends it in full, and the model calls it directly', () async {
      final engine = ScriptedEngine([
        (
          _call('tool_search', '{"names":["mcp_gh__list_issues"]}'),
          FinishReason.eog,
        ),
        (_call('mcp_gh__list_issues', '{"repo":"a/b"}'), FinishReason.eog),
        ('3 件あります', FinishReason.eog),
      ]);
      final runtime = _Runtime();
      final chat = ChatController(
        engine,
        toolRuntime: runtime,
        extraTools: () async => [_issues],
      );
      await chat.send('issue を見せて');

      final first = engine.requests[0];
      expect(_sent(first), isNot(contains('mcp_gh__list_issues')));
      expect(_sent(first), contains(Protocol.toolSearchName));
      expect(
        first.prompt,
        contains('- mcp_gh__list_issues: List the issues of a repository.'),
        reason: 'the instructions list what can be loaded',
      );
      expect(
        first.toolCallSchema,
        isNot(contains('mcp_gh__list_issues')),
        reason: 'the grammar knows only what is sent',
      );

      final second = engine.requests[1];
      expect(_sent(second), contains('mcp_gh__list_issues'));
      expect(second.toolCallSchema, contains('mcp_gh__list_issues'));
      expect(second.prompt, contains('Loaded: from your next request on'));
      expect(
        second.prompt.substring(0, second.prompt.indexOf('# Tools')),
        isNot(contains('mcp_gh__list_issues')),
        reason: 'a loaded tool leaves the list in the instructions',
      );
      expect(runtime.ran, ['mcp_gh__list_issues']);
      expect(chat.loadedTools, ['mcp_gh__list_issues']);
      expect(chat.state.task, TaskState.completed);
    });

    test('CHAT-089 a query loads the best matches', () async {
      final engine = ScriptedEngine([
        (_call('tool_search', '{"query":"issues"}'), FinishReason.eog),
        ('見つかりました', FinishReason.eog),
      ]);
      final chat = ChatController(engine, extraTools: () async => [_issues]);
      await chat.send('issue');
      expect(chat.loadedTools, ['mcp_gh__list_issues']);
      expect(_sent(engine.requests[1]), contains('mcp_gh__list_issues'));
    });

    test('CHAT-089 a held-back tool called directly before it was loaded runs with the same checks, and is loaded', () async {
      final engine = ScriptedEngine([
        (_call('get_weather', '{"location":"東京"}'), FinishReason.eog),
        ('晴れです', FinishReason.eog),
      ]);
      final runtime = _Runtime();
      final chat = ChatController(engine, toolRuntime: runtime);
      await chat.send('天気は？');
      expect(_sent(engine.requests[0]), isNot(contains('get_weather')));
      expect(runtime.ran, ['get_weather:東京']);
      expect(chat.loadedTools, ['get_weather']);
      expect(_sent(engine.requests[1]), contains('get_weather'));
    });

    test('CHAT-089 a held-back tool that writes, called directly, still waits for the approval card', () async {
      const push = ToolDefinition(
        name: 'mcp_gh__push_files',
        description: 'Push files.',
        parameters: {'type': 'object', 'properties': {}},
      );
      final engine = ScriptedEngine([
        (_call('mcp_gh__push_files', '{}'), FinishReason.eog),
      ]);
      final runtime = _Runtime();
      final chat = ChatController(
        engine,
        toolRuntime: runtime,
        extraTools: () async => [push],
        mcpApproval: (name, [args = const {}]) => name == 'mcp_gh__push_files',
      );
      await chat.send('push');
      expect(runtime.ran, isEmpty);
      expect(chat.state.pendingTool!.name, 'mcp_gh__push_files');
      expect(chat.loadedTools, ['mcp_gh__push_files']);
    });

    test('CHAT-089 mcp_call calls a held-back tool without loading it', () async {
      final engine = ScriptedEngine([
        (
          _call(
            'mcp_call',
            '{"name":"mcp_gh__list_issues","arguments":{"repo":"a/b"}}',
          ),
          FinishReason.eog,
        ),
        ('どうぞ', FinishReason.eog),
      ]);
      final runtime = _Runtime();
      final chat = ChatController(
        engine,
        toolRuntime: runtime,
        extraTools: () async => [_issues],
      );
      await chat.send('issue');
      expect(runtime.ran, ['mcp_gh__list_issues']);
      expect(chat.loadedTools, isEmpty);
      expect(_sent(engine.requests[1]), isNot(contains('mcp_gh__list_issues')));
    });

    test(
      'CHAT-089 the old mcp_find and mcp_describe are answered as tool_search',
      () async {
        final engine = ScriptedEngine([
          (_call('mcp_find', '{"query":"issues"}'), FinishReason.eog),
          (_call('mcp_describe', '{"tool":"get_time"}'), FinishReason.eog),
          ('はい', FinishReason.eog),
        ]);
        final chat = ChatController(engine, extraTools: () async => [_issues]);
        await chat.send('探して');
        expect(chat.loadedTools, ['mcp_gh__list_issues', 'get_time']);
      },
    );

    test(
      'SET-116 with the setting off every tool is sent in full and nothing is listed',
      () async {
        final engine = ScriptedEngine([('はい', FinishReason.eog)]);
        final chat = ChatController(
          engine,
          settings: () => const GenerationSettings(toolsOnDemand: false),
          extraTools: () async => [_issues],
        );
        await chat.send('こんにちは');
        final request = engine.requests.single;
        expect(
          _sent(request),
          containsAll(['mcp_gh__list_issues', 'web_search', 'get_weather']),
        );
        expect(_sent(request), isNot(contains(Protocol.toolSearchName)));
        expect(request.prompt, isNot(contains('tool_search')));
      },
    );

    test('SET-116 with a size set, small definitions are sent in full', () async {
      final engine = ScriptedEngine([('はい', FinishReason.eog)]);
      final chat = ChatController(
        engine,
        settings: () => const GenerationSettings(toolsOnDemandTokens: 100000),
        extraTools: () async => [_issues],
      );
      await chat.send('こんにちは');
      expect(_sent(engine.requests.single), contains('mcp_gh__list_issues'));
    });

    test(
      'CHAT-091 the loaded tools are kept with the conversation and come back with it',
      () async {
        final engine = ScriptedEngine([
          (
            _call('tool_search', '{"names":["mcp_gh__list_issues"]}'),
            FinishReason.eog,
          ),
          ('読み込みました', FinishReason.eog),
        ]);
        final chat = ChatController(engine, extraTools: () async => [_issues]);
        await chat.send('準備して');
        final json = chat.snapshot().toJson();
        expect(json['loadedTools'], ['mcp_gh__list_issues']);

        final engine2 = ScriptedEngine([('続きです', FinishReason.eog)]);
        final reopened = ChatController(
          engine2,
          extraTools: () async => [_issues],
        )..restore(ConversationSnapshot.fromJson(json));
        expect(reopened.loadedTools, ['mcp_gh__list_issues']);
        await reopened.send('続けて');
        expect(_sent(engine2.requests.single), contains('mcp_gh__list_issues'));
        // an older save has none
        final old = Map<String, Object?>.of(json)..remove('loadedTools');
        expect(ConversationSnapshot.fromJson(old).loadedTools, isEmpty);
      },
    );

    test('CHAT-091 summarizing the conversation forgets the loaded tools: the model searches again', () async {
      final engine = ScriptedEngine([
        (
          _call('tool_search', '{"names":["mcp_gh__list_issues"]}'),
          FinishReason.eog,
        ),
        ('一つ目', FinishReason.eog),
        ('二つ目', FinishReason.eog),
        ('まとめ', FinishReason.eog),
        ('三つ目', FinishReason.eog),
      ]);
      final chat = ChatController(
        engine,
        settings: () => const GenerationSettings(
          compaction: CompactionSettings(keepTurns: 1),
        ),
        extraTools: () async => [_issues],
      );
      await chat.send('質問1');
      await chat.send('質問2');
      expect(chat.loadedTools, ['mcp_gh__list_issues']);
      expect(await chat.compactNow(), contains('要約しました'));
      expect(chat.loadedTools, isEmpty);
      await chat.send('質問3');
      expect(
        _sent(engine.requests.last),
        isNot(contains('mcp_gh__list_issues')),
      );
    });

    test('CHAT-090 the size of the next request counts only what is sent', () async {
      final engine = ScriptedEngine([
        (
          _call('tool_search', '{"names":["mcp_gh__list_issues"]}'),
          FinishReason.eog,
        ),
        ('はい', FinishReason.eog),
      ]);
      final chat = ChatController(engine, extraTools: () async => [_issues]);
      final before = await chat.promptParts('');
      expect(before.tools, isNot(contains('List the issues of a repository')));
      expect(before.system, contains('- mcp_gh__list_issues: List the issues'));
      await chat.send('読み込んで');
      final after = await chat.promptParts('');
      expect(after.tools, contains('List the issues of a repository'));
    });
  });
}
