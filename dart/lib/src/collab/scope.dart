/// What a grant allows ([GrantScope]) and the limits a scope is checked against ([ScopeLimits]).
///
/// Security property: validation REJECTS a scope that goes beyond the limits; it never clamps it to fit
/// (decision D7), so what the owner approved is exactly what is enforced.
library;

/// Default lifetime of a grant when the owner does not choose one: 24 hours.
const int defaultTtlSecs = 86400;

/// What an approval is pre-filled with (the owner's decision): 400 000 tokens over the whole lifetime of the grant
/// (no budget period, so nothing resets), 60 requests per minute, concurrency 4, a lifetime of 7 days, tools off,
/// one model. Suggestions the owner can change; the owner's own
/// ceilings still decide what is accepted. (Not to be confused with `ScopeLimits.maxBudgetTokens`, a ceiling.)
const int approvalDefaultBudgetTokens = 400000;

/// The budget period of the approval default: none (`null`), one budget for the grant's whole lifetime.
const int? approvalDefaultPeriodSecs = null;
const int approvalDefaultRequestsPerMinute = 60;
const int approvalDefaultConcurrency = 4;
const int approvalDefaultTtlSecs = 7 * 86400;

/// The only route in protocol version 1: `POST /v1/chat/completions`.
const String routeChat = 'chat';
const List<String> knownRoutes = [routeChat];
const int maxModelIdChars = 128;

Never _bad(String message) => throw FormatException(message);

int _uint(Object? v, String name) {
  if (v is int && v >= 0) return v;
  _bad('$name must be a non-negative integer');
}

Map<String, Object?> _obj(Object? v, String name) {
  if (v is Map) return v.cast<String, Object?>();
  _bad('$name must be an object');
}

List<String> _strings(Object? v, String name) {
  if (v is List && v.every((e) => e is String)) return v.cast<String>();
  _bad('$name must be a list of strings');
}

/// Prompt + completion tokens allowed per window.
class GrantBudget {
  const GrantBudget({required this.tokens, this.periodSecs});

  final int tokens;

  /// Window length in seconds, counted from the grant's creation; null = one budget for the whole lifetime.
  final int? periodSecs;

  factory GrantBudget.fromJson(Object? json) {
    final o = _obj(json, 'budget');
    final period = o['period_secs'];
    return GrantBudget(
      tokens: _uint(o['tokens'], 'budget.tokens'),
      periodSecs: period == null ? null : _uint(period, 'budget.period_secs'),
    );
  }

  Map<String, Object?> toJson() => {
    'tokens': tokens,
    'period_secs': periodSecs,
  };

  @override
  bool operator ==(Object other) =>
      other is GrantBudget &&
      other.tokens == tokens &&
      other.periodSecs == periodSecs;

  @override
  int get hashCode => Object.hash(tokens, periodSecs);

  @override
  String toString() => 'GrantBudget($tokens per ${periodSecs ?? 'lifetime'})';
}

/// What a guest may do with an owner's models.
class GrantScope {
  GrantScope({
    required List<String> models,
    required this.budget,
    required this.requestsPerMinute,
    required this.maxConcurrency,
    List<String> routes = const [routeChat],
    this.allowTools = false,
    this.requireSignature = false,
  }) : models = List.unmodifiable(models),
       routes = List.unmodifiable(routes);

  /// The conservative starting point offered to an owner: one model, 50 000 tokens per 24 h, 10 requests per
  /// minute, concurrency 1, chat only, tools off, no signature requirement.
  factory GrantScope.conservative(List<String> models) => GrantScope(
    models: models,
    budget: const GrantBudget(tokens: 50000, periodSecs: defaultTtlSecs),
    requestsPerMinute: 10,
    maxConcurrency: 1,
  );

  /// The scope an approval starts from: [approvalDefaultBudgetTokens] over the grant's whole lifetime (no budget
  /// period), [approvalDefaultRequestsPerMinute] requests per minute, concurrency [approvalDefaultConcurrency], chat only, tools off, no signature
  /// requirement. The lifetime to pre-fill is [approvalDefaultTtlSecs].
  factory GrantScope.approvalDefault(List<String> models) => GrantScope(
    models: models,
    budget: const GrantBudget(
      tokens: approvalDefaultBudgetTokens,
      periodSecs: approvalDefaultPeriodSecs,
    ),
    requestsPerMinute: approvalDefaultRequestsPerMinute,
    maxConcurrency: approvalDefaultConcurrency,
  );

  /// Model ids the guest may use (never empty, no duplicates).
  final List<String> models;
  final GrantBudget budget;
  final int requestsPerMinute;
  final int maxConcurrency;

  /// Allowed routes; only `"chat"` exists.
  final List<String> routes;

  /// Whether the request may carry `tools` / `functions`. Off by default.
  final bool allowTools;

