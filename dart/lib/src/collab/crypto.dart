/// Tokens, ids, fingerprints and Ed25519 request signing for the collaboration protocol.
///
/// Everything here is specified in `spec/collab/README.md` and pinned by `spec/collab/vectors/*.json`.
///
/// Security properties:
///  * secure randomness only comes from [Random.secure] (or an explicitly injected source in tests);
///  * a grant token is stored only as the SHA-256 of its text ([tokenHash]); [redactTokens] removes tokens and
///    bearer values from anything that might reach a log;
///  * signatures are verified strictly ([Ed25519Strict]) and bound to subject, method, target, time, nonce and
///    body, so a captured request cannot be replayed (nonce cache) or reused in another context.
library;

import 'dart:convert';
import 'dart:math';
import 'dart:typed_data';

import 'package:crypto/crypto.dart' as hash;

import 'ed25519_strict.dart';

/// Prefix of every grant token. Lets log scrubbers and secret scanners find a token.
const String tokenPrefix = 'agt_';

/// Number of random bytes in a grant token (256 bits).
const int tokenBytes = 32;

/// First line of every signature base string.
const String signatureVersionLine = 'AINUM-SIG-V1';
const String headerTimestamp = 'X-Ainum-Timestamp';
const String headerNonce = 'X-Ainum-Nonce';
const String headerSignature = 'X-Ainum-Signature';

/// Owner requests name the owner in this header (the signature subject is `owner:<id>`).
const String headerOwner = 'X-Ainum-Owner';

/// Relays that require a registration code read it from this header.
const String headerRegistration = 'X-Ainum-Registration';

/// Characters of a pairing code, without `0 O 1 I`.
const String pairingAlphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';

final Random _secure = Random.secure();

/// [n] cryptographically secure random bytes ([Random.secure], the operating system's source).
Uint8List randomBytes(int n, [Random? source]) {
  final rng = source ?? _secure;
  final out = Uint8List(n);
  for (var i = 0; i < n; i++) {
    out[i] = rng.nextInt(256);
  }
  return out;
}

final RegExp _b64urlChars = RegExp(r'^[A-Za-z0-9_-]*$');

/// base64url without padding (RFC 4648 section 5).
String b64urlEncode(List<int> bytes) =>
    base64Url.encode(bytes).replaceAll('=', '');

/// Strict decoding: URL-safe alphabet, no padding, no non-zero trailing bits. Null when [text] is not that.
Uint8List? b64urlDecode(String text) {
  if (!_b64urlChars.hasMatch(text) || text.length % 4 == 1) return null;
  try {
    final padded = text + '=' * ((4 - text.length % 4) % 4);
    final bytes = Uint8List.fromList(base64Url.decode(padded));
    return b64urlEncode(bytes) == text ? bytes : null;
  } on FormatException {
    return null;
  }
}

/// Standard base64 (with padding), as used in the `body_b64` / `data_b64` fields of the owner socket.
String b64Encode(List<int> bytes) => base64.encode(bytes);

/// Standard base64 decoding; null when [text] is not valid.
Uint8List? b64Decode(String text) {
  try {
    return Uint8List.fromList(base64.decode(text));
  } on FormatException {
    return null;
  }
}

/// Lower-case hexadecimal.
String hexEncode(List<int> bytes) {
  final sb = StringBuffer();
  for (final b in bytes) {
    sb.write(b.toRadixString(16).padLeft(2, '0'));
  }
  return sb.toString();
}

/// [hex] (even length, hex digits) as bytes; null when malformed.
Uint8List? hexDecode(String hex) {
  if (hex.length.isOdd || !RegExp(r'^[0-9a-fA-F]*$').hasMatch(hex)) return null;
  final out = Uint8List(hex.length ~/ 2);
  for (var i = 0; i < out.length; i++) {
    out[i] = int.parse(hex.substring(i * 2, i * 2 + 2), radix: 16);
  }
  return out;
}

/// Lower-case hex SHA-256.
String sha256Hex(List<int> data) => hexEncode(hash.sha256.convert(data).bytes);

/// A new grant token: `agt_` + base64url(32 random bytes), 47 characters.
String newToken([Random? source]) =>
    tokenFromBytes(randomBytes(tokenBytes, source));

