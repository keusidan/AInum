// The owner socket driver against a fake relay (a dart:io HTTP server that upgrades to WebSocket).
import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai_base/collab.dart';
import 'package:test/test.dart';

const fakeKey = 'sk-FAKE-owner-key-0123456789abcdef-NOT-REAL';

class Keys implements KeyLookup {
  @override
  FutureOr<SecretString?> lookup(String upstreamId) => SecretString(fakeKey);
}

class ScriptedUpstream implements Upstream {
  ScriptedUpstream({this.hang});

  final Completer<void>? hang;
  int cancelled = 0;

  @override
  Future<UpstreamResponse> chat(UpstreamRequest req) async {
    Stream<List<int>> body() async* {
      yield utf8.encode(
        'data: {"choices":[{"delta":{"content":"hello"}}]}\n\n',
      );
      if (hang != null) {
        await Future.any([
          hang!.future,
          req.cancel.whenCancelled.then((_) => cancelled++),
        ]);
      }
      yield utf8.encode(
        'data: {"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2}}\n\ndata: [DONE]\n\n',
      );
    }

    return UpstreamResponse(
      status: 200,
      contentType: 'text/event-stream',
      body: body(),
    );
  }
}

/// One accepted socket of the fake relay.
class Conn {
  Conn(this.ws, this.headers) {
    ws.listen((m) {
      received.add(m as String);
      _onMessage.add(m);
    }, onDone: () => closed.complete());
  }

  final WebSocket ws;
  final HttpHeaders headers;
  final List<String> received = [];
  final StreamController<String> _onMessage = StreamController.broadcast();
  final Completer<void> closed = Completer<void>();

  void send(Map<String, Object?> frame) => ws.add(jsonEncode(frame));

  Future<Map<String, dynamic>> next(String type) async {
    for (final m in received) {
      final j = jsonDecode(m) as Map<String, dynamic>;
      if (j['type'] == type) {
        received.remove(m);
        return j;
      }
    }
    await for (final m in _onMessage.stream.timeout(
      const Duration(seconds: 5),
    )) {
      final j = jsonDecode(m) as Map<String, dynamic>;
      if (j['type'] == type) {
        received.remove(m);
        return j;
      }
    }
    throw StateError('no $type frame');
  }
}

class FakeRelay {
  FakeRelay(this.ownerKey, this.ownerId);

  final KeyPair ownerKey;
  final String ownerId;
  late HttpServer server;
  final guard = ReplayGuard(300);
  final conns = <Conn>[];
  final _connWaiters = <Completer<Conn>>[];
  int refused = 0;
  bool refuseAll = false;
  int helloProtocol = 1;
  bool sendHello = true;
  final upgradeErrors = <String>[];

  Uri get url => Uri.parse('http://127.0.0.1:${server.port}');

  Future<void> start() async {
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((req) async {
      final h = req.headers;
      SigError? err;
      if (req.uri.path != '/v1/collab/owner/ws' ||
          h.value(headerOwner) != ownerId) {
        err = SigError.badKey;
      } else {
        final parts = SigParts(
          timestamp: int.tryParse(h.value(headerTimestamp) ?? '') ?? 0,
          nonce: h.value(headerNonce) ?? '',
          signature: h.value(headerSignature) ?? '',
        );
        err = guard.verify(
          DateTime.now().millisecondsSinceEpoch ~/ 1000,
          ownerKey.publicKey,
          RequestRef(
            subject: 'owner:$ownerId',
            method: 'GET',
            target: '/v1/collab/owner/ws',
            body: const [],
          ),
          parts,
        );
      }
      if (err != null || refuseAll) {
        refused++;
        upgradeErrors.add(err?.code ?? 'refused');
        req.response.statusCode = 401;
        await req.response.close();
        return;
      }
      final ws = await WebSocketTransformer.upgrade(req);
      final c = Conn(ws, h);
      conns.add(c);
      if (sendHello)
        c.send({
          'type': 'hello',
          'protocol': helloProtocol,
          'owner_id': ownerId,
        });
      for (final w in _connWaiters) {
        if (!w.isCompleted) w.complete(c);
      }
      _connWaiters.clear();
    });
  }

  Future<Conn> nextConn() {
    final w = Completer<Conn>();
    _connWaiters.add(w);
    return w.future.timeout(const Duration(seconds: 5));
  }

  Future<void> stop() => server.close(force: true);
}

Future<void> until(
  bool Function() cond, {
  Duration timeout = const Duration(seconds: 5),
}) async {
  final end = DateTime.now().add(timeout);
  while (!cond()) {
    if (DateTime.now().isAfter(end)) fail('condition not reached in $timeout');
    await Future<void>.delayed(const Duration(milliseconds: 10));
  }
}

class Listener implements OwnerSocketListener {
  final pending = <AccessRequestView>[];
  final updates = <(String, RequestStatus)>[];

