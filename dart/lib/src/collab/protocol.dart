/// Wire shapes of the collaboration protocol (JSON). See `spec/collab/README.md` for the endpoints.
///
/// Readers ignore unknown JSON fields; [RelayFrame.parse] returns null for an unknown frame type (spec
/// section 17). Every `fromJson` throws [FormatException] on a wrong shape and never returns half a value.
library;

import 'dart:convert';

import 'chat.dart';
import 'crypto.dart';
import 'grant.dart';
import 'meter.dart';
import 'scope.dart';

const int protocolVersion = 1;
const int maxGuestNameChars = 64;
const int maxNoteChars = 500;
const int maxIntendedUseChars = 200;
const int maxOwnerNameChars = 64;

/// The path of the chat route (the target string of its signature).
const String pathChat = '/v1/chat/completions';
const String pathModels = '/v1/models';

/// OpenAI-compatible error body: `{"error":{"message":"…","type":"ainum_error","code":"…"}}`.
Map<String, Object?> errorJson(String code, String message) => {
  'error': {'message': message, 'type': 'ainum_error', 'code': code},
};

Map<String, Object?> _o(Object? v, String what) {
  if (v is Map) return v.cast<String, Object?>();
  throw FormatException('$what must be an object');
}

String _s(Map<String, Object?> o, String k, [String? fallback]) {
  final v = o[k];
  if (v is String) return v;
  if (v == null && fallback != null) return fallback;
  throw FormatException('$k must be a string');
}

String? _sOpt(Map<String, Object?> o, String k) {
  final v = o[k];
  if (v == null) return null;
  if (v is String) return v;
  throw FormatException('$k must be a string');
}

int _i(Map<String, Object?> o, String k) {
  final v = o[k];
  if (v is int) return v;
  throw FormatException('$k must be an integer');
}

// ---- owner registration ----

class RegisterOwnerRequest {
  const RegisterOwnerRequest({
    required this.publicKey,
    required this.displayName,
  });

  final String publicKey;
  final String displayName;

  Map<String, Object?> toJson() => {
    'public_key': publicKey,
    'display_name': displayName,
  };
}

class RegisterOwnerResponse {
  const RegisterOwnerResponse({
    required this.ownerId,
    required this.pairingCode,
    required this.protocol,
  });

  final String ownerId;

  /// Shown once; the relay keeps only a hash.
  final String pairingCode;
  final int protocol;

  factory RegisterOwnerResponse.fromJson(Object? json) {
    final o = _o(json, 'registration answer');
    return RegisterOwnerResponse(
      ownerId: _s(o, 'owner_id'),
      pairingCode: _s(o, 'pairing_code'),
      protocol: _i(o, 'protocol'),
    );
  }
}

class PairingCodeResponse {
  const PairingCodeResponse(this.pairingCode);

  final String pairingCode;

  factory PairingCodeResponse.fromJson(Object? json) =>
      PairingCodeResponse(_s(_o(json, 'pairing code answer'), 'pairing_code'));
}

// ---- access requests ----

enum RequestStatus {
  pending,
  approved,
  denied,
  cancelled,
  expired;

  static RequestStatus parse(Object? v) {
    for (final s in values) {
      if (s.name == v) return s;
    }
    throw FormatException('unknown request status: $v');
  }
}

class AccessRequestCreate {
  const AccessRequestCreate({
    required this.pairingCode,
    required this.guestPublicKey,
    required this.guestName,
    this.note = '',
    this.intendedUse = '',
    this.requested,
  });

  final String pairingCode;
  final String guestPublicKey;
  final String guestName;
  final String note;
  final String intendedUse;

  /// What the guest would like; the owner decides. Checked against the relay's limits and rejected if over.
  final GrantScope? requested;

  Map<String, Object?> toJson() => {
    'pairing_code': pairingCode,
    'guest_public_key': guestPublicKey,
    'guest_name': guestName,
    'note': note,
    'intended_use': intendedUse,
    if (requested != null) 'requested': requested!.toJson(),
  };
}

class AccessRequestCreated {
  const AccessRequestCreated({
    required this.requestId,
    required this.status,
    required this.expiresAt,
  });

  final String requestId;
  final RequestStatus status;
  final int expiresAt;

  factory AccessRequestCreated.fromJson(Object? json) {
    final o = _o(json, 'request answer');
    return AccessRequestCreated(
      requestId: _s(o, 'request_id'),
      status: RequestStatus.parse(o['status']),
      expiresAt: _i(o, 'expires_at'),
    );
  }
}

