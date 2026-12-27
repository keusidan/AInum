import 'dart:async';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:arce_ai/ai/model_info.dart';
import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/tool_runtime.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:arce_ai/ui/provider_widgets.dart' show pickAnyModel;
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/thinking_icon.dart';
import 'package:arce_ai_base/tokens.dart' as tokens show ArceTheme;
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import 'app_test.dart' show makeApp, setSize;

/// Writes pictures of the main screens as PNG files, to look at them next to the design. It does nothing unless
/// the environment variable AINUM_SHOTS names the folder the pictures go to:
/// `AINUM_SHOTS=/some/folder flutter test test/ui/screenshots_test.dart`.
final _dir = Platform.environment['AINUM_SHOTS'];

const _provider = ProviderConfig(
  id: 'heabsy',
  label: 'Heabsy',
  baseUrl: 'https://heabsy.example/v1',
  models: [ModelConfig(id: 'deepseek-v4.1-flash', name: 'deepseek-v4.1-flash')],
);

const _others = [
  ProviderConfig(
    id: 'fireworks',
    label: 'Fireworks',
    baseUrl: 'https://fireworks.example/v1',
    models: [ModelConfig(id: 'accounts/fireworks/models/deepseek-v4p1-flash', name: 'deepseek-v4p1-flash')],
    catalog: [ModelInfo('accounts/fireworks/models/glm-5p3'), ModelInfo('accounts/fireworks/models/qwen4-coder')],
  ),
  ProviderConfig(id: 'groq', label: 'Groq', baseUrl: 'https://groq.example/openai/v1', models: [ModelConfig(id: 'llama-3.3-70b-versatile', name: 'llama-3.3-70b-versatile')]),
  ProviderConfig(
    id: 'deepinfra',
    label: 'deepinfra',
    baseUrl: 'https://deepinfra.example/v1',
    models: [ModelConfig(id: 'deepseek-ai/DeepSeek-V4.1-Flash', name: 'deepseek-ai/DeepSeek-V4.1-Flash', vision: true)],
  ),
];

const _conversation = [
  UiMessage(id: 0, role: Role.user, text: '入れました、もっかい'),
  UiMessage(
    id: 1,
    role: Role.assistant,
    thinking: '27B 前後のモデルを探す。API を直接叩いて確かめる。',
    thinkingMs: 15000,
    text:
        '補足: この環境では検索 API（SearXNG のアドレスも）が未設定で web_search が失敗したため、Hugging Face の API を直接叩いて実データで確認しました。ブログ等の体感レビューは織り込んでいないので、設定の「検索 API」を入れれば次回それも突き合わせます。27B のダウンロードまで進めますか？',
    activities: [ToolActivity('http_request', 'huggingface.co · モデル一覧 API で 27B 前後を取得（実データ）')],
  ),
];

