import 'dart:async';
import 'dart:collection';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import '../ai/model_hints.dart';
import '../core/engine.dart';
import '../core/generation.dart';
import 'device_chat_format.dart';
import 'device_kv_snapshots.dart';
import 'session_engine.dart';

/// A model on this device that the local API can answer with.
class DeviceModelInfo {
  const DeviceModelInfo(this.id, {this.loaded = false});

  /// The name clients ask for (the file name without its extension).
  final String id;

  /// Whether it is the model in memory now.
  final bool loaded;
}

/// The on-device model (llama.cpp or LiteRT-LM, through the app's engine) as an OpenAI-compatible
/// API on `127.0.0.1`, so the command line can use it like any other provider.
///
/// - `GET /v1/models` lists [DeviceModelApi.alias] (whatever model is in memory) and the models on
///   the device; `POST /v1/chat/completions` answers streamed (SSE) or not. Paths without `/v1`
///   work too.
/// - Every request needs `Authorization: Bearer <token>`; the token is made at [start] (or given
///   to it) and never written anywhere by this class.
/// - The device model answers one request at a time ([ExclusiveLease], shared with the app's own
///   chats). Requests to this API wait for each other in order: one client often sends two at once
///   (a reply and a title, a session and its helper), and they are short steps of an agent's turn.
///   When one of the app's own chats holds the model, a request is refused at once with HTTP 429,
///   as the app tells a second chat that the device model is in use.
/// - A request that is accepted is answered with headers at its first event or after
///   [keepAliveEvery], and then kept alive while it waits or the model reads a long prompt: SSE
///   comment lines, or spaces before the JSON body (an error after that point comes as an SSE
///   `error` event, or as the JSON body). Each of them also finds out
///   when the client went away; the reply is then stopped (or the request leaves the queue).
/// - With [snapshots], the KV cache of each conversation is kept when another one takes the model,
///   and given back when it continues (see [DeviceChatRequest.conversationKey]).
class DeviceModelApi {
  DeviceModelApi({
    required this.engine,
    required this.lease,
    required this.models,
    this.prepareModel,
    this.snapshots,
    this.sampling,
    this.maxTokens,
    this.onBusyChanged,
    this.keepAliveEvery = const Duration(seconds: 5),
    this.stopGrace = const Duration(seconds: 10),
    Random? random,
  }) : _random = random ?? Random.secure();

  /// The device engine (the router's local one). Only used while this API holds [lease].
  final InferenceEngine engine;
  final ExclusiveLease lease;

  /// The models on the device, for `/v1/models` and to check the name a request asks for.
  final List<DeviceModelInfo> Function() models;

  /// Puts the model a request names in memory ([alias] when it names none, or the alias); returns
  /// a message when it cannot. Without it, a request only gets the model that is already loaded.
  final Future<String?> Function(String modelId)? prepareModel;

  /// Keeps each conversation's KV cache between conversations; null keeps none.
  final DeviceKvSnapshots? snapshots;

  /// The sampling for a request that sets none itself, by whether it thinks (the app's settings);
  /// null uses the Qwen3 recommendations.
  final SamplingParams Function(bool thinking)? sampling;

  /// The reply length for a request that sets no `max_tokens`; null: 4096.
  final int Function()? maxTokens;

  /// Told true while any request is accepted (waiting or answered), false once none is: the app can
  /// keep itself running in the background meanwhile.
  final void Function(bool busy)? onBusyChanged;

  final Duration keepAliveEvery;

  /// How long a reply that was stopped may take to end before it is let go.
  final Duration stopGrace;
  final Random _random;

  /// The model name that means "whatever is in memory": a client can keep one name while the user
  /// changes the model in the app.
  static const alias = 'device';

  /// A body larger than this is refused (413).
  static const maxBodyBytes = 32 * 1024 * 1024;

  /// The provider id the command line knows this API by; its token is the secret of this id.
  static const providerId = 'device';

