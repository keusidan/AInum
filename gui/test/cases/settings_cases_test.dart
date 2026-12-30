// The cases of the settings, the secrets, the sharing page and the browser version (test/CASES.md: SET, SEC, SHARE,
// WEB) that no older test checks. Each test starts with the IDs of the cases it covers.
import 'dart:convert';

import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/core/search.dart';
import 'package:arce_ai/core/shell_secrets.dart';
import 'package:arce_ai/mcp/mcp_server.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/services/desktop_shell.dart';
import 'package:arce_ai/core/reply_event.dart';
import 'package:arce_ai/services/host.dart';
import 'package:arce_ai/services/reply_notifier.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai/ui/app_scope.dart';
import 'package:arce_ai/ui/arce_text_field.dart';
import 'package:arce_ai/ui/secrets_widgets.dart';
import 'package:arce_ai/ui/settings_kit.dart';
import 'package:arce_ai/ui/settings_pages.dart';
import 'package:arce_ai/ui/sharing_state.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/widgets.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import '../ui/app_test.dart' show makeApp, setSize;
import '../ui/sharing_page_test.dart' show FakeOwnerSharing;

// ------------------------------------------------------------------------------------------------ helpers

/// Lets what waits for the secure storage (a platform channel: the real event loop) end, then the frames.
Future<void> settle(WidgetTester tester) async {
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 200)));
  await tester.pumpAndSettle();
}

