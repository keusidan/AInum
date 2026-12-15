/// The parts of an OpenAI-compatible chat request and response the collaboration layer needs: which model,
/// streaming or not, tools or not, the estimated cost, and the usage actually spent.
///
/// Security property: [parseChatRequest] decides what is checked against a grant (model, tools) and what is
/// reserved from the budget; a request that cannot be understood is refused rather than forwarded. Token
/// counts that do not fit a signed 64-bit integer are treated as the largest value (never as "absent"), so
/// a huge `max_tokens` cannot be used to dodge the budget.
library;

import 'dart:convert';
import 'dart:typed_data';

import 'meter.dart';

/// What the grant checks look at in a chat request body.
class ChatInfo {
  const ChatInfo({
    required this.model,
    required this.stream,
    required this.usesTools,
    required this.maxTokens,
    required this.choices,
  });

  final String model;
  final bool stream;
  final bool usesTools;

  /// `max_completion_tokens` or `max_tokens`, if given.
  final int? maxTokens;

  /// Number of choices asked for (`n`, default 1).
  final int choices;
}

/// Why a chat request body was refused; [code] is the protocol's error code.
enum ChatParseError {
  notJson('invalid_body'),
  notAnObject('invalid_body'),
  modelMissing('model_missing');

  const ChatParseError(this.code);
  final String code;
}

class ChatParseException implements Exception {
  const ChatParseException(this.error);

  final ChatParseError error;

  String get code => error.code;

  @override
  String toString() => 'ChatParseException(${error.code})';
}

/// The largest integer: 2^63 - 1 on the VM; on the web, where an integer is a double, the largest exact one.
final int _maxInt = const bool.fromEnvironment('dart.library.js_interop') ? 9007199254740991 : int.parse('9223372036854775807');

/// The value of a JSON number as an unsigned integer: integers as they are; an integer-valued number that
/// does not fit becomes the largest integer; anything else (negative, fractional, not a number) is null.
int? _asU64(Object? v) {
  if (v is int) return v >= 0 ? v : null;
  if (v is double && v.isFinite && v >= 0 && v == v.floorToDouble()) {
    return v >= 9.2e18 ? _maxInt : v.toInt();
  }
  return null;
}

/// Reads a chat request. Throws [ChatParseException].
ChatInfo parseChatRequest(List<int> body) {
  Object? decoded;
  try {
    decoded = jsonDecode(utf8.decode(body));
  } on FormatException {
    throw const ChatParseException(ChatParseError.notJson);
  }
  if (decoded is! Map) {
    throw const ChatParseException(ChatParseError.notAnObject);
  }
  final Map v = decoded;
  final model = v['model'];
  if (model is! String || model.isEmpty) {
    throw const ChatParseException(ChatParseError.modelMissing);
  }
  bool nonEmpty(String k) {
    final x = v[k];
    if (x == null) return false;
    if (x is List) return x.isNotEmpty;
    return true;
  }

  final maxTokens =
      _asU64(v['max_completion_tokens']) ?? _asU64(v['max_tokens']);
  final n = _asU64(v['n']) ?? 1;
  return ChatInfo(
    model: model,
    stream: v['stream'] == true,
    usesTools: nonEmpty('tools') || nonEmpty('functions'),
    maxTokens: maxTokens,
    choices: n < 1 ? 1 : n,
  );
}

/// Estimated cost reserved at admission: the prompt (estimated from the body size) plus the completion
/// (`max_tokens` times the number of choices, or [assumedMaxTokens] when the request names no limit).
/// Saturates instead of overflowing.
int estimatedCost(int bodyLen, ChatInfo info, int assumedMaxTokens) {
  final per = info.maxTokens ?? assumedMaxTokens;
  final completion = (info.choices != 0 && per > _maxInt ~/ info.choices)
      ? _maxInt
      : per * info.choices;
  final prompt = estimateTokens(bodyLen);
  return completion > _maxInt - prompt ? _maxInt : completion + prompt;
}

/// Token usage of one request.
class TokenUsage {
  const TokenUsage({this.promptTokens = 0, this.completionTokens = 0});

  final int promptTokens;
  final int completionTokens;

  int get total {
    final s = promptTokens + completionTokens;
    return s < 0 ? _maxInt : s;
  }