/// A request as the owner sees it.
class AccessRequestView {
  const AccessRequestView({
    required this.requestId,
    required this.status,
    required this.createdAt,
    required this.expiresAt,
    required this.guestName,
    required this.guestFingerprint,
    required this.guestPublicKey,
    required this.note,
    required this.intendedUse,
    required this.requested,
  });

  final String requestId;
  final RequestStatus status;
  final int createdAt;
  final int expiresAt;
  final String guestName;

  /// Shown to the owner so it can verify the guest out of band.
  final String guestFingerprint;
  final String guestPublicKey;
  final String note;
  final String intendedUse;
  final GrantScope? requested;

  factory AccessRequestView.fromJson(Object? json) {
    final o = _o(json, 'request');
    return AccessRequestView(
      requestId: _s(o, 'request_id'),
      status: RequestStatus.parse(o['status']),
      createdAt: _i(o, 'created_at'),
      expiresAt: _i(o, 'expires_at'),
      guestName: _s(o, 'guest_name'),
      guestFingerprint: _s(o, 'guest_fingerprint'),
      guestPublicKey: _s(o, 'guest_public_key'),
      note: _s(o, 'note', ''),
      intendedUse: _s(o, 'intended_use', ''),
      requested: o['requested'] == null
          ? null
          : GrantScope.fromJson(o['requested']),
    );
  }

  Map<String, Object?> toJson() => {
    'request_id': requestId,
    'status': status.name,
    'created_at': createdAt,
    'expires_at': expiresAt,
    'guest_name': guestName,
    'guest_fingerprint': guestFingerprint,
    'guest_public_key': guestPublicKey,
    'note': note,
    'intended_use': intendedUse,
    'requested': requested?.toJson(),
  };
}

List<T> _list<T>(Object? json, String key, T Function(Object?) item) {
  final o = _o(json, key);
  final v = o[key];
  if (v is! List) throw FormatException('$key must be a list');
  return [for (final e in v) item(e)];
}

/// `GET /v1/collab/owner/requests`.
List<AccessRequestView> parseAccessRequestList(Object? json) =>
    _list(json, 'requests', AccessRequestView.fromJson);

enum TokenState {
  /// Not approved (yet).
  notIssued('not_issued'),

  /// The token is in this response; it is never shown again.
  issued('issued'),
  alreadyDelivered('already_delivered'),

  /// The relay restarted before the guest fetched the token; ask for access again.
  lost('lost');

  const TokenState(this.wire);
  final String wire;

  static TokenState parse(Object? v) {
    for (final s in values) {
      if (s.wire == v) return s;
    }
    throw FormatException('unknown token state: $v');
  }
}

/// What the guest sees when it polls its request.
///
/// [token] is the clear grant token, present exactly once ([TokenState.issued]): [toString] never shows it.
class GuestRequestStatus {
  const GuestRequestStatus({
    required this.requestId,
    required this.status,
    required this.grant,
    required this.token,
    required this.tokenState,
  });

  final String requestId;
  final RequestStatus status;
  final GrantView? grant;
  final String? token;
  final TokenState tokenState;

  factory GuestRequestStatus.fromJson(Object? json) {
    final o = _o(json, 'request status');
    return GuestRequestStatus(
      requestId: _s(o, 'request_id'),
      status: RequestStatus.parse(o['status']),
      grant: o['grant'] == null ? null : GrantView.fromJson(o['grant']),
      token: _sOpt(o, 'token'),
      tokenState: o['token_state'] == null
          ? TokenState.notIssued
          : TokenState.parse(o['token_state']),
    );
  }

  @override
  String toString() =>
      'GuestRequestStatus($requestId, ${status.name}, token: ${token == null ? 'none' : '[hidden]'}, ${tokenState.wire})';
}

enum DecisionKind {
  approve,
  deny,

  /// Deny and refuse every later request from the same guest key.
  block,
}

class Decision {
  const Decision(this.decision, {this.scope, this.ttlSecs});

  final DecisionKind decision;

  /// Required for `approve`.
  final GrantScope? scope;

  /// Lifetime of the grant in seconds; default 86400.
  final int? ttlSecs;

  Map<String, Object?> toJson() => {
    'decision': decision.name,
    if (scope != null) 'scope': scope!.toJson(),
    if (ttlSecs != null) 'ttl_secs': ttlSecs,
  };
}

