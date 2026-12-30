import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/releases.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai/services/update_service.dart';
import 'package:arce_ai/ui/artifacts_page.dart';
import 'package:arce_ai/ui/embedded_page.dart';
import 'package:arce_ai/ui/history_page.dart';
import 'package:arce_ai/ui/history_panel.dart';
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:arce_ai/ui/shell.dart' show EnginePill;
import 'package:arce_ai/ui/shell_parts.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/widgets.dart';
import 'package:crypto/crypto.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter/gestures.dart' show kSecondaryMouseButton;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../ui/app_test.dart' show makeApp, setSize;

/// The cases of the shell (NAV), the history (HIST), the updates (UPD) and the 生成物 page (ART) that no other
/// test checks. Each test starts with the IDs of the cases it checks (see test/CASES.md).

// ---------------------------------------------------------------------------------------------------------------
// helpers

Map<String, Object?> _saved(String text, {String? answer, int time = 1700000000000}) => {
      'messages': [
        {'id': 0, 'role': 'user', 'text': text, 'thinking': '', 'question': null, 'finish': null, 'activities': const [], 'agent': null, 'attachments': const [], 'time': time},
        {'id': 1, 'role': 'assistant', 'text': answer ?? '答え：$text', 'thinking': '', 'question': null, 'finish': 'eog', 'activities': const [], 'agent': null, 'attachments': const [], 'time': time + 5000},
      ],
      'history': [
        {'type': 'user', 'text': text, 'toolCallJson': null},
        {'type': 'assistant', 'text': answer ?? '答え：$text', 'toolCallJson': null},
      ],
      'nextId': 2,
    };

/// The app at [size], with [saved] conversations (the first is the oldest).
Future<AppController> _open(WidgetTester tester, Size size, {List<String> saved = const [], bool dark = true, double scale = 1.0}) async {
  setSize(tester, size);
  final app = await makeApp(tester);
  await app.settings.update((s) => s.copyWith(theme: dark ? ThemeMode.dark : ThemeMode.light, fontScale: scale));
  await _save(tester, app, saved);
  await tester.pumpWidget(ArceApp(app: app));
  await tester.pump(const Duration(milliseconds: 500));
  return app;
}

Future<void> _save(WidgetTester tester, AppController app, List<String> titles, {bool generating = false}) async {
  await tester.runAsync(() async {
    for (final (i, title) in titles.indexed) {
      // a later one is a newer conversation (a conversation is as new as its last message)
      final time = 1700000000000 + (app.conversations.length + i) * 3600000;
      await app.history.save(null, ConversationSnapshot.fromJson(_saved(title, time: time)), generating: generating);
    }
    await app.refreshConversations();
  });
}

/// Lets real work (the database, a file, the local server) finish, then draws.
Future<void> _settle(WidgetTester tester, [int ms = 100]) async {
  await tester.runAsync(() => Future<void>.delayed(Duration(milliseconds: ms)));
  await tester.pump(const Duration(milliseconds: 50));
}

/// Waits until the demo reply of the chat on the screen (or any running one) is over and saved.
Future<void> _finishReplies(WidgetTester tester, AppController app) async {
  for (var i = 0; i < 120 && app.conversations.any((c) => app.isRunning(c.id)); i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
  await tester.pumpAndSettle(const Duration(milliseconds: 100));
  await tester.runAsync(() async {
    for (var i = 0; i < 60 && app.conversations.any((c) => c.generating); i++) {
      await Future<void>.delayed(const Duration(milliseconds: 50));
      await app.refreshConversations();
    }
    await Future<void>.delayed(const Duration(milliseconds: 100));
  });
  await tester.pump(const Duration(milliseconds: 100));
  await tester.pump(const Duration(milliseconds: 100));
}

/// Starts a demo reply in the chat on the screen by typing [text] and pressing 送信.
Future<void> _send(WidgetTester tester, String text) async {
  await tester.enterText(find.byKey(const ValueKey('message-input')), text);
  await tester.pump();
  await tester.tap(find.byTooltip('送信'));
  await tester.pump(const Duration(milliseconds: 60));
}

/// What is put on the clipboard.
List<String> _clipboard(WidgetTester tester) {
  final copied = <String>[];
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
    if (call.method == 'Clipboard.setData') copied.add((call.arguments as Map)['text'] as String);
    return null;
  });
  addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, null));
  return copied;
}

/// The addresses handed to the system browser.
List<String> _launched(WidgetTester tester) {
  final urls = <String>[];
  const channel = MethodChannel('plugins.flutter.io/url_launcher');
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, (call) async {
    if (call.method == 'launch') urls.add((call.arguments as Map)['url'] as String);
    return true;
  });
  addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, null));
  return urls;
}

const _gem = ProviderConfig(
  id: 'gem',
  label: 'Gemini',
  baseUrl: 'https://gemini.example/v1beta/openai',
  models: [ModelConfig(id: 'gemini-2.5-flash', name: 'gemini-2.5-flash')],
);

Future<void> _useGemini(WidgetTester tester, AppController app, {ProviderConfig config = _gem}) async {
  app.providers.clientFactory = () => MockClient((r) async => http.Response('{"data": []}', 200));
  await app.providers.save(config);
  await tester.runAsync(() => app.providers.setKey(config.id, 'k'));
  await app.providers.setActiveModel(config.id, app.providers.byId(config.id)!.models.first.id);
  await tester.pump();
}

Finder _inSidebar(Finder f) => find.descendant(of: find.byKey(const ValueKey('history-sidebar')), matching: f);

// ---- updates: a GitHub that answers the way a release would

final _target = UpdateService.target;
final _tag = '${_target?.tagPrefix ?? ''}v0.5.0';

class _GitHub {
  _GitHub({this.notes = '新しい機能\n直したこと', this.status = 200});

  final String notes;
  final int status;
  final payload = utf8.encode('pretend this is an archive');

  /// Holds the download until it is completed (null: answers at once).
  Completer<void>? hold;

  /// Holds the list of releases (the check) until it is completed.
  Completer<void>? holdCheck;

  String get assetName => 'AInum-v0.5.0-${_target?.suffix.substring(1) ?? 'linux-x64.tar.gz'}';

  http.Client client() => MockClient.streaming((request, body) async {
        final url = request.url.toString();
        http.StreamedResponse reply(int code, List<int> bytes, [Map<String, String> headers = const {}]) =>
            http.StreamedResponse(Stream.value(bytes), code, headers: headers, request: request);
        if (url.contains('/releases?')) {
          await holdCheck?.future;
          return reply(status, utf8.encode(jsonEncode([
            {
              'tag_name': _tag,
              'body': notes,
              'assets': [
                {'id': 11, 'name': assetName, 'size': payload.length},
                {'id': 12, 'name': '$assetName.sha256', 'size': 90},
              ],
            },
          ])), const {'content-type': 'application/json; charset=utf-8'});
        }
        if (url.contains('/releases/assets/')) {
          return reply(302, const [], {'location': 'https://storage.example/${url.split('/').last}'});
        }
        if (url.startsWith('https://storage.example/')) {
          await hold?.future;
          return url.endsWith('/12') ? reply(200, utf8.encode('${sha256.convert(payload)}  $assetName\n')) : reply(200, payload);
        }
        return reply(404, const []);
      });
}

