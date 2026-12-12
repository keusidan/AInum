/// The Owner Agent core: runs on the owner's side, holds no key itself, and serves guest requests for the
/// owner. The real API key stays in the caller's secret store ([KeyLookup]); the agent asks for it for the
/// duration of one upstream call, and never puts it into a frame sent to the relay.
///
/// The agent is transport-agnostic: the caller feeds it [JobFrame]s from the relay socket and forwards the
/// [OwnerFrame]s it emits (see [OwnerSocket] for the production driver). The agent keeps its own copy of the
/// grants the owner approved and enforces them again, so a relay that lies about a grant gets nothing from the
/// owner's key.
///
/// Security properties (spec section 11):
///  * before the key is looked up the agent checks the route, the body, the grant it recorded itself, the
///    guest signature (when the grant requires it, against the guest key of the agent's OWN record and the body
///    the agent received), the enabled models and the grant's model/tool scope, and admits the request with its
///    own meter (state, concurrency, rate, budget);
///  * the key is handed to the [Upstream] call only. It is never in a frame, a log line, an error text, the
///    saved state, [toString] or an exception message; provider error bodies are scrubbed of it in all its
///    encodings;
///  * a provider 401/403/407 is reported as `502 upstream_auth_failed` without the body.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:math' show min;
import 'dart:typed_data';

import '../core/secret_placeholders.dart' show SecretRedaction;
import 'chat.dart';
import 'clock.dart';
import 'crypto.dart';
import 'grant.dart';
import 'meter.dart';
import 'protocol.dart';
import 'scope.dart';

/// A secret value that never prints itself.
class SecretString {
  SecretString(String value) : _value = value;

  final String _value;

  /// The secret. Call it only where the secret must be used (the provider call).
  String expose() => _value;

  @override
  String toString() => 'SecretString(***)';
}

/// The owner's secret store, seen from the agent: the key for an upstream provider id, on demand.
/// May be asynchronous (a platform keystore). Null = no key stored.
abstract interface class KeyLookup {
  FutureOr<SecretString?> lookup(String upstreamId);
}

/// The upstream could not be reached or answered badly. The message must never contain the key.
class UpstreamError implements Exception {
  const UpstreamError(this.message);

  final String message;

  @override
  String toString() => 'UpstreamError($message)';
}

/// Lets the agent stop a running upstream call (the guest went away or the relay asked to cancel).
class JobCancelToken {
  final Completer<void> _completer = Completer<void>();

  bool get isCancelled => _completer.isCompleted;

  /// Completes when [cancel] is called.
  Future<void> get whenCancelled => _completer.future;

  void cancel() {
    if (!_completer.isCompleted) _completer.complete();
  }
}

/// One call to the owner's provider. The implementation puts [apiKey] into the provider's auth header.
class UpstreamRequest {
  const UpstreamRequest({
    required this.upstreamId,
    required this.model,
    required this.body,
    required this.stream,
    required this.apiKey,
    required this.cancel,
  });

  final String upstreamId;
  final String model;

  /// The guest's JSON body (possibly with `stream_options` added by the agent).
  final Uint8List body;
  final bool stream;
  final SecretString apiKey;

  /// Abort the HTTP call when it is cancelled.
  final JobCancelToken cancel;

  @override
  String toString() =>
      'UpstreamRequest(upstream: $upstreamId, model: $model, apiKey: ***)';
}

class UpstreamResponse {
  const UpstreamResponse({
    required this.status,
    required this.body,
    this.contentType,
  });

  final int status;
  final String? contentType;
  final Stream<List<int>> body;
}

/// The upstream HTTP call (the caller's HTTP client): `POST <provider>/chat/completions`.
abstract interface class Upstream {
  Future<UpstreamResponse> chat(UpstreamRequest request);
}

