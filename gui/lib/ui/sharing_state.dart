import 'package:flutter/foundation.dart';

/// What the 共有 page shows, as plain state: no network, no storage. The page reads a [SharingController]; the real one
/// is `SharingService` (`services/sharing_service.dart`), which [SharingBackend.current] is given at the start of the
/// app. Until then (and in tests that do not set one) [NotConnectedSharing] stands in: it says so, and does nothing.
///
/// The classes only hold what the page needs to write one line for a person. Everything that is added next to the
/// first version (the owner's link, the budgets, the forms) has a default, so a controller that only knows the four
/// first actions still works.

/// A provider that someone else shares with this device (the guest side).
@immutable
class SharedProvider {
  const SharedProvider({
    required this.id,
    required this.label,
    required this.ownerName,
    this.expiresAt,
    this.providerId = '',
    this.status = ShareStatus.active,
    this.detail = '',
    this.models = const [],
    this.remainingTokens,
    this.budgetTokens,
    this.windowEndsAt,
    this.problem = '',
  });

  final String id;

  /// What the provider is called (the owner's name for it).
  final String label;
  final String ownerName;

  /// When the access ends; null for no end.
  final DateTime? expiresAt;

  /// The id of the provider in the Models screen that chat uses (`shared-…`); empty when there is none.
  final String providerId;
  final ShareStatus status;

  /// A line the app writes about it (what the owner stopped, why it cannot be read now).
  final String detail;
  final List<String> models;

  /// What is left of the budget in the current window, of how much; null when not known yet.
  final int? remainingTokens;
  final int? budgetTokens;
  final DateTime? windowEndsAt;

  /// Why the last look at the grant failed (the relay does not answer ...); empty when it did not.
  final String problem;
}

/// Where an access stands.
enum ShareStatus { active, paused, expired, revoked }

/// How far a request for access has come (guest side).
enum RequestPhase { pending, denied, expired, cancelled, lost }

/// A request for access: one this device sent (guest side), or one that came in (owner side).
@immutable
class AccessRequest {
  const AccessRequest({
    required this.id,
    required this.who,
    required this.providerLabel,
    required this.at,
    this.phase = RequestPhase.pending,
    this.detail = '',
    this.note = '',
    this.fingerprint = '',
    this.expiresAt,
    this.requestedModels = const [],
  });

  final String id;

  /// The other party: who asked (owner side), or who was asked (guest side).
  final String who;
  final String providerLabel;
  final DateTime at;

  /// Guest side: where the request is. An owner only sees pending ones.
  final RequestPhase phase;

  /// A line the app writes (the state in words, or why the last look failed).
  final String detail;

  /// The note the guest wrote (owner side).
  final String note;

  /// The guest's key as four groups of four characters, to check with the person out of band (owner side).
  final String fingerprint;
  final DateTime? expiresAt;

  /// The models the guest would like (owner side), when it said.
  final List<String> requestedModels;
}

/// An access this device has given to someone (owner side), which can be taken back.
@immutable
class AccessGrant {
  const AccessGrant({
    required this.id,
    required this.guest,
    required this.providerLabel,
    this.expiresAt,
    this.status = ShareStatus.active,
    this.models = const [],
    this.usedTokens = 0,
    this.remainingTokens,
    this.budgetTokens,
    this.periodSecs,
    this.windowEndsAt,
    this.requestsPerMinute,
    this.totalRequests = 0,
    this.fingerprint = '',
    this.detail = '',
  });

  final String id;
  final String guest;
  final String providerLabel;
  final DateTime? expiresAt;
  final ShareStatus status;
  final List<String> models;
  final int usedTokens;
  final int? remainingTokens;
  final int? budgetTokens;

  /// The length of one budget window; null for one budget for the whole time.
  final int? periodSecs;
  final DateTime? windowEndsAt;
  final int? requestsPerMinute;
  final int totalRequests;
  final String fingerprint;

  /// A line the app writes (for example that the relay was not told of a revoke yet).
  final String detail;

  bool get paused => status == ShareStatus.paused;

  /// Expired and revoked ones are final: nothing can be changed any more.
  bool get ended => status == ShareStatus.expired || status == ShareStatus.revoked;
}

/// How the owner side stands: shown in a sentence under the switch.
enum OwnerLink { unavailable, notRegistered, off, connecting, connected, unreachable, rejected, incompatible }

/// The owner side: whether this device is registered with a relay, and whether it answers right now.
@immutable
class OwnerState {
  const OwnerState({
    this.available = false,
    this.registered = false,
    this.enabled = false,
    this.link = OwnerLink.unavailable,
    this.detail = '',
    this.relayUrl = '',
    this.name = '',
    this.models = const [],
  });

