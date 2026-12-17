import 'dart:convert';
import 'dart:math';

import '../core/protocol.dart';
import '../core/stream_segmenter.dart';

/// A request to the device model's local API that cannot be answered as sent (HTTP 400).
class DeviceRequestError implements Exception {
  DeviceRequestError(this.message);
  final String message;

  @override
  String toString() => message;
}

/// One `POST /v1/chat/completions` body, read into what the device engine needs.
///
/// The prompt is ChatML in the form the app's own chats send the device model (see
/// `ChatMlPromptBuilder`), so a model behaves the same whether the app or the command line asks it:
///
/// - every `system` (and `developer`) message goes into the one system block at the top;
/// - with `tools`, their definitions are appended to that block in the Qwen form, an assistant's
///   `tool_calls` become `<tool_call>` blocks after its text, and `tool` results become one user
///   turn of `<tool_response>` blocks; the reply's `<tool_call>` blocks are answered as
///   `tool_calls` (and the device engine constrains them with a grammar built from the same tools);
/// - without `tools`, the text is passed through as it is: a client that describes its tools in
///   the system prompt reads the `<tool_call>` text back itself (no grammar applies then);
/// - thinking is off unless the request asks for it (`chat_template_kwargs.enable_thinking`,
///   `thinking: {type: enabled}`, `reasoning_effort` or `reasoning`); off, the reply is started
///   with an empty `<think>` block as the Qwen3 template does;
/// - a last message from the assistant is continued (a prefill), with thinking off;
/// - the model cannot see pictures, so an `image_url` part becomes a short note in the text.
class DeviceChatRequest {
  DeviceChatRequest._({
    required this.model,
    required this.prompt,
    required this.tools,
    required this.thinking,
    required this.stream,
    required this.includeUsage,
    required this.maxTokens,
    required this.temperature,
    required this.topP,
    required this.topK,
    required this.minP,
    required this.conversationKey,
    required this.continuation,
  });

  /// The model the client asked for (`model`); empty when it named none.
  final String model;

  /// The whole ChatML prompt, ending where the model writes.
  final String prompt;

  /// The tools the reply may call as `tool_calls`; empty in the text form.
  final List<ToolDefinition> tools;

  /// JSON Schema of one call to [tools] (null without tools), for the engine's grammar.
  String? get toolCallSchema => tools.isEmpty ? null : jsonEncode(Protocol.toolCallSchema(tools));

  final bool thinking;
  final bool stream;

  /// `stream_options.include_usage` (a non-streamed answer always carries its usage).
  final bool includeUsage;

  /// `max_tokens` or `max_completion_tokens`; null when the client set neither.
  final int? maxTokens;
  final double? temperature;
  final double? topP;
  final int? topK;
  final double? minP;

  /// Names the conversation, for keeping its KV cache: the `X-Session-Id` header, else
  /// `prompt_cache_key`, else `user`. Null when the client sent none of them.
  final String? conversationKey;

  /// The last message was the assistant's: the model goes on from its text.
  final bool continuation;

  /// The longest conversation key that is taken as it is; a longer one is a mistake, not a name.
  static const maxKeyLength = 256;

  /// Reads [body] (the request's JSON) and [sessionHeader] (`X-Session-Id`). Throws
  /// [DeviceRequestError] for what the device model cannot answer.
  static DeviceChatRequest parse(Object? body, {String? sessionHeader, bool vision = false}) {
    if (body is! Map) throw DeviceRequestError('the body must be a JSON object');
    final messages = body['messages'];
    if (messages is! List || messages.isEmpty) throw DeviceRequestError('messages must be a non-empty array');
    final n = body['n'];
    if (n != null && n != 1) throw DeviceRequestError('only n = 1 is supported');

    var tools = _tools(body['tools']);
    final choice = body['tool_choice'];
    if (choice == 'none') tools = const [];

    final continuation = messages.last is Map && (messages.last as Map)['role'] == 'assistant';
    final thinking = !continuation && _thinking(body);

    final streamOptions = body['stream_options'];
    final key = _key(sessionHeader) ?? _key(body['prompt_cache_key']) ?? _key(body['user']);

    return DeviceChatRequest._(
      model: body['model'] is String ? (body['model'] as String).trim() : '',
      prompt: DeviceChatMl.build(messages, tools: tools, thinking: thinking, vision: vision),
      tools: tools,
      thinking: thinking,
      stream: body['stream'] == true,
      includeUsage: streamOptions is Map && streamOptions['include_usage'] == true,
      maxTokens: _int(body['max_completion_tokens']) ?? _int(body['max_tokens']),
      temperature: _double(body['temperature']),
      topP: _double(body['top_p']),
      topK: _int(body['top_k']),
      minP: _double(body['min_p']),
      conversationKey: key,
      continuation: continuation,
    );
  }

