import 'dart:async';
import 'dart:math';

import 'package:arce_ai_base/collab.dart';

import '../ai/provider_config.dart';
import '../ui/sharing_state.dart';
import 'provider_store.dart';
import 'sharing_messages.dart';
import 'sharing_secrets.dart';
import 'sharing_store.dart';

/// The ids of the providers that sharing adds to the Models screen. A provider of this kind is read-only: the key is
/// the grant token, which the person never types and never sees.
const sharedProviderPrefix = 'shared-';

bool isSharedProviderId(String id) => id.startsWith(sharedProviderPrefix);

/// Why a shared provider is never checked, listed or probed by the app: every such request would spend the owner's budget
/// (and the owner's key), which the owner gave for chatting.
const sharedNoCheckReason = '共有されたプロバイダは、確かめません（オーナーの予算を使うため）';

/// The guest side: asks an owner for access with an invitation, waits for the answer, keeps the token it is given (once)
/// in the secret store, and adds the provider `共有: <owner>` to the Models screen so that chat works as with any other
/// provider (base address = relay + /v1, key = the token).
///
/// Nothing here holds the owner's real key: the guest never has it.
class GuestSide {
  GuestSide({
    required this.store,
    required this.secrets,
    required this.providers,
    required this.clock,
    required this.relayFactory,
    required this.pollInterval,
    required this.onChanged,
    required this.toast,
    Random? random,
  }) : _random = random ?? Random.secure();

  final SharingStore store;
  final SharingSecrets secrets;
  final ProviderStore providers;
  final UnixClock clock;
  final RelayConnection Function(Uri) relayFactory;
  final Duration pollInterval;
  final void Function() onChanged;
  final void Function(String) toast;
  final Random _random;

  List<GuestRecord> records = [];
  final Map<String, RelayConnection> _relays = {};
  final Map<String, GuestClient> _clients = {};

  /// The tokens, as the Models screen's provider holds them too (an edit of that key is undone).
  final Map<String, String> _tokens = {};

  /// A token that was handed over but could not be written to the secret store yet: it is shown once, so it is kept
  /// here and written again until it works.
  final Map<String, String> _held = {};

  /// What went wrong last for a record, in words (not saved).
  final Map<String, String> _problems = {};
  Timer? _timer;
  bool _ticking = false;
  bool _disposed = false;

  // ------------------------------------------------------------------------------------------------ load

  Future<void> load() async {
    records = store.loadGuests();
    var changed = false;
    for (final rec in List.of(records)) {
      if (rec.phase != GuestPhase.approved) continue;
      String? token;
      try {
        token = await secrets.read(SharingSecretNames.guestToken(rec.localId));
      } on Object {
        token = null;
      }
      if (token == null || token.isEmpty) {
        // the secret store lost it (or was reset): the access cannot be used, and it cannot be had again
        rec.phase = GuestPhase.lost;
        _removeProvider(rec);
        changed = true;
        continue;
      }
      _tokens[rec.localId] = token;
      final config = providers.byId(rec.providerId);
      if (config == null) {
        // the provider was removed while the app was closed: that was "leave"
        await _forget(rec, removeProvider: false);
        changed = true;
        continue;
      }
      if (providers.keyOf(rec.providerId) != token) await providers.setKey(rec.providerId, token);
    }
    if (changed) await _persist();
    _schedule();
  }

  // ------------------------------------------------------------------------------------------------ views

  List<AccessRequest> requests() {
    return [
      for (final rec in records)
        if (rec.phase != GuestPhase.approved)
          AccessRequest(
            id: rec.localId,
            who: rec.ownerName.isNotEmpty ? rec.ownerName : _relayLabel(rec),
            providerLabel: Uri.tryParse(rec.relayUrl)?.host ?? rec.relayUrl,
            at: DateTime.fromMillisecondsSinceEpoch(rec.createdAt * 1000),
            phase: switch (rec.phase) {
              GuestPhase.denied => RequestPhase.denied,
              GuestPhase.expired => RequestPhase.expired,
              GuestPhase.cancelled => RequestPhase.cancelled,
              GuestPhase.lost => RequestPhase.lost,
              _ => RequestPhase.pending,
            },
            detail: _requestDetail(rec),
            note: rec.note,
            expiresAt: rec.expiresAt == null ? null : DateTime.fromMillisecondsSinceEpoch(rec.expiresAt! * 1000),
          ),
    ];
  }

