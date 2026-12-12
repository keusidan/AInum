/// The network side of the two clients: sends the requests built by [OwnerClient] / [GuestClient] to a relay
/// with `dart:io` and reads the answers.
///
/// Security properties: redirects are never followed (a signed request or a bearer token must not be sent to
/// another host), every call has a timeout, error bodies are parsed into [CollabApiException] whose text goes
/// through [redactTokens], and tokens are never part of an exception message.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'client.dart';
import 'clock.dart';
import 'crypto.dart';
import 'protocol.dart';
import 'scope.dart';

/// A non-2xx answer of the relay, with the OpenAI-style error body read out.
class CollabApiException implements Exception {
  CollabApiException({
    required this.status,
    required this.code,
    required String message,
    this.retryAfterSecs,
  }) : message = redactTokens(message);

  final int status;

  /// The protocol's error code (`grant_paused`, `owner_unavailable`, ...); `unknown` when the body had none.
  final String code;
  final String message;

  /// From the `Retry-After` header of a 429, when known.
  final int? retryAfterSecs;

  /// What a guest should tell the user (spec section 12, step 6).
  GuestErrorKind get kind => classifyGuestError(status, code);

  @override
  String toString() => 'CollabApiException($status $code: $message)';
}

/// How a guest app should present a failed call.
enum GuestErrorKind {
  /// 401: the token is no longer valid (revoked or expired), or the signature was refused.
  tokenInvalid,

  /// 403 `grant_paused`.
  paused,

  /// 403 otherwise: this model/route/tool is not part of the grant.
  refused,

  /// 429: retry later (see `retryAfterSecs`).
  retryLater,

  /// 503 `owner_unavailable`.
  ownerOffline,

  /// Anything else.
  other,
}

GuestErrorKind classifyGuestError(int status, String code) {
  if (status == 401) return GuestErrorKind.tokenInvalid;
  if (status == 403) {
    return code == 'grant_paused'
        ? GuestErrorKind.paused
        : GuestErrorKind.refused;
  }
  if (status == 429) return GuestErrorKind.retryLater;
  if (status == 503 && code == 'owner_unavailable') {
    return GuestErrorKind.ownerOffline;
  }
  return GuestErrorKind.other;
}

/// A complete answer.
class RelayResponse {
  const RelayResponse(this.status, this.headers, this.body);

  final int status;

  /// Lower-case header names.
  final Map<String, String> headers;
  final Uint8List body;

  bool get ok => status >= 200 && status < 300;

  Object? get json => jsonDecode(utf8.decode(body));

  /// The error of a non-2xx answer.
  CollabApiException toError() {
    var code = 'unknown';
    var message = 'HTTP $status';
    try {
      final j = json;
      if (j is Map && j['error'] is Map) {
        final e = j['error'] as Map;
        if (e['code'] is String) code = e['code'] as String;
        if (e['message'] is String) message = e['message'] as String;
      }
    } on FormatException {
      // not JSON: keep the defaults
    }
    return CollabApiException(
      status: status,
      code: code,
      message: message,
      retryAfterSecs: int.tryParse(headers['retry-after'] ?? ''),
    );
  }
}

/// An answer whose body is still arriving (a chat stream).
///
/// Cancel the subscription to [body] to abort the call (the relay then cancels the job at the owner).
class RelayStream {
  const RelayStream(this.status, this.headers, this.body);

  final int status;
  final Map<String, String> headers;
  final Stream<List<int>> body;
}

/// A relay at [baseUrl] (`https://relay.example`, optionally with a path prefix that the reverse proxy
/// strips: the signed target is the path WITHOUT the prefix, as the relay sees it).
class RelayConnection {
  RelayConnection(
    this.baseUrl, {
    HttpClient? client,
    this.timeout = const Duration(seconds: 30),
    this.streamIdleTimeout = const Duration(seconds: 120),
  }) : _client = client ?? HttpClient() {
    _client.connectionTimeout = timeout;
  }

  final Uri baseUrl;
  final HttpClient _client;