  static String? _key(Object? value) {
    if (value is! String) return null;
    final key = value.trim();
    if (key.isEmpty || key.length > maxKeyLength) return null;
    return key;
  }

  static int? _int(Object? value) {
    if (value is int) return value > 0 ? value : null;
    if (value is double && value.isFinite && value > 0) return value.floor();
    return null;
  }

  static double? _double(Object? value) => value is num && value.isFinite ? value.toDouble() : null;

  /// Whether the request asks the model to think, in any of the ways providers are asked.
  static bool _thinking(Map body) {
    final kwargs = body['chat_template_kwargs'];
    if (kwargs is Map) {
      final on = kwargs['enable_thinking'] ?? kwargs['thinking'];
      if (on is bool) return on;
    }
    final thinking = body['thinking'];
    if (thinking is Map && thinking['type'] is String) return thinking['type'] == 'enabled';
    if (thinking is bool) return thinking;
    final reasoning = body['reasoning'];
    if (reasoning is Map) {
      if (reasoning['enabled'] is bool) return reasoning['enabled'] as bool;
      if (reasoning['effort'] is String) return reasoning['effort'] != 'none';
    }
    final effort = body['reasoning_effort'];
    if (effort is String) return effort != 'none' && effort.isNotEmpty;
    return false;
  }

  static List<ToolDefinition> _tools(Object? value) {
    if (value == null) return const [];
    if (value is! List) throw DeviceRequestError('tools must be an array');
    final out = <ToolDefinition>[];
    final seen = <String>{};
    for (final tool in value) {
      final function = tool is Map ? tool['function'] : null;
      if (tool is! Map || tool['type'] != 'function' || function is! Map) {
        throw DeviceRequestError('only tools of type "function" are supported');
      }
      final name = function['name'];
      if (name is! String || name.trim().isEmpty) throw DeviceRequestError('a tool has no name');
      if (!seen.add(name)) throw DeviceRequestError('the tool $name is listed twice');
      final parameters = function['parameters'];
      out.add(ToolDefinition(
        name: name,
        description: function['description'] is String ? function['description'] as String : '',
        parameters: parameters is Map
            ? Map<String, Object?>.from(parameters)
            : const {'type': 'object', 'properties': <String, Object?>{}},
      ));
    }
    return out;
  }
}

/// The ChatML text of an OpenAI conversation (see [DeviceChatRequest] for the rules).
abstract final class DeviceChatMl {
  static const _start = '<|im_start|>';
  static const _end = '<|im_end|>';
  static const _emptyThink = '<think>\n\n</think>\n\n';

  /// What an attached picture becomes: the device model reads text only.
  static const imageNote = '[image not shown: the on-device model cannot see images]';

