import 'dart:async';

import 'package:arce_ai_base/collab.dart';

import '../ai/provider_config.dart';
import '../core/secret_placeholders.dart' show SecretHosts;
import '../ui/sharing_state.dart';
import 'provider_store.dart';
import 'settings.dart';
import 'sharing_guest.dart' show isSharedProviderId;
import 'sharing_messages.dart';
import 'sharing_secrets.dart';
import 'sharing_store.dart';

/// The ceilings of what an owner gives (the limits every approval and every change is checked against; above them it
/// is refused, never lowered). The form shows the same numbers.
const ownerCaps = ScopeCaps();

const ScopeLimits ownerLimits = ScopeLimits(
  maxModels: 16,
  maxBudgetTokens: 5000000,
  maxRequestsPerMinute: 120,
  maxConcurrency: 4,
  minTtlSecs: 300,
  maxTtlSecs: 30 * 86400,
  allowTools: true,
);

/// The real API key, from the app's provider store, at the moment of a call and not before. It is never copied
/// anywhere else: the agent hands it to the one upstream request.
class _ProviderKeys implements KeyLookup {
  _ProviderKeys(this._providers);

  final ProviderStore _providers;

  @override
  SecretString? lookup(String upstreamId) {
    final key = _providers.keyOf(upstreamId).trim();
    return key.isEmpty ? null : SecretString(key);
  }
}

/// The owner side: this device registered with a relay as an owner, the Owner Agent that answers the guests' calls with
/// the owner's own key while sharing is on, the requests that wait, and the accesses that were given.
///
/// The agent keeps its own copy of every grant (and enforces it again), so the relay is trusted for availability and not
/// for what may be spent. The saved state of the agent is the list of grants with their meters: no key, no token.
class OwnerSide implements OwnerSocketListener {
  OwnerSide({
    required this.store,
    required this.secrets,
    required this.settings,
    required this.providers,
    required this.clock,
    required this.relayFactory,
    required this.allowInsecureUpstream,
    required this.onChanged,
    required this.onPending,
    required this.initialBackoff,
    required this.maxBackoff,
    this.saveDelay = const Duration(milliseconds: 400),
  });

  final SharingStore store;
  final SharingSecrets secrets;
  final SettingsStore settings;
  final ProviderStore providers;
  final UnixClock clock;
  final RelayConnection Function(Uri) relayFactory;

  /// Whether the owner allowed a provider on an `http` or a private address to be called for the guests (the setting of
  /// the app's other calls that carry a secret). Off by default.
  final bool Function() allowInsecureUpstream;
  final void Function() onChanged;

  /// A request came in (or was sent again after a reconnect): the service decides whether to notify.
  final void Function(AccessRequestView) onPending;
  final Duration initialBackoff;
  final Duration maxBackoff;
  final Duration saveDelay;

  OwnerRecord? record;
  KeyPair? _key;
  RelayConnection? _relay;
  OwnerApi? _api;
  OwnerAgent? agent;
  OpenAiUpstream? _upstream;
  OwnerSocket? _socket;
  StreamSubscription<OwnerSocketStatus>? _statusSub;
  OwnerSocketStatus _status = const OwnerSocketStatus(OwnerSocketState.stopped);
  final Map<String, AccessRequestView> pending = {};
  InviteInfo? freshInvite;
  String problem = '';
  List<ShareableModel> shareable = const [];
  Timer? _saveTimer;
  bool _busyFlushing = false;
  bool _disposed = false;

  bool get registered => record != null;
  bool get running => _socket != null;

  // ------------------------------------------------------------------------------------------------ load

  Future<void> load() async {
    record = store.loadOwner();
    final rec = record;
    if (rec == null) {
      refreshModels();
      return;
    }
    String? seed;
    try {
      seed = await secrets.read(SharingSecretNames.ownerSeed);
    } on Object {
      seed = null;
    }
    final key = seed == null ? null : KeyPair.fromSeedB64(seed);
    if (key == null) {
      problem = 'オーナーのキーが、この端末の安全な領域から読めません。登録を解除して、登録し直してください';
      return;
    }
    _attach(rec, key);
    sync();
  }