class OwnerAgentConfig {
  OwnerAgentConfig({
    required this.ownerId,
    required this.ownerName,
    required Map<String, String> models,
    this.limits = const ScopeLimits(),
    this.skewSecs = 300,
    this.assumedMaxTokens = 4096,
    this.requestStreamUsage = false,
    this.maxErrorBodyBytes = 16 * 1024,
    this.maxBodyBytes = 1 << 20,
    this.maxChunkBytes = 1 << 20,
  }) : models = Map.of(models);

  final String ownerId;
  final String ownerName;

  /// The models the owner has ENABLED: model id -> upstream (provider) id used to look up the key.
  /// May be changed while the agent runs (the next job sees it).
  final Map<String, String> models;

  /// Ceilings for grants; `allowedModels` is always replaced by the keys of [models].
  final ScopeLimits limits;
  final int skewSecs;
  final int assumedMaxTokens;

  /// Ask the upstream for token usage in streams (`stream_options.include_usage`) when the guest did not.
  final bool requestStreamUsage;

  /// How much of an upstream error body is passed on (after redaction).
  final int maxErrorBodyBytes;
  final int maxBodyBytes;

  /// A provider chunk larger than this is split into several `job_chunk` frames (the relay limits a message
  /// to 4 MiB; base64 adds a third).
  final int maxChunkBytes;
}

enum GrantErrorKind { wrongOwner, badGuestKey, scope, unknown, notAllowed }

/// A grant operation the agent refused.
class GrantException implements Exception {
  const GrantException(this.kind, [this.scopeError]);

  final GrantErrorKind kind;
  final ScopeError? scopeError;

  @override
  String toString() => switch (kind) {
    GrantErrorKind.wrongOwner => 'grant belongs to another owner',
    GrantErrorKind.badGuestKey => 'grant has an invalid guest key',
    GrantErrorKind.scope => 'scope rejected: ${scopeError?.code}',
    GrantErrorKind.unknown => 'unknown grant',
    GrantErrorKind.notAllowed => 'grant is final',
  };

  @override
  bool operator ==(Object other) =>
      other is GrantException &&
      other.kind == kind &&
      other.scopeError == scopeError;

  @override
  int get hashCode => Object.hash(kind, scopeError);
}

/// The agent's persistent state (grants with their meters): no key, no token, no reservations. The caller
/// stores it wherever it keeps settings.
class AgentState {
  const AgentState(this.grants);

  final List<GrantRuntime> grants;

  factory AgentState.fromJson(Object? json) {
    if (json is! Map) throw const FormatException('state must be an object');
    final g = json['grants'];
    if (g is! List) throw const FormatException('grants must be a list');
    return AgentState([for (final e in g) GrantRuntime.fromJson(e)]);
  }

  Map<String, Object?> toJson() => {
    'grants': [for (final g in grants) g.toJson()],
  };
}

/// A running job. [stop] is set when the job is cut because of its grant (not because the guest left).
class _Job {
  _Job(this.grantId, this.cancel);

  final String grantId;
  final JobCancelToken cancel;
  UseError? stop;
}

/// How often a running stream looks at its grant (time based expiry has no event that could wake it).
const Duration _grantWatchInterval = Duration(milliseconds: 250);

/// Receives the frames of one job. May be asynchronous (back-pressure); throwing means "the socket is gone".
typedef FrameSink = FutureOr<void> Function(OwnerFrame frame);

class OwnerAgent {
  OwnerAgent({
    required this.config,
    required this.keys,
    required this.upstream,
    this.clock = const SystemClock(),
    this.onChanged,
  }) : _replay = ReplayGuard(config.skewSecs);

  final OwnerAgentConfig config;

  /// The owner's secret store (the only place the real key comes from).
  final KeyLookup keys;
  final Upstream upstream;
  final UnixClock clock;
  final ReplayGuard _replay;
  final Map<String, GrantRuntime> _grants = {};
  final Map<String, _Job> _jobs = {};

  /// Called after the persistent state changed (grants, meters): save [exportState] then.
  final void Function()? onChanged;

