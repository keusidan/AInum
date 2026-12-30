import 'dart:convert';

import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/core/protocol.dart';
import 'package:arce_ai/core/tool_runtime.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure;
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import 'app_test.dart' show makeApp, setSize;

/// The main screens, drawn at the four window sizes the app is used at (a small phone, a phone, a tablet and a
/// desktop window) and at the normal and the largest comfortable text scale, in both themes: a RenderFlex that
/// is too small for its content (the yellow-and-black stripes), a layout assertion or any other exception
/// fails the test. The pictures are not compared; this only says "it fits and it did not throw".
const _sizes = [Size(360, 640), Size(390, 844), Size(840, 700), Size(1200, 800), Size(1920, 1080)];
const _scales = [1.0, 1.5];

const _gem = ProviderConfig(
  id: 'gem',
  label: 'Gemini',
  baseUrl: 'https://gemini.example/v1beta/openai',
  models: [ModelConfig(id: 'gemini-2.5-flash', name: 'gemini-2.5-flash'), ModelConfig(id: 'gemini-2.5-pro', name: 'gemini-2.5-pro')],
);

const _conversation = [
  UiMessage(id: 0, role: Role.user, text: 'Rust で簡単な HTTP サーバーの例を書いて。あと、Cargo.toml も見せてください。'),
  UiMessage(
    id: 1,
    role: Role.assistant,
    text: 'はい、`tokio` と `axum` を使った最小の例です。\n\n```rust\nuse axum::{routing::get, Router};\n\n#[tokio::main]\nasync fn main() {\n    let app = Router::new().route("/", get(|| async { "こんにちは" }));\n    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();\n}\n```\n\n- **ポート**：3000\n- 依存：`axum`, `tokio`\n\n> 本番では TLS を前に置いてください。\n\n| 形態 | 課金 | spot的か |\n|---|---|:-:|\n| Serverless | トークン課金 | ✗ |',
    thinking: 'ユーザーは最小の HTTP サーバーを求めている。axum を使う。',
    thinkingMs: 4200,
    activities: [ToolActivity('read_file', 'Cargo.toml を読みました'), ToolActivity('web_search', '検索に失敗しました', failed: true)],
  ),
];

Future<AppController> _open(WidgetTester tester, Size size, double scale, bool dark) async {
  setSize(tester, size);
  final app = await makeApp(tester);
  app.providers.clientFactory = () => MockClient((r) async => http.Response(jsonEncode({'data': []}), 200));
  await app.providers.save(_gem);
  await tester.runAsync(() => app.providers.setKey('gem', 'sk-x'));
  await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
  await app.settings.update((s) => s.copyWith(theme: dark ? ThemeMode.dark : ThemeMode.light, fontScale: scale));
  await tester.pumpWidget(ArceApp(app: app));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 600));
  return app;
}

/// Frames, not pumpAndSettle: the thinking icons never stop moving.
Future<void> _frames(WidgetTester tester) async {
  await tester.pump(const Duration(milliseconds: 500));
  await tester.pump(const Duration(milliseconds: 500));
}