  /// Builds the agent (with the grants it saved) and the calls to the relay.
  void _attach(OwnerRecord rec, KeyPair key) {
    _key = key;
    final relayUri = Uri.parse(rec.relayUrl);
    _relay = relayFactory(relayUri);
    _api = OwnerApi(_relay!, OwnerClient(key, rec.ownerId), clock: clock);
    _upstream = OpenAiUpstream(endpoints: {});
    final a = OwnerAgent(
      config: OwnerAgentConfig(ownerId: rec.ownerId, ownerName: rec.name, models: {}, limits: ownerLimits),
      keys: _ProviderKeys(providers),
      upstream: _upstream!,
      clock: clock,
      onChanged: _saveSoon,
    );
    final saved = store.loadAgent();
    if (saved != null) {
      try {
        a.importState(saved);
      } on Object {
        problem = '保存してあった許可の記録を読めませんでした。許可中の一覧は空から始まります。必要なら、ゲストに申請し直してもらってください';
      }
    }
    agent = a;
    refreshModels();
  }

  // ------------------------------------------------------------------------------------------------ what can be shared

  /// The models of this device that could be handed out: only providers that are on, with a key, at an address that may
  /// carry it, and models that are on. Fills the agent's list (the next call sees it).
  void refreshModels() {
    final s = settings.value;
    final seen = <String>{};
    final list = <ShareableModel>[];
    final models = <String, String>{};
    final endpoints = <String, UpstreamEndpoint>{};
    final insecure = allowInsecureUpstream();
    for (final provider in providers.providers) {
      if (isSharedProviderId(provider.id)) continue; // what others share with this device is not passed on
      if (s.disabledProviders.contains(provider.id)) continue;
      final label = provider.label.isEmpty ? provider.id : provider.label;
      final reason = _providerReason(provider, insecure);
      for (final model in provider.models) {
        if (s.hiddenModels.contains('${provider.id}|${model.id}')) continue;
        var why = reason;
        if (why == null && !seen.add(model.id)) why = 'ほかのプロバイダと、モデルの名前が同じです';
        list.add(ShareableModel(id: model.id, providerLabel: label, available: why == null, reason: why ?? ''));
        if (why == null) {
          models[model.id] = provider.id;
          endpoints[provider.id] = UpstreamEndpoint(provider.baseUrl, allowLocalOrInsecure: insecure);
        }
      }
    }
    shareable = list;
    final a = agent;
    if (a != null) {
      a.config.models
        ..clear()
        ..addAll(models);
      _upstream!.endpoints
        ..clear()
        ..addAll(endpoints);
    }
  }

  String? _providerReason(ProviderConfig provider, bool insecure) {
    if (provider.api != ProviderApi.chatCompletions) return 'この通信方式のプロバイダは、共有できません';
    if (provider.headers.isNotEmpty) return '追加のヘッダがあるプロバイダは、共有できません';
    if (!providers.hasKey(provider.id)) return 'キーが未設定です。モデル設定で入れてください';
    final uri = Uri.tryParse(provider.baseUrl.trim());
    if (uri == null || uri.host.isEmpty) return 'アドレスが正しくありません';
    if (!insecure && SecretHosts.problem(provider.baseUrl, [uri.host]) != null) {
      return 'このアドレスには、キーを送れません（https の公開アドレスだけ）';
    }
    return null;
  }

  // ------------------------------------------------------------------------------------------------ running

  /// Starts or stops the socket to match the switch and the registration.
  void sync() {
    if (_disposed) return;
    final want = record != null && agent != null && _key != null && settings.value.sharingOwnerEnabled;
    if (want && _socket == null) {
      _start();
    } else if (!want && _socket != null) {
      unawaited(_stop());
    }
    onChanged();
  }

