import 'dart:convert';

import 'package:arce_ai_base/collab.dart';
import 'package:test/test.dart';

SigParts partsOf(SignedRequest r) => SigParts(
  timestamp: int.parse(r.header(headerTimestamp)!),
  nonce: r.header(headerNonce)!,
  signature: r.header(headerSignature)!,
);

SigError? verifyAs(SignedRequest r, String publicKey, String subject) =>
    verifyRequest(publicKey, subject, r.method, r.target, partsOf(r), r.body);

void main() {
  final clock = ManualClock(1800000000);

  test('owner registration proves possession of the key', () {
    final key = KeyPair.generate();
    final r = OwnerClient.register(
      key,
      clock,
      'Alice',
      registrationCode: 'letmein',
    );
    expect([r.method, r.target], ['POST', '/v1/collab/owners']);
    expect(r.header(headerRegistration), 'letmein');
    expect(jsonDecode(utf8.decode(r.body)), {
      'public_key': key.publicKey,
      'display_name': 'Alice',
    });
    expect(verifyAs(r, key.publicKey, 'register:${key.publicKey}'), isNull);
    expect(verifyAs(r, key.publicKey, 'owner:x'), SigError.mismatch);
    expect(
      OwnerClient.register(key, clock, 'A').header(headerRegistration),
      isNull,
    );
  });

  test(
    'every owner call names the owner and is signed with subject owner:<id>',
    () {
      final key = KeyPair.generate();
      final c = OwnerClient(key, 'own_abc');
      final calls = <String, SignedRequest>{
        'socket': c.socket(clock),
        'requests': c.listRequests(clock),
        'decide': c.decide(clock, 'req_1', const Decision(DecisionKind.deny)),
        'grants': c.listGrants(clock),
        'update': c.updateGrant(
          clock,
          'grt_1',
          const GrantUpdate(paused: true),
        ),
        'revoke': c.revokeGrant(clock, 'grt_1'),
        'usage': c.usage(clock, 'grt_1', 20),
        'rotate': c.rotatePairingCode(clock),
        'deregister': c.deregister(clock),
      };
      expect(calls['socket']!.target, '/v1/collab/owner/ws');
      expect(
        calls['decide']!.target,
        '/v1/collab/owner/requests/req_1/decision',
      );
      expect(
        calls['usage']!.target,
        '/v1/collab/owner/grants/grt_1/usage?limit=20',
      );
      expect(calls['deregister']!.method, 'DELETE');
      for (final MapEntry(key: name, value: r) in calls.entries) {
        expect(r.header(headerOwner), 'own_abc', reason: name);
        expect(
          verifyAs(r, key.publicKey, 'owner:own_abc'),
          isNull,
          reason: name,
        );
        expect(partsOf(r).timestamp, clock.now());
      }
      expect(calls['socket']!.header('Content-Type'), isNull);
      expect(calls['revoke']!.header('Content-Type'), 'application/json');
      // two calls never share a nonce
      expect(
        partsOf(c.listGrants(clock)).nonce,
        isNot(partsOf(c.listGrants(clock)).nonce),
      );
    },
  );

  test(
    'a guest access request is not signed and carries the pairing code and key',
    () {
      final g = GuestClient('Bob');
      final r = g.accessRequest(
        'own_1',
        'ABCDE-FGHJK',
        note: 'hi',
        intendedUse: 'chat',
      );
      expect(r.target, '/v1/collab/owners/own_1/requests');
      expect(r.header(headerSignature), isNull);
      final body = jsonDecode(utf8.decode(r.body)) as Map;
      expect(body['guest_public_key'], g.key.publicKey);
      expect(body['pairing_code'], 'ABCDE-FGHJK');
      expect(body.containsKey('requested'), isFalse);
      final withScope = g.accessRequest(
        'own_1',
        'x',
        requested: GrantScope.conservative(['m']),
      );
      expect(
        (jsonDecode(utf8.decode(withScope.body)) as Map)['requested']['models'],
        ['m'],
      );
    },
  );

  test(
    'poll and cancel are signed with subject request:<id> by the guest key',
    () {
      final g = GuestClient('Bob');
      final poll = g.pollStatus(clock, 'req_9');
      final cancel = g.cancelRequest(clock, 'req_9');
      expect([poll.method, poll.target], ['GET', '/v1/collab/requests/req_9']);
      expect(cancel.method, 'DELETE');
      expect(verifyAs(poll, g.key.publicKey, 'request:req_9'), isNull);
      expect(verifyAs(cancel, g.key.publicKey, 'request:req_9'), isNull);
      expect(
        verifyAs(poll, g.key.publicKey, 'request:req_8'),
        SigError.mismatch,
      );
    },
  );

  test('chat and models headers sign the exact body', () {
    final g = GuestClient('Bob');
    final body = utf8.encode('{"model":"m"}');
    final h = g.chatHeaders(clock, 'grt_1', body);
    final parts = SigParts(
      timestamp: int.parse(h.firstWhere((e) => e.$1 == headerTimestamp).$2),
      nonce: h.firstWhere((e) => e.$1 == headerNonce).$2,
      signature: h.firstWhere((e) => e.$1 == headerSignature).$2,
    );
    expect(
      verifyRequest(
        g.key.publicKey,
        'grant:grt_1',
        'POST',
        pathChat,
        parts,
        body,
      ),
      isNull,
    );
    expect(
      verifyRequest(
        g.key.publicKey,
        'grant:grt_1',
        'POST',
        pathChat,
        parts,
        utf8.encode('{"model":"n"}'),
      ),
      SigError.mismatch,
    );
    expect(g.modelsHeaders(clock, 'grt_1'), hasLength(3));
    expect(bearerHeader('agt_x'), ('Authorization', 'Bearer agt_x'));
  });

  test('a SignedRequest does not print its headers', () {
    final r = GuestClient('B').pollStatus(clock, 'req_1');
    expect(r.toString(), isNot(contains(r.header(headerSignature)!)));
  });

  test('invites', () {
    final inv = Invite(
      relayUrl: Uri.parse('https://relay.example.com'),
      ownerId: 'own_0123456789abcdef01234567',
      pairingCode: 'ABCDEFGHJK',
    );
    final text = inv.toText();
    final back = Invite.parse(text)!;
    expect(
      [back.relayUrl.toString(), back.ownerId, back.pairingCode],
      ['https://relay.example.com', inv.ownerId, 'ABCDEFGHJK'],
    );
    expect(text, contains('ABCDE-FGHJK'));
    expect(Invite.parse(' $text ')!.ownerId, inv.ownerId);
    expect(Invite.parse('https://relay.example.com'), isNull);
    expect(
      Invite.parse(
        'ainum-collab://invite?relay=ftp://x&owner=${inv.ownerId}&code=ABCDEFGHJK',
      ),
      isNull,
    );
    expect(
      Invite.parse(
        'ainum-collab://invite?relay=https://r&owner=bad&code=ABCDEFGHJK',
      ),
      isNull,
    );
    expect(
      Invite.parse(
        'ainum-collab://invite?relay=https://r&owner=${inv.ownerId}&code=ABC0O',
      ),
      isNull,
    );
  });

  test('error classification for the guest', () {
    expect(
      classifyGuestError(401, 'grant_revoked'),
      GuestErrorKind.tokenInvalid,
    );
    expect(classifyGuestError(403, 'grant_paused'), GuestErrorKind.paused);
    expect(
      classifyGuestError(403, 'model_not_granted'),
      GuestErrorKind.refused,
    );
    expect(
      classifyGuestError(429, 'budget_exceeded'),
      GuestErrorKind.retryLater,
    );
    expect(
      classifyGuestError(503, 'owner_unavailable'),
      GuestErrorKind.ownerOffline,
    );
    expect(classifyGuestError(500, 'x'), GuestErrorKind.other);
    final resp = RelayResponse(
      429,
      const {'retry-after': '12'},
      utf8.encode(
        '{"error":{"message":"slow down Bearer agt_AAAAAAAAAAAAAAAAAAAAAA","type":"ainum_error","code":"rate_limited"}}',
      ) as dynamic,
    );
    final e = resp.toError();
    expect(
      [e.status, e.code, e.retryAfterSecs, e.kind],
      [429, 'rate_limited', 12, GuestErrorKind.retryLater],
    );
    expect(
      e.message,
      isNot(contains('AAAAAAAAAAAAAAAAAAAAAA')),
      reason: 'tokens are scrubbed from error texts',
    );
  });
}
