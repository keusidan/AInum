import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/core/engine.dart';
import 'package:arce_ai/core/generation.dart';
import 'package:arce_ai/services/device_kv_snapshots.dart';
import 'package:arce_ai/services/device_model_api.dart';
import 'package:arce_ai/services/kv_snapshots.dart';
import 'package:arce_ai/services/session_engine.dart';
import 'package:flutter_test/flutter_test.dart';

/// The device engine of the tests. Without [script], each request gets a stream the test writes.
/// Its "KV state" is the last prompt it read, which is what it saves and loads.
class FakeEngine implements InferenceEngine, KvStatePersistence {
  bool loaded = true;
  final requests = <GenerateRequest>[];
  final runs = <StreamController<GenerationEvent>>[];
  List<GenerationEvent> Function(GenerateRequest request)? script;
  int cancels = 0;
  String state = '';
  final log = <String>[];

  @override
  bool get isLoaded => loaded;
  @override
  Future<void> load(LoadParams params) async => loaded = true;
  @override
  Future<void> unload() async => loaded = false;

  @override
  Stream<GenerationEvent> generate(GenerateRequest request) {
    requests.add(request);
    log.add('generate ${_tag(request.prompt)}');
    state = request.prompt;
    final s = script;
    if (s != null) return Stream.fromIterable(s(request));
    final c = StreamController<GenerationEvent>();
    runs.add(c);
    return c.stream;
  }

  @override
  void cancel() {
    cancels++;
    for (final c in runs) {
      if (!c.isClosed) {
        c.add(const Finished(FinishReason.cancelled));
        c.close();
      }
    }
  }

  @override
  Future<int> saveKvState(String path, {required int minTokens}) async {
    log.add('save ${_tag(state)}');
    File(path).writeAsStringSync(state);
    return state.length;
  }

  @override
  Future<int> loadKvState(String path) async {
    state = File(path).readAsStringSync();
    log.add('load ${_tag(state)}');
    return 10;
  }

  /// The user's first words, to tell the conversations apart in [log].
  static String _tag(String prompt) {
    final m = RegExp(r'<\|im_start\|>user\n([^<]*)').firstMatch(prompt);
    return m?.group(1) ?? '?';
  }
}

/// A server-sent event stream read as the command line reads it: lines starting with `data:`,
/// up to `[DONE]`; anything else (comments) is skipped.
List<Map<String, Object?>> sse(String body, {bool requireDone = true}) {
  final out = <Map<String, Object?>>[];
  var done = false;
  for (final line in body.split('\n')) {
    final l = line.replaceAll('\r', '');
    if (!l.startsWith('data:')) continue;
    final data = l.substring(5).trim();
    if (data == '[DONE]') {
      done = true;
      break;
    }
    if (data.isEmpty) continue;
    out.add(jsonDecode(data) as Map<String, Object?>);
  }
  if (requireDone) expect(done, isTrue, reason: 'the stream ends with [DONE]');
  return out;
}

class Answer {
  Answer(this.status, this.body, this.headers);
  final int status;
  final String body;
  final HttpHeaders headers;
  Object? get json => jsonDecode(body);
}

Future<void> until(bool Function() test, {Duration timeout = const Duration(seconds: 5)}) async {
  final end = DateTime.now().add(timeout);
  while (!test()) {
    if (DateTime.now().isAfter(end)) fail('timed out waiting');
    await Future<void>.delayed(const Duration(milliseconds: 10));
  }
}

Map<String, Object?> userMessage(String text) => {
      'messages': [
        {'role': 'user', 'content': text},
      ],
    };