  void _start() {
    final rec = record!;
    final socket = OwnerSocket(
      relayUrl: Uri.parse(rec.relayUrl),
      client: OwnerClient(_key!, rec.ownerId),
      agent: agent!,
      listener: this,
      clock: clock,
      initialBackoff: initialBackoff,
      maxBackoff: maxBackoff,
    );
    _socket = socket;
    _status = const OwnerSocketStatus(OwnerSocketState.connecting);
    _statusSub = socket.statusChanges.listen(_onStatus);
    socket.start();
  }

  Future<void> _stop() async {
    final socket = _socket;
    if (socket == null) return;
    _socket = null;
    await _statusSub?.cancel();
    _statusSub = null;
    await socket.stop();
    _status = const OwnerSocketStatus(OwnerSocketState.stopped);
    pending.clear();
    await flush();
    if (!_disposed) onChanged();
  }

  void _onStatus(OwnerSocketStatus status) {
    _status = status;
    if (status.state == OwnerSocketState.connected) unawaited(_flushRevokes());
    if (!_disposed) onChanged();
  }

  /// The words under the switch.
  OwnerState view() {
    final rec = record;
    final s = settings.value;
    if (rec == null) {
      return OwnerState(
        available: true,
        link: OwnerLink.notRegistered,
        detail: problem.isNotEmpty ? problem : 'まだ登録していません。リレーに登録すると、招待を作れます',
        relayUrl: s.sharingRelayUrl,
        models: shareable,
      );
    }
    final OwnerLink link;
    String detail;
    if (_key == null) {
      link = OwnerLink.rejected;
      detail = problem;
    } else if (!s.sharingOwnerEnabled || _socket == null) {
      link = OwnerLink.off;
      detail = 'オフです。オンにすると、この端末が申請と呼び出しに答えます';
    } else {
      switch (_status.state) {
        case OwnerSocketState.connected:
          link = OwnerLink.connected;
        case OwnerSocketState.connecting || OwnerSocketState.stopped:
          link = OwnerLink.connecting;
        case OwnerSocketState.incompatible:
          link = OwnerLink.incompatible;
        case OwnerSocketState.backoff:
          link = (_status.error ?? '').startsWith('websocket') ? OwnerLink.rejected : OwnerLink.unreachable;
      }
      detail = ownerSocketText(_status);
    }
    return OwnerState(
      available: true,
      registered: true,
      enabled: s.sharingOwnerEnabled,
      link: link,
      detail: detail,
      relayUrl: rec.relayUrl,
      name: rec.name,
      models: shareable,
    );
  }

  // ------------------------------------------------------------------------------------------------ registering

  Future<String> register({required String relayUrl, required String name, String registrationCode = ''}) async {
    if (record != null) return 'すでに登録しています。やり直すときは、先に登録を解除してください';
    final trimmedUrl = relayUrl.trim().replaceAll(RegExp(r'/+$'), '');
    final uri = Uri.tryParse(trimmedUrl);
    final problemText = relayAddressProblem(uri);
    if (problemText != null) return problemText;
    final display = name.trim();
    if (display.isEmpty) return 'オーナーの名前を入れてください（ゲストに見える名前です）';
    if (display.runes.length > maxOwnerNameChars) return '名前は $maxOwnerNameChars 文字までです';
    final key = KeyPair.generate();
    try {
      await secrets.write(SharingSecretNames.ownerSeed, key.seed);
    } on Object {
      return 'この端末の安全な領域に、キーを保存できません。端末のロックとキーストアの設定を確かめてください';
    }
    final relay = relayFactory(uri!);
    final RegisterOwnerResponse registered;
    try {
      registered = await OwnerApi.register(
        relay,
        key,
        display,
        registrationCode: registrationCode.trim().isEmpty ? null : registrationCode.trim(),
        clock: clock,
      );
    } on Object catch (e) {
      relay.close();
      try {
        await secrets.delete(SharingSecretNames.ownerSeed);
      } on Object {
        // nothing more to do
      }
      return describeFailure(e, SharingCall.ownerRegister);
    }
    relay.close();
    final rec = OwnerRecord(ownerId: registered.ownerId, relayUrl: trimmedUrl, name: display, createdAt: clock.now());
    record = rec;
    problem = '';
    await store.saveOwner(rec);
    await settings.update((s) => s.copyWith(sharingRelayUrl: trimmedUrl));
    _attach(rec, key);
    freshInvite = _inviteOf(rec, registered.pairingCode);
    sync();
    return '登録しました。招待をゲストに渡し、「共有する」をオンにしてください';
  }