  factory TokenUsage.fromJson(Object? json) {
    if (json is! Map) throw const FormatException('usage must be an object');
    int n(String k) {
      final v = json[k];
      if (v is int && v >= 0) return v;
      throw FormatException('usage.$k must be a non-negative integer');
    }

    return TokenUsage(
      promptTokens: n('prompt_tokens'),
      completionTokens: n('completion_tokens'),
    );
  }

  Map<String, Object?> toJson() => {
    'prompt_tokens': promptTokens,
    'completion_tokens': completionTokens,
  };

  @override
  bool operator ==(Object other) =>
      other is TokenUsage &&
      other.promptTokens == promptTokens &&
      other.completionTokens == completionTokens;

  @override
  int get hashCode => Object.hash(promptTokens, completionTokens);

  @override
  String toString() => 'TokenUsage($promptTokens, $completionTokens)';
}

const int _maxLine = 1 << 20;
const int _maxBody = 8 << 20;

/// Collects the token usage of a response while its bytes stream by (without keeping the text).
class UsageTracker {
  UsageTracker({required this.stream});

  final bool stream;
  final BytesBuilder _line = BytesBuilder(copy: false);
  bool _skippingLongLine = false;
  final BytesBuilder _body = BytesBuilder(copy: false);
  bool _bodyOverflow = false;
  TokenUsage? _reported;
  int _contentBytes = 0;

  void feed(List<int> chunk) {
    if (!stream) {
      if (_body.length + chunk.length <= _maxBody) {
        _body.add(chunk);
      } else {
        _bodyOverflow = true;
        _contentBytes += chunk.length;
      }
      return;
    }
    for (final b in chunk) {
      if (b == 0x0a) {
        if (!_skippingLongLine) {
          final line = _line.takeBytes();
          _sseLine(line);
        }
        _line.clear();
        _skippingLongLine = false;
      } else if (!_skippingLongLine) {
        if (_line.length >= _maxLine) {
          _skippingLongLine = true;
          _contentBytes += _line.length;
          _line.clear();
        } else {
          _line.addByte(b);
        }
      }
    }
  }

  void _sseLine(Uint8List line) {
    final String text;
    try {
      text = utf8.decode(line);
    } on FormatException {
      return;
    }
    var t = text;
    while (t.endsWith('\r')) {
      t = t.substring(0, t.length - 1);
    }
    if (!t.startsWith('data:')) return;
    final data = t.substring(5).trim();
    if (data.isEmpty || data == '[DONE]') return;
    try {
      _observe(jsonDecode(data), delta: true);
    } on FormatException {
      // not JSON: ignored
    }
  }

  void _observe(Object? v, {required bool delta}) {
    if (v is! Map) return;
    final u = v['usage'];
    if (u is Map) {
      final p = _asU64(u['prompt_tokens']);
      final c = _asU64(u['completion_tokens']);
      if (p != null || c != null) {
        _reported = TokenUsage(promptTokens: p ?? 0, completionTokens: c ?? 0);
      }
    }
    final choices = v['choices'];
    if (choices is List) {
      final key = delta ? 'delta' : 'message';
      for (final c in choices) {
        if (c is! Map) continue;
        final d = c[key];
        if (d is! Map) continue;
        for (final f in const ['content', 'reasoning_content', 'reasoning']) {
          final s = d[f];
          if (s is String) _contentBytes += utf8.encode(s).length;
        }
        final calls = d['tool_calls'];
        if (calls is List) {
          for (final call in calls) {
            if (call is! Map) continue;
            final fn = call['function'];
            final s = fn is Map ? fn['arguments'] : null;
            if (s is String) _contentBytes += utf8.encode(s).length;
          }
        }
      }
    }
  }

  /// The usage reported by the upstream if there was one, else an estimate from [promptBytes] and the text
  /// that was received. Call once.
  TokenUsage finish(int promptBytes) {
    if (!stream && !_bodyOverflow) {
      final body = _body.takeBytes();
      try {
        _observe(jsonDecode(utf8.decode(body)), delta: false);
      } on FormatException {
        _contentBytes += body.length;
      }
    }
    if (stream && _line.length > 0 && !_skippingLongLine) {
      _sseLine(_line.takeBytes());
    }
    return _reported ??
        TokenUsage(
          promptTokens: estimateTokens(promptBytes),
          completionTokens: estimateTokens(_contentBytes),
        );
  }
}