void main() {
  late FakeEngine engine;
  late ExclusiveLease lease;
  late DeviceModelApi api;
  late HttpClient client;
  late List<DeviceModelInfo> installed;
  final busyCalls = <bool>[];

  Future<Answer> send(String method, String path, {Object? body, String? token, Map<String, String> headers = const {}}) async {
    final uri = Uri.parse('${api.baseUrl}$path');
    final request = await client.openUrl(method, uri);
    final t = token ?? api.token;
    if (t != null) request.headers.set('authorization', 'Bearer $t');
    headers.forEach(request.headers.set);
    if (body != null) {
      request.headers.contentType = ContentType.json;
      request.write(jsonEncode(body));
    }
    final response = await request.close();
    final text = await utf8.decoder.bind(response).join();
    return Answer(response.statusCode, text, response.headers);
  }

  Future<Answer> chat(Map<String, Object?> body, {Map<String, String> headers = const {}}) =>
      send('POST', '/chat/completions', body: body, headers: headers);

  setUp(() async {
    engine = FakeEngine();
    lease = ExclusiveLease();
    installed = const [DeviceModelInfo('qwen3-4b', loaded: true), DeviceModelInfo('gemma-3n')];
    busyCalls.clear();
    api = DeviceModelApi(
      engine: engine,
      lease: lease,
      models: () => installed,
      keepAliveEvery: const Duration(milliseconds: 40),
      stopGrace: const Duration(milliseconds: 300),
      onBusyChanged: busyCalls.add,
    );
    await api.start();
    client = HttpClient();
  });

  tearDown(() async {
    client.close(force: true);
    await api.stop();
  });

  test('listens on 127.0.0.1 with a token, and refuses requests without it', () async {
    expect(api.baseUrl!.host, '127.0.0.1');
    expect(api.baseUrl!.path, '/v1');
    expect(api.token!.length, greaterThanOrEqualTo(40));

    final none = await send('GET', '/models', token: '');
    expect(none.status, 401);
    expect(((none.json as Map)['error'] as Map)['code'], 'invalid_api_key');
    final wrong = await send('GET', '/models', token: '${api.token}x');
    expect(wrong.status, 401);
    final chatWrong = await send('POST', '/chat/completions', token: 'nope', body: userMessage('hi'));
    expect(chatWrong.status, 401);
    expect(engine.requests, isEmpty);

    final ok = await send('GET', '/models');
    expect(ok.status, 200);
    final ids = [for (final m in (ok.json as Map)['data'] as List) (m as Map)['id']];
    expect(ids, ['device', 'qwen3-4b', 'gemma-3n']);

    expect((await send('GET', '/nothing')).status, 404);
  });

  test('the provider table for the command line carries no token', () {
    final t = DeviceModelApi.cliProviderTable(api.baseUrl!, contextTokens: 8192);
    expect(t['id'], DeviceModelApi.providerId);
    expect(t['base_url'], 'http://127.0.0.1:${api.port}/v1');
    expect(t['tool_mode'], 'native');
    expect(t['prompt_cache'], isTrue);
    final model = (t['models'] as List).single as Map;
    expect(model['id'], DeviceModelApi.alias);
    expect(model['context_tokens'], 8192);
    expect((model['thinking'] as Map)['format'], 'chat_template');
    expect(jsonEncode(t), isNot(contains(api.token!)));
  });

  test('a given free port and token are used', () async {
    final port = api.port!;
    final token = api.token!;
    await api.stop();
    await api.start(port: port, token: token);
    expect(api.port, port);
    expect(api.token, token);
    expect((await send('GET', '/models')).status, 200);
  });

  test('a streamed reply comes as the SSE chunks the command line reads', () async {
    engine.script = (_) => const [
          Piece('<think>'),
          Piece('pondering'),
          Piece('</think>\n\nHel'),
          Piece('lo'),
          Finished(FinishReason.eog),
        ];
    final answer = await chat({
      'model': 'device',
      'stream': true,
      'stream_options': {'include_usage': true},
      'max_tokens': 123,
      'temperature': 0.2,
      'top_k': 5,
      'chat_template_kwargs': {'enable_thinking': true},
      ...userMessage('hi'),
    });
    expect(answer.status, 200);
    expect(answer.headers.contentType!.mimeType, 'text/event-stream');

    final request = engine.requests.single;
    expect(request.prompt, '<|im_start|>user\nhi<|im_end|>\n<|im_start|>assistant\n');
    expect(request.thinking, isTrue);
    expect(request.maxTokens, 123);
    expect(request.sampling.temperature, 0.2);
    expect(request.sampling.topK, 5);
    expect(request.sampling.topP, SamplingParams.qwen3Thinking.topP);
    expect(request.toolCallSchema, isNull);

    final events = sse(answer.body);
    for (final e in events) {
      expect(e['object'], 'chat.completion.chunk');
      expect(e['model'], 'qwen3-4b');
      expect(e['id'], events.first['id']);
    }
    final deltas = [
      for (final e in events)
        if ((e['choices'] as List).isNotEmpty) ((e['choices'] as List).single as Map)['delta'] as Map,
    ];
    expect(deltas.first['role'], 'assistant');
    expect(deltas.map((d) => d['reasoning_content'] ?? '').join(), 'pondering');
    expect(deltas.map((d) => d['content'] ?? '').join(), 'Hello');
    final finishes = [
      for (final e in events)
        for (final c in e['choices'] as List)
          if ((c as Map)['finish_reason'] != null) c['finish_reason'],
    ];
    expect(finishes, ['stop']);
    final usage = events.last['usage'] as Map;
    expect(events.last['choices'], isEmpty);
    expect(usage['completion_tokens'], 4);
    expect(usage['prompt_tokens'], greaterThan(0));
    expect(busyCalls, [true, false]);
  });

  test('without include_usage no usage chunk is sent; an engine usage report is passed on', () async {
    engine.script = (_) => const [Piece('a'), Usage(promptTokens: 42, completionTokens: 7, cachedTokens: 30), Finished(FinishReason.length)];
    final plain = sse((await chat({'stream': true, ...userMessage('x')})).body);
    expect(plain.where((e) => e.containsKey('usage')), isEmpty);
    final last = (plain.last['choices'] as List).single as Map;
    expect(last['finish_reason'], 'length');

    final withUsage = sse((await chat({
      'stream': true,
      'stream_options': {'include_usage': true},
      ...userMessage('x'),
    }))
        .body);
    final usage = withUsage.last['usage'] as Map;
    expect(usage['prompt_tokens'], 42);
    expect(usage['completion_tokens'], 7);
    expect((usage['prompt_tokens_details'] as Map)['cached_tokens'], 30);
  });

  test('a tool call is answered as tool_calls, streamed and not', () async {
    engine.script = (_) => const [
          Piece('Let me look.\n<tool_'),
          Piece('call>\n{"name": "read_file", "arguments": {"path": "a.txt"}}\n</tool_call>'),
          Finished(FinishReason.eog),
        ];
    final tools = [
      {
        'type': 'function',
        'function': {
          'name': 'read_file',
          'description': 'Reads a file',
          'parameters': {
            'type': 'object',
            'properties': {
              'path': {'type': 'string'},
            },
          },
        },
      },
    ];
    final streamed = await chat({'stream': true, 'tools': tools, ...userMessage('read it')});
    expect(engine.requests.last.toolCallSchema, contains('"const":"read_file"'));
    expect(engine.requests.last.tools.single.name, 'read_file');
    expect(engine.requests.last.prompt, contains('<tools>'));
    final events = sse(streamed.body);
    final deltas = [for (final e in events) ((e['choices'] as List).single as Map)];
    expect(deltas.map((c) => (c['delta'] as Map)['content'] ?? '').join().trim(), 'Let me look.');
    final calls = [
      for (final c in deltas)
        if ((c['delta'] as Map)['tool_calls'] != null) ...((c['delta'] as Map)['tool_calls'] as List),
    ];
    final call = calls.single as Map;
    expect(call['index'], 0);
    expect(call['type'], 'function');
    expect((call['id'] as String), startsWith('call_'));
    expect((call['function'] as Map)['name'], 'read_file');
    expect(jsonDecode((call['function'] as Map)['arguments'] as String), {'path': 'a.txt'});
    expect(deltas.last['finish_reason'], 'tool_calls');

    final whole = await chat({'tools': tools, ...userMessage('read it')});
    expect(whole.status, 200);
    expect(whole.headers.contentType!.mimeType, 'application/json');
    final body = whole.json as Map;
    expect(body['object'], 'chat.completion');
    final choice = (body['choices'] as List).single as Map;
    expect(choice['finish_reason'], 'tool_calls');
    final message = choice['message'] as Map;
    expect(message['content'], 'Let me look.\n');
    final wholeCall = (message['tool_calls'] as List).single as Map;
    expect((wholeCall['function'] as Map)['name'], 'read_file');
    expect((body['usage'] as Map)['completion_tokens'], 2);
  });

  test('a reply stops when its client goes away, and the next request is answered', () async {
    final socket = await Socket.connect(InternetAddress.loopbackIPv4, api.port!);
    final body = utf8.encode(jsonEncode({'stream': true, ...userMessage('long one')}));
    socket.add(utf8.encode('POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n'
        'Authorization: Bearer ${api.token}\r\nContent-Type: application/json\r\nContent-Length: ${body.length}\r\n\r\n'));
    socket.add(body);
    final received = StringBuffer();
    final sub = socket.listen((data) => received.write(utf8.decode(data, allowMalformed: true)));
    await until(() => engine.runs.isNotEmpty);
    engine.runs.single.add(const Piece('first words'));
    await until(() => received.toString().contains('first words'));
    expect(lease.isHeld, isTrue);

    await sub.cancel();
    socket.destroy();
    // the keep-alive writes find out the client is gone
    await until(() => engine.cancels > 0);
    await until(() => !lease.isHeld);
    await until(() => busyCalls.length == 2);
    expect(busyCalls, [true, false]);

    engine.script = (_) => const [Piece('ok'), Finished(FinishReason.eog)];
    final next = await chat(userMessage('again'));
    expect(next.status, 200);
    expect((((next.json as Map)['choices'] as List).single as Map)['message'], containsPair('content', 'ok'));
  });

  test('a waiting request whose client leaves is dropped from the queue', () async {
    final first = chat({'stream': true, ...userMessage('one')});
    await until(() => engine.runs.length == 1);

    final socket = await Socket.connect(InternetAddress.loopbackIPv4, api.port!);
    final body = utf8.encode(jsonEncode(userMessage('two')));
    socket.add(utf8.encode('POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\n'
        'Authorization: Bearer ${api.token}\r\nContent-Type: application/json\r\nContent-Length: ${body.length}\r\n\r\n'));
    socket.add(body);
    await Future<void>.delayed(const Duration(milliseconds: 100));
    socket.destroy();
    await Future<void>.delayed(const Duration(milliseconds: 200));

    engine.runs.single
      ..add(const Piece('done'))
      ..add(const Finished(FinishReason.eog));
    unawaited(engine.runs.single.close());
    expect((await first).status, 200);
    await until(() => busyCalls.length == 2);
    expect(engine.requests, hasLength(1), reason: 'the request that left was never run');
  });

  test('requests to the API wait for each other in order', () async {
    final a = chat(userMessage('a'));
    final b = chat(userMessage('b'));
    await until(() => engine.runs.length == 1);
    await Future<void>.delayed(const Duration(milliseconds: 100));
    expect(engine.runs, hasLength(1), reason: 'b waits while a runs');
    engine.runs[0]
      ..add(const Piece('A'))
      ..add(const Finished(FinishReason.eog));
    unawaited(engine.runs[0].close());
    await until(() => engine.runs.length == 2);
    engine.runs[1]
      ..add(const Piece('B'))
      ..add(const Finished(FinishReason.eog));
    unawaited(engine.runs[1].close());
    final answers = await Future.wait([a, b]);
    expect([for (final r in answers) r.status], [200, 200]);
    expect(engine.log.where((l) => l.startsWith('generate')), ['generate a', 'generate b']);
    expect(busyCalls, [true, false]);
  });

  test('while one of the app\'s chats holds the model, a request is refused with 429', () async {
    final appChat = Object();
    expect(lease.acquire(appChat), isTrue);
    final refused = await chat(userMessage('hi'));
    expect(refused.status, 429);
    expect(((refused.json as Map)['error'] as Map)['code'], 'device_busy');
    expect(refused.headers.value('retry-after'), '10');
    expect(engine.requests, isEmpty);
    lease.release(appChat);

    engine.script = (_) => const [Piece('ok'), Finished(FinishReason.eog)];
    expect((await chat(userMessage('hi'))).status, 200);
    expect(lease.isHeld, isFalse, reason: 'the lease is given back after each request');
  });

  test('no model: 503, or the app is asked to load one', () async {
    engine.loaded = false;
    final refused = await chat(userMessage('hi'));
    expect(refused.status, 503);
    expect(((refused.json as Map)['error'] as Map)['code'], 'model_not_loaded');

    final unknown = await chat({'model': 'nope', ...userMessage('hi')});
    expect(unknown.status, 404);
    expect(((unknown.json as Map)['error'] as Map)['code'], 'model_not_found');

    await api.stop();
    final asked = <String>[];
    api = DeviceModelApi(
      engine: engine,
      lease: lease,
      models: () => installed,
      keepAliveEvery: const Duration(milliseconds: 40),
      prepareModel: (id) async {
        asked.add(id);
        if (id == 'gemma-3n') return 'not enough memory for gemma-3n';
        engine.loaded = true;
        return null;
      },
    );
    await api.start();
    engine.script = (_) => const [Piece('ok'), Finished(FinishReason.eog)];
    expect((await chat(userMessage('hi'))).status, 200);
    final failed = await chat({'model': 'gemma-3n', 'stream': true, ...userMessage('hi')});
    expect(failed.status, 503);
    expect(((failed.json as Map)['error'] as Map)['message'], 'not enough memory for gemma-3n');
    expect(asked, ['device', 'gemma-3n']);
  });

  test('bad requests get 400 and an engine failure 500', () async {
    final bad = await send('POST', '/chat/completions', body: {'messages': 'no'});
    expect(bad.status, 400);
    final notJson = await client.postUrl(Uri.parse('${api.baseUrl}/chat/completions'));
    notJson.headers.set('authorization', 'Bearer ${api.token}');
    notJson.write('{oops');
    expect((await notJson.close()).statusCode, 400);

    engine.script = (_) => const [Piece('a'), Finished(FinishReason.error)];
    final streamed = await chat({'stream': true, ...userMessage('x')});
    // the first piece already went out, so the failure comes as an SSE error event
    final events = sse(streamed.body);
    expect((events.last['error'] as Map)['message'], contains('the device model failed'));

    engine.script = (_) => const [Finished(FinishReason.error)];
    final whole = await chat(userMessage('x'));
    expect(whole.status, 500);
  });

  group('KV caches by conversation', () {
    late Directory dir;
    late DeviceKvSnapshots kv;
    var config = const KvSnapshotConfig(enabled: true, minTokens: 1);

    setUp(() async {
      dir = await Directory.systemTemp.createTemp('kvapi');
      config = const KvSnapshotConfig(enabled: true, minTokens: 1);
      kv = DeviceKvSnapshots(directory: dir, engine: engine, config: () => config, fingerprint: () => 'fp1');
      await api.stop();
      api = DeviceModelApi(
        engine: engine,
        lease: lease,
        models: () => installed,
        snapshots: kv,
        keepAliveEvery: const Duration(milliseconds: 40),
      );
      await api.start();
      engine.script = (_) => const [Piece('ok'), Finished(FinishReason.eog)];
    });

    tearDown(() => dir.delete(recursive: true));

    test('switching conversations saves the one the engine held and loads the next', () async {
      await chat({'prompt_cache_key': 'A', ...userMessage('a1')});
      await chat({'prompt_cache_key': 'A', ...userMessage('a2')});
      expect(engine.log, ['generate a1', 'generate a2'], reason: 'the same conversation keeps the engine as it is');

      await chat({'prompt_cache_key': 'B', ...userMessage('b1')});
      await chat({'user': 'A', ...userMessage('a3')});
      await chat(userMessage('anonymous'), headers: {'X-Session-Id': 'B'});
      expect(engine.log, [
        'generate a1',
        'generate a2',
        'save a2',
        'generate b1',
        'save b1',
        'load a2',
        'generate a3',
        'save a3',
        'load b1',
        'generate anonymous',
      ]);
      expect(await kv.totalBytes(), greaterThan(0));

      // a request with no key saves the conversation it pushes out
      engine.log.clear();
      await chat(userMessage('nobody'));
      expect(engine.log, ['save anonymous', 'generate nobody']);
    });

    test('saveKv keeps the conversation in the engine; forgetEngineState stops counting on it', () async {
      await chat({'prompt_cache_key': 'A', ...userMessage('a1')});
      await api.saveKv();
      expect(engine.log.last, 'save a1');
      api.forgetEngineState();
      engine.log.clear();
      await chat({'prompt_cache_key': 'A', ...userMessage('a2')});
      expect(engine.log, ['load a1', 'generate a2']);
    });

    test('nothing is kept when the feature is off or there is no fingerprint', () async {
      config = const KvSnapshotConfig(enabled: false);
      await chat({'prompt_cache_key': 'A', ...userMessage('a1')});
      await chat({'prompt_cache_key': 'B', ...userMessage('b1')});
      expect(engine.log.where((l) => l.startsWith('save') || l.startsWith('load')), isEmpty);
      expect(await kv.totalBytes(), 0);
    });
  });

  group('DeviceKvSnapshots', () {
    late Directory dir;
    setUp(() async => dir = await Directory.systemTemp.createTemp('kvfiles'));
    tearDown(() => dir.delete(recursive: true));

    test('keeps the total under the limit, dropping the one used longest ago', () async {
      final e = FakeEngine();
      var fp = 'fp1';
      final kv = DeviceKvSnapshots(
        directory: dir,
        engine: e,
        config: () => const KvSnapshotConfig(enabled: true, maxBytes: 250, minTokens: 1),
        fingerprint: () => fp,
      );
      e.state = 'a' * 100;
      expect(await kv.save('A'), isTrue);
      await File('${dir.path}/${DeviceKvSnapshots.fileName('A', 'fp1')}').setLastModified(DateTime(2020));
      e.state = 'b' * 100;
      expect(await kv.save('B'), isTrue);
      e.state = 'c' * 100;
      expect(await kv.save('C'), isTrue);
      expect(await kv.restore('A'), isFalse, reason: 'A was used longest ago and went');
      expect(await kv.restore('B'), isTrue);
      expect(e.state, 'b' * 100);
      expect(await kv.totalBytes(), 200);

      // another setup: the old file of the key is replaced, and is not read
      fp = 'fp2';
      expect(await kv.restore('B'), isFalse);
      e.state = 'B2';
      expect(await kv.save('B'), isTrue);
      final names = dir.listSync().map((f) => f.uri.pathSegments.last).toList()..sort();
      expect(names.where((n) => n.startsWith(DeviceKvSnapshots.fileName('B', 'x').split('.').first)), hasLength(1));
      expect(names.where((n) => n.endsWith('.tmp')), isEmpty);

      await kv.clear();
      expect(await kv.totalBytes(), 0);
    });
  });
}
