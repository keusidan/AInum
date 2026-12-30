import 'dart:convert';

import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/ui/app_scope.dart';
import 'package:arce_ai/ui/arce_text_field.dart';
import 'package:arce_ai/ui/settings_kit.dart' show ArceDisclosure, NumberGuide;
import 'package:arce_ai/ui/settings_pages.dart';
import 'package:arce_ai/ui/sharing_state.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/widgets.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import 'app_test.dart' show makeApp, setSize;

const _provider = ProviderConfig(
  id: 'gem',
  label: 'Gemini',
  baseUrl: 'https://gemini.example/v1beta/openai',
  models: [ModelConfig(id: 'flash', name: 'flash'), ModelConfig(id: 'pro', name: 'pro')],
);

const _other = ProviderConfig(id: 'oth', label: 'Other', baseUrl: 'https://other.example/v1', models: [ModelConfig(id: 'flash', name: 'flash'), ModelConfig(id: 'pro', name: 'pro')]);

Future<AppController> appWithProvider(WidgetTester tester) async {
  final app = await makeApp(tester);
  app.providers.clientFactory = () => MockClient((request) async => http.Response(jsonEncode({'data': []}), 200));
  await app.providers.save(_provider);
  await tester.runAsync(() => app.providers.setKey('gem', 'sk-never-shown-1234'));
  await app.providers.save(_other);
  await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
  return app;
}

Future<void> show(WidgetTester tester, AppController app, [SettingsSection? section]) async {
  await tester.pumpWidget(ArceApp(app: app));
  await tester.pump();
  app.openSettings(section ?? SettingsSection.providers);
  await tester.pumpAndSettle();
}

/// A fake collaboration backend: the state is set by the test, the four actions are recorded.
class FakeSharing extends SharingController {
  FakeSharing(this._state);

  SharingState _state;
  final calls = <String>[];

  @override
  SharingState get state => _state;

  void set(SharingState state) {
    _state = state;
    notifyListeners();
  }

  @override
  Future<String> requestAccess(String owner) async {
    calls.add('request:$owner');
    return '申請しました';
  }

  @override
  Future<String> approve(String id) async {
    calls.add('approve:$id');
    return '許可しました';
  }

  @override
  Future<String> deny(String id) async {
    calls.add('deny:$id');
    return '断りました';
  }

  @override
  Future<String> revoke(String id) async {
    calls.add('revoke:$id');
    return '取り消しました';
  }
}

double _luminance(Color c) => c.computeLuminance();

double contrast(Color a, Color b) {
  final hi = _luminance(a) > _luminance(b) ? a : b;
  final lo = identical(hi, a) ? b : a;
  return (_luminance(hi) + 0.05) / (_luminance(lo) + 0.05);
}