  InviteInfo _inviteOf(OwnerRecord rec, String code) {
    final invite = Invite(relayUrl: Uri.parse(rec.relayUrl), ownerId: rec.ownerId, pairingCode: code);
    final normalized = normalizePairingCode(code);
    final shown = normalized.length == 10 ? '${normalized.substring(0, 5)}-${normalized.substring(5)}' : normalized;
    return InviteInfo(text: invite.toText(), code: shown);
  }

  Future<String> rotatePairingCode() async {
    final rec = record;
    final api = _api;
    if (rec == null || api == null) return 'まだ登録していません。先にリレーに登録してください';
    try {
      final code = await api.rotatePairingCode();
      freshInvite = _inviteOf(rec, code);
      onChanged();
      return '招待を作り直しました。前の招待は、もう使えません';
    } on Object catch (e) {
      return describeFailure(e, SharingCall.owner);
    }
  }

  void dismissInvite() {
    if (freshInvite == null) return;
    freshInvite = null;
    onChanged();
  }

  Future<String> unregister() async {
    final rec = record;
    final api = _api;
    if (rec == null || api == null) {
      // a record without a key: only the local part can be removed
      if (rec != null) {
        await _forgetLocal();
        return '登録を解除しました';
      }
      return 'まだ登録していません';
    }
    try {
      await api.deregister();
    } on CollabApiException catch (e) {
      // the relay does not know this device any more: nothing is left there to remove
      if (e.status != 401) return describeFailure(e, SharingCall.owner);
    } on Object catch (e) {
      return '${describeFailure(e, SharingCall.owner)}（登録は、まだ残っています）';
    }
    await _stop();
    await _forgetLocal();
    return '登録を解除しました。出していた許可は、すべて終わりました';
  }

  Future<void> _forgetLocal() async {
    await _stop();
    try {
      await secrets.delete(SharingSecretNames.ownerSeed);
    } on Object {
      // nothing more to do
    }
    await store.saveOwner(null);
    await store.saveAgent(null);
    _relay?.close();
    _relay = null;
    _api = null;
    agent = null;
    _upstream?.close();
    _upstream = null;
    _key = null;
    record = null;
    pending.clear();
    freshInvite = null;
    problem = '';
    await settings.update((s) => s.copyWith(sharingOwnerEnabled: false));
    refreshModels();
    onChanged();
  }

  // ------------------------------------------------------------------------------------------------ the socket's listener

  @override
  void onRequestPending(AccessRequestView request) {
    if (request.status != RequestStatus.pending) return;
    pending[request.requestId] = request;
    if (!_disposed) onChanged();
    onPending(request);
  }

  @override
  void onRequestUpdated(String requestId, RequestStatus status) {
    if (status != RequestStatus.pending && pending.remove(requestId) != null && !_disposed) onChanged();
  }

  /// Reads the waiting requests from the relay again (a request that ended meanwhile goes), and tells it what it still
  /// has to be told.
  Future<String> refresh() async {
    final api = _api;
    if (api == null) return record == null ? 'まだ登録していません' : '更新できません';
    try {
      final list = await api.listRequests();
      pending
        ..clear()
        ..addEntries([for (final r in list) if (r.status == RequestStatus.pending) MapEntry(r.requestId, r)]);
      await _flushRevokes();
      onChanged();
      return '更新しました';
    } on Object catch (e) {
      return describeFailure(e, SharingCall.owner);
    }
  }

  // ------------------------------------------------------------------------------------------------ approving