String tokenFromBytes(List<int> bytes) {
  if (bytes.length != tokenBytes) {
    throw ArgumentError('a token is made of $tokenBytes bytes');
  }
  return '$tokenPrefix${b64urlEncode(bytes)}';
}

/// The only form in which a token is stored: lower-case hex SHA-256 of the token text (UTF-8).
String tokenHash(String token) => sha256Hex(utf8.encode(token));

bool _isB64urlByte(int b) =>
    (b >= 0x30 && b <= 0x39) ||
    (b >= 0x41 && b <= 0x5a) ||
    (b >= 0x61 && b <= 0x7a) ||
    b == 0x2d ||
    b == 0x5f;

/// Whether [text] has the shape of a grant token.
bool looksLikeToken(String text) {
  if (!text.startsWith(tokenPrefix)) return false;
  final rest = text.substring(tokenPrefix.length);
  return rest.length == 43 && rest.codeUnits.every(_isB64urlByte);
}

/// [text] with every grant token replaced by `agt_[redacted]` and every `Bearer <value>` by
/// `Bearer [redacted]`. For anything that might end up in a log line.
String redactTokens(String text) {
  final out = StringBuffer();
  var i = 0;
  while (i < text.length) {
    if (text.startsWith(tokenPrefix, i)) {
      var j = i + tokenPrefix.length;
      while (j < text.length && _isB64urlByte(text.codeUnitAt(j))) {
        j++;
      }
      if (j - (i + tokenPrefix.length) >= 8) {
        out.write('agt_[redacted]');
        i = j;
        continue;
      }
    }
    if (i + 7 <= text.length &&
        text.substring(i, i + 7).toLowerCase() == 'bearer ') {
      var j = i + 7;
      while (j < text.length) {
        final c = text.codeUnitAt(j);
        // ASCII whitespace or a quote ends the value
        if (c == 0x20 || (c >= 0x09 && c <= 0x0d) || c == 0x22 || c == 0x27) {
          break;
        }
        j++;
      }
      if (j > i + 7) {
        out.write(text.substring(i, i + 7));
        out.write('[redacted]');
        i = j;
        continue;
      }
    }
    // copy one UTF-16 code unit (surrogate pairs are copied unit by unit and stay intact)
    out.writeCharCode(text.codeUnitAt(i));
    i++;
  }
  return out.toString();
}

/// A random id: [prefix] + 24 lower-case hex digits (96 bits). Ids are not secrets.
String newCollabId(String prefix, [Random? source]) =>
    '$prefix${hexEncode(randomBytes(12, source))}';

/// Constant-time equality of two byte strings (the length may leak).
bool constantTimeEq(List<int> a, List<int> b) {
  if (a.length != b.length) return false;
  var acc = 0;
  for (var i = 0; i < a.length; i++) {
    acc |= a[i] ^ b[i];
  }
  return acc == 0;
}

/// Human-comparable fingerprint of a public key: the first 16 hex digits of SHA-256 over the 32 key bytes, in
/// groups of four (`1a2b-3c4d-5e6f-7a8b`). Null when [publicKey] is not a valid base64url Ed25519 key.
String? fingerprint(String publicKey) {
  final bytes = parsePublicKey(publicKey);
  if (bytes == null) return null;
  final h = sha256Hex(bytes);
  return '${h.substring(0, 4)}-${h.substring(4, 8)}-${h.substring(8, 12)}-${h.substring(12, 16)}';
}

/// A new pairing code: 10 characters of [pairingAlphabet] shown as `ABCDE-FGHJK`.
String newPairingCode([Random? source]) {
  final raw = randomBytes(10, source);
  final chars = [for (final b in raw) pairingAlphabet[b & 31]];
  return '${chars.sublist(0, 5).join()}-${chars.sublist(5).join()}';
}

/// Upper-case and without separators or spaces.
String normalizePairingCode(String code) {
  final sb = StringBuffer();
  for (final r in code.runes) {
    final c = String.fromCharCode(r);
    if (c == '-' || RegExp(r'^\s$', unicode: true).hasMatch(c)) continue;
    sb.write(c.toUpperCase());
  }
  return sb.toString();
}