  String _relayLabel(GuestRecord rec) {
    final host = Uri.tryParse(rec.relayUrl)?.host ?? rec.relayUrl;
    final id = rec.ownerId.length > 12 ? '${rec.ownerId.substring(0, 12)}…' : rec.ownerId;
    return '$id（$host）';
  }

  String _requestDetail(GuestRecord rec) {
    final problem = _problems[rec.localId];
    switch (rec.phase) {
      case GuestPhase.pending:
        return problem == null ? '返事待ち' : '返事待ち。$problem';
      case GuestPhase.denied:
        return '断られました。必要なら、もう一度申請してください';
      case GuestPhase.expired:
        return '期限が切れました。もう一度申請してください';
      case GuestPhase.cancelled:
        return '取り下げました';
      case GuestPhase.lost:
        return problem ?? 'トークンを受け取れませんでした（リレーが再起動した可能性があります）。もう一度申請してください';
      case GuestPhase.approved:
        return '';
    }
  }

  List<SharedProvider> shared() {
    return [
      for (final rec in records)
        if (rec.phase == GuestPhase.approved) _sharedOf(rec),
    ];
  }

  SharedProvider _sharedOf(GuestRecord rec) {
    final status = switch (rec.grantState) {
      'paused' => ShareStatus.paused,
      'expired' => ShareStatus.expired,
      'revoked' => ShareStatus.revoked,
      _ => ShareStatus.active,
    };
    final detail = switch (status) {
      ShareStatus.paused => 'オーナーが一時停止しています。再開されるまで使えません',
      ShareStatus.expired => '期限が切れました。もう一度申請してください',
      ShareStatus.revoked => 'オーナーに取り消されました。もう一度申請してください',
      ShareStatus.active => '',
    };
    return SharedProvider(
      id: rec.localId,
      label: _label(rec.ownerName),
      ownerName: rec.ownerName.isEmpty ? 'オーナー' : rec.ownerName,
      expiresAt: rec.grantExpiresAt == null ? null : DateTime.fromMillisecondsSinceEpoch(rec.grantExpiresAt! * 1000),
      providerId: rec.providerId,
      status: status,
      detail: detail,
      models: rec.models,
      remainingTokens: rec.remainingTokens,
      budgetTokens: rec.budgetTokens,
      windowEndsAt: rec.windowEndsAt == null ? null : DateTime.fromMillisecondsSinceEpoch(rec.windowEndsAt! * 1000),
      problem: _problems[rec.localId] ?? '',
    );
  }

  static String _label(String ownerName) => '共有: ${ownerName.isEmpty ? 'オーナー' : ownerName}';

  bool get hasPending => records.any((r) => r.phase == GuestPhase.pending);

  // ------------------------------------------------------------------------------------------------ asking

  RelayConnection _relay(String url) => _relays.putIfAbsent(url, () => relayFactory(Uri.parse(url)));

  Future<GuestClient?> _client(GuestRecord rec) async {
    final cached = _clients[rec.localId];
    if (cached != null) return cached;
    String? seed;
    try {
      seed = await secrets.read(SharingSecretNames.guestSeed(rec.localId));
    } on Object {
      seed = null;
    }
    final key = seed == null ? null : KeyPair.fromSeedB64(seed);
    if (key == null) return null;
    return _clients[rec.localId] = GuestClient(rec.guestName, key: key);
  }

  String _newLocalId() {
    const hex = '0123456789abcdef';
    return List.generate(10, (_) => hex[_random.nextInt(16)]).join();
  }

