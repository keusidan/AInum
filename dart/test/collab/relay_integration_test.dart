// End to end against the REAL relay binary (rust: `cargo build -p ainum-relay`, target/debug/ainum-relay).
//
// Dart owner (registers, runs the owner socket and the owner agent with a FAKE provider on a local HTTP
// server) and Dart guest (asks, is approved, chats, is revoked) talk through the relay on an ephemeral
// port. The fake provider key must never appear in anything the relay or the guest saw.
//
// Skipped (with the reason shown) when the relay binary is not there. Set AINUM_RELAY_BIN to use another
// path.
import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:arce_ai_base/collab.dart';
import 'package:test/test.dart';

const fakeKey = 'sk-FAKE-owner-key-0123456789abcdef-NOT-REAL';
const secretPrompt = 'SECRET-PROMPT-TEXT-4711';

String? findRelay() {
  if (Platform.environment['AINUM_RELAY_BIN'] == 'none')
    return null; // force the skip
  final candidates = [
    Platform.environment['AINUM_RELAY_BIN'],
    '../target/debug/ainum-relay',
    '../target/release/ainum-relay',
  ];
  for (final c in candidates) {
    if (c != null && c.isNotEmpty && File(c).existsSync())
      return File(c).absolute.path;
  }
  return null;
}

final String? relayBin = findRelay();
final String? skipReason = relayBin == null
    ? 'relay binary not found: run `cargo build -p ainum-relay` in the repository root '
          '(expected ../target/debug/ainum-relay relative to dart/, or set AINUM_RELAY_BIN)'
    : null;

/// A fake OpenAI-compatible provider. Records the key it was called with.
class FakeProvider {
  late HttpServer server;
  final keysSeen = <String>[];
  final bodies = <String>[];
  String mode = 'ok'; // ok | echo | slow

  Future<void> start() async {
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((req) async {
      final body = await utf8.decodeStream(req);
      bodies.add(body);
      keysSeen.add(
        (req.headers.value('authorization') ?? '').replaceFirst('Bearer ', ''),
      );
      final stream = jsonDecode(body)['stream'] == true;
      if (mode == 'echo') {
        req.response.statusCode = 400;
        req.response.headers.contentType = ContentType.json;
        req.response.write(
          '{"error":{"message":"Incorrect API key provided: $fakeKey (b64 ${base64.encode(utf8.encode(fakeKey))})"}}',
        );
        await req.response.close();
        return;
      }
      if (stream) {
        req.response.bufferOutput = false;
        req.response.headers.contentType = ContentType('text', 'event-stream');
        for (final part in ['he', 'llo', ' world']) {
          req.response.write(
            'data: {"choices":[{"delta":{"content":"$part"}}]}\n\n',
          );
          await req.response.flush();
          await Future<void>.delayed(const Duration(milliseconds: 20));
        }
        req.response.write(
          'data: {"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":5}}\n\ndata: [DONE]\n\n',
        );
        await req.response.close();
      } else {
        req.response.headers.contentType = ContentType.json;
        req.response.write(
          '{"choices":[{"message":{"role":"assistant","content":"hello world"}}],"usage":{"prompt_tokens":4,"completion_tokens":2}}',
        );
        await req.response.close();
      }
    });
  }

  Future<void> stop() => server.close(force: true);
}

class SingleKey implements KeyLookup {
  @override
  FutureOr<SecretString?> lookup(String upstreamId) =>
      upstreamId == 'prov' ? SecretString(fakeKey) : null;
}

/// An agent that records every frame it sends to the relay.
class RecordingAgent extends OwnerAgent {
  RecordingAgent({
    required super.config,
    required super.keys,
    required super.upstream,
    required this.frames,
  });

  final List<String> frames;

  @override
  Future<void> handleJob(JobFrame job, FrameSink out) =>
      super.handleJob(job, (f) {
        frames.add(f.encode());
        return out(f);
      });
}

/// Records everything the owner side sent to and read from the relay over HTTP.
class RecordingRelay extends RelayConnection {
  RecordingRelay(super.baseUrl, this.log);

  final List<String> log;

  @override
  Future<RelayResponse> send(
    SignedRequest r, {
    List<(String, String)> extraHeaders = const [],
  }) async {
    log.add(
      '${r.method} ${r.target} ${r.headers.map((h) => '${h.$1}: ${h.$2}').join('; ')} ${utf8.decode(r.body)}',
    );
    final resp = await super.send(r, extraHeaders: extraHeaders);
    log.add('-> ${resp.status} ${utf8.decode(resp.body)}');
    return resp;
  }
}