/// A few frames, for screens that never settle (the thinking icons of 表示と通知 move all the time).
Future<void> frames(WidgetTester tester, [int n = 6]) async {
  for (var i = 0; i < n; i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

/// The app with the settings screen on [page] (`chat`, `look` …), or on the list when [page] is null.
Future<AppController> openPage(WidgetTester tester, String? page, {Size size = const Size(411, 4000), AppController? app}) async {
  setSize(tester, size);
  final a = app ?? await makeApp(tester);
  await tester.pumpWidget(ArceApp(app: a));
  await tester.pump();
  if (page == null) {
    a.goTo(AppPage.settings);
  } else {
    a.openSettings(settingsPage(page).section);
  }
  if (page == 'look') {
    await frames(tester);
  } else {
    await tester.pumpAndSettle();
  }
  return a;
}

/// The row (its frame) whose title is [title].
Finder row(String title) => find.ancestor(of: find.text(title).first, matching: find.byType(SettingsRowFrame)).first;

Finder inRow(String title, Finder what) => find.descendant(of: row(title), matching: what);

Future<void> tapIn(WidgetTester tester, String title, Finder what, {bool settleAfter = true}) async {
  final target = inRow(title, what).first;
  await tester.ensureVisible(target);
  await tester.pump();
  await tester.tap(target);
  if (settleAfter) {
    await tester.pumpAndSettle();
  } else {
    await frames(tester, 3);
  }
}

/// The switch of the row [title] (a switch reads its row's title).
Finder switchOf(String title) => find.byWidgetPredicate((w) => w is ArceSwitch && w.label == title);

Future<void> flip(WidgetTester tester, String title, {bool settleAfter = true}) async {
  final target = switchOf(title);
  await tester.ensureVisible(target);
  await tester.pump();
  await tester.tap(target);
  if (settleAfter) {
    await tester.pumpAndSettle();
  } else {
    await frames(tester, 3);
  }
}

/// Every line the app showed as a toast from now on.
List<String> toasts(AppController app) {
  final seen = <String>[];
  app.toast.addListener(() {
    final v = app.toast.value;
    if (v != null) seen.add(v);
  });
  return seen;
}

/// Opens the 詳細 [id].
Future<void> openMore(WidgetTester tester, String id, {bool settleAfter = true}) async {
  final more = find.byKey(ValueKey('disclosure-$id'));
  await tester.ensureVisible(more);
  await tester.pump();
  await tester.tap(more);
  if (settleAfter) {
    await tester.pumpAndSettle();
  } else {
    await frames(tester, 3);
  }
}

/// Picks [label] in the dropdown of the row [title].
Future<void> pick(WidgetTester tester, String title, String label, {bool settleAfter = true}) async {
  final dropdown = inRow(title, find.byType(DropdownButton<dynamic>, skipOffstage: false));
  final button = dropdown.evaluate().isEmpty ? inRow(title, find.byWidgetPredicate((w) => w is DropdownButton)) : dropdown;
  await tester.ensureVisible(button.first);
  await tester.pump();
  await tester.tap(button.first);
  if (settleAfter) {
    await tester.pumpAndSettle();
  } else {
    await frames(tester, 4);
  }
  await tester.tap(find.text(label).last);
  if (settleAfter) {
    await tester.pumpAndSettle();
  } else {
    await frames(tester, 4);
  }
}

String fieldText(WidgetTester tester, String key) => tester.widget<ArceTextField>(find.byKey(ValueKey(key))).controller.text;

Future<void> type(WidgetTester tester, String key, String text) async {
  final field = find.byKey(ValueKey(key));
  await tester.ensureVisible(field);
  await tester.pump();
  await tester.enterText(field, text);
  await tester.pump();
}

/// Waits for the toast's timer, so that no timer is left when a test ends.
Future<void> toastsOut(WidgetTester tester) async => tester.pump(const Duration(seconds: 30));

void main() {
  setUp(ArceDisclosure.memory.clear);

  group('SET — settings', () {
    testWidgets('SET-009 SET-013 a page has a header with the way back and its name; the app is told which page is shown', (tester) async {
      final app = await openPage(tester, null, size: const Size(411, 900));
      expect(app.shownSettingsGroup.value, isNull, reason: 'the list: no page is marked');
      await tester.tap(find.byKey(const ValueKey('settings-page-chat')));
      await tester.pumpAndSettle();
      expect(find.byTooltip('設定の一覧へ戻る'), findsOneWidget);
      expect(find.descendant(of: find.ancestor(of: find.byKey(const ValueKey('settings-back')), matching: find.byType(Row)).first, matching: find.text('チャットと作業')), findsOneWidget,
          reason: 'the name is written in the header, beside the way back');
      expect(app.shownSettingsGroup.value, SettingsSection.basic, reason: 'the sidebar marks チャットと作業');
      await tester.tap(find.byKey(const ValueKey('settings-back')));
      await tester.pumpAndSettle();
      expect(app.shownSettingsGroup.value, isNull);
    });

    testWidgets('SET-020 a hit on a row far down a page scrolls to the row and lights it for a moment', (tester) async {
      final app = await openPage(tester, null, size: const Size(411, 700));
      await tester.enterText(find.byKey(const ValueKey('settings-search')), 'adb プログラム');
      await tester.pump();
      final hit = find.descendant(of: find.byKey(const ValueKey('settings-hit-0')), matching: find.text('adb プログラム'));
      expect(hit, findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('settings-hit-0')));
      await tester.pump();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));
      // the flash: the row's frame is coloured while it fades
      final frame = find.ancestor(of: find.byKey(const ValueKey('field-phoneAdb')), matching: find.byType(SettingsRowFrame));
      final box = tester.widget<Container>(find.descendant(of: frame, matching: find.byType(Container)).first);
      final colour = (box.decoration! as BoxDecoration).color!;
      expect(colour.a, greaterThan(0), reason: 'the row the search led to flashes');
      await tester.pumpAndSettle();
      final rect = tester.getRect(find.byKey(const ValueKey('field-phoneAdb')));
      expect(rect.top, greaterThanOrEqualTo(0));
      expect(rect.bottom, lessThanOrEqualTo(700), reason: 'the row is on the screen');
      expect(app.shownSettingsGroup.value, SettingsSection.basic);
    });

    testWidgets('SET-021 a hit on a page opens the page at its top', (tester) async {
      await openPage(tester, null, size: const Size(411, 700));
      await tester.enterText(find.byKey(const ValueKey('settings-search')), '上級設定');
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('settings-hit-0')));
      await tester.pumpAndSettle();
      expect(find.text('上級設定'), findsWidgets);
      expect(find.byKey(const ValueKey('settings-back')), findsOneWidget);
      expect(tester.state<ScrollableState>(find.byType(Scrollable).first).position.pixels, 0);
      expect(find.text('アップデート'), findsOneWidget, reason: 'its first group is on the screen');
    });

    testWidgets('SET-022 SET-023 the clear button shows only with text; searching on a page hides the page, clearing brings it back', (tester) async {
      await openPage(tester, 'chat', size: const Size(411, 900));
      expect(find.byTooltip('検索をやめる'), findsNothing, reason: 'nothing typed: no clear button');
      expect(find.text('口調'), findsOneWidget);
      await tester.enterText(find.byKey(const ValueKey('settings-search')), '通知');
      await tester.pump();
      expect(find.text('口調'), findsNothing, reason: 'the results take the place of the page');
      expect(find.byKey(const ValueKey('settings-hit-0')), findsOneWidget);
      await tester.tap(find.byTooltip('検索をやめる'));
      await tester.pump();
      expect(find.text('口調'), findsOneWidget, reason: 'the page is back');
      expect(find.byKey(const ValueKey('settings-back')), findsOneWidget);
    });

    testWidgets('SET-024 SET-025 "/" typed in a text box is a letter; Cmd+K focuses the search and selects what is in it', (tester) async {
      await openPage(tester, 'chat', size: const Size(1280, 1000));
      final tone = find.byKey(const ValueKey('field-tone'));
      await tester.tap(tone);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.slash);
      await tester.pump();
      EditableTextState search() => tester.state<EditableTextState>(find.descendant(of: find.byKey(const ValueKey('settings-search')), matching: find.byType(EditableText)));
      expect(search().widget.focusNode.hasFocus, isFalse, reason: '"/" in a field stays in the field');
      expect(tester.state<EditableTextState>(find.descendant(of: tone, matching: find.byType(EditableText))).widget.focusNode.hasFocus, isTrue);

      await tester.enterText(find.byKey(const ValueKey('settings-search')), 'abc');
      await tester.pump();
      FocusManager.instance.primaryFocus?.unfocus();
      await tester.pump();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await tester.pump();
      expect(search().widget.focusNode.hasFocus, isTrue, reason: 'Cmd+K goes to the search');
      final selection = search().widget.controller.selection;
      expect((selection.start, selection.end), (0, 3), reason: 'what was typed is selected, to type over it');
    });

    testWidgets('SET-026 the shortcuts do nothing while a dialog is in front', (tester) async {
      await openPage(tester, 'chat', size: const Size(1280, 1000));
      final context = tester.element(find.byKey(const ValueKey('settings-search')));
      unawaitedDialog(context);
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.slash);
      await tester.pump();
      final search = tester.state<EditableTextState>(find.descendant(of: find.byKey(const ValueKey('settings-search')), matching: find.byType(EditableText)));
      expect(search.widget.focusNode.hasFocus, isFalse);
      await tester.tap(find.text('OK'));
      await tester.pumpAndSettle();
    });

    testWidgets('SET-030 SET-031 SET-045 a switch at its default has no dot; turned, it is saved and marked, and the reset puts it back', (tester) async {
      final app = await openPage(tester, 'chat');
      expect(inRow('タイトルを考える', find.byKey(const ValueKey('modified-dot'))), findsNothing);
      expect(inRow('タイトルを考える', find.byKey(const ValueKey('row-reset'))), findsNothing);
      await flip(tester, 'タイトルを考える');
      expect(app.settings.value.autoTitle, isFalse);
      expect(inRow('タイトルを考える', find.byKey(const ValueKey('modified-dot'))), findsOneWidget);
      expect(find.byTooltip('既定に戻す'), findsOneWidget);
      await tapIn(tester, 'タイトルを考える', find.byKey(const ValueKey('row-reset')));
      expect(app.settings.value.autoTitle, isTrue);
      expect(inRow('タイトルを考える', find.byKey(const ValueKey('modified-dot'))), findsNothing);
    });

    testWidgets('SET-032 the (i) of a row opens its long explanation', (tester) async {
      await openPage(tester, 'chat', size: const Size(1280, 1200));
      expect(find.textContaining('200文字まで', findRichText: true), findsNothing);
      await tester.tap(find.bySemanticsLabel('口調の説明'));
      await tester.pump(const Duration(milliseconds: 500));
      expect(find.textContaining('200文字まで', findRichText: true), findsOneWidget);
      await tester.pump(const Duration(seconds: 15));
      await tester.pumpAndSettle();
    });

    testWidgets('SET-033 SET-034 a 詳細 is closed at first, opens and closes with a tap, and stays as it was left while the app runs', (tester) async {
      await openPage(tester, 'chat');
      expect(find.text('ツールの回数上限'), findsNothing);
      await openMore(tester, 'chat.answer');
      expect(find.text('ツールの回数上限'), findsOneWidget);
      expect(find.text('繰り返しで止める'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('settings-back')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('settings-page-chat')));
      await tester.pumpAndSettle();
      expect(find.text('ツールの回数上限'), findsOneWidget, reason: 'it was left open');
      await openMore(tester, 'chat.answer');
      expect(find.text('ツールの回数上限'), findsNothing, reason: 'a second tap closes it');
    });

    testWidgets('SET-038 SET-041 SET-042 a number field ignores what is not a number, shows the default as its hint while empty, and shows the value again after a reset', (tester) async {
      final app = await openPage(tester, 'chat');
      expect(app.settings.value.titleMaxChars, 30);
      await type(tester, 'field-titleMaxChars', 'abc');
      expect(app.settings.value.titleMaxChars, 30, reason: 'letters change nothing');
      await type(tester, 'field-titleMaxChars', '');
      expect(app.settings.value.titleMaxChars, 30, reason: 'an empty box changes nothing');
      final field = tester.widget<TextField>(find.descendant(of: find.byKey(const ValueKey('field-titleMaxChars')), matching: find.byType(TextField)));
      expect(field.decoration?.hintText, '30', reason: 'the app\'s own value is the hint');
      await type(tester, 'field-titleMaxChars', '45');
      expect(app.settings.value.titleMaxChars, 45);
      FocusManager.instance.primaryFocus?.unfocus();
      await tester.pump();
      await tapIn(tester, 'タイトルの長さ', find.byKey(const ValueKey('row-reset')));
      expect(app.settings.value.titleMaxChars, 30);
      expect(fieldText(tester, 'field-titleMaxChars'), '30', reason: 'the box shows the value put back');
    });

    testWidgets('SET-039 SET-040 SET-053 返信の最大文字数: the guide line, a chip named 制限なし for 0, the chip in use lit, and a typed value kept', (tester) async {
      final app = await openPage(tester, 'chat');
      final guide = find.byKey(const ValueKey('guide-maxChars'));
      expect(find.descendant(of: guide, matching: find.text('目安 300〜3000・0 は制限なし')), findsOneWidget);
      expect(find.descendant(of: guide, matching: find.text('制限なし')), findsOneWidget);
      bool lit(int v) => tester.widget<GuideChip>(find.descendant(of: guide, matching: find.byKey(ValueKey('chip-$v')))).on;
      expect(lit(0), isTrue, reason: '0 is the default');
      await tester.tap(find.descendant(of: guide, matching: find.byKey(const ValueKey('chip-800'))));
      await tester.pump();
      expect(app.settings.value.maxChars, 800);
      expect(lit(800), isTrue);
      expect(lit(0), isFalse);
      await type(tester, 'field-maxChars', '1200');
      expect(app.settings.value.maxChars, 1200);
      expect([for (final v in const [0, 300, 800, 1500, 3000]) lit(v)], everyElement(isFalse), reason: 'no chip is that value');
    });

    testWidgets('SET-044 SET-051 エージェント: 自動 and every agent; a choice is saved, and 自動 is saved as no choice', (tester) async {
      final app = await openPage(tester, 'chat');
      expect(inRow('エージェント', find.text('自動')), findsOneWidget);
      await pick(tester, 'エージェント', 'Coding');
      expect(app.settings.value.agentOverride, 'coding');
      expect(inRow('エージェント', find.byKey(const ValueKey('modified-dot'))), findsOneWidget);
      await pick(tester, 'エージェント', '自動');
      expect(app.settings.value.agentOverride, '');
    });

    testWidgets('SET-046 SET-049 口調: typed text is saved at once; the box says what to write while empty', (tester) async {
      final app = await openPage(tester, 'chat');
      final field = tester.widget<TextField>(find.descendant(of: find.byKey(const ValueKey('field-tone')), matching: find.byType(TextField)));
      expect(field.decoration?.hintText, '例: 丁寧で簡潔に');
      await type(tester, 'field-tone', 'やさしく');
      expect(app.settings.value.tone, 'やさしく');
      expect(inRow('口調', find.byKey(const ValueKey('modified-dot'))), findsOneWidget);
    });

    testWidgets('SET-052 AI が役割を選ぶ is a switch that is saved', (tester) async {
      final app = await openPage(tester, 'chat');
      final before = app.settings.value.aiAgentSelection;
      await flip(tester, 'AI が役割を選ぶ');
      expect(app.settings.value.aiAgentSelection, !before);
    });

    testWidgets('SET-054 ツールの回数上限 has a chip なし for 0; 繰り返しで止める keeps a typed value between 2 and 10', (tester) async {
      final app = await openPage(tester, 'chat');
      await openMore(tester, 'chat.answer');
      final guide = find.byKey(const ValueKey('guide-maxToolRounds'));
      await tester.tap(find.descendant(of: guide, matching: find.text('なし')));
      await tester.pump();
      expect(app.settings.value.maxToolRounds, 0, reason: '0: no limit');
      expect(fieldText(tester, 'field-toolRepeatLimit'), '3', reason: 'the default');
      await type(tester, 'field-toolRepeatLimit', '7');
      expect(app.settings.value.toolRepeatLimit, 7);
      await type(tester, 'field-toolRepeatLimit', '50');
      expect(app.settings.value.toolRepeatLimit, 10, reason: 'at most 10');
      await type(tester, 'field-toolRepeatLimit', '1');
      expect(app.settings.value.toolRepeatLimit, 2, reason: 'at least 2');
      await type(tester, 'field-toolRepeatLimit', '');
      expect(app.settings.value.toolRepeatLimit, 2, reason: 'an empty box is the smallest value');
    });

    testWidgets('SET-055 タイトルの長さ is typed in characters, with chips', (tester) async {
      final app = await openPage(tester, 'chat');
      expect(inRow('タイトルの長さ', find.text('文字')), findsOneWidget, reason: 'the unit beside the box');
      await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-titleMaxChars')), matching: find.byKey(const ValueKey('chip-60'))));
      await tester.pump();
      expect(app.settings.value.titleMaxChars, 60);
    });

    testWidgets('SET-057 分担モード: the switch is saved, and モデル設定へ opens the models page', (tester) async {
      final app = await openPage(tester, 'chat');
      await flip(tester, '先に調べる');
      expect(app.settings.value.coding.investigateFirst, isFalse);
      await flip(tester, '分担モード');
      expect(app.settings.value.codingPlanEnabled, isTrue);
      await tester.ensureVisible(find.byKey(const ValueKey('split-open-models')));
      await tester.tap(find.byKey(const ValueKey('split-open-models')));
      await tester.pumpAndSettle();
      expect(app.shownSettingsGroup.value, SettingsSection.providers, reason: 'the models page is shown');
      expect(find.text('モデル設定'), findsWidgets);
    });

    testWidgets('SET-058 分担モード: レビューの回数 and the 詳細 of numbers and lengths; coding の長さ 0 is 自動', (tester) async {
      final app = await openPage(tester, 'chat');
      await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-codingReviewRounds')), matching: find.byKey(const ValueKey('chip-2'))));
      await tester.pump();
      expect(app.settings.value.coding.reviewRounds, 2);
      expect(find.text('タスクの最大数'), findsNothing);
      await openMore(tester, 'chat.split');
      for (final title in ['タスクの最大数', '同時に走らせる数', '分担数の上限', 'plan が読む長さ', 'coding の長さ']) {
        expect(find.text(title), findsOneWidget, reason: title);
      }
      final guide = find.byKey(const ValueKey('guide-codingDeveloperMaxTokens'));
      expect(find.descendant(of: guide, matching: find.text('自動')), findsOneWidget);
      await type(tester, 'field-codingMaxTasks', '5');
      expect(app.settings.value.coding.maxTasks, 5);
    });

    testWidgets('SET-060 PC without the sandbox: the dangerous list is edited line by line, says how many lines cannot be read, and goes back to the default', (tester) async {
      final app = await makeApp(tester);
      await app.settings.update((s) => s.copyWith(desktopSandbox: false));
      await openPage(tester, 'chat', app: app);
      await openMore(tester, 'chat.commands');
      expect(find.text('危険な操作の一覧'), findsOneWidget);
      await type(tester, 'field-desktopDangerPatterns', 'rm -rf\n([unclosed');
      expect(app.settings.value.desktopDangerPatterns, ['rm -rf', '([unclosed']);
      expect(find.text('読めない行が 1 つあります'), findsOneWidget);
      final reset = find.text('一覧を既定に戻す');
      await tester.ensureVisible(reset);
      await tester.tap(reset);
      await tester.pumpAndSettle();
      expect(app.settings.value.desktopDangerPatterns, isNot(['rm -rf', '([unclosed']));
      expect(find.text('読めない行が 1 つあります'), findsNothing);
      expect(fieldText(tester, 'field-desktopDangerPatterns'), app.settings.value.desktopDangerPatterns.join('\n'), reason: 'the box shows the default list again');
    });

    testWidgets('SET-061 PC without the sandbox: 実行前の確認 is saved, and the dangerous list is only there for 自動', (tester) async {
      final app = await makeApp(tester);
      await app.settings.update((s) => s.copyWith(desktopSandbox: false));
      await openPage(tester, 'chat', app: app);
      await openMore(tester, 'chat.commands');
      await pick(tester, '実行前の確認', '毎回確認');
      expect(app.settings.value.desktopHostApproval, HostApproval.always);
      expect(find.text('すべて確認する'), findsOneWidget, reason: 'the line under the title says it');
      expect(find.text('危険な操作の一覧'), findsNothing);
      await pick(tester, '実行前の確認', '確認しない');
      expect(app.settings.value.desktopHostApproval, HostApproval.never);
      expect(find.text('確認しない'), findsWidgets);
      expect(find.text('コマンドを渡す先'), findsOneWidget);
      await toastsOut(tester);
    });

    testWidgets('SET-062 PC with the sandbox: the 詳細 has the engine, the network, the image, the name and the container row', (tester) async {
      final app = await openPage(tester, 'chat');
      await openMore(tester, 'chat.commands');
      for (final title in ['待ち時間の上限', '出力の上限', 'コンテナのソフト', 'コンテナの通信', 'イメージ', 'コンテナの名前', 'コンテナ']) {
        expect(find.text(title), findsOneWidget, reason: title);
      }
      expect(find.text('確かめる'), findsOneWidget);
      expect(find.text('作り直す'), findsOneWidget);
      await pick(tester, 'コンテナのソフト', 'Podman');
      expect(app.settings.value.desktopContainerEngine, 'podman');
      await flip(tester, 'コンテナの通信');
      expect(app.settings.value.desktopContainerNetwork, isFalse);
    });

    testWidgets('SET-063 コマンド実行, 外部の後は確認 and コマンドの待ち時間 are saved', (tester) async {
      final app = await openPage(tester, 'chat');
      await flip(tester, 'コマンド実行');
      expect(app.settings.value.shellEnabled, isFalse);
      await flip(tester, '外部の後は確認');
      expect(app.settings.value.shellConfirmAfterExternal, isFalse);
      await flip(tester, '毎回確認する');
      expect(app.settings.value.shellConfirm, isTrue);
      expect(inRow('コマンドの待ち時間', find.text('秒')), findsOneWidget);
      await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-shellTimeoutSeconds')), matching: find.byKey(const ValueKey('chip-300'))));
      await tester.pump();
      expect(app.settings.value.shellTimeoutSeconds, 300);
    });

    group('MCP', () {
      testWidgets('SET-064 SET-065 SET-071 no server yet; the editor offers the presets, which fill the name and the address and say what the token is', (tester) async {
        final app = await openPage(tester, 'chat');
        expect(find.text('まだサーバーがありません'), findsOneWidget);
        await tester.ensureVisible(find.text('MCP サーバーを追加'));
        await tester.tap(find.text('MCP サーバーを追加'));
        await tester.pumpAndSettle();
        expect(find.text('MCP サーバーを追加'), findsWidgets);
        await tester.tap(find.text('GitHub を入れる'));
        await tester.pump();
        expect(find.text('GitHub'), findsWidgets);
        expect(find.text('https://api.githubcopilot.com/mcp/'), findsOneWidget);
        expect(app.toast.value, 'トークン: GitHub の個人用アクセストークン');
        await tester.tap(find.text('接続を確かめる'));
        await tester.pump();
        expect(app.toast.value, '保存してから確認してください');
        await toastsOut(tester);
      });

      testWidgets('SET-066 an address that is not http(s) is refused and nothing is saved', (tester) async {
        final app = await openPage(tester, 'chat');
        await tester.ensureVisible(find.text('MCP サーバーを追加'));
        await tester.tap(find.text('MCP サーバーを追加'));
        await tester.pumpAndSettle();
        await tester.enterText(find.widgetWithText(ArceTextField, 'URL'), 'ftp://example.com');
        await tester.tap(find.text('保存'));
        await settle(tester);
        expect(app.toast.value, 'URL は http(s) で入れてください');
        expect(app.settings.value.mcpServers, isEmpty);
        await toastsOut(tester);
      });

      testWidgets('SET-067 SET-069 a saved server is listed with its name, address, state and a missing token; 編集 opens it filled and keeps its id', (tester) async {
        final app = await openPage(tester, 'chat');
        await tester.ensureVisible(find.text('MCP サーバーを追加'));
        await tester.tap(find.text('MCP サーバーを追加'));
        await tester.pumpAndSettle();
        await tester.enterText(find.widgetWithText(ArceTextField, '名前'), '自宅');
        await tester.enterText(find.widgetWithText(ArceTextField, 'URL'), 'https://mcp.example.com/mcp');
        // off: saving does not ask the server (no network in a test)
        await tester.tap(find.widgetWithText(SwitchListTile, 'このサーバーを使う'));
        await tester.pump();
        await tester.tap(find.text('保存'));
        await settle(tester);
        expect(app.settings.value.mcpServers.single.name, '自宅');
        expect(app.settings.value.mcpServers.single.enabled, isFalse);
        expect(app.toast.value, startsWith('自宅 を保存しました'));
        expect(find.text('自宅'), findsOneWidget);
        expect(find.text('https://mcp.example.com/mcp'), findsOneWidget);
        expect(find.text('無効'), findsOneWidget);
        expect(find.text('トークン未設定'), findsOneWidget);
        final id = app.settings.value.mcpServers.single.id;

        await tester.ensureVisible(find.text('編集'));
        await tester.tap(find.text('編集'));
        await tester.pumpAndSettle();
        expect(find.text('MCP サーバーを編集'), findsOneWidget);
        expect(find.text('GitHub を入れる'), findsNothing, reason: 'no presets when editing');
        expect(tester.widget<ArceTextField>(find.widgetWithText(ArceTextField, 'URL')).controller.text, 'https://mcp.example.com/mcp');
        await tester.enterText(find.widgetWithText(ArceTextField, '名前'), '自宅2');
        await tester.tap(find.text('保存'));
        await settle(tester);
        expect(app.settings.value.mcpServers.single.id, id);
        expect(app.settings.value.mcpServers.single.name, '自宅2');
        await toastsOut(tester);
      });

      testWidgets('SET-070 deleting a server asks first: やめる keeps it, 削除 removes it and the secrets that read its token', (tester) async {
        final app = await makeApp(tester);
        await app.settings.update((s) => s.copyWith(mcpServers: [const McpServerConfig(id: 'gh', name: 'GitHub', url: 'https://api.githubcopilot.com/mcp/')]));
        await tester.runAsync(() => app.settings.setShellSecret(const ShellSecret(name: 'GH_TOKEN', mcpServerId: 'gh'), ''));
        await openPage(tester, 'chat', app: app);
        final said = toasts(app);
        final delete = find.descendant(of: find.ancestor(of: find.text('GitHub'), matching: find.byType(Row)).last, matching: find.byTooltip('削除'));
        await tester.ensureVisible(delete.first);
        await tester.tap(delete.first);
        await tester.pumpAndSettle();
        expect(find.text('この MCP サーバーと、保存したトークンを削除します。'), findsOneWidget);
        await tester.tap(find.text('やめる'));
        await tester.pumpAndSettle();
        expect(app.settings.value.mcpServers, hasLength(1));
        await tester.tap(delete.first);
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(TextButton, '削除'));
        for (var i = 0; i < 5 && said.isEmpty; i++) {
          await settle(tester);
        }
        expect(app.settings.value.mcpServers, isEmpty);
        expect(app.settings.value.shellSecrets, isEmpty, reason: 'the secret had nothing left to read');
        expect(said, contains('削除しました'));
        await toastsOut(tester);
      });

      testWidgets('SET-072 SET-116 探して呼ぶ is a switch, on by default; 切り替える大きさ is 常に (0) by default and has chips', (tester) async {
        final app = await openPage(tester, 'chat');
        expect(app.settings.value.mcpOnDemand, isTrue);
        expect(app.settings.value.mcpOnDemandTokens, 0);
        expect(tester.widget<InfoButton>(inRow('探して呼ぶ', find.byType(InfoButton))).text, contains('あまり使わない内蔵の道具'), reason: 'the info says it covers the built-in tools too');
        await flip(tester, '探して呼ぶ');
        expect(app.settings.value.mcpOnDemand, isFalse);
        expect(app.settings.value.toGeneration(null).toolsOnDemand, isFalse, reason: 'the chat is told');
        await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-mcpOnDemandTokens')), matching: find.text('2000')));
        await tester.pump();
        expect(app.settings.value.mcpOnDemandTokens, 2000);
        expect(app.settings.value.toGeneration(null).toolsOnDemandTokens, 2000);
        await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-mcpOnDemandTokens')), matching: find.text('常に')));
        await tester.pump();
        expect(app.settings.value.mcpOnDemandTokens, 0);
      });

      testWidgets('SET-115 the server editor: いつも全部渡す is off by default, saved as alwaysLoad, shown again when editing, and named for a screen reader', (tester) async {
        final handle = tester.ensureSemantics();
        final app = await openPage(tester, 'chat', size: const Size(390, 4000));
        await tester.ensureVisible(find.text('MCP サーバーを追加'));
        await tester.tap(find.text('MCP サーバーを追加'));
        await tester.pumpAndSettle();
        final always = find.byKey(const ValueKey('mcp-always-load'));
        expect(always, findsOneWidget);
        expect(tester.widget<SwitchListTile>(always).value, isFalse);
        expect(tester.getSize(always).height, greaterThanOrEqualTo(48), reason: 'as high as the other rows on a phone');
        expect(find.bySemanticsLabel(RegExp('いつも全部渡す')), findsWidgets);
        await tester.enterText(find.widgetWithText(ArceTextField, '名前'), 'よく使う');
        await tester.enterText(find.widgetWithText(ArceTextField, 'URL'), 'https://mcp.example.com/mcp');
        // off: saving does not ask the server (no network in a test)
        await tester.tap(find.widgetWithText(SwitchListTile, 'このサーバーを使う'));
        await tester.ensureVisible(always);
        await tester.tap(always);
        await tester.pump();
        await tester.tap(find.text('保存'));
        await settle(tester);
        expect(app.settings.value.mcpServers.single.alwaysLoad, isTrue);
        expect(app.settings.value.toJson()['mcpServers'], [containsPair('alwaysLoad', true)], reason: 'the command line reads it from gui.mcpServers');

        await tester.ensureVisible(find.text('編集'));
        await tester.tap(find.text('編集'));
        await tester.pumpAndSettle();
        expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('mcp-always-load'))).value, isTrue);
        await tester.tap(find.byKey(const ValueKey('mcp-always-load')));
        await tester.pump();
        await tester.tap(find.text('保存'));
        await settle(tester);
        expect(app.settings.value.mcpServers.single.alwaysLoad, isFalse);
        await toastsOut(tester);
        handle.dispose();
      });
    });

    testWidgets('SET-074 ページと端末: the two switches, and in the 詳細 the automatic opening and the adb program (empty is adb)', (tester) async {
      final app = await openPage(tester, 'chat');
      final show = app.settings.value.showEnabled;
      await flip(tester, 'ページを表示する');
      expect(app.settings.value.showEnabled, !show);
      final phone = app.settings.value.phoneEnabled;
      await flip(tester, 'スマホを操作する');
      expect(app.settings.value.phoneEnabled, !phone);
      await openMore(tester, 'chat.tools');
      await flip(tester, 'ページを自動で開く');
      expect(app.settings.value.autoShowPages, isTrue);
      await type(tester, 'field-phoneAdb', ' /opt/adb ');
      expect(app.settings.value.phoneAdb, '/opt/adb');
      await type(tester, 'field-phoneAdb', '  ');
      expect(app.settings.value.phoneAdb, 'adb');
    });

    group('検索', () {
      testWidgets('SET-076 the first source cannot go up and the last cannot go down; 上へ moves one up', (tester) async {
        final app = await makeApp(tester);
        await app.settings.update((s) => s.copyWith(searxngUrl: 'http://192.168.0.10:8080'));
        await openPage(tester, 'search', app: app);
        IconTap button(String id, String tip) => tester.widget<IconTap>(find.ancestor(of: find.descendant(of: find.byKey(ValueKey('search-order-$id')), matching: find.byTooltip(tip)), matching: find.byType(IconTap)).first);
        expect(button('searxng', '上へ').onTap, isNull);
        expect(button('duckduckgo', '下へ').onTap, isNull);
        await tester.tap(find.descendant(of: find.byKey(const ValueKey('search-order-duckduckgo')), matching: find.byTooltip('上へ')));
        await tester.pumpAndSettle();
        expect(app.settings.value.searchOrder, ['duckduckgo', 'searxng']);
      });

      testWidgets('SET-077 SET-085 with no source the order says so; DuckDuckGo is a switch that takes it out of the order', (tester) async {
        final app = await openPage(tester, 'search');
        expect(find.byKey(const ValueKey('search-order-duckduckgo')), findsOneWidget);
        await flip(tester, 'DuckDuckGo');
        expect(app.settings.value.searchDuckDuckGo, isFalse);
        expect(find.byKey(const ValueKey('search-order-duckduckgo')), findsNothing);
        expect(find.text('使える検索先がありません。下で SearXNG のアドレスか検索 API を入れてください。'), findsOneWidget);
      });

      testWidgets('SET-078 SET-082 an empty list says まだありません; the editor offers templates, a template fills the fields, and POST shows the body', (tester) async {
        await openPage(tester, 'search');
        expect(find.text('まだありません'), findsNWidgets(2), reason: 'the local servers and the online APIs');
        await tester.ensureVisible(find.text('検索 API を追加'));
        await tester.tap(find.text('検索 API を追加'));
        await tester.pumpAndSettle();
        expect(find.text('本文（JSON）'), findsNothing, reason: 'GET has no body');
        await tester.tap(find.widgetWithText(ActionChip, 'Tavily'));
        await tester.pump();
        expect(tester.widget<ArceTextField>(find.widgetWithText(ArceTextField, '名前')).controller.text, 'Tavily');
        expect(tester.widget<ArceTextField>(find.widgetWithText(ArceTextField, 'URL')).controller.text, 'https://api.tavily.com/search');
        expect(find.widgetWithText(ArceTextField, '本文（JSON）'), findsOneWidget, reason: 'Tavily is a POST');
        await tester.tap(find.text('GET'));
        await tester.pump();
        expect(find.widgetWithText(ArceTextField, '本文（JSON）'), findsNothing);
      });

      testWidgets('SET-079 SET-081 a config with a problem or with headers that are not JSON is refused with the reason, and nothing is saved', (tester) async {
        final app = await openPage(tester, 'search');
        await tester.ensureVisible(find.text('検索 API を追加'));
        await tester.tap(find.text('検索 API を追加'));
        await tester.pumpAndSettle();
        await tester.enterText(find.widgetWithText(ArceTextField, '名前'), 'Mine');
        await tester.enterText(find.widgetWithText(ArceTextField, 'URL'), 'https://search.example.com/api');
        await tester.ensureVisible(find.text('保存'));
        await tester.tap(find.text('保存'));
        await settle(tester);
        expect(app.toast.value, 'URL に {query} を入れてください');
        expect(app.settings.value.searchApis, isEmpty);
        await tester.enterText(find.widgetWithText(ArceTextField, 'URL'), 'https://search.example.com/api?q={query}');
        await tester.enterText(find.widgetWithText(ArceTextField, 'ヘッダー（JSON）'), '{not json');
        await tester.tap(find.text('保存'));
        await settle(tester);
        expect(app.settings.value.searchApis, isEmpty);
        expect(app.toast.value, isNotNull);
        expect(app.toast.value, isNot('URL に {query} を入れてください'), reason: 'the headers\' problem is said');
        await toastsOut(tester);
      });

      testWidgets('SET-080 a saved API is listed with its name, its address without the query, 有効 and a missing key; the key is not in the settings', (tester) async {
        final app = await openPage(tester, 'search');
        await tester.ensureVisible(find.text('検索 API を追加'));
        await tester.tap(find.text('検索 API を追加'));
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(ActionChip, 'Brave Search'));
        await tester.pump();
        await tester.ensureVisible(find.text('保存'));
        await tester.tap(find.text('保存'));
        await settle(tester);
        expect(app.settings.value.searchApis.single.name, 'Brave Search');
        expect(app.toast.value, 'Brave Search を保存しました');
        expect(find.text('https://api.search.brave.com/res/v1/web/search'), findsOneWidget);
        expect(find.text('有効'), findsOneWidget);
        expect(find.text('API キー未設定'), findsOneWidget);
        expect(find.text('Brave Search'), findsWidgets);
        expect(jsonEncode(app.settings.value.toJson()), isNot(contains('X-Subscription-Token": "sk')));
        await toastsOut(tester);
      });

      testWidgets('SET-083 deleting an API asks first, then removes it and its key', (tester) async {
        final app = await makeApp(tester);
        await app.settings.update((s) => s.copyWith(searchApis: [const SearchApiConfig(id: 'brave', name: 'Brave', url: 'https://api.search.brave.com/res/v1/web/search?q={query}')]));
        await openPage(tester, 'search', app: app);
        final delete = find.byTooltip('削除');
        await tester.ensureVisible(delete);
        await tester.tap(delete);
        await tester.pumpAndSettle();
        expect(find.text('この検索 API と、保存した API キーを削除します。'), findsOneWidget);
        await tester.tap(find.text('やめる'));
        await tester.pumpAndSettle();
        expect(app.settings.value.searchApis, hasLength(1));
        await tester.tap(delete);
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(TextButton, '削除'));
        await settle(tester);
        expect(app.settings.value.searchApis, isEmpty);
        expect(app.toast.value, '削除しました');
        await toastsOut(tester);
      });

      testWidgets('SET-084 サーバーを追加 starts from the SearXNG template, and a local server is listed with the local ones', (tester) async {
        final app = await openPage(tester, 'search');
        await tester.ensureVisible(find.text('サーバーを追加'));
        await tester.tap(find.text('サーバーを追加'));
        await tester.pumpAndSettle();
        expect(tester.widget<ArceTextField>(find.widgetWithText(ArceTextField, '名前')).controller.text, 'SearXNG');
        expect(tester.widget<ArceTextField>(find.widgetWithText(ArceTextField, 'URL')).controller.text, startsWith('http://localhost:8080'));
        await tester.ensureVisible(find.text('保存'));
        await tester.tap(find.text('保存'));
        await settle(tester);
        expect(app.settings.value.searchApis.single.isLocal, isTrue);
        expect(find.text('まだありません'), findsOneWidget, reason: 'only the online list is still empty');
        await toastsOut(tester);
      });

      testWidgets('SET-086 検索結果の件数 and 検索・天気の待ち are numbers with chips', (tester) async {
        final app = await openPage(tester, 'search');
        await type(tester, 'field-searchResultCount', '12');
        expect(app.settings.value.searchResultCount, 12);
        await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-httpTimeoutSeconds')), matching: find.byKey(const ValueKey('chip-60'))));
        await tester.pump();
        expect(app.settings.value.httpTimeoutSeconds, 60);
        await type(tester, 'field-searxngUrl', 'http://nas.local:8080');
        expect(app.settings.value.searxngUrl, 'http://nas.local:8080');
      });
    });

    group('表示と通知', () {
      testWidgets('SET-087 SET-088 テーマ lists every theme and 明るさ the three; both are saved and change the page', (tester) async {
        final app = await openPage(tester, 'look', size: const Size(1280, 3000));
        await pick(tester, 'テーマ', 'Nord', settleAfter: false);
        expect(app.settings.value.themeName, 'nord');
        await pick(tester, '明るさ', 'ライト', settleAfter: false);
        expect(app.settings.value.theme, ThemeMode.light);
        await frames(tester, 6);
        expect(Theme.of(tester.element(find.byType(Scaffold).first)).brightness, Brightness.light);
        await pick(tester, '明るさ', 'ダーク', settleAfter: false);
        expect(app.settings.value.theme, ThemeMode.dark);
        await pick(tester, '明るさ', '端末に合わせる', settleAfter: false);
        expect(app.settings.value.theme, ThemeMode.system);
      });

      testWidgets('SET-090 思考の表示 and 思考を開いておく are switches that are saved', (tester) async {
        final app = await openPage(tester, 'look', size: const Size(1280, 3000));
        final shown = app.settings.value.thinking;
        await flip(tester, '思考の表示', settleAfter: false);
        expect(app.settings.value.thinking, !shown);
        final open = app.settings.value.thinkingExpanded;
        await flip(tester, '思考を開いておく', settleAfter: false);
        expect(app.settings.value.thinkingExpanded, !open);
      });

      testWidgets('SET-091 a tile of the thinking icons chooses that style, is lit, and says so', (tester) async {
        final app = await openPage(tester, 'look', size: const Size(1280, 3000));
        final tile = find.text('パルス').last;
        await tester.ensureVisible(tile);
        await frames(tester, 2);
        await tester.tap(tile);
        await frames(tester, 2);
        expect(app.settings.value.thinkingStyle, ThinkingStyle.pulse);
        expect(app.toast.value, '思考中のアイコンを変更しました');
        expect(tester.widget<Text>(tile).style?.fontWeight, FontWeight.w700, reason: 'the chosen tile is lit');
        expect(inRow('思考中のアイコン', find.text('パルス')), findsOneWidget, reason: 'the dropdown follows');
        await pick(tester, '思考中のアイコン', 'リング', settleAfter: false);
        expect(app.settings.value.thinkingStyle, ThinkingStyle.ring);
        await toastsOut(tester);
      });

      testWidgets('SET-093 コードを折りたたむ (0 is なし, in lines) and HTML・SVG の高さ (0 is なし, in px)', (tester) async {
        final app = await openPage(tester, 'look', size: const Size(1280, 3000));
        final fold = find.byKey(const ValueKey('guide-codeFoldLines'));
        expect(find.descendant(of: fold, matching: find.text('40 行')), findsOneWidget);
        await tester.tap(find.descendant(of: fold, matching: find.text('なし')));
        await frames(tester, 2);
        expect(app.settings.value.codeFoldLines, 0);
        final height = find.byKey(const ValueKey('guide-inlinePreviewHeight'));
        await tester.ensureVisible(height);
        await tester.tap(find.descendant(of: height, matching: find.text('480 px')));
        await frames(tester, 2);
        expect(app.settings.value.inlinePreviewHeight, 480);
      });

      testWidgets('SET-094 turning a notification on asks for the permission and says when it is refused; turning it off asks nothing', (tester) async {
        final notifier = _AskingNotifier();
        setSize(tester, const Size(1280, 3000));
        final app = await makeApp(tester, notifier: notifier);
        await openPage(tester, 'look', size: const Size(1280, 3000), app: app);
        final before = app.settings.value.notifyDone;
        if (before) {
          await flip(tester, '返信が終わったら', settleAfter: false);
          await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
          expect(notifier.requests, 0, reason: 'off asks nothing');
        }
        await flip(tester, '返信が終わったら', settleAfter: false);
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
        await frames(tester, 1);
        expect(app.settings.value.notifyDone, isTrue);
        expect(notifier.requests, 1);
        expect(app.toast.value, '通知が許可されていません。端末の設定でこのアプリの通知をオンにしてください');
        await flip(tester, '見ていないときだけ', settleAfter: false);
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
        expect(notifier.requests, 1, reason: '見ていないときだけ is not a notification of its own');
        await toastsOut(tester);
      });
    });

    group('データと秘密', () {
      testWidgets('SET-096 SET-097 SET-098 端末内保存 is 有効; without a token the reports cannot be sent and the test button waits; the token is hidden', (tester) async {
        final app = await openPage(tester, 'data');
        expect(inRow('端末内保存', find.text('有効')), findsOneWidget);
        expect(inRow('エラーの自動送信', find.text('送れません')), findsOneWidget);
        await tester.tap(find.bySemanticsLabel('エラーの自動送信の説明'));
        await tester.pump(const Duration(milliseconds: 500));
        expect(find.textContaining('送れません：トークンが未設定です', findRichText: true), findsOneWidget);
        await tester.pump(const Duration(seconds: 15));
        await tester.pumpAndSettle();
        final send = find.ancestor(of: find.text('送る'), matching: find.byType(SoftButton));
        expect(tester.widget<SoftButton>(send).onTap, isNull);
        final token = tester.widget<TextField>(find.descendant(of: find.byKey(const ValueKey('field-issueToken')), matching: find.byType(TextField)));
        expect(token.obscureText, isTrue);
        await tester.enterText(find.byKey(const ValueKey('field-issueToken')), 'github_pat_x');
        await settle(tester);
        expect(app.settings.issueToken, 'github_pat_x');
        expect(jsonEncode(app.settings.value.toJson()), isNot(contains('github_pat_x')), reason: 'kept in the secure storage only');
        expect(inRow('エラーの自動送信', find.text('送れる状態です')), findsOneWidget);
        expect(tester.widget<SoftButton>(send).onTap, isNotNull);
      });

      testWidgets('SET-099 テスト送信 says what happened: the token was refused, or an issue was made', (tester) async {
      var status = 401;
      final client = MockClient((request) async => http.Response(jsonEncode({'number': 42}), status));
      setSize(tester, const Size(411, 4000));
      final app = await makeApp(tester, reportClient: client);
      await tester.runAsync(() => app.settings.setIssueToken('github_pat_x'));
      await openPage(tester, 'data', app: app);
      final send = find.ancestor(of: find.text('送る'), matching: find.byType(SoftButton));
      await tester.ensureVisible(send);
      await tester.tap(send);
      await settle(tester);
      expect(find.textContaining('断られました。トークンの権限'), findsOneWidget);

      status = 201;
      await tester.runAsync(() => app.settings.setIssueToken('github_pat_y'));
      await tester.pump();
      await tester.tap(send);
      await settle(tester);
      expect(find.text('つながりました（issue #42）。送り先に、テストの issue ができています'), findsOneWidget);
    });

    testWidgets('SET-100 the 詳細 of the reports: the interval, the hourly cap, and the newest reports with what is sent', (tester) async {
        final app = await makeApp(tester);
        await tester.runAsync(() => app.errors.test());
        final app2 = await openPage(tester, 'data', app: app);
        await openMore(tester, 'data.reports');
        expect(find.text('コメントの間隔'), findsOneWidget);
        expect(find.text('1 時間の件数上限'), findsOneWidget);
        expect(find.textContaining('送りません（'), findsOneWidget, reason: 'the newest report and why it was not sent');
        expect(find.text('送る内容の例（いちばん新しい報告）'), findsOneWidget);
        await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-errorReportMinHours')), matching: find.byKey(const ValueKey('chip-24'))));
        await tester.pump();
        expect(app2.settings.value.errorReportMinHours, 24);
      });

      testWidgets('SET-101 送り先リポジトリ is saved without the spaces around it', (tester) async {
        final app = await openPage(tester, 'data');
        await type(tester, 'field-errorReportRepo', ' me/repo ');
        expect(app.settings.value.errorReportRepo, 'me/repo');
        await type(tester, 'field-errorReportRepo', 'not a repo');
        await tester.pumpAndSettle();
        expect(inRow('エラーの自動送信', find.text('送れません')), findsOneWidget);
      });
    });

    group('上級設定', () {
      testWidgets('SET-102 アップデート: the update card, the switches, the interval, and in the 詳細 the delta, the repository and a hidden token', (tester) async {
        final app = await openPage(tester, 'adv');
        await flip(tester, '自動で確認する');
        expect(app.settings.value.autoUpdateCheck, isTrue);
        await flip(tester, '自動で更新する');
        expect(app.settings.value.autoInstallUpdate, isTrue);
        await tester.tap(find.descendant(of: find.byKey(const ValueKey('guide-updateIntervalHours')), matching: find.byKey(const ValueKey('chip-72'))));
        await tester.pump();
        expect(app.settings.value.updateIntervalHours, 72);
        await openMore(tester, 'adv.update');
        expect(find.text('差分だけ取る'), findsOneWidget);
        await type(tester, 'field-updateRepo', ' me/fork ');
        expect(app.settings.value.updateRepo, 'me/fork');
        final token = tester.widget<TextField>(find.descendant(of: find.byKey(const ValueKey('field-githubToken')), matching: find.byType(TextField)));
        expect(token.obscureText, isTrue);
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      });

      testWidgets('SET-103 上限と待ち時間: five groups, each closed until opened, each with its rows', (tester) async {
        final app = await openPage(tester, 'adv');
        final groups = {
          'adv.limits.attach': '添付の数',
          'adv.limits.show': '試作ページの保存数',
          'adv.limits.net': 'MCP の待ち時間',
          'adv.limits.compact': '会話の要約',
          'adv.limits.download': '同時接続数',
        };
        for (final MapEntry(key: id, value: title) in groups.entries) {
          expect(find.text(title), findsNothing, reason: '$id is closed');
          await openMore(tester, id);
          expect(find.text(title), findsOneWidget, reason: id);
        }
        await flip(tester, '会話の要約');
        expect(app.settings.value.compactEnabled, isFalse);
        await type(tester, 'field-downloadConnections', '6');
        expect(app.settings.value.downloadConnections, 6);
      });

      testWidgets('SET-104 情報 says the version that runs', (tester) async {
        await openPage(tester, 'adv');
        expect(inRow('バージョン', find.text('v0.4.0')), findsOneWidget);
      });
    });
  });

  group('SEC — secrets', () {
    Future<AppController> secretsCard(WidgetTester tester, {Size size = const Size(411, 2400)}) async {
      setSize(tester, size);
      final app = await makeApp(tester);
      await tester.pumpWidget(MaterialApp(
        theme: buildTheme(Brightness.light),
        home: ArceScope(app: app, child: Scaffold(body: SingleChildScrollView(child: Column(children: [ShellSecretsCard(app: app), HttpRequestCard(app: app)])))),
      ));
      await tester.pump();
      return app;
    }

    Future<void> addProvider(WidgetTester tester, AppController app, {bool key = true}) async {
      await tester.runAsync(() async {
        await app.providers.save(const ProviderConfig(id: 'gem', label: 'Gemini', baseUrl: 'https://generativelanguage.googleapis.com/v1beta/openai', models: [ModelConfig(id: 'm', name: 'm')]));
        if (key) await app.providers.setKey('gem', 'AIza-secret-value');
      });
      await tester.pump();
    }

    testWidgets('SEC-001 the secrets are on データと秘密 under 秘密と API; on a fresh app the two GitHub tokens of the app are listed, with no value', (tester) async {
      await openPage(tester, 'data');
      expect(find.text('秘密と API'), findsOneWidget);
      expect(find.text('秘密'), findsOneWidget);
      expect(find.text('API を呼ぶ道具'), findsOneWidget);
      expect(find.text('GitHub token ・ GitHub のトークン'), findsOneWidget);
      expect(find.text('GitHub issue token ・ GitHub のトークン'), findsOneWidget);
      expect(find.textContaining('値が入っていません'), findsNWidgets(2), reason: 'neither has a value yet');
      expect(find.bySemanticsLabel('秘密の説明'), findsOneWidget, reason: 'the (i) explains placeholders and hosts');
    });

    testWidgets('SEC-004 the copy button copies the placeholder and says so', (tester) async {
      final app = await secretsCard(tester);
      await addProvider(tester, app);
      final said = toasts(app);
      final copied = <String>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
        if (call.method == 'Clipboard.setData') copied.add((call.arguments as Map)['text'] as String);
        return null;
      });
      addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, null));
      expect(find.byTooltip('{{secret:gemini}} をコピー'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('secret-copy-gemini')));
      await tester.pump();
      expect(copied, ['{{secret:gemini}}']);
      expect(said, ['{{secret:gemini}} をコピーしました']);
      await toastsOut(tester);
    });

    testWidgets('SEC-006 SEC-008 the hosts line: set by the address for an app item, tap to change for a typed one, 決まっていません without hosts; a switched-off item shows no reason line', (tester) async {
      final app = await secretsCard(tester);
      await addProvider(tester, app);
      await tester.runAsync(() => app.settings.setShellSecret(const ShellSecret(name: 'MY_KEY'), 'v-1234'));
      await tester.pump();
      final gemini = find.byKey(const ValueKey('secret-entry-gemini'));
      expect(find.descendant(of: gemini, matching: find.textContaining('（プロバイダの API キーのアドレスに合わせて、自動で決まります）')), findsOneWidget);
      expect(find.descendant(of: gemini, matching: find.text('Gemini ・ プロバイダの API キー')), findsOneWidget);
      final mine = find.byKey(const ValueKey('secret-entry-my-key'));
      expect(find.descendant(of: mine, matching: find.text('送ってよいホスト：決まっていません（タップして変えられます）')), findsOneWidget);
      expect(find.descendant(of: mine, matching: find.text('MY_KEY ・ 入力した値')), findsOneWidget);

      await tester.tap(find.descendant(of: gemini, matching: find.byType(ArceSwitch)));
      await settle(tester);
      expect(find.descendant(of: gemini, matching: find.textContaining('モデルは、いまは使えません')), findsNothing, reason: 'turned off by hand: the switch says it, no warning');
    });

    testWidgets('SEC-014 SEC-015 a new secret needs a value (or an MCP token); saved, it is listed, the sheet closes and it says so', (tester) async {
      final app = await secretsCard(tester);
      final said = toasts(app);
      await tester.tap(find.text('秘密を追加'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byKey(const ValueKey('secret-name')), 'API_TOKEN');
      await tester.enterText(find.byKey(const ValueKey('secret-hosts')), 'api.example.com');
      await tester.pump();
      await tester.ensureVisible(find.text('保存'));
      await tester.tap(find.text('保存'));
      await settle(tester);
      expect(said.last, '値を入れるか、MCP サーバーのトークンを選んでください');
      expect(app.settings.value.shellSecrets, isEmpty);
      await tester.enterText(find.byKey(const ValueKey('secret-value')), 'tok-1234');
      await tester.tap(find.text('保存'));
      await settle(tester);
      expect(app.settings.value.shellSecrets.single.name, 'API_TOKEN');
      expect(app.settings.value.shellSecrets.single.hosts, ['api.example.com']);
      expect(said.last, 'API_TOKEN を保存しました');
      expect(find.text('秘密を編集'), findsNothing);
      expect(find.byKey(const ValueKey('secret-name')), findsNothing, reason: 'the sheet is closed');
      expect(find.text('{{secret:api-token}}'), findsOneWidget);
      expect(find.textContaining('tok-1234'), findsNothing);
      await toastsOut(tester);
    });

    testWidgets('SEC-017 editing: the name cannot be changed, and a new value replaces the old one', (tester) async {
      final app = await secretsCard(tester);
      await tester.runAsync(() => app.settings.setShellSecret(const ShellSecret(name: 'MY_KEY', hosts: ['api.example.com']), 'old-1234'));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('secret-edit-my-key')));
      await tester.pumpAndSettle();
      expect(find.text('名前は変えられません（変えるときは、削除して作り直します）'), findsOneWidget);
      expect(find.text('値（変えるときだけ入力）'), findsOneWidget);
      await tester.enterText(find.byKey(const ValueKey('secret-value')), 'new-5678');
      await tester.ensureVisible(find.text('保存'));
      await tester.tap(find.text('保存'));
      await settle(tester);
      expect(app.settings.shellSecretValue(app.settings.value.shellSecrets.single), 'new-5678');
      expect(app.settings.value.shellSecrets.single.name, 'MY_KEY');
      await toastsOut(tester);
    });

    testWidgets('SEC-019 an MCP token as a value: no value box, saved as an alias listed with its server, and deleted on its own', (tester) async {
      final app = await secretsCard(tester);
      await app.settings.update((s) => s.copyWith(mcpServers: [const McpServerConfig(id: 'gh', name: 'GitHub', url: 'https://api.githubcopilot.com/mcp/')]));
      await tester.pump();
      final said = toasts(app);
      await tester.tap(find.text('秘密を追加'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byKey(const ValueKey('secret-name')), 'GH_TOKEN');
      await tester.tap(find.text('ここで入力する'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('MCP「GitHub」のトークン').last);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('secret-value')), findsNothing, reason: 'the value is the server\'s token');
      await tester.ensureVisible(find.text('保存'));
      await tester.tap(find.text('保存'));
      await settle(tester);
      expect(app.settings.value.shellSecrets.single.mcpServerId, 'gh');
      expect(find.text('MCP のトークンの別名（コマンドの環境変数だけで使う）'), findsOneWidget);
      expect(find.text('MCP サーバー「GitHub」のトークン'), findsOneWidget);
      final alias = find.ancestor(of: find.text('MCP サーバー「GitHub」のトークン'), matching: find.byType(Row)).first;
      await tester.tap(find.descendant(of: alias, matching: find.byTooltip('削除')));
      await settle(tester);
      expect(app.settings.value.shellSecrets, isEmpty);
      expect(said.last, 'GH_TOKEN を削除しました');
      await toastsOut(tester);
    });

    testWidgets('SEC-024 SEC-025 リダイレクトの回数: 0 reads 追わない; a value that is not offered is shown as a chip of its own, chosen', (tester) async {
      final app = await secretsCard(tester);
      expect(find.text('追わない'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('http-redirects-0')));
      await settle(tester);
      expect(app.settings.value.httpRequestMaxRedirects, 0);
      await app.settings.update((s) => s.copyWith(httpRequestTimeoutSeconds: 45));
      await tester.pump();
      final chip = tester.widget<ChoiceChip>(find.byKey(const ValueKey('http-timeout-45')));
      expect(chip.selected, isTrue);
      expect(find.text('45 秒'), findsOneWidget);
    });

    testWidgets('SEC-026 API を呼ぶ and 平文の http も許可 are marked when changed, and the reset puts them back', (tester) async {
      final app = await secretsCard(tester);
      await flip(tester, 'API を呼ぶ');
      expect(app.settings.value.httpRequestEnabled, isFalse);
      expect(inRow('API を呼ぶ', find.byKey(const ValueKey('modified-dot'))), findsOneWidget);
      await tapIn(tester, 'API を呼ぶ', find.byKey(const ValueKey('row-reset')));
      expect(app.settings.value.httpRequestEnabled, isTrue);
      await flip(tester, '平文の http も許可');
      await tapIn(tester, '平文の http も許可', find.byKey(const ValueKey('row-reset')));
      expect(app.settings.value.httpRequestAllowInsecure, isFalse);
      expect(find.byKey(const ValueKey('http-insecure-warning')), findsNothing);
    });
  });

  group('SHARE — sharing', () {
    Future<AppController> sharePage(WidgetTester tester, SharingController sharing, {Size size = const Size(600, 3000)}) async {
      setSize(tester, size);
      final app = await makeApp(tester);
      await tester.pumpWidget(MaterialApp(
        theme: buildTheme(Brightness.dark),
        home: ArceScope(app: app, child: Scaffold(body: SingleChildScrollView(child: SharingSettings(controller: sharing)))),
      ));
      await tester.pump();
      return app;
    }

    const owner = OwnerState(available: true, registered: true, enabled: true, link: OwnerLink.connected, detail: 'つながっています', relayUrl: 'https://relay.example', name: 'Aki');

    testWidgets('SHARE-001 the page in the settings with nothing wired: 未接続, the note that nothing goes out, and no owner switch', (tester) async {
      await openPage(tester, 'share');
      expect(find.text('未接続'), findsOneWidget);
      expect(find.text('共有の機能は、まだつながっていません。いまは何も外に出ません。'), findsOneWidget);
      expect(find.text('共有する'), findsNothing);
      expect(find.text('0 件'), findsNWidgets(3), reason: 'shared with me, waiting, given');
    });

    testWidgets('SHARE-005 SHARE-036 更新 asks the relays again, and what an action answers is shown', (tester) async {
      final sharing = FakeOwnerSharing(const SharingState(connected: true, owner: owner));
      final app = await sharePage(tester, sharing);
      await tester.pump();
      final said = toasts(app);
      expect(sharing.refreshes, 1);
      await tester.tap(find.byKey(const ValueKey('share-refresh')));
      await tester.pump();
      expect(sharing.refreshes, 2);
      await tester.tap(find.byKey(const ValueKey('share-rotate')));
      await tester.pump();
      expect(said.last, '作り直しました');
      await toastsOut(tester);
    });

    testWidgets('SHARE-006 SHARE-015 SHARE-035 while something is being done, every button waits and the switch does nothing', (tester) async {
      final sharing = FakeOwnerSharing(SharingState(
        connected: true,
        busy: true,
        owner: owner,
        myRequests: [AccessRequest(id: 'r1', who: 'Sora', providerLabel: '共有', at: DateTime(2026))],
        sharedWithMe: const [SharedProvider(id: 's1', label: '共有: Mina', ownerName: 'Mina')],
        pendingRequests: [AccessRequest(id: 'p1', who: 'Ren', providerLabel: 'Gemini', at: DateTime(2026))],
        grants: const [AccessGrant(id: 'g1', guest: 'Kou', providerLabel: 'Gemini')],
      ));
      await sharePage(tester, sharing);
      final buttons = tester.widgetList<SoftButton>(find.byType(SoftButton)).where((b) => b.label != '更新').toList();
      expect(buttons, isNotEmpty);
      for (final b in buttons) {
        expect(b.onTap, isNull, reason: b.label);
      }
      await tester.tap(find.byKey(const ValueKey('share-owner-switch')));
      await tester.pump();
      expect(sharing.calls, isEmpty);
    });

    testWidgets('SHARE-009 SHARE-018 SHARE-021 SHARE-029 やめる in every dialog sends nothing; the relay form starts from the saved address', (tester) async {
      final sharing = FakeOwnerSharing(SharingState(
        connected: true,
        owner: owner,
        pendingRequests: [AccessRequest(id: 'p1', who: 'Ren', providerLabel: 'Gemini', at: DateTime(2026))],
      ))
        ..form = const ApprovalForm(
          who: 'Ren',
          models: [ShareableModel(id: 'flash', providerLabel: 'Gemini')],
          initial: ScopeInput(models: ['flash'], budgetTokens: 1000, periodSecs: null, requestsPerMinute: 10, maxConcurrency: 1, ttlSecs: 3600),
        );
      await sharePage(tester, sharing);
      await tester.tap(find.byKey(const ValueKey('share-request')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('やめる'));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('share-unregister')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('やめる'));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('share-approve-p1')));
      await tester.pumpAndSettle();
      expect(find.text('Ren さんに許可'), findsOneWidget);
      await tester.tap(find.text('やめる'));
      await tester.pumpAndSettle();
      expect(sharing.calls, isEmpty);

      sharing.set(const SharingState(owner: OwnerState(available: true, link: OwnerLink.notRegistered, relayUrl: 'https://saved.example')));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('share-register')));
      await tester.pumpAndSettle();
      expect(tester.widget<ArceTextField>(find.byKey(const ValueKey('register-url'))).controller.text, 'https://saved.example');
      await tester.tap(find.text('やめる'));
      await tester.pumpAndSettle();
      expect(sharing.calls, isEmpty);
      await toastsOut(tester);
    });

    testWidgets('SHARE-010 SHARE-013 my requests say where they are (取り下げる while waiting, 消す once ended); a shared provider shows its notes', (tester) async {
      final sharing = FakeOwnerSharing(SharingState(
        connected: true,
        myRequests: [
          AccessRequest(id: 'r1', who: 'Sora', providerLabel: 'Gemini', at: DateTime(2026)),
          AccessRequest(id: 'r2', who: 'Yui', providerLabel: 'Groq', at: DateTime(2026), phase: RequestPhase.denied, detail: '断られました'),
        ],
        sharedWithMe: const [SharedProvider(id: 's1', label: '共有: Mina', ownerName: 'Mina', status: ShareStatus.paused, detail: 'オーナーが止めています', problem: 'リレーが答えません')],
      ));
      await sharePage(tester, sharing);
      expect(find.text('Gemini · 返事待ち'), findsOneWidget);
      expect(find.text('Groq · 断られました'), findsOneWidget);
      expect(tester.widget<SoftButton>(find.byKey(const ValueKey('share-dismiss-r1'))).label, '取り下げる');
      expect(tester.widget<SoftButton>(find.byKey(const ValueKey('share-dismiss-r2'))).label, '消す');
      expect(find.text('オーナーが止めています'), findsOneWidget);
      expect(find.text('リレーが答えません'), findsOneWidget);
      expect(find.text('1 件'), findsOneWidget, reason: 'one provider is shared with me');
    });

    testWidgets('SHARE-016 the relay row: registered, the host and the name with 解除 and 作り直す; not registered, 登録していません with 登録する', (tester) async {
      final sharing = FakeOwnerSharing(const SharingState(connected: true, owner: owner));
      await sharePage(tester, sharing);
      expect(find.text('relay.example · Aki'), findsOneWidget);
      expect(find.byKey(const ValueKey('share-unregister')), findsOneWidget);
      expect(find.byKey(const ValueKey('share-rotate')), findsOneWidget);
      sharing.set(const SharingState(owner: OwnerState(available: true, link: OwnerLink.notRegistered)));
      await tester.pump();
      expect(find.text('登録していません'), findsOneWidget);
      expect(find.byKey(const ValueKey('share-register')), findsOneWidget);
      expect(find.byKey(const ValueKey('share-rotate')), findsNothing);
      expect(find.text('招待の作り直し'), findsNothing);
    });

    testWidgets('SHARE-022 a controller without the owner side: no switch, no relay, no ブロック, and a grant can only be taken back', (tester) async {
      final sharing = FakeOwnerSharing(SharingState(
        connected: true,
        pendingRequests: [AccessRequest(id: 'p1', who: 'Ren', providerLabel: 'Gemini', at: DateTime(2026))],
        grants: const [AccessGrant(id: 'g1', guest: 'Kou', providerLabel: 'Gemini')],
      ));
      await sharePage(tester, sharing);
      expect(find.text('共有する'), findsNothing);
      expect(find.text('リレー'), findsNothing);
      expect(find.text('ブロック'), findsNothing);
      expect(find.text('許可'), findsOneWidget);
      expect(find.text('断る'), findsOneWidget);
      expect(find.byKey(const ValueKey('share-pause-g1')), findsNothing);
      expect(find.byKey(const ValueKey('share-edit-g1')), findsNothing);
      expect(find.text('取り消す'), findsOneWidget);
    });

    testWidgets('SHARE-023 the models that can be shared are counted; with none, a warning says what to do', (tester) async {
      final sharing = FakeOwnerSharing(const SharingState(
        connected: true,
        owner: OwnerState(available: true, registered: true, link: OwnerLink.connected, models: [ShareableModel(id: 'a', providerLabel: 'P'), ShareableModel(id: 'b', providerLabel: 'P')]),
      ));
      await sharePage(tester, sharing);
      expect(find.text('共有できるモデル: 2 個'), findsOneWidget);
      sharing.set(const SharingState(owner: OwnerState(available: true, registered: true, link: OwnerLink.connected)));
      await tester.pump();
      expect(find.text('共有できるモデルが、まだありません。モデル設定で、キーのあるプロバイダとモデルを用意してください。'), findsOneWidget);
    });

    testWidgets('SHARE-032 SHARE-033 a grant says its calls, its budget over the whole time and its end; 変更 of a grant that cannot change says so', (tester) async {
      final sharing = FakeOwnerSharing(SharingState(
        connected: true,
        owner: owner,
        grants: [AccessGrant(id: 'g1', guest: 'Kou', providerLabel: 'Gemini', usedTokens: 10, remainingTokens: 90, budgetTokens: 100, totalRequests: 3, expiresAt: DateTime(2027, 1, 2))],
      ));
      final app = await sharePage(tester, sharing);
      final said = toasts(app);
      expect(find.textContaining('（期間全体）'), findsOneWidget);
      expect(find.textContaining('呼び出し 3 回'), findsOneWidget);
      expect(find.textContaining(' まで'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('share-edit-g1')));
      await tester.pumpAndSettle();
      expect(said.last, 'この許可は、もう変更できません');
      await toastsOut(tester);
    });

    testWidgets('SHARE-039 a controller set after the page was built is shown', (tester) async {
      final before = SharingBackend.current;
      addTearDown(() => SharingBackend.current = before);
      await openPage(tester, 'share');
      expect(find.text('未接続'), findsOneWidget);
      SharingBackend.current = FakeOwnerSharing(const SharingState(connected: true, statusLabel: '接続中'));
      await tester.pumpAndSettle();
      expect(find.text('接続中'), findsOneWidget);
      expect(find.text('未接続'), findsNothing);
    });
  });

  group('WEB — browser version', () {
    setUp(() => Host.web = true);
    tearDown(() => Host.web = false);

    testWidgets('WEB-007 the settings search on the screen finds nothing the browser does not show', (tester) async {
      await openPage(tester, null, size: const Size(1280, 1000));
      await tester.enterText(find.byKey(const ValueKey('settings-search')), '同時接続数');
      await tester.pump();
      expect(find.textContaining('見つかりませんでした'), findsOneWidget);
      await tester.enterText(find.byKey(const ValueKey('settings-search')), '添付の数');
      await tester.pump();
      expect(find.byKey(const ValueKey('settings-hit-0')), findsOneWidget);
    });

    testWidgets('WEB-008 a model choice offers no device model', (tester) async {
      final app = await openPage(tester, 'models', size: const Size(411, 2000));
      expect(app.page, AppPage.settings);
      await tester.tap(find.text('未選択').first);
      await tester.pumpAndSettle();
      expect(find.descendant(of: find.byType(BottomSheet), matching: find.text('未選択')), findsWidgets);
      expect(find.descendant(of: find.byType(BottomSheet), matching: find.textContaining('ローカルモデル')), findsNothing);
    });

    testWidgets('WEB-009 commands: the group says where commands run, and has no switch', (tester) async {
      await openPage(tester, 'chat');
      expect(find.text('Android と PC（Windows・macOS・Linux）で使えます'), findsOneWidget);
      expect(switchOf('コマンド実行'), findsNothing);
      expect(find.text('サンドボックス'), findsNothing);
    });
  });
}

void unawaitedDialog(BuildContext context) {
  showDialog<void>(
    context: context,
    builder: (context) => AlertDialog(content: const Text('dialog'), actions: [TextButton(onPressed: () => Navigator.of(context).pop(), child: const Text('OK'))]),
  );
}

/// A notifier that is supported but not allowed, and whose request is refused: it counts the requests.
class _AskingNotifier extends ReplyNotifier {
  int requests = 0;

  @override
  bool get supported => true;

  @override
  Future<bool> allowed() async => false;

  @override
  Future<void> show(ReplyEvent event, {String group = ''}) async {}

  @override
  Future<bool> request() async {
    requests++;
    return false;
  }
}
