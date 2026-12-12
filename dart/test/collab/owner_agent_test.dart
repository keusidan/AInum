// The owner agent against attacker-style cases (port of rust/tests/collab_agent.rs). The upstream and the
// key store are fakes; the real key must reach the upstream call and nothing else.
import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:arce_ai_base/collab.dart';
import 'package:test/test.dart';

const fakeKey = 'sk-FAKE-owner-key-0123456789abcdef';
const t0 = 1800000000;

class Keys implements KeyLookup {
  @override
  FutureOr<SecretString?> lookup(String upstreamId) =>
      upstreamId == 'prov' ? SecretString(fakeKey) : null;
}

class Script {
  Script({
    this.status = 0,
    this.contentType,
    this.chunks = const [],
    this.failConnect = false,
    this.echoKey = false,
    this.hang,
  });

  int status;
  String? contentType;
  List<String> chunks;
  bool failConnect;

  /// Put the key into the response body (a provider that echoes it).
  bool echoKey;

  /// When set, the body stream waits for this before it ends (a slow stream).
  Completer<void>? hang;
}

class FakeUpstream implements Upstream {
  FakeUpstream(this.script);

  Script script;
  final List<(String, List<int>)> calls = [];
  final List<String> keysSeen = [];
  final List<JobCancelToken> tokens = [];

  /// When set, the provider does not answer at all (not even the status line) until it completes.
  Completer<void>? headGate;

  @override
  Future<UpstreamResponse> chat(UpstreamRequest req) async {
    tokens.add(req.cancel);
    calls.add((req.model, req.body));
    if (headGate != null) await headGate!.future;
    keysSeen.add(req.apiKey.expose());
    final s = script;
    if (s.failConnect) throw const UpstreamError('connect');
    final chunks = [...s.chunks];
    if (s.echoKey) {
      chunks.add('Incorrect API key provided: $fakeKey');
      chunks.add(' (b64 ${base64.encode(utf8.encode(fakeKey))})');
    }
    Stream<List<int>> body() async* {
      for (final c in chunks) {
        yield utf8.encode(c);
      }
      if (s.hang != null) await s.hang!.future;
    }

    return UpstreamResponse(
      status: s.status,
      contentType: s.contentType,
      body: body(),
    );
  }
}

Script sseOk() => Script(
  status: 200,
  contentType: 'text/event-stream',
  chunks: [
    'data: {"choices":[{"delta":{"content":"he"}}]}\n\n',
    'data: {"choices":[{"delta":{"content":"llo"}}]}\n\n',
    'data: {"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":5}}\n\ndata: [DONE]\n\n',
  ],
);

GrantScope baseScope() => GrantScope(
  models: ['m1'],
  budget: const GrantBudget(tokens: 10000, periodSecs: 3600),
  requestsPerMinute: 5,
  maxConcurrency: 2,
);

class Rig {
  Rig(this.agent, this.clock, this.upstream, this.guest);

  final OwnerAgent agent;
  final ManualClock clock;
  final FakeUpstream upstream;
  final GuestClient guest;
  final String grantId = 'grt_1';
}

Rig rigWith(
  Script script,
  GrantScope scope, {
  void Function(OwnerAgentConfig)? tweak,
}) {
  final clock = ManualClock(t0);
  final upstream = FakeUpstream(script);
  final cfg = OwnerAgentConfig(
    ownerId: 'own_1',
    ownerName: 'Owner',
    models: {'m1': 'prov', 'm2': 'prov'},
  );
  tweak?.call(cfg);
  final agent = OwnerAgent(
    config: cfg,
    keys: Keys(),
    upstream: upstream,
    clock: clock,
  );
  final guest = GuestClient('guest');
  agent.addGrant(
    Grant(
      grantId: 'grt_1',
      ownerId: 'own_1',
      guestPublicKey: guest.key.publicKey,
      guestFingerprint: guest.key.fingerprintText,
      guestName: 'guest',
      scope: scope,
      createdAt: t0,
      expiresAt: t0 + 3600,
    ),
  );
  return Rig(agent, clock, upstream, guest);
}

Rig rig() => rigWith(sseOk(), baseScope());

List<int> body(String model) => utf8.encode(
  '{"model":"$model","stream":true,"max_tokens":100,"messages":[{"role":"user","content":"hi"}]}',
);

JobFrame job(String grantId, List<int> body, [SigParts? sig]) => JobFrame(
  jobId: newCollabId('job_'),
  grantId: grantId,
  method: 'POST',
  path: pathChat,
  bodyB64: base64.encode(body),
  sig: sig,
);

