import 'dart:io';

import 'package:arce_ai/ai/model_info.dart';
import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/tool_runtime.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import 'app_test.dart' show makeApp, setSize;

/// The app as the screen tests see it: one provider with a key and a model in use (Heabsy), three more providers,
/// a short conversation and some saved ones. Shared by `screenshots_test.dart` (pictures) and
/// `a11y_guidelines_test.dart` (the accessibility checks), so both look at the same screens.

const screenProvider = ProviderConfig(
  id: 'heabsy',
  label: 'Heabsy',
  baseUrl: 'https://heabsy.example/v1',
  models: [ModelConfig(id: 'deepseek-v4.1-flash', name: 'deepseek-v4.1-flash')],
);

const screenOthers = [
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

const screenConversation = [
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

Map<String, Object?> _savedConversation(String text) => {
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

Future<void> loadScreenFonts() async {
  final noto = FontLoader('NotoSansJP')..addFont(Future.value(ByteData.sublistView(File('assets/fonts/NotoSansJP[wght].ttf').readAsBytesSync())));
  await noto.load();
  // the product name is a serif face; the machine of the test has none of the web fonts, so a plain serif stands in
  const serif = '/usr/share/fonts/truetype/liberation/LiberationSerif-Bold.ttf';
  if (File(serif).existsSync()) {
    final loader = FontLoader('Noto Serif JP')..addFont(Future.value(ByteData.sublistView(File(serif).readAsBytesSync())));
    await loader.load();
  }
}

Future<AppController> openScreen(WidgetTester tester, GlobalKey key, Size size, {bool dark = true, double scale = 1.0, bool conversation = true, int saved = 0, String theme = 'ainum'}) async {
  setSize(tester, size);
  final app = await makeApp(tester);
  app.providers.clientFactory = () => MockClient((r) async => http.Response('{"data": []}', 200));
  await app.providers.save(screenProvider);
  await tester.runAsync(() => app.providers.setKey('heabsy', 'sk-x'));
  for (final other in screenOthers) {
    await app.providers.save(other);
  }
  await app.providers.setActiveModel('heabsy', app.providers.byId('heabsy')!.models.first.id);
  await app.settings.update((s) => s.copyWith(theme: dark ? ThemeMode.dark : ThemeMode.light, fontScale: scale, themeName: theme));
  await tester.runAsync(() async {
    const titles = ['部屋ID総当たりでJSON取得', 'isanaモデル構成のmermaid図', '萌え系アプリデザイン参考', '日本語RPモデルの比較', 'deepai ACPサーバーの有無', 'php2shell再現ラボ'];
    for (var i = 0; i < saved; i++) {
      await app.history.save(null, ConversationSnapshot.fromJson(_savedConversation(titles[i % titles.length])), generating: false);
    }
    await app.refreshConversations();
  });
  await tester.pumpWidget(const SizedBox()); // nothing of the last picture stays (an open drawer)
  await tester.pumpWidget(RepaintBoundary(key: key, child: ArceApp(app: app)));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 600));
  if (conversation) {
    app.chat.restore(const ConversationSnapshot(messages: screenConversation, history: [], nextId: 2));
    await tester.pump(const Duration(milliseconds: 500));
  }
  return app;
}