/// The app with an update service that asks [github] (the version that runs is 0.4.0).
Future<AppController> _appWithUpdates(WidgetTester tester, _GitHub github, Size size) async {
  setSize(tester, size);
  SharedPreferences.setMockInitialValues({
    'settings.v1': '{"autoUpdateCheck":false,"autoCheckSelectedModel":false,"thinkingCatalogOnline":false,"hubRankingOnline":false}',
  });
  late AppController app;
  late Directory dir;
  await tester.runAsync(() async {
    dir = await Directory.systemTemp.createTemp('arce_cases_update');
    final settings = await SettingsStore.load();
    app = await AppController.create(
      supportDirectory: dir,
      updateService: UpdateService(settings, client: github.client(), cacheDirectory: () async => dir, currentVersion: const Version(0, 4, 0)),
    );
  });
  addTearDown(() async {
    app.history.close();
    try {
      await dir.delete(recursive: true);
    } on FileSystemException {
      // the system cleans the temp folder
    }
  });
  await app.settings.update((s) => s.copyWith(theme: ThemeMode.dark));
  await tester.pumpWidget(ArceApp(app: app));
  await tester.pump(const Duration(milliseconds: 300));
  return app;
}

/// A save dialog that answers with [answer] and remembers what it was asked to save.
class _SaveDialog extends MethodChannelFilePicker {
  _SaveDialog(this.answer);
  final Uri? answer;
  final asked = <(String, String)>[];

  @override
  Future<Uri?> saveFile({
    required String fileName,
    required Uint8List bytes,
    required String mimeType,
    String? dialogTitle,
    String? initialDirectory,
    Function(FilePickerStatus)? onFileSaving,
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async {
    asked.add((fileName, utf8.decode(bytes)));
    return answer;
  }
}

void main() {
  setUp(ArceDisclosure.memory.clear);

  // =============================================================================================================
  group('HIST', () {
    testWidgets('HIST-004 the system back closes the open drawer and stays on the page', (tester) async {
      final app = await _open(tester, const Size(411, 860), saved: ['りんごの話']);
      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      expect(find.byType(Drawer), findsOneWidget);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(find.byType(Drawer), findsNothing);
      expect(app.page, AppPage.chat);
      expect(find.byKey(const ValueKey('header-menu')), findsOneWidget, reason: 'the app is still there');
    });

    testWidgets('HIST-005 on a screen narrower than the drawer, the drawer takes 92 % of the width', (tester) async {
      await _open(tester, const Size(320, 640));
      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byKey(const ValueKey('history-drawer'))).width, closeTo(320 * .92, .01));
      expect(tester.takeException(), isNull);
    });

    testWidgets('HIST-008 HIST-038 the wide sidebar has 履歴, 新しい会話, the search, the rows, すべて表示, the dark-mode switch and the version', (tester) async {
      await _open(tester, const Size(1280, 800), saved: ['りんごの話']);
      expect(_inSidebar(find.text('履歴')), findsOneWidget);
      expect(_inSidebar(find.text('新しい会話')), findsOneWidget);
      expect(_inSidebar(find.byKey(const ValueKey('history-search'))), findsOneWidget);
      expect(_inSidebar(find.text('履歴を検索')), findsOneWidget, reason: 'the hint of the empty box');
      expect(_inSidebar(find.text('りんごの話')), findsOneWidget);
      expect(_inSidebar(find.byKey(const ValueKey('drawer-all'))), findsOneWidget);
      expect(_inSidebar(find.text('すべて表示')), findsOneWidget);
      expect(_inSidebar(find.byKey(const ValueKey('dark-mode-switch'))), findsOneWidget);
      expect(_inSidebar(find.text('AInum v0.4.0')), findsOneWidget);
    });

    testWidgets('HIST-038 a phone has no dark-mode switch in the drawer (it is in the settings sheet)', (tester) async {
      await _open(tester, const Size(390, 844));
      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      expect(find.descendant(of: find.byType(Drawer), matching: find.byKey(const ValueKey('dark-mode-switch'))), findsNothing);
      expect(find.descendant(of: find.byType(Drawer), matching: find.text('AInum v0.4.0')), findsOneWidget);
    });

    testWidgets('HIST-009 with nothing saved the list says 「履歴はまだありません」', (tester) async {
      await _open(tester, const Size(1280, 800));
      expect(_inSidebar(find.text('履歴はまだありません')), findsOneWidget);
      expect(find.byType(HistoryTile), findsNothing);
    });

    testWidgets('HIST-010 the rows are newest first, each with its title and its time (MM/DD HH:MM); a long title stays on one line', (tester) async {
      final long = 'とても長いタイトル' * 8;
      final app = await _open(tester, const Size(1280, 800), saved: ['いちばん古い', 'まんなか', 'いちばん新しい']);
      final rows = [for (final t in ['いちばん新しい', 'まんなか', 'いちばん古い']) tester.getTopLeft(_inSidebar(find.text(t))).dy];
      expect(rows[0], lessThan(rows[1]));
      expect(rows[1], lessThan(rows[2]));
      for (final meta in app.conversations) {
        expect(_inSidebar(find.text(formatDate(meta.updatedAt))), findsWidgets, reason: 'the time of ${meta.title}');
      }
      expect(formatDate(DateTime(2026, 3, 4, 5, 6)), '03/04 05:06');

      await tester.runAsync(() async {
        await app.history.rename(app.conversations.first.id, long);
        await app.refreshConversations();
      });
      await tester.pump();
      final title = tester.widget<Text>(_inSidebar(find.text(long)));
      expect(title.maxLines, 1);
      expect(title.overflow, TextOverflow.ellipsis);
      expect(tester.takeException(), isNull, reason: 'nothing overflows');
    });

    testWidgets('HIST-012 the open conversation is lit only while the chat is on the screen', (tester) async {
      final app = await _open(tester, const Size(1280, 800), saved: ['りんごの話', '明日の天気']);
      final id = app.conversations.firstWhere((c) => c.title == 'りんごの話').id;
      bool lit(String title) => tester.widget<HistoryTile>(find.ancestor(of: _inSidebar(find.text(title)), matching: find.byType(HistoryTile))).active;
      expect(lit('りんごの話'), isFalse, reason: 'nothing is open yet');
      await tester.tap(_inSidebar(find.text('りんごの話')));
      await tester.pumpAndSettle();
      expect(app.conversationId, id);
      expect(lit('りんごの話'), isTrue);
      expect(lit('明日の天気'), isFalse);
      final title = tester.widget<Text>(_inSidebar(find.text('りんごの話')));
      expect(title.style?.fontWeight, FontWeight.w600, reason: 'the lit title is bolder');
      await tester.tap(find.byKey(const ValueKey('nav-models')));
      await tester.pumpAndSettle();
      expect(lit('りんごの話'), isFalse, reason: 'another page is on the screen');
    });

    testWidgets('HIST-014 a match in a message is shown under the title with the matched part lit; the brackets are not shown', (tester) async {
      expect(HighlightedSnippet.parts('前の[りんご]の後'), [('前の', false), ('りんご', true), ('の後', false)]);
      await tester.pumpWidget(MaterialApp(
        theme: ArceTheme.dark,
        home: const Scaffold(body: HighlightedSnippet('前の[りんご]の後\n次の行', color: Colors.grey, highlight: Colors.blue)),
      ));
      final rich = tester.widget<RichText>(find.byType(RichText));
      final text = rich.text.toPlainText();
      expect(text, '前のりんごの後 次の行', reason: 'no brackets, one line');
      final spans = <TextSpan>[];
      rich.text.visitChildren((span) {
        if (span is TextSpan) spans.add(span);
        return true;
      });
      final lit = spans.firstWhere((s) => s.text == 'りんご');
      expect(lit.style?.color, Colors.blue);
      expect(lit.style?.fontWeight, FontWeight.w700);
      expect(spans.firstWhere((s) => s.text == '前の').style?.color, Colors.grey);
      expect(rich.maxLines, 2);
    });

    testWidgets('HIST-016 HIST-017 「検索をクリア」 shows only while something is typed and brings the whole list back; spaces alone search nothing', (tester) async {
      await _open(tester, const Size(1280, 800), saved: ['りんごの話', '明日の天気']);
      final search = _inSidebar(find.byType(TextField));
      expect(find.byTooltip('検索をクリア'), findsNothing);
      await tester.enterText(search, '   ');
      await tester.pump();
      expect(find.byTooltip('検索をクリア'), findsNothing, reason: 'spaces are not a search');
      expect(_inSidebar(find.text('りんごの話')), findsOneWidget);
      expect(_inSidebar(find.text('明日の天気')), findsOneWidget);

      await tester.enterText(search, '天気');
      await tester.pump();
      expect(_inSidebar(find.text('りんごの話')), findsNothing);
      expect(find.byTooltip('検索をクリア'), findsOneWidget);
      await tester.tap(find.byTooltip('検索をクリア'));
      await tester.pump();
      expect(tester.widget<TextField>(search).controller!.text, isEmpty);
      expect(_inSidebar(find.text('りんごの話')), findsOneWidget);
      expect(_inSidebar(find.text('明日の天気')), findsOneWidget);
      expect(find.byTooltip('検索をクリア'), findsNothing);
    });

    testWidgets('HIST-019 新しい会話 from another page empties the chat and goes back to it', (tester) async {
      final app = await _open(tester, const Size(1280, 800), saved: ['りんごの話']);
      await app.openConversation(app.conversations.first.id);
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('nav-artifacts')));
      await tester.pumpAndSettle();
      expect(app.page, AppPage.artifacts);
      await tester.tap(_inSidebar(find.text('新しい会話')));
      await tester.pumpAndSettle();
      expect(app.page, AppPage.chat);
      expect(app.chat.state.messages, isEmpty);
      expect(app.conversationId, isNull);
    });