  /// Whether the controller does the owner side at all (the first version did not).
  final bool available;
  final bool registered;

  /// The switch 「共有する」.
  final bool enabled;
  final OwnerLink link;

  /// The state in words, with what to do next when it is a problem.
  final String detail;
  final String relayUrl;
  final String name;

  /// What could be shared right now, and why a model cannot.
  final List<ShareableModel> models;
}

/// A model of the owner that could be handed out: it is on, its provider has a key and an address that may carry it.
@immutable
class ShareableModel {
  const ShareableModel({required this.id, required this.providerLabel, this.available = true, this.reason = ''});

  final String id;
  final String providerLabel;
  final bool available;

  /// Why it cannot be chosen (no key ...); empty when it can.
  final String reason;
}

/// An invitation made now: shown once, because the relay keeps only a hash of the code.
@immutable
class InviteInfo {
  const InviteInfo({required this.text, required this.code});

  /// The text to give to the guest (`ainum-collab://invite?…`), which holds the code.
  final String text;

  /// The code alone, as `ABCDE-FGHJK`.
  final String code;
}

/// Everything the page shows.
@immutable
class SharingState {
  const SharingState({
    this.connected = false,
    this.sharedWithMe = const [],
    this.myRequests = const [],
    this.pendingRequests = const [],
    this.grants = const [],
    this.statusLabel,
    this.canRequest,
    this.owner = const OwnerState(),
    this.freshInvite,
    this.busy = false,
    this.problem = '',
  });

  /// Whether the collaboration service is reachable. False until it is wired.
  final bool connected;

  // guest side
  final List<SharedProvider> sharedWithMe;
  final List<AccessRequest> myRequests;

  // owner side
  final List<AccessRequest> pendingRequests;
  final List<AccessGrant> grants;

  /// The word at the top; null for the plain 接続中 / 未接続.
  final String? statusLabel;

  /// Whether a guest may ask for access now; null when that is [connected].
  final bool? canRequest;
  final OwnerState owner;

  /// An invitation to show once (after registering, after a new code).
  final InviteInfo? freshInvite;

  /// Something is being done (registering, approving ...); the buttons wait.
  final bool busy;

  /// A problem of the whole service that is not about one row (the saved state could not be read ...).
  final String problem;

  bool get requestEnabled => canRequest ?? connected;
}

/// The limits an owner may give; a form asks for numbers up to these and the controller rejects more (never clamps).
@immutable
class ScopeCaps {
  const ScopeCaps({
    this.maxBudgetTokens = 5000000,
    this.maxRequestsPerMinute = 120,
    this.maxConcurrency = 4,
    this.minTtlSecs = 300,
    this.maxTtlSecs = 30 * 86400,
  });

  final int maxBudgetTokens;
  final int maxRequestsPerMinute;
  final int maxConcurrency;
  final int minTtlSecs;
  final int maxTtlSecs;
}

/// What the owner chose for one access: the models, the budget, how fast, how long.
@immutable
class ScopeInput {
  const ScopeInput({
    required this.models,
    required this.budgetTokens,
    required this.periodSecs,
    required this.requestsPerMinute,
    required this.maxConcurrency,
    required this.ttlSecs,
    this.allowTools = false,
  });

  final List<String> models;
  final int budgetTokens;

  /// The length of one budget window; null for one budget for the whole time.
  final int? periodSecs;
  final int requestsPerMinute;
  final int maxConcurrency;

  /// How long the access lasts, from now.
  final int ttlSecs;
  final bool allowTools;

  ScopeInput copyWith({
    List<String>? models,
    int? budgetTokens,
    Object? periodSecs = _keep,
    int? requestsPerMinute,
    int? maxConcurrency,
    int? ttlSecs,
    bool? allowTools,
  }) =>
      ScopeInput(
        models: models ?? this.models,
        budgetTokens: budgetTokens ?? this.budgetTokens,
        periodSecs: identical(periodSecs, _keep) ? this.periodSecs : periodSecs as int?,
        requestsPerMinute: requestsPerMinute ?? this.requestsPerMinute,
        maxConcurrency: maxConcurrency ?? this.maxConcurrency,
        ttlSecs: ttlSecs ?? this.ttlSecs,
        allowTools: allowTools ?? this.allowTools,
      );

  static const _keep = Object();
}