  /// Asks the owner of [inviteText] for access. The key pair is made here and its seed goes to the secret store before
  /// anything is sent, so the answer can be collected after a restart.
  Future<String> request(String inviteText, {String guestName = '', String note = ''}) async {
    final invite = Invite.parse(inviteText);
    if (invite == null) {
      return '招待を読めません。ainum-collab://invite?… で始まる文を、全部そのまま貼ってください';
    }
    final problem = relayAddressProblem(invite.relayUrl);
    if (problem != null) return problem;
    final relayUrl = invite.relayUrl.toString().replaceAll(RegExp(r'/+$'), '');
    if (records.any((r) => r.phase == GuestPhase.pending && r.ownerId == invite.ownerId && r.relayUrl == relayUrl)) {
      return 'この相手には、もう申請しています。返事を待つか、申請を取り下げてからやり直してください';
    }
    var name = guestName.trim().isEmpty ? 'ゲスト' : guestName.trim();
    if (name.runes.length > maxGuestNameChars) name = String.fromCharCodes(name.runes.take(maxGuestNameChars));
    var text = note.trim();
    if (text.runes.length > maxNoteChars) text = String.fromCharCodes(text.runes.take(maxNoteChars));
    final client = GuestClient(name);
    final localId = _newLocalId();
    try {
      await secrets.write(SharingSecretNames.guestSeed(localId), client.key.seed);
    } on Object {
      return 'この端末の安全な領域に、キーを保存できません。端末のロックとキーストアの設定を確かめてください';
    }
    final AccessRequestCreated created;
    try {
      created = await GuestApi(_relay(relayUrl), client, clock: clock).requestAccess(invite.ownerId, invite.pairingCode, note: text);
    } on Object catch (e) {
      await _quietDelete(SharingSecretNames.guestSeed(localId));
      return describeFailure(e, SharingCall.guestRequest);
    }
    _clients[localId] = client;
    records.add(GuestRecord(
      localId: localId,
      relayUrl: relayUrl,
      ownerId: invite.ownerId,
      guestName: name,
      note: text,
      requestId: created.requestId,
      createdAt: clock.now(),
      expiresAt: created.expiresAt,
    ));
    await _persist();
    onChanged();
    unawaited(_tick());
    return '申請しました。オーナーの返事を待っています（この画面を閉じても待てます）';
  }

  // ------------------------------------------------------------------------------------------------ waiting

  void _schedule() {
    _timer?.cancel();
    _timer = null;
    if (_disposed || !hasPending) return;
    _timer = Timer(pollInterval, () => unawaited(_tick()));
  }

  /// Looks at every request that waits, once.
  Future<void> _tick() async {
    if (_ticking || _disposed) return;
    _ticking = true;
    try {
      for (final rec in List.of(records)) {
        if (_disposed) return;
        if (rec.phase != GuestPhase.pending) continue;
        await _pollOne(rec);
      }
    } finally {
      _ticking = false;
      _schedule();
    }
  }

  Future<void> _pollOne(GuestRecord rec) async {
    final client = await _client(rec);
    if (client == null) {
      rec.phase = GuestPhase.lost;
      _problems[rec.localId] = 'この端末のキーが見つかりません。もう一度申請してください';
      await _persist();
      onChanged();
      return;
    }
    final GuestRequestStatus status;
    try {
      status = await GuestApi(_relay(rec.relayUrl), client, clock: clock).pollRequest(rec.requestId);
    } on CollabApiException catch (e) {
      if (e.status == 404) {
        rec.phase = GuestPhase.expired;
        _problems.remove(rec.localId);
        await _persist();
      } else {
        _problems[rec.localId] = describeFailure(e, SharingCall.guestPoll);
      }
      onChanged();
      return;
    } on Object catch (e) {
      _problems[rec.localId] = describeFailure(e, SharingCall.guestPoll);
      onChanged();
      return;
    }
    _problems.remove(rec.localId);
    switch (status.status) {
      case RequestStatus.pending:
        onChanged();
      case RequestStatus.approved:
        await _accept(rec, client, status);
      case RequestStatus.denied:
        rec.phase = GuestPhase.denied;
        await _persist();
        onChanged();
      case RequestStatus.expired:
        rec.phase = GuestPhase.expired;
        await _persist();
        onChanged();
      case RequestStatus.cancelled:
        rec.phase = GuestPhase.cancelled;
        await _persist();
        onChanged();
    }
  }