  List<AccessRequest> pendingRequests() {
    final list = pending.values.toList()..sort((a, b) => a.createdAt.compareTo(b.createdAt));
    return [
      for (final r in list)
        AccessRequest(
          id: r.requestId,
          who: r.guestName,
          providerLabel: r.requested == null ? '' : r.requested!.models.join('、'),
          at: DateTime.fromMillisecondsSinceEpoch(r.createdAt * 1000),
          note: r.note,
          fingerprint: r.guestFingerprint,
          expiresAt: DateTime.fromMillisecondsSinceEpoch(r.expiresAt * 1000),
          requestedModels: r.requested?.models ?? const [],
        ),
    ];
  }

  GrantScope _scopeOf(ScopeInput input) => GrantScope(
        models: input.models,
        budget: GrantBudget(tokens: input.budgetTokens, periodSecs: input.periodSecs),
        requestsPerMinute: input.requestsPerMinute,
        maxConcurrency: input.maxConcurrency,
        allowTools: input.allowTools,
      );

  /// Why [input] would be refused, in words; null when it passes. Checked against the models that are on right now and
  /// the ceilings of [ownerLimits]: nothing is lowered to fit.
  String? scopeProblem(ScopeInput input) {
    final a = agent;
    final limits = a?.limits ?? ownerLimits;
    final error = validateScope(_scopeOf(input), input.ttlSecs, limits);
    return error == null ? null : scopeErrorText(error, limits);
  }

  ApprovalForm? approvalFormFor(String requestId) {
    final r = pending[requestId];
    if (r == null) return null;
    final available = [for (final m in shareable) if (m.available) m.id];
    return ApprovalForm(
      who: r.guestName,
      fingerprint: r.guestFingerprint,
      note: r.note,
      models: shareable,
      requestedModels: r.requested?.models ?? const [],
      caps: ownerCaps,
      blocker: available.isEmpty ? '共有できるモデルがありません。モデル設定で、キーのあるプロバイダとモデルを用意してください' : '',
      // what the form starts from: the owner chooses the models, so none is pre-selected (the guest's wish is shown in
      // requestedModels); the limits are inside the caps
      initial: ScopeInput(
        models: const [],
        // the numbers are the shared ones (arce_ai_base), so the GUI and the CLI start from the same scope: 400,000
        // tokens over the whole grant (no period), 60 requests a minute, 4 at once, for 7 days, tools off; all inside
        // [ownerCaps]
        budgetTokens: approvalDefaultBudgetTokens,
        periodSecs: approvalDefaultPeriodSecs,
        requestsPerMinute: approvalDefaultRequestsPerMinute,
        maxConcurrency: approvalDefaultConcurrency,
        ttlSecs: approvalDefaultTtlSecs,
      ),
    );
  }

  Future<String> approveWith(String requestId, ScopeInput input) async {
    final request = pending[requestId];
    final api = _api;
    final a = agent;
    if (request == null) return 'その申請は、もうありません。一覧を更新します';
    if (api == null || a == null) return '登録が見つかりません。登録し直してください';
    final scope = _scopeOf(input);
    final error = validateScope(scope, input.ttlSecs, a.limits);
    if (error != null) return scopeErrorText(error, a.limits);
    final GrantView? view;
    try {
      view = await api.decide(requestId, Decision(DecisionKind.approve, scope: scope, ttlSecs: input.ttlSecs));
    } on Object catch (e) {
      if (e is CollabApiException && (e.code == 'request_not_pending' || e.code == 'unknown_request')) {
        pending.remove(requestId);
        onChanged();
      }
      return describeFailure(e, SharingCall.owner);
    }
    if (view == null) return 'リレーの答えが読めませんでした。申請の一覧を更新して、確かめてください';
    try {
      a.addGrant(view.toGrant());
    } on GrantException catch (e) {
      // the relay has it, this device refuses it: end it there so that nothing is half given
      await _revokeAtRelay(view.grantId);
      pending.remove(requestId);
      onChanged();
      return grantExceptionText(e, a.limits);
    }
    pending.remove(requestId);
    await flush();
    onChanged();
    return '${request.guestName} さんに許可しました';
  }