  /// The provider table of the command line's `settings.toml` for this API at [baseUrl] (the token
  /// is not part of it: it goes to the command line's secrets under [providerId]). The one model is
  /// [alias], so the table stays right when the user loads another model in the app;
  /// [contextTokens] is the context the model is loaded with, which the command line needs to
  /// know when to shorten a long conversation.
  ///
  /// Tools go as `tools` (so the engine's grammar keeps each call valid), the conversation key as
  /// `prompt_cache_key` (so each session keeps its KV cache), thinking as `chat_template_kwargs`.
  static Map<String, Object?> cliProviderTable(Uri baseUrl, {int contextTokens = 0}) => {
        'id': providerId,
        'name': 'On-device model',
        'base_url': '$baseUrl',
        'tool_mode': 'native',
        'supports_tools': true,
        'prompt_cache': true,
        'prompt_cache_field': 'prompt_cache_key',
        'stream_usage': true,
        'models': [
          {
            'id': alias,
            'name': 'On-device model',
            if (contextTokens > 0) 'context_tokens': contextTokens,
            'thinking': {'format': 'chat_template', 'switch': 'auto'},
          },
        ],
      };

  HttpServer? _server;
  String? _token;

  /// The conversation whose prompt the engine holds now, as far as this API knows.
  String? _engineKey;

  final _queue = Queue<_Job>();
  _Job? _running;
  int _accepted = 0;

  /// Whether this API holds [lease] now.
  bool _holding = false;

  /// The engine is used by one piece of work at a time: a request, or [saveKv].
  Future<void> _engineTail = Future.value();

  Future<T> _withEngine<T>(Future<T> Function() work) {
    final run = _engineTail.then((_) => work());
    _engineTail = run.then<void>((_) {}, onError: (Object _) {});
    return run;
  }

  bool _takeLease() {
    if (!lease.acquire(this)) return false;
    _holding = true;
    return true;
  }

  void _releaseLease() {
    _holding = false;
    lease.release(this);
  }

  bool get isRunning => _server != null;

  /// The port it listens on, while it runs.
  int? get port => _server?.port;

  /// The secret a client must send (`Authorization: Bearer ...`), while it runs.
  String? get token => _token;

  /// What a client uses as its base URL (`.../v1`), while it runs.
  Uri? get baseUrl => _server == null ? null : Uri.parse('http://127.0.0.1:${_server!.port}/v1');

  /// Whether a request is waiting or being answered.
  bool get busy => _accepted > 0;

  /// Starts listening on `127.0.0.1`: on [port] when it is given and free (so a client's saved
  /// base URL stays right), else on a free one. [token] is used when given (at least 16
  /// characters), else a new one is made. Does nothing when it already runs.
  Future<void> start({int? port, String? token}) async {
    if (_server != null) return;
    HttpServer? server;
    if (port != null && port > 0) {
      try {
        server = await HttpServer.bind(InternetAddress.loopbackIPv4, port);
      } on SocketException {
        server = null;
      }
    }
    server ??= await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.autoCompress = false;
    _token = token != null && token.length >= 16 ? token : _newToken();
    _server = server;
    server.listen((request) => unawaited(_handle(request)));
  }

  /// Stops listening; a reply in progress is stopped and its client told so. The saved KV cache
  /// of the conversation in the engine is kept first.
  Future<void> stop() async {
    final server = _server;
    if (server == null) return;
    _server = null;
    _token = null;
    for (final job in [..._queue, ?_running]) {
      job.reply.fail(503, 'the local API was stopped', type: 'server_error');
      job.gone();
    }
    for (final job in _queue) {
      job.complete();
    }
    _queue.clear();
    await server.close(force: true);
    await saveKv();
  }

  /// Saves the KV cache of the conversation the engine holds (e.g. when the app goes to the
  /// background, where Android may end it). Does nothing while the model is in use.
  Future<void> saveKv() => _withEngine(() async {
        final key = _engineKey;
        final kv = snapshots;
        if (key == null || kv == null || !_takeLease()) return;
        try {
          await kv.save(key);
        } finally {
          _releaseLease();
        }
      });

