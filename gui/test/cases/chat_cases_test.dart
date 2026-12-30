import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/engine.dart';
import 'package:arce_ai/core/generation.dart';
import 'package:arce_ai/core/markdown_lite.dart';
import 'package:arce_ai/core/prompt.dart';
import 'package:arce_ai/core/protocol.dart';
import 'package:arce_ai/core/tool_runtime.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/services/cli_permissions.dart' show CliPermissionMode;
import 'package:arce_ai/ui/chat_widgets.dart';
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/model_detail_page.dart' show ModelDetailPage;
import 'package:arce_ai/ui/widgets.dart' show ArceSwitch, PrimaryButton;
import 'package:file_picker/file_picker.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import '../ui/app_test.dart' show makeApp, setSize;

/// The cases of the chat (CHAT) and of the composer (COMP) in `test/CASES.md` that no other test covers.
///
/// The chat on the screen is a [ChatController] of the test's own, driven by [_Live]: the test says when each
/// piece of a reply arrives and how it ends, so every state of the screen (writing, stopped, failed, waiting for
/// an answer) can be looked at as long as needed.

/// An engine the test drives: each request opens a stream the test writes pieces into.
class _Live implements InferenceEngine {
  final requests = <GenerateRequest>[];
  StreamController<GenerationEvent>? _out;
  int cancels = 0;

  /// Replies written in full, one per request, before the test drives any by hand.
  final ready = <String>[];

  @override
  bool get isLoaded => true;
  @override
  Future<void> load(LoadParams params) async {}
  @override
  Future<void> unload() async {}

  @override
  void cancel() {
    cancels++;
    final out = _out;
    if (out != null && !out.isClosed) {
      out.add(const Finished(FinishReason.cancelled));
      out.close();
    }
  }

  @override
  Stream<GenerationEvent> generate(GenerateRequest request) {
    if (request.strictJsonSchema != null) {
      // the agent router: no model is asked to choose
      return Stream.fromIterable(const [Finished(FinishReason.eog)]);
    }
    requests.add(request);
    if (ready.isNotEmpty) {
      final text = ready.removeAt(0);
      return Stream.fromIterable([Piece(text), const Finished(FinishReason.eog)]);
    }
    final out = StreamController<GenerationEvent>();
    _out = out;
    return out.stream;
  }

  bool get open => _out != null && !_out!.isClosed;
  void piece(String text) => _out!.add(Piece(text));
  void finish([FinishReason reason = FinishReason.eog]) {
    _out!.add(Finished(reason));
    _out!.close();
  }

  void fail(String message) {
    _out!.addError(EngineException(message));
    _out!.close();
  }
}

class _Tools implements ToolRuntime {
  final runs = <ToolCall>[];
  @override
  Future<ToolOutcome> run(ToolCall call) async {
    runs.add(call);
    return const ToolOutcome('done', ToolActivity('Tool', '道具を使いました'));
  }
}

/// A picker that hands back the files the test puts in [files].
class _Picker extends FilePickerPlatform {
  List<PlatformFile> files = const [];
  @override
  Future<List<PlatformFile>> pickFiles({
    String? dialogTitle,
    String? initialDirectory,
    FileType type = FileType.any,
    List<String>? allowedExtensions,
    Function(FilePickerStatus)? onFileLoading,
    int compressionQuality = 0,
    AndroidOptions androidOptions = const AndroidOptions(),
    DarwinOptions darwinOptions = const DarwinOptions(),
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async =>
      files;
}

final class _File extends PlatformFile {
  _File(this.name, this.file);
  @override
  final String name;
  final File file;
  @override
  Uri get uri => file.uri;
  // xFile is never read by the app: the rest goes to noSuchMethod
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
  @override
  int? lengthSync() => null;
  @override
  Future<int?> length() async => file.lengthSync();
  @override
  Future<Uint8List> readAsBytes() async => file.readAsBytesSync();
  @override
  Stream<Uint8List> readAsByteStream() => Stream.value(file.readAsBytesSync());
}

const _vision = ProviderConfig(
  id: 'vis',
  label: 'Vis',
  baseUrl: 'https://vis.example/v1',
  models: [ModelConfig(id: 'see-1', name: 'see-1', vision: true)],
);

const _plain = ProviderConfig(
  id: 'gem',
  label: 'Gemini',
  baseUrl: 'https://gemini.example/v1beta/openai',
  models: [ModelConfig(id: 'gemini-2.5-flash', name: 'gemini-2.5-flash')],
);

Future<AppController> _app(WidgetTester tester, {Size size = const Size(1280, 800), bool dark = true}) async {
  setSize(tester, size);
  final app = await makeApp(tester);
  await app.settings.update((s) => s.copyWith(theme: dark ? ThemeMode.dark : ThemeMode.light));
  await tester.pumpWidget(ArceApp(app: app));
  await tester.pump();
  return app;
}

/// Shows a chat of the test's own, answered by [engine].
ChatController _show(AppController app, InferenceEngine engine, {ToolRuntime? tools}) {
  final chat = tools == null ? ChatController(engine) : ChatController(engine, toolRuntime: tools);
  app.chat.show(chat);
  return chat;
}

Future<void> _use(WidgetTester tester, AppController app, ProviderConfig provider) async {
  await app.providers.save(provider);
  await tester.runAsync(() => app.providers.setKey(provider.id, 'k'));
  await app.providers.setActiveModel(provider.id, app.providers.byId(provider.id)!.models.first.id);
  await tester.pump();
}

Finder get _input => find.byKey(const ValueKey('message-input'));
Finder get _sendButton => find.byKey(const ValueKey('send-button'));
Finder get _stopButton => find.byKey(const ValueKey('stop-button'));

Future<void> _type(WidgetTester tester, String text) async {
  await tester.enterText(_input, text);
  await tester.pump();
}

Future<void> _send(WidgetTester tester, String text) async {
  await _type(tester, text);
  await tester.tap(_sendButton);
  await tester.pump();
}

String _inputText(WidgetTester tester) => tester.widget<EditableText>(find.descendant(of: _input, matching: find.byType(EditableText))).controller.text;

double _opacity(WidgetTester tester, Finder button) => tester.widget<Opacity>(find.descendant(of: button, matching: find.byType(Opacity)).first).opacity;

/// Lets the toast's timer run out, so no timer is left when the test ends.
Future<void> _settle(WidgetTester tester) async {
  await tester.pump(const Duration(seconds: 3));
}

String? _clipboard;

void _watchClipboard() {
  _clipboard = null;
  TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
    if (call.method == 'Clipboard.setData') _clipboard = (call.arguments as Map)['text'] as String?;
    return null;
  });
  addTearDown(() => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, null));
}

ConversationSnapshot _conversation(int turns) => ConversationSnapshot(
      messages: [
        for (var i = 0; i < turns; i++) ...[
          UiMessage(id: 2 * i, role: Role.user, text: '質問 $i'),
          UiMessage(id: 2 * i + 1, role: Role.assistant, text: '答え $i\n\n${'長い行です。' * 30}', finish: FinishReason.eog),
        ],
      ],
      history: [
        for (var i = 0; i < turns; i++) ...[UserTurn('質問 $i'), AssistantTurn('答え $i')],
      ],
      nextId: 2 * turns,
    );

ScrollPosition _chatScroll(WidgetTester tester) {
  final list = find.descendant(of: find.byType(SelectionArea), matching: find.byType(Scrollable)).first;
  return tester.state<ScrollableState>(list).position;
}

/// A chat whose state the test can set directly (a notice is set by the app, not by a reply).
class _Exposed extends ChatController {
  _Exposed(super.engine);
  void notice(String text) => updateState((s) => s.copyWith(notice: text));
}

const _ask = QuestionTile(title: 'どの言語？', options: ['Kotlin', 'Java'], allowFreeInput: false, multiSelect: false);