  /// Time allowed until the answer starts (and for a whole non-streaming answer).
  final Duration timeout;

  /// A stream that stays silent this long is cut.
  final Duration streamIdleTimeout;

  Uri _url(String target) {
    final base = baseUrl.toString().replaceAll(RegExp(r'/+$'), '');
    return Uri.parse('$base$target');
  }

  Future<HttpClientRequest> _open(
    SignedRequest r,
    List<(String, String)> extra,
  ) async {
    final req = await _client
        .openUrl(r.method, _url(r.target))
        .timeout(timeout);
    req.followRedirects = false;
    for (final (k, v) in [...r.headers, ...extra]) {
      req.headers.set(k, v);
    }
    if (r.body.isNotEmpty) {
      req.contentLength = r.body.length;
      req.add(r.body);
    }
    return req;
  }

  Map<String, String> _headers(HttpClientResponse resp) {
    final out = <String, String>{};
    resp.headers.forEach(
      (name, values) => out[name.toLowerCase()] = values.join(', '),
    );
    return out;
  }

  /// Sends [r] and reads the whole answer. [extraHeaders] are added as they are (e.g. `Authorization`).
  Future<RelayResponse> send(
    SignedRequest r, {
    List<(String, String)> extraHeaders = const [],
  }) async {
    final req = await _open(r, extraHeaders);
    try {
      final resp = await req.close().timeout(timeout);
      final bytes = BytesBuilder(copy: false);
      await for (final c in resp.timeout(timeout)) {
        bytes.add(c);
      }
      return RelayResponse(resp.statusCode, _headers(resp), bytes.takeBytes());
    } on Object {
      req.abort();
      rethrow;
    }
  }

  /// Like [send] but hands the body over as it arrives (chat streams).
  Future<RelayStream> sendStreaming(
    SignedRequest r, {
    List<(String, String)> extraHeaders = const [],
  }) async {
    final req = await _open(r, extraHeaders);
    final HttpClientResponse resp;
    try {
      resp = await req.close().timeout(timeout);
    } on Object {
      req.abort();
      rethrow;
    }
    final body = resp.timeout(
      streamIdleTimeout,
      onTimeout: (sink) {
        sink.addError(TimeoutException('the stream was silent'));
        sink.close();
      },
    );
    return RelayStream(resp.statusCode, _headers(resp), body);
  }

  void close() => _client.close(force: true);
}

T _ok<T>(RelayResponse r, T Function(Object?) read) {
  if (!r.ok) throw r.toError();
  return read(r.json);
}

/// The guest's calls: ask for access, poll, cancel, read the grant and the model list, chat.
class GuestApi {
  GuestApi(this.relay, this.client, {this.clock = const SystemClock()});

  final RelayConnection relay;
  final GuestClient client;
  final UnixClock clock;

  Future<AccessRequestCreated> requestAccess(
    String ownerId,
    String pairingCode, {
    String note = '',
    String intendedUse = '',
    GrantScope? requested,
  }) async => _ok(
    await relay.send(
      client.accessRequest(
        ownerId,
        pairingCode,
        note: note,
        intendedUse: intendedUse,
        requested: requested,
      ),
    ),
    AccessRequestCreated.fromJson,
  );

  /// The answer carries the token exactly once ([TokenState.issued]): store it in the secret store at once.
  Future<GuestRequestStatus> pollRequest(String requestId) async => _ok(
    await relay.send(client.pollStatus(clock, requestId)),
    GuestRequestStatus.fromJson,
  );

  Future<void> cancelRequest(String requestId) async {
    final r = await relay.send(client.cancelRequest(clock, requestId));
    if (!r.ok) throw r.toError();
  }

  List<(String, String)> _auth(
    String token,
    String? grantId,
    String method,
    String target,
    List<int> body,
  ) => [
    bearerHeader(token),
    if (grantId != null)
      ...client.endpointHeaders(clock, grantId, method, target, body),
  ];

