/// Usage metering for one grant: token budget per window, requests per minute and concurrency.
///
/// All times are unix seconds. A request is admitted with an estimated cost that is reserved until it is
/// finished with the real cost (or aborted). Requests that are refused are not counted. Windows are fixed
/// windows counted from the grant's creation (decision D6).
///
/// Security property: a request that does not fit in the remaining budget is refused, never admitted with a
/// smaller limit (decision D7).
library;

import 'dart:collection';

import 'scope.dart';

/// Length of the requests-per-minute window.
const int rpmWindowSecs = 60;

/// Conservative token estimate for [bytes] bytes of text: `ceil(bytes / 3)`. For English this over-counts
/// (about 4 bytes per token); for Japanese (3 bytes per character, about one token per character) it is close.
int estimateTokens(int bytes) => (bytes + 2) ~/ 3;

/// Why a request is refused. The code strings and HTTP statuses are part of the protocol.
enum UseErrorKind {
  grantRevoked('grant_revoked', 401, 'this access was revoked by the owner'),
  grantExpired('grant_expired', 401, 'this access has expired'),
  grantPaused('grant_paused', 403, 'this access is paused by the owner'),
  modelNotGranted(
    'model_not_granted',
    403,
    'this model is not part of the granted access',
  ),
  routeNotGranted(
    'route_not_granted',
    403,
    'this endpoint is not part of the granted access',
  ),
  toolsNotAllowed(
    'tools_not_allowed',
    403,
    'tools and functions are not part of the granted access',
  ),
  tooManyConcurrent(
    'too_many_concurrent',
    429,
    'too many requests are running at the same time',
  ),
  rateLimited('rate_limited', 429, 'too many requests per minute'),
  budgetExceeded(
    'budget_exceeded',
    429,
    'the token budget of this access is used up',
  );

  const UseErrorKind(this.code, this.httpStatus, this.message);
  final String code;
  final int httpStatus;

  /// A message that is safe to show to the guest (never contains secrets or owner details).
  final String message;
}

/// A refused request ([Meter.admit], `GrantRuntime.admit`).
class UseError implements Exception {
  const UseError(this.kind, {this.retryAfterSecs});

  final UseErrorKind kind;
  final int? retryAfterSecs;

  String get code => kind.code;
  int get httpStatus => kind.httpStatus;
  String get message => kind.message;

  @override
  bool operator ==(Object other) =>
      other is UseError &&
      other.kind == kind &&
      other.retryAfterSecs == retryAfterSecs;

  @override
  int get hashCode => Object.hash(kind, retryAfterSecs);

  @override
  String toString() => '${kind.code}: ${kind.message}';
}

/// A reservation handed out by [Meter.admit].
class Ticket {
  const Ticket(this.id);

  final int id;

  @override
  bool operator ==(Object other) => other is Ticket && other.id == id;

  @override
  int get hashCode => id.hashCode;

  @override
  String toString() => 'Ticket($id)';
}

/// What the owner and the guest see of the meter.
class MeterView {
  const MeterView({
    required this.usedTokens,
    required this.remainingTokens,
    required this.windowEndsAt,
    required this.totalTokens,
    required this.totalRequests,
    required this.inflight,
  });

  /// Tokens used in the current window.
  final int usedTokens;

  /// Tokens left in the current window (reservations of running requests count as used).
  final int remainingTokens;

  /// End of the current window, null for a lifetime budget.
  final int? windowEndsAt;
  final int totalTokens;
  final int totalRequests;
  final int inflight;

  factory MeterView.fromJson(Object? json) {
    if (json is! Map) throw const FormatException('usage must be an object');
    int n(String k) {
      final v = json[k];
      if (v is int) return v;
      throw FormatException('usage.$k must be an integer');
    }

    final end = json['window_ends_at'];
    if (end != null && end is! int) {
      throw const FormatException('usage.window_ends_at must be an integer');
    }
    return MeterView(
      usedTokens: n('used_tokens'),
      remainingTokens: n('remaining_tokens'),
      windowEndsAt: end as int?,
      totalTokens: n('total_tokens'),
      totalRequests: n('total_requests'),
      inflight: n('inflight'),
    );
  }

  Map<String, Object?> toJson() => {
    'used_tokens': usedTokens,
    'remaining_tokens': remainingTokens,
    'window_ends_at': windowEndsAt,
    'total_tokens': totalTokens,
    'total_requests': totalRequests,
    'inflight': inflight,
  };

  @override
  bool operator ==(Object other) =>
      other is MeterView &&
      other.usedTokens == usedTokens &&
      other.remainingTokens == remainingTokens &&
      other.windowEndsAt == windowEndsAt &&
      other.totalTokens == totalTokens &&
      other.totalRequests == totalRequests &&
      other.inflight == inflight;

  @override
  int get hashCode => Object.hash(
    usedTokens,
    remainingTokens,
    windowEndsAt,
    totalTokens,
    totalRequests,
    inflight,
  );

  @override
  String toString() => 'MeterView(${toJson()})';
}

