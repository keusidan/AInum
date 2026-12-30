import 'dart:async';

import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:arce_ai/ui/shell_parts.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/widgets.dart' show ArceIcon;
import 'package:flutter/gestures.dart' show kSecondaryMouseButton;
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import 'app_test.dart' show makeApp, setSize;

/// The shell and the chat screen as the design draws them: one centred column, the history in a drawer from the
/// left, the header with text buttons, the pill composer with text-only tools, the pill of the user's message.

const _gem = ProviderConfig(
  id: 'gem',
  label: 'Gemini',
  baseUrl: 'https://gemini.example/v1beta/openai',
  models: [ModelConfig(id: 'gemini-2.5-flash', name: 'gemini-2.5-flash')],
);

Map<String, Object?> _conversation(String text) => {
      'messages': [
        {'id': 0, 'role': 'user', 'text': text, 'thinking': '', 'question': null, 'finish': null, 'activities': const [], 'agent': null, 'attachments': const [], 'time': 1700000000000},
        {'id': 1, 'role': 'assistant', 'text': '答え：$text', 'thinking': '', 'question': null, 'finish': 'eog', 'activities': const [], 'agent': null, 'attachments': const [], 'time': 1700000005000},
      ],
      'history': [
        {'type': 'user', 'text': text, 'toolCallJson': null},
        {'type': 'assistant', 'text': '答え：$text', 'toolCallJson': null},
      ],
      'nextId': 2,
    };

Future<AppController> _open(WidgetTester tester, Size size, {List<String> saved = const [], bool dark = true}) async {
  setSize(tester, size);
  final app = await makeApp(tester);
  await app.settings.update((s) => s.copyWith(theme: dark ? ThemeMode.dark : ThemeMode.light));
  await tester.runAsync(() async {
    for (final title in saved) {
      await app.history.save(null, ConversationSnapshot.fromJson(_conversation(title)), generating: false);
    }
    await app.refreshConversations();
  });
  await tester.pumpWidget(ArceApp(app: app));
  await tester.pump(const Duration(milliseconds: 500));
  return app;
}