  /// The request was approved: the token is in the answer once. It is written to the secret store BEFORE anything else.
  Future<void> _accept(GuestRecord rec, GuestClient client, GuestRequestStatus status) async {
    var token = status.tokenState == TokenState.issued ? status.token : null;
    token ??= _held[rec.localId];
    if (token == null) {
      // nothing to collect: it was given before (and this device lost it) or the relay restarted
      String? stored;
      try {
        stored = await secrets.read(SharingSecretNames.guestToken(rec.localId));
      } on Object {
        stored = null;
      }
      if (stored == null || stored.isEmpty) {
        rec.phase = GuestPhase.lost;
        await _persist();
        onChanged();
        return;
      }
      token = stored;
    } else {
      try {
        await secrets.write(SharingSecretNames.guestToken(rec.localId), token);
        _held.remove(rec.localId);
      } on Object {
        _held[rec.localId] = token;
        _problems[rec.localId] = '許可されましたが、トークンを安全な領域に保存できません。端末のロックとキーストアの設定を確かめてください。この画面を開いたままにしてください';
        onChanged();
        return;
      }
    }
    _tokens[rec.localId] = token;
    final grant = status.grant;
    List<String> models = grant?.scope.models ?? const [];
    try {
      final listed = await GuestApi(_relay(rec.relayUrl), client, clock: clock).models(token);
      if (listed.isNotEmpty) models = listed;
    } on Object {
      // the grant itself already names them
    }
    rec.grantId = grant?.grantId ?? '';
    rec.providerId = '$sharedProviderPrefix${rec.localId}';
    if (grant != null) _apply(rec, grant);
    rec.models = models;
    rec.grantState = grant?.state.name ?? 'active';
    await providers.setKey(rec.providerId, token);
    await providers.save(_configOf(rec, grant?.scope.allowTools ?? false, null));
    // only now: while the provider is being added the listeners must not take it for a removed one
    rec.phase = GuestPhase.approved;
    await _persist();
    onChanged();
    toast('${rec.ownerName.isEmpty ? 'オーナー' : rec.ownerName} さんが許可しました。モデル設定に「${_label(rec.ownerName)}」を追加しました');
  }

  ProviderConfig _configOf(GuestRecord rec, bool tools, ProviderConfig? before) {
    final models = [
      for (final id in rec.models) before?.modelById(id) ?? ModelConfig(id: id, name: id),
    ];
    final base = '${rec.relayUrl.replaceAll(RegExp(r'/+$'), '')}/v1';
    return (before ?? ProviderConfig(id: rec.providerId, label: '', baseUrl: base)).copyWith(
      label: _label(rec.ownerName),
      baseUrl: base,
      models: models,
      supportsTools: tools,
      // the list is what the grant says; it is read again with the budget, not by the Models screen
      autoFetchModels: false,
    );
  }

  void _apply(GuestRecord rec, GrantView grant) {
    if (grant.ownerName.isNotEmpty) rec.ownerName = grant.ownerName;
    rec.grantId = grant.grantId;
    rec.grantState = grant.state.name;
    rec.grantExpiresAt = grant.expiresAt;
    rec.remainingTokens = grant.usage.remainingTokens;
    rec.budgetTokens = grant.scope.budget.tokens;
    rec.windowEndsAt = grant.usage.windowEndsAt;
  }

  // ------------------------------------------------------------------------------------------------ looking again

  /// Reads the grant of every approved access again (budget, expiry, state, the model list), and the waiting requests.
  Future<String> refresh() async {
    await _tick();
    var tried = 0;
    var failed = 0;
    for (final rec in List.of(records)) {
      if (rec.phase != GuestPhase.approved) continue;
      tried++;
      if (!await _refreshOne(rec)) failed++;
    }
    await _persist();
    onChanged();
    if (tried == 0) return hasPending ? '返事を待っています' : '更新しました';
    if (failed == 0) return '更新しました';
    return failed == tried ? 'リレーから読めませんでした。つながりを確かめてください' : '一部をリレーから読めませんでした。つながりを確かめてください';
  }

  Future<bool> _refreshOne(GuestRecord rec) async {
    final token = _tokens[rec.localId];
    final client = await _client(rec);
    if (token == null || client == null) return false;
    final api = GuestApi(_relay(rec.relayUrl), client, clock: clock);
    try {
      final view = await api.grant(token);
      _apply(rec, view);
      _problems.remove(rec.localId);
      var models = view.scope.models;
      try {
        final listed = await api.models(token);
        if (listed.isNotEmpty) models = listed;
      } on Object {
        // the grant's own list is the same
      }
      final before = providers.byId(rec.providerId);
      if (before != null && (!_sameList(models, rec.models) || before.supportsTools != view.scope.allowTools)) {
        rec.models = models;
        await providers.save(_configOf(rec, view.scope.allowTools, before));
      } else {
        rec.models = models;
      }
      return true;
    } on CollabApiException catch (e) {
      if (e.status == 401) {
        rec.grantState = e.code == 'grant_expired' ? 'expired' : 'revoked';
        _problems.remove(rec.localId);
        return true;
      }
      _problems[rec.localId] = describeFailure(e, SharingCall.guestRead);
      return false;
    } on Object catch (e) {
      _problems[rec.localId] = describeFailure(e, SharingCall.guestRead);
      return false;
    }
  }