/// What the approval form (or the form that changes a grant) starts from.
@immutable
class ApprovalForm {
  const ApprovalForm({
    required this.who,
    required this.models,
    required this.initial,
    this.fingerprint = '',
    this.note = '',
    this.caps = const ScopeCaps(),
    this.blocker = '',
    this.requestedModels = const [],
  });

  final String who;
  final String fingerprint;
  final String note;

  /// Every model of the owner that is on, with the reason when one cannot be chosen.
  final List<ShareableModel> models;
  final ScopeInput initial;
  final ScopeCaps caps;

  /// Why nothing can be given now (no model to share); the form says it instead of the fields.
  final String blocker;
  final List<String> requestedModels;
}

/// What the page can ask for. The wiring implements these; each returns a line for the person (the reason when it failed).
///
/// The first four are the first version of the page. The others have an answer that says "not connected", so a
/// controller written for the first version still compiles and the page still works with it.
abstract class SharingController extends ChangeNotifier {
  SharingState get state;

  /// Guest: asks the owner [owner] (a name or an address) for access to a provider.
  Future<String> requestAccess(String owner);

  /// Owner: lets a request in.
  Future<String> approve(String requestId);

  /// Owner: turns a request down.
  Future<String> deny(String requestId);

  /// Owner: takes back a grant that was given.
  Future<String> revoke(String grantId);

  static const _notWired = 'まだつながっていません';

  /// Whether a request is made from an invitation (the text the owner gives) with a name and a note, rather than from
  /// one line.
  bool get supportsInvites => false;

  /// Guest: asks with an invitation text, the name this device is known by to the owner, and a note.
  Future<String> requestWithInvite(String invite, {String guestName = '', String note = ''}) => requestAccess(invite);

  /// Guest: withdraws a request that waits, or clears one that ended.
  Future<String> dismissRequest(String requestId) async => _notWired;

  /// Guest: stops using a shared provider: it is removed with its key.
  Future<String> leave(String sharedId) async => _notWired;

  /// Looks at the relays again (the budgets, the requests); the answer says what happened.
  Future<String> refresh() async => _notWired;

  /// Owner: the switch 「共有する」.
  Future<String> setOwnerSharing(bool on) async => _notWired;

  /// Owner: registers this device with a relay. The invitation is in [SharingState.freshInvite] afterwards.
  Future<String> registerOwner({required String relayUrl, required String name, String registrationCode = ''}) async => _notWired;

  /// Owner: removes this device from the relay (every access ends).
  Future<String> unregisterOwner() async => _notWired;

  /// Owner: a new invitation; the old code stops working.
  Future<String> rotatePairingCode() async => _notWired;

  /// The invitation was seen: it is not shown again.
  void dismissInvite() {}

  /// Owner: the form for a request, or null when [approve] needs no form.
  Future<ApprovalForm?> approvalFormFor(String requestId) async => null;

  /// Owner: lets a request in with these limits.
  Future<String> approveWith(String requestId, ScopeInput input) => approve(requestId);

  /// Owner: turns a request down and refuses that guest from now on.
  Future<String> block(String requestId) async => _notWired;

  /// Owner: the form for a grant that exists (what it is now), or null.
  Future<ApprovalForm?> editFormFor(String grantId) async => null;

  /// Owner: gives a grant these limits (from now).
  Future<String> updateGrant(String grantId, ScopeInput input) async => _notWired;

  /// Owner: stops a grant for now, or lets it go on.
  Future<String> setGrantPaused(String grantId, bool paused) async => _notWired;

  /// Why [input] would be refused (in words, with the limit), or null when it is fine. Nothing is clamped.
  String? scopeProblem(ScopeInput input, {ScopeCaps? caps}) => null;
}

/// The stand-in until the collaboration API is wired: not connected, nothing to show, every action says so.
class NotConnectedSharing extends SharingController {
  static const _line = 'まだつながっていません';

  @override
  SharingState get state => const SharingState();

  @override
  Future<String> requestAccess(String owner) async => _line;

  @override
  Future<String> approve(String requestId) async => _line;

  @override
  Future<String> deny(String requestId) async => _line;

  @override
  Future<String> revoke(String grantId) async => _line;
}

/// The one place the wiring goes: set [current] once, at start, to a controller that talks to the collaboration API.
/// The page listens, so a controller set after the page was built is shown too.
abstract final class SharingBackend {
  static final ValueNotifier<SharingController> _holder = ValueNotifier<SharingController>(NotConnectedSharing());

  static SharingController get current => _holder.value;
  static set current(SharingController controller) => _holder.value = controller;

  /// The page listens to this.
  static ValueListenable<SharingController> get listenable => _holder;
}