/// What a relay stores of a pairing code: SHA-256 hex over `ainum-pairing-v1\n<owner_id>\n<normalized code>`.
String pairingCodeHash(String ownerId, String code) => sha256Hex(
  utf8.encode('ainum-pairing-v1\n$ownerId\n${normalizePairingCode(code)}'),
);

/// Bytes of a valid base64url Ed25519 public key (32 bytes, a canonical point on the curve); null otherwise.
Uint8List? parsePublicKey(String publicKey) {
  final bytes = b64urlDecode(publicKey);
  if (bytes == null || bytes.length != 32) return null;
  return Ed25519Strict.isValidPublicKey(bytes) ? bytes : null;
}

/// An Ed25519 key pair. The seed is the secret; keep it in the secret store of the device.
///
/// [toString] never shows the seed.
class KeyPair {
  KeyPair.fromSeed(List<int> seed)
    : _seed = Uint8List.fromList(_checkedSeed(seed)),
      _publicKey = Ed25519Strict.publicKeyOf(_checkedSeed(seed));

  static List<int> _checkedSeed(List<int> seed) {
    if (seed.length != 32) throw ArgumentError('an Ed25519 seed has 32 bytes');
    return seed;
  }

  /// A new random key pair ([Random.secure]).
  factory KeyPair.generate([Random? source]) =>
      KeyPair.fromSeed(randomBytes(32, source));

  /// Restores a key pair from [seed] output (base64url); null when [seed] is not a 32-byte base64url text.
  static KeyPair? fromSeedB64(String seed) {
    final bytes = b64urlDecode(seed);
    if (bytes == null || bytes.length != 32) return null;
    return KeyPair.fromSeed(bytes);
  }

  final Uint8List _seed;
  final Uint8List _publicKey;

  /// The secret seed, base64url. Never send it anywhere.
  String get seed => b64urlEncode(_seed);

  /// The public key, base64url, 43 characters.
  String get publicKey => b64urlEncode(_publicKey);

  String get fingerprintText => fingerprint(publicKey)!;

  /// The base64url signature of [message].
  String sign(List<int> message) =>
      b64urlEncode(Ed25519Strict.sign(_seed, message));

  @override
  String toString() => 'KeyPair($publicKey)';
}

/// Why a signature was not accepted. [code] is the protocol's error code.
enum SigError {
  badKey('signature_bad_key'),
  badSignatureEncoding('signature_malformed'),
  badBaseString('signature_malformed'),
  timestampSkew('signature_timestamp'),
  nonceInvalid('signature_nonce_invalid'),
  nonceReused('signature_replayed'),
  mismatch('signature_invalid');

  const SigError(this.code);
  final String code;
}

/// Verifies a base64url Ed25519 [signature] strictly (rejects malleable encodings and small-order points).
SigError? verifySignature(
  String publicKey,
  List<int> message,
  String signature,
) {
  final key = parsePublicKey(publicKey);
  if (key == null) return SigError.badKey;
  final sig = b64urlDecode(signature);
  if (sig == null || sig.length != 64) return SigError.badSignatureEncoding;
  return Ed25519Strict.verify(key, message, sig) ? null : SigError.mismatch;
}

/// The three values of a signed request, as carried in headers (or in a job frame).
class SigParts {
  const SigParts({
    required this.timestamp,
    required this.nonce,
    required this.signature,
  });

  final int timestamp;
  final String nonce;
  final String signature;

  /// Reads the `sig` object of a job frame; throws [FormatException] on a wrong shape.
  factory SigParts.fromJson(Object? json) {
    if (json is! Map) throw const FormatException('sig must be an object');
    final t = json['timestamp'];
    final n = json['nonce'];
    final s = json['signature'];
    if (t is! int || n is! String || s is! String) {
      throw const FormatException('sig has wrong field types');
    }
    return SigParts(timestamp: t, nonce: n, signature: s);
  }

  Map<String, Object?> toJson() => {
    'timestamp': timestamp,
    'nonce': nonce,
    'signature': signature,
  };

