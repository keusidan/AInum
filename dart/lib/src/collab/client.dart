/// Helpers that build the requests of the two clients (owner and guest). They do no network I/O: the caller
/// sends the [SignedRequest] with its own HTTP client (or with `RelayConnection`).
///
/// Security properties: every owner call is signed with the owner key (subject `owner:<id>`), so there is no
/// long-lived secret on the wire; guest calls on a grant that requires signatures carry a fresh nonce and a
/// signature over method, target, time and the exact body bytes. Seeds and tokens are never part of a
/// [SignedRequest] except the bearer token the caller adds on purpose.
library;

import 'dart:convert';
import 'dart:math';

import 'clock.dart';
import 'crypto.dart';
import 'protocol.dart';
import 'scope.dart';

/// An HTTP request ready to be sent ([target] is the path and query; the base URL is the caller's).
class SignedRequest {
  const SignedRequest({
    required this.method,
    required this.target,
    required this.headers,
    required this.body,
  });

  final String method;
  final String target;
  final List<(String, String)> headers;
  final List<int> body;

  /// The value of the first header called [name] (case-insensitive), or null.
  String? header(String name) {
    final n = name.toLowerCase();
    for (final (k, v) in headers) {
      if (k.toLowerCase() == n) return v;
    }
    return null;
  }

  /// Headers are secrets-bearing only through `Authorization`; this text hides it.
  @override
  String toString() =>
      'SignedRequest($method $target, ${headers.length} headers, ${body.length} bytes)';
}

SignedRequest _signed(
  KeyPair key,
  UnixClock clock,
  String subject,
  String method,
  String target,
  List<int> body,
  List<(String, String)> headers,
  Random? random,
) {
  final parts = signRequest(
    key,
    subject,
    method,
    target,
    clock.now(),
    newNonce(random),
    body,
  );
  return SignedRequest(
    method: method.toUpperCase(),
    target: target,
    headers: [...headers, ...signatureHeaders(parts)],
    body: body,
  );
}

/// The three signature headers of [parts].
List<(String, String)> signatureHeaders(SigParts parts) => [
  (headerTimestamp, parts.timestamp.toString()),
  (headerNonce, parts.nonce),
  (headerSignature, parts.signature),
];

/// `Authorization: Bearer <token>`.
(String, String) bearerHeader(String token) =>
    ('Authorization', 'Bearer $token');

const List<(String, String)> _jsonHeaders = [
  ('Content-Type', 'application/json'),
];

List<int> _json(Object? v) => utf8.encode(jsonEncode(v));

/// Requests of the owner side. Every call but registration names the owner in `X-Ainum-Owner` and is signed
/// with subject `owner:<owner_id>`.
class OwnerClient {
  OwnerClient(this.key, this.ownerId, {this.random});

  final KeyPair key;
  final String ownerId;

  /// Source of nonces; null = secure random. Tests inject their own.
  final Random? random;

  /// The first call of a new owner: not yet known to the relay, so it is signed with subject
  /// `register:<public key>` to prove that the key is held. [registrationCode] is only needed when the relay
  /// asks for one.
  static SignedRequest register(
    KeyPair key,
    UnixClock clock,
    String displayName, {
    String? registrationCode,
    Random? random,
  }) {
    final body = _json(
      RegisterOwnerRequest(
        publicKey: key.publicKey,
        displayName: displayName,
      ).toJson(),
    );
    return _signed(
      key,
      clock,
      'register:${key.publicKey}',
      'POST',
      '/v1/collab/owners',
      body,
      [
        ..._jsonHeaders,
        if (registrationCode != null) (headerRegistration, registrationCode),
      ],
      random,
    );
  }

  SignedRequest _call(
    UnixClock clock,
    String method,
    String target, [
    List<int> body = const [],
  ]) => _signed(key, clock, 'owner:$ownerId', method, target, body, [
    (headerOwner, ownerId),
    if (body.isNotEmpty) ..._jsonHeaders,
  ], random);

  /// The WebSocket upgrade request of the owner socket.
  SignedRequest socket(UnixClock clock) =>
      _call(clock, 'GET', '/v1/collab/owner/ws');

  SignedRequest listRequests(UnixClock clock) =>
      _call(clock, 'GET', '/v1/collab/owner/requests');

  SignedRequest decide(UnixClock clock, String requestId, Decision decision) =>
      _call(
        clock,
        'POST',
        '/v1/collab/owner/requests/$requestId/decision',
        _json(decision.toJson()),
      );

  SignedRequest listGrants(UnixClock clock) =>
      _call(clock, 'GET', '/v1/collab/owner/grants');

  SignedRequest updateGrant(
    UnixClock clock,
    String grantId,
    GrantUpdate update,
  ) => _call(
    clock,
    'POST',
    '/v1/collab/owner/grants/$grantId/update',
    _json(update.toJson()),
  );

  SignedRequest revokeGrant(UnixClock clock, String grantId) => _call(
    clock,
    'POST',
    '/v1/collab/owner/grants/$grantId/revoke',
    utf8.encode('{}'),
  );

