import 'dart:convert';

import 'package:arce_ai_base/collab.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// What the sharing keeps of itself in shared preferences: three small JSON documents. No secret is in them (the keys
/// and the token are in `SharingSecrets`), and no prompt or answer: only who, where and how much.

/// This device as an owner: registered with one relay.
class OwnerRecord {
  OwnerRecord({
    required this.ownerId,
    required this.relayUrl,
    required this.name,
    required this.createdAt,
    Set<String>? pendingRevokes,
  }) : pendingRevokes = pendingRevokes ?? <String>{};

  final String ownerId;
  final String relayUrl;
  final String name;
  final int createdAt;

  /// Grants this device refuses already, but the relay was not told of yet (it was out of reach): told again at the
  /// next connection.
  final Set<String> pendingRevokes;

  Map<String, Object?> toJson() => {
        'ownerId': ownerId,
        'relayUrl': relayUrl,
        'name': name,
        'createdAt': createdAt,
        if (pendingRevokes.isNotEmpty) 'pendingRevokes': pendingRevokes.toList()..sort(),
      };

  static OwnerRecord? fromJson(Object? json) {
    if (json is! Map) return null;
    final id = json['ownerId'];
    final url = json['relayUrl'];
    final name = json['name'];
    if (id is! String || url is! String || name is! String || id.isEmpty || url.isEmpty) return null;
    final created = json['createdAt'];
    final pending = json['pendingRevokes'];
    return OwnerRecord(
      ownerId: id,
      relayUrl: url,
      name: name,
      createdAt: created is int ? created : 0,
      pendingRevokes: {if (pending is List) for (final e in pending) if (e is String) e},
    );
  }
}

/// The phase of a request this device made (as the relay told it last).
enum GuestPhase {
  pending,
  approved,
  denied,
  expired,
  cancelled,

  /// Approved, but the token was not collected (the relay restarted, or it was already given): ask again.
  lost;

  static GuestPhase parse(Object? v) {
    for (final p in values) {
      if (p.name == v) return p;
    }
    return GuestPhase.pending;
  }
}

/// One thing this device asked an owner for, and, once it was approved, what it got.
class GuestRecord {
  GuestRecord({
    required this.localId,
    required this.relayUrl,
    required this.ownerId,
    required this.guestName,
    required this.note,
    required this.requestId,
    required this.createdAt,
    this.expiresAt,
    this.phase = GuestPhase.pending,
    this.ownerName = '',
    this.grantId = '',
    this.providerId = '',
    this.models = const [],
    this.grantState = '',
    this.grantExpiresAt,
    this.remainingTokens,
    this.budgetTokens,
    this.windowEndsAt,
  });

  /// Names this record's secrets and its provider (`shared-<localId>`); not secret.
  final String localId;
  final String relayUrl;
  final String ownerId;
  final String guestName;
  final String note;
  final String requestId;
  final int createdAt;
  final int? expiresAt;
  GuestPhase phase;
  String ownerName;
  String grantId;

  /// The provider in the Models screen (set once the access is approved).
  String providerId;
  List<String> models;

  /// What the relay said last: active, paused, expired, revoked.
  String grantState;
  int? grantExpiresAt;
  int? remainingTokens;
  int? budgetTokens;
  int? windowEndsAt;

  Map<String, Object?> toJson() => {
        'localId': localId,
        'relayUrl': relayUrl,
        'ownerId': ownerId,
        'guestName': guestName,
        'note': note,
        'requestId': requestId,
        'createdAt': createdAt,
        if (expiresAt != null) 'expiresAt': expiresAt,
        'phase': phase.name,
        'ownerName': ownerName,
        if (grantId.isNotEmpty) 'grantId': grantId,
        if (providerId.isNotEmpty) 'providerId': providerId,
        if (models.isNotEmpty) 'models': models,
        if (grantState.isNotEmpty) 'grantState': grantState,
        if (grantExpiresAt != null) 'grantExpiresAt': grantExpiresAt,
        if (remainingTokens != null) 'remainingTokens': remainingTokens,
        if (budgetTokens != null) 'budgetTokens': budgetTokens,
        if (windowEndsAt != null) 'windowEndsAt': windowEndsAt,
      };

  static GuestRecord? fromJson(Object? json) {
    if (json is! Map) return null;
    String s(String k) => json[k] is String ? json[k] as String : '';
    int? i(String k) => json[k] is int ? json[k] as int : null;
    final local = s('localId');
    final relay = s('relayUrl');
    final owner = s('ownerId');
    if (local.isEmpty || relay.isEmpty || owner.isEmpty) return null;
    final models = json['models'];
    return GuestRecord(
      localId: local,
      relayUrl: relay,
      ownerId: owner,
      guestName: s('guestName'),
      note: s('note'),
      requestId: s('requestId'),
      createdAt: i('createdAt') ?? 0,
      expiresAt: i('expiresAt'),
      phase: GuestPhase.parse(json['phase']),
      ownerName: s('ownerName'),
      grantId: s('grantId'),
      providerId: s('providerId'),
      models: [if (models is List) for (final e in models) if (e is String) e],
      grantState: s('grantState'),
      grantExpiresAt: i('grantExpiresAt'),
      remainingTokens: i('remainingTokens'),
      budgetTokens: i('budgetTokens'),
      windowEndsAt: i('windowEndsAt'),
    );
  }
}

class SharingStore {
  SharingStore(this._prefs);

  final SharedPreferences _prefs;

  static const ownerKey = 'sharing.owner.v1';
  static const agentKey = 'sharing.agent.v1';
  static const guestKey = 'sharing.guest.v1';

  OwnerRecord? loadOwner() {
    try {
      final raw = _prefs.getString(ownerKey);
      return raw == null ? null : OwnerRecord.fromJson(jsonDecode(raw));
    } on FormatException {
      return null;
    }
  }

  Future<void> saveOwner(OwnerRecord? record) => record == null ? _prefs.remove(ownerKey).then((_) {}) : _prefs.setString(ownerKey, jsonEncode(record.toJson()));

  /// The owner agent's grants with their meters (no key, no token). Null when none was saved or it is damaged: the
  /// agent then starts without grants (a damaged note must not stop the app).
  AgentState? loadAgent() {
    try {
      final raw = _prefs.getString(agentKey);
      return raw == null ? null : AgentState.fromJson(jsonDecode(raw));
    } on FormatException {
      return null;
    }
  }

  Future<void> saveAgent(AgentState? state) => state == null ? _prefs.remove(agentKey).then((_) {}) : _prefs.setString(agentKey, jsonEncode(state.toJson()));

  List<GuestRecord> loadGuests() {
    try {
      final raw = _prefs.getString(guestKey);
      if (raw == null) return [];
      final json = jsonDecode(raw);
      if (json is! List) return [];
      return [for (final e in json) ?GuestRecord.fromJson(e)];
    } on FormatException {
      return [];
    }
  }

  Future<void> saveGuests(List<GuestRecord> records) => _prefs.setString(guestKey, jsonEncode([for (final r in records) r.toJson()]));
}