  /// Whether every guest request must carry a valid Ed25519 signature in addition to the token.
  final bool requireSignature;

  bool allowsModel(String model) => models.contains(model);

  bool allowsRoute(String route) => routes.contains(route);

  /// Reads the JSON of a scope; absent `routes`, `allow_tools`, `require_signature` take their defaults and
  /// unknown fields are ignored. Throws [FormatException] on a wrong shape.
  factory GrantScope.fromJson(Object? json) {
    final o = _obj(json, 'scope');
    final tools = o['allow_tools'];
    final sig = o['require_signature'];
    if (tools != null && tools is! bool) _bad('allow_tools must be a boolean');
    if (sig != null && sig is! bool)
      _bad('require_signature must be a boolean');
    return GrantScope(
      models: _strings(o['models'], 'models'),
      budget: GrantBudget.fromJson(o['budget']),
      requestsPerMinute: _uint(o['requests_per_minute'], 'requests_per_minute'),
      maxConcurrency: _uint(o['max_concurrency'], 'max_concurrency'),
      routes: o['routes'] == null
          ? const [routeChat]
          : _strings(o['routes'], 'routes'),
      allowTools: tools as bool? ?? false,
      requireSignature: sig as bool? ?? false,
    );
  }

  Map<String, Object?> toJson() => {
    'models': models,
    'budget': budget.toJson(),
    'requests_per_minute': requestsPerMinute,
    'max_concurrency': maxConcurrency,
    'routes': routes,
    'allow_tools': allowTools,
    'require_signature': requireSignature,
  };

  GrantScope copyWith({
    List<String>? models,
    GrantBudget? budget,
    int? requestsPerMinute,
    int? maxConcurrency,
    List<String>? routes,
    bool? allowTools,
    bool? requireSignature,
  }) => GrantScope(
    models: models ?? this.models,
    budget: budget ?? this.budget,
    requestsPerMinute: requestsPerMinute ?? this.requestsPerMinute,
    maxConcurrency: maxConcurrency ?? this.maxConcurrency,
    routes: routes ?? this.routes,
    allowTools: allowTools ?? this.allowTools,
    requireSignature: requireSignature ?? this.requireSignature,
  );

  @override
  bool operator ==(Object other) =>
      other is GrantScope &&
      _listEq(other.models, models) &&
      other.budget == budget &&
      other.requestsPerMinute == requestsPerMinute &&
      other.maxConcurrency == maxConcurrency &&
      _listEq(other.routes, routes) &&
      other.allowTools == allowTools &&
      other.requireSignature == requireSignature;

  @override
  int get hashCode => Object.hash(
    Object.hashAll(models),
    budget,
    requestsPerMinute,
    maxConcurrency,
    Object.hashAll(routes),
    allowTools,
    requireSignature,
  );

  @override
  String toString() => 'GrantScope(${toJson()})';
}

bool _listEq(List<String> a, List<String> b) {
  if (a.length != b.length) return false;
  for (var i = 0; i < a.length; i++) {
    if (a[i] != b[i]) return false;
  }
  return true;
}

/// The ceiling a scope is checked against: the owner's own limits in the owner agent, the operator's in the
/// relay.
class ScopeLimits {
  const ScopeLimits({
    this.allowedModels,
    this.maxModels = 64,
    this.maxBudgetTokens = 10000000,
    this.maxRequestsPerMinute = 600,
    this.maxConcurrency = 16,
    this.minTtlSecs = 60,
    this.maxTtlSecs = 30 * 86400,
    this.allowTools = true,
  });

  /// The models that may be granted (the owner's ENABLED models). Null = any (relay side).
  final List<String>? allowedModels;
  final int maxModels;
  final int maxBudgetTokens;
  final int maxRequestsPerMinute;
  final int maxConcurrency;
  final int minTtlSecs;
  final int maxTtlSecs;
  final bool allowTools;

  factory ScopeLimits.fromJson(Object? json) {
    final o = _obj(json, 'limits');
    const d = ScopeLimits();
    final allowed = o['allowed_models'];
    int opt(String k, int fallback) => o[k] == null ? fallback : _uint(o[k], k);
    final tools = o['allow_tools'];
    return ScopeLimits(
      allowedModels: allowed == null
          ? null
          : _strings(allowed, 'allowed_models'),
      maxModels: opt('max_models', d.maxModels),
      maxBudgetTokens: opt('max_budget_tokens', d.maxBudgetTokens),
      maxRequestsPerMinute: opt(
        'max_requests_per_minute',
        d.maxRequestsPerMinute,
      ),
      maxConcurrency: opt('max_concurrency', d.maxConcurrency),
      minTtlSecs: opt('min_ttl_secs', d.minTtlSecs),
      maxTtlSecs: opt('max_ttl_secs', d.maxTtlSecs),
      allowTools: tools is bool ? tools : d.allowTools,
    );
  }