  void _changed() => onChanged?.call();

  /// The limits grants are checked against: the configured ceilings, restricted to the enabled models.
  ScopeLimits get limits =>
      config.limits.copyWith(allowedModels: config.models.keys.toList());

  /// Records a grant the owner approved (the relay's reply to the approval). Refuses a grant that is not
  /// within the owner's limits, so a relay cannot widen what the owner agreed to.
  void addGrant(Grant grant) {
    if (grant.ownerId != config.ownerId) {
      throw const GrantException(GrantErrorKind.wrongOwner);
    }
    if (parsePublicKey(grant.guestPublicKey) == null) {
      throw const GrantException(GrantErrorKind.badGuestKey);
    }
    final err = validateScope(
      grant.scope,
      grant.expiresAt - grant.createdAt,
      limits,
    );
    if (err != null) throw GrantException(GrantErrorKind.scope, err);
    _grants[grant.grantId] = GrantRuntime(grant);
    _changed();
  }

  /// Pause/resume, replace the scope, change the lifetime. Validated like an approval; applies to the next
  /// request. Expired and revoked grants are final.
  void applyUpdate(String grantId, GrantUpdate update) {
    final now = clock.now();
    final lim = limits;
    final rt = _grants[grantId];
    if (rt == null) throw const GrantException(GrantErrorKind.unknown);
    final state = rt.grant.state(now);
    if (state == GrantState.revoked || state == GrantState.expired) {
      throw const GrantException(GrantErrorKind.notAllowed);
    }
    final newScope = update.scope ?? rt.grant.scope;
    final newExpiry = update.ttlSecs == null
        ? rt.grant.expiresAt
        : now + update.ttlSecs!;
    final ttl = newExpiry - now;
    final err = validateScope(
      newScope,
      ttl < lim.minTtlSecs ? lim.minTtlSecs : ttl,
      lim,
    );
    if (err != null) throw GrantException(GrantErrorKind.scope, err);
    if (update.scope != null) rt.grant.scope = update.scope!;
    rt.grant.expiresAt = newExpiry;
    if (update.paused != null) rt.grant.paused = update.paused!;
    // D21: a grant that is not usable any more stops the answers that are being produced for it
    _stopUnusableJobs(grantId, now);
    _changed();
  }

  void revoke(String grantId) {
    final rt = _grants[grantId];
    if (rt == null) throw const GrantException(GrantErrorKind.unknown);
    final now = clock.now();
    rt.grant.revokedAt ??= now;
    _stopUnusableJobs(grantId, now);
    _changed();
  }

  /// Cuts every running job of [grantId] if the grant cannot be used right now (revoked, expired, paused).
  /// The upstream calls are aborted at once; each job then reports a `job_error` with the reason and books
  /// what it had used. A job that was cut is never revived: resuming only affects later requests.
  void _stopUnusableJobs(String grantId, int now) {
    final err = _grants[grantId]?.grant.stateError(now);
    if (err == null) return;
    for (final job in _jobs.values) {
      if (job.grantId != grantId) continue;
      job.stop ??= err;
      job.cancel.cancel();
    }
  }

  /// Checks the grants of the running jobs now and cuts those whose grant ended (expiry has no other
  /// trigger). Running jobs also do this themselves a few times a second.
  void enforceGrants() {
    final now = clock.now();
    for (final id in {for (final j in _jobs.values) j.grantId}) {
      _stopUnusableJobs(id, now);
    }
  }

  /// Number of jobs that are running (for tests and status displays).
  int get runningJobs => _jobs.length;

  /// All grants as the owner's UI shows them, oldest first.
  List<GrantView> grants() {
    final now = clock.now();
    final v = [
      for (final rt in _grants.values)
        GrantView.build(rt, config.ownerName, now),
    ];
    v.sort((a, b) {
      final c = a.createdAt.compareTo(b.createdAt);
      return c != 0 ? c : a.grantId.compareTo(b.grantId);
    });
    return v;
  }

