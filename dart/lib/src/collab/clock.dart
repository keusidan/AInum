/// Time source for the collaboration code, so that expiry, windows and rate limits can be tested without
/// waiting. All times are unix seconds (decision D26 of `spec/collab/README.md`).
abstract interface class UnixClock {
  /// Current time in unix seconds.
  int now();
}

/// The wall clock.
class SystemClock implements UnixClock {
  const SystemClock();

  @override
  int now() => DateTime.now().millisecondsSinceEpoch ~/ 1000;
}

/// A clock that only moves when told to (tests).
class ManualClock implements UnixClock {
  ManualClock(this._now);

  int _now;

  @override
  int now() => _now;

  void set(int t) => _now = t;

  void advance(int secs) => _now += secs;
}
