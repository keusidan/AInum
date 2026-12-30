import 'dart:async';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:arce_ai/ui/provider_widgets.dart' show pickAnyModel;
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/thinking_icon.dart';
import 'package:arce_ai_base/tokens.dart' as tokens show ArceTheme;
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show setSize;
import 'screen_fixture.dart';

/// Writes pictures of the main screens as PNG files, to look at them next to the design. It does nothing unless
/// the environment variable AINUM_SHOTS names the folder the pictures go to:
/// `AINUM_SHOTS=/some/folder flutter test test/ui/screenshots_test.dart`.
final _dir = Platform.environment['AINUM_SHOTS'];

Future<void> _shot(WidgetTester tester, GlobalKey key, String name) async {
  await tester.pump(const Duration(milliseconds: 500));
  await tester.runAsync(() async {
    final boundary = key.currentContext!.findRenderObject()! as RenderRepaintBoundary;
    final image = await boundary.toImage(pixelRatio: 1);
    final bytes = (await image.toByteData(format: ui.ImageByteFormat.png))!;
    Directory(_dir!).createSync(recursive: true);
    File('${_dir!}/$name.png').writeAsBytesSync(bytes.buffer.asUint8List());
  });
}

void main() {
  setUp(ArceDisclosure.memory.clear);
  final skip = _dir == null ? 'set AINUM_SHOTS to a folder to write the pictures' : null;

  testWidgets('pictures: chat, history drawer, empty, settings sheet', (tester) async {
    await loadScreenFonts();
    final key = GlobalKey();

    var app = await openScreen(tester, key, const Size(1280, 800), saved: 8);
    await _shot(tester, key, 'shell_chat_wide_dark'); // with the history sidebar
    app = await openScreen(tester, key, const Size(1000, 800), saved: 8);
    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_history_wide_dark');

    app = await openScreen(tester, key, const Size(390, 844), saved: 6);
    await _shot(tester, key, 'shell_chat_phone_dark');
    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_history_phone_dark');
    await tester.tap(find.byKey(const ValueKey('drawer-close')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('nav-settings')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_settings_sheet_phone_dark');

    await openScreen(tester, key, const Size(1280, 800), conversation: false);
    await _shot(tester, key, 'shell_empty_wide_dark');
    await openScreen(tester, key, const Size(390, 844), conversation: false);
    await _shot(tester, key, 'shell_empty_phone_dark');

    await openScreen(tester, key, const Size(1280, 800), dark: false);
    await _shot(tester, key, 'shell_chat_wide_light');
    await openScreen(tester, key, const Size(1000, 800), dark: false);
    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_history_wide_light');
    await openScreen(tester, key, const Size(390, 844), dark: false, saved: 4);
    await _shot(tester, key, 'shell_chat_phone_light');
    await tester.tap(find.byKey(const ValueKey('nav-settings')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_settings_sheet_phone_light');

    app = await openScreen(tester, key, const Size(390, 844), scale: 1.5);
    await _shot(tester, key, 'shell_chat_phone_dark_x15');
    await tester.tap(find.byKey(const ValueKey('tool-thinking')));
    await tester.pump(const Duration(milliseconds: 300));
    await _shot(tester, key, 'shell_chat_phone_dark_x15_thinking');

    app = await openScreen(tester, key, const Size(1280, 800));
    app.goTo(AppPage.settings);
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_settings_wide_dark');
    app.goTo(AppPage.models);
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_models_wide_dark');

    // the model picker on a phone: a model whose own provider says nothing about images takes what another
    // provider says about its family (heabsy's deepseek-v4.1-flash and deepinfra's DeepSeek-V4.1-Flash)
    app = await openScreen(tester, key, const Size(390, 844), conversation: false);
    unawaited(pickAnyModel(tester.element(find.byType(Scaffold).first), app));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'model_picker_phone_dark');
    Navigator.of(tester.element(find.text('モデルを選ぶ'))).pop();
    await tester.pumpAndSettle();

    // the pages with the numbers typed in: 表示と通知 (text size) and チャットと作業 (速度⇔精度)
    app = await openScreen(tester, key, const Size(1280, 800), dark: false, conversation: false);
    app.openSettings(SettingsSection.display);
    for (var i = 0; i < 10; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    await _shot(tester, key, 'settings_display_wide_light');
    app.openSettings(SettingsSection.basic);
    await tester.pumpAndSettle();
    await _shot(tester, key, 'settings_basic_wide_light');

    // the thinking mark: ten moments of its animation side by side, then the mark standing still, on each page
    for (final dark in [true, false]) {
      setSize(tester, const Size(760, 140));
      await tester.pumpWidget(const SizedBox());
      await tester.pumpWidget(RepaintBoundary(
        key: key,
        child: MaterialApp(
          debugShowCheckedModeBanner: false,
          theme: buildTheme(dark ? Brightness.dark : Brightness.light),
          home: Builder(
            builder: (context) => ColoredBox(
              color: context.c.bg,
              child: Center(
                child: Row(mainAxisSize: MainAxisSize.min, children: [
                  for (var i = 0; i < 10; i++) Padding(padding: const EdgeInsets.all(8), child: XMark(height: 52, phase: i / 10)),
                  const Padding(padding: EdgeInsets.all(8), child: XMark(height: 52)),
                ]),
              ),
            ),
          ),
        ),
      ));
      await tester.pump();
      await _shot(tester, key, 'thinking_mark_${dark ? 'dark' : 'light'}');
    }

    // every colour theme, dark and light, on the chat
    for (final t in tokens.ArceTheme.all) {
      for (final dark in [true, false]) {
        if (!dark && t.light == null) continue;
        app = await openScreen(tester, key, const Size(390, 844), dark: dark, theme: t.id);
        await _shot(tester, key, 'theme_${t.id}_${dark ? 'dark' : 'light'}');
      }
    }

    // the providers: each one says how many models it has (a provider has no model of its own)
    app = await openScreen(tester, key, const Size(390, 844), conversation: false);
    app.openSettings(SettingsSection.providers);
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_providers_phone_dark');
    await tester.tap(find.byKey(const ValueKey('provider-tile-fireworks')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_provider_phone_dark');
  }, skip: skip != null);
}