  Future<String> decideNo(String requestId, {required bool block}) async {
    final api = _api;
    if (api == null) return '登録が見つかりません。登録し直してください';
    if (!pending.containsKey(requestId)) return 'その申請は、もうありません。一覧を更新します';
    final name = pending[requestId]!.guestName;
    try {
      await api.decide(requestId, Decision(block ? DecisionKind.block : DecisionKind.deny));
    } on Object catch (e) {
      if (e is CollabApiException && (e.code == 'request_not_pending' || e.code == 'unknown_request')) {
        pending.remove(requestId);
        onChanged();
      }
      return describeFailure(e, SharingCall.owner);
    }
    pending.remove(requestId);
    onChanged();
    return block ? '$name さんをブロックしました。この人の申請は、もう届きません' : '$name さんの申請を断りました';
  }

  // ------------------------------------------------------------------------------------------------ the accesses given

  List<AccessGrant> grants() {
    final a = agent;
    if (a == null) return const [];
    final pendingRevokes = record?.pendingRevokes ?? const <String>{};
    return [
      for (final g in a.grants().reversed)
        AccessGrant(
          id: g.grantId,
          guest: g.guestName,
          providerLabel: g.scope.models.join('、'),
          expiresAt: DateTime.fromMillisecondsSinceEpoch(g.expiresAt * 1000),
          status: switch (g.state) {
            GrantState.active => ShareStatus.active,
            GrantState.paused => ShareStatus.paused,
            GrantState.expired => ShareStatus.expired,
            GrantState.revoked => ShareStatus.revoked,
          },
          models: g.scope.models,
          usedTokens: g.usage.usedTokens,
          remainingTokens: g.usage.remainingTokens,
          budgetTokens: g.scope.budget.tokens,
          periodSecs: g.scope.budget.periodSecs,
          windowEndsAt: g.usage.windowEndsAt == null ? null : DateTime.fromMillisecondsSinceEpoch(g.usage.windowEndsAt! * 1000),
          requestsPerMinute: g.scope.requestsPerMinute,
          totalRequests: g.usage.totalRequests,
          fingerprint: g.guestFingerprint,
          detail: pendingRevokes.contains(g.grantId) ? 'この端末では取り消しました。リレーには、まだ伝わっていません（つながると伝えます）' : '',
        ),
    ];
  }

  ApprovalForm? editFormFor(String grantId) {
    final a = agent;
    if (a == null) return null;
    GrantView? view;
    for (final g in a.grants()) {
      if (g.grantId == grantId) view = g;
    }
    if (view == null || view.state == GrantState.expired || view.state == GrantState.revoked) return null;
    final now = clock.now();
    final left = view.expiresAt - now;
    return ApprovalForm(
      who: view.guestName,
      fingerprint: view.guestFingerprint,
      models: shareable,
      caps: ownerCaps,
      blocker: '',
      initial: ScopeInput(
        models: view.scope.models,
        budgetTokens: view.scope.budget.tokens,
        periodSecs: view.scope.budget.periodSecs,
        requestsPerMinute: view.scope.requestsPerMinute,
        maxConcurrency: view.scope.maxConcurrency,
        ttlSecs: left < ownerLimits.minTtlSecs ? ownerLimits.minTtlSecs : left,
        allowTools: view.scope.allowTools,
      ),
    );
  }

