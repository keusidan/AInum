// The browser version, run on the VM: Host.web makes the app take the paths it takes in a browser.
import 'package:arce_ai/app.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/services/host.dart';
import 'package:arce_ai/ui/settings_index.dart';
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:arce_ai/ui/settings_pages.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show makeApp, setSize;

void main() {
  setUp(() {
    ArceDisclosure.memory.clear();
    Host.web = true;
  });
  tearDown(() => Host.web = false);

  testWidgets('NAV-012 WEB-001 the browser version starts and shows every page', (tester) async {
    setSize(tester, const Size(1280, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(tester.takeException(), isNull);
    for (final page in AppPage.values) {
      app.goTo(page);
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull, reason: page.name);
    }
  });

  testWidgets('NAV-012 WEB-002 phone: the bottom bar has no モデル (no device model in a browser)', (tester) async {
    setSize(tester, const Size(390, 844));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(find.byKey(const ValueKey('bottom-nav')), findsOneWidget);
    expect(find.byKey(const ValueKey('nav-chat')), findsOneWidget);
    expect(find.byKey(const ValueKey('nav-models')), findsNothing);
  });

  testWidgets('WEB-003 the chat never speaks of a device model: no model is set until a provider is added', (tester) async {
    setSize(tester, const Size(1280, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(app.localModelLabel, 'モデル未設定');
    expect(app.engineLabel, 'モデル未設定 · デモ応答のみ');
    expect(app.modelLabelFor(null), 'モデル未設定');
    expect(find.textContaining('ローカルモデル'), findsNothing);
    expect(find.textContaining('ローカルのモデル'), findsNothing);
    expect(find.textContaining('モデル未設定'), findsWidgets);
  });

  testWidgets('WEB-004 wide: the history sidebar has no モデル管理', (tester) async {
    setSize(tester, const Size(1280, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(find.byKey(const ValueKey('history-sidebar')), findsOneWidget);
    expect(find.byKey(const ValueKey('drawer-artifacts')), findsNothing, reason: 'the menu bar has it');
    expect(find.byKey(const ValueKey('drawer-models')), findsNothing);
  });

  testWidgets('MODEL-019 WEB-005 model settings: no ローカル tile, and the wide pane opens on オンライン共通', (tester) async {
    setSize(tester, const Size(1280, 6000));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    app.openSettings(settingsPage('models').section);
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('provider-tile-local')), findsNothing);
    expect(find.byKey(const ValueKey('provider-tile-common')), findsOneWidget);
    expect(find.text('ローカル（この端末）'), findsNothing);
  });

  testWidgets('UPD-018 WEB-006 advanced settings: the update section is a note, and the download limits are gone', (tester) async {
    setSize(tester, const Size(411, 6000));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    app.openSettings(settingsPage('adv').section);
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('update-web-note'), skipOffstage: false), findsOneWidget);
    // the browser version shows which version is running, like the apps do
    expect(find.descendant(of: find.byKey(const ValueKey('update-web-note'), skipOffstage: false), matching: find.text('v0.4.0', skipOffstage: false)), findsOneWidget);
    expect(find.text('自動で確認する', skipOffstage: false), findsNothing);
    expect(find.text('ダウンロード', skipOffstage: false), findsNothing);
  });

  test('WEB-007 the settings search leaves out what the browser version does not show', () {
    final hidden = settingsIndex.where((e) => !settingsEntryOnWeb(e)).map((e) => e.sectionId).toSet();
    // the rows of chats on the command line too (診断 in 情報, ルール in コマンド): the browser keeps its own loop
    expect(hidden, {'adv.update', 'models.local', 'adv.limits', 'adv.about', 'chat.commands'});
    expect(settingsIndex.where(settingsEntryOnWeb).any((e) => e.title == '診断'), isFalse);
    expect(settingsIndex.where(settingsEntryOnWeb).any((e) => e.title == 'バージョン'), isTrue);
    expect(settingsIndex.where(settingsEntryOnWeb).any((e) => e.title == '毎回確認する'), isTrue);
    expect(settingsIndex.where(settingsEntryOnWeb).any((e) => e.title == '更新を確認'), isFalse);
    expect(settingsIndex.where(settingsEntryOnWeb).any((e) => e.title == '同時接続数'), isFalse);
    expect(settingsIndex.where(settingsEntryOnWeb).any((e) => e.title == '添付の数'), isTrue);
  });
}