  AgentState exportState() => AgentState(_grants.values.toList());

  void importState(AgentState state) {
    _grants.clear();
    for (final rt in state.grants) {
      rt.meter.clearInflight();
      _grants[rt.grant.grantId] = rt;
    }
  }

  /// Stops a running job (the guest went away or the relay asked to cancel).
  void cancelJob(String jobId) => _jobs[jobId]?.cancel.cancel();

  /// Stops every running job (the owner socket was lost).
  void cancelAllJobs() {
    for (final j in _jobs.values) {
      j.cancel.cancel();
    }
  }

  JobErrorFrame _fail(String jobId, int status, String code, String message) =>
      JobErrorFrame(jobId, status: status, code: code, message: message);

  /// Serves one job. Emits [JobHeadFrame], [JobChunkFrame]s and [JobEndFrame], or a single [JobErrorFrame].
  Future<void> handleJob(JobFrame job, FrameSink out) async {
    final cancel = JobCancelToken();
    _jobs[job.jobId] = _Job(job.grantId, cancel);
    final watch = Timer.periodic(_grantWatchInterval, (_) => enforceGrants());
    try {
      final failure = await _runJob(job, out, cancel);
      if (failure != null) {
        try {
          await out(failure);
        } on Object {
          // the socket is gone
        }
      }
    } finally {
      watch.cancel();
      _jobs.remove(job.jobId);
    }
  }

  /// The error that ends a job that was cut: the grant's reason, or null when the guest/relay cancelled.
  JobErrorFrame _cutFrame(String jobId) {
    final why = _jobs[jobId]?.stop;
    return why != null
        ? _fail(jobId, why.httpStatus, why.code, why.message)
        : _fail(jobId, 499, 'job_cancelled', 'the request was cancelled');
  }

  /// Checks everything that decides whether the key may be used; on success returns what the upstream call
  /// needs and the reservation. All of it is synchronous, so no other job can interleave between the check
  /// and the reservation.
  ({ChatInfo info, Ticket ticket})? _authorize(
    JobFrame job,
    Uint8List body,
    List<JobErrorFrame> failure,
  ) {
    final now = clock.now();
    final id = job.jobId;
    JobErrorFrame fail(int s, String c, String m) => _fail(id, s, c, m);
    if (job.method.toUpperCase() != 'POST' || job.path != pathChat) {
      failure.add(fail(404, 'route_not_granted', 'unknown route'));
      return null;
    }
    if (body.length > config.maxBodyBytes) {
      failure.add(fail(413, 'body_too_large', 'request body is too large'));
      return null;
    }
    final ChatInfo info;
    try {
      info = parseChatRequest(body);
    } on ChatParseException catch (e) {
      failure.add(
        fail(400, e.code, 'the request body is not a valid chat request'),
      );
      return null;
    }
    final rt = _grants[job.grantId];
    if (rt == null) {
      failure.add(fail(403, 'unknown_grant', 'no such grant for this owner'));
      return null;
    }
    if (rt.grant.scope.requireSignature) {
      final sig = job.sig;
      if (sig == null) {
        failure.add(
          fail(
            401,
            'signature_required',
            'this access requires a signed request',
          ),
        );
        return null;
      }
      final err = _replay.verify(
        now,
        rt.grant.guestPublicKey,
        RequestRef(
          subject: 'grant:${job.grantId}',
          method: job.method,
          target: job.path,
          body: body,
        ),
        sig,
      );
      if (err != null) {
        failure.add(
          fail(401, err.code, 'the request signature was not accepted'),
        );
        return null;
      }
    }
    if (!config.models.containsKey(info.model)) {
      failure.add(
        fail(403, 'model_not_enabled', 'the owner no longer offers this model'),
      );
      return null;
    }
    final req = UseRequest(
      model: info.model,
      route: routeChat,
      usesTools: info.usesTools,
      estimatedTokens: estimatedCost(
        body.length,
        info,
        config.assumedMaxTokens,
      ),
    );
    try {
      final ticket = rt.admit(now, req);
      return (info: info, ticket: ticket);
    } on UseError catch (e) {
      failure.add(fail(e.httpStatus, e.code, e.message));
      return null;
    }
  }