  /// `GET /v1/collab/grant`: scope, state, expiry and remaining budget in any state. Pass [grantId] to sign
  /// the call when the grant requires signatures.
  Future<GrantView> grant(String token, {String? grantId}) async => _ok(
    await relay.send(
      const SignedRequest(
        method: 'GET',
        target: '/v1/collab/grant',
        headers: [],
        body: [],
      ),
      extraHeaders: _auth(token, grantId, 'GET', '/v1/collab/grant', const []),
    ),
    GrantView.fromJson,
  );

  /// `GET /v1/models`: the ids of the models granted.
  Future<List<String>> models(String token, {String? grantId}) async => _ok(
    await relay.send(
      const SignedRequest(
        method: 'GET',
        target: pathModels,
        headers: [],
        body: [],
      ),
      extraHeaders: _auth(token, grantId, 'GET', pathModels, const []),
    ),
    (j) {
      final data = (j as Map)['data'];
      if (data is! List) throw const FormatException('models: data missing');
      return [for (final m in data) (m as Map)['id'] as String];
    },
  );

  /// `POST /v1/chat/completions` with the exact [body] bytes; signed when [grantId] is given.
  Future<RelayStream> chat(String token, List<int> body, {String? grantId}) =>
      relay.sendStreaming(
        SignedRequest(
          method: 'POST',
          target: pathChat,
          headers: const [('Content-Type', 'application/json')],
          body: body,
        ),
        extraHeaders: _auth(token, grantId, 'POST', pathChat, body),
      );
}

/// The owner's calls to the relay (the owner socket is `OwnerSocket`).
class OwnerApi {
  OwnerApi(this.relay, this.client, {this.clock = const SystemClock()});

  final RelayConnection relay;
  final OwnerClient client;
  final UnixClock clock;

  /// Registers a new owner key. The pairing code in the answer is shown once.
  static Future<RegisterOwnerResponse> register(
    RelayConnection relay,
    KeyPair key,
    String displayName, {
    String? registrationCode,
    UnixClock clock = const SystemClock(),
  }) async => _ok(
    await relay.send(
      OwnerClient.register(
        key,
        clock,
        displayName,
        registrationCode: registrationCode,
      ),
    ),
    RegisterOwnerResponse.fromJson,
  );

  Future<List<AccessRequestView>> listRequests() async =>
      _ok(await relay.send(client.listRequests(clock)), parseAccessRequestList);

  /// Approve (with a scope; validate it against the agent's limits first), deny or block. For `approve` the
  /// answer is the new grant: hand it to `OwnerAgent.addGrant(view.toGrant())`. Null for deny and block.
  Future<GrantView?> decide(String requestId, Decision decision) async {
    final r = await relay.send(client.decide(clock, requestId, decision));
    if (!r.ok) throw r.toError();
    if (decision.decision != DecisionKind.approve) return null;
    return GrantView.fromJson(r.json);
  }

  Future<List<GrantView>> listGrants() async =>
      _ok(await relay.send(client.listGrants(clock)), parseGrantList);

  Future<GrantView> updateGrant(String grantId, GrantUpdate update) async =>
      _ok(
        await relay.send(client.updateGrant(clock, grantId, update)),
        GrantView.fromJson,
      );

  Future<GrantView> revokeGrant(String grantId) async => _ok(
    await relay.send(client.revokeGrant(clock, grantId)),
    GrantView.fromJson,
  );

  Future<List<UsageEntry>> usage(String grantId, {int limit = 100}) async =>
      _ok(
        await relay.send(client.usage(clock, grantId, limit)),
        parseUsageList,
      );

  /// A new pairing code; the old one stops working.
  Future<String> rotatePairingCode() async => _ok(
    await relay.send(client.rotatePairingCode(clock)),
    (j) => PairingCodeResponse.fromJson(j).pairingCode,
  );

  /// Removes the owner: all grants are revoked and pending requests cancelled.
  Future<void> deregister() async {
    final r = await relay.send(client.deregister(clock));
    if (!r.ok) throw r.toError();
  }
}
