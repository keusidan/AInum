/// The production driver of the owner socket: keeps `GET /v1/collab/owner/ws` open (outbound, signed) with
/// reconnect and back-off, and moves the frames between the relay and an [OwnerAgent].
///
/// Frame flow (spec section 10):
///  * relay to agent: `hello` (protocol check), `request_pending` / `request_updated` (handed to the owner's
///    inbox through [OwnerSocketListener]), `job` (run by the agent, its frames are sent back as they are
///    produced), `job_cancel` (stops the job); unknown frame types are ignored;
///  * agent to relay: `job_head`, `job_chunk`, `job_end` or one `job_error` per job.
///
/// Security properties: every connection attempt is signed with a fresh nonce (subject `owner:<id>`); the
/// relay never receives the API key (the agent only emits provider answers); when the socket is lost every
/// running job is cancelled; a malformed or oversized frame is dropped without crashing the driver; status
/// texts never contain request data.
///
/// All timings are constructor parameters; the defaults are documented on each parameter.
library;

import 'dart:async';
import 'dart:io';
import 'dart:math';

import 'client.dart';
import 'clock.dart';
import 'owner_agent.dart';
import 'protocol.dart';

enum OwnerSocketState {
  /// Not started or stopped.
  stopped,

  /// Opening the connection.
  connecting,

  /// Connected and the relay said hello.
  connected,

  /// Waiting before the next attempt.
  backoff,

  /// The relay speaks another protocol version: the driver stopped and will not retry.
  incompatible,
}

class OwnerSocketStatus {
  const OwnerSocketStatus(
    this.state, {
    this.error,
    this.retryIn,
    this.attempt = 0,
  });

  final OwnerSocketState state;

  /// A short, request-free description of the last failure (never contains secrets).
  final String? error;
  final Duration? retryIn;
  final int attempt;

  @override
  String toString() =>
      'OwnerSocketStatus(${state.name}${error == null ? '' : ', $error'})';
}

/// What the owner's UI wants to hear from the relay.
abstract interface class OwnerSocketListener {
  /// A guest asked for access (also re-sent after every reconnect).
  void onRequestPending(AccessRequestView request);

  /// A pending request was cancelled/expired/decided elsewhere.
  void onRequestUpdated(String requestId, RequestStatus status);
}

class OwnerSocket {
  OwnerSocket({
    required this.relayUrl,
    required this.client,
    required this.agent,
    this.listener,
    this.clock = const SystemClock(),
    this.initialBackoff = const Duration(seconds: 1),
    this.maxBackoff = const Duration(seconds: 60),
    this.backoffFactor = 2.0,
    this.jitter = 0.2,
    this.connectTimeout = const Duration(seconds: 15),
    this.helloTimeout = const Duration(seconds: 15),
    this.pingInterval = const Duration(seconds: 30),
    this.stableAfter = const Duration(seconds: 10),
    this.maxFrameChars = 4 * 1024 * 1024,
    this.httpClient,
    Random? random,
    this.sleep,
  }) : _random = random ?? Random();

  /// The relay's base URL (`https://relay.example`); `ws(s)://` is derived from it.
  final Uri relayUrl;
  final OwnerClient client;
  final OwnerAgent agent;
  final OwnerSocketListener? listener;
  final UnixClock clock;

  /// First wait after a failed attempt (default 1 s); multiplied by [backoffFactor] up to [maxBackoff].
  final Duration initialBackoff;

  /// Longest wait between attempts (default 60 s).
  final Duration maxBackoff;
  final double backoffFactor;

  /// Random share added to a wait, 0..1 of it (default 0.2), so that many owners do not reconnect together.
  final double jitter;

  /// Time allowed to open the connection (default 15 s).
  final Duration connectTimeout;

  /// Time allowed from open until the relay's `hello` (default 15 s).
  final Duration helloTimeout;

  /// The client pings the relay this often and drops a silent socket (default 30 s; the relay pings too).
  final Duration pingInterval;

  /// A connection that stayed up this long resets the back-off (default 10 s).
  final Duration stableAfter;

  /// Frames longer than this (UTF-16 units) are dropped (the relay limits messages to 4 MiB).
  final int maxFrameChars;

  /// For tests and special TLS setups; null = a fresh `HttpClient`.
  final HttpClient? httpClient;
  final Random _random;

  /// Replaces the real waiting between attempts (tests); null = a timer that [stop] can interrupt.
  final Future<void> Function(Duration)? sleep;

  final StreamController<OwnerSocketStatus> _status =
      StreamController<OwnerSocketStatus>.broadcast();
  OwnerSocketStatus _current = const OwnerSocketStatus(
    OwnerSocketState.stopped,
  );
  WebSocket? _ws;
  bool _running = false;
  Completer<void>? _wake;
  Future<void>? _loop;
  int _attempt = 0;

  /// Status changes (also the current one is available as [status]).
  Stream<OwnerSocketStatus> get statusChanges => _status.stream;

  OwnerSocketStatus get status => _current;

  bool get isRunning => _running;

  void _set(OwnerSocketStatus s) {
    _current = s;
    if (!_status.isClosed) _status.add(s);
  }

  /// The `ws(s)://` address the driver connects to.
  Uri get socketUrl {
    final scheme = relayUrl.scheme == 'https' ? 'wss' : 'ws';
    final base = relayUrl.toString().replaceAll(RegExp(r'/+$'), '');
    return Uri.parse(
      '$scheme${base.substring(relayUrl.scheme.length)}/v1/collab/owner/ws',
    );
  }