ConversationSnapshot _waiting(QuestionTile tile, {McpCall? tool}) => ConversationSnapshot(
      messages: [
        const UiMessage(id: 0, role: Role.user, text: 'アプリを作って'),
        UiMessage(id: 1, role: Role.assistant, text: '確認します。', question: tile, tool: tool),
      ],
      history: const [UserTurn('アプリを作って')],
      nextId: 2,
    );

/// The reply text the chat shows last.
String _lastText(ChatController chat) => chat.state.messages.last.text;

Finder _bannerButton(String label) => find.descendant(of: find.byType(NoticeBanner), matching: find.text(label));

void main() {
  setUp(ArceDisclosure.memory.clear);

  group('CHAT', () {
    testWidgets('CHAT-002 CHAT-003 the greeting keeps its line while the empty chat is shown, and goes with the first message', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      _show(app, engine);
      await tester.pump();
      String greeting() => tester.widget<Text>(find.byKey(const ValueKey('welcome-greeting'))).data!;
      final first = greeting();
      for (var i = 0; i < 5; i++) {
        await _type(tester, 'あ' * (i + 1));
        expect(greeting(), first, reason: 'typing rebuilds the screen, not the line');
      }
      await tester.tap(_sendButton);
      await tester.pump();
      expect(find.byKey(const ValueKey('welcome')), findsNothing);
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-006 a message of the user shows the time it was sent above its pill', (tester) async {
      final app = await _app(tester);
      app.chat.restore(ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'こんにちは', time: DateTime(2026, 12, 30, 9, 5))],
        history: const [UserTurn('こんにちは')],
        nextId: 1,
      ));
      await tester.pump();
      expect(find.text('09:05'), findsOneWidget);
      expect(tester.getBottomLeft(find.text('09:05')).dy, lessThanOrEqualTo(tester.getTopLeft(find.text('こんにちは')).dy));
    });

    testWidgets('CHAT-007 a message sent with files shows a chip with each file name under its text', (tester) async {
      final app = await _app(tester);
      app.chat.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: '読んで', attachments: ['memo.txt', 'data.csv'])],
        history: [UserTurn('読んで')],
        nextId: 1,
      ));
      await tester.pump();
      expect(find.widgetWithText(FileChip, 'memo.txt'), findsOneWidget);
      expect(find.widgetWithText(FileChip, 'data.csv'), findsOneWidget);
      for (final chip in tester.widgetList<FileChip>(find.byType(FileChip))) {
        expect(chip.onRemove, isNull, reason: 'a sent file cannot be taken away');
      }
      expect(tester.getTopLeft(find.text('memo.txt')).dy, greaterThan(tester.getTopLeft(find.text('読んで')).dy), reason: 'under the text');
    });

    testWidgets('CHAT-017 a code block that is still being written is open and says 生成中…; the word goes when it is closed', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      _show(app, engine);
      await _send(tester, 'コードを書いて');
      engine.piece('```dart\nvoid main() {\n');
      await tester.pump();
      expect(find.text('生成中…'), findsOneWidget);
      expect(find.textContaining('void main()'), findsWidgets);
      engine.piece('}\n```\n');
      engine.finish();
      await tester.pump();
      expect(find.text('生成中…'), findsNothing);
    });

    testWidgets('CHAT-018 with 長いコードブロックを折りたたむ行数 set, a longer finished block starts folded with its line count', (tester) async {
      final app = await _app(tester);
      await app.settings.update((s) => s.copyWith(codeFoldLines: 10));
      final code = [for (var i = 0; i < 20; i++) 'line $i'].join('\n');
      app.chat.restore(ConversationSnapshot(
        messages: [const UiMessage(id: 0, role: Role.user, text: 'q'), UiMessage(id: 1, role: Role.assistant, text: '```python\n$code\n```', finish: FinishReason.eog)],
        history: const [],
        nextId: 2,
      ));
      await tester.pump();
      expect(find.text('python  ·  20行'), findsOneWidget);
      expect(find.textContaining('line 3'), findsNothing);

      app.chat.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'q'), UiMessage(id: 1, role: Role.assistant, text: '```python\na\nb\n```', finish: FinishReason.eog)],
        history: [],
        nextId: 2,
      ));
      await tester.pump();
      expect(find.text('python'), findsOneWidget, reason: 'a short block stays open');
    });

    testWidgets('CHAT-019 a code block of more than 14 lines has 折りたたむ and コピー at its end too; 折りたたむ folds it', (tester) async {
      final code = [for (var i = 0; i < 20; i++) 'line $i'].join('\n');
      await tester.pumpWidget(MaterialApp(
        theme: buildTheme(Brightness.light),
        home: Scaffold(body: SingleChildScrollView(child: CodeCard(block: CodeBlock('python', code, closed: true)))),
      ));
      expect(find.text('折りたたむ'), findsOneWidget);
      expect(find.text('コピー'), findsNWidgets(2), reason: 'one in the header, one at the end');
      expect(tester.getTopLeft(find.text('折りたたむ')).dy, greaterThan(tester.getTopLeft(find.textContaining('line 19')).dy));
      await tester.tap(find.text('折りたたむ'));
      await tester.pump();
      expect(find.text('python  ·  20行'), findsOneWidget);
      expect(find.text('折りたたむ'), findsNothing);

      await tester.pumpWidget(MaterialApp(
        theme: buildTheme(Brightness.light),
        home: const Scaffold(body: CodeCard(block: CodeBlock('python', 'a\nb', closed: true))),
      ));
      expect(find.text('折りたたむ'), findsNothing, reason: 'a short block has its buttons in the header only');
    });

    testWidgets('CHAT-020 コピー of a code block puts the code on the clipboard and says 「コピーしました」', (tester) async {
      _watchClipboard();
      final app = await _app(tester);
      app.chat.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'q'), UiMessage(id: 1, role: Role.assistant, text: '説明\n\n```dart\nprint(1);\n```', finish: FinishReason.eog)],
        history: [],
        nextId: 2,
      ));
      await tester.pump();
      await tester.tap(find.descendant(of: find.byType(CodeCard), matching: find.text('コピー')));
      await tester.pump();
      expect(_clipboard, 'print(1);');
      expect(find.text('コピーしました'), findsOneWidget);
      await _settle(tester);
    });

    testWidgets('CHAT-021 a finished HTML block offers 表示 (the page under the code) and ブラウザ; a block being written offers neither', (tester) async {
      final app = await _app(tester);
      await app.settings.update((s) => s.copyWith(inlinePreviewHeight: 300));
      final engine = _Live();
      _show(app, engine);
      await _send(tester, 'ページを作って');
      engine.piece('```html\n<p>hi</p>\n');
      await tester.pump();
      expect(find.text('ブラウザ'), findsNothing);
      expect(find.text('表示'), findsNothing);
      engine.piece('```\n');
      engine.finish();
      await tester.pump();
      expect(find.text('ブラウザ'), findsOneWidget);
      expect(find.text('表示'), findsOneWidget);
    });

    testWidgets('CHAT-022 コピー under a finished reply puts the reply on the clipboard and says 「コピーしました」', (tester) async {
      _watchClipboard();
      final app = await _app(tester);
      app.chat.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'q'), UiMessage(id: 1, role: Role.assistant, text: '**答え**です', finish: FinishReason.eog)],
        history: [],
        nextId: 2,
      ));
      await tester.pump();
      await tester.tap(find.text('コピー'));
      await tester.pump();
      expect(_clipboard, '**答え**です', reason: 'the reply as it was written');
      expect(find.text('コピーしました'), findsOneWidget);
      await _settle(tester);
    });

    testWidgets('CHAT-023 再試行 is under the last reply only, and not under a question of the model', (tester) async {
      final app = await _app(tester);
      app.chat.restore(_conversation(3));
      await tester.pump();
      expect(find.text('再試行'), findsOneWidget);
      expect(find.text('コピー'), findsNWidgets(3), reason: 'every reply can be copied');
      final last = find.textContaining('答え 2');
      await tester.ensureVisible(find.text('再試行'));
      expect(tester.getTopLeft(find.text('再試行')).dy, greaterThan(tester.getTopLeft(last).dy));

      app.chat.restore(_waiting(_ask));
      await tester.pump();
      expect(find.text('再試行'), findsNothing, reason: 'the model waits for an answer');
    });

    testWidgets('CHAT-084 a chat of the app\'s own loop offers no 「元に戻す」 (only the command line keeps the files a turn changed)', (tester) async {
      final app = await _app(tester);
      app.chat.restore(const ConversationSnapshot(
        messages: [
          UiMessage(id: 0, role: Role.user, text: '直して'),
          UiMessage(id: 1, role: Role.assistant, text: '直しました', finish: FinishReason.eog, activities: [ToolActivity('write_file', 'a.txt を書きました')]),
        ],
        history: [],
        nextId: 2,
      ));
      await tester.pump();
      expect(find.text('再試行'), findsOneWidget);
      expect(find.text('元に戻す'), findsNothing);
    });

    testWidgets('CHAT-024 再試行 sends the same request again and puts the new reply in the place of the old one', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      chat.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: '天気は？'), UiMessage(id: 1, role: Role.assistant, text: '古い答え', finish: FinishReason.eog)],
        history: [UserTurn('天気は？'), AssistantTurn('古い答え')],
        nextId: 2,
      ));
      await tester.pump();
      await tester.tap(find.text('再試行'));
      await tester.pump();
      expect(engine.requests, hasLength(1));
      expect(engine.requests.single.prompt, contains('天気は？'));
      expect(engine.requests.single.prompt, isNot(contains('古い答え')));
      engine.piece('新しい答え');
      engine.finish();
      await tester.pump();
      expect(chat.state.messages, hasLength(2));
      expect(find.text('古い答え'), findsNothing);
      expect(find.textContaining('新しい答え', findRichText: true), findsOneWidget);
    });

    testWidgets('CHAT-025 while the reply is written it has no コピー and no 再試行', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      _show(app, engine);
      await _send(tester, 'こんにちは');
      engine.piece('書いています');
      await tester.pump();
      expect(find.text('コピー'), findsNothing);
      expect(find.text('再試行'), findsNothing);
      engine.finish();
      await tester.pump();
      expect(find.text('コピー'), findsOneWidget);
      expect(find.text('再試行'), findsOneWidget);
    });

    testWidgets('CHAT-029 a thought with no time kept is titled 「思考プロセス」', (tester) async {
      final app = await _app(tester);
      app.chat.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'q'), UiMessage(id: 1, role: Role.assistant, thinking: '考えたこと', text: '答え', finish: FinishReason.eog)],
        history: [],
        nextId: 2,
      ));
      await tester.pump();
      expect(find.text('思考プロセス'), findsOneWidget);
      expect(find.text('考えたこと'), findsOneWidget);
    });

    testWidgets('CHAT-030 a long thought is shown in a box of limited height, so the answer stays near', (tester) async {
      final app = await _app(tester);
      final long = [for (var i = 0; i < 120; i++) '考えの行 $i'].join('\n');
      app.chat.restore(ConversationSnapshot(
        messages: [const UiMessage(id: 0, role: Role.user, text: 'q'), UiMessage(id: 1, role: Role.assistant, thinking: long, thinkingMs: 4000, text: '答え', finish: FinishReason.eog)],
        history: const [],
        nextId: 2,
      ));
      await tester.pump();
      final box = find.ancestor(of: find.text(long), matching: find.byType(SingleChildScrollView)).first;
      expect(tester.getSize(box).height, lessThanOrEqualTo(340));
      expect(tester.getTopLeft(find.textContaining('答え', findRichText: true).last).dy - tester.getTopLeft(find.text('思考（4.0秒）')).dy, lessThan(450));
    });

    testWidgets('CHAT-031 before anything arrives a card says what goes on (考えています… and three steps); it goes with the first words', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      _show(app, engine);
      await _send(tester, 'こんにちは');
      expect(find.byType(ThinkingCard), findsOneWidget);
      expect(find.textContaining('しています…').evaluate().isNotEmpty || find.text('考えています…').evaluate().isNotEmpty, isTrue);
      expect(find.text('入力を受け付けました'), findsOneWidget);
      expect(find.text('回答を書いています'), findsOneWidget);
      engine.piece('こんにちは！');
      await tester.pump();
      expect(find.byType(ThinkingCard), findsNothing);
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-032 the waiting card folds its steps with its arrow and opens them again', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      _show(app, engine);
      await _send(tester, 'こんにちは');
      await tester.tap(find.byTooltip('詳細を折りたたむ'));
      await tester.pump();
      expect(find.text('入力を受け付けました'), findsNothing);
      await tester.tap(find.byTooltip('詳細を開く'));
      await tester.pump();
      expect(find.text('入力を受け付けました'), findsOneWidget);
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-033 with 思考 off the waiting card is not shown', (tester) async {
      final app = await _app(tester);
      await app.settings.update((s) => s.copyWith(thinking: false));
      final engine = _Live();
      _show(app, engine);
      await _send(tester, 'こんにちは');
      expect(app.chat.state.isGenerating, isTrue);
      expect(find.byType(ThinkingCard), findsNothing);
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-035 failed tools are counted in the line and the line is amber', (tester) async {
      expect(ActivityGroup.title(const [ToolActivity('Search', 'a', failed: true), ToolActivity('Time', 'b')], live: false), 'ツールを 2 回使いました（失敗 1）');
      expect(ActivityGroup.title(const [ToolActivity('Search', 'a', failed: true), ToolActivity('Time', 'b')], live: true), 'ツールを使っています（2 回・失敗 1）');
      expect(ActivityGroup.title(const [ToolActivity('Time', 'b')], live: false), 'ツールを 1 回使いました');
      final app = await _app(tester);
      app.chat.restore(const ConversationSnapshot(
        messages: [
          UiMessage(id: 0, role: Role.user, text: 'q'),
          UiMessage(id: 1, role: Role.assistant, text: '答え', finish: FinishReason.eog, activities: [ToolActivity('Search', '検索に失敗', failed: true), ToolActivity('Time', '12:00')]),
        ],
        history: [],
        nextId: 2,
      ));
      await tester.pump();
      final title = tester.widget<Text>(find.text('ツールを 2 回使いました（失敗 1）'));
      expect(title.style?.color, ArceColors.dark.amber);
    });

    testWidgets('CHAT-037 a tool result with sources opens to list each source with its title and address', (tester) async {
      final app = await _app(tester);
      app.chat.restore(const ConversationSnapshot(
        messages: [
          UiMessage(id: 0, role: Role.user, text: 'q'),
          UiMessage(id: 1, role: Role.assistant, text: '答え', finish: FinishReason.eog, activities: [
            ToolActivity('Search', '3 件見つかりました', links: [Link('公式の説明', 'https://example.com/a')]),
          ]),
        ],
        history: [],
        nextId: 2,
      ));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('activity-group')));
      await tester.pump();
      expect(find.textContaining('公式の説明', findRichText: true), findsNothing, reason: 'the sources are folded at first');
      await tester.tap(find.textContaining('3 件見つかりました', findRichText: true));
      await tester.pump();
      expect(find.textContaining('公式の説明', findRichText: true), findsOneWidget);
      expect(find.textContaining('https://example.com/a', findRichText: true), findsWidgets);
    });

    testWidgets('CHAT-045 a tool that waits for approval is a card in the chat; 実行する runs it and the reply goes on', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final tools = _Tools();
      final chat = _show(app, engine, tools: tools);
      const call = McpCall('mcp_github__list_issues', {'owner': 'keusidan'});
      chat.restore(_waiting(ToolApproval.tile(call, rememberable: true), tool: call));
      await tester.pump();
      expect(find.byKey(const ValueKey('tool-approval')), findsOneWidget);
      await tester.tap(find.text(ToolApproval.approve));
      await tester.pump();
      await tester.pump();
      expect(tools.runs, hasLength(1));
      expect(engine.requests, hasLength(1), reason: 'the model is asked again with the result');
      engine.piece('一覧です');
      engine.finish();
      await tester.pump();
      expect(find.byKey(const ValueKey('tool-approval')), findsNothing);
      expect(find.textContaining('一覧です', findRichText: true), findsOneWidget);
    });

    testWidgets('CHAT-047 CHAT-048 a question opened again shows its card; one choice with no free text answers on the tap, and the reply goes on', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      chat.restore(_waiting(_ask));
      await tester.pump();
      expect(find.byType(QuestionCard), findsOneWidget);
      expect(find.text('どの言語？'), findsOneWidget);
      expect(find.text('決定'), findsNothing, reason: 'the tap is the answer');
      await tester.tap(find.text('Kotlin'));
      await tester.pump();
      expect(find.byType(QuestionCard), findsNothing);
      expect(chat.state.messages.where((m) => m.role == Role.user).last.text, 'Kotlin');
      expect(engine.requests, hasLength(1));
      engine.piece('Kotlin で作ります');
      engine.finish();
      await tester.pump();
      expect(find.textContaining('Kotlin で作ります', findRichText: true), findsOneWidget);
    });

    testWidgets('CHAT-049 several choices: each option is ticked and unticked, 決定 is dead until one is picked and sends all of them', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      chat.restore(_waiting(const QuestionTile(title: '使うもの', options: ['A', 'B', 'C'], allowFreeInput: false, multiSelect: true)));
      await tester.pump();
      PrimaryButton decide() => tester.widget<PrimaryButton>(find.widgetWithText(PrimaryButton, '決定'));
      expect(find.text('☐ A'), findsOneWidget);
      expect(decide().onTap, isNull);
      await tester.tap(find.text('☐ A'));
      await tester.pump();
      await tester.tap(find.text('☐ C'));
      await tester.pump();
      await tester.tap(find.text('☐ B'));
      await tester.pump();
      await tester.tap(find.text('☑ B'));
      await tester.pump();
      expect(find.text('☑ A'), findsOneWidget);
      expect(find.text('☐ B'), findsOneWidget);
      expect(decide().onTap, isNotNull);
      await tester.tap(find.text('決定'));
      await tester.pump();
      expect(chat.state.messages.where((m) => m.role == Role.user).last.text, 'A, C');
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-050 a question that takes free text: what is typed in 自由入力 is the answer, sent by 決定 or the keyboard', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      const tile = QuestionTile(title: 'どの言語？', options: ['Kotlin', 'Java'], allowFreeInput: true, multiSelect: false);
      chat.restore(_waiting(tile));
      await tester.pump();
      expect(find.text('自由入力'), findsOneWidget);
      await tester.tap(find.text('Java'));
      await tester.pump();
      expect(chat.state.messages.last.role, Role.assistant, reason: 'with free text a tap only picks');
      await tester.enterText(find.descendant(of: find.byType(QuestionCard), matching: find.byType(TextField)), 'Swift も');
      await tester.pump();
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      expect(chat.state.messages.where((m) => m.role == Role.user).last.text, 'Java, Swift も');
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-051 free text alone, with no option picked, is sent by 決定', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      chat.restore(_waiting(const QuestionTile(title: 'どの言語？', options: ['Kotlin', 'Java'], allowFreeInput: true, multiSelect: false)));
      await tester.pump();
      await tester.enterText(find.descendant(of: find.byType(QuestionCard), matching: find.byType(TextField)), 'Rust');
      await tester.pump();
      expect(tester.widget<PrimaryButton>(find.widgetWithText(PrimaryButton, '決定')).onTap, isNotNull, reason: 'something to send');
      await tester.tap(find.text('決定'));
      await tester.pump();
      expect(chat.state.messages.where((m) => m.role == Role.user).last.text, 'Rust');
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-052 while a reply is written the send button is 停止; it stops the reply and the send button comes back', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      _show(app, engine);
      await _send(tester, 'こんにちは');
      engine.piece('前半');
      await tester.pump();
      expect(_stopButton, findsOneWidget);
      expect(_sendButton, findsNothing);
      expect(find.byTooltip('停止'), findsOneWidget);
      await tester.tap(_stopButton);
      await tester.pump();
      await tester.pump();
      expect(engine.cancels, greaterThan(0));
      expect(_stopButton, findsNothing);
      expect(_sendButton, findsOneWidget);
      expect(find.text('返信を止めました'), findsOneWidget);
      expect(find.textContaining('前半', findRichText: true), findsOneWidget, reason: 'what was written stays');
    });

    testWidgets('CHAT-055 途中から続行 goes on with the same reply from where it stopped', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      await _send(tester, '説明して');
      engine.piece('前半。');
      await tester.pump();
      await tester.tap(_stopButton);
      await tester.pump();
      await tester.pump();
      await tester.tap(_bannerButton('途中から続行'));
      await tester.pump();
      expect(engine.requests, hasLength(2));
      expect(engine.requests.last.prompt, contains('前半。'), reason: 'the model goes on from its own words');
      engine.piece('後半。');
      engine.finish();
      await tester.pump();
      expect(chat.state.messages, hasLength(2), reason: 'still one reply');
      expect(_lastText(chat), allOf(contains('前半。'), contains('後半。')));
      expect(find.text('返信を止めました'), findsNothing);
    });

    testWidgets('CHAT-056 最初から throws away the stopped reply and writes it again', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      await _send(tester, '説明して');
      engine.piece('前半。');
      await tester.pump();
      await tester.tap(_stopButton);
      await tester.pump();
      await tester.pump();
      await tester.tap(_bannerButton('最初から'));
      await tester.pump();
      expect(engine.requests, hasLength(2));
      engine.piece('書き直しました');
      engine.finish();
      await tester.pump();
      expect(chat.state.messages, hasLength(2));
      expect(_lastText(chat), '書き直しました');
    });

    testWidgets('CHAT-059 CHAT-060 while a reply is written, typed text gives 割り込む; it queues the text as a chip and empties the input', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      await _send(tester, '調べて');
      expect(find.byKey(const ValueKey('interject')), findsNothing, reason: 'nothing typed');
      await _type(tester, '  価格も ');
      expect(find.byKey(const ValueKey('interject')), findsOneWidget);
      expect(_stopButton, findsOneWidget, reason: 'beside 停止');
      await tester.tap(find.byKey(const ValueKey('interject')));
      await tester.pump();
      expect(chat.state.queued, ['価格も']);
      expect(find.widgetWithText(FileChip, '次の区切りで伝える: 価格も'), findsOneWidget);
      expect(_inputText(tester), isEmpty);
      expect(find.byKey(const ValueKey('interject')), findsNothing);
      engine.piece('調べました');
      engine.finish();
      for (var i = 0; i < 5; i++) {
        await tester.pump();
      }
      expect(engine.requests, hasLength(2));
      expect(engine.requests.last.prompt, contains('価格も'), reason: 'the reply ended first: it is sent as the next message');
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-061 the ✕ of a queued chip takes the text back before the model reads it', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      await _send(tester, '調べて');
      await _type(tester, '一つ目');
      await tester.tap(find.byKey(const ValueKey('interject')));
      await tester.pump();
      await _type(tester, '二つ目');
      await tester.tap(find.byKey(const ValueKey('interject')));
      await tester.pump();
      final chip = find.widgetWithText(FileChip, '次の区切りで伝える: 一つ目');
      await tester.tap(find.descendant(of: chip, matching: find.byType(InkWell)));
      await tester.pump();
      expect(chat.state.queued, ['二つ目']);
      expect(chip, findsNothing);
      engine.piece('調べました');
      engine.finish();
      for (var i = 0; i < 5; i++) {
        await tester.pump();
      }
      expect(engine.requests, hasLength(2));
      expect(engine.requests.last.prompt, isNot(contains('一つ目')));
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-066 a reply that fails shows the reason in red with 再試行, which asks again', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      await _send(tester, 'こんにちは');
      engine.fail('接続できませんでした');
      await tester.pump();
      await tester.pump();
      expect(find.text('接続できませんでした'), findsOneWidget);
      expect(tester.widget<Text>(find.text('接続できませんでした')).style?.color, ArceColors.dark.red);
      expect(_bannerButton('再試行'), findsOneWidget);
      expect(_bannerButton('途中から続行'), findsNothing, reason: 'nothing was written to go on from');
      await tester.tap(_bannerButton('再試行'));
      await tester.pump();
      expect(engine.requests, hasLength(2));
      engine.piece('こんにちは！');
      engine.finish();
      await tester.pump();
      expect(find.text('接続できませんでした'), findsNothing);
      expect(chat.state.error, isNull);
    });

    testWidgets('CHAT-067 a reply that fails after writing part offers 途中から続行 and 最初から', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      _show(app, engine);
      await _send(tester, '説明して');
      engine.piece('前半。');
      await tester.pump();
      engine.fail('切れました');
      await tester.pump();
      await tester.pump();
      expect(find.text('切れました'), findsOneWidget);
      expect(_bannerButton('途中から続行'), findsOneWidget);
      expect(_bannerButton('最初から'), findsOneWidget);
      expect(_bannerButton('再試行'), findsNothing);
      expect(find.textContaining('前半。', findRichText: true), findsOneWidget);
    });

    testWidgets('CHAT-068 a notice from the app (a model too small for the agent) is an amber line in the chat', (tester) async {
      final app = await _app(tester);
      final chat = _Exposed(_Live());
      app.chat.show(chat);
      chat.restore(_conversation(1));
      chat.notice('このエージェントには小さいモデルです');
      await tester.pump();
      final text = find.text('このエージェントには小さいモデルです');
      expect(text, findsOneWidget);
      expect(tester.widget<Text>(text).style?.color, ArceColors.dark.amber);
    });

    testWidgets('CHAT-075 the token line is amber once the request takes 80 % of the context and red once it does not fit', (tester) async {
      final app = await _app(tester, size: const Size(411, 860));
      Future<void> context(int tokens) async {
        await app.providers.save(ProviderConfig(id: 'p', label: 'P', baseUrl: 'https://example.com/v1', models: [ModelConfig(id: 'm', name: 'm', contextTokens: tokens)]));
        await app.providers.setActiveModel('p', 'm');
        await tester.pump(const Duration(milliseconds: 500));
        await tester.pump();
      }

      Text line() => tester.widget<Text>(find.byKey(const ValueKey('prompt-tokens')));
      int total() => int.parse(RegExp(r'約 ([\d,]+)').firstMatch(line().data!)!.group(1)!.replaceAll(',', ''));
      await context(1000000);
      expect(line().style?.color, ArceColors.dark.faint);
      final base = total();
      await context((base / .9).round());
      // counted again when the model's context changes, with nothing typed
      expect(line().style?.color, ArceColors.dark.amber);
      expect(line().data, matches(RegExp(r'（文脈の (8|9)\d%）')));
      // a little more than the context: a third of what is sent already (one あ is about one token)
      await _type(tester, 'あ' * (base * .35).round());
      await tester.pump(const Duration(milliseconds: 500));
      await tester.pump();
      expect(line().style?.color, ArceColors.dark.red);
      expect(line().data, matches(RegExp(r'（文脈の 1\d\d%）')));
    });

    testWidgets('CHAT-076 会話を要約する is there only when there is an earlier part to summarize; it summarizes and says what it did', (tester) async {
      final app = await _app(tester, size: const Size(411, 860));
      final engine = _Live();
      final chat = _show(app, engine);
      await tester.pump(const Duration(milliseconds: 500));
      expect(find.byKey(const ValueKey('compact-now')), findsNothing, reason: 'an empty chat');
      chat.restore(_conversation(6));
      await tester.pump(const Duration(milliseconds: 500));
      await tester.pump();
      expect(find.byKey(const ValueKey('compact-now')), findsOneWidget);
      expect(find.text('会話を要約する'), findsOneWidget);
      engine.ready.add('ユーザーは質問を六つした。');
      await tester.tap(find.byKey(const ValueKey('compact-now')));
      await tester.pump();
      await tester.pump();
      expect(find.textContaining('を要約しました'), findsOneWidget);
      expect(engine.requests.where((r) => r.prompt.contains('質問 0')), isNotEmpty, reason: 'the earlier part went to the model');
      await _settle(tester);
    });

    testWidgets('CHAT-078 the chat shows the newest message: a conversation opens at its end, and a new message is scrolled to', (tester) async {
      final app = await _app(tester, size: const Size(411, 860));
      final engine = _Live();
      final chat = _show(app, engine);
      chat.restore(_conversation(20));
      await tester.pump();
      await tester.pump();
      expect(_chatScroll(tester).pixels, _chatScroll(tester).maxScrollExtent);
      await _send(tester, '次の質問');
      engine.piece('${'答えの行。\n\n' * 40}おわり');
      await tester.pump();
      await tester.pump();
      expect(_chatScroll(tester).pixels, _chatScroll(tester).maxScrollExtent);
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-079 scrolled up to read, the view stays while the reply comes in; back at the bottom it follows again', (tester) async {
      final app = await _app(tester, size: const Size(411, 860));
      final engine = _Live();
      final chat = _show(app, engine);
      chat.restore(_conversation(20));
      await tester.pump();
      await tester.pump();
      await _send(tester, '次の質問');
      engine.piece('書き始め');
      await tester.pump();
      await tester.pump();
      final list = find.descendant(of: find.byType(SelectionArea), matching: find.byType(Scrollable)).first;
      await tester.drag(list, const Offset(0, 600));
      await tester.pump(const Duration(seconds: 1));
      final kept = _chatScroll(tester).pixels;
      expect(kept, lessThan(_chatScroll(tester).maxScrollExtent - 200));
      engine.piece('\n\n${'続きの行。\n\n' * 20}');
      await tester.pump();
      await tester.pump();
      expect(_chatScroll(tester).pixels, kept, reason: 'the reader is not pulled down');
      await tester.drag(list, const Offset(0, -100000));
      await tester.pump(const Duration(seconds: 1));
      engine.piece('\n\n${'もっと続く。\n\n' * 20}');
      await tester.pump();
      await tester.pump();
      expect(_chatScroll(tester).pixels, _chatScroll(tester).maxScrollExtent);
      engine.finish();
      await tester.pump();
    });

    testWidgets('CHAT-080 coming back to the chat from another page shows the newest messages, not the top', (tester) async {
      final app = await _app(tester, size: const Size(411, 860));
      app.chat.restore(_conversation(20));
      await tester.pump();
      app.goTo(AppPage.settings);
      await tester.pumpAndSettle();
      app.goTo(AppPage.chat);
      await tester.pump();
      await tester.pump();
      expect(_chatScroll(tester).pixels, _chatScroll(tester).maxScrollExtent);
      expect(_chatScroll(tester).maxScrollExtent, greaterThan(0));
    });

    testWidgets('CHAT-081 the text of the messages can be selected, to copy a part of it', (tester) async {
      final app = await _app(tester);
      app.chat.restore(_conversation(1));
      await tester.pump();
      expect(find.ancestor(of: find.text('質問 0'), matching: find.byType(SelectionArea)), findsOneWidget);
      expect(find.ancestor(of: find.textContaining('答え 0', findRichText: true).first, matching: find.byType(SelectionArea)), findsOneWidget);
    });

    testWidgets('CHAT-082 on a phone 停止 is 48 × 48 and 割り込む is 48 tall; on a wide window 停止 is 40', (tester) async {
      for (final (size, stop) in [(const Size(390, 844), 48.0), (const Size(1280, 800), 40.0)]) {
        final app = await _app(tester, size: size);
        final engine = _Live();
        _show(app, engine);
        await _send(tester, 'こんにちは');
        await _type(tester, 'もう一つ');
        expect(tester.getSize(_stopButton), Size(stop, stop));
        if (stop == 48) expect(tester.getSize(find.byKey(const ValueKey('interject'))).height, greaterThanOrEqualTo(48));
        engine.finish();
        await tester.pump();
        await tester.pump();
        if (engine.open) engine.finish();
        await tester.pump();
      }
    });
  });

  group('COMP', () {
    late _Picker picker;
    late Directory files;
    setUp(() {
      final original = FilePickerPlatform.instance;
      picker = _Picker();
      FilePickerPlatform.instance = picker;
      files = Directory.systemTemp.createTempSync('arce_attach');
      addTearDown(() {
        FilePickerPlatform.instance = original;
        files.deleteSync(recursive: true);
      });
    });

    /// Presses + and picks [picked] (name and bytes; null bytes: a file that cannot be read).
    Future<void> attach(WidgetTester tester, List<(String, List<int>?)> picked) async {
      picker.files = [
        for (final (name, bytes) in picked)
          _File(name, bytes == null ? File('${files.path}/missing-$name') : (File('${files.path}/$name')..writeAsBytesSync(bytes))),
      ];
      await tester.tap(find.byKey(const ValueKey('tool-attach')));
      for (var i = 0; i < 4 + 3 * picked.length; i++) {
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();
      }
    }

    List<int> text(String s) => s.codeUnits.every((c) => c < 128) ? s.codeUnits : List<int>.from(const Utf8Codec().encode(s));
    final png = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 1, 2, 3, 4];
    Finder composerChip(String name) => find.descendant(of: find.byKey(const ValueKey('composer')), matching: find.widgetWithText(FileChip, name));

    testWidgets('COMP-003 text of spaces and line breaks only leaves the send button dim and dead; nothing is sent', (tester) async {
      final app = await _app(tester);
      await _type(tester, '   \n  ');
      expect(_opacity(tester, _sendButton), .45);
      await tester.tap(_sendButton);
      await tester.pump();
      expect(app.chat.state.messages, isEmpty);
    });

    testWidgets('COMP-004 送信 sends what is typed: it shows as the user\'s message, the input is emptied, and the reply comes', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      await _send(tester, '  こんにちは  ');
      expect(chat.state.messages.first.role, Role.user);
      expect(chat.state.messages.first.text, '  こんにちは  ', reason: 'the text as it was typed');
      expect(_inputText(tester), isEmpty);
      expect(_opacity(tester, find.byKey(const ValueKey('stop-button'))), 1);
      expect(engine.requests.single.prompt, contains('こんにちは'));
      engine.piece('どうも');
      engine.finish();
      await tester.pump();
      expect(find.textContaining('どうも', findRichText: true), findsOneWidget);
    });

    testWidgets('COMP-005 the input starts as one line and grows with the text up to five lines, then scrolls', (tester) async {
      await _app(tester);
      double height() => tester.getSize(_input).height;
      final one = height();
      await _type(tester, '1\n2\n3');
      final three = height();
      await _type(tester, '1\n2\n3\n4\n5');
      final five = height();
      await _type(tester, [for (var i = 0; i < 12; i++) '$i'].join('\n'));
      final twelve = height();
      expect(three, greaterThan(one));
      expect(five, greaterThan(three));
      expect(twelve, five, reason: 'five lines at the most');
    });

    testWidgets('COMP-006 COMP-007 on a computer Enter sends, and Shift+Enter does not', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      debugDefaultTargetPlatformOverride = TargetPlatform.linux;
      try {
        await _type(tester, '一行目');
        await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
        await tester.pump();
        expect(chat.state.messages, isEmpty, reason: 'Shift+Enter is a new line');
        expect(_inputText(tester), '一行目');
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        await tester.pump();
        expect(chat.state.messages.where((m) => m.role == Role.user).map((m) => m.text), ['一行目']);
        expect(_inputText(tester), isEmpty);
        engine.piece('はい');
        engine.finish();
        await tester.pump();
      } finally {
        debugDefaultTargetPlatformOverride = null;
      }
    });

    testWidgets('COMP-008 on a computer Enter that confirms a word of the input method (IME) does not send', (tester) async {
      final app = await _app(tester);
      final chat = _show(app, _Live());
      debugDefaultTargetPlatformOverride = TargetPlatform.windows;
      try {
        await tester.tap(_input);
        await tester.pump();
        tester.testTextInput.updateEditingValue(const TextEditingValue(text: 'にほん', composing: TextRange(start: 0, end: 3), selection: TextSelection.collapsed(offset: 3)));
        await tester.pump();
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        await tester.pump();
        expect(chat.state.messages, isEmpty);
        expect(_inputText(tester), 'にほん');
      } finally {
        debugDefaultTargetPlatformOverride = null;
      }
    });

    testWidgets('COMP-009 on a phone Enter is a new line: the text stays in the input and nothing is sent', (tester) async {
      final app = await _app(tester, size: const Size(390, 844));
      final chat = _show(app, _Live());
      await _type(tester, '一行目\n二行目');
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(chat.state.messages, isEmpty);
      expect(_inputText(tester), '一行目\n二行目');
    });

    testWidgets('COMP-010 the input takes at most 4000 characters, and shows no counter', (tester) async {
      await _app(tester);
      await _type(tester, 'あ' * 4100);
      expect(_inputText(tester).length, 4000);
      expect(find.textContaining('4000'), findsNothing);
    });

    testWidgets('COMP-013 what is typed and not sent is still there after another page was opened', (tester) async {
      final app = await _app(tester);
      await _type(tester, '書きかけの質問');
      app.goTo(AppPage.settings);
      await tester.pumpAndSettle();
      app.goTo(AppPage.chat);
      await tester.pumpAndSettle();
      expect(_inputText(tester), '書きかけの質問');
    });

    testWidgets('COMP-014 text typed while a reply is written stays in the input after the reply ends', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      await _send(tester, '一つ目');
      await _type(tester, '次に聞くこと');
      engine.piece('答え');
      engine.finish();
      await tester.pump();
      await tester.pump();
      expect(_inputText(tester), '次に聞くこと');
      expect(chat.state.messages, hasLength(2), reason: 'not sent by itself');
      expect(_opacity(tester, _sendButton), 1);
    });

    testWidgets('COMP-015 COMP-016 + picks a file: a chip with its name sits in the input; its ✕ takes it away', (tester) async {
      final app = await _app(tester);
      await attach(tester, [('memo.txt', text('hello'))]);
      expect(composerChip('memo.txt'), findsOneWidget);
      expect(tester.widget<FileChip>(composerChip('memo.txt')).onRemove, isNotNull);
      expect(_opacity(tester, _sendButton), 1, reason: 'a file alone can be sent');
      await tester.tap(find.descendant(of: composerChip('memo.txt'), matching: find.byType(InkWell)));
      await tester.pump();
      expect(composerChip('memo.txt'), findsNothing);
      expect(_opacity(tester, _sendButton), .45);
      expect(app.chat.state.messages, isEmpty);
    });

    testWidgets('COMP-017 COMP-018 files sent without text: the message says 「ファイルを添付しました。」 with the chips, and the file text goes to the model', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      await attach(tester, [('memo.txt', text('the secret word is plum'))]);
      await tester.tap(_sendButton);
      await tester.pump();
      expect(chat.state.messages.first.text, 'ファイルを添付しました。');
      expect(chat.state.messages.first.attachments, ['memo.txt']);
      expect(composerChip('memo.txt'), findsNothing, reason: 'the input is emptied');
      expect(find.widgetWithText(FileChip, 'memo.txt'), findsOneWidget, reason: 'on the message');
      expect(engine.requests.single.prompt, contains('<file name="memo.txt">'));
      expect(engine.requests.single.prompt, contains('the secret word is plum'));
      engine.piece('plum');
      engine.finish();
      await tester.pump();
    });

    testWidgets('COMP-019 a picture for a model that takes none is refused with the reason, and no chip is added', (tester) async {
      final app = await _app(tester);
      expect(app.acceptsImages, isFalse);
      await attach(tester, [('pic.png', png)]);
      expect(composerChip('pic.png'), findsNothing);
      expect(find.textContaining('pic.png は画像です。いまのモデルは画像に対応していません'), findsOneWidget);
      await _settle(tester);
    });

    testWidgets('COMP-020 a picture for a model that sees is added as a chip', (tester) async {
      final app = await _app(tester);
      await _use(tester, app, _vision);
      expect(app.acceptsImages, isTrue);
      await attach(tester, [('pic.png', png)]);
      expect(composerChip('pic.png'), findsOneWidget);
    });

    testWidgets('COMP-023 more files than the limit: the first ones are added and the rest refused with 「添付できるのは5ファイルまでです（設定で変えられます）」', (tester) async {
      await _app(tester);
      await attach(tester, [for (var i = 0; i < 6; i++) ('f$i.txt', text('file $i'))]);
      for (var i = 0; i < 5; i++) {
        expect(composerChip('f$i.txt'), findsOneWidget);
      }
      expect(composerChip('f5.txt'), findsNothing);
      expect(find.text('添付できるのは5ファイルまでです（設定で変えられます）'), findsOneWidget);
      await _settle(tester);
    });

    testWidgets('COMP-024 a file that cannot be read says 「… を読み込めませんでした」 and adds nothing', (tester) async {
      await _app(tester);
      await attach(tester, [('gone.txt', null)]);
      expect(composerChip('gone.txt'), findsNothing);
      expect(find.text('gone.txt を読み込めませんでした'), findsOneWidget);
      await _settle(tester);
    });

    testWidgets('COMP-025 files cannot go in while a reply is written: 割り込む says so and keeps them', (tester) async {
      final app = await _app(tester);
      final engine = _Live();
      final chat = _show(app, engine);
      await _send(tester, '調べて');
      await attach(tester, [('memo.txt', text('hello'))]);
      await tester.tap(find.byKey(const ValueKey('interject')));
      await tester.pump();
      expect(find.text('ファイルの添付は、返信が終わってから送れます'), findsOneWidget);
      expect(chat.state.queued, isEmpty);
      expect(composerChip('memo.txt'), findsOneWidget);
      engine.piece('はい');
      engine.finish();
      await _settle(tester);
    });

    testWidgets('COMP-026 the token line counts the attached files as part of what is typed', (tester) async {
      await _app(tester, size: const Size(411, 860));
      await tester.pump(const Duration(milliseconds: 500));
      await tester.tap(find.byKey(const ValueKey('prompt-tokens-tap')));
      await tester.pump();
      int typed() => int.parse(RegExp(r'入力 ([\d,]+)').firstMatch(tester.widget<Text>(find.byKey(const ValueKey('prompt-tokens'))).data!)!.group(1)!.replaceAll(',', ''));
      expect(typed(), 0);
      await attach(tester, [('long.txt', text('word ' * 600))]);
      await tester.pump(const Duration(milliseconds: 500));
      await tester.pump();
      expect(typed(), greaterThan(500));
    });

    testWidgets('COMP-028 on a phone モデル is lit green without the name, and its hint names the model', (tester) async {
      final app = await _app(tester, size: const Size(390, 844));
      await _use(tester, app, _plain);
      final tool = find.byKey(const ValueKey('tool-model'));
      expect(find.descendant(of: tool, matching: find.textContaining('gemini-2.5-flash', findRichText: true)), findsNothing);
      final rich = tester.widget<Text>(find.descendant(of: tool, matching: find.byType(Text)));
      expect(rich.style?.color, ArceColors.dark.toggleOn);
      expect(find.byTooltip('この会話のモデル: gemini-2.5-flash'), findsOneWidget);
    });

    testWidgets('COMP-030 思考 says the step in use and is lit while the model thinks', (tester) async {
      final app = await _app(tester);
      final tool = find.byKey(const ValueKey('tool-thinking'));
      Finder says(String text) => find.descendant(of: tool, matching: find.text(text, findRichText: true));
      await app.settings.update((s) => s.copyWith(thinking: true, speedAccuracy: .5));
      await tester.pump();
      expect(says('思考 50%'), findsOneWidget);
      await app.settings.update((s) => s.copyWith(speedAccuracy: .1));
      await tester.pump();
      expect(says('思考 オフ'), findsOneWidget, reason: 'the fast end does not think');
      await app.settings.update((s) => s.copyWith(thinking: false, speedAccuracy: .8));
      await tester.pump();
      expect(says('思考 オフ'), findsOneWidget);
      await _use(tester, app, _vision);
      expect(says('思考 未設定'), findsOneWidget, reason: 'an online model with no way chosen to send it');
    });

    testWidgets('COMP-040 the switch 思考の内容を開いたまま表示 in 詳細 is saved and decides how a finished thought is shown', (tester) async {
      final app = await _app(tester);
      await tester.tap(find.byKey(const ValueKey('tool-thinking')));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('tool-thinking-detail')));
      await tester.pumpAndSettle();
      expect(app.settings.value.thinkingExpanded, isTrue);
      await tester.tap(find.byWidgetPredicate((w) => w is ArceSwitch && w.label == '思考の内容を開いたまま表示'));
      await tester.pumpAndSettle();
      expect(app.settings.value.thinkingExpanded, isFalse);
      Navigator.of(tester.element(find.text('思考の内容を開いたまま表示'))).pop();
      await tester.pumpAndSettle();
      app.chat.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'q'), UiMessage(id: 1, role: Role.assistant, thinking: '内なる考え', thinkingMs: 2000, text: '答え', finish: FinishReason.eog)],
        history: [],
        nextId: 2,
      ));
      await tester.pump();
      expect(find.text('思考（2.0秒）'), findsOneWidget);
      expect(find.text('内なる考え'), findsNothing, reason: 'folded');
    });

    testWidgets('COMP-041 モデルの詳細設定 in 詳細 of an online model closes the menu and opens the model\'s settings', (tester) async {
      final app = await _app(tester);
      await _use(tester, app, _plain);
      await tester.tap(find.byKey(const ValueKey('tool-thinking')));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('tool-thinking-detail')));
      await tester.pumpAndSettle();
      await tester.ensureVisible(find.text('モデルの詳細設定'));
      await tester.tap(find.text('モデルの詳細設定'));
      await tester.pumpAndSettle();
      expect(find.byType(ModelDetailPage), findsOneWidget);
      expect(find.text('思考の内容を開いたまま表示'), findsNothing, reason: 'the menu is closed');
    });

    testWidgets('COMP-042 試して判定 says what it costs, says which way it tries, and says when no way brought thinking back', (tester) async {
      final app = await _app(tester);
      app.providers.clientFactory = () => MockClient((r) async {
            await Future<void>.delayed(const Duration(milliseconds: 50));
            return http.Response('{"error":{"message":"bad"}}', 400);
          });
      await _use(tester, app, _vision);
      await tester.tap(find.byKey(const ValueKey('tool-thinking')));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('tool-thinking-detail')));
      await tester.pumpAndSettle();
      final line = find.byKey(const ValueKey('thinking-probe-line'));
      expect(tester.widget<Text>(line).data, contains('APIの利用分になります'));
      await tester.ensureVisible(find.byKey(const ValueKey('thinking-probe')));
      await tester.tap(find.byKey(const ValueKey('thinking-probe')));
      await tester.pump();
      expect(find.text('試しています…'), findsOneWidget);
      expect(tester.widget<Text>(line).data, matches(RegExp(r'^「.+」で試しています…$')));
      for (var i = 0; i < 40 && find.text('試しています…').evaluate().isNotEmpty; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }
      expect(tester.widget<Text>(line).data, startsWith('どの送り方でも思考が返りませんでした。'));
      expect(tester.widget<Text>(line).style?.color, ArceColors.dark.amber);
    });

    testWidgets('COMP-043 検索 turns the search on and off, says so, and is lit while on', (tester) async {
      final app = await _app(tester);
      final tool = find.byKey(const ValueKey('tool-search'));
      Color? colour() => tester.widget<Text>(find.descendant(of: tool, matching: find.byType(Text))).style?.color;
      await app.settings.update((s) => s.copyWith(searchEnabled: false));
      await tester.pump();
      expect(colour(), ArceColors.dark.muted);
      await tester.tap(tool);
      await tester.pump();
      expect(app.settings.value.searchEnabled, isTrue);
      expect(find.text('検索をオン'), findsOneWidget);
      expect(colour(), ArceColors.dark.toggleOn);
      await tester.tap(tool);
      await tester.pump();
      expect(app.settings.value.searchEnabled, isFalse);
      expect(find.text('検索をオフ'), findsOneWidget);
      await _settle(tester);
    });

    testWidgets('COMP-045 分担 that is on turns off and says 「分担モードをオフ」', (tester) async {
      final app = await _app(tester);
      await app.settings.update((s) => s.copyWith(codingPlanEnabled: true));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('tool-split')));
      await tester.pump();
      expect(app.settings.value.codingPlanEnabled, isFalse);
      expect(find.text('分担モードをオフ'), findsOneWidget);
      expect(app.page, AppPage.chat);
      await _settle(tester);
    });

    testWidgets('COMP-051 the app\'s own loop has no 「権限」 (only the command line has these modes); the mode goes round in its order', (tester) async {
      final app = await _app(tester);
      expect(find.byKey(const ValueKey('tool-split')), findsOneWidget);
      expect(find.byKey(const ValueKey('tool-permission')), findsNothing, reason: 'no command line runs this chat');
      // what the chip does in a chat on the command line: the command line's own mode first, then round
      expect(app.permissionModeInUse, 'ask');
      final seen = <String>[];
      for (var i = 0; i < 4; i++) {
        app.cyclePermissionMode();
        seen.add(app.permissionModeInUse);
      }
      expect(seen, ['auto-edit', 'plan', 'yolo', 'ask']);
      expect(app.toast.value, '権限: 確認する（ファイルを書く・コマンドを実行する・送る前に確認します）');
      expect([for (final m in CliPermissionMode.values) CliPermissionMode.label(m)], ['確認する', '編集は自動', '計画だけ', 'すべて許可']);
      expect(CliPermissionMode.normal('Auto_Edit'), 'auto-edit');
      expect(CliPermissionMode.normal('default'), 'ask');
      await _settle(tester);
    });

    testWidgets('COMP-052 a / at the start lists the commands of this chat; a tap puts one in the input; an unknown one is a message', (tester) async {
      final app = await _app(tester, size: const Size(390, 844));
      final engine = _Live();
      final chat = _show(app, engine);
      await _type(tester, '/');
      await tester.pump();
      for (final name in ['new', 'compact', 'context', 'export']) {
        expect(find.byKey(ValueKey('slash-$name')), findsOneWidget, reason: '/$name');
      }
      // the app's own loop: nothing that only the command line runs
      for (final name in ['undo', 'mode', 'init', 'memory']) {
        expect(find.byKey(ValueKey('slash-$name')), findsNothing, reason: '/$name');
      }
      expect(tester.getSize(find.byKey(const ValueKey('slash-new'))).height, greaterThanOrEqualTo(48), reason: 'a finger hits it on a phone');
      await _type(tester, '/co');
      expect(find.byKey(const ValueKey('slash-compact')), findsOneWidget);
      expect(find.byKey(const ValueKey('slash-context')), findsOneWidget);
      expect(find.byKey(const ValueKey('slash-new')), findsNothing);
      await tester.tap(find.byKey(const ValueKey('slash-context')));
      await tester.pump();
      expect(_inputText(tester), '/context ');
      expect(find.byKey(const ValueKey('slash-list')), findsNothing, reason: 'the list goes once a space is typed');

      // /context says the parts of the next request, and sends nothing
      await tester.tap(_sendButton);
      await tester.pump();
      await tester.pump();
      expect(engine.requests, isEmpty);
      expect(app.toast.value, startsWith('約 '));
      expect(app.toast.value, contains('トークン（会話'));
      expect(_inputText(tester), isEmpty);

      // a path is no command: it goes to the model
      await _send(tester, '/etc/hosts を読んで');
      await tester.pump();
      expect(engine.requests, hasLength(1));
      expect(chat.state.messages.first.text, '/etc/hosts を読んで');
      engine.finish();
      await _settle(tester);
    });

    testWidgets('COMP-054 the app\'s own loop offers no files for @ (only the command line attaches @path)', (tester) async {
      final app = await _app(tester);
      await _type(tester, 'これを見て @src');
      await tester.pump(const Duration(milliseconds: 300));
      expect(find.byKey(const ValueKey('at-list')), findsNothing);
      expect(await app.workingFolderFiles('src'), isEmpty);
    });

    testWidgets('COMP-055 the app\'s own loop has no 「フォルダー」 (it works in the workspace only)', (tester) async {
      final app = await _app(tester);
      expect(find.byKey(const ValueKey('tool-folder')), findsNothing);
      expect(app.canChooseFolder, isFalse);
      expect(app.cliWorkingFolder, isNull);
    });

    testWidgets('COMP-052 /new starts a new conversation', (tester) async {
      final app = await _app(tester);
      app.chat.restore(_conversation(1));
      await tester.pump();
      await _send(tester, '/new');
      await tester.pump();
      expect(app.chat.state.messages, isEmpty);
      await _settle(tester);
    });

    testWidgets('COMP-047 with large text the send button goes on a line of its own at the right, under the input', (tester) async {
      final app = await _app(tester, size: const Size(390, 844));
      await app.settings.update((s) => s.copyWith(fontScale: 1.5));
      await tester.pump();
      await _type(tester, 'こんにちは');
      expect(tester.getTopLeft(_sendButton).dy, greaterThanOrEqualTo(tester.getBottomLeft(_input).dy));
      expect(tester.getTopRight(_sendButton).dx, greaterThan(tester.getTopRight(find.byKey(const ValueKey('composer'))).dx - 60));
      expect(tester.takeException(), isNull);
    });

    testWidgets('COMP-048 each tool says what it does when the pointer rests on it', (tester) async {
      final app = await _app(tester);
      await _use(tester, app, _plain);
      expect(find.byTooltip('ファイルを添付'), findsOneWidget);
      expect(find.byTooltip('この会話のモデル: gemini-2.5-flash'), findsOneWidget);
      expect(find.byTooltip('思考の量（押すと、量を動かすスライダーが開きます）'), findsOneWidget);
      expect(find.byTooltip('分担モード：plan が設計と分担数を決め、coding が調べてから実装します'), findsOneWidget);
      expect(find.byTooltip('送信'), findsOneWidget);
    });

    testWidgets('COMP-049 a screen reader reads 送信 as a button that is off until something is typed, and 停止 while a reply is written', (tester) async {
      final handle = tester.ensureSemantics();
      final app = await _app(tester);
      final engine = _Live();
      _show(app, engine);
      expect(tester.getSemantics(find.bySemanticsLabel('送信')), isSemantics(label: '送信', isButton: true, hasEnabledState: true, isEnabled: false));
      await _type(tester, 'こんにちは');
      expect(tester.getSemantics(find.bySemanticsLabel('送信')), isSemantics(label: '送信', isButton: true, isEnabled: true));
      await tester.tap(_sendButton);
      await tester.pump();
      expect(tester.getSemantics(find.bySemanticsLabel('停止')), isSemantics(label: '停止', isButton: true, isEnabled: true));
      engine.piece('はい');
      engine.finish();
      await tester.pump();
      handle.dispose();
    });
  });
}