  Map<String, Object?> toJson() => {
    'allowed_models': allowedModels,
    'max_models': maxModels,
    'max_budget_tokens': maxBudgetTokens,
    'max_requests_per_minute': maxRequestsPerMinute,
    'max_concurrency': maxConcurrency,
    'min_ttl_secs': minTtlSecs,
    'max_ttl_secs': maxTtlSecs,
    'allow_tools': allowTools,
  };

  ScopeLimits copyWith({
    List<String>? allowedModels,
    int? maxModels,
    int? maxBudgetTokens,
    int? maxRequestsPerMinute,
    int? maxConcurrency,
    int? minTtlSecs,
    int? maxTtlSecs,
    bool? allowTools,
  }) => ScopeLimits(
    allowedModels: allowedModels ?? this.allowedModels,
    maxModels: maxModels ?? this.maxModels,
    maxBudgetTokens: maxBudgetTokens ?? this.maxBudgetTokens,
    maxRequestsPerMinute: maxRequestsPerMinute ?? this.maxRequestsPerMinute,
    maxConcurrency: maxConcurrency ?? this.maxConcurrency,
    minTtlSecs: minTtlSecs ?? this.minTtlSecs,
    maxTtlSecs: maxTtlSecs ?? this.maxTtlSecs,
    allowTools: allowTools ?? this.allowTools,
  );
}

/// Why a scope was rejected. [code] is the protocol's error code (the `scope_invalid` message names it).
enum ScopeError {
  modelsEmpty('models_empty'),
  modelsTooMany('models_too_many'),
  modelInvalid('model_invalid'),
  modelDuplicate('model_duplicate'),
  modelNotEnabled('model_not_enabled'),
  budgetZero('budget_zero'),
  budgetOverLimit('budget_over_limit'),
  periodInvalid('period_invalid'),
  rpmZero('rpm_zero'),
  rpmOverLimit('rpm_over_limit'),
  concurrencyZero('concurrency_zero'),
  concurrencyOverLimit('concurrency_over_limit'),
  routesEmpty('routes_empty'),
  routeUnknown('route_unknown'),
  toolsNotPermitted('tools_not_permitted'),
  ttlTooShort('ttl_too_short'),
  ttlOverLimit('ttl_over_limit');

  const ScopeError(this.code);
  final String code;

  @override
  String toString() => code;
}

// no control characters, no white space (the Unicode ones included)
final RegExp _badModelChar = RegExp(r'[\u0000- \u007f-   -     　]');

bool _modelIdOk(String id) =>
    id.isNotEmpty &&
    id.runes.length <= maxModelIdChars &&
    !_badModelChar.hasMatch(id);

/// Checks [scope] and its lifetime [ttlSecs] against [limits]. The checks run in this order and the first
/// failure is returned (null = accepted): models (empty, too many, then per model: invalid, duplicate, not
/// enabled), budget (zero, over limit), period, requests per minute, concurrency, routes, tools, ttl.
/// Nothing is clamped and [scope] is never changed.
ScopeError? validateScope(GrantScope scope, int ttlSecs, ScopeLimits limits) {
  if (scope.models.isEmpty) return ScopeError.modelsEmpty;
  if (scope.models.length > limits.maxModels) return ScopeError.modelsTooMany;
  for (var i = 0; i < scope.models.length; i++) {
    final m = scope.models[i];
    if (!_modelIdOk(m)) return ScopeError.modelInvalid;
    if (scope.models.sublist(0, i).contains(m))
      return ScopeError.modelDuplicate;
    final allowed = limits.allowedModels;
    if (allowed != null && !allowed.contains(m)) {
      return ScopeError.modelNotEnabled;
    }
  }
  if (scope.budget.tokens == 0) return ScopeError.budgetZero;
  if (scope.budget.tokens > limits.maxBudgetTokens) {
    return ScopeError.budgetOverLimit;
  }
  if (scope.budget.periodSecs == 0) return ScopeError.periodInvalid;
  if (scope.requestsPerMinute == 0) return ScopeError.rpmZero;
  if (scope.requestsPerMinute > limits.maxRequestsPerMinute) {
    return ScopeError.rpmOverLimit;
  }
  if (scope.maxConcurrency == 0) return ScopeError.concurrencyZero;
  if (scope.maxConcurrency > limits.maxConcurrency) {
    return ScopeError.concurrencyOverLimit;
  }
  if (scope.routes.isEmpty) return ScopeError.routesEmpty;
  if (scope.routes.any((r) => !knownRoutes.contains(r))) {
    return ScopeError.routeUnknown;
  }
  if (scope.allowTools && !limits.allowTools)
    return ScopeError.toolsNotPermitted;
  if (ttlSecs < limits.minTtlSecs) return ScopeError.ttlTooShort;
  if (ttlSecs > limits.maxTtlSecs) return ScopeError.ttlOverLimit;
  return null;
}