  /// Changes the limits of a grant: checked here first, then at the relay, then recorded by the agent. From the next
  /// call on, the new ones apply (a call already running goes on).
  Future<String> updateGrant(String grantId, ScopeInput input) async {
    final a = agent;
    final api = _api;
    if (a == null || api == null) return '登録が見つかりません。登録し直してください';
    final scope = _scopeOf(input);
    final error = validateScope(scope, input.ttlSecs, a.limits);
    if (error != null) return scopeErrorText(error, a.limits);
    try {
      await api.updateGrant(grantId, GrantUpdate(scope: scope, ttlSecs: input.ttlSecs));
    } on Object catch (e) {
      return describeFailure(e, SharingCall.owner);
    }
    try {
      a.applyUpdate(grantId, GrantUpdate(scope: scope, ttlSecs: input.ttlSecs));
    } on GrantException catch (e) {
      return grantExceptionText(e, a.limits);
    }
    await flush();
    onChanged();
    return '変更しました。次の呼び出しから、新しい内容になります';
  }

  Future<String> setPaused(String grantId, bool paused) async {
    final a = agent;
    final api = _api;
    if (a == null || api == null) return '登録が見つかりません。登録し直してください';
    // this device first: a stop takes effect here whatever the relay says
    try {
      a.applyUpdate(grantId, GrantUpdate(paused: paused));
    } on GrantException catch (e) {
      return grantExceptionText(e, a.limits);
    }
    await flush();
    onChanged();
    try {
      await api.updateGrant(grantId, GrantUpdate(paused: paused));
    } on Object catch (e) {
      return '${describeFailure(e, SharingCall.owner)}（この端末では${paused ? '止めました' : '再開しました'}。リレーには、まだ伝わっていません）';
    }
    return paused ? '一時停止しました。次の呼び出しから止まります' : '再開しました';
  }

  Future<String> revoke(String grantId) async {
    final a = agent;
    final api = _api;
    final rec = record;
    if (a == null || api == null || rec == null) return '登録が見つかりません。登録し直してください';
    // this device first, so that the key cannot be used for it even if the relay is out of reach
    try {
      a.revoke(grantId);
    } on GrantException catch (e) {
      return grantExceptionText(e, a.limits);
    }
    await flush();
    final told = await _revokeAtRelay(grantId);
    onChanged();
    return told ? '取り消しました。次の呼び出しから、使えなくなります' : 'この端末では取り消しました。リレーには、まだ伝わっていません。つながると伝えます';
  }

  /// Tells the relay; a failure is kept and told again when the socket is back.
  Future<bool> _revokeAtRelay(String grantId) async {
    final api = _api;
    final rec = record;
    if (api == null || rec == null) return false;
    try {
      await api.revokeGrant(grantId);
      rec.pendingRevokes.remove(grantId);
      await store.saveOwner(rec);
      return true;
    } on CollabApiException catch (e) {
      if (e.status == 404 || e.code == 'grant_final') {
        rec.pendingRevokes.remove(grantId);
        await store.saveOwner(rec);
        return true;
      }
      rec.pendingRevokes.add(grantId);
      await store.saveOwner(rec);
      return false;
    } on Object {
      rec.pendingRevokes.add(grantId);
      await store.saveOwner(rec);
      return false;
    }
  }

  Future<void> _flushRevokes() async {
    final rec = record;
    if (rec == null || rec.pendingRevokes.isEmpty || _busyFlushing) return;
    _busyFlushing = true;
    try {
      for (final id in rec.pendingRevokes.toList()) {
        if (!await _revokeAtRelay(id)) break;
      }
    } finally {
      _busyFlushing = false;
    }
    if (!_disposed) onChanged();
  }

  // ------------------------------------------------------------------------------------------------ saving

  void _saveSoon() {
    if (_disposed) return;
    _saveTimer?.cancel();
    _saveTimer = Timer(saveDelay, () => unawaited(flush()));
    // the page shows the meters
    onChanged();
  }

  /// Writes the agent's grants and meters now.
  Future<void> flush() async {
    _saveTimer?.cancel();
    _saveTimer = null;
    final a = agent;
    if (a == null) return;
    await store.saveAgent(a.exportState());
  }

  Future<void> dispose() async {
    _disposed = true;
    _saveTimer?.cancel();
    await flush();
    final socket = _socket;
    _socket = null;
    await _statusSub?.cancel();
    await socket?.stop();
    _relay?.close();
    _upstream?.close();
  }
}