  void _settle(String grantId, Ticket ticket, TokenUsage? usage) {
    final now = clock.now();
    final rt = _grants[grantId];
    if (rt == null) return;
    if (usage != null) {
      rt.finish(now, ticket, usage.total);
    } else {
      rt.abort(ticket);
    }
    _changed();
  }

  Future<JobErrorFrame?> _runJob(
    JobFrame job,
    FrameSink out,
    JobCancelToken cancel,
  ) async {
    final id = job.jobId;
    // refuse an oversized body before decoding it
    if (job.bodyB64.length / 4 * 3 > config.maxBodyBytes + 3) {
      return _fail(id, 413, 'body_too_large', 'request body is too large');
    }
    final body = b64Decode(job.bodyB64);
    if (body == null) {
      return _fail(
        id,
        400,
        'invalid_body',
        'the request body is not valid base64',
      );
    }
    final failure = <JobErrorFrame>[];
    final auth = _authorize(job, body, failure);
    if (auth == null) return failure.single;
    final info = auth.info;
    final ticket = auth.ticket;
    final upstreamId = config.models[info.model] ?? '';

    SecretString? apiKey;
    try {
      apiKey = await keys.lookup(upstreamId);
    } on Object {
      apiKey = null; // a failing secret store is "no key"; the error text is not passed on
    }
    if (apiKey == null) {
      _settle(job.grantId, ticket, null);
      return _fail(
        id,
        503,
        'owner_key_missing',
        'the owner has no key configured for this model',
      );
    }
    final keyText = apiKey.expose();
    UpstreamResponse? answer;
    var callFailed = false;
    final call = upstream.chat(
      UpstreamRequest(
        upstreamId: upstreamId,
        model: info.model,
        body: _prepareBody(body, info),
        stream: info.stream,
        apiKey: apiKey,
        cancel: cancel,
      ),
    );
    final settled = call.then<void>(
      (r) => answer = r,
      onError: (Object _) => callFailed = true,
    );
    await Future.any<void>([settled, cancel.whenCancelled]);
    if (answer == null && !callFailed) {
      // cut before the provider answered (a long wait before the first byte is the normal case for answers
      // that are not streamed): nothing was delivered, so nothing is charged
      unawaited(
        call.then<void>(
          (r) => r.body.listen(null).cancel(),
          onError: (Object _) {},
        ),
      );
      _settle(job.grantId, ticket, null);
      return _cutFrame(id);
    }
    if (callFailed || answer == null) {
      _settle(job.grantId, ticket, null);
      return _fail(
        id,
        502,
        'upstream_unreachable',
        "the owner's provider could not be reached",
      );
    }
    final resp = answer!;
    if (resp.status == 401 || resp.status == 403 || resp.status == 407) {
      unawaited(resp.body.listen(null).cancel());
      _settle(job.grantId, ticket, null);
      return _fail(
        id,
        502,
        'upstream_auth_failed',
        "the owner's provider did not accept the request",
      );
    }
    if (resp.status < 200 || resp.status >= 300) {
      final frames = await _errorPassthrough(id, resp, keyText);
      _settle(job.grantId, ticket, null);
      for (final f in frames) {
        try {
          await out(f);
        } on Object {
          break;
        }
      }
      return null;
    }

    if (cancel.isCancelled) {
      unawaited(resp.body.listen(null).cancel());
      _settle(job.grantId, ticket, null);
      return _cutFrame(id);
    }
    final tracker = UsageTracker(stream: info.stream);
    var ok = true;
    var failed = false;
    try {
      await out(
        JobHeadFrame(id, status: resp.status, contentType: resp.contentType),
      );
    } on Object {
      ok = false;
    }
    final it = StreamIterator<List<int>>(resp.body);
    try {
      while (ok) {
        // once a job was cut nothing more of the provider's answer is passed on
        if (cancel.isCancelled) {
          ok = false;
          break;
        }
        final next = await Future.any<bool?>([
          it.moveNext(),
          cancel.whenCancelled.then<bool?>((_) => null),
        ]);
        if (next == null) {
          ok = false; // cancelled
          break;
        }
        if (!next) break; // the provider finished
        if (cancel.isCancelled) {
          ok = false;
          break;
        }
        final chunk = it.current;
        tracker.feed(chunk);
        try {
          for (var i = 0; i < chunk.length; i += config.maxChunkBytes) {
            final end = min(i + config.maxChunkBytes, chunk.length);
            await out(
              JobChunkFrame(
                id,
                b64Encode(
                  i == 0 && end == chunk.length ? chunk : chunk.sublist(i, end),
                ),
              ),
            );
          }
        } on Object {
          ok = false;
        }
      }
    } on Object {
      failed = true;
    } finally {
      unawaited(it.cancel().catchError((Object _) {}));
    }
    final usage = tracker.finish(body.length);
    _settle(job.grantId, ticket, usage);
    final stopped = _jobs[id]?.stop;
    if (stopped != null) {
      // The grant ended while the answer was running: the guest side gets a clear end, not silence.
      return _fail(id, stopped.httpStatus, stopped.code, stopped.message);
    }
    if (failed) {
      return _fail(
        id,
        502,
        'upstream_interrupted',
        "the owner's provider stopped answering",
      );
    }
    if (ok) {
      try {
        await out(JobEndFrame(id, usage));
      } on Object {
        // the socket is gone
      }
    }
    return null;
  }

