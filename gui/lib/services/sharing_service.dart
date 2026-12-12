import 'dart:async';

import 'package:arce_ai_base/collab.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../core/reply_event.dart';
import '../ui/sharing_state.dart';
import 'app_controller.dart';
import 'provider_store.dart';
import 'reply_notifier.dart';
import 'settings.dart';
import 'sharing_guest.dart';
import 'sharing_owner.dart';
import 'sharing_secrets.dart';
import 'sharing_store.dart';

export 'sharing_guest.dart' show isSharedProviderId, sharedNoCheckReason, sharedProviderPrefix;

/// The real controller of the 共有 page: sharing a provider with another person without ever handing over the key.
///
/// * Guest ([GuestSide]): an invitation becomes a request, the answer is awaited, the token it brings (shown once) goes
///   to the secret store at once, and the provider `共有: <owner>` appears in the Models screen (relay + /v1, key = the
///   token), so chat works as with any provider.
/// * Owner ([OwnerSide]): registered with a relay, this device answers the guests' calls itself with its own key while
///   the switch is on; the relay only introduces the two.
///
/// Everything but secrets is a setting or a small saved note (`sharingOwnerEnabled`, `sharingRelayUrl`; the notes in
/// shared preferences). The keys and the token are only in the secret store; the real API key is only read from the
/// provider store at the moment of a call.
class SharingService extends SharingController {
  SharingService({
    required this.settings,
    required this.providers,
    required SharedPreferences prefs,
    SharingSecrets? secrets,
    this.notifier = const ReplyNotifier(),
    bool Function()? inForeground,
    UnixClock clock = const SystemClock(),
    RelayConnection Function(Uri)? relayFactory,
    Duration guestPollInterval = const Duration(seconds: 3),
    Duration socketInitialBackoff = const Duration(seconds: 1),
    Duration socketMaxBackoff = const Duration(seconds: 60),
    void Function(String)? toast,
  })  : _inForeground = inForeground ?? (() => true),
        _toast = toast ?? ((_) {}) {
    final store = SharingStore(prefs);
    final secretStore = secrets ?? SecureSharingSecrets();
    final relays = relayFactory ?? RelayConnection.new;
    guest = GuestSide(
      store: store,
      secrets: secretStore,
      providers: providers,
      clock: clock,
      relayFactory: relays,
      pollInterval: guestPollInterval,
      onChanged: _changed,
      toast: _toast,
    );
    owner = OwnerSide(
      store: store,
      secrets: secretStore,
      settings: settings,
      providers: providers,
      clock: clock,
      relayFactory: relays,
      allowInsecureUpstream: () => settings.value.httpRequestAllowInsecure,
      onChanged: _changed,
      onPending: _onPending,
      initialBackoff: socketInitialBackoff,
      maxBackoff: socketMaxBackoff,
    );
  }

  /// Makes the service for the running app and gives it to the page. Called once, where the app is created.
  static Future<SharingService> install(AppController app) async {
    final prefs = await SharedPreferences.getInstance();
    final service = SharingService(
      settings: app.settings,
      providers: app.providers,
      prefs: prefs,
      notifier: app.notifier,
      inForeground: () => app.inForeground,
      toast: app.showToast,
    );
    SharingBackend.current = service;
    await service.start();
    return service;
  }

  final SettingsStore settings;
  final ProviderStore providers;
  final ReplyNotifier notifier;
  final bool Function() _inForeground;
  final void Function(String) _toast;
  late final GuestSide guest;
  late final OwnerSide owner;

  bool _busy = false;
  bool _started = false;
  bool _disposed = false;
  String _startProblem = '';
  String _lastSignature = '';
  final Set<String> _notified = {};

  /// Loads what was saved, then follows the settings and the providers. Never throws: a note that cannot be read is
  /// said on the page.
  Future<void> start() async {
    if (_started) return;
    _started = true;
    try {
      await guest.load();
    } on Object {
      _startProblem = '保存してあった共有の記録を読めませんでした。申請と共有は、空から始まります';
    }
    try {
      await owner.load();
    } on Object {
      _startProblem = '保存してあったオーナーの記録を読めませんでした。登録し直してください';
    }
    _lastSignature = _signature();
    settings.addListener(_onSettings);
    providers.addListener(_onProviders);
    _changed();
  }

  String _signature() {
    final s = settings.value;
    return '${s.sharingOwnerEnabled}|${s.disabledProviders.join(',')}|${s.hiddenModels.join(',')}|${s.httpRequestAllowInsecure}';
  }

  void _onSettings() {
    final signature = _signature();
    if (signature == _lastSignature) return;
    _lastSignature = signature;
    owner.refreshModels();
    owner.sync();
  }

  void _onProviders() {
    guest.providersChanged();
    owner.refreshModels();
    _changed();
  }

  void _changed() {
    if (!_disposed) notifyListeners();
  }