Map<String, Object?> _saved(String text) => {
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

Future<void> _fonts() async {
  final noto = FontLoader('NotoSansJP')..addFont(Future.value(ByteData.sublistView(File('assets/fonts/NotoSansJP[wght].ttf').readAsBytesSync())));
  await noto.load();
  // the product name is a serif face; the machine of the test has none of the web fonts, so a plain serif stands in
  const serif = '/usr/share/fonts/truetype/liberation/LiberationSerif-Bold.ttf';
  if (File(serif).existsSync()) {
    final loader = FontLoader('Noto Serif JP')..addFont(Future.value(ByteData.sublistView(File(serif).readAsBytesSync())));
    await loader.load();
  }
}

Future<AppController> _open(WidgetTester tester, GlobalKey key, Size size, {bool dark = true, double scale = 1.0, bool conversation = true, int saved = 0, String theme = 'ainum'}) async {
  setSize(tester, size);
  final app = await makeApp(tester);
  app.providers.clientFactory = () => MockClient((r) async => http.Response('{"data": []}', 200));
  await app.providers.save(_provider);
  await tester.runAsync(() => app.providers.setKey('heabsy', 'sk-x'));
  for (final other in _others) {
    await app.providers.save(other);
  }
  await app.providers.setActiveModel('heabsy', app.providers.byId('heabsy')!.models.first.id);
  await app.settings.update((s) => s.copyWith(theme: dark ? ThemeMode.dark : ThemeMode.light, fontScale: scale, themeName: theme));
  await tester.runAsync(() async {
    const titles = ['部屋ID総当たりでJSON取得', 'isanaモデル構成のmermaid図', '萌え系アプリデザイン参考', '日本語RPモデルの比較', 'deepai ACPサーバーの有無', 'php2shell再現ラボ'];
    for (var i = 0; i < saved; i++) {
      await app.history.save(null, ConversationSnapshot.fromJson(_saved(titles[i % titles.length])), generating: false);
    }
    await app.refreshConversations();
  });
  await tester.pumpWidget(const SizedBox()); // nothing of the last picture stays (an open drawer)
  await tester.pumpWidget(RepaintBoundary(key: key, child: ArceApp(app: app)));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 600));
  if (conversation) {
    app.chat.restore(const ConversationSnapshot(messages: _conversation, history: [], nextId: 2));
    await tester.pump(const Duration(milliseconds: 500));
  }
  return app;
}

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
    await _fonts();
    final key = GlobalKey();

    var app = await _open(tester, key, const Size(1280, 800), saved: 8);
    await _shot(tester, key, 'shell_chat_wide_dark'); // with the history sidebar
    app = await _open(tester, key, const Size(1000, 800), saved: 8);
    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_history_wide_dark');

    app = await _open(tester, key, const Size(390, 844), saved: 6);
    await _shot(tester, key, 'shell_chat_phone_dark');
    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_history_phone_dark');
    await tester.tap(find.byKey(const ValueKey('drawer-close')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('nav-settings')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_settings_sheet_phone_dark');

    await _open(tester, key, const Size(1280, 800), conversation: false);
    await _shot(tester, key, 'shell_empty_wide_dark');
    await _open(tester, key, const Size(390, 844), conversation: false);
    await _shot(tester, key, 'shell_empty_phone_dark');

    await _open(tester, key, const Size(1280, 800), dark: false);
    await _shot(tester, key, 'shell_chat_wide_light');
    await _open(tester, key, const Size(1000, 800), dark: false);
    await tester.tap(find.byKey(const ValueKey('header-menu')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_history_wide_light');
    await _open(tester, key, const Size(390, 844), dark: false, saved: 4);
    await _shot(tester, key, 'shell_chat_phone_light');
    await tester.tap(find.byKey(const ValueKey('nav-settings')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_settings_sheet_phone_light');

    app = await _open(tester, key, const Size(390, 844), scale: 1.5);
    await _shot(tester, key, 'shell_chat_phone_dark_x15');
    await tester.tap(find.byKey(const ValueKey('tool-thinking')));
    await tester.pump(const Duration(milliseconds: 300));
    await _shot(tester, key, 'shell_chat_phone_dark_x15_thinking');

    app = await _open(tester, key, const Size(1280, 800));
    app.goTo(AppPage.settings);
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_settings_wide_dark');
    app.goTo(AppPage.models);
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_models_wide_dark');

    // the model picker on a phone: a model whose own provider says nothing about images takes what another
    // provider says about its family (heabsy's deepseek-v4.1-flash and deepinfra's DeepSeek-V4.1-Flash)
    app = await _open(tester, key, const Size(390, 844), conversation: false);
    unawaited(pickAnyModel(tester.element(find.byType(Scaffold).first), app));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'model_picker_phone_dark');
    Navigator.of(tester.element(find.text('モデルを選ぶ'))).pop();
    await tester.pumpAndSettle();

    // the pages with the numbers typed in: 表示と通知 (text size) and チャットと作業 (速度⇔精度)
    app = await _open(tester, key, const Size(1280, 800), dark: false, conversation: false);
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
        app = await _open(tester, key, const Size(390, 844), dark: dark, theme: t.id);
        await _shot(tester, key, 'theme_${t.id}_${dark ? 'dark' : 'light'}');
      }
    }

    // the providers: each one says how many models it has (a provider has no model of its own)
    app = await _open(tester, key, const Size(390, 844), conversation: false);
    app.openSettings(SettingsSection.providers);
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_providers_phone_dark');
    await tester.tap(find.byKey(const ValueKey('provider-tile-fireworks')));
    await tester.pumpAndSettle();
    await _shot(tester, key, 'shell_provider_phone_dark');
  }, skip: skip != null);
}