  static String build(List<Object?> messages, {required List<ToolDefinition> tools, required bool thinking, bool vision = false}) {
    final system = <String>[];
    final turns = <(String, String)>[];
    final pendingResults = <String>[];
    String? prefill;

    void flushResults() {
      if (pendingResults.isEmpty) return;
      turns.add(('user', pendingResults.join('\n')));
      pendingResults.clear();
    }

    for (var i = 0; i < messages.length; i++) {
      final m = messages[i];
      if (m is! Map) throw DeviceRequestError('message $i is not an object');
      final role = m['role'];
      final text = _text(m['content'], i, vision: vision);
      switch (role) {
        case 'system' || 'developer':
          if (text.trim().isNotEmpty) system.add(text);
        case 'user':
          flushResults();
          turns.add(('user', text));
        case 'tool' || 'function':
          pendingResults.add('<tool_response>\n$text\n</tool_response>');
        case 'assistant':
          flushResults();
          final reply = _assistant(text, m['tool_calls'], i);
          if (i == messages.length - 1) {
            prefill = reply;
          } else {
            turns.add(('assistant', reply));
          }
        default:
          throw DeviceRequestError('message $i has an unknown role "$role"');
      }
    }
    flushResults();

    final b = StringBuffer();
    final systemText = system.join('\n\n');
    if (systemText.isNotEmpty || tools.isNotEmpty) {
      b
        ..write(_start)
        ..write('system\n')
        ..write(_clean(systemText));
      if (tools.isNotEmpty) _appendTools(b, tools, leadingBreak: systemText.isNotEmpty);
      b
        ..write(_end)
        ..write('\n');
    }
    for (final (role, text) in turns) {
      b
        ..write(_start)
        ..write(role)
        ..write('\n')
        ..write(_clean(text))
        ..write(_end)
        ..write('\n');
    }
    b
      ..write(_start)
      ..write('assistant\n');
    if (prefill != null) {
      // a reply that is continued has finished thinking: the answer goes on from its text
      b
        ..write(_emptyThink)
        ..write(_clean(prefill));
    } else if (!thinking) {
      b.write(_emptyThink);
    }
    return b.toString();
  }

  /// The ChatML control tokens. The engine reads them as tokens even inside a message, so a
  /// message (a web page a tool fetched, say) could otherwise close its turn and write another one.
  static final _controls = RegExp(r'<\|(im_start|im_end|endoftext)\|>');

  /// [text] with its control tokens broken up by a zero-width space, so they stay plain text.
  static String _clean(String text) => text.replaceAllMapped(_controls, (m) => '<\u200b|${m.group(1)}|>');

  static String _text(Object? content, int index, {required bool vision}) {
    if (content == null) return '';
    if (content is String) return content;
    if (content is! List) throw DeviceRequestError('message $index has content of an unknown kind');
    final parts = <String>[];
    for (final part in content) {
      if (part is String) {
        parts.add(part);
        continue;
      }
      if (part is! Map) continue;
      switch (part['type']) {
        case 'text' || 'input_text':
          if (part['text'] is String) parts.add(part['text'] as String);
        case 'image_url' || 'input_image':
          parts.add(imageNote);
      }
    }
    return parts.join('\n');
  }

  static String _assistant(String content, Object? toolCalls, int index) {
    // reasoning sent back inside the text is not part of what the model said (Qwen3 drops it)
    var text = content;
    final trimmed = text.trimLeft();
    if (trimmed.startsWith(StreamSegmenter.thinkOpen)) {
      final close = trimmed.indexOf(StreamSegmenter.thinkClose);
      if (close >= 0) text = trimmed.substring(close + StreamSegmenter.thinkClose.length).trimLeft();
    }
    if (toolCalls is! List || toolCalls.isEmpty) return text;
    final b = StringBuffer(text.trimRight());
    for (final call in toolCalls) {
      final function = call is Map ? call['function'] : null;
      if (function is! Map || function['name'] is! String) {
        throw DeviceRequestError('message $index has a tool call without a function name');
      }
      final raw = function['arguments'];
      Object? arguments = const <String, Object?>{};
      if (raw is String && raw.trim().isNotEmpty) {
        try {
          arguments = jsonDecode(raw);
        } on FormatException {
          arguments = raw;
        }
      } else if (raw is Map) {
        arguments = raw;
      }
      if (b.isNotEmpty) b.write('\n');
      b
        ..write('<tool_call>\n')
        ..write(jsonEncode({'name': function['name'], 'arguments': arguments}))
        ..write('\n</tool_call>');
    }
    return b.toString();
  }

  /// The Qwen tool section, worded as the app's own prompt words it.
  static void _appendTools(StringBuffer b, List<ToolDefinition> tools, {required bool leadingBreak}) {
    b
      ..write(leadingBreak ? '\n\n# Tools\n\n' : '# Tools\n\n')
      ..write('You may call one or more functions to assist with the user query.\n\n')
      ..write('You are provided with function signatures within <tools></tools> XML tags:\n<tools>');
    for (final tool in tools) {
      b
        ..write('\n')
        ..write(jsonEncode({
          'type': 'function',
          'function': {'name': tool.name, 'description': tool.description, 'parameters': tool.parameters},
        }));
    }
    b
      ..write('\n</tools>\n\n')
      ..write('For each function call, return a json object with function name and arguments '
          'within <tool_call></tool_call> XML tags:\n')
      ..write('<tool_call>\n{"name": <function-name>, "arguments": <args-json-object>}\n</tool_call>');
  }
}

