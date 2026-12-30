import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/ai/thinking_config.dart';
import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/engine.dart';
import 'package:arce_ai/core/hub_ranking.dart';
import 'package:arce_ai/core/releases.dart';
import 'package:arce_ai/core/search.dart';
import 'package:arce_ai/core/reply_event.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/services/reply_notifier.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai/services/update_service.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/ui/chat_widgets.dart' show PromptTokenLine;
import 'package:arce_ai/ui/arce_text_field.dart';
import 'package:arce_ai/ui/provider_widgets.dart';
import 'package:arce_ai/ui/settings_index.dart' show settingsPageTitles;
import 'package:arce_ai/ui/settings_pages.dart' show settingsPages;
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:arce_ai/ui/shell_parts.dart' show AinumLogo;
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/thinking_sheet.dart';
import 'package:arce_ai/ui/widgets.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/testing.dart';
import 'package:http/http.dart' as http;
import 'package:shared_preferences/shared_preferences.dart';

Future<AppController> makeApp(WidgetTester tester, {http.Client? reportClient, ReplyNotifier? notifier, Directory? workspace}) async {
  SharedPreferences.setMockInitialValues({
    // no network in tests: skip the automatic update check and the models.dev catalog
    'settings.v1': '{"autoUpdateCheck":false,"autoCheckSelectedModel":false,"thinkingCatalogOnline":false,"hubRankingOnline":false}',
  });
  late AppController app;
  late Directory dir;
  await tester.runAsync(() async {
    dir = await Directory.systemTemp.createTemp('arce_ui_test');
    final settings = await SettingsStore.load();
    app = await AppController.create(
      supportDirectory: dir,
      updateService: UpdateService(settings, currentVersion: const Version(0, 4, 0)),
      reportClient: reportClient,
      notifier: notifier,
      workspaceDirectory: workspace,
    );
  });
  addTearDown(() async {
    // Close the database before removing the folder: Windows will not delete a file that is still
    // open (Linux allows it), which is why only the Windows runner failed these three tests.
    app.history.close();
    try {
      await dir.delete(recursive: true);
    } on FileSystemException {
      // a handle can outlive close() for a moment; the system cleans the temp folder
    }
  });
  return app;
}

void setSize(WidgetTester tester, Size size) {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
}