// ---- grants ----

class GrantView {
  const GrantView({
    required this.grantId,
    required this.ownerId,
    required this.ownerName,
    required this.guestName,
    required this.guestFingerprint,
    required this.guestPublicKey,
    required this.scope,
    required this.createdAt,
    required this.expiresAt,
    required this.state,
    required this.usage,
  });

  final String grantId;
  final String ownerId;
  final String ownerName;
  final String guestName;
  final String guestFingerprint;
  final String guestPublicKey;
  final GrantScope scope;
  final int createdAt;
  final int expiresAt;
  final GrantState state;
  final MeterView usage;

  factory GrantView.build(GrantRuntime rt, String ownerName, int now) {
    final g = rt.grant;
    return GrantView(
      grantId: g.grantId,
      ownerId: g.ownerId,
      ownerName: ownerName,
      guestName: g.guestName,
      guestFingerprint: g.guestFingerprint,
      guestPublicKey: g.guestPublicKey,
      scope: g.scope,
      createdAt: g.createdAt,
      expiresAt: g.expiresAt,
      state: g.state(now),
      usage: rt.view(now),
    );
  }

  factory GrantView.fromJson(Object? json) {
    final o = _o(json, 'grant');
    return GrantView(
      grantId: _s(o, 'grant_id'),
      ownerId: _s(o, 'owner_id'),
      ownerName: _s(o, 'owner_name', ''),
      guestName: _s(o, 'guest_name', ''),
      guestFingerprint: _s(o, 'guest_fingerprint', ''),
      guestPublicKey: _s(o, 'guest_public_key'),
      scope: GrantScope.fromJson(o['scope']),
      createdAt: _i(o, 'created_at'),
      expiresAt: _i(o, 'expires_at'),
      state: GrantState.parse(o['state']),
      usage: MeterView.fromJson(o['usage']),
    );
  }

  Map<String, Object?> toJson() => {
    'grant_id': grantId,
    'owner_id': ownerId,
    'owner_name': ownerName,
    'guest_name': guestName,
    'guest_fingerprint': guestFingerprint,
    'guest_public_key': guestPublicKey,
    'scope': scope.toJson(),
    'created_at': createdAt,
    'expires_at': expiresAt,
    'state': state.name,
    'usage': usage.toJson(),
  };

  /// The grant record the owner agent keeps (`OwnerAgent.addGrant`) for an approved view.
  Grant toGrant() => Grant(
    grantId: grantId,
    ownerId: ownerId,
    guestPublicKey: guestPublicKey,
    guestFingerprint: guestFingerprint,
    guestName: guestName,
    scope: scope,
    createdAt: createdAt,
    expiresAt: expiresAt,
    paused: state == GrantState.paused,
  );
}

/// `GET /v1/collab/owner/grants`.
List<GrantView> parseGrantList(Object? json) =>
    _list(json, 'grants', GrantView.fromJson);

class GrantUpdate {
  const GrantUpdate({this.paused, this.scope, this.ttlSecs});

  final bool? paused;

  /// Replaces the whole scope; validated like an approval.
  final GrantScope? scope;

  /// New lifetime counted from now (extends or shortens).
  final int? ttlSecs;

  Map<String, Object?> toJson() => {
    if (paused != null) 'paused': paused,
    if (scope != null) 'scope': scope!.toJson(),
    if (ttlSecs != null) 'ttl_secs': ttlSecs,
  };
}

/// One line of a grant's usage log. Never contains prompt or response text.
class UsageEntry {
  const UsageEntry({
    required this.time,
    required this.model,
    required this.promptTokens,
    required this.completionTokens,
    required this.status,
  });

  final int time;
  final String model;
  final int promptTokens;
  final int completionTokens;
  final int status;

  factory UsageEntry.fromJson(Object? json) {
    final o = _o(json, 'usage entry');
    return UsageEntry(
      time: _i(o, 'time'),
      model: _s(o, 'model'),
      promptTokens: _i(o, 'prompt_tokens'),
      completionTokens: _i(o, 'completion_tokens'),
      status: _i(o, 'status'),
    );
  }
}

/// `GET /v1/collab/owner/grants/{id}/usage`.
List<UsageEntry> parseUsageList(Object? json) =>
    _list(json, 'entries', UsageEntry.fromJson);

// ---- owner socket frames ----

/// Relay to owner agent, as JSON text frames of the WebSocket.
sealed class RelayFrame {
  const RelayFrame();