Future<void> until(
  bool Function() cond, {
  Duration timeout = const Duration(seconds: 10),
  String? what,
}) async {
  final end = DateTime.now().add(timeout);
  while (!cond()) {
    if (DateTime.now().isAfter(end))
      fail('timeout waiting for ${what ?? 'condition'}');
    await Future<void>.delayed(const Duration(milliseconds: 20));
  }
}

class Listener implements OwnerSocketListener {
  final pending = <AccessRequestView>[];

  @override
  void onRequestPending(AccessRequestView request) => pending.add(request);

  @override
  void onRequestUpdated(String requestId, RequestStatus status) {}
}

Future<(String body, int status, Map<String, String> headers)> readAll(
  RelayStream s,
) async {
  final bytes = <int>[];
  await for (final c in s.body) {
    bytes.addAll(c);
  }
  return (utf8.decode(bytes), s.status, s.headers);
}

Uint8List chatBody(
  String model, {
  bool stream = true,
  String prompt = secretPrompt,
  Map<String, Object?> extra = const {},
}) => Uint8List.fromList(
  utf8.encode(
    jsonEncode({
      'model': model,
      'stream': stream,
      'max_tokens': 100,
      'messages': [
        {'role': 'user', 'content': prompt},
      ],
      ...extra,
    }),
  ),
);