void main() {
  // which 詳細 is open is remembered for the run; every test starts closed
  setUp(ArceDisclosure.memory.clear);

  testWidgets('CHAT-001 COMP-004 NAV-001 NAV-021 phone layout: welcome screen, a header with 履歴 and 設定 only, and a demo reply', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    expect(find.byKey(const ValueKey('welcome')), findsOneWidget);
    expect(find.text('AInum'), findsWidgets);
    expect(find.textContaining('OpenAI 互換の API につないで使います'), findsNothing, reason: 'the welcome screen has no description line');
    expect(find.byType(AinumLogo), findsOneWidget);
    expect(find.byKey(const ValueKey('header-menu')), findsOneWidget);
    expect(find.byKey(const ValueKey('nav-settings')), findsOneWidget);
    expect(find.byKey(const ValueKey('header-clear')), findsNothing, reason: '消去 is on the rows of the history, not in the header');
    for (final key in ['nav-chat', 'nav-models', 'nav-artifacts', 'nav-settings']) {
      expect(find.byKey(ValueKey(key)), findsOneWidget, reason: 'the menu bar at the bottom has $key');
    }
    expect(find.text('ダークモード'), findsNothing, reason: 'no sidebar on a phone');

    await tester.enterText(find.byType(TextField), 'こんにちは');
    await tester.pump();
    await tester.tap(find.byTooltip('送信'));
    await tester.pump();
    // the demo engine streams a few characters at a time
    for (var i = 0; i < 60; i++) {
      await tester.pump(const Duration(milliseconds: 50));
    }
    expect(find.textContaining('受け取りました', findRichText: true), findsWidgets);
    expect(app.chat.state.messages.length, 2);
    expect(find.text('こんにちは'), findsWidgets);
  });

  testWidgets('NAV-008 NAV-009 SET-010 UPD-015 phone: 設定 opens a sheet with the seven pages of 詳細設定 (same names, same order), and each opens its page', (tester) async {
    setSize(tester, const Size(411, 900));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    expect(find.byKey(const ValueKey('settings-sheet')), findsNothing);
    await tester.tap(find.byKey(const ValueKey('nav-settings')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('settings-sheet')), findsOneWidget);
    expect(app.page, AppPage.chat, reason: 'the sheet is in front of the chat; nothing is opened yet');

    final items = find.byWidgetPredicate((w) => w.key is ValueKey<String> && (w.key! as ValueKey<String>).value.startsWith('settings-sheet-'));
    expect(items, findsNWidgets(settingsPages.length), reason: 'every page, none missing, none extra');
    expect(settingsPages, hasLength(7));
    final shown = [for (final e in items.evaluate()) (e.widget.key! as ValueKey<String>).value.substring('settings-sheet-'.length)];
    expect(shown, [for (final g in settingsPages) g.id], reason: 'the order of the settings screen');
    for (final g in settingsPages) {
      final row = find.byKey(ValueKey('settings-sheet-${g.id}'));
      expect(find.descendant(of: row, matching: find.text(g.title)), findsOneWidget);
      expect(find.descendant(of: row, matching: find.text(g.hint)), findsOneWidget, reason: 'a line about what is in it');
      expect(tester.getSize(row).height, greaterThanOrEqualTo(56), reason: 'a touch target');
      expect(g.title, settingsPageTitles[g.id], reason: 'the index and the page list say the same names');
    }
    expect(find.text('ダークモード'), findsOneWidget, reason: 'the switch is in the sheet');
    expect(find.textContaining('AInum v'), findsOneWidget);

    // 閉じる closes it
    await tester.tap(find.text('閉じる'));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('settings-sheet')), findsNothing);

    for (final page in [settingsPages[0], settingsPages[1], settingsPages[2], settingsPages[4], settingsPages[6]]) {
      await tester.tap(find.byKey(const ValueKey('nav-settings')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(ValueKey('settings-sheet-${page.id}')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('settings-sheet')), findsNothing, reason: 'picking a row closes the sheet');
      expect(app.page, AppPage.settings);
      expect(app.shownSettingsGroup.value, page.section, reason: 'the screen shows the page');
    }
  });

  testWidgets('NAV-010 SET-011 wide: 設定 goes straight to the settings page (no sheet), and チャット comes back', (tester) async {
    setSize(tester, const Size(1280, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    await tester.tap(find.byKey(const ValueKey('nav-settings')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('settings-sheet')), findsNothing);
    expect(app.page, AppPage.settings);
    for (final g in settingsPages) {
      expect(find.byKey(ValueKey('settings-page-${g.id}')), findsOneWidget, reason: 'the list of the seven pages');
    }
    await tester.tap(find.byKey(const ValueKey('nav-chat')));
    await tester.pumpAndSettle();
    expect(app.page, AppPage.chat);
  });

  testWidgets('HIST-008 HIST-038 UPD-015 desktop layout below 1200 dp: one column, no sidebar; the drawer has the dark mode switch, the menu bar the pages', (tester) async {
    setSize(tester, const Size(1000, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    expect(find.text('ダークモード'), findsNothing, reason: 'no sidebar: it is in the drawer');
    expect(find.text('ローカルAIインストール'), findsNothing);
    final dark = find.byKey(const ValueKey('dark-mode-switch'));
    expect(dark, findsNothing);
    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    expect(find.byType(Drawer), findsOneWidget);
    expect(find.text('ダークモード'), findsOneWidget);
    expect(find.descendant(of: find.byType(Drawer), matching: find.text('生成物')), findsNothing, reason: 'the menu bar has it');
    expect(find.textContaining('AInum v0.4.0'), findsOneWidget, reason: 'the version that runs');

    await tester.tap(find.byKey(const ValueKey('drawer-close')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('nav-models')));
    await tester.pumpAndSettle();
    expect(app.page, AppPage.models);
    expect(find.byType(Drawer), findsNothing);
    expect(find.text('このOSでは、モデルを読み込めません'), findsOneWidget);
    expect(find.textContaining('基本モデルをダウンロード'), findsOneWidget, reason: 'a PC downloads models too');
    // every catalog model has a download button that works here (loading stays on Android)
    final downloads = find.widgetWithText(PrimaryButton, 'ダウンロード');
    expect(downloads, findsWidgets);
    expect(tester.widget<PrimaryButton>(downloads.first).onTap, isNotNull);

    await app.settings.update((s) => s.copyWith(theme: ThemeMode.dark));
    await tester.pump(); // builds the frame that starts the theme animation
    await tester.pump(const Duration(milliseconds: 500));
    final context = tester.element(find.byType(Scaffold).first);
    expect(Theme.of(context).brightness, Brightness.dark);
  });

  testWidgets('MODEL-007 models page: the Hub ranking per size, the file that fits picked by itself, the others a tap away', (tester) async {
    setSize(tester, const Size(411, 2400));
    final app = await makeApp(tester);
    final asked = <String>[];
    app.models.hubGet = (url, headers) async {
      asked.add(url);
      if (url.contains('/tree/main')) {
        return jsonEncode([
          {'type': 'file', 'path': 'Qwen3-0.6B-Q4_K_M.gguf', 'size': 1, 'lfs': {'size': 396705472}},
          {'type': 'file', 'path': 'Qwen3-0.6B-Q8_0.gguf', 'size': 1, 'lfs': {'size': 639446688}},
          {'type': 'file', 'path': 'Qwen3-0.6B-BF16.gguf', 'size': 1, 'lfs': {'size': 1198182208}},
        ]);
      }
      if (url.contains('num_parameters=max:1B')) {
        return jsonEncode([
          {'id': 'unsloth/Qwen3-0.6B-GGUF', 'downloads': 361474, 'pipeline_tag': 'text-generation'},
          {'id': 'someone/Qwen3-0.6B-uncensored-GGUF', 'downloads': 999999, 'pipeline_tag': 'text-generation'},
        ]);
      }
      if (url.contains('min:1B,max:5B')) {
        return jsonEncode([
          {'id': 'unsloth/Qwen3.5-4B-GGUF', 'downloads': 1798124, 'pipeline_tag': 'image-text-to-text'},
        ]);
      }
      return '[]';
    };
    await tester.runAsync(app.models.refreshHubRanking);
    expect(asked.where((u) => u.contains('api/models?')), hasLength(4), reason: 'one listing per size');
    expect(app.models.hubRanking[HubSizeRange.upTo1b]!.map((m) => m.repo), ['unsloth/Qwen3-0.6B-GGUF'], reason: 'only the trusted authors');

    // the page reads a repository's files when its card is shown; done here first, outside the fake clock
    await tester.runAsync(() async {
      for (final list in app.models.hubRanking.values) {
        for (final model in list) {
          await app.models.loadHubFiles(model);
        }
      }
    });
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    app.goTo(AppPage.models);
    await tester.pumpAndSettle();

    expect(find.text('モデル一覧（Hugging Face のダウンロード数順）'), findsOneWidget);
    expect(find.textContaining('unsloth · 36.1万 ダウンロード'), findsOneWidget);
    // the file offered is the automatic one (it depends on this machine's memory), never the unquantized BF16
    final small = app.models.hubRanking[HubSizeRange.upTo1b]!.single;
    final auto = app.models.hubFileOf(small)!;
    expect(auto.quant, isNot('BF16'));
    expect(find.text('Qwen3-0.6B ${auto.quant}'), findsOneWidget);
    expect(find.text('組み込みのモデル'), findsOneWidget, reason: 'the built-in list stays, folded');

    final other = auto.quant == 'Q8_0' ? 'Q4_K_M' : 'Q8_0';
    await tester.tap(find.byKey(const ValueKey('hub-files-unsloth/Qwen3-0.6B-GGUF')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(ValueKey('hub-file-Qwen3-0.6B-$other.gguf')));
    await tester.pumpAndSettle();
    expect(find.text('Qwen3-0.6B $other'), findsOneWidget);
    expect(find.widgetWithText(PrimaryButton, 'ダウンロード'), findsWidgets);

    await tester.tap(find.byKey(const ValueKey('hub-range-b1to5')));
    await tester.pumpAndSettle();
    expect(find.textContaining('unsloth · 180万 ダウンロード · 4B'), findsOneWidget);
    expect(find.text('Qwen3-0.6B $other'), findsNothing);

    // kept for the next start
    final prefs = await SharedPreferences.getInstance();
    expect(prefs.getString('hub.ranking.v1'), contains('unsloth/Qwen3.5-4B-GGUF'));
  });

  testWidgets('MODEL-008 models page: with no ranking (offline, or not read yet) the built-in models are listed', (tester) async {
    setSize(tester, const Size(411, 2400));
    final app = await makeApp(tester);
    app.models.hubGet = (url, headers) async => throw const SocketException('offline');
    await tester.runAsync(app.models.refreshHubRanking);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    app.goTo(AppPage.models);
    await tester.pumpAndSettle();
    expect(find.textContaining('Hugging Face から一覧を取れませんでした'), findsOneWidget);
    expect(find.textContaining('まだ一覧がありません'), findsOneWidget);
    expect(find.text(app.models.catalog.first.displayName), findsOneWidget);
    expect(find.text('組み込みのモデル'), findsNothing);
  });

  testWidgets('SET-001 settings page: the seven pages are a list (an icon, the name, what is in it), and nothing else is on the first screen', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.goTo(AppPage.settings);
    await tester.pumpAndSettle();
    expect(find.text('思考の表示'), findsNothing, reason: 'no page is open on the first screen');
    expect(find.byKey(const ValueKey('settings-back')), findsNothing);
    expect(find.byKey(const ValueKey('settings-search')), findsOneWidget);

    final rows = [for (final page in settingsPages) find.byKey(ValueKey('settings-page-${page.id}'))];
    expect(rows, hasLength(7));
    for (final row in rows) {
      expect(row, findsOneWidget);
    }
    // one column, in order, each at least a phone touch target tall
    final lefts = {for (final row in rows) tester.getTopLeft(row).dx.round()};
    expect(lefts, hasLength(1));
    for (var i = 0; i < rows.length; i++) {
      expect(tester.getSize(rows[i]).height, greaterThanOrEqualTo(48));
      if (i > 0) expect(tester.getTopLeft(rows[i]).dy, greaterThan(tester.getTopLeft(rows[i - 1]).dy));
      expect(find.descendant(of: rows[i], matching: find.byType(ArceIcon)), findsWidgets);
      expect(find.descendant(of: rows[i], matching: find.text(settingsPages[i].title)), findsOneWidget);
      expect(find.descendant(of: rows[i], matching: find.text(settingsPages[i].hint)), findsOneWidget);
    }
  });

  testWidgets('SET-002 settings page: the list of pages fits the column at every size and text scale, and every row is a touch target', (tester) async {
    for (final (size, scale) in [(const Size(360, 800), 1.0), (const Size(360, 800), 1.3), (const Size(411, 860), 1.3), (const Size(1280, 800), 1.0)]) {
      setSize(tester, size);
      final app = await makeApp(tester);
      await app.settings.update((s) => s.copyWith(fontScale: scale));
      await tester.pumpWidget(ArceApp(app: app));
      await tester.pump();
      app.goTo(AppPage.settings);
      await tester.pumpAndSettle();
      for (final page in settingsPages) {
        final row = find.byKey(ValueKey('settings-page-${page.id}'));
        expect(row, findsOneWidget, reason: '${page.id} at $size x$scale');
        final rect = tester.getRect(row);
        expect(rect.height, greaterThanOrEqualTo(48), reason: '${page.id} at $size x$scale');
        expect(rect.right, lessThanOrEqualTo(size.width), reason: '${page.id}: nothing sticks out at $size x$scale');
      }
    }
  });

  testWidgets('SET-003 SET-004 settings page: a row moves to the page\'s own screen, which shows only its settings; back returns to the list', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.goTo(AppPage.settings);
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('settings-page-look')));
    // the thinking icons of the page animate for ever: a frame is enough
    await tester.pump(const Duration(milliseconds: 300));
    expect(find.text('思考の表示'), findsOneWidget);
    expect(find.text('テーマ'), findsOneWidget);
    expect(find.text('HyperLoad'), findsNothing, reason: 'the models are on their own page');
    expect(find.text('口調'), findsNothing, reason: 'the answer settings are on the chat page');
    expect(find.byKey(const ValueKey('settings-back')), findsOneWidget);
    expect(find.byKey(const ValueKey('settings-page-models')), findsNothing, reason: 'the list is not on a page\'s screen');

    await tester.tap(find.byKey(const ValueKey('settings-back')));
    await tester.pumpAndSettle();
    expect(find.text('思考の表示'), findsNothing);
    expect(find.byKey(const ValueKey('settings-page-models')), findsOneWidget);

    // another page, and a switch inside it changes the settings
    await tester.tap(find.byKey(const ValueKey('settings-page-chat')));
    await tester.pumpAndSettle();
    expect(find.text('口調'), findsOneWidget);
    expect(find.text('分担モード'), findsWidgets);
    expect(find.text('思考の表示'), findsNothing);
    expect(app.settings.value.autoTitle, isTrue);
    await app.settings.update((s) => s.copyWith(autoTitle: false));
    await tester.pump();
    expect(app.settings.value.autoTitle, isFalse);
  });

  testWidgets('SET-014 SET-015 SET-016 SET-017 SET-018 SET-022 settings page: the search field lists the matching rows of every page; a result opens its page; clearing brings the list back; nothing scrolls', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.goTo(AppPage.settings);
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('settings-search')), findsOneWidget);
    expect(find.byKey(const ValueKey('settings-page-models')), findsOneWidget);

    await tester.enterText(find.byKey(const ValueKey('settings-search')), 'トークン');
    await tester.pump();
    expect(find.byKey(const ValueKey('settings-page-models')), findsNothing, reason: 'the results take the place of the list');
    expect(find.byKey(const ValueKey('settings-hit-0')), findsOneWidget);

    // a word that matches nothing
    await tester.enterText(find.byKey(const ValueKey('settings-search')), 'zzzzqqqq');
    await tester.pump();
    expect(find.textContaining('見つかりませんでした'), findsOneWidget);

    // full-width letters still find it; a result opens the screen of its page, with its breadcrumb shown in the result
    await tester.enterText(find.byKey(const ValueKey('settings-search')), 'ｔｉｍｅｏｕｔ');
    await tester.pump();
    expect(find.byKey(const ValueKey('settings-hit-0')), findsOneWidget);
    expect(find.textContaining(' › '), findsWidgets, reason: 'each result says where it is: page › group');
    final scroll = tester.state<ScrollableState>(find.byType(Scrollable).first).position.pixels;
    await tester.tap(find.byKey(const ValueKey('settings-hit-0')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('settings-back')), findsOneWidget, reason: 'a page\'s screen is open');
    expect(tester.widget<ArceTextField>(find.byKey(const ValueKey('settings-search'))).controller.text, isEmpty, reason: 'the field is emptied when a result is opened');
    expect(tester.state<ScrollableState>(find.byType(Scrollable).first).position.pixels, scroll, reason: 'opening a result does not leave the page scrolled somewhere else');

    // back: the list is there
    await tester.tap(find.byKey(const ValueKey('settings-back')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('settings-page-models')), findsOneWidget);

    // the clear button
    await tester.enterText(find.byKey(const ValueKey('settings-search')), '通知');
    await tester.pump();
    expect(find.byKey(const ValueKey('settings-page-models')), findsNothing);
    await tester.tap(find.byTooltip('検索をやめる'));
    await tester.pump();
    expect(find.byKey(const ValueKey('settings-page-models')), findsOneWidget);
  });

  testWidgets('SET-005 SET-006 settings page: the system\'s back returns from a page to the list, and the screen keeps its place in the app', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.goTo(AppPage.settings);
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('settings-page-data')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('settings-back')), findsOneWidget);

    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('settings-back')), findsNothing, reason: 'back went to the list');
    expect(find.byKey(const ValueKey('settings-page-data')), findsOneWidget);
    expect(app.page, AppPage.settings, reason: 'it did not leave the settings');

    // going to another page and back shows the list again, not the page that was last open
    await tester.tap(find.byKey(const ValueKey('settings-page-data')));
    await tester.pumpAndSettle();
    app.goTo(AppPage.chat);
    await tester.pumpAndSettle();
    app.goTo(AppPage.settings);
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('settings-page-data')), findsOneWidget);
  });

  testWidgets('SET-007 settings page: opening a page does not scroll anything, and the page starts at its top', (tester) async {
    // a short window, so that the list is taller than the screen
    setSize(tester, const Size(411, 520));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.goTo(AppPage.settings);
    await tester.pumpAndSettle();
    final scrollable = find.byType(Scrollable).first;
    ScrollPosition position() => tester.state<ScrollableState>(scrollable).position;
    expect(position().pixels, 0);

    // scroll the list down by hand, then press a row that is on the screen
    await tester.drag(scrollable, const Offset(0, -120));
    await tester.pumpAndSettle();
    final data = find.byKey(const ValueKey('settings-page-data'));
    await tester.ensureVisible(data);
    await tester.pumpAndSettle();
    await tester.tap(data);
    await tester.pumpAndSettle();
    // the page's screen is a new one: it starts at the top, and nothing moved to follow the press
    expect(position().pixels, 0);
    expect(find.byKey(const ValueKey('settings-back')), findsOneWidget);
    expect(tester.getTopLeft(find.byKey(const ValueKey('settings-back'))).dy, lessThan(140), reason: 'the header is at the top of the screen');
  });

  testWidgets('SET-008 settings page: openSettings (the sidebar, the banner, the 分担 button) opens that page directly, also from another page', (tester) async {
    setSize(tester, const Size(1280, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(app.page, AppPage.chat);

    app.openSettings(SettingsSection.online);
    await tester.pumpAndSettle();
    expect(app.page, AppPage.settings);
    expect(find.text('追加プロンプト'), findsNothing, reason: 'the extra prompt is behind the 詳細 of the online models');
    expect(find.text('共通の最大トークン'), findsNothing);
    expect(find.text('応答の待ち時間'), findsOneWidget, reason: 'the online models\' basic rows are shown');
    expect(find.text('top_k'), findsNothing, reason: 'top_k is a device model setting');
    expect(find.byKey(const ValueKey('settings-back')), findsOneWidget);
    expect(find.byKey(const ValueKey('settings-page-models')), findsNothing);

    // asked for again while the page is open: it moves to that group
    app.openSettings(SettingsSection.local);
    await tester.pumpAndSettle();
    expect(find.text('コンテキスト長'), findsOneWidget);
    expect(find.text('応答の待ち時間'), findsNothing, reason: 'the online models\' pane is gone');
    expect(app.settingsSection.value, isNull, reason: 'the request was taken');
  });

  testWidgets('SET-092 settings page: every name under the thinking icons stays on one line in its tile', (tester) async {
    setSize(tester, const Size(1280, 1400));
    final app = await makeApp(tester);
    // a larger text, as on a phone set to it
    await app.settings.update((s) => s.copyWith(fontScale: 1.5));
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    app.openSettings(SettingsSection.display);
    // the icons move all the time, so the screen never settles
    for (var i = 0; i < 10; i++) {
      await tester.pump(const Duration(milliseconds: 200));
    }
    double? line;
    for (final name in ['ロゴ', '基本', 'リング', 'パルス', 'ドット', 'ローテーション']) {
      final label = find.text(name).last;
      await tester.ensureVisible(label);
      await tester.pump(const Duration(milliseconds: 300));
      final height = tester.getSize(label).height;
      line ??= height;
      expect(height, lessThanOrEqualTo(line), reason: '$name is one line, no taller than ロゴ');
    }
  });

  testWidgets('MODEL-034 settings page: the KV cache file settings appear once the switch is on', (tester) async {
    setSize(tester, const Size(411, 1400));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.openSettings(SettingsSection.local);
    await tester.pumpAndSettle();
    expect(find.text('キャッシュ保存'), findsNothing, reason: 'it is behind the 詳細');
    await tester.tap(find.byKey(const ValueKey('disclosure-models.local')));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('キャッシュ保存'));
    expect(find.text('キャッシュ保存'), findsOneWidget);
    expect(find.text('保存の上限'), findsNothing, reason: 'hidden while it is off');

    await app.settings.update((s) => s.copyWith(kvSnapshotEnabled: true));
    await tester.pumpAndSettle();
    expect(find.text('保存の上限'), findsOneWidget);
    expect(find.text('保存する最小の長さ'), findsOneWidget);
    expect(find.text('この端末（OS）では保存できません'), findsOneWidget, reason: 'there is no device engine in a test');
  });

  testWidgets('MODEL-031 settings page: the online models have the lookup switches, and a 256K length can be typed', (tester) async {
    setSize(tester, const Size(411, 1400));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.openSettings(SettingsSection.online);
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('disclosure-models.common')));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('上限を自動で調べる'));
    expect(find.text('上限を自動で調べる'), findsOneWidget);
    expect(find.text('Hugging Face も使う'), findsOneWidget);

    await tester.enterText(find.byKey(const ValueKey('field-onlineMaxTokens')), '262144');
    await tester.pump();
    expect(app.settings.value.onlineMaxTokens, 262144, reason: 'the old 32768 ceiling is gone');
  });

  testWidgets('MODEL-072 model editor: limits, the maker\'s note and a thinking format can be set and saved', (tester) async {
    setSize(tester, const Size(500, 2600));
    final app = await makeApp(tester);
    const config = ProviderConfig(
      id: 'host',
      label: 'ホスト',
      baseUrl: 'https://host.example/v1',
      models: [ModelConfig(id: 'zai-org/GLM-5.3', name: 'GLM')],
    );
    await app.providers.save(config);

    await tester.pumpWidget(
      MaterialApp(
        theme: buildTheme(Brightness.light),
        home: Scaffold(
          body: Builder(
            builder: (context) => TextButton(
              onPressed: () => showModalBottomSheet<void>(
                context: context,
                isScrollControlled: true,
                builder: (_) => ModelEditor(app: app, provider: config, model: config.models.single),
              ),
              child: const Text('開く'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('開く'));
    await tester.pumpAndSettle();

    // the maker's recommendation is shown, and the empty fields show what applies
    expect(find.textContaining('GLM-5 の推奨（公式モデルカード）'), findsOneWidget);
    expect(find.textContaining('GLM-5.3（公式モデルカード）：reasoning_effort'), findsOneWidget);
    expect(find.text('送らない（提供元の既定）'), findsWidgets);
    expect(find.text('clear_thinking（GLM）'), findsNothing, reason: 'no format chosen yet');

    // the guess is shown before it is chosen
    expect(find.byKey(const ValueKey('model-thinking-guess')), findsOneWidget);
    await tester.tap(find.text('推定した送り方を入れる'));
    await tester.pumpAndSettle();
    expect(find.textContaining('を選びました'), findsOneWidget);
    expect(find.text('clear_thinking（GLM）'), findsOneWidget);
    expect(find.text('true（過去の思考を捨てる・チャット向け）'), findsWidgets, reason: 'the GLM-5.3 card says to pass true for chat');

    // tools and earlier thinking: the defaults are shown, and a choice is kept
    expect(find.text('自動（提供元がツールに対応していれば function calling）'), findsOneWidget);
    expect(find.text('自動（DeepSeek・GLM で、ツールが function calling のとき返す）'), findsOneWidget);
    await tester.ensureVisible(find.text('自動（提供元がツールに対応していれば function calling）'));
    await tester.tap(find.text('自動（提供元がツールに対応していれば function calling）'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('テキスト形式（<tool_call> を本文に書く。Qwen 形式）').last);
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('自動（DeepSeek・GLM で、ツールが function calling のとき返す）'));
    await tester.tap(find.text('自動（DeepSeek・GLM で、ツールが function calling のとき返す）'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('返さない（答えだけを履歴に残す）').last);
    await tester.pumpAndSettle();

    // the empty context field shows the maker's 1M as its placeholder
    await tester.enterText(find.widgetWithText(TextField, '1048576'), '900000');
    await tester.enterText(find.widgetWithText(TextField, '例: 65536'), '131072');
    await tester.ensureVisible(find.text('保存'));
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 3)); // the toast's timer

    final saved = app.providers.byId('host')!.models.single;
    expect(saved.thinking.format, ThinkingFormat.chatTemplate, reason: 'a Hugging Face name is served by a vLLM-like host');
    expect(saved.thinking.clearThinking, isTrue);
    expect(saved.thinking.manual, isTrue, reason: 'chosen, so it is not guessed again');
    expect(saved.contextTokens, 900000);
    expect(saved.maxOutputTokens, 131072);
    expect(saved.toolStyle, ToolStyle.text);
    expect(saved.thinking.replay, ReasoningReplay.never);
  });

  testWidgets('COMP-032 chat: the thinking menu chooses how an online model thinks, and says when nothing is sent', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await app.providers.save(const ProviderConfig(
      id: 'host',
      label: 'ホスト',
      baseUrl: 'https://host.example/v1',
      models: [ModelConfig(id: 'deepseek-v4-flash', name: 'ds')],
    ));
    await app.providers.setActiveModel('host', app.providers.byId('host')!.models.first.id);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(app.engine.isCloud, isTrue);

    // 思考 opens the slider under the tools; 詳細 of it opens the menu
    await tester.tap(find.byKey(const ValueKey('tool-thinking')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('tool-thinking-detail')));
    await tester.pumpAndSettle();
    // the name says DeepSeek: the way is guessed, said so, and the effort words of that way are offered
    expect(find.byKey(const ValueKey('thinking-guess-line')), findsOneWidget);
    expect(find.textContaining('モデル名から'), findsOneWidget);
    expect(find.text('最大'), findsOneWidget);
    ThinkingConfig stored() => app.providers.byId('host')!.models.single.thinking;
    expect(stored().format, ThinkingFormat.none, reason: 'a guess is not saved');
    expect(app.providers.buildActive()!.modelConfig!.thinking.format, ThinkingFormat.deepseekApi, reason: 'but it is sent');

    // choosing the way by hand keeps it
    await tester.tap(find.text('DeepSeek API'));
    await tester.pumpAndSettle();
    expect((stored().format, stored().manual), (ThinkingFormat.deepseekApi, true));

    await tester.tap(find.text('高'));
    await tester.pumpAndSettle();
    expect(stored().mode, ThinkingMode.on);
    expect(stored().effort, 'high');

    await tester.tap(find.text('オフ'));
    await tester.pumpAndSettle();
    expect(stored().mode, ThinkingMode.off);

    await tester.tap(find.text('自動'));
    await tester.pumpAndSettle();
    expect(stored().mode, ThinkingMode.auto);
    expect(stored().effort, isEmpty);
  });

  testWidgets('COMP-033 chat: the thinking menu of the device model has the switch and the speed slider', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(app.engine.isCloud, isFalse);

    await tester.tap(find.byKey(const ValueKey('tool-thinking')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('tool-thinking-detail')));
    await tester.pumpAndSettle();
    // one in the menu, and the chat's own under the button (the same setting)
    expect(find.byType(Slider), findsNWidgets(2));
    expect(find.descendant(of: find.byType(ThinkingSheet), matching: find.byType(Slider)), findsOneWidget);
    expect(app.settings.value.thinkingExpanded, isTrue);
    await tester.tap(find.byType(ArceSwitch).last, warnIfMissed: false);
    await tester.pumpAndSettle();
    expect(app.settings.value.thinkingExpanded, isFalse);
  });

  testWidgets('settings page: coding mode asks for both models before it can work', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.openSettings(SettingsSection.providers);
    await tester.pumpAndSettle();
    expect(find.text('plan は会話と同じ'), findsOneWidget);
    expect(find.text('plan のモデル'), findsNothing, reason: 'the planner follows the model in use, so there is nothing to choose');
    expect(find.text('coding のモデル'), findsOneWidget);
    expect(find.text('coding を追加'), findsOneWidget);
    expect(find.textContaining('coding のモデルを 1 つ以上選ぶと'), findsNothing, reason: 'no warning while the mode is off');

    await app.settings.update((s) => s.copyWith(codingPlanEnabled: true));
    await tester.pumpAndSettle();
    expect(find.textContaining('coding のモデルを 1 つ以上選ぶと'), findsOneWidget);
    expect(app.settings.value.coding.isReady, isFalse);

    await app.settings.update((s) => s.copyWith(developerModel: 'local|'));
    await tester.pumpAndSettle();
    expect(app.settings.value.coding.isReady, isTrue, reason: 'the planner is the model in use: only a developer is needed');
    expect(find.textContaining('coding のモデルを 1 つ以上選ぶと'), findsNothing);
    expect(find.textContaining('まだ読み込まれていません'), findsOneWidget, reason: 'the device model is not loaded in a test');

    // fixing the planner shows its field, and asks for one
    await app.settings.update((s) => s.copyWith(codingPlannerFollows: false));
    await tester.pumpAndSettle();
    expect(find.text('plan のモデル'), findsOneWidget);
    expect(find.textContaining('plan のモデルを選ぶか'), findsOneWidget);
    await app.settings.update((s) => s.copyWith(plannerModel: 'openai|gpt-4o'));
    await tester.pumpAndSettle();
    expect(app.settings.value.coding.isReady, isTrue);
  });

  testWidgets('coding mode: the planner is the model in use, so switching the model in the chat changes it too; a fixed planner stays', (tester) async {
    final app = await makeApp(tester);
    for (final id in ['p1', 'p2']) {
      await app.providers.save(ProviderConfig(id: id, label: id, baseUrl: 'https://example.com/v1', models: [ModelConfig(id: 'm', name: 'm')]));
    }
    GenerateRequest request(String agent) => GenerateRequest(
          prompt: 'x',
          toolCallSchema: null,
          thinking: false,
          maxTokens: 10,
          sampling: SamplingParams.qwen3NonThinking,
          agentId: agent,
        );
    await app.settings.update((s) => s.copyWith(codingPlanEnabled: true, developerModel: 'p2|m', plannerModel: 'p1|m'));
    expect(app.engine.planner!(request('coding')), isNull, reason: 'it follows the model in use: no separate engine answers');

    await app.settings.update((s) => s.copyWith(codingPlannerFollows: false));
    expect(app.engine.planner!(request('coding')), isNotNull, reason: 'a fixed planner answers the coding agent');
    expect(app.engine.planner!(request('general')), isNull, reason: 'only the coding agent hands work over');

    await app.settings.update((s) => s.copyWith(codingPlannerFollows: true, plannerModel: ''));
    expect(app.engine.planner!(request('coding')), isNull);
  });

  testWidgets('COMP-044 chat: the 分担 button turns the coding mode on and goes to its settings when it is not ready', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    expect(app.settings.value.codingPlanEnabled, isFalse);
    await tester.tap(find.text('分担'));
    await tester.pumpAndSettle();
    expect(app.settings.value.codingPlanEnabled, isTrue);
    expect(app.page, AppPage.settings, reason: 'it cannot work yet, so the settings open');
    expect(find.text('coding のモデル'), findsOneWidget);
    await tester.pump(const Duration(seconds: 3)); // the toast's timer
  });

  testWidgets('SET-030 SET-033 SET-035 SET-036 SET-037 SET-039 SET-040 SET-103 settings page: the limits are in groups behind 詳細, and a number is typed freely with guide chips under it', (tester) async {
    setSize(tester, const Size(411, 1000));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.openSettings(SettingsSection.limits);
    await tester.pumpAndSettle();
    expect(find.text('添付の数'), findsNothing, reason: 'every group is closed until it is opened');
    await tester.ensureVisible(find.byKey(const ValueKey('disclosure-adv.limits.attach')));
    await tester.tap(find.byKey(const ValueKey('disclosure-adv.limits.attach')));
    await tester.pumpAndSettle();
    expect(find.text('添付の数'), findsOneWidget);
    expect(find.text('検索結果の件数'), findsNothing, reason: 'it is on the chat page, with the search');
    expect(find.text('応答の待ち時間'), findsNothing, reason: 'the online models\' wait is on the models page');

    // a number is typed freely; the guide values are chips under it, with a line that names their range
    expect(app.settings.value.attachMaxFiles, 5);
    final guide = find.byKey(const ValueKey('guide-attachMaxFiles'));
    expect(find.descendant(of: guide, matching: find.text('目安 1〜20')), findsOneWidget);
    await tester.enterText(find.byKey(const ValueKey('field-attachMaxFiles')), '7');
    await tester.pump();
    expect(app.settings.value.attachMaxFiles, 7, reason: 'a value that is not a guide value is kept');
    await tester.enterText(find.byKey(const ValueKey('field-attachMaxFiles')), '40');
    await tester.pump();
    expect(app.settings.value.attachMaxFiles, 40, reason: 'outside the guide is kept too');
    expect(find.descendant(of: guide, matching: find.text('目安 1〜20（いまは目安の外）')), findsOneWidget);
    await tester.enterText(find.byKey(const ValueKey('field-attachMaxFiles')), '-3');
    await tester.pump();
    expect(app.settings.value.attachMaxFiles, 1, reason: 'only a value that breaks something is corrected (0 files is not one of the guide values)');
    await tester.tap(find.descendant(of: guide, matching: find.byKey(const ValueKey('chip-10'))));
    await tester.pump();
    expect(app.settings.value.attachMaxFiles, 10, reason: 'a chip puts its value in');
    // and it is marked as changed, with a way back
    final row = find.ancestor(of: find.text('添付の数'), matching: find.byType(SettingsRowFrame));
    expect(find.descendant(of: row, matching: find.byKey(const ValueKey('modified-dot'))), findsOneWidget);
    await tester.tap(find.descendant(of: row, matching: find.byKey(const ValueKey('row-reset'))));
    await tester.pump();
    expect(app.settings.value.attachMaxFiles, 5);
  });

  testWidgets('settings page: the coding model is picked from a list that writes every name out in full', (tester) async {
    setSize(tester, const Size(411, 1200));
    final app = await makeApp(tester);
    await app.providers.save(
      const ProviderConfig(
        id: 'long',
        label: 'Some Very Long Provider Name',
        baseUrl: 'https://example.com/v1',
        models: [ModelConfig(id: 'vendor/an-extremely-long-model-name-that-no-narrow-field-can-show-v2', name: 'vendor/an-extremely-long-model-name-that-no-narrow-field-can-show-v2')],
      ),
    );
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    // the planner field shows only when the planner is fixed (by default it follows the model in use)
    await app.settings.update((s) => s.copyWith(codingPlannerFollows: false));
    app.openSettings(SettingsSection.providers);
    await tester.pumpAndSettle();
    await tester.tap(find.text('未選択').first);
    await tester.pumpAndSettle();

    // a tree with a search field: type a word of the provider and the model shows, written in full
    const model = 'vendor/an-extremely-long-model-name-that-no-narrow-field-can-show-v2';
    await tester.enterText(find.byType(TextField).last, 'long extremely');
    await tester.pumpAndSettle();
    // (the provider's tile behind the sheet also names its model, on one line)
    final inSheet = find.descendant(of: find.byType(BottomSheet), matching: find.text(model));
    expect(inSheet, findsOneWidget, reason: 'the list shows the whole name, not an ellipsis');
    await tester.tap(inSheet);
    await tester.pumpAndSettle();
    expect(app.settings.value.plannerModel, 'long|$model');
    const full = 'Some Very Long Provider Name · $model';
    expect(find.text(full), findsWidgets, reason: 'the field now shows the choice');
  });

  testWidgets('HIST-028 a chat can be left while it answers: it goes on in the background, is saved, and can be opened again', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    await tester.enterText(find.byType(TextField).first, 'こんにちは');
    await tester.pump();
    await tester.tap(find.byTooltip('送信'));
    await tester.pump(const Duration(milliseconds: 60));
    expect(app.chat.state.isGenerating, isTrue, reason: 'the reply is being written');

    // open a new chat while the first one is still answering: it is not refused any more
    app.newConversation();
    await tester.pump();
    expect(app.chat.state.messages, isEmpty, reason: 'the screen shows the new chat');
    expect(app.chat.state.isGenerating, isFalse);

    // the first chat finishes by itself and is saved
    await tester.pumpAndSettle(const Duration(seconds: 4));
    await tester.runAsync(() async {
      for (var i = 0; i < 60 && (app.conversations.isEmpty || app.conversations.single.generating); i++) {
        await Future<void>.delayed(const Duration(milliseconds: 50));
        await app.refreshConversations();
      }
    });
    expect(app.conversations, hasLength(1));
    final id = app.conversations.single.id;
    expect(app.isRunning(id), isFalse);

    // the writes are real file work: wait until the finished reply has been written
    await tester.runAsync(() async {
      for (var i = 0; i < 100; i++) {
        final saved = await app.history.get(id);
        if (saved != null && saved.messages.last.text.isNotEmpty) break;
        await Future<void>.delayed(const Duration(milliseconds: 30));
      }
    });
    // and it is the whole conversation that comes back
    await tester.runAsync(() => app.openConversation(id));
    await tester.pump();
    expect(app.conversationId, id);
    expect(app.chat.state.messages.length, 2, reason: 'the question and the finished reply');
    expect(app.chat.state.messages.last.text, isNotEmpty);
  });

  testWidgets('HIST-030 SET-056 a new conversation gets its title from the model after the first answer; the first question is the title until then', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    final asked = <String>[];
    app.providers.clientFactory = () => MockClient.streaming((request, bodyStream) async {
      final body = await utf8.decodeStream(bodyStream);
      // the model list (read in the background when a provider is saved) is not a chat request
      if (!request.url.path.endsWith('chat/completions')) {
        return http.StreamedResponse(Stream.value(utf8.encode('{"data":[]}')), 200, headers: const {'content-type': 'application/json'}, request: request);
      }
      asked.add(body);
      final isTitle = body.contains('Write a short title');
      final text = isTitle ? '「LCT の実装相談」' : 'Link-Cut Tree はこう書きます。';
      return http.StreamedResponse(
        Stream.value(utf8.encode('data: ${jsonEncode({
              'choices': [
                {'delta': {'content': text}},
              ],
            })}\n\ndata: [DONE]\n\n')),
        200,
        headers: const {'content-type': 'text/event-stream'},
        request: request,
      );
    });
    await app.providers.save(const ProviderConfig(
      id: 'host',
      label: 'ホスト',
      baseUrl: 'https://host.example/v1',
      models: [ModelConfig(id: 'm', name: 'm')],
    ));
    await app.providers.setActiveModel('host', app.providers.byId('host')!.models.first.id);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    await tester.runAsync(() async {
      await app.chat.send('Link-Cut Tree を実装してほしい');
      for (var i = 0; i < 100 && !app.conversations.any((c) => c.title == 'LCT の実装相談'); i++) {
        await Future<void>.delayed(const Duration(milliseconds: 30));
        await app.refreshConversations();
      }
    });
    expect(asked, hasLength(2), reason: 'the answer, then the title');
    expect(app.conversations.single.title, 'LCT の実装相談', reason: 'the quotes of the model\'s answer are taken off');
    expect(app.currentTitle, 'LCT の実装相談', reason: 'the header shows it too');
    expect(asked.last, allOf(contains('Link-Cut Tree を実装してほしい'), contains('Link-Cut Tree はこう書きます')));

    // a second answer in the same conversation does not ask for another title
    await tester.runAsync(() async {
      await app.chat.send('もう少し詳しく');
      await Future<void>.delayed(const Duration(milliseconds: 200));
    });
    expect(asked, hasLength(3), reason: 'only the answer');
  });

  testWidgets('HIST-030 SET-056 with the setting off, or for the device model, no title is asked for', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    var calls = 0;
    app.providers.clientFactory = () => MockClient.streaming((request, bodyStream) async {
      await bodyStream.drain<void>();
      if (!request.url.path.endsWith('chat/completions')) {
        return http.StreamedResponse(Stream.value(utf8.encode('{"data":[]}')), 200, headers: const {'content-type': 'application/json'}, request: request);
      }
      calls++;
      return http.StreamedResponse(
        Stream.value(utf8.encode('data: ${jsonEncode({
              'choices': [
                {'delta': {'content': 'はい'}},
              ],
            })}\n\ndata: [DONE]\n\n')),
        200,
        headers: const {'content-type': 'text/event-stream'},
        request: request,
      );
    });
    await app.providers.save(const ProviderConfig(id: 'host', label: 'ホスト', baseUrl: 'https://host.example/v1', models: [ModelConfig(id: 'm', name: 'm')]));
    await app.providers.setActiveModel('host', app.providers.byId('host')!.models.first.id);
    await app.settings.update((s) => s.copyWith(autoTitle: false));
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    await tester.runAsync(() async {
      await app.chat.send('こんにちは');
      await Future<void>.delayed(const Duration(milliseconds: 200));
    });
    expect(calls, 1, reason: 'the setting is off: only the answer');
    expect(app.currentTitle, 'こんにちは');

    // the device model: nothing to write a title with
    await app.settings.update((s) => s.copyWith(autoTitle: true));
    await app.providers.setActive('local');
    app.newConversation();
    await tester.runAsync(() async {
      await app.chat.send('こんにちは');
      await Future<void>.delayed(const Duration(milliseconds: 600));
    });
    expect(calls, 1, reason: 'the device model does not write titles by itself');
    await tester.pump(const Duration(seconds: 3));
  });

  testWidgets('a reply that fails in the app\'s own way is reported to the GitHub issue, without the conversation or the key', (tester) async {
    setSize(tester, const Size(411, 860));
    final issues = <Map<String, Object?>>[];
    final reportClient = MockClient((request) async {
      issues.add({'path': request.url.path, 'auth': request.headers['Authorization'], ...jsonDecode(request.body) as Map<String, Object?>});
      return http.Response(jsonEncode({'number': 7}), 201);
    });
    final app = await makeApp(tester, reportClient: reportClient);
    app.providers.clientFactory = () => MockClient.streaming((request, bodyStream) async {
      await bodyStream.drain<void>();
      if (!request.url.path.endsWith('chat/completions')) {
        return http.StreamedResponse(Stream.value(utf8.encode('{"data":[]}')), 200, headers: const {'content-type': 'application/json'}, request: request);
      }
      return http.StreamedResponse(
        Stream.value(utf8.encode('{"error":{"message":"Unknown parameter: reasoning_content at https://host.example/v1/secret-path?key=abc sk-abcdefgh12345678"}}')),
        400,
        request: request,
      );
    });
    await app.providers.save(const ProviderConfig(id: 'host', label: 'ホスト', baseUrl: 'https://host.example/v1', models: [ModelConfig(id: 'm', name: 'm')]));
    await app.providers.setActiveModel('host', app.providers.byId('host')!.models.first.id);
    // the secure storage is a platform channel: it needs the real event loop
    await tester.runAsync(() => app.settings.setIssueToken('github_pat_reporting'));
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    await tester.runAsync(() async {
      await app.chat.send('これは秘密の質問です');
      for (var i = 0; i < 100 && issues.isEmpty; i++) {
        await Future<void>.delayed(const Duration(milliseconds: 20));
      }
    });
    expect(issues, hasLength(1));
    final issue = issues.single;
    expect(issue['path'], '/repos/keusidan/AInum/issues');
    expect(issue['auth'], 'Bearer github_pat_reporting');
    expect(issue['title'], allOf(startsWith('[auto/chat]'), contains('HTTP 400')));
    final text = '${issue['title']}\n${issue['body']}';
    expect(text, contains('host.example'), reason: 'the host of the provider is said');
    expect(text, contains('Unknown parameter'));
    expect(text, isNot(contains('これは秘密の質問です')), reason: 'no conversation');
    expect(text, isNot(contains('sk-abcdefgh')), reason: 'no key');
    expect(text, isNot(contains('secret-path')), reason: 'no path or query of the address');
    expect(text, isNot(contains('github_pat_reporting')));
  });

  testWidgets('what the user can fix is not reported (a wrong key, 429); nor is anything without a token', (tester) async {
    setSize(tester, const Size(411, 860));
    var reports = 0;
    final reportClient = MockClient((request) async {
      reports++;
      return http.Response(jsonEncode({'number': 1}), 201);
    });
    final app = await makeApp(tester, reportClient: reportClient);
    var status = 401;
    app.providers.clientFactory = () => MockClient.streaming((request, bodyStream) async {
      await bodyStream.drain<void>();
      if (!request.url.path.endsWith('chat/completions')) {
        return http.StreamedResponse(Stream.value(utf8.encode('{"data":[]}')), 200, request: request);
      }
      return http.StreamedResponse(Stream.value(utf8.encode('{"error":{"message":"bad"}}')), status, request: request);
    });
    await app.providers.save(const ProviderConfig(id: 'host', label: 'ホスト', baseUrl: 'https://host.example/v1', models: [ModelConfig(id: 'm', name: 'm')]));
    await app.providers.setActiveModel('host', app.providers.byId('host')!.models.first.id);
    // the secure storage is a platform channel: it needs the real event loop
    await tester.runAsync(() => app.settings.setIssueToken('github_pat_reporting'));
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    await tester.runAsync(() async {
      await app.chat.send('一つ目');
      app.newConversation();
      status = 429;
      await app.chat.send('二つ目');
      await Future<void>.delayed(const Duration(milliseconds: 150));
    });
    expect(reports, 0, reason: 'a wrong key and a rate limit are the user\'s to fix');

    // without a token, even the app's own errors stay on the device
    await tester.runAsync(() => app.settings.setIssueToken(''));
    await tester.runAsync(() async {
      app.newConversation();
      status = 400;
      await app.chat.send('三つ目');
      await Future<void>.delayed(const Duration(milliseconds: 150));
    });
    expect(reports, 0);
    expect(app.errors.recent.first.status, contains('トークンが未設定'));
  });

  testWidgets('NAV-028 SET-089 the text size is a setting and applies to the whole screen', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    double scale() => MediaQuery.of(tester.element(find.byType(Scaffold).first)).textScaler.scale(10) / 10;
    expect(scale(), closeTo(1.0, 0.001));

    await app.settings.update((s) => s.copyWith(fontScale: 1.5));
    await tester.pump();
    expect(scale(), closeTo(1.5, 0.001));
    expect(app.settings.value.toJson()['fontScale'], 1.5);
  });

  testWidgets('CHAT-008 a reply is plain text over the whole width: no name, no role, no bubble, no model button', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    await tester.enterText(find.byType(TextField).first, 'こんにちは');
    await tester.pump();
    await tester.tap(find.byTooltip('送信'));
    await tester.pumpAndSettle(const Duration(seconds: 2));

    expect(find.text('こんにちは'), findsWidgets);
    expect(find.text('General Chat'), findsNothing, reason: 'the role of the agent is not written above a reply');
    expect(find.byType(AinumLogo), findsOneWidget, reason: 'only the app bar carries the name, as the logo');
    expect(find.byTooltip('モデル管理'), findsNothing, reason: 'the model button of the input row is gone');
  });

  testWidgets('SET-075 SET-076 settings page: 検索 has its own page: shared values, the order, local servers, online APIs and DuckDuckGo', (tester) async {
    setSize(tester, const Size(411, 2400));
    final app = await makeApp(tester);
    await app.settings.update((s) => s.copyWith(searxngUrl: 'http://192.168.0.10:8080', searchApis: [
          const SearchApiConfig(id: 'brave', name: 'Brave', url: 'https://api.search.brave.com/res/v1/web/search?q={query}'),
          const SearchApiConfig(id: 'lan', name: '家のサーバー', url: 'http://nas.local:8888/search?q={query}&format=json', resultsPath: 'results'),
        ]));
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.openSettings(SettingsSection.search);
    await tester.pumpAndSettle();
    expect(find.text('SearXNG アドレス'), findsOneWidget);
    expect(find.text('検索結果の件数'), findsOneWidget);
    expect(find.text('検索・天気の待ち'), findsOneWidget);
    expect(find.text('DuckDuckGo'), findsWidgets);
    expect(find.text('サーバーを追加'), findsOneWidget);
    expect(find.text('検索 API を追加'), findsOneWidget);
    expect(find.text('思考の表示'), findsNothing);
    // the local server sits with the local ones, Brave with the online ones
    expect(find.text('家のサーバー'), findsNWidgets(2), reason: 'once in the order, once among the local servers');
    expect(find.text('Brave'), findsNWidgets(2), reason: 'once in the order, once among the online APIs');

    // the order: SearXNG, the APIs as listed, then DuckDuckGo
    expect(find.text('1 番目・ローカル'), findsNWidgets(1));
    expect(find.text('2 番目・オンライン API'), findsOneWidget);
    expect(find.text('3 番目・ローカル'), findsOneWidget, reason: 'nas.local is on this network');
    expect(find.text('4 番目・キー不要の要約'), findsOneWidget);
    expect(find.descendant(of: find.byKey(const ValueKey('search-order-searxng')), matching: find.text('SearXNG')), findsOneWidget);

    final down = find.descendant(of: find.byKey(const ValueKey('search-order-searxng')), matching: find.byTooltip('下へ'));
    await tester.ensureVisible(down);
    await tester.tap(down);
    await tester.pumpAndSettle();
    expect(app.settings.value.searchOrder, ['api:brave', 'searxng', 'api:lan', 'duckduckgo']);
    expect(find.descendant(of: find.byKey(const ValueKey('search-order-api:brave')), matching: find.text('1 番目・オンライン API')), findsOneWidget);
  });

  testWidgets('settings page: the list shows the seven pages, and none of the twelve groups they replace', (tester) async {
    setSize(tester, const Size(1280, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    app.goTo(AppPage.settings);
    await tester.pumpAndSettle();

    for (final page in settingsPages) {
      expect(find.text(page.title), findsWidgets);
    }
    for (final retired in ['検索設定', 'モデル全般設定', 'オンラインモデルの設定', 'ローカルモデルの設定', '上限とタイムアウト', 'エラーの報告', '回答の設定', '開発者設定']) {
      expect(find.text(retired), findsNothing, reason: retired);
    }
  });

  testWidgets('a bottom sheet keeps its buttons above the navigation bar and the keyboard', (tester) async {
    late double plain, withBar, withKeyboard;
    Widget probe(MediaQueryData data, void Function(double) out) => MediaQuery(
          data: data,
          child: Builder(builder: (context) {
            out(sheetBottomPadding(context));
            return const SizedBox();
          }),
        );
    await tester.pumpWidget(probe(const MediaQueryData(), (v) => plain = v));
    await tester.pumpWidget(probe(const MediaQueryData(viewPadding: EdgeInsets.only(bottom: 48)), (v) => withBar = v));
    await tester.pumpWidget(probe(const MediaQueryData(viewPadding: EdgeInsets.only(bottom: 48), viewInsets: EdgeInsets.only(bottom: 300)), (v) => withKeyboard = v));
    expect(plain, 16);
    expect(withBar, 64, reason: 'above the three-button bar');
    expect(withKeyboard, 316, reason: 'above the keyboard, which already covers the bar');
  });

  testWidgets('MODEL-034 settings page: local and online model settings are kept apart', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.openSettings(SettingsSection.local);
    await tester.pumpAndSettle();
    expect(find.text('top_k'), findsNothing, reason: 'the rarely changed rows are behind the 詳細');
    await tester.tap(find.byKey(const ValueKey('disclosure-models.local')));
    await tester.pumpAndSettle();
    expect(find.text('top_k'), findsOneWidget);
    expect(find.text('min_p'), findsOneWidget);
    await tester.enterText(find.byKey(const ValueKey('field-localTemperature')), '0.3');
    await tester.pump();
    expect(app.settings.value.localTemperature, 0.3);
    expect(app.settings.value.onlineTemperature, -1, reason: 'the online setting is untouched');

    final local = app.settings.value.toGeneration(null);
    final online = app.settings.value.toGeneration(null, cloud: true);
    expect(local.temperature, 0.3);
    expect(online.temperature, isNull);
  });

  testWidgets('HIST-001 HIST-011 HIST-013 HIST-014 HIST-015 phone: 履歴 opens a drawer from the left where the history can be searched, and each row has 消去', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    Map<String, Object?> conversation(String text) => {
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
    await tester.runAsync(() async {
      await app.history.save(null, ConversationSnapshot.fromJson(conversation('りんごの話をして')), generating: false);
      await app.history.save(null, ConversationSnapshot.fromJson(conversation('明日の天気は？')), generating: false);
      await app.refreshConversations();
    });
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    expect(find.byType(Drawer), findsNothing);
    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    expect(find.byType(Drawer), findsOneWidget);
    expect(tester.getTopLeft(find.byType(Drawer)).dx, 0, reason: 'it comes in from the left');
    expect(tester.getSize(find.byType(Drawer)).width, lessThanOrEqualTo(340));
    expect(find.text('履歴'), findsWidgets);
    expect(find.text('りんごの話をして'), findsOneWidget);
    expect(find.text('明日の天気は？'), findsOneWidget);

    final search = find.descendant(of: find.byType(Drawer), matching: find.byType(TextField));
    await tester.enterText(search, '天気');
    await tester.pump();
    expect(find.text('りんごの話をして'), findsNothing);
    expect(find.text('明日の天気は？'), findsOneWidget);

    // a word that is only in an answer finds the conversation too, with the matching line
    await tester.enterText(search, 'りんご');
    await tester.pump();
    // the title, and the matching line under it with the match highlighted
    expect(find.text('りんごの話をして'), findsWidgets);
    expect(find.text('明日の天気は？'), findsNothing);
    await tester.enterText(search, '答え');
    await tester.pump();
    expect(find.textContaining('答え：', findRichText: true), findsWidgets, reason: 'a word only in an answer still finds it');
    expect(find.text('明日の天気は？'), findsOneWidget, reason: 'its title, listed because its answer matches');

    await tester.enterText(search, 'ぶどう');
    await tester.pump();
    expect(find.textContaining('一致する会話はありません'), findsOneWidget);

    await tester.enterText(search, 'りんご');
    await tester.pump();
    await tester.tap(find.text('りんごの話をして').first);
    await tester.pumpAndSettle();
    expect(find.byType(Drawer), findsNothing, reason: 'opening a conversation closes the drawer');
    expect(app.chat.state.messages.first.text, 'りんごの話をして');
  });

  testWidgets('HIST-001 HIST-003 desktop below 1200 dp: 履歴 opens the drawer from the left, the close button and the dimmed page close it; there is no sidebar', (tester) async {
    setSize(tester, const Size(1000, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    expect(find.byType(Drawer), findsNothing);
    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    expect(find.byType(Drawer), findsOneWidget);
    expect(tester.getSize(find.byType(Drawer)).width, 340);
    await tester.tap(find.byKey(const ValueKey('drawer-close')));
    await tester.pumpAndSettle();
    expect(find.byType(Drawer), findsNothing);

    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    await tester.tapAt(const Offset(800, 400)); // the dimmed page
    await tester.pumpAndSettle();
    expect(find.byType(Drawer), findsNothing);
    expect(find.byKey(const ValueKey('history-sidebar')), findsNothing);
  });

  testWidgets('HIST-006 HIST-007 NAV-003 wide (1200 dp and more): the history stays open at the left, the column keeps its width, and there is no menu button', (tester) async {
    setSize(tester, const Size(1280, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    final sidebar = find.byKey(const ValueKey('history-sidebar'));
    expect(sidebar, findsOneWidget);
    expect(tester.getRect(sidebar).left, 0);
    expect(tester.getSize(sidebar).width, 300);
    expect(tester.getSize(find.byKey(const ValueKey('shell-column'))).width, 820);
    expect(tester.getRect(find.byKey(const ValueKey('shell-column'))).left, greaterThanOrEqualTo(300));
    expect(find.byKey(const ValueKey('header-menu')), findsNothing);
    expect(find.byKey(const ValueKey('drawer-close')), findsNothing, reason: 'the sidebar stays');
    expect(find.descendant(of: sidebar, matching: find.text('新しい会話')), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey('nav-models')));
    await tester.pumpAndSettle();
    expect(app.page, AppPage.models);
    expect(sidebar, findsOneWidget, reason: 'going to a page keeps the sidebar');

    // narrower again: back to the drawer and the menu button
    setSize(tester, const Size(1000, 800));
    await tester.pumpAndSettle();
    expect(sidebar, findsNothing);
    expect(find.byKey(const ValueKey('header-menu')), findsOneWidget);
  });

  testWidgets('CHAT-072 above the input: the size of the next request in tokens, with what is typed counted, and the model\'s context when it is known', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await app.providers.save(const ProviderConfig(
      id: 'p',
      label: 'P',
      baseUrl: 'https://example.com/v1',
      models: [ModelConfig(id: 'm', name: 'm', contextTokens: 8000)],
    ));
    await app.providers.setActiveModel('p', app.providers.byId('p')!.models.first.id);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump(const Duration(milliseconds: 500));
    await tester.pump();

    String? line() {
      final f = find.byKey(const ValueKey('prompt-tokens'));
      return f.evaluate().isEmpty ? null : tester.widget<Text>(f).data;
    }

    expect(line(), isNotNull);
    expect(tester.getBottomLeft(find.byKey(const ValueKey('prompt-tokens'))).dy, lessThan(tester.getTopLeft(find.byKey(const ValueKey('composer'))).dy),
        reason: 'the count sits above the input');
    expect(line(), allOf(startsWith('約 '), endsWith('トークン')), reason: 'the total alone, in plain words');
    await tester.tap(find.byKey(const ValueKey('prompt-tokens-tap')));
    await tester.pump();
    expect(line(), allOf(startsWith('約 '), contains('トークン（会話 0・入力 0・'), contains('／文脈 8,000（')), reason: 'a tap opens the parts');
    final empty = RegExp(r'約 ([\d,]+)').firstMatch(line()!)!.group(1)!.replaceAll(',', '');

    await tester.enterText(find.byType(TextField).first, 'あ' * 600);
    await tester.pump(const Duration(milliseconds: 500));
    await tester.pump();
    final typed = RegExp(r'約 ([\d,]+)').firstMatch(line()!)!.group(1)!.replaceAll(',', '');
    expect(int.parse(typed), greaterThan(int.parse(empty) + 400), reason: 'what is typed is in the count before it is sent');
    expect(line(), isNot(contains('入力 0')));
    await tester.tap(find.byKey(const ValueKey('prompt-tokens-tap')));
    await tester.pump();
    expect(line(), isNot(contains('（会話')), reason: 'another tap closes them');
    await tester.pump(const Duration(seconds: 1));
  });

  test('CHAT-073 the short token line says the share of the context in words once it takes most of it (not by colour alone)', () {
    expect(PromptTokenLine.brief(const PromptTokens(system: 1, tools: 2, conversation: 3, draft: 4)), '約 10 トークン');
    expect(PromptTokenLine.brief(const PromptTokens(system: 50, tools: 0, conversation: 0, draft: 0, context: 100)), '約 50 トークン');
    expect(PromptTokenLine.brief(const PromptTokens(system: 85, tools: 0, conversation: 0, draft: 0, context: 100)), '約 85 トークン（文脈の 85%）');
    expect(PromptTokenLine.brief(const PromptTokens(system: 120, tools: 0, conversation: 0, draft: 0, context: 100)), '約 120 トークン（文脈の 120%）');
  });

  test('CHAT-074 the token line is written the way it is read: grouped digits, the parts, and the context when it is known', () {
    expect(PromptTokenLine.group(1234567), '1,234,567');
    expect(PromptTokenLine.group(12), '12');
    expect(
      PromptTokenLine.describe(const PromptTokens(system: 1500, tools: 2500, conversation: 8000, draft: 340, context: 131072)),
      '約 12,340 トークン（会話 8,000・入力 340・指示 1,500・道具 2,500）／文脈 131,072（9%）',
    );
    expect(PromptTokenLine.describe(const PromptTokens(system: 1, tools: 2, conversation: 3, draft: 4)), '約 10 トークン（会話 3・入力 4・指示 1・道具 2）');
    expect(const PromptTokens(system: 50, tools: 0, conversation: 0, draft: 0, context: 100).ratio, .5);
    expect(const PromptTokens(system: 50, tools: 0, conversation: 0, draft: 0).ratio, isNull);
  });

  testWidgets('NAV-010 NAV-020 NAV-021 the header has the menu button and no 消去 (it is in the history); 設定 is in the menu bar, with no icon button in the header', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(find.byTooltip('設定'), findsNothing);
    expect(find.byTooltip('メニュー（会話履歴）'), findsOneWidget);
    expect(find.text('履歴'), findsNothing, reason: 'no 履歴 button: the menu button opens the history');
    expect(find.descendant(of: find.byKey(const ValueKey('nav-settings')), matching: find.text('設定')), findsOneWidget);
    expect(find.text('消去'), findsNothing, reason: 'phone: only in the history rows');
    expect(tester.getSize(find.byKey(const ValueKey('header-menu'))).height, greaterThanOrEqualTo(44));
    expect(tester.getSize(find.byKey(const ValueKey('nav-settings'))).height, greaterThanOrEqualTo(44));

    setSize(tester, const Size(1280, 800));
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(find.byTooltip('設定'), findsNothing);
    expect(find.byKey(const ValueKey('header-clear')), findsNothing, reason: 'wide too: 消去 is on the rows of the history');
    await tester.tap(find.byKey(const ValueKey('nav-settings')));
    await tester.pumpAndSettle();
    expect(app.page, AppPage.settings);
  });

  testWidgets('CHAT-046 SET-073 settings: the tools that are not asked about again are listed, and one can be taken out', (tester) async {
    setSize(tester, const Size(411, 2400));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();

    app.openSettings(SettingsSection.mcp);
    await tester.pumpAndSettle();
    expect(find.text('確認しない道具'), findsNothing, reason: 'nothing is remembered yet');

    await app.settings.update((x) => x.copyWith(approvedTools: ['mcp_github__push_files', 'mcp_kaggle__SubmitToCompetition']));
    await tester.pumpAndSettle();
    expect(find.text('確認しない道具'), findsOneWidget);
    expect(find.text('github · push_files'), findsOneWidget);
    expect(find.text('kaggle · SubmitToCompetition'), findsOneWidget);

    await tester.tap(find.byTooltip('外す（また確認する）').first);
    await tester.pumpAndSettle();
    expect(app.settings.value.approvedTools, ['mcp_kaggle__SubmitToCompetition']);
    expect(find.text('github · push_files'), findsNothing);
  });

  group('notifications about a reply', () {
    testWidgets('SET-095 the app in front of the chat: nothing; away: one when the reply is finished; each kind has its own setting', (tester) async {
      final shown = <ReplyEventKind>[];
      final app = await makeApp(tester, notifier: _FakeNotifier(shown));
      await tester.pumpWidget(ArceApp(app: app));
      await tester.pump();

      await tester.runAsync(() => app.chat.send('こんにちは'));
      expect(shown, isEmpty, reason: 'the user is looking at this chat');

      app.inForeground = false;
      await tester.runAsync(() => app.chat.send('もう一度'));
      expect(shown, [ReplyEventKind.done]);

      await app.settings.update((s) => s.copyWith(notifyDone: false));
      await tester.runAsync(() => app.chat.send('三度目'));
      expect(shown, [ReplyEventKind.done], reason: 'finished replies are switched off');

      await app.settings.update((s) => s.copyWith(notifyDone: true, notifyOnlyAway: false));
      app.inForeground = true;
      await tester.runAsync(() => app.chat.send('四度目'));
      expect(shown, [ReplyEventKind.done, ReplyEventKind.done], reason: 'with "only away" off, the front chat notifies too');
    });
  });
}

class _FakeNotifier extends ReplyNotifier {
  _FakeNotifier(this.shown);
  final List<ReplyEventKind> shown;

  @override
  bool get supported => true;

  @override
  Future<bool> allowed() async => true;

  @override
  Future<void> show(ReplyEvent event, {String group = ''}) async => shown.add(event.kind);
}