  /// Forgets which conversation the engine holds, so the next request does not count on it (call it
  /// when something else has used the model).
  void forgetEngineState() => _engineKey = null;

  String _newToken() => newToken(_random);

  /// A new token for [start] (32 random bytes), for a client that has to be given it before the API
  /// runs (the command line is started with it).
  static String newToken([Random? random]) {
    final r = random ?? Random.secure();
    final bytes = List<int>.generate(32, (_) => r.nextInt(256));
    return base64Url.encode(bytes).replaceAll('=', '');
  }

  bool _authorized(HttpRequest request) {
    final token = _token;
    final header = request.headers.value(HttpHeaders.authorizationHeader);
    if (token == null || header == null) return false;
    const prefix = 'Bearer ';
    if (!header.startsWith(prefix)) return false;
    final given = utf8.encode(header.substring(prefix.length).trim());
    final expected = utf8.encode(token);
    // compared in full whatever differs first, so the time taken says nothing about the token
    var diff = given.length ^ expected.length;
    for (var i = 0; i < expected.length; i++) {
      diff |= expected[i] ^ (i < given.length ? given[i] : 0);
    }
    return diff == 0;
  }

  Future<void> _handle(HttpRequest request) async {
    final response = request.response;
    try {
      if (!_authorized(request)) {
        await request.drain<void>();
        return await _error(response, 401, 'a valid token is needed (Authorization: Bearer ...)',
            type: 'invalid_request_error', code: 'invalid_api_key');
      }
      var path = request.uri.path;
      while (path.length > 1 && path.endsWith('/')) {
        path = path.substring(0, path.length - 1);
      }
      if (path.startsWith('/v1/') || path == '/v1') path = path.substring(3);
      switch ((request.method, path)) {
        case ('GET', '/models'):
          await request.drain<void>();
          return await _json(response, 200, _modelList());
        case ('POST', '/chat/completions'):
          return await _chat(request);
        default:
          await request.drain<void>();
          return await _error(response, 404, 'no such endpoint: ${request.method} ${request.uri.path}',
              type: 'invalid_request_error', code: 'not_found');
      }
    } catch (e) {
      try {
        await _error(response, 500, 'the local API failed: $e', type: 'server_error');
      } catch (_) {
        // the response was already under way, or the client is gone
      }
    }
  }

  Map<String, Object?> _modelList() {
    final list = models();
    return {
      'object': 'list',
      'data': [
        for (final id in [alias, for (final m in list) m.id])
          {'id': id, 'object': 'model', 'created': 0, 'owned_by': 'device'},
      ],
    };
  }

  Future<void> _chat(HttpRequest request) async {
    final response = request.response;
    final Object? body;
    try {
      body = await _readJson(request);
    } on _TooLarge {
      return _error(response, 413, 'the request is larger than ${maxBodyBytes ~/ (1024 * 1024)} MB',
          type: 'invalid_request_error');
    } on FormatException {
      return _error(response, 400, 'the body is not JSON', type: 'invalid_request_error');
    }
    final DeviceChatRequest chat;
    try {
      chat = DeviceChatRequest.parse(body, sessionHeader: request.headers.value('x-session-id'));
    } on DeviceRequestError catch (e) {
      return _error(response, 400, e.message, type: 'invalid_request_error');
    }

    final list = models();
    if (chat.model.isNotEmpty && chat.model != alias && !list.any((m) => m.id == chat.model)) {
      return _error(response, 404, 'the model ${chat.model} is not on this device',
          type: 'invalid_request_error', code: 'model_not_found');
    }
    if (lease.isHeld && !_holding) {
      // one of the app's own chats is using the model, and its cache with it
      _engineKey = null;
      response.headers.set('retry-after', '10');
      return _error(response, 429, _busyMessage, type: 'rate_limit_error', code: 'device_busy');
    }

    final job = _Job(chat, _Reply(response, stream: chat.stream));
    _accepted++;
    if (_accepted == 1) onBusyChanged?.call(true);
    // headers go out with the first keep-alive or the first event, so a request that fails at once
    // (no model, the app took the model in the meantime) still gets its own status
    final keepAlive = Timer.periodic(keepAliveEvery, (_) => job.reply.keepAlive());
    job.reply.onGone = job.gone;
    // a client that leaves while waiting leaves the queue
    job.onGone = () {
      if (_queue.remove(job)) job.complete();
    };
    try {
      _queue.add(job);
      _pump();
      await job.finished.future;
    } finally {
      keepAlive.cancel();
      _accepted--;
      if (_accepted == 0) onBusyChanged?.call(false);
      await job.reply.close();
    }
  }

