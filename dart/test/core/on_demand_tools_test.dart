import 'dart:convert';

import 'package:arce_ai_base/src/core/on_demand_tools.dart';
import 'package:arce_ai_base/src/core/protocol.dart';
import 'package:test/test.dart';

ToolDefinition _mcp(
  String server,
  String tool,
  String description, {
  bool always = false,
}) => ToolDefinition(
  name: 'mcp_${server}__$tool',
  description: description,
  parameters: const {
    'type': 'object',
    'properties': {
      'owner': {'type': 'string'},
      'title': {'type': 'string'},
      'body': {'type': 'string'},
    },
    'required': ['owner', 'title'],
  },
  alwaysSend: always,
);

List<String> _names(List<ToolDefinition> tools) => [
  for (final t in tools) t.name,
];

void main() {
  final issues = _mcp(
    'gh',
    'create_issue',
    'Create an issue in a repository.\nMore lines here.',
  );
  final files = _mcp('gh', 'get_file_contents', 'Read a file of a repository.');
  final notes = _mcp('notes', 'search_notes', 'Search the notes by a word.');
  final builtins = [
    Protocol.askUser,
    Protocol.webSearch,
    Protocol.getWeather,
    Protocol.getTime,
    Protocol.getSettings,
    Protocol.updateSettings,
    Protocol.addProvider,
    Protocol.runCommand,
    Protocol.ciStatus,
  ];
  final all = [...builtins, issues, files, notes];

  group('which tools are held back', () {
    test('every MCP tool and the less-used built-ins; the others are always sent in full', () {
      final plan = OnDemandTools.plan(all);
      expect(
        _names(plan.held),
        unorderedEquals([
          'web_search',
          'get_weather',
          'get_time',
          'add_provider',
          'ci_status',
          'mcp_gh__create_issue',
          'mcp_gh__get_file_contents',
          'mcp_notes__search_notes',
        ]),
      );
      expect(
        _names(plan.sent),
        containsAll([
          'ask_user',
          'get_settings',
          'update_settings',
          'run_command',
          Protocol.toolSearchName,
          Protocol.mcpCallName,
        ]),
      );
      expect(_names(plan.sent), isNot(contains('web_search')));
      expect(
        _names(plan.callable),
        containsAll(_names(all)),
        reason: 'a held-back tool may still be called',
      );
      expect(plan.onDemand, isTrue);
    });

    test('the built-ins held back are the ones listed in one constant', () {
      expect(
        Protocol.onDemandBuiltins,
        containsAll([
          Protocol.showName,
          Protocol.phoneName,
          Protocol.httpRequestName,
          'web_search',
          'get_weather',
          'get_time',
          Protocol.ciStatusName,
          'add_provider',
        ]),
      );
      for (final name in [
        'ask_user',
        'run_command',
        'shell_session',
        'update_settings',
        'get_settings',
        'delegate',
      ]) {
        expect(Protocol.isOnDemandTool(name), isFalse, reason: name);
      }
    });

    test(
      'a tool the model loaded is sent in full, and drops out of the list',
      () {
        final plan = OnDemandTools.plan(all, loaded: ['mcp_gh__create_issue']);
        expect(_names(plan.sent), contains('mcp_gh__create_issue'));
        expect(_names(plan.held), isNot(contains('mcp_gh__create_issue')));
        expect(plan.instructions, isNot(contains('mcp_gh__create_issue')));
      },
    );

    test('a server set to always send its tools is sent in full', () {
      final always = _mcp('fav', 'do_it', 'Does it.', always: true);
      final plan = OnDemandTools.plan([...all, always]);
      expect(_names(plan.sent), contains('mcp_fav__do_it'));
      expect(_names(plan.held), isNot(contains('mcp_fav__do_it')));
    });

    test(
      'with the setting off, everything is sent as before, and no tool_search',
      () {
        final plan = OnDemandTools.plan(all, enabled: false);
        expect(_names(plan.sent), _names(all));
        expect(plan.held, isEmpty);
        expect(plan.instructions, isEmpty);
        expect(_names(plan.sent), isNot(contains(Protocol.toolSearchName)));
      },
    );

    test('a size above 0: held back only when the definitions would be bigger than that', () {
      final small = OnDemandTools.plan(all, tokens: 100000);
      expect(small.held, isEmpty);
      expect(_names(small.sent), isNot(contains(Protocol.toolSearchName)));
      final big = OnDemandTools.plan(all, tokens: 10);
      expect(big.held, isNotEmpty);
      final candidates = [
        for (final t in all)
          if (OnDemandTools.canHoldBack(t)) t,
      ];
      final exact = OnDemandTools.definitionTokens(candidates);
      expect(OnDemandTools.plan(all, tokens: exact).held, isEmpty);
      expect(OnDemandTools.plan(all, tokens: exact - 1).held, isNotEmpty);
    });

    test('nothing to hold back: nothing changes', () {
      final plan = OnDemandTools.plan([Protocol.askUser, Protocol.runCommand]);
      expect(plan.onDemand, isFalse);
      expect(_names(plan.sent), ['ask_user', 'run_command']);
    });
  });

  group('the section of the instructions', () {
    test('short form: each held-back tool as name and the first line of its description', () {
      final plan = OnDemandTools.plan(all);
      expect(plan.instructions, contains('tool_search'));
      expect(plan.instructions, contains('mcp_call'));
      expect(
        plan.instructions,
        contains('- mcp_gh__create_issue: Create an issue in a repository.'),
      );
      expect(plan.instructions, isNot(contains('More lines here')));
      expect(plan.instructions, contains('- get_weather: '));
      expect(plan.instructions, isNot(contains('- run_command')));
    });

    test('a line is cut to about 80 characters', () {
      final long = _mcp('x', 'long', 'A' * 300);
      final line = OnDemandTools.section([long])
          .split('\n')
          .firstWhere((l) => l.startsWith('- mcp_x__long'));
      expect(line.length, lessThan(100));
      expect(line, endsWith('…'));
    });

    test('long form: more than 100 tools name each server with its count, and the built-ins', () {
      final many = [
        for (var i = 0; i < 120; i++) _mcp('big', 'tool_$i', 'Tool $i.'),
        for (var i = 0; i < 3; i++) _mcp('small', 'tool_$i', 'Tool $i.'),
        Protocol.getWeather,
      ];
      final text = OnDemandTools.section(many);
      expect(text, contains('MCP server big: 120 tools'));
      expect(text, contains('MCP server small: 3 tools'));
      expect(text, contains("the app's own: get_weather"));
      expect(text, isNot(contains('mcp_big__tool_7:')));
      expect(text, contains('tool_search'));
    });

    test(
      'long form too when the list would be more than about 1500 tokens',
      () {
        final wordy = [
          for (var i = 0; i < 80; i++)
            _mcp('w', 'tool_$i', 'Does a long thing number $i ${'x' * 70}'),
        ];
        expect(
          OnDemandTools.section(wordy),
          contains('MCP server w: 80 tools'),
        );
      },
    );
  });

  group('tool_search', () {
    test('names load those tools; an unknown name is said', () {
      final plan = OnDemandTools.plan(all);
      final found = OnDemandTools.search(
        plan,
        const ToolSearch(names: ['mcp_gh__create_issue', 'mcp_gh__nothing']),
      );
      expect(found.loaded, ['mcp_gh__create_issue']);
      final text = found.outcome.response;
      expect(text, contains('- mcp_gh__create_issue: Create an issue'));
      expect(
        text,
        contains(
          'owner (string, required), title (string, required), body (string)',
        ),
      );
      expect(text, contains('No tool is named mcp_gh__nothing'));
      expect(found.outcome.activity.failed, isFalse);
    });

    test('a query finds the best matches by name, description and parameter names, case aside', () {
      final plan = OnDemandTools.plan(all);
      final found = OnDemandTools.search(
        plan,
        const ToolSearch(query: 'ISSUE repository'),
      );
      expect(found.loaded.first, 'mcp_gh__create_issue');
      expect(found.loaded, contains('mcp_gh__get_file_contents'));
      expect(found.loaded, isNot(contains('mcp_notes__search_notes')));
      final weather = OnDemandTools.search(
        plan,
        const ToolSearch(query: 'weather'),
      );
      expect(weather.loaded, ['get_weather']);
      final none = OnDemandTools.search(plan, const ToolSearch(query: 'zzz'));
      expect(none.loaded, isEmpty);
      expect(none.outcome.response, contains('No tool matched "zzz"'));
      expect(none.outcome.activity.failed, isTrue);
    });

    test('a query finds 5 tools at most', () {
      final many = [
        for (var i = 0; i < 20; i++) _mcp('s', 'list_$i', 'List $i.'),
      ];
      final found = OnDemandTools.search(
        OnDemandTools.plan(many),
        const ToolSearch(query: 'list'),
      );
      expect(found.loaded, hasLength(OnDemandTools.searchMaxResults));
    });

    test('a tool already sent in full is described but not loaded again', () {
      final plan = OnDemandTools.plan(all, loaded: ['get_time']);
      final found = OnDemandTools.search(
        plan,
        const ToolSearch(names: ['get_time']),
      );
      expect(found.loaded, isEmpty);
      expect(found.outcome.response, contains('offered in full already'));
    });

    test('without query and names it says what can be loaded', () {
      final found = OnDemandTools.search(
        OnDemandTools.plan(all),
        const ToolSearch(),
      );
      expect(found.loaded, isEmpty);
      expect(found.outcome.response, contains('mcp_notes__search_notes'));
    });
  });

  group('the parser', () {
    final plan = OnDemandTools.plan(all);
    ParseResult parse(String name, Map<String, Object?> arguments) =>
        ToolCallParser.parse(
          jsonEncode({'name': name, 'arguments': arguments}),
          plan.callable,
        );

    test('tool_search reads query and names', () {
      final call =
          (parse('tool_search', {
                'query': 'issue',
                'names': ['a', ' ', 'b'],
              }) as ParseOk).call
              as ToolSearch;
      expect(call.query, 'issue');
      expect(call.names, ['a', 'b']);
      expect(parse('tool_search', {'names': 'a'}), isA<ParseInvalid>());
    });

    test('mcp_find and mcp_describe are aliases of tool_search for old conversations', () {
      final find =
          (parse('mcp_find', {
                'query': 'issue',
                'server': 'gh',
              }) as ParseOk).call
              as ToolSearch;
      expect(find.query, 'issue');
      expect(find.names, isEmpty);
      final describe =
          (parse('mcp_describe', {
                'tool': 'mcp_gh__create_issue',
              }) as ParseOk).call
              as ToolSearch;
      expect(describe.names, ['mcp_gh__create_issue']);
      final byName =
          (parse('mcp_describe', {'name': 'get_time'}) as ParseOk).call
              as ToolSearch;
      expect(byName.names, ['get_time']);
      // where tool_search is not offered, neither are they
      expect(
        ToolCallParser.parse(
          jsonEncode({
            'name': 'mcp_find',
            'arguments': {'query': 'x'},
          }),
          all,
        ),
        isA<ParseInvalid>(),
      );
    });

    test('a held-back tool may be called directly, and through mcp_call', () {
      expect(
        (parse('get_weather', {'location': '東京'}) as ParseOk).call,
        isA<GetWeather>(),
      );
      final through =
          (parse('mcp_call', {
                'name': 'mcp_gh__create_issue',
                'arguments': {'owner': 'a', 'title': 't'},
              }) as ParseOk).call
              as McpCall;
      expect(through.name, 'mcp_gh__create_issue');
      expect(through.arguments, {'owner': 'a', 'title': 't'});
      final time =
          (parse('mcp_call', {
                'name': 'get_time',
                'arguments': {'timezone': 'Asia/Tokyo'},
              }) as ParseOk).call
              as GetTime;
      expect(time.timezone, 'Asia/Tokyo');
      expect(
        parse('mcp_call', {'name': 'mcp_zz__nothing'}),
        isA<ParseInvalid>(),
        reason: 'a tool this turn does not have',
      );
      expect(
        parse('mcp_call', {
          'name': 'run_command',
          'arguments': {'command': 'ls'},
        }),
        isA<ParseInvalid>(),
      );
    });

    test('calledName reads the name a call names', () {
      expect(
        OnDemandTools.calledName('{"name":"get_time","arguments":{}}'),
        'get_time',
      );
      expect(OnDemandTools.calledName('not json'), isNull);
    });
  });
}