int _sat(int a, int b) {
  final s = a + b;
  // Dart ints are signed 64 bit: saturate instead of wrapping
  return (a >= 0 && b >= 0 && s < 0) ? _maxInt : s;
}

/// 2^63 - 1 (on the web, where it cannot be written as an integer, the nearest double).
final int _maxInt = int.parse('9223372036854775807');

/// The counters of one grant. Persisted by [toJson] without the reservations of running requests.
class Meter {
  Meter();

  int _windowIndex = 0;
  int _usedTokens = 0;
  int _totalTokens = 0;
  int _totalRequests = 0;
  final Queue<int> _recent = Queue<int>();
  final Map<int, int> _reserved = {};
  int _nextTicket = 0;

  void _roll(int now, GrantScope scope, int createdAt) {
    final idx = _index(now, scope, createdAt);
    if (idx != _windowIndex) {
      _windowIndex = idx;
      _usedTokens = 0;
    }
  }

  static int _index(int now, GrantScope scope, int createdAt) {
    final p = scope.budget.periodSecs;
    if (p == null || p <= 0) return 0;
    final since = now - createdAt;
    return since <= 0 ? 0 : since ~/ p;
  }

  static int? _windowEnd(int idx, GrantScope scope, int createdAt) {
    final p = scope.budget.periodSecs;
    if (p == null || p <= 0) return null;
    return createdAt + (idx + 1) * p;
  }

  int get _reservedSum => _reserved.values.fold(0, _sat);

  /// Checks concurrency, requests per minute and budget (in this order) and reserves [estimatedTokens].
  /// Throws [UseError] for the first failure; nothing is reserved or counted then.
  Ticket admit(int now, GrantScope scope, int createdAt, int estimatedTokens) {
    _roll(now, scope, createdAt);
    if (_reserved.length >= scope.maxConcurrency) {
      throw const UseError(UseErrorKind.tooManyConcurrent);
    }
    while (_recent.isNotEmpty && _recent.first + rpmWindowSecs <= now) {
      _recent.removeFirst();
    }
    if (_recent.length >= scope.requestsPerMinute) {
      final retry = _recent.first + rpmWindowSecs - now;
      throw UseError(
        UseErrorKind.rateLimited,
        retryAfterSecs: retry < 1 ? 1 : retry,
      );
    }
    final committed = _sat(_usedTokens, _reservedSum);
    if (_sat(committed, estimatedTokens) > scope.budget.tokens) {
      final end = _windowEnd(_windowIndex, scope, createdAt);
      int? retry;
      if (end != null) retry = (end - now) < 1 ? 1 : end - now;
      throw UseError(UseErrorKind.budgetExceeded, retryAfterSecs: retry);
    }
    _recent.addLast(now);
    _nextTicket += 1;
    _reserved[_nextTicket] = estimatedTokens;
    return Ticket(_nextTicket);
  }

  /// Releases the reservation and books the real cost in the window of [now].
  void finish(
    int now,
    GrantScope scope,
    int createdAt,
    Ticket ticket,
    int actualTokens,
  ) {
    _reserved.remove(ticket.id);
    _roll(now, scope, createdAt);
    _usedTokens = _sat(_usedTokens, actualTokens);
    _totalTokens = _sat(_totalTokens, actualTokens);
    _totalRequests += 1;
  }

  /// Releases the reservation without booking tokens (the request never reached the upstream).
  void abort(Ticket ticket) => _reserved.remove(ticket.id);

  MeterView view(int now, GrantScope scope, int createdAt) {
    final idx = _index(now, scope, createdAt);
    final used = idx == _windowIndex ? _usedTokens : 0;
    final committed = _sat(used, _reservedSum);
    final remaining = scope.budget.tokens - committed;
    return MeterView(
      usedTokens: used,
      remainingTokens: remaining < 0 ? 0 : remaining,
      windowEndsAt: _windowEnd(idx, scope, createdAt),
      totalTokens: _totalTokens,
      totalRequests: _totalRequests,
      inflight: _reserved.length,
    );
  }

  /// Forgets the reservations of requests that were running when the process stopped.
  void clearInflight() => _reserved.clear();

  Map<String, Object?> toJson() => {
    'window_index': _windowIndex,
    'used_tokens': _usedTokens,
    'total_tokens': _totalTokens,
    'total_requests': _totalRequests,
    'recent': _recent.toList(),
  };

  factory Meter.fromJson(Object? json) {
    final m = Meter();
    if (json == null) return m;
    if (json is! Map) throw const FormatException('meter must be an object');
    int n(String k) {
      final v = json[k];
      if (v == null) return 0;
      if (v is int && v >= 0) return v;
      throw FormatException('meter.$k must be a non-negative integer');
    }

    m._windowIndex = n('window_index');
    m._usedTokens = n('used_tokens');
    m._totalTokens = n('total_tokens');
    m._totalRequests = n('total_requests');
    final recent = json['recent'];
    if (recent != null) {
      if (recent is! List || recent.any((e) => e is! int)) {
        throw const FormatException('meter.recent must be a list of integers');
      }
      m._recent.addAll(recent.cast<int>());
    }
    return m;
  }
}