  /// Starts connecting (and reconnecting) in the background. No-op when already running.
  void start() {
    if (_running) return;
    _running = true;
    _attempt = 0;
    _loop = _run();
  }

  /// Stops, closes the socket and cancels running jobs. Completes when the loop has ended.
  Future<void> stop() async {
    _running = false;
    _wake?.complete();
    final ws = _ws;
    if (ws != null) {
      try {
        await ws.close(WebSocketStatus.goingAway);
      } on Object {
        // already gone
      }
    }
    await _loop;
    _loop = null;
    agent.cancelAllJobs();
    _set(const OwnerSocketStatus(OwnerSocketState.stopped));
  }

  Future<void> _wait(Duration d) async {
    final sleeper = sleep;
    if (sleeper != null) {
      await sleeper(d);
      return;
    }
    final wake = Completer<void>();
    _wake = wake;
    final timer = Timer(d, () {
      if (!wake.isCompleted) wake.complete();
    });
    await wake.future;
    timer.cancel();
    _wake = null;
  }

  Duration _nextBackoff(Duration current) {
    final next = Duration(
      microseconds: min(
        (current.inMicroseconds * backoffFactor).round(),
        maxBackoff.inMicroseconds,
      ),
    );
    return next < initialBackoff ? initialBackoff : next;
  }

  Duration _withJitter(Duration d) => Duration(
    microseconds: (d.inMicroseconds * (1 + jitter * _random.nextDouble()))
        .round(),
  );

  Future<void> _run() async {
    var backoff = initialBackoff;
    while (_running) {
      _attempt++;
      _set(OwnerSocketStatus(OwnerSocketState.connecting, attempt: _attempt));
      final started = DateTime.now();
      String? error;
      try {
        error = await _connectOnce();
      } on Object catch (e) {
        error = _describe(e);
      }
      agent.cancelAllJobs();
      if (!_running) break;
      if (_current.state == OwnerSocketState.incompatible) {
        _running = false;
        break;
      }
      if (DateTime.now().difference(started) >= stableAfter) {
        backoff = initialBackoff;
      }
      final wait = _withJitter(backoff);
      _set(
        OwnerSocketStatus(
          OwnerSocketState.backoff,
          error: error,
          retryIn: wait,
          attempt: _attempt,
        ),
      );
      await _wait(wait);
      backoff = _nextBackoff(backoff);
    }
  }

  /// A short description of a failure that cannot contain a secret.
  String _describe(Object e) {
    if (e is TimeoutException) return 'timeout';
    if (e is WebSocketException) return 'websocket: ${_trim(e.message)}';
    if (e is SocketException) return 'network: ${_trim(e.message)}';
    if (e is HandshakeException) return 'tls handshake failed';
    return e.runtimeType.toString();
  }

  String _trim(String s) => s.length > 120 ? s.substring(0, 120) : s;

  /// One connection from open to close. Returns why it ended (null: closed by the relay normally).
  Future<String?> _connectOnce() async {
    final req = client.socket(clock);
    final ws = await WebSocket.connect(
      socketUrl.toString(),
      headers: {for (final (k, v) in req.headers) k: v},
      customClient: httpClient,
    ).timeout(connectTimeout);
    if (!_running) {
      await ws.close();
      return null;
    }
    ws.pingInterval = pingInterval;
    _ws = ws;
    final done = Completer<String?>();
    var gotHello = false;
    final helloTimer = Timer(helloTimeout, () {
      if (!gotHello && !done.isCompleted) {
        done.complete('no hello');
        ws.close(WebSocketStatus.policyViolation);
      }
    });

    FutureOr<void> sink(OwnerFrame frame) {
      if (ws.readyState != WebSocket.open)
        throw const SocketException('closed');
      ws.add(frame.encode());
    }

    final sub = ws.listen(
      (message) {
        if (message is! String || message.length > maxFrameChars) return;
        final RelayFrame? frame;
        try {
          frame = RelayFrame.parse(message);
        } on FormatException {
          return; // a malformed frame is dropped
        }
        switch (frame) {
          case null:
            break; // unknown type: ignored
          case HelloFrame():
            if (frame.protocol != protocolVersion) {
              _set(
                OwnerSocketStatus(
                  OwnerSocketState.incompatible,
                  error: 'the relay speaks protocol ${frame.protocol}',
                ),
              );
              if (!done.isCompleted) done.complete('incompatible protocol');
              ws.close(WebSocketStatus.policyViolation);
              return;
            }
            if (frame.ownerId != client.ownerId) {
              if (!done.isCompleted) done.complete('hello for another owner');
              ws.close(WebSocketStatus.policyViolation);
              return;
            }
            gotHello = true;
            helloTimer.cancel();
            _attempt = 0;
            _set(const OwnerSocketStatus(OwnerSocketState.connected));
          case RequestPendingFrame():
            listener?.onRequestPending(frame.request);
          case RequestUpdatedFrame():
            listener?.onRequestUpdated(frame.requestId, frame.status);
          case JobFrame():
            unawaited(agent.handleJob(frame, sink));
          case JobCancelFrame():
            agent.cancelJob(frame.jobId);
        }
      },
      onError: (Object e) {
        if (!done.isCompleted) done.complete(_describe(e));
      },
      onDone: () {
        if (!done.isCompleted) done.complete(null);
      },
      cancelOnError: true,
    );
    try {
      return await done.future;
    } finally {
      helloTimer.cancel();
      await sub.cancel();
      _ws = null;
      try {
        await ws.close();
      } on Object {
        // already closed
      }
    }
  }
}