  void _pump() {
    if (_running != null) return;
    while (_queue.isNotEmpty) {
      final job = _queue.removeFirst();
      if (job.isGone) {
        job.complete();
        continue;
      }
      _running = job;
      unawaited(_withEngine(() => _run(job)).whenComplete(() {
        _running = null;
        job.complete();
        _pump();
      }));
      return;
    }
  }

  Future<void> _run(_Job job) async {
    final chat = job.chat;
    final reply = job.reply;
    if (job.isGone) return;
    if (!_takeLease()) {
      _engineKey = null;
      reply.fail(429, _busyMessage, type: 'rate_limit_error', code: 'device_busy');
      return;
    }
    try {
      final loaded = models().where((m) => m.loaded).firstOrNull;
      final wanted = chat.model.isEmpty ? alias : chat.model;
      if (!engine.isLoaded || (wanted != alias && wanted != loaded?.id)) {
        final prepare = prepareModel;
        final problem = prepare != null
            ? await prepare(wanted)
            : engine.isLoaded
                ? 'the model $wanted is not loaded (the app has ${loaded?.id ?? 'another model'} loaded)'
                : 'no model is loaded on the device';
        if (job.isGone) return;
        if (problem != null || !engine.isLoaded) {
          _engineKey = null;
          reply.fail(503, problem ?? 'no model is loaded on the device', type: 'server_error', code: 'model_not_loaded');
          return;
        }
      }
      final modelName = models().where((m) => m.loaded).firstOrNull?.id ?? wanted;

      await _switchConversation(chat.conversationKey);
      if (job.isGone) return;

      final base = sampling?.call(chat.thinking) ??
          (chat.thinking ? SamplingParams.qwen3Thinking : SamplingParams.qwen3NonThinking);
      final request = GenerateRequest(
        prompt: chat.prompt,
        toolCallSchema: chat.toolCallSchema,
        tools: chat.tools,
        thinking: chat.thinking,
        maxTokens: chat.maxTokens ?? maxTokens?.call() ?? 4096,
        sampling: SamplingParams(
          temperature: chat.temperature ?? base.temperature,
          topP: chat.topP ?? base.topP,
          topK: chat.topK ?? base.topK,
          minP: chat.minP ?? base.minP,
          dryMultiplier: base.dryMultiplier,
        ),
        continuation: chat.continuation,
        conversationKey: chat.conversationKey,
      );
      await _generate(job, request, modelName);
    } finally {
      _releaseLease();
    }
  }

  static const _busyMessage = 'another chat in the app is using the device model; try again when it has finished';

  /// Makes the engine hold [key]'s conversation: the one it held is saved, and [key]'s is loaded.
  Future<void> _switchConversation(String? key) async {
    final kv = snapshots;
    if (key != null && key == _engineKey) return;
    final previous = _engineKey;
    _engineKey = key;
    if (kv == null) return;
    if (previous != null) await kv.save(previous);
    if (key != null) await kv.restore(key);
  }