  @override
  void onRequestPending(AccessRequestView request) => pending.add(request);

  @override
  void onRequestUpdated(String requestId, RequestStatus status) =>
      updates.add((requestId, status));
}

void main() {
  late KeyPair ownerKey;
  late String ownerId;
  late FakeRelay relay;
  late OwnerAgent agent;
  late GuestClient guest;
  late Listener listener;
  OwnerSocket? socket;

  GrantScope scope() => GrantScope(
    models: ['m1'],
    budget: const GrantBudget(tokens: 100000, periodSecs: 3600),
    requestsPerMinute: 60,
    maxConcurrency: 4,
  );

  OwnerSocket makeSocket({Upstream? upstream, bool incompatibleIsOk = false}) {
    final s = OwnerSocket(
      relayUrl: relay.url,
      client: OwnerClient(ownerKey, ownerId),
      agent: agent,
      listener: listener,
      initialBackoff: const Duration(milliseconds: 20),
      maxBackoff: const Duration(milliseconds: 80),
      jitter: 0,
      connectTimeout: const Duration(seconds: 3),
      helloTimeout: const Duration(milliseconds: 500),
      stableAfter: const Duration(seconds: 60),
    );
    socket = s;
    return s;
  }

  setUp(() async {
    ownerKey = KeyPair.generate();
    ownerId = newCollabId('own_');
    relay = FakeRelay(ownerKey, ownerId);
    await relay.start();
    listener = Listener();
    guest = GuestClient('guest');
  });

  OwnerAgent newAgent(Upstream up) {
    final a = OwnerAgent(
      config: OwnerAgentConfig(
        ownerId: ownerId,
        ownerName: 'Owner',
        models: {'m1': 'prov'},
      ),
      keys: Keys(),
      upstream: up,
    );
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    a.addGrant(
      Grant(
        grantId: 'grt_1',
        ownerId: ownerId,
        guestPublicKey: guest.key.publicKey,
        guestFingerprint: guest.key.fingerprintText,
        guestName: 'guest',
        scope: scope(),
        createdAt: now,
        expiresAt: now + 3600,
      ),
    );
    return a;
  }

  tearDown(() async {
    await socket?.stop();
    socket = null;
    await relay.stop();
  });

  Map<String, Object?> jobFrame(String jobId) => {
    'type': 'job',
    'job_id': jobId,
    'grant_id': 'grt_1',
    'method': 'POST',
    'path': pathChat,
    'body_b64': base64.encode(
      utf8.encode('{"model":"m1","stream":true,"max_tokens":50,"messages":[]}'),
    ),
    'sig': null,
  };

  test(
    'connects with a signed upgrade, serves a job and never sends the key',
    () async {
      agent = newAgent(ScriptedUpstream());
      final s = makeSocket()..start();
      final c = await relay.nextConn();
      await until(() => s.status.state == OwnerSocketState.connected);
      expect(c.headers.value(headerOwner), ownerId);
      expect(relay.refused, 0);

      c.send({
        'type': 'request_pending',
        'request': AccessRequestView(
          requestId: 'req_1',
          status: RequestStatus.pending,
          createdAt: 1,
          expiresAt: 2,
          guestName: 'Bob',
          guestFingerprint: guest.key.fingerprintText,
          guestPublicKey: guest.key.publicKey,
          note: 'n',
          intendedUse: 'u',
          requested: null,
        ).toJson(),
      });
      c.send({
        'type': 'request_updated',
        'request_id': 'req_1',
        'status': 'cancelled',
      });
      c.send({'type': 'something_new', 'x': 1}); // ignored
      c.ws.add('this is not json'); // dropped
      c.ws.add(
        jsonEncode({'type': 'job', 'job_id': 'only-this'}),
      ); // malformed known frame: dropped
      c.send(jobFrame('job_a'));

      final head = await c.next('job_head');
      expect(
        [head['job_id'], head['status'], head['content_type']],
        ['job_a', 200, 'text/event-stream'],
      );
      final chunk = await c.next('job_chunk');
      expect(utf8.decode(base64.decode(chunk['data_b64'])), contains('hello'));
      final end = await c.next('job_end');
      expect(end['usage'], {'prompt_tokens': 3, 'completion_tokens': 2});

      expect(listener.pending.single.guestName, 'Bob');
      expect(listener.updates.single, ('req_1', RequestStatus.cancelled));
      expect(s.isRunning, isTrue, reason: 'bad frames did not stop the driver');
      expect(agent.grants().single.usage.totalTokens, 5);
      final everything = c.received.join('\n');
      expect(everything, isNot(contains(fakeKey)));
    },
  );

  test(
    'job_cancel stops a running job and the dropped socket cancels all jobs',
    () async {
      final hang = Completer<void>();
      final up = ScriptedUpstream(hang: hang);
      agent = newAgent(up);
      final s = makeSocket()..start();
      var c = await relay.nextConn();
      await until(() => s.status.state == OwnerSocketState.connected);
      c.send(jobFrame('job_b'));
      await c.next('job_chunk');
      c.send({'type': 'job_cancel', 'job_id': 'job_b'});
      await until(() => up.cancelled == 1);
      await until(() => agent.grants().single.usage.inflight == 0);
      expect(
        c.received.where((m) => jsonDecode(m)['type'] == 'job_end'),
        isEmpty,
      );

      // a second job, then the relay drops the socket
      c.send(jobFrame('job_c'));
      await c.next('job_chunk');
      final next = relay.nextConn();
      await c.ws.close();
      await until(() => up.cancelled == 2);
      await until(() => agent.grants().single.usage.inflight == 0);
      c = await next; // and it reconnected
      hang.complete();
    },
  );

  test('reconnects with back-off and a fresh nonce each time', () async {
    agent = newAgent(ScriptedUpstream());
    final s = makeSocket();
    final states = <OwnerSocketState>[];
    s.statusChanges.listen((e) => states.add(e.state));
    s.start();
    var c = await relay.nextConn();
    for (var i = 0; i < 3; i++) {
      final next = relay.nextConn();
      await c.ws.close();
      c = await next;
    }
    expect(relay.conns, hasLength(4));
    expect(
      relay.refused,
      0,
      reason: 'a reused nonce would have been refused: ${relay.upgradeErrors}',
    );
    expect(states, contains(OwnerSocketState.backoff));
    final nonces = relay.conns.map((c) => c.headers.value(headerNonce)).toSet();
    expect(nonces, hasLength(4));
  });

  test(
    'a refused upgrade is retried with growing waits and stop ends the loop',
    () async {
      agent = newAgent(ScriptedUpstream());
      relay.refuseAll = true;
      final s = makeSocket();
      final waits = <Duration>[];
      final errors = <String?>[];
      s.statusChanges.listen((e) {
        if (e.state == OwnerSocketState.backoff) {
          waits.add(e.retryIn!);
          errors.add(e.error);
        }
      });
      s.start();
      await until(() => relay.refused >= 4);
      expect(waits.first, const Duration(milliseconds: 20));
      expect(
        waits.reduce((a, b) => a > b ? a : b),
        const Duration(milliseconds: 80),
      );
      expect(waits, isNot(contains(const Duration(milliseconds: 81))));
      expect(errors, everyElement(isNotNull));
      expect(errors.join(), isNot(contains('Bearer')));
      // the relay recovers: the next attempt connects
      relay.refuseAll = false;
      await until(() => s.status.state == OwnerSocketState.connected);
      await s.stop();
      expect(s.status.state, OwnerSocketState.stopped);
      final refusedBefore = relay.refused;
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(relay.refused, refusedBefore);
      expect(relay.conns.length, lessThan(3));
    },
  );

  test('a relay that speaks another protocol stops the driver', () async {
    agent = newAgent(ScriptedUpstream());
    relay.helloProtocol = 2;
    final s = makeSocket()..start();
    await relay.nextConn();
    await until(() => s.status.state == OwnerSocketState.incompatible);
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(
      relay.conns,
      hasLength(1),
      reason: 'no reconnect after an incompatible hello',
    );
    expect(s.isRunning, isFalse);
  });

  test(
    'no hello within the timeout drops the connection and retries',
    () async {
      agent = newAgent(ScriptedUpstream());
      relay.sendHello = false;
      final s = makeSocket()..start();
      await relay.nextConn();
      await until(() => relay.conns.length >= 2);
      expect(s.status.state, isNot(OwnerSocketState.connected));
    },
  );

  test('a hello for another owner is refused', () async {
    agent = newAgent(ScriptedUpstream());
    final s = makeSocket()..start();
    final c = await relay.nextConn();
    await until(() => s.status.state == OwnerSocketState.connected);
    final next = relay.nextConn();
    c.send({'type': 'hello', 'protocol': 1, 'owner_id': 'own_other'});
    await next; // the driver dropped this connection and reconnected
  });

  test('the socket URL is derived from the relay URL (ws / wss)', () {
    agent = newAgent(ScriptedUpstream());
    OwnerSocket make(String url) => OwnerSocket(
      relayUrl: Uri.parse(url),
      client: OwnerClient(ownerKey, ownerId),
      agent: agent,
    );
    expect(
      make('https://relay.example.com/').socketUrl.toString(),
      'wss://relay.example.com/v1/collab/owner/ws',
    );
    expect(
      make('http://127.0.0.1:8787').socketUrl.toString(),
      'ws://127.0.0.1:8787/v1/collab/owner/ws',
    );
    expect(
      make('https://example.com/relay').socketUrl.toString(),
      'wss://example.com/relay/v1/collab/owner/ws',
    );
  });
}