void main() {
  setUp(ArceDisclosure.memory.clear);

  group('the column', () {
    testWidgets('NAV-002 820 wide with a line at each side from 900 dp, the whole width below it; no sidebar, and the menu bar at the bottom of the column', (tester) async {
      for (final (width, expected, lines) in [(1280.0, 820.0, true), (900.0, 820.0, true), (899.0, 899.0, false), (390.0, 390.0, false), (1920.0, 820.0, true)]) {
        await _open(tester, Size(width, 800));
        final column = find.byKey(const ValueKey('shell-column'));
        expect(tester.getSize(column).width, expected, reason: 'at $width');
        final box = tester.widget<DecoratedBox>(find.descendant(of: column, matching: find.byType(DecoratedBox)).first);
        final border = (box.decoration as BoxDecoration).border;
        expect(border != null, lines, reason: 'the side lines at $width');
        expect(find.byType(NavigationBar), findsNothing);
        final bar = find.byKey(const ValueKey('bottom-nav'));
        expect(bar, findsOneWidget, reason: 'the menu bar at $width');
        expect(tester.getSize(bar).width, expected, reason: 'the menu bar is as wide as the column at $width');
      }
    });

    testWidgets('NAV-013 NAV-020 the header: the menu button, the name, who answers (a dot and provider · model) at the height of the design, and no 消去', (tester) async {
      final app = await _open(tester, const Size(1000, 800));
      await app.providers.save(_gem);
      await tester.runAsync(() => app.providers.setKey('gem', 'k'));
      await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
      await tester.pump();
      expect(find.byType(AinumLogo), findsOneWidget);
      expect(find.text('Gemini · gemini-2.5-flash'), findsOneWidget);
      final dot = tester.widget<Container>(find.byKey(const ValueKey('status-dot')));
      expect((dot.decoration as BoxDecoration).color, ArceColors.dark.green);
      expect(find.byKey(const ValueKey('header-clear')), findsNothing, reason: '消去 is on the rows of the history');
      expect(tester.getSize(find.byKey(const ValueKey('header-menu'))).height, 40);
      expect(find.text('履歴'), findsNothing, reason: 'the menu button opens the history; there is no 履歴 button');

      await _open(tester, const Size(390, 844));
      expect(tester.getSize(find.byKey(const ValueKey('header-menu'))).height, 48);
      expect(find.byKey(const ValueKey('header-clear')), findsNothing);
    });

    testWidgets('NAV-014 the status dot is grey while no model is connected, and red after an error', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      Color? dot() => (tester.widget<Container>(find.byKey(const ValueKey('status-dot'))).decoration as BoxDecoration).color;
      expect(dot(), ArceColors.dark.faint, reason: 'the device model is not loaded here');

      // a provider that answers with an error
      app.providers.clientFactory = () => MockClient((r) async => http.Response('{"error":"down"}', 500));
      await app.providers.save(_gem);
      await tester.runAsync(() => app.providers.setKey('gem', 'k'));
      await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
      unawaited(app.chat.send('こんにちは'));
      for (var i = 0; i < 20 && app.chat.state.error == null; i++) {
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
        await tester.pump(const Duration(milliseconds: 50));
      }
      expect(app.chat.state.error, isNotNull);
      await tester.pump();
      expect(dot(), ArceColors.dark.red);
    });
  });

  group('the history drawer', () {
    testWidgets('HIST-002 HIST-008 HIST-011 HIST-012 HIST-020 HIST-038 NAV-027 UPD-015 the close button on the menu button, 履歴, 新しい会話, search, rows with title and time, the open one lit; the footer has すべて表示 and the version', (tester) async {
      final app = await _open(tester, const Size(1000, 800), saved: ['りんごの話', '明日の天気']);
      final menuAt = tester.getCenter(find.byKey(const ValueKey('header-menu')));
      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();

      final drawer = find.byKey(const ValueKey('history-drawer'));
      expect(tester.getSize(drawer).width, 340);
      expect(find.descendant(of: drawer, matching: find.text('履歴')), findsOneWidget);
      expect(find.descendant(of: drawer, matching: find.text('新しい会話')), findsOneWidget);
      expect(find.byKey(const ValueKey('history-search')), findsOneWidget);
      expect(find.text('りんごの話'), findsOneWidget);
      expect(find.text('明日の天気'), findsOneWidget);
      expect(find.descendant(of: drawer, matching: find.text('消去')), findsNothing, reason: 'no delete button on the rows: a long press shows it');
      expect(find.byKey(const ValueKey('drawer-all')), findsOneWidget);
      for (final key in ['drawer-artifacts', 'drawer-models']) {
        expect(find.byKey(ValueKey(key)), findsNothing, reason: 'the menu bar has these pages');
      }
      expect(find.descendant(of: drawer, matching: find.text('閉じる')), findsNothing, reason: 'an icon, not a word');
      final close = find.byKey(const ValueKey('drawer-close'));
      expect(tester.getCenter(close).dx, closeTo(menuAt.dx, .5), reason: 'the close button is where the menu button was');
      expect(tester.getCenter(close).dy, closeTo(menuAt.dy, .5));
      expect(find.text('AInum v0.4.0'), findsOneWidget);
      expect(find.text('ダークモード'), findsOneWidget);

      // the dimmed page behind: 72 % black
      expect(Theme.of(tester.element(drawer)).drawerTheme.scrimColor, const Color(0xB8000000));

      // opening a row lights it
      await tester.tap(find.text('りんごの話'));
      await tester.pumpAndSettle();
      expect(app.chat.state.messages.first.text, 'りんごの話');
      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      final row = tester.widgetList<Container>(find.descendant(of: find.byType(Drawer), matching: find.byType(Container))).where((c) => c.decoration is BoxDecoration && (c.decoration! as BoxDecoration).color == ArceColors.dark.selected);
      expect(row, isNotEmpty, reason: 'the conversation on the screen is highlighted');
    });

    testWidgets('HIST-003 HIST-018 HIST-031 NAV-038 新しい会話 closes the drawer and empties the chat; すべて表示 opens the list; the close button closes it', (tester) async {
      final app = await _open(tester, const Size(1000, 800), saved: ['りんごの話']);
      await app.openConversation(app.conversations.first.id);
      await tester.pump();
      expect(app.chat.state.messages, isNotEmpty);

      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      await tester.tap(find.descendant(of: find.byType(Drawer), matching: find.text('新しい会話')));
      await tester.pumpAndSettle();
      expect(find.byType(Drawer), findsNothing);
      expect(app.chat.state.messages, isEmpty);

      for (final (key, page) in [('drawer-all', AppPage.history)]) {
        await tester.tap(find.byKey(const ValueKey('header-menu')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(ValueKey(key)));
        await tester.pumpAndSettle();
        expect(app.page, page, reason: key);
        expect(find.byType(Drawer), findsNothing);
        expect(find.byKey(const ValueKey('nav-chat')), findsOneWidget, reason: 'a page other than the chat has the way back');
      }
      await tester.tap(find.byKey(const ValueKey('nav-chat')));
      await tester.pumpAndSettle();
      expect(app.page, AppPage.chat);

      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('drawer-close')));
      await tester.pumpAndSettle();
      expect(find.byType(Drawer), findsNothing);
    });

    for (final size in const [Size(390, 844), Size(700, 900), Size(1100, 800)]) {
      testWidgets('HIST-002 ${size.width.toInt()} dp: the close button sits on the menu button', (tester) async {
        await _open(tester, size);
        final menuAt = tester.getCenter(find.byKey(const ValueKey('header-menu')));
        await tester.tap(find.byKey(const ValueKey('header-menu')));
        await tester.pumpAndSettle();
        final closeAt = tester.getCenter(find.byKey(const ValueKey('drawer-close')));
        expect(closeAt.dx, closeTo(menuAt.dx, .5));
        expect(closeAt.dy, closeTo(menuAt.dy, .5));
      });
    }

    testWidgets('NAV-023 the dark-mode switch of the drawer changes the theme', (tester) async {
      final app = await _open(tester, const Size(1000, 800));
      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      expect(app.settings.value.theme, ThemeMode.dark);
      await tester.tap(find.byKey(const ValueKey('dark-mode-switch')));
      await tester.pumpAndSettle();
      expect(app.settings.value.theme, ThemeMode.light);
    });

    testWidgets('HIST-020 HIST-022 HIST-023 phone: a long press on a row shows 消去, which asks first; "やめる" keeps the conversation, "消去" deletes it', (tester) async {
      final app = await _open(tester, const Size(390, 844), saved: ['りんごの話', '明日の天気']);
      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      final ids = [for (final m in app.conversations) m.id];
      expect(ids, hasLength(2));
      for (final id in ids) {
        expect(find.byKey(ValueKey('history-clear-$id')), findsNothing, reason: 'hidden until a long press');
      }

      await tester.longPress(find.byKey(ValueKey('history-row-${ids.first}')));
      await tester.pumpAndSettle();
      expect(find.byKey(ValueKey('history-clear-${ids.first}')), findsOneWidget);
      expect(tester.getSize(find.byKey(ValueKey('history-clear-${ids.first}'))).height, greaterThanOrEqualTo(44));
      expect(app.chat.state.messages, isEmpty, reason: 'a long press does not open the conversation');
      await tester.tap(find.byKey(ValueKey('history-clear-${ids.first}')));
      await tester.pumpAndSettle();
      expect(find.text('この会話を消去しますか？'), findsOneWidget);
      await tester.tap(find.text('やめる'));
      await tester.pumpAndSettle();
      expect(app.conversations, hasLength(2), reason: 'nothing is deleted without a yes');

      await tester.longPress(find.byKey(ValueKey('history-row-${ids.first}')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(ValueKey('history-clear-${ids.first}')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('confirm-clear')));
      await tester.pumpAndSettle();
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      await tester.pump();
      expect([for (final m in app.conversations) m.id], [ids.last]);
    });
  });

  group('消去 in the history (desktop)', () {
    testWidgets('HIST-021 HIST-022 HIST-024 the header has no 消去; a right click on a row of the history shows it, which asks first and deletes the open conversation too', (tester) async {
      final app = await _open(tester, const Size(1000, 800), saved: ['りんごの話']);
      await app.openConversation(app.conversations.first.id);
      await tester.pump();
      expect(app.conversationId, isNotNull);
      expect(find.byKey(const ValueKey('header-clear')), findsNothing, reason: '消去 moved to the history');

      await tester.tap(find.byKey(const ValueKey('header-menu')));
      await tester.pumpAndSettle();
      final id = app.conversations.first.id;
      final row = find.byKey(ValueKey('history-row-$id'));
      final clear = find.byKey(ValueKey('history-clear-$id'));
      expect(clear, findsNothing);
      await tester.tap(row, buttons: kSecondaryMouseButton);
      await tester.pumpAndSettle();
      expect(clear, findsOneWidget);
      await tester.tap(clear);
      await tester.pumpAndSettle();
      expect(find.text('この会話を消去しますか？'), findsOneWidget);
      expect(find.textContaining('りんごの話'), findsWidgets);
      await tester.tap(find.text('やめる'));
      await tester.pumpAndSettle();
      expect(app.conversations, hasLength(1));
      expect(app.chat.state.messages, isNotEmpty);

      await tester.tap(row, buttons: kSecondaryMouseButton);
      await tester.pumpAndSettle();
      await tester.tap(clear);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('confirm-clear')));
      await tester.pumpAndSettle();
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      await tester.pump();
      expect(app.conversations, isEmpty);
      expect(app.chat.state.messages, isEmpty);
      expect(app.conversationId, isNull);
    });
  });

  group('the composer', () {
    for (final size in [const Size(1280, 800), const Size(390, 844)]) {
      testWidgets('CHAT-077 the line above the composer says who answers and, for an online provider, （外部送信） (at $size)', (tester) async {
        final app = await _open(tester, size);
        final line = find.descendant(of: find.byKey(const ValueKey('engine-line')), matching: find.byType(Text));
        expect(line, findsOneWidget);
        expect(tester.getBottomLeft(find.byKey(const ValueKey('engine-line'))).dy, lessThanOrEqualTo(tester.getTopLeft(find.byKey(const ValueKey('composer'))).dy),
            reason: 'the details sit above the input');
        expect(tester.widget<Text>(line).data, 'ローカルモデル未接続 · デモ応答のみ', reason: 'no provider: the device model');
        await app.providers.save(_gem);
        await tester.runAsync(() => app.providers.setKey('gem', 'k'));
        await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
        await tester.pump();
        expect(tester.widget<Text>(line).data, 'Gemini · gemini-2.5-flash（外部送信）');
        expect(tester.widget<Text>(line).style?.fontSize, greaterThanOrEqualTo(11));
      });
    }

    testWidgets('COMP-001 COMP-002 COMP-027 COMP-046 a pill with the placeholder, text-only tools (+, モデル, 思考, 検索, 分担) and a round send button', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      await app.providers.save(_gem);
      await tester.runAsync(() => app.providers.setKey('gem', 'k'));
      await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
      await tester.pump();

      expect(find.text('メッセージを入力'), findsOneWidget);
      final composer = tester.widget<Container>(find.byKey(const ValueKey('composer')));
      final decoration = composer.decoration! as BoxDecoration;
      expect(decoration.borderRadius, BorderRadius.circular(26));
      expect(decoration.gradient, isNotNull);
      for (final key in ['tool-attach', 'tool-model', 'tool-thinking', 'tool-search', 'tool-split']) {
        final tool = find.byKey(ValueKey(key));
        expect(tool, findsOneWidget, reason: key);
        expect(find.descendant(of: tool, matching: find.byType(Image)), findsNothing, reason: '$key has no icon');
        expect(find.descendant(of: tool, matching: find.byType(Icon)), findsNothing);
      }
      expect(find.descendant(of: find.byKey(const ValueKey('tool-model')), matching: find.textContaining('gemini-2.5-flash', findRichText: true)), findsOneWidget);
      expect(find.descendant(of: find.byKey(const ValueKey('tool-thinking')), matching: find.textContaining('思考', findRichText: true)), findsOneWidget);

      final send = find.byKey(const ValueKey('send-button'));
      expect(tester.getSize(send).width, 40);
      expect(tester.getSize(send).height, 40);
      // nothing typed: dim and dead
      expect(tester.widget<Opacity>(find.descendant(of: send, matching: find.byType(Opacity)).first).opacity, .45);
      await tester.enterText(find.byKey(const ValueKey('message-input')), 'こんにちは');
      await tester.pump();
      expect(tester.widget<Opacity>(find.descendant(of: send, matching: find.byType(Opacity)).first).opacity, 1);

      await _open(tester, const Size(390, 844));
      expect(tester.getSize(find.byKey(const ValueKey('send-button'))).width, 48);
      for (final key in ['tool-attach', 'tool-model', 'tool-thinking', 'tool-search', 'tool-split']) {
        expect(tester.getSize(find.byKey(ValueKey(key))).height, greaterThanOrEqualTo(48), reason: '$key is a touch target on a phone (48 dp)');
        expect(tester.getSize(find.byKey(ValueKey(key))).width, greaterThanOrEqualTo(48), reason: '$key is a touch target on a phone (48 dp)');
      }
    });

    testWidgets('COMP-043 COMP-044 検索 and 分担 are switches: lit when on, and each keeps its job', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      final before = app.settings.value.searchEnabled;
      await tester.tap(find.byKey(const ValueKey('tool-search')));
      await tester.pump();
      expect(app.settings.value.searchEnabled, !before);
      await tester.tap(find.byKey(const ValueKey('tool-search')));
      await tester.pump();
      expect(app.settings.value.searchEnabled, before);
      await tester.pump(const Duration(seconds: 3));

      await tester.tap(find.byKey(const ValueKey('tool-split')));
      await tester.pumpAndSettle();
      expect(app.settings.value.codingPlanEnabled, isTrue);
      await tester.pump(const Duration(seconds: 3));
    });

    testWidgets('COMP-029 モデル opens the picker of this conversation (the models page while no provider is saved)', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      await tester.tap(find.byKey(const ValueKey('tool-model')));
      await tester.pumpAndSettle();
      expect(app.page, AppPage.models, reason: 'no provider yet: the way to add one');

      app.goTo(AppPage.chat);
      await app.providers.save(_gem);
      await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('tool-model')));
      await tester.pumpAndSettle();
      expect(find.text('この会話のモデル'), findsOneWidget);
    });

    testWidgets('COMP-031 思考 opens the slider and 詳細 under it; the slider closes with another tap', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      expect(find.byKey(const ValueKey('thinking-panel')), findsNothing);
      await tester.tap(find.byKey(const ValueKey('tool-thinking')));
      await tester.pump();
      expect(find.byKey(const ValueKey('thinking-panel')), findsOneWidget);
      expect(find.byType(Slider), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('tool-thinking-detail')));
      await tester.pumpAndSettle();
      expect(find.text('思考'), findsWidgets);
      expect(app.settings.value.thinking, isTrue);
      await tester.tapAt(const Offset(10, 10));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('tool-thinking')));
      await tester.pump();
      expect(find.byKey(const ValueKey('thinking-panel')), findsNothing);
    });

    testWidgets('COMP-011 focus: the border turns to the focus colour with a ring', (tester) async {
      await _open(tester, const Size(1280, 800));
      BoxDecoration decoration() => tester.widget<Container>(find.byKey(const ValueKey('composer'))).decoration! as BoxDecoration;
      expect((decoration().border! as Border).top.color, ArceColors.dark.composerBorder);
      await tester.tap(find.byKey(const ValueKey('message-input')));
      await tester.pump();
      expect((decoration().border! as Border).top.color, ArceColors.dark.focus);
      expect(decoration().boxShadow!.any((s) => s.spreadRadius == 3), isTrue, reason: 'the 3 px ring');
    });
  });

  group('messages', () {
    testWidgets('CHAT-004 the user message is a full pill at the right, at most 86 % of the column; the reply keeps its look', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      app.chat.restore(ConversationSnapshot(
        messages: [UiMessage(id: 0, role: Role.user, text: 'あ' * 200), const UiMessage(id: 1, role: Role.assistant, text: 'こたえ')],
        history: const [],
        nextId: 2,
      ));
      await tester.pump();
      final bubble = find.ancestor(of: find.text('あ' * 200), matching: find.byType(Container)).first;
      final decoration = tester.widget<Container>(bubble).decoration! as BoxDecoration;
      expect(decoration.borderRadius, BorderRadius.circular(50));
      final width = tester.getSize(bubble).width;
      expect(width, lessThanOrEqualTo(820 * .86));
      expect(tester.getRect(bubble).right, greaterThan(820 + 230 - 40), reason: 'at the right of the column');
    });

    testWidgets('CHAT-005 the light theme keeps its own bubble colour (also a pill)', (tester) async {
      final app = await _open(tester, const Size(1280, 800), dark: false);
      app.chat.restore(const ConversationSnapshot(messages: [UiMessage(id: 0, role: Role.user, text: 'こんにちは')], history: [], nextId: 1));
      await tester.pump();
      final bubble = find.ancestor(of: find.text('こんにちは'), matching: find.byType(Container)).first;
      final decoration = tester.widget<Container>(bubble).decoration! as BoxDecoration;
      expect(decoration.color, ArceColors.light.userBubble);
      expect(decoration.borderRadius, BorderRadius.circular(50));
    });
  });

  group('the menu bar at the bottom', () {
    testWidgets('NAV-005 four items, an icon over its name, in this order; each opens its page and the open one is lit', (tester) async {
      final app = await _open(tester, const Size(1280, 800));
      const items = [('nav-chat', 'チャット', AppPage.chat), ('nav-models', 'モデル', AppPage.models), ('nav-artifacts', '生成物', AppPage.artifacts), ('nav-settings', '設定', AppPage.settings)];
      final bar = find.byKey(const ValueKey('bottom-nav'));
      expect(tester.getBottomLeft(bar).dy, 800, reason: 'at the bottom of the window');
      double? lastX;
      for (final (key, label, _) in items) {
        final item = find.byKey(ValueKey(key));
        expect(find.descendant(of: item, matching: find.text(label)), findsOneWidget, reason: key);
        expect(find.descendant(of: item, matching: find.byType(ArceIcon)), findsOneWidget, reason: key);
        expect(tester.getSize(item).height, greaterThanOrEqualTo(48), reason: key);
        final x = tester.getCenter(item).dx;
        if (lastX != null) expect(x, greaterThan(lastX), reason: key);
        lastX = x;
      }
      for (final (key, label, page) in items) {
        await tester.tap(find.byKey(ValueKey(key)));
        await tester.pumpAndSettle();
        expect(app.page, page, reason: key);
        final text = tester.widget<Text>(find.descendant(of: find.byKey(ValueKey(key)), matching: find.text(label)));
        expect(text.style?.color, ArceColors.dark.ink, reason: '$key is lit while its page is open');
        for (final (other, otherLabel, _) in items.where((e) => e.$1 != key)) {
          final t = tester.widget<Text>(find.descendant(of: find.byKey(ValueKey(other)), matching: find.text(otherLabel)));
          expect(t.style?.color, ArceColors.dark.muted, reason: '$other is not lit');
        }
      }
    });

    testWidgets('NAV-008 phone: the bar is there and 設定 opens the settings sheet', (tester) async {
      final app = await _open(tester, const Size(390, 844));
      expect(find.byKey(const ValueKey('bottom-nav')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('nav-settings')));
      await tester.pumpAndSettle();
      expect(app.page, AppPage.chat, reason: 'the sheet opens over the chat');
      expect(find.byType(BottomSheet), findsOneWidget);
    });
  });

  group('the settings sheet (phone)', () {
    testWidgets('NAV-023 SET-012 the dark-mode switch in the sheet changes the theme', (tester) async {
      final app = await _open(tester, const Size(390, 844));
      await tester.tap(find.byKey(const ValueKey('nav-settings')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('dark-mode-switch')));
      await tester.pumpAndSettle();
      expect(app.settings.value.theme, ThemeMode.light);
    });
  });

  group('colours', () {
    double luminance(Color c) => c.computeLuminance();
    double contrast(Color a, Color b) {
      final hi = luminance(a) > luminance(b) ? a : b;
      final lo = hi == a ? b : a;
      return (luminance(hi) + .05) / (luminance(lo) + .05);
    }

    test('both themes: the tools, the token line, the hints and the drawer text read on their surfaces (4.5:1)', () {
      for (final (name, c) in [('dark', ArceColors.dark), ('light', ArceColors.light)]) {
        for (final surface in [c.composerTop, c.composerBottom]) {
          expect(contrast(c.muted, surface), greaterThanOrEqualTo(4.5), reason: '$name muted on the composer');
          expect(contrast(c.toggleOn, surface), greaterThanOrEqualTo(4.5), reason: '$name toggleOn on the composer');
          expect(contrast(c.faint, surface), greaterThanOrEqualTo(4.5), reason: '$name faint on the composer');
        }
        expect(contrast(c.faint, c.bg), greaterThanOrEqualTo(4.5), reason: '$name the token line');
        expect(contrast(c.ink, c.control), greaterThanOrEqualTo(4.5), reason: '$name the header buttons');
        expect(contrast(c.accent, c.sheet), greaterThanOrEqualTo(4.5), reason: '$name the title of the drawer');
        expect(contrast(c.ink, c.selected), greaterThanOrEqualTo(4.5), reason: '$name the lit row');
        expect(contrast(c.muted, c.selected), greaterThanOrEqualTo(4.5), reason: '$name its time');
        expect(contrast(c.muted, c.field), greaterThanOrEqualTo(4.5), reason: '$name the search hint');
        expect(contrast(c.red, c.sheet), greaterThanOrEqualTo(4.5), reason: '$name 消去 on a row');
      }
    });
  });
}