  Future<void> _generate(_Job job, GenerateRequest request, String modelName) async {
    final chat = job.chat;
    final reply = job.reply;
    final id = 'chatcmpl-${_newToken().substring(0, 24)}';
    final created = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    final decoder = DeviceReplyDecoder(nativeTools: chat.tools.isNotEmpty, random: _random);
    final content = StringBuffer();
    final reasoning = StringBuffer();
    var pieces = 0;
    Usage? usage;
    FinishReason? finish;
    Object? failure;

    Map<String, Object?> chunk(Map<String, Object?> delta, {String? finishReason}) => {
          'id': id,
          'object': 'chat.completion.chunk',
          'created': created,
          'model': modelName,
          'choices': [
            {'index': 0, 'delta': delta, 'finish_reason': finishReason},
          ],
        };

    void emit(List<DeviceDelta> deltas) {
      for (final d in deltas) {
        switch (d) {
          case DeviceContent(:final text):
            content.write(text);
            if (chat.stream) reply.event(chunk({'content': text}));
          case DeviceReasoning(:final text):
            reasoning.write(text);
            if (chat.stream) reply.event(chunk({'reasoning_content': text}));
          case DeviceCall(:final index, :final call):
            if (chat.stream) {
              reply.event(chunk({
                'tool_calls': [call.toJson(index)],
              }));
            }
        }
      }
    }

    if (chat.stream) reply.event(chunk({'role': 'assistant', 'content': ''}));

    final ended = Completer<void>();
    late final StreamSubscription<GenerationEvent> subscription;
    subscription = engine.generate(request).listen(
      (event) {
        if (job.isGone) return;
        switch (event) {
          case Piece(:final text):
            pieces++;
            emit(decoder.feed(text));
          case Usage():
            usage = event;
          case Finished(:final reason):
            finish = reason;
        }
      },
      onError: (Object e) {
        failure = e;
        if (!ended.isCompleted) ended.complete();
      },
      onDone: () {
        if (!ended.isCompleted) ended.complete();
      },
      cancelOnError: true,
    );
    job.onGone = () {
      // the device engine ends its stream itself once it is told to stop; one that does not is
      // let go after a while, so the next request is not held up for ever
      engine.cancel();
      Timer(stopGrace, () {
        if (ended.isCompleted) return;
        unawaited(subscription.cancel());
        ended.complete();
      });
    };
    if (job.isGone) job.onGone!();
    await ended.future;
    if (job.isGone) return;

    if (failure != null || finish == FinishReason.error) {
      final message = failure is EngineException ? (failure as EngineException).message : '${failure ?? 'inference error'}';
      reply.fail(500, 'the device model failed: $message', type: 'server_error');
      return;
    }
    emit(decoder.finish());

    final calls = decoder.calls;
    final finishReason = switch (finish) {
      FinishReason.length => 'length',
      _ when calls.isNotEmpty => 'tool_calls',
      _ => 'stop',
    };
    final usageJson = {
      'prompt_tokens': usage?.promptTokens ?? ModelHints.estimateTokens(request.prompt),
      'completion_tokens': usage?.completionTokens ?? pieces,
      'total_tokens': (usage?.promptTokens ?? ModelHints.estimateTokens(request.prompt)) + (usage?.completionTokens ?? pieces),
      if (usage?.cachedTokens != null) 'prompt_tokens_details': {'cached_tokens': usage!.cachedTokens},
    };

    if (chat.stream) {
      reply.event(chunk(const {}, finishReason: finishReason));
      if (chat.includeUsage) {
        reply.event({
          'id': id,
          'object': 'chat.completion.chunk',
          'created': created,
          'model': modelName,
          'choices': const [],
          'usage': usageJson,
        });
      }
      reply.done();
    } else {
      reply.body({
        'id': id,
        'object': 'chat.completion',
        'created': created,
        'model': modelName,
        'choices': [
          {
            'index': 0,
            'message': {
              'role': 'assistant',
              'content': content.isEmpty && calls.isNotEmpty ? null : content.toString(),
              if (reasoning.isNotEmpty) 'reasoning_content': reasoning.toString(),
              if (calls.isNotEmpty)
                'tool_calls': [
                  for (final c in calls)
                    {
                      'id': c.id,
                      'type': 'function',
                      'function': {'name': c.name, 'arguments': c.arguments},
                    },
                ],
            },
            'finish_reason': finishReason,
          },
        ],
        'usage': usageJson,
      });
    }
  }