  static bool _sameList(List<String> a, List<String> b) {
    if (a.length != b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (a[i] != b[i]) return false;
    }
    return true;
  }

  // ------------------------------------------------------------------------------------------------ giving up

  /// Withdraws a request that waits, or clears one that ended. The relay is told first for a request that waits.
  Future<String> dismiss(String localId) async {
    final rec = _byLocal(localId);
    if (rec == null) return 'その申請は、もうありません';
    if (rec.phase == GuestPhase.pending) {
      final client = await _client(rec);
      if (client != null) {
        try {
          await GuestApi(_relay(rec.relayUrl), client, clock: clock).cancelRequest(rec.requestId);
        } on CollabApiException catch (e) {
          // already decided or gone: nothing is left to withdraw
          if (e.status != 404 && e.status != 409) return describeFailure(e, SharingCall.guestRequest);
        } on Object catch (e) {
          return '${describeFailure(e, SharingCall.guestRequest)}（申請は、まだ残っています）';
        }
      }
    }
    await _forget(rec, removeProvider: true);
    await _persist();
    onChanged();
    return rec.phase == GuestPhase.pending ? '申請を取り下げました' : '消しました';
  }

  /// Stops using a shared provider: the provider goes (with its key) and so do the token and the key of this device. The
  /// owner is not told (a guest cannot end an access); the owner may take it back at the relay.
  Future<String> leave(String localId) async {
    final rec = _byLocal(localId);
    if (rec == null) return 'その共有は、もうありません';
    await _forget(rec, removeProvider: true);
    await _persist();
    onChanged();
    return '共有をやめました。モデル設定から「${_label(rec.ownerName)}」を外し、トークンを消しました';
  }

  GuestRecord? _byLocal(String id) {
    for (final r in records) {
      if (r.localId == id) return r;
    }
    return null;
  }

  Future<void> _forget(GuestRecord rec, {required bool removeProvider}) async {
    // out of the list first: the provider's removal tells the listeners, which must not find it half gone
    records.remove(rec);
    _tokens.remove(rec.localId);
    _held.remove(rec.localId);
    _clients.remove(rec.localId);
    _problems.remove(rec.localId);
    if (removeProvider) _removeProvider(rec);
    await _quietDelete(SharingSecretNames.guestToken(rec.localId));
    await _quietDelete(SharingSecretNames.guestSeed(rec.localId));
  }

  void _removeProvider(GuestRecord rec) {
    if (rec.providerId.isNotEmpty && providers.byId(rec.providerId) != null) {
      unawaited(providers.remove(rec.providerId));
    }
  }

  Future<void> _quietDelete(String name) async {
    try {
      await secrets.delete(name);
    } on Object {
      // nothing more can be done about a secret store that refuses
    }
  }

  // ------------------------------------------------------------------------------------------------ the Models screen

  /// The providers changed: a shared provider that was removed there is "leave"; a key typed over the token is undone.
  void providersChanged() {
    if (_disposed) return;
    var gone = false;
    for (final rec in List.of(records)) {
      if (rec.phase != GuestPhase.approved || rec.providerId.isEmpty) continue;
      final config = providers.byId(rec.providerId);
      if (config == null) {
        unawaited(_forget(rec, removeProvider: false).then((_) => _persist()).then((_) => onChanged()));
        gone = true;
        continue;
      }
      final token = _tokens[rec.localId];
      if (token != null && providers.keyOf(rec.providerId) != token) unawaited(providers.setKey(rec.providerId, token));
    }
    if (gone) onChanged();
  }

  // ------------------------------------------------------------------------------------------------ housekeeping

  Future<void> _persist() => store.saveGuests(records);

  void dispose() {
    _disposed = true;
    _timer?.cancel();
    for (final relay in _relays.values) {
      relay.close();
    }
    _relays.clear();
  }
}