void main() {
  if (skipReason != null) {
    test('real relay integration', () {}, skip: skipReason);
    return;
  }
  late Process relayProc;
  late Directory tmp;
  late Uri relayUrl;
  late FakeProvider provider;
  late RelayConnection relayConn; // owner side, recording
  late RelayConnection guestConn;
  late KeyPair ownerKey;
  late String ownerId;
  late String pairingCode;
  late RecordingAgent agent;
  late OwnerSocket socket;
  late OwnerApi ownerApi;
  late OpenAiUpstream upstream;
  final relayStderr = <String>[];
  final ownerHttpLog = <String>[];
  final frameLog = <String>[];
  final listener = Listener();

  GrantScope scope({
    int tokens = 50000,
    bool signatures = false,
    List<String>? models,
  }) => GrantScope(
    models: models ?? ['m1'],
    budget: GrantBudget(tokens: tokens, periodSecs: 3600),
    requestsPerMinute: 30,
    maxConcurrency: 2,
    requireSignature: signatures,
  );

  setUpAll(() async {
    tmp = await Directory.systemTemp.createTemp('ainum-relay-it');
    final probe = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    final port = probe.port;
    await probe.close();
    relayProc = await Process.start(relayBin!, [
      '--listen',
      '127.0.0.1:$port',
      '--state-file',
      '${tmp.path}/relay-state.json',
      '--snapshot-interval-secs',
      '1',
      '--verbose',
    ]);
    relayProc.stderr.transform(utf8.decoder).listen(relayStderr.add);
    relayProc.stdout.transform(utf8.decoder).listen(relayStderr.add);
    relayUrl = Uri.parse('http://127.0.0.1:$port');
    final probeConn = RelayConnection(relayUrl);
    final end = DateTime.now().add(const Duration(seconds: 10));
    while (true) {
      try {
        final r = await probeConn.send(
          const SignedRequest(
            method: 'GET',
            target: '/healthz',
            headers: [],
            body: [],
          ),
        );
        if (r.ok) break;
      } on Object {
        // not up yet
      }
      if (DateTime.now().isAfter(end))
        fail('the relay did not start: ${relayStderr.join()}');
      await Future<void>.delayed(const Duration(milliseconds: 50));
    }
    probeConn.close();

    provider = FakeProvider();
    await provider.start();

    relayConn = RecordingRelay(relayUrl, ownerHttpLog);
    guestConn = RelayConnection(relayUrl);
    ownerKey = KeyPair.generate();
    final reg = await OwnerApi.register(relayConn, ownerKey, 'Alice');
    ownerId = reg.ownerId;
    pairingCode = reg.pairingCode;
    expect(reg.protocol, protocolVersion);
    ownerApi = OwnerApi(relayConn, OwnerClient(ownerKey, ownerId));

    upstream = OpenAiUpstream(
      endpoints: {
        'prov': UpstreamEndpoint(
          'http://127.0.0.1:${provider.server.port}/v1',
          allowLocalOrInsecure: true,
        ),
      },
    );
    agent = RecordingAgent(
      config: OwnerAgentConfig(
        ownerId: ownerId,
        ownerName: 'Alice',
        models: {'m1': 'prov', 'm2': 'prov'},
      ),
      keys: SingleKey(),
      upstream: upstream,
      frames: frameLog,
    );
    socket = OwnerSocket(
      relayUrl: relayUrl,
      client: OwnerClient(ownerKey, ownerId),
      agent: agent,
      listener: listener,
      initialBackoff: const Duration(milliseconds: 100),
      maxBackoff: const Duration(seconds: 1),
    )..start();
    await until(
      () => socket.status.state == OwnerSocketState.connected,
      what: 'the owner socket',
    );
  });

  tearDownAll(() async {
    await socket.stop();
    relayProc.kill();
    await relayProc.exitCode.timeout(
      const Duration(seconds: 5),
      onTimeout: () => -1,
    );
    await provider.stop();
    upstream.close();
    guestConn.close();
    relayConn.close();
    await tmp.delete(recursive: true);
  });

  /// A guest asks, the owner approves with [grantScope], the guest collects its token.
  Future<
    ({
      GuestClient client,
      GuestApi api,
      String token,
      GrantView grant,
      GuestRequestStatus polled,
    })
  >
  onboard(String name, GrantScope grantScope, {int ttl = 3600}) async {
    final client = GuestClient(name);
    final api = GuestApi(guestConn, client);
    final seenBefore = listener.pending.length;
    final created = await api.requestAccess(
      ownerId,
      pairingCode,
      note: 'please',
      intendedUse: 'chat',
      requested: grantScope,
    );
    expect(created.status, RequestStatus.pending);
    await until(
      () => listener.pending.length > seenBefore,
      what: 'request_pending at the owner',
    );
    final view = listener.pending.last;
    expect(view.requestId, created.requestId);
    expect(
      view.guestFingerprint,
      client.key.fingerprintText,
      reason: 'the owner can verify the guest key out of band',
    );
    expect(view.guestName, name);
    // the owner validates against its own limits first, then approves
    expect(validateScope(grantScope, ttl, agent.limits), isNull);
    final grantView = await ownerApi.decide(
      created.requestId,
      Decision(DecisionKind.approve, scope: grantScope, ttlSecs: ttl),
    );
    agent.addGrant(grantView!.toGrant());
    final polled = await api.pollRequest(created.requestId);
    expect(polled.status, RequestStatus.approved);
    expect(polled.tokenState, TokenState.issued);
    final token = polled.token!;
    expect(looksLikeToken(token), isTrue);
    return (
      client: client,
      api: api,
      token: token,
      grant: polled.grant!,
      polled: polled,
    );
  }

  test('request -> approve -> streamed chat -> models/grant views -> pause -> revoke', () async {
    final g = await onboard('Bob', scope());
    // the token is handed out exactly once
    final again = await g.api.pollRequest(g.polled.requestId);
    expect(
      [again.tokenState, again.token],
      [TokenState.alreadyDelivered, null],
    );

    expect(await g.api.models(g.token), ['m1']);
    final before = await g.api.grant(g.token);
    expect(
      [before.state, before.usage.totalTokens, before.scope.models],
      [
        GrantState.active,
        0,
        ['m1'],
      ],
    );
    expect(before.usage.remainingTokens, 50000);

    // streamed chat, unchanged SSE
    final s = await g.api.chat(g.token, chatBody('m1'));
    final (text, status, headers) = await readAll(s);
    expect(status, 200, reason: text);
    expect(headers['content-type'], contains('text/event-stream'));
    expect(text, contains('"content":"he"'));
    expect(text, contains('"content":"llo"'));
    expect(text, endsWith('data: [DONE]\n\n'));
    expect(
      provider.keysSeen.last,
      fakeKey,
      reason: 'the provider got the key, from the owner side only',
    );
    expect(provider.bodies.last, contains(secretPrompt));

    // non-streaming chat
    final (plain, plainStatus, _) = await readAll(
      await g.api.chat(g.token, chatBody('m1', stream: false)),
    );
    expect(plainStatus, 200);
    expect(
      jsonDecode(plain)['choices'][0]['message']['content'],
      'hello world',
    );

    // the grant view shows what was really used (11+5 and 4+2)
    await until(
      () => agent.grants().any((x) => x.usage.totalTokens == 22),
      what: 'agent meter',
    );
    final after = await g.api.grant(g.token);
    expect(after.usage.totalTokens, 22);
    expect(after.usage.totalRequests, 2);
    expect(after.usage.remainingTokens, 50000 - 22);
    final usage = await ownerApi.usage(g.grant.grantId);
    expect(usage.map((e) => e.status), [200, 200]);
    expect(usage.first.model, 'm1');

    // pause applies to the next request (at the relay and at the agent)
    await ownerApi.updateGrant(
      g.grant.grantId,
      const GrantUpdate(paused: true),
    );
    agent.applyUpdate(g.grant.grantId, const GrantUpdate(paused: true));
    final (pausedText, pausedStatus, _) = await readAll(
      await g.api.chat(g.token, chatBody('m1')),
    );
    expect(pausedStatus, 403);
    expect(jsonDecode(pausedText)['error']['code'], 'grant_paused');
    await ownerApi.updateGrant(
      g.grant.grantId,
      const GrantUpdate(paused: false),
    );
    agent.applyUpdate(g.grant.grantId, const GrantUpdate(paused: false));
    expect((await readAll(await g.api.chat(g.token, chatBody('m1')))).$2, 200);

    // revoke -> 401 on the next request, and the guest can read why
    await ownerApi.revokeGrant(g.grant.grantId);
    agent.revoke(g.grant.grantId);
    final (revokedText, revokedStatus, _) = await readAll(
      await g.api.chat(g.token, chatBody('m1')),
    );
    expect(revokedStatus, 401);
    expect(jsonDecode(revokedText)['error']['code'], 'grant_revoked');
    final info = await g.api
        .grant(g.token)
        .then<Object>((v) => v, onError: (Object e) => e);
    expect(
      info is GrantView ? info.state : (info as CollabApiException).status,
      anyOf(GrantState.revoked, 401),
    );
    await expectLater(
      g.api.models(g.token),
      throwsA(
        isA<CollabApiException>().having(
          (e) => e.kind,
          'kind',
          GuestErrorKind.tokenInvalid,
        ),
      ),
    );
  });

  test('refusals: wrong token, model not granted, tools, over budget, key echoed by the provider', () async {
    final g = await onboard('Carol', scope(tokens: 300));
    final callsBefore = provider.bodies.length;

    // wrong token
    var (t, st, _) = await readAll(
      await g.api.chat('agt_${'A' * 43}', chatBody('m1')),
    );
    expect(st, 401);
    expect(jsonDecode(t)['error']['code'], 'invalid_token');
    // no token at all
    final bare = await guestConn.sendStreaming(
      SignedRequest(
        method: 'POST',
        target: pathChat,
        headers: const [('Content-Type', 'application/json')],
        body: chatBody('m1'),
      ),
    );
    expect((await readAll(bare)).$2, 401);
    // model enabled by the owner (m2) but not granted
    (t, st, _) = await readAll(await g.api.chat(g.token, chatBody('m2')));
    expect([st, jsonDecode(t)['error']['code']], [403, 'model_not_granted']);
    // tools are off unless the scope says so
    (t, st, _) = await readAll(
      await g.api.chat(
        g.token,
        chatBody(
          'm1',
          extra: {
            'tools': [
              {
                'type': 'function',
                'function': {'name': 'x'},
              },
            ],
          },
        ),
      ),
    );
    expect([st, jsonDecode(t)['error']['code']], [403, 'tools_not_allowed']);
    // over budget: rejected, never clamped to a smaller max_tokens
    (t, st, _) = await readAll(
      await g.api.chat(g.token, chatBody('m1', extra: {'max_tokens': 5000})),
    );
    expect([st, jsonDecode(t)['error']['code']], [429, 'budget_exceeded']);
    expect(
      provider.bodies.length,
      callsBefore,
      reason: 'none of these reached the provider',
    );

    // a provider that echoes the key in its error: the guest sees a scrubbed body
    provider.mode = 'echo';
    (t, st, _) = await readAll(
      await g.api.chat(g.token, chatBody('m1', stream: false)),
    );
    provider.mode = 'ok';
    expect(st, 400);
    expect(t, isNot(contains('sk-FAKE')));
    expect(t, isNot(contains(base64.encode(utf8.encode(fakeKey)))));
    expect(t, contains('secret:owner_key'));
    expect(provider.keysSeen.last, fakeKey);
  });

  test('signed grant: replay, wrong key, tampered body and stale timestamp are refused', () async {
    final g = await onboard('Dave', scope(signatures: true));
    expect(g.grant.scope.requireSignature, isTrue);
    final gid = g.grant.grantId;
    final body = chatBody('m1', stream: false);
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;

    Future<(int, String)> send(
      List<int> b,
      List<(String, String)> sigHeaders,
    ) async {
      final s = await guestConn.sendStreaming(
        SignedRequest(
          method: 'POST',
          target: pathChat,
          headers: const [('Content-Type', 'application/json')],
          body: b,
        ),
        extraHeaders: [bearerHeader(g.token), ...sigHeaders],
      );
      final (text, status, _) = await readAll(s);
      return (
        status,
        status == 200 ? 'ok' : (jsonDecode(text)['error']['code'] as String),
      );
    }

    List<(String, String)> headersFor(
      KeyPair key,
      List<int> b, {
      int? ts,
      String? subject,
    }) => signatureHeaders(
      signRequest(
        key,
        subject ?? 'grant:$gid',
        'POST',
        pathChat,
        ts ?? now,
        newNonce(),
        b,
      ),
    );

    // a stolen token alone is useless
    expect(await send(body, const []), (401, 'signature_required'));
    // signed by another key
    expect(await send(body, headersFor(KeyPair.generate(), body)), (
      401,
      'signature_invalid',
    ));
    // tampered body (signature of another body)
    final sigOfOther = headersFor(
      g.client.key,
      chatBody('m1', stream: false, prompt: 'another'),
    );
    expect(await send(body, sigOfOther), (401, 'signature_invalid'));
    // stale timestamp
    expect(await send(body, headersFor(g.client.key, body, ts: now - 400)), (
      401,
      'signature_timestamp',
    ));
    // a signature made for another grant
    expect(
      await send(
        body,
        headersFor(g.client.key, body, subject: 'grant:grt_other'),
      ),
      (401, 'signature_invalid'),
    );
    // the good one works once, a replay of the very same headers does not
    final good = headersFor(g.client.key, body);
    expect(await send(body, good), (200, 'ok'));
    expect(await send(body, good), (401, 'signature_replayed'));
    // the API helper signs correctly on its own
    final (text, status, _) = await readAll(
      await g.api.chat(g.token, body, grantId: gid),
    );
    expect(status, 200, reason: text);
    expect(await g.api.models(g.token, grantId: gid), ['m1']);
  });

  test(
    'owner offline gives 503 and works again when the owner is back',
    () async {
      final g = await onboard('Erin', scope());
      await socket.stop();
      final (t, st, _) = await readAll(
        await g.api.chat(g.token, chatBody('m1')),
      );
      expect([st, jsonDecode(t)['error']['code']], [503, 'owner_unavailable']);
      // models and the grant view are answered by the relay even while the owner is away
      expect(await g.api.models(g.token), ['m1']);
      socket.start();
      await until(
        () => socket.status.state == OwnerSocketState.connected,
        what: 'reconnect',
      );
      expect(
        (await readAll(await g.api.chat(g.token, chatBody('m1')))).$2,
        200,
      );
    },
  );

  test('guest cancels and the owner can deny', () async {
    final client = GuestClient('Frank');
    final api = GuestApi(guestConn, client);
    final created = await api.requestAccess(
      ownerId,
      pairingCode,
      requested: scope(),
    );
    await api.cancelRequest(created.requestId);
    expect(
      (await api.pollRequest(created.requestId)).status,
      RequestStatus.cancelled,
    );
    // a wrong pairing code looks like an unknown owner
    await expectLater(
      api.requestAccess(ownerId, 'AAAAA-AAAAA'),
      throwsA(
        isA<CollabApiException>().having(
          (e) => e.code,
          'code',
          'invalid_invite',
        ),
      ),
    );
    final second = GuestApi(guestConn, GuestClient('Gina'));
    final c2 = await second.requestAccess(ownerId, pairingCode);
    await until(
      () => listener.pending.any((r) => r.requestId == c2.requestId),
      what: 'second request',
    );
    await ownerApi.decide(c2.requestId, const Decision(DecisionKind.deny));
    expect(
      (await second.pollRequest(c2.requestId)).status,
      RequestStatus.denied,
    );
    expect(
      (await ownerApi.listRequests()).where((r) => r.requestId == c2.requestId),
      isEmpty,
    );
  });

  test('deregistering an owner revokes everything', () async {
    // a second owner without a socket: approval does not need one
    final key2 = KeyPair.generate();
    final reg2 = await OwnerApi.register(relayConn, key2, 'Zed');
    final api2 = OwnerApi(relayConn, OwnerClient(key2, reg2.ownerId));
    final client = GuestClient('Ivy');
    final guestApi = GuestApi(guestConn, client);
    final created = await guestApi.requestAccess(
      reg2.ownerId,
      reg2.pairingCode,
      requested: scope(),
    );
    expect((await api2.listRequests()).single.requestId, created.requestId);
    await api2.decide(
      created.requestId,
      Decision(DecisionKind.approve, scope: scope(), ttlSecs: 3600),
    );
    final token = (await guestApi.pollRequest(created.requestId)).token!;
    await api2.deregister();
    final (t, st, _) = await readAll(
      await guestApi.chat(token, chatBody('m1')),
    );
    expect(st, 401);
    expect(jsonDecode(t)['error']['code'], 'grant_revoked');
    await expectLater(
      api2.listGrants(),
      throwsA(isA<CollabApiException>().having((e) => e.status, 'status', 401)),
    );
  });

  test('the fake key reaches the provider and nothing else: not the relay, not its log or snapshot, not the guest', () async {
    // fresh traffic including the echo case, so that every channel has seen something
    final g = await onboard('Hank', scope());
    final guestSaw = <String>[];
    guestSaw.add((await readAll(await g.api.chat(g.token, chatBody('m1')))).$1);
    provider.mode = 'echo';
    guestSaw.add(
      (await readAll(await g.api.chat(g.token, chatBody('m1', stream: false))))
          .$1,
    );
    provider.mode = 'ok';
    guestSaw.add(jsonEncode((await g.api.grant(g.token)).toJson()));
    guestSaw.add(jsonEncode(g.polled.grant!.toJson()));
    await ownerApi.listGrants();
    await ownerApi.usage(g.grant.grantId);
    // Ctrl-C makes the relay write its last snapshot and exit (the process is ours)
    await socket.stop();
    relayProc.kill(ProcessSignal.sigint);
    expect(await relayProc.exitCode.timeout(const Duration(seconds: 15)), 0);
    final snapshot = File('${tmp.path}/relay-state.json').readAsStringSync();
    await Future<void>.delayed(const Duration(milliseconds: 100));
    final relayLog = relayStderr.join();

    expect(provider.keysSeen, isNotEmpty);
    expect(provider.keysSeen.toSet(), {
      fakeKey,
    }, reason: 'only the real key, only toward the provider');
    expect(
      relayLog,
      isNotEmpty,
      reason: 'verbose logging should have produced lines',
    );
    final forms = [
      fakeKey,
      base64.encode(utf8.encode(fakeKey)),
      'sk-FAKE-owner-key',
    ];
    final relaySide = {
      'frames sent to the relay': frameLog.join('\n'),
      'owner HTTP traffic': ownerHttpLog.join('\n'),
      'relay snapshot': snapshot,
      'relay log': relayLog,
    };
    for (final form in forms) {
      relaySide.forEach(
        (where, text) =>
            expect(text, isNot(contains(form)), reason: 'key in $where'),
      );
      for (final s in guestSaw) {
        expect(
          s,
          isNot(contains(form)),
          reason: 'key in a guest-visible answer',
        );
      }
    }
    expect(frameLog, isNotEmpty);
    // tokens are stored hashed and never logged; prompts and pairing codes are not stored either
    expect(snapshot, isNot(contains(g.token)));
    expect(relayLog, isNot(contains(g.token)));
    expect(snapshot, contains(tokenHash(g.token)));
    expect(snapshot, isNot(contains(secretPrompt)));
    expect(relayLog, isNot(contains(secretPrompt)));
    expect(snapshot, isNot(contains(pairingCode)));
    expect(snapshot, isNot(contains(ownerKey.seed)));
    expect(relayLog, isNot(contains(ownerKey.seed)));
    // the agent's saved state holds no key and no token either
    final state = jsonEncode(agent.exportState().toJson());
    expect(state, isNot(contains('sk-FAKE')));
    expect(state, isNot(contains(g.token)));
  });
}
