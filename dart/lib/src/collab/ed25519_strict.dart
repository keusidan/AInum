import 'dart:typed_data';

import 'package:pinenacl/ed25519.dart' as nacl;

/// Strict Ed25519 verification (RFC 8032) on top of the plain verification equation of `pinenacl`.
///
/// `pinenacl` is a port of TweetNaCl: it checks `[S]B = R + [h]A` and compares the re-encoded `R` with the
/// bytes of the signature, but it does not reject `S >= L` (so `S + L` would verify: signature malleability),
/// nor keys or `R` values of small order. The protocol requires strict verification (spec section 4), so this
/// class adds, before the equation is evaluated:
///
/// * `S < L` (no malleable signature),
/// * the public key and `R` are canonical encodings of points on the curve,
/// * neither the public key nor `R` has small order (checked by multiplying by the cofactor 8 with
///   arithmetic on the curve, not by a list of constants).
///
/// Security property: a signature that verifies here was produced by the holder of the matching seed and has
/// exactly one valid encoding.
abstract final class Ed25519Strict {
  static final BigInt _p = (BigInt.one << 255) - BigInt.from(19);
  static final BigInt _l =
      (BigInt.one << 252) +
      BigInt.parse('27742317777372353535851937790883648493');
  static final BigInt _d =
      (-BigInt.from(121665) * _inv(BigInt.from(121666))) % _p;
  // sqrt(-1) mod p = 2^((p-1)/4)
  static final BigInt _sqrtM1 = BigInt.two.modPow((_p - BigInt.one) >> 2, _p);

  static BigInt _inv(BigInt a) => a.modPow(_p - BigInt.two, _p);

  static BigInt _le(List<int> bytes) {
    var v = BigInt.zero;
    for (var i = bytes.length - 1; i >= 0; i--) {
      v = (v << 8) | BigInt.from(bytes[i]);
    }
    return v;
  }

  /// Decodes a 32-byte point encoding into affine `(x, y)`; null when the encoding is not canonical or not
  /// on the curve.
  static (BigInt, BigInt)? decompress(List<int> bytes) {
    if (bytes.length != 32) return null;
    final sign = (bytes[31] >> 7) & 1;
    final yBytes = Uint8List.fromList(bytes)..[31] &= 0x7f;
    final y = _le(yBytes);
    if (y >= _p) return null; // not canonical
    final y2 = (y * y) % _p;
    final u = (y2 - BigInt.one) % _p;
    final v = (_d * y2 + BigInt.one) % _p;
    if (v == BigInt.zero) return null;
    final x2 = (u * _inv(v)) % _p;
    var x = x2.modPow((_p + BigInt.from(3)) >> 3, _p);
    if ((x * x) % _p != x2) x = (x * _sqrtM1) % _p;
    if ((x * x) % _p != x2) return null; // not on the curve
    if (x == BigInt.zero && sign == 1) return null;
    if ((x.isOdd ? 1 : 0) != sign) x = (_p - x) % _p;
    return (x, y);
  }

  static (BigInt, BigInt) _double((BigInt, BigInt) a) {
    final (x, y) = a;
    final xy = (x * y) % _p;
    final dxxyy = (_d * xy * xy) % _p;
    final x3 = (BigInt.two * xy * _inv((BigInt.one + dxxyy) % _p)) % _p;
    final y3 = ((y * y + x * x) * _inv((BigInt.one - dxxyy) % _p)) % _p;
    return (x3, y3);
  }

  /// Whether the point has order 1, 2, 4 or 8 (a multiple of 8 is the neutral element).
  static bool isSmallOrder((BigInt, BigInt) point) {
    var q = point;
    for (var i = 0; i < 3; i++) {
      q = _double(q);
    }
    return q.$1 == BigInt.zero && q.$2 == BigInt.one;
  }

  /// Whether [publicKey] is a valid public key: a canonical encoding of a point on the curve.
  static bool isValidPublicKey(List<int> publicKey) =>
      decompress(publicKey) != null;

  /// Strict verification of [signature] (64 bytes) over [message] with [publicKey] (32 bytes).
  static bool verify(
    List<int> publicKey,
    List<int> message,
    List<int> signature,
  ) {
    if (publicKey.length != 32 || signature.length != 64) return false;
    final a = decompress(publicKey);
    if (a == null || isSmallOrder(a)) return false;
    final r = decompress(signature.sublist(0, 32));
    if (r == null || isSmallOrder(r)) return false;
    if (_le(signature.sublist(32)) >= _l) return false;
    try {
      return nacl.VerifyKey(Uint8List.fromList(publicKey)).verify(
        signature: nacl.Signature(Uint8List.fromList(signature)),
        message: Uint8List.fromList(message),
      );
    } on Object {
      return false;
    }
  }

  /// The public key of an Ed25519 [seed] (32 bytes).
  static Uint8List publicKeyOf(List<int> seed) => Uint8List.fromList(
    nacl.SigningKey.fromSeed(Uint8List.fromList(seed)).verifyKey.asTypedList,
  );

  /// The deterministic Ed25519 signature (64 bytes) of [message] by [seed].
  static Uint8List sign(List<int> seed, List<int> message) {
    final key = nacl.SigningKey.fromSeed(Uint8List.fromList(seed));
    return Uint8List.fromList(
      key.sign(Uint8List.fromList(message)).signature.asTypedList,
    );
  }
}