  @override
  bool operator ==(Object other) =>
      other is SigParts &&
      other.timestamp == timestamp &&
      other.nonce == nonce &&
      other.signature == signature;

  @override
  int get hashCode => Object.hash(timestamp, nonce, signature);

  @override
  String toString() => 'SigParts($timestamp, $nonce, ...)';
}

/// Nonces are 16..=64 characters of `[A-Za-z0-9_-]`.
bool nonceValid(String nonce) =>
    nonce.length >= 16 &&
    nonce.length <= 64 &&
    nonce.codeUnits.every(_isB64urlByte);

/// A new nonce: 16 random bytes, base64url (22 characters).
String newNonce([Random? source]) => b64urlEncode(randomBytes(16, source));

bool _hasLineBreak(String s) => s.contains('\n') || s.contains('\r');

/// The text that is signed (no trailing newline):
///
/// ```text
/// AINUM-SIG-V1
/// <subject>
/// <METHOD upper-case>
/// <target: path and query exactly as sent>
/// <timestamp: unix seconds, decimal>
/// <nonce>
/// <lower-case hex SHA-256 of the body bytes>
/// ```
///
/// Returns null when a field contains CR or LF (it could forge a different base string).
String? signatureBase(
  String subject,
  String method,
  String target,
  int timestamp,
  String nonce,
  List<int> body,
) {
  if ([subject, method, target, nonce].any(_hasLineBreak)) return null;
  return '$signatureVersionLine\n$subject\n${method.toUpperCase()}\n$target\n$timestamp\n$nonce\n${sha256Hex(body)}';
}

/// Signs a request. Throws [ArgumentError] when a field contains a line break.
SigParts signRequest(
  KeyPair key,
  String subject,
  String method,
  String target,
  int timestamp,
  String nonce,
  List<int> body,
) {
  final base = signatureBase(subject, method, target, timestamp, nonce, body);
  if (base == null) {
    throw ArgumentError('a signed field contains a line break');
  }
  return SigParts(
    timestamp: timestamp,
    nonce: nonce,
    signature: key.sign(utf8.encode(base)),
  );
}

/// Checks the signature only (no clock, no replay state).
SigError? verifyRequest(
  String publicKey,
  String subject,
  String method,
  String target,
  SigParts parts,
  List<int> body,
) {
  final base = signatureBase(
    subject,
    method,
    target,
    parts.timestamp,
    parts.nonce,
    body,
  );
  if (base == null) return SigError.badBaseString;
  return verifySignature(publicKey, utf8.encode(base), parts.signature);
}

/// The parts of a request a signature covers, besides the signature itself.
class RequestRef {
  const RequestRef({
    required this.subject,
    required this.method,
    required this.target,
    required this.body,
  });

  final String subject;
  final String method;
  final String target;
  final List<int> body;
}

/// Remembers recent nonces so that a captured request cannot be sent twice, and refuses timestamps outside a
/// window around the verifier's clock.
///
/// Order of checks: nonce shape, timestamp window, signature, and only then the nonce is recorded (so that an
/// attacker cannot fill the cache with invalid requests). Nonces are remembered per subject for `2 * skew`.
class ReplayGuard {
  ReplayGuard(this.skewSecs);

  final int skewSecs;
  final Map<String, int> _seen = {};

  /// Full verification; returns the first failure, or null when the request is accepted (and recorded).
  SigError? verify(int now, String publicKey, RequestRef req, SigParts parts) {
    if (!nonceValid(parts.nonce)) return SigError.nonceInvalid;
    if ((parts.timestamp - now).abs() > skewSecs) return SigError.timestampSkew;
    final err = verifyRequest(
      publicKey,
      req.subject,
      req.method,
      req.target,
      parts,
      req.body,
    );
    if (err != null) return err;
    _prune(now);
    final key = '${req.subject}\n${parts.nonce}';
    if (_seen.containsKey(key)) return SigError.nonceReused;
    _seen[key] = max(parts.timestamp, now);
    return null;
  }

  void _prune(int now) {
    final keepFor = skewSecs * 2;
    _seen.removeWhere((_, t) => t + keepFor < now);
  }

  int get length => _seen.length;

  bool get isEmpty => _seen.isEmpty;
}