    testWidgets('HIST-022 the question before 消去 names the conversation, cut at 40 characters, and says it cannot be undone', (tester) async {
      final long = 'あ' * 50;
      final app = await _open(tester, const Size(1280, 800), saved: ['りんごの話']);
      await tester.runAsync(() async {
        await app.history.rename(app.conversations.first.id, long);
        await app.refreshConversations();
      });
      await tester.pump();
      final id = app.conversations.first.id;
      await tester.tap(_inSidebar(find.byKey(ValueKey('history-row-$id'))), buttons: kSecondaryMouseButton);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(ValueKey('history-clear-$id')));
      await tester.pumpAndSettle();
      expect(find.text('この会話を消去しますか？'), findsOneWidget);
      expect(find.text('「${'あ' * 40}…」を、保存した内容ごと消去します。元に戻せません。'), findsOneWidget);
      await tester.tap(find.text('やめる'));
      await tester.pumpAndSettle();
      expect(app.conversations, hasLength(1));
    });

    testWidgets('HIST-026 a screen reader is offered 「消去」 as an action of the row', (tester) async {
      final app = await _open(tester, const Size(1280, 800), saved: ['りんごの話']);
      final id = app.conversations.first.id;
      final row = find.ancestor(of: _inSidebar(find.byKey(ValueKey('history-row-$id'))), matching: find.byType(Semantics)).first;
      final actions = tester.widget<Semantics>(row).properties.customSemanticsActions;
      expect(actions, isNotNull);
      expect(actions!.keys.map((a) => a.label), ['消去']);
    });

    testWidgets('HIST-027 HIST-029 a conversation being answered says 「生成中」 on its row, also in the background, and opens as it is', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      await _send(tester, 'こんにちは');
      for (var i = 0; i < 20 && app.conversationId == null; i++) {
        await _settle(tester, 30);
      }
      final id = app.conversationId;
      expect(id, isNotNull, reason: 'the conversation is saved while it is answered');
      await _settle(tester);
      expect(app.isRunning(id!), isTrue);
      expect(_inSidebar(find.text('生成中')), findsOneWidget);

      app.newConversation();
      await tester.pump();
      expect(app.isRunning(id), isTrue, reason: 'it goes on in the background');
      expect(_inSidebar(find.text('生成中')), findsOneWidget);

      await tester.tap(_inSidebar(find.byKey(ValueKey('history-row-$id'))));
      await tester.pump();
      expect(app.conversationId, id);
      expect(app.chat.state.isGenerating, isTrue, reason: 'the reply that is going on is shown, not a saved copy');
      expect(app.chat.state.messages, hasLength(2));

      await _finishReplies(tester, app);
      expect(_inSidebar(find.text('生成中')), findsNothing, reason: 'over');
    });

    testWidgets('HIST-025 deleting a conversation that is being answered stops the reply and removes it', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      await _send(tester, 'こんにちは');
      for (var i = 0; i < 20 && app.conversationId == null; i++) {
        await _settle(tester, 30);
      }
      final id = app.conversationId!;
      await _settle(tester);
      expect(app.isRunning(id), isTrue);
      await tester.tap(_inSidebar(find.byKey(ValueKey('history-row-$id'))), buttons: kSecondaryMouseButton);
      await tester.pumpAndSettle(const Duration(milliseconds: 50));
      await tester.tap(find.byKey(ValueKey('history-clear-$id')));
      await tester.pumpAndSettle(const Duration(milliseconds: 50));
      await tester.tap(find.byKey(const ValueKey('confirm-clear')));
      await tester.pump();
      await _settle(tester);
      await _settle(tester);
      expect(app.isRunning(id), isFalse);
      expect(app.conversations.where((c) => c.id == id), isEmpty);
      expect(app.chat.state.messages, isEmpty, reason: 'the chat on the screen was the deleted one');
      await tester.pump(const Duration(seconds: 4));
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 100)));
      await tester.runAsync(app.refreshConversations);
      expect(app.conversations.where((c) => c.id == id), isEmpty, reason: 'the stopped reply does not save it again');
    });

    testWidgets('HIST-041 a new conversation is at the top of the list once it is saved, titled with its first question', (tester) async {
      final app = await _open(tester, const Size(1280, 800), saved: ['前の会話']);
      await _send(tester, '新しい質問です');
      await _finishReplies(tester, app);
      expect(app.conversations.first.title, '新しい質問です');
      final rows = tester.widgetList<HistoryTile>(_inSidebar(find.byType(HistoryTile))).toList();
      expect(rows.first.hit.meta.title, '新しい質問です');
      expect(rows.first.active, isTrue, reason: 'it is the one on the screen');
    });

    group('the history page (すべて表示)', () {
      testWidgets('HIST-032 HIST-033 the page has 「チャット履歴」, 新しい会話 and the search; with nothing saved it says so and has no copy button', (tester) async {
        final app = await _open(tester, const Size(411, 860));
        app.goTo(AppPage.history);
        await tester.pump();
        final page = find.byType(HistoryPage);
        expect(find.descendant(of: page, matching: find.text('チャット履歴')), findsOneWidget);
        expect(find.descendant(of: page, matching: find.text('新しい会話')), findsOneWidget);
        expect(find.descendant(of: page, matching: find.text('履歴を検索')), findsOneWidget);
        expect(find.descendant(of: page, matching: find.text('履歴はまだありません')), findsOneWidget);
        expect(find.text('この会話をコピー（Markdown）'), findsNothing);
      });

      testWidgets('HIST-032 HIST-035 the page lists every conversation with its time; a tap opens it in the chat', (tester) async {
        final app = await _open(tester, const Size(411, 860), saved: ['りんごの話', '明日の天気']);
        app.goTo(AppPage.history);
        await tester.pump();
        final page = find.byType(HistoryPage);
        expect(find.descendant(of: page, matching: find.byType(HistoryTile)), findsNWidgets(2));
        for (final meta in app.conversations) {
          expect(find.descendant(of: page, matching: find.text(formatDate(meta.updatedAt))), findsWidgets);
        }
        await tester.tap(find.descendant(of: page, matching: find.text('明日の天気')));
        await tester.pumpAndSettle();
        expect(app.page, AppPage.chat);
        expect(app.chat.state.messages.first.text, '明日の天気');
      });

      testWidgets('HIST-034 the search of the page filters, says when nothing matches and is cleared by 「検索をクリア」', (tester) async {
        final app = await _open(tester, const Size(411, 860), saved: ['りんごの話', '明日の天気']);
        app.goTo(AppPage.history);
        await tester.pump();
        final page = find.byType(HistoryPage);
        final field = find.descendant(of: page, matching: find.byType(TextField));
        await tester.enterText(field, '天気');
        await tester.pump();
        expect(find.descendant(of: page, matching: find.text('りんごの話')), findsNothing);
        expect(find.descendant(of: page, matching: find.text('明日の天気')), findsOneWidget);
        await tester.enterText(field, 'ぶどう');
        await tester.pump();
        expect(find.text('「ぶどう」に一致する会話はありません'), findsOneWidget);
        expect(find.text('この会話をコピー（Markdown）'), findsNothing);
        await tester.tap(find.byTooltip('検索をクリア'));
        await tester.pump();
        expect(find.descendant(of: page, matching: find.byType(HistoryTile)), findsNWidgets(2));
      });

      testWidgets('HIST-036 a long press on a row of the page offers 消去, which asks and then deletes', (tester) async {
        final app = await _open(tester, const Size(411, 860), saved: ['りんごの話', '明日の天気']);
        app.goTo(AppPage.history);
        await tester.pump();
        final id = app.conversations.firstWhere((c) => c.title == 'りんごの話').id;
        await tester.longPress(find.byKey(ValueKey('history-row-$id')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(ValueKey('history-clear-$id')));
        await tester.pumpAndSettle();
        expect(find.text('この会話を消去しますか？'), findsOneWidget);
        await tester.tap(find.byKey(const ValueKey('confirm-clear')));
        await tester.pumpAndSettle();
        await _settle(tester);
        expect(app.conversations.map((c) => c.title), ['明日の天気']);
        expect(find.byKey(ValueKey('history-row-$id')), findsNothing);
        expect(app.page, AppPage.history, reason: 'the page stays');
      });

      testWidgets('HIST-037 「この会話をコピー（Markdown）」 copies the listed conversations as Markdown', (tester) async {
        final copied = _clipboard(tester);
        final app = await _open(tester, const Size(411, 860), saved: ['りんごの話', '明日の天気']);
        app.goTo(AppPage.history);
        await tester.pump();
        final page = find.byType(HistoryPage);
        await tester.enterText(find.descendant(of: page, matching: find.byType(TextField)), 'りんご');
        await tester.pump();
        await tester.tap(find.text('この会話をコピー（Markdown）'));
        await _settle(tester);
        expect(tester.takeException(), isNull);
        expect(copied, hasLength(1));
        expect(copied.single, allOf(contains('# りんごの話'), contains('りんごの話'), contains('答え：りんごの話')));
        expect(copied.single, isNot(contains('明日の天気')), reason: 'only the conversations in the list');
        expect(copied.single, allOf(contains('## User'), contains('## Assistant')));
      });

      testWidgets('HIST-042 「Markdown で保存」 saves the listed conversations as one Markdown file the user names', (tester) async {
        final picker = _SavePicker();
        final before = FilePickerPlatform.instance;
        FilePickerPlatform.instance = picker;
        addTearDown(() => FilePickerPlatform.instance = before);
        final app = await _open(tester, const Size(411, 860), saved: ['りんごの話', '明日の天気']);
        app.goTo(AppPage.history);
        await tester.pump();
        final page = find.byType(HistoryPage);
        await tester.enterText(find.descendant(of: page, matching: find.byType(TextField)), 'りんご');
        await tester.pump();
        await tester.tap(find.byKey(const ValueKey('history-save-markdown')));
        await _settle(tester);
        expect(tester.takeException(), isNull);
        expect(picker.saved, hasLength(1));
        final (name, text, mime) = picker.saved.single;
        expect(name, 'りんごの話.md', reason: 'one conversation: its title is the file name');
        expect(mime, 'text/markdown');
        expect(text, allOf(contains('# りんごの話'), contains('## User'), contains('## Assistant')));
        expect(text, isNot(contains('明日の天気')), reason: 'only the conversations in the list');
        expect(app.toast.value, 'Markdown で保存しました');
        // the user closed the dialog: nothing is said
        app.toast.value = null;
        picker.answer = null;
        await tester.tap(find.byKey(const ValueKey('history-save-markdown')));
        await _settle(tester);
        expect(app.toast.value, isNull);
        expect(app.markdownFileName(app.conversations.map((c) => c.id).toList()), 'ainum-conversations.md');
        await tester.pump(const Duration(seconds: 3));
      });
    });
  });

  // =============================================================================================================
  group('NAV', () {
    testWidgets('NAV-004 the breakpoints: phone below 600, the centred column from 900, the sidebar from 1200', (tester) async {
      for (final (width, phone, centred, sidebar) in [
        (599.0, true, false, false),
        (600.0, false, false, false),
        (899.0, false, false, false),
        (900.0, false, true, false),
        (1199.0, false, true, false),
        (1200.0, false, true, true),
      ]) {
        await _open(tester, Size(width, 800));
        expect(tester.getSize(find.byKey(const ValueKey('nav-chat'))).height, greaterThanOrEqualTo(48));
        final menu = find.byKey(const ValueKey('header-menu'));
        if (sidebar) {
          expect(menu, findsNothing, reason: 'at $width');
        } else {
          expect(tester.getSize(menu).height, phone ? 48 : 40, reason: 'the menu button at $width');
        }
        expect(tester.getSize(find.byKey(const ValueKey('shell-column'))).width, centred ? 820 : width, reason: 'the column at $width');
        expect(find.byKey(const ValueKey('history-sidebar')), sidebar ? findsOneWidget : findsNothing, reason: 'the sidebar at $width');
      }
    });

    testWidgets('NAV-006 the item of the page that is open does nothing more (the conversation stays)', (tester) async {
      final app = await _open(tester, const Size(1280, 800), saved: ['りんごの話']);
      await app.openConversation(app.conversations.first.id);
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('nav-chat')));
      await tester.pumpAndSettle();
      expect(app.page, AppPage.chat);
      expect(app.chat.state.messages, hasLength(2));
    });

    testWidgets('NAV-007 a screen reader reads each item of the menu bar as a button with its name, the open one as selected', (tester) async {
      final semantics = tester.ensureSemantics();
      final app = await _open(tester, const Size(1280, 800));
      for (final (key, label) in [('nav-chat', 'チャット'), ('nav-models', 'モデル'), ('nav-artifacts', '生成物'), ('nav-settings', '設定')]) {
        expect(tester.getSemantics(find.byKey(ValueKey(key))), isSemantics(label: label, isButton: true, isSelected: key == 'nav-chat'), reason: key);
      }
      app.goTo(AppPage.artifacts);
      await tester.pumpAndSettle();
      expect(tester.getSemantics(find.byKey(const ValueKey('nav-artifacts'))), isSemantics(label: '生成物', isSelected: true));
      expect(tester.getSemantics(find.byKey(const ValueKey('nav-chat'))), isSemantics(label: 'チャット', isSelected: false));
      semantics.dispose();
    });

    testWidgets('NAV-011 between 600 and 1199 dp, 設定 opens the settings page, not the sheet', (tester) async {
      final app = await _open(tester, const Size(700, 900));
      await tester.tap(find.byKey(const ValueKey('nav-settings')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('settings-sheet')), findsNothing);
      expect(app.page, AppPage.settings);

      await _open(tester, const Size(599, 900));
      await tester.tap(find.byKey(const ValueKey('nav-settings')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('settings-sheet')), findsOneWidget, reason: 'below 600 it is the sheet');
    });

    testWidgets('NAV-015 with no provider the header says 「ローカルモデル未接続」, and a tap goes to the models page', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      expect(find.descendant(of: find.byType(EnginePill), matching: find.text('ローカルモデル未接続')), findsOneWidget);
      await tester.tap(find.byType(EnginePill));
      await tester.pumpAndSettle();
      expect(app.page, AppPage.models);
    });

    testWidgets('NAV-016 with a provider, the header picks the model of this conversation on the chat, the app\'s model elsewhere', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      await _useGemini(tester, app);
      await tester.tap(find.byType(EnginePill));
      await tester.pumpAndSettle();
      expect(find.text('この会話のモデル'), findsOneWidget);
      await tester.tapAt(const Offset(5, 5));
      await tester.pumpAndSettle();
      if (find.text('この会話のモデル').evaluate().isNotEmpty) {
        await tester.binding.handlePopRoute();
        await tester.pumpAndSettle();
      }
      app.goTo(AppPage.artifacts);
      await tester.pumpAndSettle();
      await tester.tap(find.byType(EnginePill));
      await tester.pumpAndSettle();
      expect(find.text('モデルを選ぶ'), findsOneWidget);
    });

    testWidgets('NAV-017 the model in the header reads 「モデル: …」 to a screen reader, and its tooltip says where the replies go', (tester) async {
      final semantics = tester.ensureSemantics();
      final app = await _open(tester, const Size(1280, 800));
      await _useGemini(tester, app);
      expect(tester.getSemantics(find.byType(EnginePill)), isSemantics(label: 'モデル: Gemini · gemini-2.5-flash', isButton: true));
      final tip = tester.widget<Tooltip>(find.descendant(of: find.byType(EnginePill), matching: find.byType(Tooltip)));
      expect(tip.message, 'Gemini · gemini-2.5-flash（外部送信）');
      semantics.dispose();
    });

    testWidgets('NAV-018 a long model name is cut on one line in the header of a small phone', (tester) async {
      final app = await _open(tester, const Size(360, 640));
      final long = 'x' * 120;
      await _useGemini(tester, app, config: ProviderConfig(id: 'long', label: 'A very long provider name', baseUrl: 'https://long.example/v1', models: [ModelConfig(id: long, name: long)]));
      final label = find.descendant(of: find.byType(EnginePill), matching: find.byType(Text));
      final text = tester.widget<Text>(label);
      expect(text.data, contains(long));
      expect(text.maxLines, 1);
      expect(text.overflow, TextOverflow.ellipsis);
      expect(tester.getRect(label).right, lessThanOrEqualTo(360));
      expect(tester.takeException(), isNull);
    });

    testWidgets('NAV-019 a phone with a large text puts who answers on a line of its own under the name', (tester) async {
      await _open(tester, const Size(390, 844), scale: 1.3);
      final logo = tester.getRect(find.byType(AinumLogo));
      final pill = tester.getRect(find.byType(EnginePill));
      expect(pill.top, greaterThanOrEqualTo(logo.bottom - 1), reason: 'below the name');

      await _open(tester, const Size(390, 844));
      final logo2 = tester.getRect(find.byType(AinumLogo));
      final pill2 = tester.getRect(find.byType(EnginePill));
      expect(pill2.left, greaterThan(logo2.right), reason: 'at the normal size it is beside the name');
    });

    testWidgets('NAV-022 the name in the header is the AInum logo, its light-lettered copy on the dark theme, read as 「AInum」', (tester) async {
      final semantics = tester.ensureSemantics();
      final app = await _open(tester, const Size(1280, 800));
      String asset() => (tester.widget<Image>(find.byKey(const ValueKey('ainum-logo'))).image as AssetImage).assetName;
      expect(asset(), AinumLogo.darkAsset);
      expect(tester.getSemantics(find.byType(AinumLogo)), isSemantics(label: 'AInum'));
      await app.settings.update((s) => s.copyWith(theme: ThemeMode.light));
      await tester.pumpAndSettle();
      expect(asset(), AinumLogo.lightAsset);
      semantics.dispose();
    });

    testWidgets('NAV-023 the dark-mode switch is saved: off writes the light theme, on the dark one', (tester) async {
      final app = await _open(tester, const Size(1000, 800), dark: false);
      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('dark-mode-switch')));
      await tester.pumpAndSettle();
      expect(app.settings.value.theme, ThemeMode.dark);
      expect(Theme.of(tester.element(find.byType(Scaffold).first)).brightness, Brightness.dark);
      expect(app.settings.value.toJson()['theme'], isNotNull, reason: 'it is a saved setting');
    });

    testWidgets('NAV-024 the dark-mode switch reads 「ダークモード」 with its state, once', (tester) async {
      final semantics = tester.ensureSemantics();
      await _open(tester, const Size(1280, 800));
      final node = tester.getSemantics(find.byKey(const ValueKey('dark-mode-switch')));
      expect(node, isSemantics(label: 'ダークモード', hasToggledState: true, isToggled: true));
      expect(find.bySemanticsLabel('ダークモード'), findsOneWidget, reason: 'the text beside it is not read twice');
      semantics.dispose();
    });

    testWidgets('NAV-029 the text size of the settings comes on top of the system\'s own', (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = 1.2;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await _open(tester, const Size(411, 860), scale: 1.5);
      final scale = MediaQuery.textScalerOf(tester.element(find.byType(Scaffold).first)).scale(10) / 10;
      expect(scale, closeTo(1.8, .001));
    });

    testWidgets('NAV-031 a toast shows its text above the menu bar and goes after about two seconds; a new one takes its place', (tester) async {
      final app = await _open(tester, const Size(411, 860));
      double opacity() => tester.widget<AnimatedOpacity>(find.ancestor(of: find.text('ひとつめ'), matching: find.byType(AnimatedOpacity))).opacity;
      app.showToast('ひとつめ');
      await tester.pump(const Duration(milliseconds: 250));
      expect(find.text('ひとつめ'), findsOneWidget);
      expect(opacity(), 1);
      expect(tester.getBottomLeft(find.text('ひとつめ')).dy, lessThan(tester.getTopLeft(find.byKey(const ValueKey('bottom-nav'))).dy), reason: 'above the menu bar');
      await tester.pump(const Duration(milliseconds: 1500));
      app.showToast('ふたつめ');
      await tester.pump(const Duration(milliseconds: 100));
      expect(find.text('ふたつめ'), findsOneWidget);
      await tester.pump(const Duration(milliseconds: 1500));
      expect(find.text('ふたつめ'), findsOneWidget, reason: 'the new one has its own two seconds');
      expect(app.toast.value, 'ふたつめ');
      await tester.pump(const Duration(milliseconds: 800));
      expect(app.toast.value, isNull);
      await tester.pump(const Duration(milliseconds: 300));
    });

    testWidgets('NAV-032 a toast does not take the taps of what is under it', (tester) async {
      final app = await _open(tester, const Size(411, 860));
      app.showToast('お知らせ' * 6);
      await tester.pump(const Duration(milliseconds: 250));
      final pointer = tester.widget<IgnorePointer>(find.ancestor(of: find.text('お知らせ' * 6), matching: find.byType(IgnorePointer)).first);
      expect(pointer.ignoring, isTrue);
      await tester.pump(const Duration(seconds: 3));
    });

    testWidgets('NAV-034 a reply cut off last time offers 続きから, 最初から and 破棄; 破棄 takes the notice away', (tester) async {
      final app = await _open(tester, const Size(411, 860));
      await _save(tester, app, ['途中の会話'], generating: true);
      final id = app.conversations.single.id;
      expect(app.conversations.single.generating, isTrue);
      app.interrupted = InterruptedConversation(id, '途中の会話');
      app.goTo(AppPage.artifacts);
      app.goTo(AppPage.chat);
      await tester.pump();
      expect(find.text('前回の返信が途中で止まりました：「途中の会話」'), findsOneWidget);
      for (final label in ['続きから', '最初から', '破棄']) {
        expect(find.text(label), findsOneWidget, reason: label);
      }
      await tester.tap(find.text('破棄'));
      await tester.pump();
      await _settle(tester);
      expect(find.textContaining('前回の返信が途中で止まりました'), findsNothing);
      expect(app.interrupted, isNull);
      expect(app.conversations.single.generating, isFalse, reason: 'it is not offered again');
      expect(app.chat.state.messages, isEmpty, reason: 'nothing is opened');
    });

    testWidgets('NAV-035 続きから opens the cut-off conversation in the chat and goes on with it', (tester) async {
      final app = await _open(tester, const Size(411, 860));
      await _save(tester, app, ['途中の会話'], generating: true);
      final id = app.conversations.single.id;
      app.interrupted = InterruptedConversation(id, '途中の会話');
      app.goTo(AppPage.models);
      await tester.pump();
      await tester.tap(find.text('続きから'));
      await _settle(tester);
      expect(app.page, AppPage.chat);
      expect(app.conversationId, id);
      expect(app.chat.state.messages.first.text, '途中の会話');
      expect(find.textContaining('前回の返信が途中で止まりました'), findsNothing);
      await _finishReplies(tester, app);
    });

    testWidgets('NAV-036 最初から opens the cut-off conversation and writes its last reply again from the start', (tester) async {
      final app = await _open(tester, const Size(411, 860));
      await _save(tester, app, ['途中の会話'], generating: true);
      final id = app.conversations.single.id;
      app.interrupted = InterruptedConversation(id, '途中の会話');
      app.goTo(AppPage.models);
      await tester.pump();
      await tester.tap(find.text('最初から'));
      await _settle(tester);
      expect(app.page, AppPage.chat);
      expect(app.conversationId, id);
      await _finishReplies(tester, app);
      expect(app.chat.state.messages, hasLength(2), reason: 'the question and one new reply');
      expect(app.chat.state.messages.last.text, isNot('答え：途中の会話'), reason: 'the reply was written again');
      expect(app.chat.state.messages.last.text, isNotEmpty);
    });

    testWidgets('NAV-037 NAV-040 going to another page or changing the window size keeps the open conversation', (tester) async {
      final app = await _open(tester, const Size(411, 860), saved: ['りんごの話']);
      await app.openConversation(app.conversations.first.id);
      await tester.pump();
      for (final key in ['nav-models', 'nav-artifacts', 'nav-chat']) {
        await tester.tap(find.byKey(ValueKey(key)));
        await tester.pumpAndSettle();
      }
      expect(app.chat.state.messages.first.text, 'りんごの話');
      expect(find.text('りんごの話'), findsWidgets);
      setSize(tester, const Size(1280, 800));
      await tester.pumpAndSettle();
      expect(app.page, AppPage.chat);
      expect(app.chat.state.messages.first.text, 'りんごの話');
      expect(find.byKey(const ValueKey('history-sidebar')), findsOneWidget);
    });

    testWidgets('NAV-041 a button with nothing to do is drawn faded and does nothing', (tester) async {
      var taps = 0;
      await tester.pumpWidget(MaterialApp(
        theme: ArceTheme.dark,
        home: Scaffold(
          body: Column(children: [
            const SoftButton(label: 'できない', onTap: null),
            const ChromeButton(label: 'これも', onTap: null),
            SoftButton(label: 'できる', onTap: () => taps++),
          ]),
        ),
      ));
      for (final label in ['できない', 'これも']) {
        final opacity = tester.widget<Opacity>(find.ancestor(of: find.text(label), matching: find.byType(Opacity)).first);
        expect(opacity.opacity, .45, reason: label);
        await tester.tap(find.text(label));
      }
      expect(tester.widget<Opacity>(find.ancestor(of: find.text('できる'), matching: find.byType(Opacity)).first).opacity, 1);
      await tester.tap(find.text('できる'));
      expect(taps, 1);
    });
  });

  // =============================================================================================================
  group('UPD', () {
    Future<void> openUpdate(WidgetTester tester, AppController app) async {
      app.openSettings(SettingsSection.update);
      await tester.pumpAndSettle();
    }

    testWidgets('UPD-001 the update card shows the version that runs, 「更新を確認」 and what it does', (tester) async {
      final app = await _appWithUpdates(tester, _GitHub(), const Size(1280, 2000));
      await openUpdate(tester, app);
      expect(find.text('現在のバージョン  v0.4.0'), findsOneWidget);
      expect(find.text('更新を確認'), findsOneWidget);
      expect(find.text('GitHub のリリースから新しい版を探します。'), findsOneWidget);
    }, skip: _target == null);

    testWidgets('UPD-002 UPD-004 checking shows a spinner and hides the button; a newer version shows its tag, notes and the two buttons', (tester) async {
      final github = _GitHub()..holdCheck = Completer<void>();
      final app = await _appWithUpdates(tester, github, const Size(1280, 2000));
      await openUpdate(tester, app);
      await tester.tap(find.text('更新を確認'));
      await tester.pump();
      expect(find.text('確認しています…'), findsOneWidget);
      expect(find.byType(CircularProgressIndicator), findsWidgets);
      expect(find.text('更新を確認'), findsNothing, reason: 'no second check while one runs');
      github.holdCheck!.complete();
      await _settle(tester);
      expect(app.updates.state, isA<UpdateAvailable>());
      expect(find.text('新しい版'), findsOneWidget);
      expect(find.text(_tag), findsOneWidget);
      expect(find.textContaining('直したこと'), findsOneWidget, reason: 'the release notes');
      expect(find.textContaining('新しい機能'), findsOneWidget);
      expect(find.text('ダウンロードして更新'), findsOneWidget);
      expect(find.text('リリースページ'), findsOneWidget);
      expect(find.text('更新を確認'), findsOneWidget, reason: 'it can be asked again');
    }, skip: _target == null);

    testWidgets('UPD-005 a release without notes shows no empty notes box', (tester) async {
      final app = await _appWithUpdates(tester, _GitHub(notes: '  '), const Size(1280, 2000));
      await openUpdate(tester, app);
      await tester.tap(find.text('更新を確認'));
      await _settle(tester);
      expect(find.text('新しい版'), findsOneWidget);
      final boxes = tester.widgetList<Container>(find.byType(Container)).where((c) => c.constraints?.maxHeight == 130);
      expect(boxes, isEmpty);
    }, skip: _target == null);

    testWidgets('UPD-003 the same version says 「最新の版です」', (tester) async {
      final app = await _appWithUpdates(tester, _GitHub(), const Size(1280, 2000));
      app.updates.currentVersion = const Version(0, 5, 0);
      await openUpdate(tester, app);
      await tester.tap(find.text('更新を確認'));
      await _settle(tester);
      expect(find.text('最新の版です'), findsOneWidget);
      expect(find.byKey(const ValueKey('update-banner')), findsNothing);
      expect(find.textContaining('があります。タップして内容を確認'), findsNothing, reason: 'no banner when nothing is new');
    }, skip: _target == null);

    testWidgets('UPD-006 a check that fails says why in red, and no banner comes', (tester) async {
      final app = await _appWithUpdates(tester, _GitHub(status: 404), const Size(1280, 2000));
      await openUpdate(tester, app);
      await tester.tap(find.text('更新を確認'));
      await _settle(tester);
      final reason = find.textContaining('HTTP 404');
      expect(reason, findsOneWidget);
      expect(tester.widget<Text>(reason).style?.color, ArceColors.dark.red);
      expect(find.textContaining('があります。タップして内容を確認'), findsNothing);
    }, skip: _target == null);

    testWidgets('UPD-007 UPD-008 UPD-013 while it downloads: the tag, a bar and the sizes; once verified: 今すぐインストール and 後で, and the banner stays', (tester) async {
      final github = _GitHub()..hold = Completer<void>();
      final app = await _appWithUpdates(tester, github, const Size(1280, 2000));
      await openUpdate(tester, app);
      await tester.tap(find.text('更新を確認'));
      await _settle(tester);
      await tester.tap(find.text('ダウンロードして更新'));
      await _settle(tester);
      expect(find.text('$_tag をダウンロード中…'), findsOneWidget);
      expect(find.byType(LinearProgressIndicator), findsOneWidget);
      expect(find.text('0.0 MB / 0.0 MB'), findsOneWidget);
      expect(find.text('更新を確認'), findsNothing, reason: 'no check while it downloads');
      github.hold!.complete();
      for (var i = 0; i < 20 && app.updates.state is! UpdateReady; i++) {
        await _settle(tester, 50);
      }
      expect(app.updates.state, isA<UpdateReady>());
      await _settle(tester);
      expect(find.text('$_tag をダウンロードしました（SHA-256 確認済み）'), findsOneWidget);
      expect(find.text('インストールするとアプリが再起動します。'), findsOneWidget);
      expect(find.text('今すぐインストール'), findsOneWidget);
      expect(find.text('後で'), findsOneWidget);
      expect(find.text('AInum $_tag があります。タップして内容を確認'), findsOneWidget, reason: 'the banner is there until it is installed or put off');
    }, skip: _target == null || _target == UpdateTarget.ios);

    testWidgets('UPD-009 後で puts the update off: the card is back to the start and the banner goes', (tester) async {
      final app = await _appWithUpdates(tester, _GitHub(), const Size(1280, 2000));
      await openUpdate(tester, app);
      await tester.tap(find.text('更新を確認'));
      await _settle(tester);
      await tester.tap(find.text('ダウンロードして更新'));
      for (var i = 0; i < 20 && app.updates.state is! UpdateReady; i++) {
        await _settle(tester, 50);
      }
      await _settle(tester);
      await tester.tap(find.text('後で'));
      await tester.pump();
      expect(app.updates.state, isA<UpdateIdle>());
      expect(find.text('GitHub のリリースから新しい版を探します。'), findsOneWidget);
      expect(find.textContaining('があります。タップして内容を確認'), findsNothing);
    }, skip: _target == null || _target == UpdateTarget.ios);

    testWidgets('UPD-010 UPD-011 a newer version puts a banner above every page; a tap opens the update settings', (tester) async {
      final app = await _appWithUpdates(tester, _GitHub(), const Size(411, 860));
      await tester.runAsync(() => app.updates.check(silent: true));
      await tester.pump();
      final banner = find.text('AInum $_tag があります。タップして内容を確認');
      expect(banner, findsOneWidget);
      expect(tester.getTopLeft(banner).dy, greaterThan(tester.getBottomLeft(find.byType(EnginePill)).dy - 1), reason: 'under the header');
      for (final page in [AppPage.models, AppPage.artifacts, AppPage.history]) {
        app.goTo(page);
        await tester.pump();
        expect(banner, findsOneWidget, reason: page.name);
      }
      await tester.tap(banner);
      await tester.pumpAndSettle();
      expect(app.page, AppPage.settings);
      expect(find.text('ダウンロードして更新'), findsOneWidget, reason: 'the update card shows the version found');
    }, skip: _target == null);

    testWidgets('UPD-012 the × of the banner closes it', (tester) async {
      final app = await _appWithUpdates(tester, _GitHub(), const Size(411, 860));
      await tester.runAsync(() => app.updates.check(silent: true));
      await tester.pump();
      final banner = find.text('AInum $_tag があります。タップして内容を確認');
      expect(banner, findsOneWidget);
      final close = find.descendant(of: find.ancestor(of: banner, matching: find.byType(InkWell)).first, matching: find.byType(IconTap));
      await tester.tap(close);
      await tester.pump();
      expect(banner, findsNothing);
      expect(app.page, AppPage.chat, reason: 'closing it does not open the settings');
    }, skip: _target == null);

    testWidgets('UPD-014 with nothing new there is no banner', (tester) async {
      await _open(tester, const Size(411, 860));
      expect(find.textContaining('があります。タップして内容を確認'), findsNothing);
    });

    testWidgets('UPD-015 the version line says 「AInum v—」 while the version is not known', (tester) async {
      setSize(tester, const Size(1280, 800));
      final app = await makeApp(tester);
      app.updates.currentVersion = null;
      await tester.pumpWidget(ArceApp(app: app));
      await tester.pump();
      expect(find.text('AInum v—'), findsOneWidget);
    });
  });

  // =============================================================================================================
  group('ART', () {
    Future<AppController> withReply(WidgetTester tester, String reply, {Size size = const Size(411, 1400), List<UiMessage> before = const []}) async {
      final app = await _open(tester, size);
      app.chat.restore(ConversationSnapshot(
        messages: [...before, const UiMessage(id: 10, role: Role.user, text: '作って'), UiMessage(id: 11, role: Role.assistant, text: reply)],
        history: const [],
        nextId: 12,
      ));
      app.goTo(AppPage.artifacts);
      await tester.pump(const Duration(milliseconds: 100));
      return app;
    }

    testWidgets('ART-001 ART-002 with no code yet: the heading, a sample card (サンプル, プレビュー and コピー, no 保存) and a note', (tester) async {
      final app = await _open(tester, const Size(411, 1400));
      app.goTo(AppPage.artifacts);
      await tester.pump();
      final page = find.byType(ArtifactsPage);
      expect(find.descendant(of: page, matching: find.text('生成物')), findsOneWidget);
      expect(find.text('会話の中で作られたコードやHTMLをまとめて確認できます。'), findsOneWidget);
      expect(find.text('生成物のサンプル'), findsOneWidget);
      expect(find.text('UIプレビュー · HTML'), findsOneWidget);
      expect(find.text('サンプル'), findsOneWidget);
      expect(find.text('プレビュー'), findsOneWidget);
      expect(find.text('コピー'), findsOneWidget);
      expect(find.text('保存'), findsNothing, reason: 'a sample is not saved');
      expect(find.text('生成物はここに保存されます'), findsOneWidget);
      expect(find.text('モデルが書いたコードやHTMLは、会話が終わるとここに並びます。'), findsOneWidget);
    });

    testWidgets('ART-003 ART-005 every finished code block of the replies is a card, newest first, with its file name and language', (tester) async {
      await withReply(tester, '```python\nprint(1)\n```\n\n```html\n<title>ToDo</title>\n```\n\n```\nplain\n```\n\n```zig\nconst x = 1;\n```');
      expect(find.text('生成物のサンプル'), findsNothing);
      final metas = ['main.zig · zig', 'main.txt · text', 'index.html · html', 'main.py · python'];
      final ys = [for (final m in metas) tester.getTopLeft(find.text(m)).dy];
      for (var i = 1; i < ys.length; i++) {
        expect(ys[i], greaterThan(ys[i - 1]), reason: 'newest (last in the reply) first: ${metas[i]}');
      }
    });

    testWidgets('ART-004 the title of a card: the page\'s <title>, else its <h1>, else 「HTML ページ」; other code: the language and its first line', (tester) async {
      await withReply(
        tester,
        '```html\n<title>電卓</title>\n```\n\n```html\n<h1>見出し <b>太字</b></h1>\n```\n\n```html\n<p>本文</p>\n```\n\n```python\n\nprint("hello")\n```\n\n```\nabc\n```',
      );
      expect(find.text('電卓'), findsOneWidget);
      expect(find.text('見出し 太字'), findsOneWidget);
      expect(find.text('HTML ページ'), findsOneWidget);
      expect(find.text('python · print("hello")'), findsOneWidget);
      expect(find.text('コード · abc'), findsOneWidget);
    });

    testWidgets('ART-006 a card shows the first seven lines of the code and … when there is more', (tester) async {
      await withReply(tester, '```python\n${[for (var i = 1; i <= 10; i++) 'line$i'].join('\n')}\n```');
      final excerpt = find.textContaining('line1\n');
      expect(excerpt, findsOneWidget);
      final text = tester.widget<Text>(excerpt).data!;
      expect(text, '${[for (var i = 1; i <= 7; i++) 'line$i'].join('\n')}\n…');
    });

    testWidgets('ART-007 code in the user\'s message and a block still being written are not listed', (tester) async {
      await withReply(tester, '```kotlin\nfun main() {', before: const [UiMessage(id: 1, role: Role.user, text: '```python\nprint(1)\n```')]);
      expect(find.textContaining('main.py'), findsNothing);
      expect(find.textContaining('main.kotlin'), findsNothing);
      expect(find.textContaining('main.kt'), findsNothing);
      expect(find.text('生成物のサンプル'), findsOneWidget, reason: 'nothing finished yet');
    });

    testWidgets('ART-008 コピー puts the whole code on the clipboard and says 「コピーしました」', (tester) async {
      final copied = _clipboard(tester);
      await withReply(tester, '```python\nprint(1)\nprint(2)\n```');
      await tester.tap(find.text('コピー'));
      await tester.pump(const Duration(milliseconds: 250));
      expect(copied, ['print(1)\nprint(2)']);
      expect(find.text('コピーしました'), findsOneWidget);
      await tester.pump(const Duration(seconds: 3));
    });

    testWidgets('ART-009 プレビュー is only on an HTML card and opens the page in the browser from this device', (tester) async {
      final urls = _launched(tester);
      final app = await withReply(tester, '```python\nprint(1)\n```\n\n```html\n<h1>こんにちは</h1>\n```');
      expect(find.text('プレビュー'), findsOneWidget, reason: 'the html card only');
      await tester.tap(find.text('プレビュー'));
      await _settle(tester, 300);
      expect(urls, hasLength(1));
      final uri = Uri.parse(urls.single);
      expect((uri.scheme, uri.host), ('http', '127.0.0.1'));
      await tester.runAsync(app.preview.dispose);
    });

    testWidgets('ART-010 保存 asks where to save the code under its file name, and says 「保存しました」; nothing when the dialog is cancelled', (tester) async {
      final saved = _SaveDialog(Uri.parse('file:///tmp/main.py'));
      final before = FilePickerPlatform.instance;
      FilePickerPlatform.instance = saved;
      addTearDown(() => FilePickerPlatform.instance = before);
      final app = await withReply(tester, '```python\nprint(1)\n```');
      await tester.tap(find.text('保存'));
      await tester.pump(const Duration(milliseconds: 250));
      expect(saved.asked, [('main.py', 'print(1)')]);
      expect(find.text('保存しました'), findsOneWidget);
      await tester.pump(const Duration(seconds: 3));

      final cancelled = _SaveDialog(null);
      FilePickerPlatform.instance = cancelled;
      await tester.tap(find.text('保存'));
      await tester.pump(const Duration(milliseconds: 250));
      expect(cancelled.asked, hasLength(1));
      expect(find.text('保存しました'), findsNothing);
      expect(app.toast.value, isNull);
    });

    testWidgets('ART-011 the page lists the conversation on the screen: another conversation shows its own code', (tester) async {
      final app = await withReply(tester, '```python\nprint(1)\n```');
      expect(find.text('main.py · python'), findsOneWidget);
      app.chat.restore(const ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'q'), UiMessage(id: 1, role: Role.assistant, text: '```dart\nvoid main() {}\n```')],
        history: [],
        nextId: 2,
      ));
      await tester.pump();
      expect(find.text('main.py · python'), findsNothing);
      expect(find.text('main.dart · dart'), findsOneWidget);
      app.newConversation();
      app.goTo(AppPage.artifacts);
      await tester.pump();
      expect(find.text('生成物のサンプル'), findsOneWidget, reason: 'an empty conversation has none');
    });

    testWidgets('ART-012 a long title stays on one line and nothing overflows on a small phone', (tester) async {
      await withReply(tester, '```html\n<title>${'とても長いページの題名' * 10}</title>\n```', size: const Size(320, 640));
      final title = tester.widget<Text>(find.text('とても長いページの題名' * 10));
      expect(title.maxLines, 1);
      expect(title.overflow, TextOverflow.ellipsis);
      expect(tester.takeException(), isNull);
    });

    Future<List<String>> failing(WidgetTester tester, double height) async {
      final urls = _launched(tester);
      setSize(tester, const Size(411, 860));
      final address = Uri.parse('http://127.0.0.1:1234/p/abc');
      await tester.pumpWidget(MaterialApp(theme: ArceTheme.dark, home: Scaffold(body: ListView(children: [EmbeddedPage(address: address, height: height)]))));
      await tester.pump();
      return urls;
    }

    testWidgets('ART-017 where the page cannot be shown inside the app, the card says so and offers 「ブラウザで開く」', (tester) async {
      final urls = await failing(tester, 360);
      expect(find.textContaining('このアプリの中では表示できませんでした'), findsOneWidget);
      expect(tester.getSize(find.byType(EmbeddedPage)).height, 360, reason: 'the height the page would have had');
      expect(tester.takeException(), isNull);
      await tester.tap(find.text('ブラウザで開く'));
      await tester.pump();
      expect(urls, ['http://127.0.0.1:1234/p/abc']);
    });

    testWidgets('ART-023 at the smallest height the settings offer (240), the card that says the page cannot be shown still fits, and its button works', (tester) async {
      final urls = await failing(tester, 240);
      expect(find.textContaining('このアプリの中では表示できませんでした'), findsOneWidget);
      expect(tester.takeException(), isNull, reason: 'nothing overflows');
      await tester.tap(find.text('ブラウザで開く'));
      await tester.pump();
      expect(urls, ['http://127.0.0.1:1234/p/abc']);
    });
  });
}

/// A save dialog that keeps what it was asked to save and answers [answer] (null: the user closed it).
final class _SavePicker extends FilePickerPlatform {
  final saved = <(String, String, String)>[];
  Uri? answer = Uri.file('/tmp/saved.md');

  @override
  Future<Uri?> saveFile({
    required String fileName,
    required Uint8List bytes,
    required String mimeType,
    String? dialogTitle,
    String? initialDirectory,
    Function(FilePickerStatus)? onFileSaving,
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async {
    saved.add((fileName, utf8.decode(bytes), mimeType));
    return answer;
  }
}