void main() {
  setUp(ArceDisclosure.memory.clear);

  for (final dark in [true, false]) {
    for (final size in _sizes) {
      for (final scale in _scales) {
        final label = '${dark ? 'dark' : 'light'} ${size.width.round()}x${size.height.round()} text x$scale';

        testWidgets('NAV-030 no overflow or exception: chat screens, $label', (tester) async {
          final app = await _open(tester, size, scale, dark);
          expect(tester.takeException(), isNull, reason: 'empty chat');

          app.chat.restore(const ConversationSnapshot(messages: _conversation, history: [], nextId: 2));
          await _frames(tester);
          expect(tester.takeException(), isNull, reason: 'a conversation: bubble, thinking, tool lines, code, table');

          await app.settings.update((s) => s.copyWith(thinkingExpanded: false));
          await _frames(tester);
          expect(tester.takeException(), isNull, reason: 'the thinking line folded');

          final call = McpCall('mcp_github__create_or_update_file', {'owner': 'someone', 'path': 'lib/a.dart', 'content': 'void main() {}\n' * 12});
          app.chat.restore(ConversationSnapshot(
            messages: [_conversation[0], UiMessage(id: 1, role: Role.assistant, text: '', tool: call, question: ToolApproval.tile(call, rememberable: true, note: ''))],
            history: const [],
            nextId: 2,
          ));
          await _frames(tester);
          expect(tester.takeException(), isNull, reason: 'a tool waiting for approval');
        });

        testWidgets('HIST-040 NAV-030 NAV-038 no overflow or exception: header, history drawer, settings sheet, composer tools, $label', (tester) async {
          final app = await _open(tester, size, scale, dark);
          Future<void> look(String reason) async {
            await _frames(tester);
            expect(tester.takeException(), isNull, reason: reason);
          }

          await look('the header and the composer with its tools');
          await tester.tap(find.byKey(const ValueKey('tool-thinking')));
          await look('the 思考 slider open under the tools');
          app.chat.restore(const ConversationSnapshot(messages: _conversation, history: [], nextId: 2));
          await look('a conversation under the header');

          if (size.width >= 1200) {
            expect(find.byKey(const ValueKey('history-sidebar')), findsOneWidget, reason: 'the history stays open at the left');
          } else {
            await tester.tap(find.byKey(const ValueKey('header-menu')));
            await tester.pumpAndSettle();
            await look('the history drawer');
            expect(find.byType(Drawer), findsOneWidget);
            await tester.tap(find.byKey(const ValueKey('drawer-close')));
            await tester.pumpAndSettle();
          }

          if (size.width < 600) {
            await tester.tap(find.byKey(const ValueKey('nav-settings')));
            await tester.pumpAndSettle();
            await look('the phone settings sheet');
            expect(find.byKey(const ValueKey('settings-sheet')), findsOneWidget);
            await tester.tap(find.text('閉じる'));
            await tester.pumpAndSettle();
          }

          for (final page in [AppPage.models, AppPage.artifacts, AppPage.history, AppPage.settings]) {
            app.goTo(page);
            await look('the header of ${page.name} (with チャット)');
          }
        });

        testWidgets('NAV-030 no overflow or exception: settings, $label', (tester) async {
          final app = await _open(tester, size, scale, dark);
          app.goTo(AppPage.settings);
          await _frames(tester);
          expect(tester.takeException(), isNull, reason: 'the list of pages');

          await tester.enterText(find.byKey(const ValueKey('settings-search')), 'トークン');
          await _frames(tester);
          expect(tester.takeException(), isNull, reason: 'the search with results');
          await tester.enterText(find.byKey(const ValueKey('settings-search')), 'zzzzqqqq');
          await _frames(tester);
          expect(tester.takeException(), isNull, reason: 'the search with no result');
          await tester.enterText(find.byKey(const ValueKey('settings-search')), '');

          for (final section in [
            SettingsSection.basic,
            SettingsSection.display,
            SettingsSection.data,
            SettingsSection.sharing,
            SettingsSection.update,
          ]) {
            app.openSettings(section);
            await _frames(tester);
            expect(tester.takeException(), isNull, reason: 'the page of ${section.name}');
          }
        });

        testWidgets('MODEL-089 NAV-030 no overflow or exception: models, $label', (tester) async {
          final app = await _open(tester, size, scale, dark);
          // the 詳細 of the provider open: the longest of the pages
          ArceDisclosure.memory['models.provider.gem'] = true;
          app.openSettings(SettingsSection.providers);
          await _frames(tester);
          expect(tester.takeException(), isNull, reason: 'the list');
          await tester.ensureVisible(find.byKey(const ValueKey('provider-tile-gem')));
          await tester.pump();
          await tester.tap(find.byKey(const ValueKey('provider-tile-gem')));
          await _frames(tester);
          expect(tester.takeException(), isNull, reason: 'a provider selected');
        });
      }
    }
  }
}