  static Future<Object?> _readJson(HttpRequest request) async {
    final length = request.contentLength;
    if (length > maxBodyBytes) {
      await request.drain<void>();
      throw _TooLarge();
    }
    final bytes = BytesBuilder(copy: false);
    await for (final part in request) {
      bytes.add(part);
      if (bytes.length > maxBodyBytes) throw _TooLarge();
    }
    return jsonDecode(utf8.decode(bytes.takeBytes(), allowMalformed: true));
  }

  static Future<void> _json(HttpResponse response, int status, Object body) async {
    response.statusCode = status;
    response.headers.contentType = ContentType.json;
    response.write(jsonEncode(body));
    await response.close();
  }

  static Future<void> _error(HttpResponse response, int status, String message, {required String type, String? code}) =>
      _json(response, status, _errorBody(message, type: type, code: code));
}

Map<String, Object?> _errorBody(String message, {required String type, String? code}) => {
      'error': {'message': message, 'type': type, 'code': code},
    };

class _TooLarge implements Exception {}

/// One accepted chat request.
class _Job {
  _Job(this.chat, this.reply);

  final DeviceChatRequest chat;
  final _Reply reply;
  final finished = Completer<void>();

  bool _gone = false;
  bool get isGone => _gone;

  /// What to do when the client goes away; replaced once the reply is being written.
  void Function()? onGone;

  void gone() {
    if (_gone) return;
    _gone = true;
    onGone?.call();
  }

  void complete() {
    if (!finished.isCompleted) finished.complete();
  }
}

/// The response of an accepted request: headers sent once ([commit]), keep-alive writes, the
/// events or the body, and an error in whatever form still fits.
class _Reply {
  _Reply(this.response, {required this.stream}) {
    response.done.then((_) => _ended(), onError: (Object _) => _ended());
  }

  final HttpResponse response;
  final bool stream;

  bool _committed = false;
  bool _closing = false;
  bool _closed = false;

  /// Called once when the client went away before the reply was complete.
  void Function()? onGone;

  void _ended() {
    _closed = true;
    if (!_closing) onGone?.call();
  }

  void commit() {
    if (_committed || _closed) return;
    _committed = true;
    response.statusCode = 200;
    response.bufferOutput = false;
    if (stream) {
      response.headers.contentType = ContentType('text', 'event-stream', charset: 'utf-8');
      response.headers.set(HttpHeaders.cacheControlHeader, 'no-cache');
      _write(': accepted\n\n');
    } else {
      response.headers.contentType = ContentType.json;
    }
  }

  /// Something small that keeps the connection busy and finds out whether the client is still there.
  void keepAlive() {
    if (_closing || _closed) return;
    commit();
    _write(stream ? ': keep-alive\n\n' : ' ');
  }

  void event(Map<String, Object?> data) {
    commit();
    _write('data: ${jsonEncode(data)}\n\n');
  }

  void done() {
    _write('data: [DONE]\n\n');
  }

  void body(Map<String, Object?> data) {
    if (!_committed) {
      _committed = true;
      response.statusCode = 200;
      response.headers.contentType = ContentType.json;
    }
    _write(jsonEncode(data));
  }

  /// The request failed: as a status when nothing was sent yet, otherwise in the body (an SSE
  /// `error` event, or the JSON body after the keep-alive spaces).
  void fail(int status, String message, {required String type, String? code}) {
    if (_closing || _closed) return;
    final error = _errorBody(message, type: type, code: code);
    if (!_committed) {
      _committed = true;
      response.statusCode = status;
      response.headers.contentType = ContentType.json;
      _write(jsonEncode(error));
    } else if (stream) {
      _write('data: ${jsonEncode(error)}\n\n');
      done();
    } else {
      _write(jsonEncode(error));
    }
  }

  void _write(String text) {
    if (_closed) return;
    try {
      response.write(text);
    } catch (_) {
      _ended();
    }
  }

  Future<void> close() async {
    if (_closing) return;
    _closing = true;
    if (!_committed) {
      // nothing was answered (the client left while waiting): the connection just ends
      _committed = true;
      response.statusCode = 499;
    }
    try {
      await response.close();
    } catch (_) {
      // the client is gone
    }
  }
}