void main() {
  _numberGuide();
  setUp(ArceDisclosure.memory.clear);

  group('Models page', () {
    testWidgets('MODEL-018 wide: the list and the provider are side by side; narrow: the provider is a screen of its own, and back returns to the list', (tester) async {
      setSize(tester, const Size(1280, 1000));
      final app = await appWithProvider(tester);
      await show(tester, app);
      await tester.tap(find.byKey(const ValueKey('provider-tile-gem')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('provider-tile-gem')), findsOneWidget, reason: 'wide: the list stays');
      expect(find.byKey(const ValueKey('provider-test')), findsOneWidget, reason: 'wide: the provider is beside it');

      setSize(tester, const Size(411, 1000));
      await tester.pumpWidget(const SizedBox());
      final narrow = await appWithProvider(tester);
      await show(tester, narrow);
      expect(find.byKey(const ValueKey('provider-tile-gem')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('provider-tile-gem')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('provider-test')), findsOneWidget);
      expect(find.byKey(const ValueKey('provider-tile-gem')), findsNothing, reason: 'narrow: the list is left for the provider');
      expect(find.byKey(const ValueKey('models-back')), findsNothing, reason: 'one back button on the page, not two');
      expect(find.byKey(const ValueKey('settings-back')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('settings-back')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('provider-tile-gem')), findsOneWidget, reason: 'back: the list again, still on モデル設定');
      await tester.tap(find.byKey(const ValueKey('settings-back')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('provider-tile-gem')), findsNothing, reason: 'back again: the list of settings pages');
    });

    testWidgets('MODEL-023 a provider has no model of its own: the list counts its models, its page has no 使う, and the header says モデル未設定 with no model chosen', (tester) async {
      setSize(tester, const Size(1280, 1000));
      final app = await appWithProvider(tester);
      await show(tester, app);
      final tile = find.byKey(const ValueKey('provider-tile-oth'));
      expect(find.descendant(of: tile, matching: find.text('2 件のモデル')), findsOneWidget);
      expect(find.descendant(of: tile, matching: find.text('flash')), findsNothing, reason: 'no model of the provider is named');
      await tester.tap(tile);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('provider-use')), findsNothing, reason: 'a model is chosen, not a provider');
      expect(find.text('答えに使う'), findsNothing);
      await app.providers.setActive('oth');
      expect(app.providers.modelUnset, isTrue);
      expect(app.modelLabelFor(null), 'モデル未設定');
    });

    testWidgets('MODEL-035 MODEL-037 MODEL-038 MODEL-046 a provider: the enable switch and a model switch are saved; the test says it worked with its time; the key is never shown', (tester) async {
      setSize(tester, const Size(1280, 1400));
      final app = await appWithProvider(tester);
      await show(tester, app);
      await tester.tap(find.byKey(const ValueKey('provider-tile-oth')));
      await tester.pumpAndSettle();

      expect(find.textContaining('sk-never-shown-1234'), findsNothing, reason: 'a saved key is not shown again');
      // the provider in use cannot be switched off
      await tester.tap(find.byKey(const ValueKey('provider-tile-gem')));
      await tester.pumpAndSettle();
      expect(find.textContaining('保存済み'), findsOneWidget, reason: 'a key that is saved says so, without its value');
      await tester.tap(find.byKey(const ValueKey('provider-enabled')));
      await tester.pumpAndSettle();
      expect(app.settings.value.disabledProviders, isEmpty);
      expect(find.textContaining('使用中のプロバイダは切れません'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('provider-tile-oth')));
      await tester.pumpAndSettle();
      

      await tester.tap(find.byKey(const ValueKey('provider-enabled')));
      await tester.pumpAndSettle();
      expect(app.settings.value.disabledProviders, ['oth']);
      await tester.tap(find.byKey(const ValueKey('provider-enabled')));
      await tester.pumpAndSettle();
      expect(app.settings.value.disabledProviders, isEmpty);

      await tester.ensureVisible(find.byKey(const ValueKey('model-switch-flash')));
      await tester.tap(find.byKey(const ValueKey('model-switch-flash')));
      await tester.pumpAndSettle();
      expect(app.settings.value.hiddenModels, ['oth|flash']);

      await tester.ensureVisible(find.byKey(const ValueKey('provider-test')));
      await tester.tap(find.byKey(const ValueKey('provider-test')));
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 300)));
      await tester.pumpAndSettle();
      final said = tester.widget<Text>(find.byKey(const ValueKey('provider-check'))).data!;
      expect(said, matches(RegExp(r'^つながりました · \d+ ms · 0 件のモデル$')));
      expect(find.textContaining('sk-never-shown-1234'), findsNothing);
      await tester.pump(const Duration(seconds: 30));
    });
  });

  group('search and keys', () {
    testWidgets('SET-019 a hit opens its page, opens the 詳細 it sits in, and leaves the search empty', (tester) async {
      setSize(tester, const Size(1280, 1000));
      final app = await appWithProvider(tester);
      await show(tester, app, SettingsSection.basic);
      expect(find.byKey(const ValueKey('field-localTopK')), findsNothing);
      await tester.enterText(find.byKey(const ValueKey('settings-search')), 'top_k');
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('settings-hit-0')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('settings-hit-0')));
      await tester.pump(const Duration(milliseconds: 400));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('field-localTopK')), findsOneWidget, reason: 'the 詳細 is open and the row is there');
      expect(tester.widget<ArceTextField>(find.byKey(const ValueKey('settings-search'))).controller.text, isEmpty);
    });

    testWidgets('SET-024 SET-025 "/" and Ctrl+K focus the search; "/" typed in a field is just a letter', (tester) async {
      setSize(tester, const Size(1280, 1000));
      final app = await appWithProvider(tester);
      await show(tester, app, SettingsSection.basic);
      EditableTextState search() => tester.state<EditableTextState>(find.descendant(of: find.byKey(const ValueKey('settings-search')), matching: find.byType(EditableText)));

      expect(search().widget.focusNode.hasFocus, isFalse);
      await tester.sendKeyEvent(LogicalKeyboardKey.slash);
      await tester.pump();
      expect(search().widget.focusNode.hasFocus, isTrue, reason: '"/" goes to the search');

      FocusManager.instance.primaryFocus?.unfocus();
      await tester.pump();
      expect(search().widget.focusNode.hasFocus, isFalse);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pump();
      expect(search().widget.focusNode.hasFocus, isTrue, reason: 'Ctrl+K goes to the search');
    });
  });

  group('Sharing page', () {
    testWidgets('SHARE-001 not connected: it says so, shows nothing, and the request button is off', (tester) async {
      setSize(tester, const Size(411, 1400));
      final app = await makeApp(tester);
      await show(tester, app, SettingsSection.sharing);
      expect(find.text('未接続'), findsOneWidget);
      expect(find.text('ゲスト'), findsOneWidget);
      expect(find.text('オーナー'), findsOneWidget);
      expect(find.text('承認待ち'), findsOneWidget);
      expect(find.text('許可中'), findsOneWidget);
      expect(tester.widget<SoftButton>(find.byKey(const ValueKey('share-request'))).onTap, isNull);
    });

    testWidgets('SHARE-008 SHARE-025 SHARE-038 a controller fills both sides; the four actions reach it', (tester) async {
      setSize(tester, const Size(411, 2000));
      final sharing = FakeSharing(SharingState(
        connected: true,
        sharedWithMe: const [SharedProvider(id: 's1', label: 'Team GPU', ownerName: 'Aki')],
        myRequests: [AccessRequest(id: 'r1', who: 'Mina', providerLabel: 'Home Ollama', at: DateTime(2026))],
        pendingRequests: [AccessRequest(id: 'p1', who: 'Ren', providerLabel: 'Gemini', at: DateTime(2026))],
        grants: const [AccessGrant(id: 'g1', guest: 'Sora', providerLabel: 'Gemini')],
      ));
      final app = await makeApp(tester);
      await tester.pumpWidget(MaterialApp(
        theme: buildTheme(Brightness.dark),
        home: ArceScope(app: app, child: Scaffold(body: SingleChildScrollView(child: SharingSettings(controller: sharing)))),
      ));
      await tester.pump();
      expect(find.text('接続中'), findsOneWidget);
      expect(find.text('Team GPU'), findsOneWidget);
      expect(find.textContaining('Aki'), findsOneWidget);
      expect(find.text('Mina'), findsOneWidget);
      expect(find.text('Ren'), findsOneWidget);
      expect(find.text('Sora'), findsOneWidget);

      await tester.tap(find.text('許可'));
      await tester.tap(find.text('断る'));
      await tester.tap(find.text('取り消す'));
      await tester.pump();
      expect(sharing.calls, ['approve:p1', 'deny:p1', 'revoke:g1']);

      await tester.tap(find.byKey(const ValueKey('share-request')));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(ArceTextField), 'aki@example.com');
      await tester.tap(find.text('申請する').last);
      await tester.pumpAndSettle();
      expect(sharing.calls.last, 'request:aki@example.com');

      sharing.set(const SharingState(connected: true));
      await tester.pump();
      expect(find.text('Ren'), findsNothing, reason: 'the page follows the controller');
      await tester.pump(const Duration(seconds: 30));
    });
  });

  group('look', () {
    test('dark: every text colour reads on every surface it sits on (WCAG AA, 4.5:1); the accent and status colours on the black', () {
      const c = ArceColors.dark;
      for (final (surfaceName, surface) in [('bg', c.bg), ('surface', c.surface), ('surface2', c.surface2)]) {
        for (final (inkName, ink) in [('ink', c.ink), ('muted', c.muted), ('faint', c.faint), ('accent', c.accent), ('green', c.green), ('red', c.red)]) {
          expect(contrast(ink, surface), greaterThanOrEqualTo(4.5), reason: '$inkName on $surfaceName');
        }
      }
      expect(contrast(c.onAccent, c.accent), greaterThanOrEqualTo(4.5), reason: 'text on the accent colour');
    });

    test('light (unchanged): the main text reads on every surface', () {
      const c = ArceColors.light;
      for (final surface in [c.bg, c.surface, c.surface2]) {
        expect(contrast(c.ink, surface), greaterThanOrEqualTo(4.5));
      }
    });

    test('the dark theme is black based, with controls rounded by about 10 dp', () {
      expect(ArceColors.dark.bg, const Color(0xFF000000));
      expect(ArceColors.radius, 10);
      expect(ArceColors.cardRadius, 10);
      expect(ArceColors.dark.accent, const Color(0xFF93A5E8));
    });
  });

  test('the seven pages are the seven the settings are sorted into', () {
    expect([for (final p in settingsPages) p.id], ['models', 'chat', 'search', 'look', 'data', 'share', 'adv']);
  });
}

void _numberGuide() {
  test('SET-040 number guide: the range of the guide values, what 0 means, and whether a value is outside', () {
    String limit(int v) => v == 0 ? '制限なし' : '$v';
    expect(NumberGuide.line(const [0, 300, 800, 1500, 3000], limit, ' 文字'), '目安 300〜3000 文字・0 は制限なし');
    expect(NumberGuide.line(const [1, 3, 5, 10, 20], (v) => '$v', ''), '目安 1〜20');
    expect(NumberGuide.line(const [0, 1, 2, 3], (v) => '$v', ''), '目安 0〜3', reason: '0 without a meaning of its own is one of the numbers');
    expect(NumberGuide.outside(0, const [0, 300, 3000]), isFalse);
    expect(NumberGuide.outside(500, const [0, 300, 3000]), isFalse, reason: 'between two guide values is inside');
    expect(NumberGuide.outside(5000, const [0, 300, 3000]), isTrue);
    expect(NumberGuide.outside(100, const [0, 300, 3000]), isTrue);
  });
}