  SignedRequest usage(UnixClock clock, String grantId, int limit) => _call(
    clock,
    'GET',
    '/v1/collab/owner/grants/$grantId/usage?limit=$limit',
  );

  SignedRequest rotatePairingCode(UnixClock clock) =>
      _call(clock, 'POST', '/v1/collab/owner/pairing-code', utf8.encode('{}'));

  SignedRequest deregister(UnixClock clock) =>
      _call(clock, 'DELETE', '/v1/collab/owner');

  @override
  String toString() => 'OwnerClient($ownerId)';
}

/// Requests of the guest side.
class GuestClient {
  /// A guest with a fresh key pair. Keep [KeyPair.seed] in the device's secret store.
  GuestClient(this.name, {KeyPair? key, this.random})
    : key = key ?? KeyPair.generate();

  final String name;
  final KeyPair key;

  /// Source of nonces; null = secure random. Tests inject their own.
  final Random? random;

  /// `POST /v1/collab/owners/<owner_id>/requests`: asks the owner for access. Not signed (the key is not
  /// known to the relay yet); protected by the pairing code.
  SignedRequest accessRequest(
    String ownerId,
    String pairingCode, {
    String note = '',
    String intendedUse = '',
    GrantScope? requested,
  }) => SignedRequest(
    method: 'POST',
    target: '/v1/collab/owners/$ownerId/requests',
    headers: _jsonHeaders,
    body: _json(
      AccessRequestCreate(
        pairingCode: pairingCode,
        guestPublicKey: key.publicKey,
        guestName: name,
        note: note,
        intendedUse: intendedUse,
        requested: requested,
      ).toJson(),
    ),
  );

  /// `GET /v1/collab/requests/<id>`: signed with the guest key; the token is returned once, on approval.
  SignedRequest pollStatus(UnixClock clock, String requestId) => _signed(
    key,
    clock,
    'request:$requestId',
    'GET',
    '/v1/collab/requests/$requestId',
    const [],
    const [],
    random,
  );

  SignedRequest cancelRequest(UnixClock clock, String requestId) => _signed(
    key,
    clock,
    'request:$requestId',
    'DELETE',
    '/v1/collab/requests/$requestId',
    const [],
    const [],
    random,
  );

  static GuestRequestStatus parseStatus(List<int> body) =>
      GuestRequestStatus.fromJson(jsonDecode(utf8.decode(body)));

  /// The extra headers of a chat call for a grant that requires signatures. Add them to the usual
  /// `Authorization: Bearer <token>` of the OpenAI-compatible request; [body] is the exact JSON that is sent.
  List<(String, String)> chatHeaders(
    UnixClock clock,
    String grantId,
    List<int> body,
  ) => endpointHeaders(clock, grantId, 'POST', pathChat, body);

  List<(String, String)> modelsHeaders(UnixClock clock, String grantId) =>
      endpointHeaders(clock, grantId, 'GET', pathModels, const []);

  List<(String, String)> endpointHeaders(
    UnixClock clock,
    String grantId,
    String method,
    String target,
    List<int> body,
  ) => signatureHeaders(
    signRequest(
      key,
      'grant:$grantId',
      method,
      target,
      clock.now(),
      newNonce(random),
      body,
    ),
  );

  @override
  String toString() => 'GuestClient($name, ${key.publicKey})';
}

/// What a guest needs to ask for access: the relay, the owner and the pairing code. This text form is a
/// convenience of this implementation (the protocol itself only needs the three values):
/// `ainum-collab://invite?relay=<url>&owner=<own_...>&code=ABCDE-FGHJK`.
class Invite {
  const Invite({
    required this.relayUrl,
    required this.ownerId,
    required this.pairingCode,
  });

  final Uri relayUrl;
  final String ownerId;
  final String pairingCode;

  /// Reads an invite; null when [text] is not one (wrong scheme, missing or malformed parts).
  static Invite? parse(String text) {
    final uri = Uri.tryParse(text.trim());
    if (uri == null || uri.scheme != 'ainum-collab') return null;
    final relay = Uri.tryParse(uri.queryParameters['relay'] ?? '');
    final owner = uri.queryParameters['owner'] ?? '';
    final code = normalizePairingCode(uri.queryParameters['code'] ?? '');
    if (relay == null ||
        !(relay.scheme == 'https' || relay.scheme == 'http') ||
        relay.host.isEmpty ||
        !RegExp(r'^own_[0-9a-f]{24}$').hasMatch(owner) ||
        code.length != 10 ||
        !code.split('').every(pairingAlphabet.contains)) {
      return null;
    }
    return Invite(relayUrl: relay, ownerId: owner, pairingCode: code);
  }

  /// The text form, with the code shown as `ABCDE-FGHJK`.
  String toText() {
    final c = normalizePairingCode(pairingCode);
    final shown = c.length == 10 ? '${c.substring(0, 5)}-${c.substring(5)}' : c;
    return Uri(
      scheme: 'ainum-collab',
      host: 'invite',
      queryParameters: {
        'relay': relayUrl.toString(),
        'owner': ownerId,
        'code': shown,
      },
    ).toString();
  }

  @override
  String toString() => 'Invite($ownerId at $relayUrl)';
}
