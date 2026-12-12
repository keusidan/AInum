// Unit tests of scope, meter, grant, chat and protocol (ports of the Rust unit tests).
import 'dart:convert';

import 'package:arce_ai_base/collab.dart';
import 'package:test/test.dart';

GrantScope scope(int tokens, int? period, int rpm, int conc) => GrantScope(
  models: ['m'],
  budget: GrantBudget(tokens: tokens, periodSecs: period),
  requestsPerMinute: rpm,
  maxConcurrency: conc,
);

UseError? refusal(void Function() f) {
  try {
    f();
  } on UseError catch (e) {
    return e;
  }
  return null;
}

void main() {
  group('scope', () {
    final limits = const ScopeLimits(allowedModels: ['m1', 'm2']);

    test('the approval default is the owner\'s decision and within the default limits', () {
      final s = GrantScope.approvalDefault(['m1']);
      expect(
        [
          s.budget.tokens,
          s.budget.periodSecs,
          s.requestsPerMinute,
          s.maxConcurrency,
          s.allowTools,
          s.models.length,
        ],
        [400000, null, 60, 4, false, 1],
      );
      expect(approvalDefaultPeriodSecs, isNull);
      expect(approvalDefaultTtlSecs, 7 * 86400);
      expect(
        validateScope(
          s,
          approvalDefaultTtlSecs,
          const ScopeLimits(allowedModels: ['m1']),
        ),
        isNull,
      );
    });

    test('conservative scope is valid', () {
      final s = GrantScope.conservative(['m1']);
      expect(validateScope(s, defaultTtlSecs, limits), isNull);
      expect(s.allowTools || s.requireSignature, isFalse);
      expect(s.routes, ['chat']);
    });

    test('reject, never clamp', () {
      final s = GrantScope.conservative(['m1']).copyWith(
        budget: GrantBudget(
          tokens: limits.maxBudgetTokens + 1,
          periodSecs: 100,
        ),
      );
      expect(validateScope(s, 100, limits), ScopeError.budgetOverLimit);
      expect(
        s.budget.tokens,
        limits.maxBudgetTokens + 1,
        reason: 'the scope is untouched',
      );
    });

    test('model checks', () {
      expect(
        validateScope(GrantScope.conservative(['m1', 'zzz']), 100, limits),
        ScopeError.modelNotEnabled,
      );
      expect(
        validateScope(GrantScope.conservative(['m1', 'm1']), 100, limits),
        ScopeError.modelDuplicate,
      );
      expect(
        validateScope(GrantScope.conservative(['m 1']), 100, limits),
        ScopeError.modelInvalid,
      );
      expect(
        validateScope(GrantScope.conservative(['m　']), 100, limits),
        ScopeError.modelInvalid,
      );
      expect(
        validateScope(GrantScope.conservative(['m\u0007']), 100, limits),
        ScopeError.modelInvalid,
      );
      expect(
        validateScope(
          GrantScope.conservative(['x' * 129]),
          100,
          const ScopeLimits(),
        ),
        ScopeError.modelInvalid,
      );
      expect(
        validateScope(
          GrantScope.conservative(['日' * 128]),
          100,
          const ScopeLimits(),
        ),
        isNull,
      );
    });

    test('json defaults and unknown fields', () {
      final s = GrantScope.fromJson(
        jsonDecode(
          '{"models":["a"],"budget":{"tokens":5,"period_secs":null},"requests_per_minute":1,"max_concurrency":1,"x":1}',
        ),
      );
      expect(s.routes, ['chat']);
      expect(s.allowTools || s.requireSignature, isFalse);
      expect(GrantScope.fromJson(jsonDecode(jsonEncode(s.toJson()))), s);
      expect(() => GrantScope.fromJson({'models': 'a'}), throwsFormatException);
      expect(
        () => GrantScope.fromJson({
          'models': ['a'],
          'budget': {'tokens': -1, 'period_secs': null},
          'requests_per_minute': 1,
          'max_concurrency': 1,
        }),
        throwsFormatException,
      );
    });
  });

  group('meter', () {
    test('estimate', () {
      expect(
        [
          estimateTokens(0),
          estimateTokens(1),
          estimateTokens(3),
          estimateTokens(4),
        ],
        [0, 1, 1, 2],
      );
    });

    test('budget is reserved and over budget is refused, not clamped', () {
      final s = scope(1000, null, 100, 10);
      final m = Meter();
      final t1 = m.admit(0, s, 0, 600);
      expect(
        refusal(() => m.admit(0, s, 0, 401)),
        const UseError(UseErrorKind.budgetExceeded),
      );
      final t2 = m.admit(0, s, 0, 400);
      m.finish(1, s, 0, t1, 100);
      m.finish(1, s, 0, t2, 400);
      final v = m.view(2, s, 0);
      expect([v.usedTokens, v.remainingTokens, v.totalRequests], [500, 500, 2]);
      expect(refusal(() => m.admit(2, s, 0, 501)), isNotNull);
      expect(refusal(() => m.admit(2, s, 0, 500)), isNull);
    });

    test('requests per minute use a sliding window', () {
      final s = scope(1000000, null, 2, 10);
      final m = Meter();
      m.admit(100, s, 0, 1);
      m.admit(130, s, 0, 1);
      expect(
        refusal(() => m.admit(159, s, 0, 1)),
        const UseError(UseErrorKind.rateLimited, retryAfterSecs: 1),
      );
      expect(refusal(() => m.admit(160, s, 0, 1)), isNull);
      expect(
        refusal(() => m.admit(161, s, 0, 1)),
        const UseError(UseErrorKind.rateLimited, retryAfterSecs: 29),
      );
    });

    test('concurrency and abort', () {
      final s = scope(1000000, null, 100, 1);
      final m = Meter();
      final t = m.admit(0, s, 0, 1);
      expect(
        refusal(() => m.admit(0, s, 0, 1)),
        const UseError(UseErrorKind.tooManyConcurrent),
      );
      m.abort(t);
      expect(refusal(() => m.admit(0, s, 0, 1)), isNull);
    });

    test('a budget without a period is never reset', () {
      final s = scope(100, null, 100, 10);
      final m = Meter();
      final t = m.admit(1000, s, 1000, 100);
      m.finish(1001, s, 1000, t, 100);
      for (final now in [
        1002,
        1000 + 86400,
        1000 + 7 * 86400,
        1000 + 400 * 86400,
      ]) {
        expect(
          refusal(() => m.admit(now, s, 1000, 1)),
          const UseError(UseErrorKind.budgetExceeded),
        );
        final v = m.view(now, s, 1000);
        expect(
          [v.usedTokens, v.remainingTokens, v.windowEndsAt],
          [100, 0, null],
        );
      }
    });

    test('periodic window resets', () {
      final s = scope(100, 3600, 100, 10);
      final m = Meter();
      final t = m.admit(1000, s, 1000, 100);
      m.finish(1001, s, 1000, t, 100);
      expect(
        refusal(() => m.admit(1002, s, 1000, 1)),
        const UseError(UseErrorKind.budgetExceeded, retryAfterSecs: 3598),
      );
      expect(refusal(() => m.admit(4600, s, 1000, 100)), isNull);
      expect(m.view(4600, s, 1000).windowEndsAt, 8200);
    });

    test('a refused request is not counted and nothing is reserved', () {
      final s = scope(100, null, 100, 1);
      final m = Meter();
      m.admit(0, s, 0, 100);
      expect(refusal(() => m.admit(0, s, 0, 1)), isNotNull);
      expect(m.view(0, s, 0).inflight, 1);
    });

    test('saturating arithmetic: a huge estimate cannot wrap around', () {
      final s = scope(1000, null, 100, 10);
      final m = Meter();
      expect(refusal(() => m.admit(0, s, 0, 0x7fffffffffffffff)), isNotNull);
      m.admit(0, s, 0, 10);
      expect(refusal(() => m.admit(0, s, 0, 0x7fffffffffffffff)), isNotNull);
    });

    test('json round trip drops reservations', () {
      final s = scope(1000, null, 100, 10);
      final m = Meter();
      final t = m.admit(5, s, 0, 100);
      m.finish(6, s, 0, t, 40);
      m.admit(7, s, 0, 100);
      final back = Meter.fromJson(jsonDecode(jsonEncode(m.toJson())));
      final v = back.view(8, s, 0);
      expect([v.totalTokens, v.totalRequests, v.inflight], [40, 1, 0]);
    });
  });

  group('grant', () {
    Grant grant() => Grant(
      grantId: 'grt_1',
      ownerId: 'own_1',
      guestPublicKey: 'k',
      guestFingerprint: 'f',
      guestName: 'g',
      scope: GrantScope.conservative(['m1']),
      createdAt: 100,
      expiresAt: 200,
    );
    UseRequest req(String model, {String route = 'chat', bool tools = false}) =>
        UseRequest(
          model: model,
          route: route,
          usesTools: tools,
          estimatedTokens: 10,
        );

    test('state precedence', () {
      final g = grant();
      expect(g.state(150), GrantState.active);
      g.paused = true;
      expect(g.state(150), GrantState.paused);
      expect(g.state(200), GrantState.expired);
      g.revokedAt = 120;
      expect(g.state(150), GrantState.revoked);
    });

    test('admit checks in order', () {
      final rt = GrantRuntime(grant());
      expect(refusal(() => rt.admit(150, req('m1'))), isNull);
      expect(
        refusal(() => rt.admit(150, req('m2')))!.kind,
        UseErrorKind.modelNotGranted,
      );
      expect(
        refusal(() => rt.admit(150, req('m1', tools: true)))!.kind,
        UseErrorKind.toolsNotAllowed,
      );
      expect(
        refusal(() => rt.admit(150, req('m1', route: 'files')))!.kind,
        UseErrorKind.routeNotGranted,
      );
      expect(
        refusal(() => rt.admit(200, req('m1')))!.kind,
        UseErrorKind.grantExpired,
      );
      rt.grant.paused = true;
      expect(
        refusal(() => rt.admit(150, req('m1')))!.kind,
        UseErrorKind.grantPaused,
      );
      rt.grant.revokedAt = 1;
      expect(
        refusal(() => rt.admit(150, req('m1')))!.kind,
        UseErrorKind.grantRevoked,
      );
    });

    test('use errors carry the protocol codes and statuses', () {
      expect(
        {for (final k in UseErrorKind.values) k.code: k.httpStatus},
        {
          'grant_revoked': 401,
          'grant_expired': 401,
          'grant_paused': 403,
          'model_not_granted': 403,
          'route_not_granted': 403,
          'tools_not_allowed': 403,
          'too_many_concurrent': 429,
          'rate_limited': 429,
          'budget_exceeded': 429,
        },
      );
    });

    test('runtime serialises without reservations', () {
      final rt = GrantRuntime(grant());
      final t = rt.admit(150, req('m1'));
      final back = GrantRuntime.fromJson(jsonDecode(jsonEncode(rt.toJson())));
      expect(back.view(150).inflight, 0);
      rt.finish(151, t, 5);
      expect(rt.view(151).totalTokens, 5);
      expect(back.grant.toJson(), rt.grant.toJson());
    });
  });

  group('chat', () {
    ChatInfo parse(String s) => parseChatRequest(utf8.encode(s));

    test('parses a request', () {
      var i = parse(
        '{"model":"m","stream":true,"max_tokens":50,"n":2,"tools":[{"type":"function"}]}',
      );
      expect(
        [i.model, i.stream, i.usesTools, i.maxTokens, i.choices],
        ['m', true, true, 50, 2],
      );
      i = parse('{"model":"m","tools":[],"functions":null}');
      expect(
        i.usesTools || i.stream || i.maxTokens != null || i.choices != 1,
        isFalse,
      );
      expect(parse('{"model":"m","functions":"x"}').usesTools, isTrue);
      expect(
        () => parse('nope'),
        throwsA(
          isA<ChatParseException>().having(
            (e) => e.error,
            'e',
            ChatParseError.notJson,
          ),
        ),
      );
      expect(
        () => parse('[]'),
        throwsA(
          isA<ChatParseException>().having(
            (e) => e.error,
            'e',
            ChatParseError.notAnObject,
          ),
        ),
      );
      expect(
        () => parse('{"messages":[]}'),
        throwsA(
          isA<ChatParseException>().having(
            (e) => e.error,
            'e',
            ChatParseError.modelMissing,
          ),
        ),
      );
      expect(() => parse('{"model":""}'), throwsA(isA<ChatParseException>()));
      expect(
        () => parseChatRequest([0xff, 0xfe]),
        throwsA(isA<ChatParseException>()),
      );
    });

    test('max_completion_tokens wins; huge numbers do not hide', () {
      expect(
        parse('{"model":"m","max_completion_tokens":7,"max_tokens":9}')
            .maxTokens,
        7,
      );
      final huge = parse('{"model":"m","max_tokens":18446744073709551615}');
      expect(huge.maxTokens, isNotNull);
      expect(estimatedCost(10, huge, 4096), 0x7fffffffffffffff);
      expect(parse('{"model":"m","max_tokens":-5}').maxTokens, isNull);
      expect(parse('{"model":"m","max_tokens":5.5}').maxTokens, isNull);
      expect(parse('{"model":"m","n":0}').choices, 1);
      expect(
        estimatedCost(
          10,
          parse('{"model":"m","max_tokens":4611686018427387904,"n":4}'),
          4096,
        ),
        0x7fffffffffffffff,
      );
    });

    test('cost estimate', () {
      expect(
        estimatedCost(30, parse('{"model":"m","max_tokens":100,"n":2}'), 4096),
        10 + 200,
      );
      expect(estimatedCost(30, parse('{"model":"m"}'), 4096), 10 + 4096);
    });

    test('stream usage reported and split across chunks', () {
      final t = UsageTracker(stream: true);
      const sse =
          'data: {"choices":[{"delta":{"content":"hi"}}]}\n\ndata: {"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3}}\n\ndata: [DONE]\n\n';
      final bytes = utf8.encode(sse);
      for (var i = 0; i < bytes.length; i += 5) {
        t.feed(bytes.sublist(i, i + 5 > bytes.length ? bytes.length : i + 5));
      }
      expect(
        t.finish(1000),
        const TokenUsage(promptTokens: 7, completionTokens: 3),
      );
    });

    test('stream usage estimated without a report (CRLF, multi-byte text)', () {
      var t = UsageTracker(stream: true);
      t.feed(
        utf8.encode(
          'data: {"choices":[{"delta":{"content":"abcdef"}}]}\r\n\r\ndata: {"choices":[{"delta":{"content":"abc"}}]}\n\n',
        ),
      );
      expect(
        t.finish(9),
        const TokenUsage(promptTokens: 3, completionTokens: 3),
      );
      t = UsageTracker(stream: true);
      t.feed(
        utf8.encode('data: {"choices":[{"delta":{"content":"日本語"}}]}\n\n'),
      ); // 9 bytes
      expect(t.finish(0).completionTokens, 3);
    });

    test('a last line without newline and tool call arguments are counted', () {
      final t = UsageTracker(stream: true);
      t.feed(
        utf8.encode(
          'data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"123456"}}]}}]}',
        ),
      );
      expect(t.finish(0).completionTokens, 2);
    });

    test('plain body usage', () {
      var t = UsageTracker(stream: false);
      t.feed(
        utf8.encode(
          '{"choices":[{"message":{"content":"x"}}],"usage":{"prompt_tokens":4,"completion_tokens":5,"total_tokens":9}}',
        ),
      );
      expect(t.finish(0).total, 9);
      t = UsageTracker(stream: false);
      t.feed(utf8.encode('{"choices":[{"message":{"content":"123456"}}]}'));
      expect(
        t.finish(3),
        const TokenUsage(promptTokens: 1, completionTokens: 2),
      );
      t = UsageTracker(stream: false);
      t.feed(utf8.encode('not json at all'));
      expect(t.finish(0).completionTokens, 5);
    });

    test('a very long SSE line is skipped, not buffered', () {
      final t = UsageTracker(stream: true);
      t.feed(List.filled((1 << 20) + 10, 0x61));
      t.feed(
        utf8.encode(
          '\ndata: {"usage":{"prompt_tokens":1,"completion_tokens":2}}\n',
        ),
      );
      expect(t.finish(0).total, 3);
    });
  });

  group('protocol', () {
    test('frames are flat json', () {
      const f = JobFrame(
        jobId: 'j',
        grantId: 'g',
        method: 'POST',
        path: pathChat,
        bodyB64: 'e30=',
      );
      final v = f.toJson();
      expect([v['type'], v['job_id'], v['sig']], ['job', 'j', null]);
      final back = RelayFrame.parse(jsonEncode(v));
      expect(back, isA<JobFrame>());
      final e = JobEndFrame(
        'j',
        const TokenUsage(promptTokens: 1, completionTokens: 2),
      );
      expect(jsonDecode(e.encode())['usage']['completion_tokens'], 2);
      expect(jsonDecode(JobHeadFrame('j', status: 200).encode()), {
        'type': 'job_head',
        'job_id': 'j',
        'status': 200,
        'content_type': null,
      });
      expect(
        jsonDecode(
          JobErrorFrame('j', status: 429, code: 'c', message: 'm').encode(),
        ),
        {
          'type': 'job_error',
          'job_id': 'j',
          'status': 429,
          'code': 'c',
          'message': 'm',
        },
      );
    });

    test('a job frame carries the signature parts', () {
      final back = RelayFrame.parse(
        '{"type":"job","job_id":"j","grant_id":"g","method":"POST","path":"/v1/chat/completions","body_b64":"e30=",'
        '"sig":{"timestamp":5,"nonce":"abcdefghijklmnop","signature":"zzz"},"extra":1}',
      ) as JobFrame;
      expect(
        back.sig,
        const SigParts(
          timestamp: 5,
          nonce: 'abcdefghijklmnop',
          signature: 'zzz',
        ),
      );
    });

    test('unknown frame types are ignored, malformed ones are errors', () {
      expect(RelayFrame.parse('{"type":"from_the_future","x":1}'), isNull);
      expect(
        RelayFrame.parse('{"type":"hello","protocol":1,"owner_id":"o"}'),
        isA<HelloFrame>(),
      );
      expect(
        RelayFrame.parse('{"type":"job_cancel","job_id":"j"}'),
        isA<JobCancelFrame>(),
      );
      expect(
        RelayFrame.parse(
          '{"type":"request_updated","request_id":"r","status":"cancelled"}',
        ),
        isA<RequestUpdatedFrame>(),
      );
      expect(() => RelayFrame.parse('{"type":"job"}'), throwsFormatException);
      expect(() => RelayFrame.parse('nope'), throwsFormatException);
      expect(() => RelayFrame.parse('[]'), throwsFormatException);
    });

    test('request views and statuses parse', () {
      final view = AccessRequestView.fromJson({
        'request_id': 'req_1',
        'status': 'pending',
        'created_at': 1,
        'expires_at': 2,
        'guest_name': 'Bob',
        'guest_fingerprint': '1111-2222-3333-4444',
        'guest_public_key': 'k',
        'note': 'hi',
        'intended_use': 'chat',
        'requested': null,
        'future_field': true,
      });
      expect(
        [view.guestName, view.status, view.requested],
        ['Bob', RequestStatus.pending, null],
      );
      final st = GuestRequestStatus.fromJson({
        'request_id': 'req_1',
        'status': 'approved',
        'grant': null,
        'token': 'agt_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',
        'token_state': 'issued',
      });
      expect(st.tokenState, TokenState.issued);
      expect(
        st.toString(),
        isNot(contains('agt_')),
        reason: 'the token is never printed',
      );
      expect(
        () =>
            GuestRequestStatus.fromJson({'request_id': 'r', 'status': 'weird'}),
        throwsFormatException,
      );
    });

    test('decision, update and create bodies', () {
      expect(const Decision(DecisionKind.deny).toJson(), {'decision': 'deny'});
      final d = Decision(
        DecisionKind.approve,
        scope: GrantScope.conservative(['m']),
        ttlSecs: 60,
      ).toJson();
      expect([d['decision'], d['ttl_secs']], ['approve', 60]);
      expect(const GrantUpdate(paused: true).toJson(), {'paused': true});
      expect(errorJson('c', 'm'), {
        'error': {'message': 'm', 'type': 'ainum_error', 'code': 'c'},
      });
    });

    test('grant view round trip and conversion to a grant', () {
      final rt = GrantRuntime(
        Grant(
          grantId: 'grt_1',
          ownerId: 'own_1',
          guestPublicKey: 'k',
          guestFingerprint: 'f',
          guestName: 'g',
          scope: GrantScope.conservative(['m1']),
          createdAt: 100,
          expiresAt: 200,
          paused: true,
        ),
      );
      final view = GrantView.build(rt, 'Owner', 150);
      expect(view.state, GrantState.paused);
      final back = GrantView.fromJson(jsonDecode(jsonEncode(view.toJson())));
      expect(back.toJson(), view.toJson());
      final g = back.toGrant();
      expect([g.grantId, g.paused, g.revokedAt], ['grt_1', true, null]);
    });
  });
}