  /// A request came in: when the app is in the background (or the notification settings say so) the system is asked to
  /// tell the person. The same request is told once, also after the socket reconnects.
  void _onPending(AccessRequestView request) {
    if (!_notified.add(request.requestId)) return;
    final s = settings.value;
    if (!s.notifyNeedsYou) return;
    if (s.notifyOnlyAway && _inForeground()) return;
    final name = request.guestName.replaceAll(RegExp(r'\s+'), ' ').trim();
    final clipped = name.runes.length > 30 ? '${String.fromCharCodes(name.runes.take(29))}…' : name;
    unawaited(notifier.show(
      ReplyEvent(ReplyEventKind.needsYou, '共有の申請が届きました', '$clipped さんが、モデルの利用を申請しています。許可するか決めてください'),
      group: 'sharing',
    ));
  }

  // ------------------------------------------------------------------------------------------------ the state

  @override
  SharingState get state {
    final o = owner.view();
    final label = switch (o.link) {
      OwnerLink.connected => '接続中',
      OwnerLink.connecting => '接続待ち',
      OwnerLink.unreachable => '接続できません',
      OwnerLink.rejected => '登録を確認',
      OwnerLink.incompatible => '版が合いません',
      OwnerLink.off => 'オフ',
      OwnerLink.notRegistered || OwnerLink.unavailable => '未登録',
    };
    return SharingState(
      connected: o.link == OwnerLink.connected,
      sharedWithMe: guest.shared(),
      myRequests: guest.requests(),
      pendingRequests: owner.pendingRequests(),
      grants: owner.grants(),
      statusLabel: label,
      canRequest: true,
      owner: o,
      freshInvite: owner.freshInvite,
      busy: _busy,
      problem: _startProblem,
    );
  }

  Future<String> _run(Future<String> Function() action) async {
    _busy = true;
    _changed();
    try {
      return await action();
    } finally {
      _busy = false;
      _changed();
    }
  }

  // ------------------------------------------------------------------------------------------------ the guest

  @override
  bool get supportsInvites => true;

  @override
  Future<String> requestAccess(String owner) => requestWithInvite(owner);

  @override
  Future<String> requestWithInvite(String invite, {String guestName = '', String note = ''}) =>
      _run(() => guest.request(invite, guestName: guestName, note: note));

  @override
  Future<String> dismissRequest(String requestId) => _run(() => guest.dismiss(requestId));

  @override
  Future<String> leave(String sharedId) => _run(() => guest.leave(sharedId));

  @override
  Future<String> refresh() async {
    final texts = <String>[];
    texts.add(await guest.refresh());
    if (owner.registered) texts.add(await owner.refresh());
    for (final t in texts) {
      if (t != '更新しました' && t != '返事を待っています') return t;
    }
    return texts.first;
  }

  // ------------------------------------------------------------------------------------------------ the owner

  @override
  Future<String> setOwnerSharing(bool on) async {
    if (on && !owner.registered) return 'まず、リレーに登録してください';
    if (on == settings.value.sharingOwnerEnabled && (owner.running == on)) return on ? 'すでにオンです' : 'すでにオフです';
    await settings.update((s) => s.copyWith(sharingOwnerEnabled: on));
    owner.refreshModels();
    owner.sync();
    return on ? 'オンにしました。リレーにつないでいます' : 'オフにしました。この端末は、もう答えません';
  }

  @override
  Future<String> registerOwner({required String relayUrl, required String name, String registrationCode = ''}) =>
      _run(() => owner.register(relayUrl: relayUrl, name: name, registrationCode: registrationCode));

  @override
  Future<String> unregisterOwner() => _run(owner.unregister);

  @override
  Future<String> rotatePairingCode() => _run(owner.rotatePairingCode);

  @override
  void dismissInvite() => owner.dismissInvite();

  @override
  Future<ApprovalForm?> approvalFormFor(String requestId) async => owner.approvalFormFor(requestId);

  @override
  Future<String> approve(String requestId) async => '許可の内容（モデル・予算・期間）を決めてから、許可してください';

  @override
  Future<String> approveWith(String requestId, ScopeInput input) => _run(() => owner.approveWith(requestId, input));

  @override
  Future<String> deny(String requestId) => _run(() => owner.decideNo(requestId, block: false));

  @override
  Future<String> block(String requestId) => _run(() => owner.decideNo(requestId, block: true));

  @override
  Future<ApprovalForm?> editFormFor(String grantId) async => owner.editFormFor(grantId);

  @override
  Future<String> updateGrant(String grantId, ScopeInput input) => _run(() => owner.updateGrant(grantId, input));

  @override
  Future<String> setGrantPaused(String grantId, bool paused) => _run(() => owner.setPaused(grantId, paused));

  @override
  Future<String> revoke(String grantId) => _run(() => owner.revoke(grantId));

  @override
  String? scopeProblem(ScopeInput input, {ScopeCaps? caps}) => owner.scopeProblem(input);

  /// Writes the agent's grants and meters now (the app writes them a moment after every change).
  Future<void> flush() => owner.flush();

  @override
  void dispose() {
    if (_disposed) return;
    settings.removeListener(_onSettings);
    providers.removeListener(_onProviders);
    guest.dispose();
    unawaited(owner.dispose());
    _disposed = true;
    super.dispose();
  }
}