Future<List<OwnerFrame>> run(OwnerAgent agent, JobFrame j) async {
  final frames = <OwnerFrame>[];
  await agent.handleJob(j, frames.add);
  return frames;
}

(int, String) errorOf(List<OwnerFrame> frames) {
  expect(frames, hasLength(1), reason: '$frames');
  final f = frames.single as JobErrorFrame;
  return (f.status, f.code);
}

String allText(List<OwnerFrame> frames) =>
    frames.map((f) => f.encode()).join('\n');

void main() {
  test(
    'streams the answer, meters the actual usage and never emits the key',
    () async {
      final r = rig();
      final frames = await run(r.agent, job(r.grantId, body('m1')));
      final head = frames.first as JobHeadFrame;
      expect([head.status, head.contentType], [200, 'text/event-stream']);
      final end = frames.last as JobEndFrame;
      expect([end.usage.promptTokens, end.usage.completionTokens], [11, 5]);
      expect(frames.whereType<JobChunkFrame>(), hasLength(3));
      expect(r.upstream.keysSeen, [fakeKey]);
      final text = allText(frames);
      expect(text, isNot(contains(fakeKey)));
      expect(text, isNot(contains(base64.encode(utf8.encode(fakeKey)))));
      final g = r.agent.grants().single;
      expect(
        [g.usage.usedTokens, g.usage.totalRequests, g.usage.inflight],
        [16, 1, 0],
      );
    },
  );

  test('an unknown grant never reaches the upstream', () async {
    final r = rig();
    expect(errorOf(await run(r.agent, job('grt_nope', body('m1')))), (
      403,
      'unknown_grant',
    ));
    expect(r.upstream.calls, isEmpty);
  });

  test('revoked, paused and expired grants are refused', () async {
    var r = rig();
    r.agent.applyUpdate(r.grantId, const GrantUpdate(paused: true));
    expect(errorOf(await run(r.agent, job(r.grantId, body('m1')))), (
      403,
      'grant_paused',
    ));
    r.agent.applyUpdate(r.grantId, const GrantUpdate(paused: false));
    expect(await run(r.agent, job(r.grantId, body('m1'))), hasLength(5));
    r.clock.advance(3600);
    expect(errorOf(await run(r.agent, job(r.grantId, body('m1')))), (
      401,
      'grant_expired',
    ));
    expect(
      () => r.agent.applyUpdate(r.grantId, const GrantUpdate(ttlSecs: 100)),
      throwsA(const GrantException(GrantErrorKind.notAllowed)),
      reason: 'an ended grant is final',
    );

    r = rig();
    r.agent.revoke(r.grantId);
    expect(errorOf(await run(r.agent, job(r.grantId, body('m1')))), (
      401,
      'grant_revoked',
    ));
    expect(r.upstream.calls, isEmpty);
  });

  test('model not granted, not enabled, tools and a bad body', () async {
    final r = rig();
    expect(errorOf(await run(r.agent, job(r.grantId, body('m2')))), (
      403,
      'model_not_granted',
    ));
    expect(errorOf(await run(r.agent, job(r.grantId, body('zzz')))), (
      403,
      'model_not_enabled',
    ));
    final withTools = utf8.encode(
      '{"model":"m1","tools":[{"type":"function","function":{"name":"x"}}],"messages":[]}',
    );
    expect(errorOf(await run(r.agent, job(r.grantId, withTools))), (
      403,
      'tools_not_allowed',
    ));
    expect(
      errorOf(await run(r.agent, job(r.grantId, utf8.encode('not json')))),
      (400, 'invalid_body'),
    );
    expect(
      errorOf(
        await run(r.agent, job(r.grantId, utf8.encode('{"messages":[]}'))),
      ),
      (400, 'model_missing'),
    );
    expect(r.upstream.calls, isEmpty);
  });

  test(
    'a body that is not base64 or is too large is refused before the upstream',
    () async {
      final r = rig();
      final bad = JobFrame(
        jobId: 'j',
        grantId: r.grantId,
        method: 'POST',
        path: pathChat,
        bodyB64: '%%%',
      );
      expect(errorOf(await run(r.agent, bad)), (400, 'invalid_body'));
      final big = utf8.encode('{"model":"m1","pad":"${'x' * (1 << 20)}"}');
      expect(errorOf(await run(r.agent, job(r.grantId, big))), (
        413,
        'body_too_large',
      ));
      expect(r.upstream.calls, isEmpty);
    },
  );

  test('over budget is rejected, not clamped', () async {
    final s = baseScope().copyWith(
      budget: const GrantBudget(tokens: 300, periodSecs: 3600),
      requestsPerMinute: 100,
    );
    final r = rigWith(sseOk(), s);
    final big = utf8.encode('{"model":"m1","max_tokens":301,"messages":[]}');
    expect(errorOf(await run(r.agent, job(r.grantId, big))), (
      429,
      'budget_exceeded',
    ));
    expect(
      r.upstream.calls,
      isEmpty,
      reason: 'the request must not be forwarded with a smaller max_tokens',
    );
    final ok = utf8.encode(
      '{"model":"m1","stream":true,"max_tokens":100,"messages":[]}',
    );
    var n = 0;
    while (true) {
      final frames = await run(r.agent, job(r.grantId, ok));
      if (frames.length == 1) {
        expect(errorOf(frames).$2, 'budget_exceeded');
        break;
      }
      n++;
      expect(n, lessThan(50));
    }
    expect(n, greaterThanOrEqualTo(2));
  });

  test('a budget without a period stays spent for the whole grant', () async {
    final s = baseScope().copyWith(
      budget: const GrantBudget(tokens: 300),
      requestsPerMinute: 100,
    );
    final r = rigWith(sseOk(), s);
    final ok = utf8.encode(
      '{"model":"m1","stream":true,"max_tokens":100,"messages":[]}',
    );
    var n = 0;
    while (true) {
      final frames = await run(r.agent, job(r.grantId, ok));
      if (frames.length == 1) {
        expect(errorOf(frames).$2, 'budget_exceeded');
        break;
      }
      n++;
      expect(n, lessThan(50));
    }
    expect(n, greaterThanOrEqualTo(2));
    for (var i = 0; i < 3; i++) {
      r.clock.advance(1000);
      expect(errorOf(await run(r.agent, job(r.grantId, ok))), (
        429,
        'budget_exceeded',
      ));
    }
  });

  test('rate limit at the owner too', () async {
    final r = rigWith(sseOk(), baseScope().copyWith(requestsPerMinute: 2));
    for (var i = 0; i < 2; i++) {
      expect(await run(r.agent, job(r.grantId, body('m1'))), hasLength(5));
    }
    expect(errorOf(await run(r.agent, job(r.grantId, body('m1')))), (
      429,
      'rate_limited',
    ));
    r.clock.advance(61);
    expect(await run(r.agent, job(r.grantId, body('m1'))), hasLength(5));
  });

  test('concurrency limit, and a cancelled job releases its slot', () async {
    final hang = Completer<void>();
    final script = sseOk()..hang = hang;
    final r = rigWith(script, baseScope().copyWith(maxConcurrency: 1));
    final first = job(r.grantId, body('m1'));
    final frames = <OwnerFrame>[];
    final running = r.agent.handleJob(first, frames.add);
    await Future<void>.delayed(const Duration(milliseconds: 50));
    expect(r.agent.grants().single.usage.inflight, 1);
    expect(errorOf(await run(r.agent, job(r.grantId, body('m1')))), (
      429,
      'too_many_concurrent',
    ));
    r.agent.cancelJob(first.jobId);
    await running;
    expect(r.agent.grants().single.usage.inflight, 0);
    expect(
      frames.last,
      isNot(isA<JobEndFrame>()),
      reason: 'a cancelled stream does not look complete',
    );
    // what was seen was charged (usage was already reported in the chunks that arrived)
    expect(r.agent.grants().single.usage.totalRequests, 1);
    hang.complete();
    expect(await run(r.agent, job(r.grantId, body('m1'))), hasLength(5));
  });

  group('signed grants', () {
    GrantScope signedScope() => baseScope().copyWith(requireSignature: true);
    SigParts sign(
      Rig r,
      List<int> b,
      int ts,
      String nonce, [
      String? grantId,
      KeyPair? key,
    ]) => signRequest(
      key ?? r.guest.key,
      'grant:${grantId ?? r.grantId}',
      'POST',
      pathChat,
      ts,
      nonce,
      b,
    );

    test('attacks: missing, wrong key, tampered body, stale, other grant, replay', () async {
      final r = rigWith(sseOk(), signedScope());
      final b = body('m1');
      // no signature at all (a stolen token alone is useless)
      expect(errorOf(await run(r.agent, job(r.grantId, b))), (
        401,
        'signature_required',
      ));
      // signed by another key
      final forged = sign(r, b, t0, newNonce(), null, KeyPair.generate());
      expect(errorOf(await run(r.agent, job(r.grantId, b, forged))), (
        401,
        'signature_invalid',
      ));
      // tampered body: the signature is of another body
      final sig = sign(r, b, t0, newNonce());
      final tampered = [...body('m1'), 0x20];
      expect(errorOf(await run(r.agent, job(r.grantId, tampered, sig))), (
        401,
        'signature_invalid',
      ));
      // stale timestamp
      final old = sign(r, b, t0 - 301, newNonce());
      expect(errorOf(await run(r.agent, job(r.grantId, b, old))), (
        401,
        'signature_timestamp',
      ));
      // signature made for another grant
      final other = sign(r, b, t0, newNonce(), 'grt_other');
      expect(errorOf(await run(r.agent, job(r.grantId, b, other))), (
        401,
        'signature_invalid',
      ));
      // a bad nonce shape
      expect(
        errorOf(await run(r.agent, job(r.grantId, b, sign(r, b, t0, 'abc')))),
        (401, 'signature_nonce_invalid'),
      );
      expect(r.upstream.calls, isEmpty);
      // the good one works once, and a replay of the very same request does not
      final good = sign(r, b, t0, 'abcdefghijklmnop');
      expect(await run(r.agent, job(r.grantId, b, good)), hasLength(5));
      expect(errorOf(await run(r.agent, job(r.grantId, b, good))), (
        401,
        'signature_replayed',
      ));
      expect(r.upstream.calls, hasLength(1));
    });

    test(
      'the signature is checked against the key of the agent\'s own record',
      () async {
        // a relay that lies about the guest key cannot help: the agent never takes a key from the job frame
        final r = rigWith(sseOk(), signedScope());
        final attacker = KeyPair.generate();
        final b = body('m1');
        final forged = sign(r, b, t0, newNonce(), null, attacker);
        expect(errorOf(await run(r.agent, job(r.grantId, b, forged))), (
          401,
          'signature_invalid',
        ));
      },
    );

    test('a GET signature cannot be reused for a POST', () async {
      final r = rigWith(sseOk(), signedScope());
      final b = body('m1');
      final getSig = signRequest(
        r.guest.key,
        'grant:${r.grantId}',
        'GET',
        pathChat,
        t0,
        newNonce(),
        b,
      );
      expect(errorOf(await run(r.agent, job(r.grantId, b, getSig))), (
        401,
        'signature_invalid',
      ));
    });

    test('GuestClient headers verify at the agent', () async {
      final r = rigWith(sseOk(), signedScope());
      final b = body('m1');
      final headers = r.guest.chatHeaders(r.clock, r.grantId, b);
      String h(String n) => headers.firstWhere((e) => e.$1 == n).$2;
      final sig = SigParts(
        timestamp: int.parse(h(headerTimestamp)),
        nonce: h(headerNonce),
        signature: h(headerSignature),
      );
      expect(await run(r.agent, job(r.grantId, b, sig)), hasLength(5));
    });
  });

  test('a provider that echoes the key is scrubbed', () async {
    final script = Script(
      status: 400,
      contentType: 'application/json',
      chunks: ['{"error":"bad request"}'],
      echoKey: true,
    );
    final r = rigWith(script, baseScope());
    final frames = await run(r.agent, job(r.grantId, body('m1')));
    expect((frames.first as JobHeadFrame).status, 400);
    final text = allText(frames);
    expect(text, isNot(contains(fakeKey)), reason: text);
    expect(
      text,
      isNot(contains(base64.encode(utf8.encode(fakeKey)))),
      reason: text,
    );
    // the decoded chunk text is scrubbed too, in every encoding
    final decoded = frames
        .whereType<JobChunkFrame>()
        .map((c) => utf8.decode(base64.decode(c.dataB64)))
        .join();
    expect(decoded, contains('[secret:owner_key]'));
    expect(decoded, isNot(contains('sk-FAKE')));
    // the reservation is released and nothing was charged for the failure
    expect(r.agent.grants().single.usage.totalTokens, 0);
    expect(r.agent.grants().single.usage.inflight, 0);
  });

  test(
    'an error body that is cut inside the key leaves no part of it',
    () async {
      final script = Script(status: 500, chunks: ['${'a' * 90}$fakeKey']);
      final clock = ManualClock(t0);
      // a body limit that cuts the key in half
      final cfg = OwnerAgentConfig(
        ownerId: 'own_1',
        ownerName: 'Owner',
        models: {'m1': 'prov'},
        maxErrorBodyBytes: 90 + 12,
      );
      final agent = OwnerAgent(
        config: cfg,
        keys: Keys(),
        upstream: FakeUpstream(script),
        clock: clock,
      );
      final guest = GuestClient('g');
      agent.addGrant(
        Grant(
          grantId: 'grt_1',
          ownerId: 'own_1',
          guestPublicKey: guest.key.publicKey,
          guestFingerprint: guest.key.fingerprintText,
          guestName: 'g',
          scope: baseScope(),
          createdAt: t0,
          expiresAt: t0 + 3600,
        ),
      );
      final frames = await run(agent, job('grt_1', body('m1')));
      final decoded = frames
          .whereType<JobChunkFrame>()
          .map((c) => utf8.decode(base64.decode(c.dataB64)))
          .join();
      expect(decoded, startsWith('a' * 90));
      expect(decoded, isNot(contains('sk-')), reason: decoded);
    },
  );

  test(
    'a provider auth failure is not shown as a guest auth failure',
    () async {
      for (final status in [401, 403, 407]) {
        final r = rigWith(Script(status: status, echoKey: true), baseScope());
        final frames = await run(r.agent, job(r.grantId, body('m1')));
        expect(errorOf(frames), (502, 'upstream_auth_failed'));
        expect(allText(frames), isNot(contains(fakeKey)));
        expect(r.agent.grants().single.usage.inflight, 0);
      }
    },
  );

  test('upstream down and missing key', () async {
    var r = rigWith(Script(failConnect: true), baseScope());
    expect(errorOf(await run(r.agent, job(r.grantId, body('m1')))), (
      502,
      'upstream_unreachable',
    ));
    expect(r.agent.grants().single.usage.inflight, 0);
    // a model whose provider has no key in the store
    r = rigWith(sseOk(), baseScope(), tweak: (c) => c.models['m1'] = 'nokey');
    expect(errorOf(await run(r.agent, job(r.grantId, body('m1')))), (
      503,
      'owner_key_missing',
    ));
    expect(r.agent.grants().single.usage.inflight, 0);
    expect(r.upstream.calls, isEmpty);
  });

  test(
    'a failing secret store counts as a missing key and leaks nothing',
    () async {
      final clock = ManualClock(t0);
      final agent = OwnerAgent(
        config: OwnerAgentConfig(
          ownerId: 'own_1',
          ownerName: 'O',
          models: {'m1': 'prov'},
        ),
        keys: _ThrowingKeys(),
        upstream: FakeUpstream(sseOk()),
        clock: clock,
      );
      final guest = GuestClient('g');
      agent.addGrant(
        Grant(
          grantId: 'grt_1',
          ownerId: 'own_1',
          guestPublicKey: guest.key.publicKey,
          guestFingerprint: 'f',
          guestName: 'g',
          scope: baseScope(),
          createdAt: t0,
          expiresAt: t0 + 3600,
        ),
      );
      final frames = await run(agent, job('grt_1', body('m1')));
      expect(errorOf(frames), (503, 'owner_key_missing'));
      expect(allText(frames), isNot(contains('keychain')));
    },
  );

  test('a stream cut by the provider ends in an error frame and is charged for what was seen', () async {
    final r = rigWith(sseOk(), baseScope());
    // an upstream whose body throws after the first chunk
    final agent = OwnerAgent(
      config: r.agent.config,
      keys: Keys(),
      upstream: _BrokenUpstream(),
      clock: r.clock,
    );
    agent.importState(r.agent.exportState());
    final frames = await run(agent, job(r.grantId, body('m1')));
    expect(frames.first, isA<JobHeadFrame>());
    expect((frames.last as JobErrorFrame).code, 'upstream_interrupted');
    expect(frames.whereType<JobEndFrame>(), isEmpty);
    expect(agent.grants().single.usage.inflight, 0);
    expect(agent.grants().single.usage.totalTokens, greaterThan(0));
  });

  test('a closed socket stops the job and releases the reservation', () async {
    final r = rig();
    var n = 0;
    await r.agent.handleJob(job(r.grantId, body('m1')), (f) {
      if (++n > 1) throw StateError('socket closed');
    });
    expect(r.agent.grants().single.usage.inflight, 0);
  });

  test('large provider chunks are split below the frame limit', () async {
    final script = Script(status: 200, chunks: ['x' * 2500]);
    final r = rigWith(script, baseScope(), tweak: (c) {});
    final cfg = OwnerAgentConfig(
      ownerId: 'own_1',
      ownerName: 'O',
      models: {'m1': 'prov'},
      maxChunkBytes: 1000,
    );
    final agent = OwnerAgent(
      config: cfg,
      keys: Keys(),
      upstream: FakeUpstream(script),
      clock: r.clock,
    );
    agent.importState(r.agent.exportState());
    final frames = await run(
      agent,
      job(r.grantId, utf8.encode('{"model":"m1","max_tokens":10}')),
    );
    final chunks = frames.whereType<JobChunkFrame>().toList();
    expect(chunks, hasLength(3));
    expect(chunks.map((c) => base64.decode(c.dataB64).length).toList(), [
      1000,
      1000,
      500,
    ]);
  });

  group('grant management', () {
    test('add_grant refuses what the owner would not approve', () {
      final r = rig();
      Grant mk(void Function(_G) f) {
        final g = _G(r.guest.key.publicKey);
        f(g);
        return g.build();
      }

      GrantException? refused(Grant g) {
        try {
          r.agent.addGrant(g);
        } on GrantException catch (e) {
          return e;
        }
        return null;
      }

      expect(
        refused(mk((g) => g.ownerId = 'own_2')),
        const GrantException(GrantErrorKind.wrongOwner),
      );
      expect(
        refused(mk((g) => g.guestPublicKey = 'zzz')),
        const GrantException(GrantErrorKind.badGuestKey),
      );
      expect(
        refused(mk((g) => g.scope = g.scope.copyWith(models: ['not-enabled']))),
        const GrantException(GrantErrorKind.scope, ScopeError.modelNotEnabled),
      );
      expect(
        refused(
          mk(
            (g) => g.scope = g.scope.copyWith(
              budget: const GrantBudget(tokens: 0x7fffffffffffffff),
            ),
          ),
        ),
        const GrantException(GrantErrorKind.scope, ScopeError.budgetOverLimit),
      );
      expect(
        refused(mk((g) => g.expiresAt = g.createdAt + 10 * 365 * 86400)),
        const GrantException(GrantErrorKind.scope, ScopeError.ttlOverLimit),
      );
      expect(r.agent.grants(), hasLength(1));
    });

    test('an edit that exceeds the limits is rejected; a narrowed scope applies to the next request', () async {
      final r = rig();
      expect(
        () => r.agent.applyUpdate(
          r.grantId,
          GrantUpdate(scope: baseScope().copyWith(models: ['m1', 'nope'])),
        ),
        throwsA(
          const GrantException(
            GrantErrorKind.scope,
            ScopeError.modelNotEnabled,
          ),
        ),
      );
      expect(
        () => r.agent.applyUpdate('grt_none', const GrantUpdate(paused: true)),
        throwsA(const GrantException(GrantErrorKind.unknown)),
      );
      r.agent.applyUpdate(
        r.grantId,
        GrantUpdate(scope: baseScope().copyWith(requestsPerMinute: 1)),
      );
      expect(await run(r.agent, job(r.grantId, body('m1'))), hasLength(5));
      expect(
        errorOf(await run(r.agent, job(r.grantId, body('m1')))).$2,
        'rate_limited',
      );
    });

    test('state round trips without reservations, keys or tokens', () async {
      final r = rig();
      await run(r.agent, job(r.grantId, body('m1')));
      final state = jsonEncode(r.agent.exportState().toJson());
      expect(state, isNot(contains(fakeKey)));
      expect(state, isNot(contains('agt_')));
      final fresh = rig();
      fresh.agent.importState(AgentState.fromJson(jsonDecode(state)));
      expect(fresh.agent.grants().single.usage.totalTokens, 16);
    });

    test('onChanged tells the owner when to save', () async {
      var n = 0;
      final clock = ManualClock(t0);
      final agent = OwnerAgent(
        config: OwnerAgentConfig(
          ownerId: 'own_1',
          ownerName: 'O',
          models: {'m1': 'prov'},
        ),
        keys: Keys(),
        upstream: FakeUpstream(sseOk()),
        clock: clock,
        onChanged: () => n++,
      );
      final guest = GuestClient('g');
      agent.addGrant(
        Grant(
          grantId: 'grt_1',
          ownerId: 'own_1',
          guestPublicKey: guest.key.publicKey,
          guestFingerprint: 'f',
          guestName: 'g',
          scope: baseScope(),
          createdAt: t0,
          expiresAt: t0 + 3600,
        ),
      );
      await run(agent, job('grt_1', body('m1')));
      expect(n, greaterThanOrEqualTo(2));
    });

    test('stream usage is requested only when configured', () async {
      var r = rigWith(sseOk(), baseScope(), tweak: (c) {});
      final cfg = OwnerAgentConfig(
        ownerId: 'own_1',
        ownerName: 'O',
        models: {'m1': 'prov'},
        requestStreamUsage: true,
      );
      final up = FakeUpstream(sseOk());
      final agent = OwnerAgent(
        config: cfg,
        keys: Keys(),
        upstream: up,
        clock: r.clock,
      );
      agent.importState(r.agent.exportState());
      await run(agent, job(r.grantId, body('m1')));
      final sent = jsonDecode(utf8.decode(up.calls.single.$2));
      expect(sent['stream_options']['include_usage'], true);
      r = rig();
      await run(r.agent, job(r.grantId, body('m1')));
      expect(
        jsonDecode(utf8.decode(r.upstream.calls.single.$2))
            .containsKey('stream_options'),
        isFalse,
      );
    });

    test('a wrong route and method are refused', () async {
      final r = rig();
      var j = job(r.grantId, body('m1'));
      j = JobFrame(
        jobId: j.jobId,
        grantId: j.grantId,
        method: 'POST',
        path: '/v1/embeddings',
        bodyB64: j.bodyB64,
      );
      expect((errorOf(await run(r.agent, j))).$1, 404);
      j = JobFrame(
        jobId: j.jobId,
        grantId: j.grantId,
        method: 'GET',
        path: pathChat,
        bodyB64: j.bodyB64,
      );
      expect((errorOf(await run(r.agent, j))).$1, 404);
      expect(r.clock.now(), t0);
    });
  });

  test('the key never appears in toString of anything the agent holds', () {
    final r = rig();
    final req = UpstreamRequest(
      upstreamId: 'prov',
      model: 'm1',
      body: Uint8List(0),
      stream: true,
      apiKey: SecretString(fakeKey),
      cancel: JobCancelToken(),
    );
    for (final text in [
      req.toString(),
      SecretString(fakeKey).toString(),
      r.agent.toString(),
      '${const GrantException(GrantErrorKind.scope, ScopeError.budgetZero)}',
      const UpstreamError('x').toString(),
    ]) {
      expect(text, isNot(contains(fakeKey)));
      expect(text, isNot(contains('sk-FAKE')));
    }
  });

  group('D21: a grant that ends stops the answer that is running', () {
    int firstChunkTokens() =>
        estimateTokens(body('m1').length) + estimateTokens(2);

    /// A provider that sends the first chunk and then waits.
    Rig slowRig() {
      final script = sseOk()
        ..chunks = [sseOk().chunks.first]
        ..hang = Completer<void>();
      return rigWith(script, baseScope());
    }

    Future<({Future<void> running, List<OwnerFrame> frames, String jobId})>
    startSlow(Rig r) async {
      final j = job(r.grantId, body('m1'));
      final frames = <OwnerFrame>[];
      final running = r.agent.handleJob(j, frames.add);
      for (var i = 0; i < 100 && frames.length < 2; i++) {
        await Future<void>.delayed(const Duration(milliseconds: 10));
      }
      expect(frames.map((f) => f.runtimeType), [JobHeadFrame, JobChunkFrame]);
      return (running: running, frames: frames, jobId: j.jobId);
    }

    test('revoke cuts the provider call, ends with an error and charges the part served', () async {
      final r = slowRig();
      final s = await startSlow(r);
      expect(r.agent.grants().single.usage.inflight, 1);
      r.agent.revoke(r.grantId);
      await s.running.timeout(const Duration(seconds: 5));
      expect(s.frames.last, isA<JobErrorFrame>());
      final e = s.frames.last as JobErrorFrame;
      expect([e.status, e.code], [401, 'grant_revoked']);
      expect(s.frames.whereType<JobEndFrame>(), isEmpty);
      expect(
        r.upstream.tokens.single.isCancelled,
        isTrue,
        reason: 'the provider call is aborted',
      );
      final g = r.agent.grants().single;
      expect([g.usage.inflight, g.usage.usedTokens], [0, firstChunkTokens()]);
      expect(r.agent.runningJobs, 0);
    });

    test(
      'pause cuts the answer and a quick resume does not bring it back',
      () async {
        final r = slowRig();
        final s = await startSlow(r);
        r.agent.applyUpdate(r.grantId, const GrantUpdate(paused: true));
        r.agent.applyUpdate(r.grantId, const GrantUpdate(paused: false));
        r.upstream.script.hang!
            .complete(); // the dead provider call "finishes" now
        await s.running.timeout(const Duration(seconds: 5));
        final e = s.frames.last as JobErrorFrame;
        expect([e.status, e.code], [403, 'grant_paused']);
        expect(s.frames.whereType<JobChunkFrame>(), hasLength(1));
        expect(r.agent.grants().single.usage.usedTokens, firstChunkTokens());
        // a new request after the resume is served
        r.upstream.script = sseOk();
        expect(await run(r.agent, job(r.grantId, body('m1'))), hasLength(5));
      },
    );

    test('expiry cuts the answer without any call from the owner', () async {
      final r = slowRig();
      final s = await startSlow(r);
      r.clock.advance(3601);
      await s.running.timeout(const Duration(seconds: 5));
      expect((s.frames.last as JobErrorFrame).code, 'grant_expired');
      expect(r.agent.grants().single.usage.inflight, 0);
    });

    test(
      'a cancel from the relay stops silently; other grants are not touched',
      () async {
        final r = slowRig();
        final s = await startSlow(r);
        r.agent.cancelJob(s.jobId);
        await s.running.timeout(const Duration(seconds: 5));
        expect(s.frames.last, isA<JobChunkFrame>());
        expect(r.agent.grants().single.usage.usedTokens, firstChunkTokens());

        final guest2 = GuestClient('g2');
        r.agent.addGrant(
          Grant(
            grantId: 'grt_2',
            ownerId: 'own_1',
            guestPublicKey: guest2.key.publicKey,
            guestFingerprint: guest2.key.fingerprintText,
            guestName: 'g2',
            scope: baseScope(),
            createdAt: t0,
            expiresAt: t0 + 3600,
          ),
        );
        r.upstream.script = (sseOk()
          ..chunks = [sseOk().chunks.first]
          ..hang = Completer<void>());
        final s2 = await startSlow(r);
        r.agent.revoke('grt_2');
        expect(r.agent.runningJobs, 1);
        r.upstream.script.hang!.complete();
        await s2.running.timeout(const Duration(seconds: 5));
        expect(s2.frames.last, isA<JobEndFrame>());
      },
    );

    test('a pause before the provider answered gives a plain error and charges nothing', () async {
      final r = rig();
      r.upstream.headGate = Completer<void>();
      final j = job(r.grantId, body('m1'));
      final frames = <OwnerFrame>[];
      final running = r.agent.handleJob(j, frames.add);
      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(r.agent.runningJobs, 1);
      r.agent.applyUpdate(r.grantId, const GrantUpdate(paused: true));
      await running.timeout(const Duration(seconds: 5));
      expect(errorOf(frames), (403, 'grant_paused'));
      final g = r.agent.grants().single;
      expect([g.usage.inflight, g.usage.usedTokens], [0, 0]);
      r.upstream.headGate!.complete();
    });
  });
}

class _G {
  _G(this.guestPublicKey);
  String ownerId = 'own_1';
  String guestPublicKey;
  GrantScope scope = baseScope();
  int createdAt = t0;
  int expiresAt = t0 + 3600;
  Grant build() => Grant(
    grantId: 'grt_x',
    ownerId: ownerId,
    guestPublicKey: guestPublicKey,
    guestFingerprint: 'f',
    guestName: 'g',
    scope: scope,
    createdAt: createdAt,
    expiresAt: expiresAt,
  );
}

class _ThrowingKeys implements KeyLookup {
  @override
  FutureOr<SecretString?> lookup(String upstreamId) =>
      throw StateError('keychain is locked');
}

class _BrokenUpstream implements Upstream {
  @override
  Future<UpstreamResponse> chat(UpstreamRequest req) async {
    Stream<List<int>> body() async* {
      yield utf8.encode(
        'data: {"choices":[{"delta":{"content":"partial"}}]}\n\n',
      );
      throw const UpstreamError('connection reset');
    }

    return UpstreamResponse(
      status: 200,
      contentType: 'text/event-stream',
      body: body(),
    );
  }
}
