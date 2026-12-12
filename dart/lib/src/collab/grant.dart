/// A grant: what a guest may do with an owner's models, its lifecycle, and the checks made on every request.
library;

import 'meter.dart';
import 'scope.dart';

/// Lifecycle of a grant. `revoked` and `expired` are final; `paused` can be resumed.
///
/// ```text
/// (approved) -> active <-> paused
///                 |          |
///                 +-> expired (time) / revoked (owner), from any state
/// ```
enum GrantState {
  active,
  paused,
  expired,
  revoked;

  static GrantState parse(Object? v) {
    for (final s in values) {
      if (s.name == v) return s;
    }
    throw FormatException('unknown grant state: $v');
  }
}

String _str(Map o, String k) {
  final v = o[k];
  if (v is String) return v;
  throw FormatException('$k must be a string');
}

int _int(Map o, String k) {
  final v = o[k];
  if (v is int) return v;
  throw FormatException('$k must be an integer');
}

class Grant {
  Grant({
    required this.grantId,
    required this.ownerId,
    required this.guestPublicKey,
    required this.guestFingerprint,
    required this.guestName,
    required this.scope,
    required this.createdAt,
    required this.expiresAt,
    this.paused = false,
    this.revokedAt,
  });

  final String grantId;
  final String ownerId;

  /// The guest's Ed25519 public key (base64url) the grant is bound to.
  final String guestPublicKey;
  final String guestFingerprint;
  final String guestName;
  GrantScope scope;
  final int createdAt;
  int expiresAt;
  bool paused;
  int? revokedAt;

  /// Revoked beats expired beats paused.
  GrantState state(int now) {
    if (revokedAt != null) return GrantState.revoked;
    if (now >= expiresAt) return GrantState.expired;
    if (paused) return GrantState.paused;
    return GrantState.active;
  }

  /// Why the grant cannot be used right now, if it cannot.
  UseError? stateError(int now) => switch (state(now)) {
    GrantState.revoked => const UseError(UseErrorKind.grantRevoked),
    GrantState.expired => const UseError(UseErrorKind.grantExpired),
    GrantState.paused => const UseError(UseErrorKind.grantPaused),
    GrantState.active => null,
  };

  factory Grant.fromJson(Object? json) {
    if (json is! Map) throw const FormatException('grant must be an object');
    final paused = json['paused'];
    final revoked = json['revoked_at'];
    if (paused != null && paused is! bool) {
      throw const FormatException('paused must be a boolean');
    }
    if (revoked != null && revoked is! int) {
      throw const FormatException('revoked_at must be an integer');
    }
    return Grant(
      grantId: _str(json, 'grant_id'),
      ownerId: _str(json, 'owner_id'),
      guestPublicKey: _str(json, 'guest_public_key'),
      guestFingerprint: _str(json, 'guest_fingerprint'),
      guestName: _str(json, 'guest_name'),
      scope: GrantScope.fromJson(json['scope']),
      createdAt: _int(json, 'created_at'),
      expiresAt: _int(json, 'expires_at'),
      paused: paused as bool? ?? false,
      revokedAt: revoked as int?,
    );
  }

  Map<String, Object?> toJson() => {
    'grant_id': grantId,
    'owner_id': ownerId,
    'guest_public_key': guestPublicKey,
    'guest_fingerprint': guestFingerprint,
    'guest_name': guestName,
    'scope': scope.toJson(),
    'created_at': createdAt,
    'expires_at': expiresAt,
    'paused': paused,
    'revoked_at': revokedAt,
  };
}

/// What a request asks for, as far as the grant is concerned.
class UseRequest {
  const UseRequest({
    required this.model,
    required this.route,
    required this.usesTools,
    required this.estimatedTokens,
  });

  final String model;
  final String route;
  final bool usesTools;

  /// Estimated cost in tokens that is reserved until the request finishes.
  final int estimatedTokens;
}

/// A grant together with its meter: the unit both the relay and the owner agent keep per grant.
///
/// The JSON form ([toJson]) holds no reservations, no token and no key.
class GrantRuntime {
  GrantRuntime(this.grant, [Meter? meter]) : meter = meter ?? Meter();

  final Grant grant;
  final Meter meter;

  /// State checks, then scope checks (no metering, nothing reserved). Throws [UseError].
  void check(int now, UseRequest req) {
    final stateError = grant.stateError(now);
    if (stateError != null) throw stateError;
    if (!grant.scope.allowsRoute(req.route)) {
      throw const UseError(UseErrorKind.routeNotGranted);
    }
    if (!grant.scope.allowsModel(req.model)) {
      throw const UseError(UseErrorKind.modelNotGranted);
    }
    if (req.usesTools && !grant.scope.allowTools) {
      throw const UseError(UseErrorKind.toolsNotAllowed);
    }
  }

  /// [check], then the meter. Nothing is reserved on failure. Throws [UseError].
  Ticket admit(int now, UseRequest req) {
    check(now, req);
    return meter.admit(now, grant.scope, grant.createdAt, req.estimatedTokens);
  }

  void finish(int now, Ticket ticket, int actualTokens) =>
      meter.finish(now, grant.scope, grant.createdAt, ticket, actualTokens);

  void abort(Ticket ticket) => meter.abort(ticket);

  MeterView view(int now) => meter.view(now, grant.scope, grant.createdAt);

  factory GrantRuntime.fromJson(Object? json) {
    if (json is! Map)
      throw const FormatException('grant runtime must be an object');
    return GrantRuntime(
      Grant.fromJson(json['grant']),
      Meter.fromJson(json['meter']),
    );
  }

  Map<String, Object?> toJson() => {
    'grant': grant.toJson(),
    'meter': meter.toJson(),
  };
}