  /// Reads one text frame. Null for a frame type this version does not know (it must be ignored);
  /// throws [FormatException] for a known type with a wrong shape or for text that is not a JSON object.
  static RelayFrame? parse(String text) {
    final Object? v;
    try {
      v = jsonDecode(text);
    } on FormatException {
      throw const FormatException('frame is not JSON');
    }
    final o = _o(v, 'frame');
    switch (o['type']) {
      case 'hello':
        return HelloFrame(
          protocol: _i(o, 'protocol'),
          ownerId: _s(o, 'owner_id'),
        );
      case 'request_pending':
        return RequestPendingFrame(AccessRequestView.fromJson(o['request']));
      case 'request_updated':
        return RequestUpdatedFrame(
          requestId: _s(o, 'request_id'),
          status: RequestStatus.parse(o['status']),
        );
      case 'job':
        return JobFrame.fromJson(o);
      case 'job_cancel':
        return JobCancelFrame(_s(o, 'job_id'));
      default:
        return null;
    }
  }
}

class HelloFrame extends RelayFrame {
  const HelloFrame({required this.protocol, required this.ownerId});

  final int protocol;
  final String ownerId;
}

class RequestPendingFrame extends RelayFrame {
  const RequestPendingFrame(this.request);

  final AccessRequestView request;
}

class RequestUpdatedFrame extends RelayFrame {
  const RequestUpdatedFrame({required this.requestId, required this.status});

  final String requestId;
  final RequestStatus status;
}

class JobCancelFrame extends RelayFrame {
  const JobCancelFrame(this.jobId);

  final String jobId;
}

/// A guest request handed to the owner agent. [bodyB64] is the exact body the guest sent (standard base64).
class JobFrame extends RelayFrame {
  const JobFrame({
    required this.jobId,
    required this.grantId,
    required this.method,
    required this.path,
    required this.bodyB64,
    this.sig,
  });

  final String jobId;
  final String grantId;
  final String method;

  /// Path and query exactly as the guest sent them (the target of the signature).
  final String path;
  final String bodyB64;

  /// The guest's signature headers, if it sent them.
  final SigParts? sig;

  factory JobFrame.fromJson(Map<String, Object?> o) => JobFrame(
    jobId: _s(o, 'job_id'),
    grantId: _s(o, 'grant_id'),
    method: _s(o, 'method'),
    path: _s(o, 'path'),
    bodyB64: _s(o, 'body_b64'),
    sig: o['sig'] == null ? null : SigParts.fromJson(o['sig']),
  );

  Map<String, Object?> toJson() => {
    'type': 'job',
    'job_id': jobId,
    'grant_id': grantId,
    'method': method,
    'path': path,
    'body_b64': bodyB64,
    'sig': sig?.toJson(),
  };
}

/// Owner agent to relay. For each job either one [JobErrorFrame], or [JobHeadFrame], any number of
/// [JobChunkFrame], then [JobEndFrame].
sealed class OwnerFrame {
  const OwnerFrame(this.jobId);

  final String jobId;

  Map<String, Object?> toJson();

  String encode() => jsonEncode(toJson());
}

class JobHeadFrame extends OwnerFrame {
  const JobHeadFrame(super.jobId, {required this.status, this.contentType});

  final int status;
  final String? contentType;

  @override
  Map<String, Object?> toJson() => {
    'type': 'job_head',
    'job_id': jobId,
    'status': status,
    'content_type': contentType,
  };
}

class JobChunkFrame extends OwnerFrame {
  const JobChunkFrame(super.jobId, this.dataB64);

  final String dataB64;

  @override
  Map<String, Object?> toJson() => {
    'type': 'job_chunk',
    'job_id': jobId,
    'data_b64': dataB64,
  };
}

class JobEndFrame extends OwnerFrame {
  const JobEndFrame(super.jobId, this.usage);

  final TokenUsage usage;

  @override
  Map<String, Object?> toJson() => {
    'type': 'job_end',
    'job_id': jobId,
    'usage': usage.toJson(),
  };
}

class JobErrorFrame extends OwnerFrame {
  const JobErrorFrame(
    super.jobId, {
    required this.status,
    required this.code,
    required this.message,
  });

  final int status;
  final String code;
  final String message;

  @override
  Map<String, Object?> toJson() => {
    'type': 'job_error',
    'job_id': jobId,
    'status': status,
    'code': code,
    'message': message,
  };
}
