// The golden vectors of spec/collab/vectors/*.json against the Dart implementation.
// Every `expect` of every vector must be reproduced byte for byte.
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai_base/collab.dart';
import 'package:test/test.dart';

Map<String, dynamic> load(String name) {
  final f = File('../spec/collab/vectors/$name');
  if (!f.existsSync()) {
    fail(
      'vector file not found: ${f.absolute.path} (run the tests from dart/)',
    );
  }
  return jsonDecode(f.readAsStringSync()) as Map<String, dynamic>;
}

List<int> hex32(String h) => hexDecode(h)!;

void main() {
  test('token vectors', () {
    final v = load('tokens.json');
    for (final t in v['tokens'] as List) {
      final token = tokenFromBytes(hex32(t['bytes_hex']));
      expect(token, t['token'], reason: t['name']);
      expect(tokenHash(token), t['hash'], reason: t['name']);
    }
    for (final c in v['looks_like_token'] as List) {
      expect(looksLikeToken(c['text']), c['expect'], reason: c['text']);
    }
    for (final c in v['pairing_codes'] as List) {
      expect(normalizePairingCode(c['code']), c['normalized']);
      expect(pairingCodeHash(c['owner_id'], c['code']), c['hash']);
    }
    for (final f in v['fingerprints'] as List) {
      final kp = KeyPair.fromSeed(hex32(f['seed_hex']));
      expect(kp.publicKey, f['public_key']);
      expect(fingerprint(kp.publicKey), f['fingerprint']);
    }
    for (final r in v['redaction'] as List) {
      expect(redactTokens(r['input']), r['output']);
    }
  });

  group('signature vectors', () {
    final v = load('signature.json');
    final kp = KeyPair.fromSeed(hex32(v['seed_hex']));
    final pk = v['public_key'] as String;
    final cases = (v['cases'] as List).cast<Map<String, dynamic>>();
    final byName = {for (final c in cases) c['name'] as String: c};

    test('key and signed cases', () {
      expect(kp.publicKey, pk);
      for (final c in cases) {
        final body = utf8.encode(c['body_utf8']);
        expect(sha256Hex(body), c['body_sha256']);
        final base = signatureBase(
          c['subject'],
          c['method'],
          c['target'],
          c['timestamp'],
          c['nonce'],
          body,
        );
        expect(base, c['base_string'], reason: c['name']);
        expect(kp.sign(utf8.encode(base!)), c['signature'], reason: c['name']);
      }
    });

    String run(
      Map<String, dynamic> base,
      Map<String, dynamic> over,
      int now,
      ReplayGuard guard,
    ) {
      dynamic pick(String k) => over[k] ?? base[k];
      final parts = SigParts(
        timestamp: base['timestamp'],
        nonce: pick('nonce'),
        signature: pick('signature'),
      );
      final req = RequestRef(
        subject: pick('subject'),
        method: pick('method'),
        target: pick('target'),
        body: utf8.encode(pick('body_utf8')),
      );
      return guard.verify(now, pk, req, parts)?.code ?? 'ok';
    }

    test('negative cases', () {
      for (final n in (v['negative'] as List).cast<Map<String, dynamic>>()) {
        final guard = ReplayGuard(n['skew_secs']);
        final got = run(
          byName[n['use']]!,
          (n['override'] as Map).cast<String, dynamic>(),
          n['now'],
          guard,
        );
        expect(got, n['expect'], reason: n['name']);
      }
    });

    test('replay', () {
      final r = v['replay'] as Map<String, dynamic>;
      final guard = ReplayGuard(r['skew_secs']);
      for (final e in r['expect'] as List) {
        expect(run(byName[r['use']]!, {}, r['now'], guard), e);
      }
    });
  });

  test('scope validation vectors', () {
    final v = load('scope_validation.json');
    final limits = ScopeLimits.fromJson(v['limits']);
    for (final c in (v['cases'] as List).cast<Map<String, dynamic>>()) {
      final s = GrantScope.fromJson(c['scope']);
      final got = validateScope(s, c['ttl_secs'], limits)?.code ?? 'ok';
      expect(got, c['expect'], reason: c['name']);
    }
  });

  test('metering vectors', () {
    final v = load('metering.json');
    for (final e in v['estimate_tokens'] as List) {
      expect(estimateTokens(e['bytes']), e['tokens']);
    }
    for (final c in v['request_cost'] as List) {
      final info = parseChatRequest(utf8.encode(jsonEncode(c['request'])));
      expect(
        estimatedCost(c['body_len'], info, c['assumed_max_tokens']),
        c['cost'],
      );
    }
    for (final s in (v['scenarios'] as List).cast<Map<String, dynamic>>()) {
      final name = s['name'];
      final scope = GrantScope.fromJson(s['scope']);
      final created = s['created_at'] as int;
      final meter = Meter();
      final tickets = <String, Ticket>{};
      for (final st in (s['steps'] as List).cast<Map<String, dynamic>>()) {
        switch (st['op']) {
          case 'admit':
            String code = 'ok';
            int? retry;
            Ticket? t;
            try {
              t = meter.admit(st['now'], scope, created, st['estimate']);
            } on UseError catch (e) {
              code = e.code;
              retry = e.retryAfterSecs;
            }
            expect(code, st['expect'], reason: '$name: $st');
            if (code != 'ok') {
              expect(retry, st['retry_after_secs'], reason: '$name: $st');
            }
            if (t != null && st['ticket'] != null) tickets[st['ticket']] = t;
          case 'finish':
            meter.finish(
              st['now'],
              scope,
              created,
              tickets[st['ticket']]!,
              st['actual'],
            );
          case 'abort':
            meter.abort(tickets[st['ticket']]!);
          case 'view':
            expect(
              meter.view(st['now'], scope, created).toJson(),
              st['expect'],
              reason: '$name: $st',
            );
          default:
            fail('unknown op ${st['op']}');
        }
      }
    }
  });

  test('chat vectors', () {
    final v = load('chat.json');
    for (final r in (v['requests'] as List).cast<Map<String, dynamic>>()) {
      final body = utf8.encode(r['body']);
      if (r.containsKey('error')) {
        expect(
          () => parseChatRequest(body),
          throwsA(
            isA<ChatParseException>().having((e) => e.code, 'code', r['error']),
          ),
          reason: r['name'],
        );
      } else {
        final info = parseChatRequest(body);
        final e = r['expect'] as Map<String, dynamic>;
        expect(info.model, e['model']);
        expect(info.stream, e['stream']);
        expect(info.usesTools, e['uses_tools']);
        expect(info.maxTokens, e['max_tokens']);
        expect(info.choices, e['choices']);
      }
    }
    for (final r in (v['responses'] as List).cast<Map<String, dynamic>>()) {
      final t = UsageTracker(stream: r['stream']);
      t.feed(utf8.encode(r['response']));
      final u = t.finish(r['prompt_bytes']);
      expect(
        [u.promptTokens, u.completionTokens],
        [r['usage']['prompt_tokens'], r['usage']['completion_tokens']],
        reason: r['name'],
      );
    }
  });
}
