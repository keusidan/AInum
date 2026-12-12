import 'dart:convert';
import 'dart:math';
import 'dart:typed_data';

import 'package:arce_ai_base/collab.dart';
import 'package:pinenacl/ed25519.dart' as nacl;
import 'package:test/test.dart';

void main() {
  test('token shape and hash', () {
    final t = newToken();
    expect(looksLikeToken(t), isTrue, reason: t);
    expect(t.length, 47);
    expect(tokenHash(t).length, 64);
    expect(newToken(), isNot(t));
    expect(looksLikeToken('agt_short'), isFalse);
    expect(looksLikeToken(t.replaceFirst('agt_', 'xxx_')), isFalse);
  });

  test('random bytes come from a secure source and differ', () {
    final a = randomBytes(32);
    final b = randomBytes(32);
    expect(a.length, 32);
    expect(a, isNot(b));
    // an injected source is honoured (tests)
    expect(randomBytes(4, Random(1)), randomBytes(4, Random(1)));
  });

  test('redaction removes tokens and bearer values', () {
    final t = newToken();
    final r = redactTokens(
      'GET /v1/models Authorization: Bearer $t token=$t end',
    );
    expect(r.contains(t.substring(4)), isFalse, reason: r);
    expect(r, contains('Bearer [redacted]'));
    expect(r.endsWith(' end'), isTrue);
    expect(redactTokens('日本語 agt_ ok'), '日本語 agt_ ok');
    expect(redactTokens('絵文字 😀 agt_AAAAAAAAAAAA'), '絵文字 😀 agt_[redacted]');
  });

  test('pairing code round trip', () {
    final c = newPairingCode();
    expect(c.length, 11);
    expect(normalizePairingCode(c.toLowerCase()), normalizePairingCode(c));
    expect(
      pairingCodeHash('own_a', c),
      pairingCodeHash('own_a', c.replaceAll('-', ' ')),
    );
    expect(pairingCodeHash('own_a', c), isNot(pairingCodeHash('own_b', c)));
    expect(
      c.replaceAll('-', '').split('').every(pairingAlphabet.contains),
      isTrue,
    );
  });

  test('ids', () {
    final id = newCollabId('grt_');
    expect(RegExp(r'^grt_[0-9a-f]{24}$').hasMatch(id), isTrue, reason: id);
    expect(newCollabId('grt_'), isNot(id));
  });

  test('base64url is strict', () {
    expect(b64urlEncode([251, 255]), '-_8');
    expect(b64urlDecode('-_8'), [251, 255]);
    expect(b64urlDecode('-_8='), isNull, reason: 'padding');
    expect(b64urlDecode('+/8'), isNull, reason: 'standard alphabet');
    expect(b64urlDecode('AB'), isNull, reason: 'non-zero trailing bits');
    expect(b64urlDecode('A'), isNull, reason: 'impossible length');
    expect(b64urlDecode('!!!'), isNull);
    expect(b64urlDecode(''), <int>[]);
  });

  test('sign, verify and tamper', () {
    final kp = KeyPair.generate();
    final p = signRequest(
      kp,
      'grant:g1',
      'post',
      '/v1/chat/completions',
      1000,
      newNonce(),
      utf8.encode('{}'),
    );
    SigError? check(
      String key,
      String subject,
      String target,
      List<int> body,
    ) => verifyRequest(key, subject, 'POST', target, p, body);
    expect(
      check(
        kp.publicKey,
        'grant:g1',
        '/v1/chat/completions',
        utf8.encode('{}'),
      ),
      isNull,
    );
    expect(
      check(
        kp.publicKey,
        'grant:g1',
        '/v1/chat/completions',
        utf8.encode('{ }'),
      ),
      SigError.mismatch,
    );
    expect(
      check(
        kp.publicKey,
        'grant:g2',
        '/v1/chat/completions',
        utf8.encode('{}'),
      ),
      SigError.mismatch,
    );
    expect(
      check(kp.publicKey, 'grant:g1', '/v1/models', utf8.encode('{}')),
      SigError.mismatch,
    );
    expect(
      check(
        KeyPair.generate().publicKey,
        'grant:g1',
        '/v1/chat/completions',
        utf8.encode('{}'),
      ),
      SigError.mismatch,
    );
    expect(
      check('not a key', 'grant:g1', '/v1/chat/completions', utf8.encode('{}')),
      SigError.badKey,
    );
  });

  test('line breaks in signed fields are refused', () {
    expect(signatureBase('a\nb', 'GET', '/', 1, 'n', const []), isNull);
    expect(signatureBase('a', 'GET', '/\nx', 1, 'n', const []), isNull);
    expect(signatureBase('a', 'GET', '/', 1, 'n\r', const []), isNull);
    final kp = KeyPair.generate();
    expect(
      () => signRequest(kp, 'a\nb', 'GET', '/', 1, 'n', const []),
      throwsArgumentError,
    );
  });

  group('replay guard', () {
    final kp = KeyPair.generate();
    RequestRef ref([String target = '/x']) => RequestRef(
      subject: 'owner:o',
      method: 'GET',
      target: target,
      body: const [],
    );

    test('window and nonce', () {
      final g = ReplayGuard(300);
      final p = signRequest(
        kp,
        'owner:o',
        'GET',
        '/x',
        10000,
        newNonce(),
        const [],
      );
      expect(g.verify(10000, kp.publicKey, ref(), p), isNull);
      expect(g.verify(10001, kp.publicKey, ref(), p), SigError.nonceReused);
      final old = signRequest(
        kp,
        'owner:o',
        'GET',
        '/x',
        10000,
        newNonce(),
        const [],
      );
      expect(g.verify(10301, kp.publicKey, ref(), old), SigError.timestampSkew);
      final future = signRequest(
        kp,
        'owner:o',
        'GET',
        '/x',
        10400,
        newNonce(),
        const [],
      );
      expect(
        g.verify(10000, kp.publicKey, ref(), future),
        SigError.timestampSkew,
      );
      // a forged request does not poison the cache
      final good = signRequest(
        kp,
        'owner:o',
        'GET',
        '/x',
        10000,
        'AAAAAAAAAAAAAAAAAAAAAA',
        const [],
      );
      final forged = SigParts(
        timestamp: good.timestamp,
        nonce: good.nonce,
        signature: kp.sign(utf8.encode('other')),
      );
      expect(g.verify(10000, kp.publicKey, ref(), forged), SigError.mismatch);
      expect(g.length, 1);
      // the real one with the same nonce still works afterwards
      expect(g.verify(10000, kp.publicKey, ref(), good), isNull);
      // bad nonce shape
      final short = signRequest(
        kp,
        'owner:o',
        'GET',
        '/x',
        10000,
        'abc',
        const [],
      );
      expect(
        g.verify(10000, kp.publicKey, ref(), short),
        SigError.nonceInvalid,
      );
    });

    test('nonces are per subject', () {
      final g = ReplayGuard(300);
      final nonce = newNonce();
      for (final subject in ['owner:a', 'owner:b']) {
        final p = signRequest(kp, subject, 'GET', '/x', 100, nonce, const []);
        expect(
          g.verify(
            100,
            kp.publicKey,
            RequestRef(
              subject: subject,
              method: 'GET',
              target: '/x',
              body: const [],
            ),
            p,
          ),
          isNull,
        );
      }
    });

    test('old nonces are pruned', () {
      final g = ReplayGuard(10);
      for (var i = 0; i < 5; i++) {
        final p = signRequest(
          kp,
          's',
          'GET',
          '/',
          100 + i,
          newNonce(),
          const [],
        );
        g.verify(
          100 + i,
          kp.publicKey,
          const RequestRef(subject: 's', method: 'GET', target: '/', body: []),
          p,
        );
      }
      expect(g.length, 5);
      final p = signRequest(kp, 's', 'GET', '/', 200, newNonce(), const []);
      g.verify(
        200,
        kp.publicKey,
        const RequestRef(subject: 's', method: 'GET', target: '/', body: []),
        p,
      );
      expect(g.length, 1);
    });
  });

  test('fingerprint format', () {
    final kp = KeyPair.fromSeed(List.filled(32, 7));
    final fp = kp.fingerprintText;
    expect(fp.length, 19);
    expect('-'.allMatches(fp).length, 3);
    expect(fingerprint('not a key'), isNull);
    expect(fingerprint(b64urlEncode(Uint8List(31))), isNull);
  });

  test('constant time equality', () {
    expect(constantTimeEq([1, 2, 3], [1, 2, 3]), isTrue);
    expect(constantTimeEq([1, 2, 3], [1, 2, 4]), isFalse);
    expect(constantTimeEq([1, 2, 3], [1, 2]), isFalse);
  });

  test('a key pair never prints its seed', () {
    final kp = KeyPair.generate();
    expect(kp.toString(), isNot(contains(kp.seed)));
    expect(KeyPair.fromSeedB64(kp.seed)!.publicKey, kp.publicKey);
    expect(KeyPair.fromSeedB64('short'), isNull);
    expect(() => KeyPair.fromSeed([1, 2, 3]), throwsArgumentError);
  });

  group('strict Ed25519', () {
    final seed = Uint8List.fromList(List.generate(32, (i) => i));
    final kp = KeyPair.fromSeed(seed);
    final pub = b64urlDecode(kp.publicKey)!;
    final msg = utf8.encode('message');
    final sig = b64urlDecode(kp.sign(msg))!;

    test('a good signature verifies, a changed message does not', () {
      expect(Ed25519Strict.verify(pub, msg, sig), isTrue);
      expect(Ed25519Strict.verify(pub, utf8.encode('messagf'), sig), isFalse);
      final flipped = Uint8List.fromList(sig)..[0] ^= 1;
      expect(Ed25519Strict.verify(pub, msg, flipped), isFalse);
    });

    test('S + L (malleable encoding) is rejected', () {
      final l =
          (BigInt.one << 252) +
          BigInt.parse('27742317777372353535851937790883648493');
      var s = BigInt.zero;
      for (var i = 63; i >= 32; i--) {
        s = (s << 8) | BigInt.from(sig[i]);
      }
      var s2 = s + l;
      final bad = Uint8List.fromList(sig);
      for (var i = 32; i < 64; i++) {
        bad[i] = (s2 & BigInt.from(255)).toInt();
        s2 >>= 8;
      }
      // the plain TweetNaCl equation accepts the malleated signature ...
      final plain = nacl.VerifyKey(Uint8List.fromList(pub)).verify(
        signature: nacl.Signature(bad),
        message: Uint8List.fromList(msg),
      );
      expect(plain, isTrue, reason: 'the library alone would accept it');
      // ... the strict layer does not
      expect(Ed25519Strict.verify(pub, msg, bad), isFalse);
      expect(
        verifySignature(kp.publicKey, msg, b64urlEncode(bad)),
        SigError.mismatch,
      );
    });

    test(
      'a public key of small order is refused (a forgery for every message)',
      () {
        final identity = Uint8List(32)..[0] = 1; // y = 1, the neutral element
        final forged = Uint8List(64)..[0] = 1; // R = identity, S = 0
        // the plain equation accepts it for ANY message ...
        expect(
          nacl.VerifyKey(identity).verify(
            signature: nacl.Signature(forged),
            message: Uint8List.fromList(msg),
          ),
          isTrue,
        );
        // ... the strict layer does not (the key is a point on the curve, but nothing signed by it is accepted)
        expect(Ed25519Strict.verify(identity, msg, forged), isFalse);
        expect(
          verifySignature(b64urlEncode(identity), msg, b64urlEncode(forged)),
          SigError.mismatch,
        );
      },
    );

    test('small-order points are recognised and normal ones are not', () {
      // order 2: y = -1; order 4: y = 0
      final order2 = Uint8List.fromList([0xec, ...List.filled(30, 0xff), 0x7f]);
      final order4 = Uint8List(32);
      for (final enc in [order2, order4]) {
        final pt = Ed25519Strict.decompress(enc)!;
        expect(Ed25519Strict.isSmallOrder(pt), isTrue);
      }
      expect(
        Ed25519Strict.isSmallOrder(Ed25519Strict.decompress(pub)!),
        isFalse,
      );
    });

    test('non-canonical and off-curve keys are refused', () {
      // y = p (not reduced)
      final nonCanonical = Uint8List.fromList([
        0xed,
        ...List.filled(30, 0xff),
        0x7f,
      ]);
      expect(Ed25519Strict.decompress(nonCanonical), isNull);
      // x = 0 with the sign bit set
      final negZero = Uint8List(32)
        ..[0] = 1
        ..[31] = 0x80;
      expect(Ed25519Strict.decompress(negZero), isNull);
      // among small y values some are on the curve and some are not
      final results = [
        for (var y = 2; y < 40; y++)
          Ed25519Strict.isValidPublicKey(Uint8List(32)..[0] = y),
      ];
      expect(results, contains(true));
      expect(results, contains(false));
      expect(parsePublicKey(b64urlEncode(Uint8List(31))), isNull);
      expect(Ed25519Strict.verify(Uint8List(32), msg, sig), isFalse);
      expect(Ed25519Strict.verify(pub, msg, Uint8List(63)), isFalse);
    });
  });
}