/// A tool call of the reply, as the OpenAI wire carries it.
class DeviceToolCall {
  const DeviceToolCall({required this.id, required this.name, required this.arguments});
  final String id;
  final String name;

  /// JSON text of the arguments object.
  final String arguments;

  Map<String, Object?> toJson(int index) => {
        'index': index,
        'id': id,
        'type': 'function',
        'function': {'name': name, 'arguments': arguments},
      };
}

/// One step of the reply, ready to be written as an OpenAI delta.
sealed class DeviceDelta {
  const DeviceDelta();
}

class DeviceContent extends DeviceDelta {
  const DeviceContent(this.text);
  final String text;
}

class DeviceReasoning extends DeviceDelta {
  const DeviceReasoning(this.text);
  final String text;
}

class DeviceCall extends DeviceDelta {
  const DeviceCall(this.index, this.call);
  final int index;
  final DeviceToolCall call;
}

/// Splits the engine's text into the parts of an OpenAI reply: thinking goes to
/// `reasoning_content`, `<tool_call>` blocks (when the request had tools) become `tool_calls`, the
/// rest is `content`. A call that cannot be read stays in the text as the model wrote it, so the
/// client sees what went wrong.
class DeviceReplyDecoder {
  DeviceReplyDecoder({required bool nativeTools, Random? random})
      : _segmenter = StreamSegmenter(toolsAsText: nativeTools),
        _random = random ?? Random();

  final StreamSegmenter _segmenter;
  final Random _random;
  final _calls = <DeviceToolCall>[];

  /// Whether any text of the answer was given out yet.
  bool _answering = false;

  /// The calls read so far.
  List<DeviceToolCall> get calls => List.unmodifiable(_calls);

  List<DeviceDelta> feed(String piece) => _convert(_segmenter.feed(piece));

  /// What was held back at the end, and a call that was cut off (kept as text).
  List<DeviceDelta> finish() {
    final cut = _segmenter.isInsideToolCall ? _segmenter.currentToolCall : null;
    final out = _convert(_segmenter.finish());
    if (cut != null) {
      out.add(DeviceContent('${StreamSegmenter.toolOpen}\n$cut'));
    }
    return out;
  }

  List<DeviceDelta> _convert(List<StreamEvent> events) {
    final out = <DeviceDelta>[];
    for (final e in events) {
      switch (e) {
        case PlainText(:final text):
          // the blank lines after the thinking block (or the empty one the prompt starts with) are
          // not part of the answer
          final shown = _answering ? text : text.trimLeft();
          if (shown.isEmpty) continue;
          _answering = true;
          out.add(DeviceContent(shown));
        case ThinkingText(:final text):
          out.add(DeviceReasoning(text));
        case ToolCallStart() || ToolCallDelta():
          break;
        case ToolCallEnd(:final json):
          final call = _read(json);
          if (call == null) {
            out.add(DeviceContent('${StreamSegmenter.toolOpen}\n$json\n${StreamSegmenter.toolClose}'));
          } else {
            _calls.add(call);
            out.add(DeviceCall(_calls.length - 1, call));
          }
      }
    }
    return out;
  }

  DeviceToolCall? _read(String json) {
    Object? decoded;
    try {
      decoded = jsonDecode(json);
    } on FormatException {
      return null;
    }
    if (decoded is! Map) return null;
    final name = decoded['name'];
    if (name is! String || name.trim().isEmpty) return null;
    final args = decoded['arguments'] ?? decoded['parameters'] ?? const <String, Object?>{};
    final String arguments;
    if (args is String) {
      arguments = args;
    } else if (args is Map) {
      arguments = jsonEncode(args);
    } else {
      return null;
    }
    final id = 'call_${_random.nextInt(1 << 32).toRadixString(16).padLeft(8, '0')}';
    return DeviceToolCall(id: id, name: name.trim(), arguments: arguments);
  }
}