  Uint8List _prepareBody(Uint8List body, ChatInfo info) {
    if (!(config.requestStreamUsage && info.stream)) return body;
    try {
      final v = jsonDecode(utf8.decode(body));
      if (v is! Map) return body;
      final so = v['stream_options'];
      final Map<String, Object?> opts = so is Map
          ? so.cast<String, Object?>()
          : <String, Object?>{};
      if (so == null || so is Map) {
        opts.putIfAbsent('include_usage', () => true);
        v['stream_options'] = opts;
      }
      return Uint8List.fromList(utf8.encode(jsonEncode(v)));
    } on FormatException {
      return body;
    }
  }

  /// A provider error (other than an auth failure): the status passes, the body is cut and scrubbed of the
  /// key in all its encodings.
  Future<List<OwnerFrame>> _errorPassthrough(
    String id,
    UpstreamResponse resp,
    String key,
  ) async {
    final status = (resp.status >= 400 && resp.status < 600)
        ? resp.status
        : 502;
    final collected = BytesBuilder(copy: false);
    var cut = false;
    final it = StreamIterator<List<int>>(resp.body);
    try {
      while (await it.moveNext()) {
        final chunk = it.current;
        final room = config.maxErrorBodyBytes - collected.length;
        collected.add(chunk.length <= room ? chunk : chunk.sublist(0, room));
        if (room <= chunk.length) {
          cut = true;
          break;
        }
      }
    } on Object {
      // what was read so far is passed on
    } finally {
      unawaited(it.cancel().catchError((Object _) {}));
    }
    final text = utf8.decode(collected.takeBytes(), allowMalformed: true);
    final clean = SecretRedaction.redact(text, {
      'owner_key': key,
    }, trimTail: cut);
    return [
      JobHeadFrame(id, status: status, contentType: resp.contentType),
      JobChunkFrame(id, b64Encode(utf8.encode(clean))),
      JobEndFrame(id, const TokenUsage()),
    ];
  }

  @override
  String toString() =>
      'OwnerAgent(${config.ownerId}, ${_grants.length} grants)';
}
