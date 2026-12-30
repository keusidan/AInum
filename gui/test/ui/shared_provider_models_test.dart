import 'dart:convert';

import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/services/app_controller.dart';
import 'package:arce_ai/services/sharing_guest.dart' show sharedNoCheckReason;
import 'package:arce_ai/ui/provider_widgets.dart';
import 'package:arce_ai/ui/sharing_state.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/widgets.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

import 'app_test.dart' show makeApp, setSize;

const _shared = ProviderConfig(
  id: 'shared-s1',
  label: '共有: Mina',
  baseUrl: 'https://relay.example/v1',
  models: [ModelConfig(id: 'm1', name: 'm1'), ModelConfig(id: 'm2', name: 'm2')],
  autoFetchModels: false,
);

const _own = ProviderConfig(
  id: 'gem',
  label: 'Gemini',
  baseUrl: 'https://gemini.example/v1beta/openai',
  models: [ModelConfig(id: 'flash', name: 'flash')],
);

/// What the sharing page knows: the controller only holds state, nothing here asks a network.
class _Sharing extends NotConnectedSharing {
  _Sharing(this._state);
  final SharingState _state;

  @override
  SharingState get state => _state;
}

SharingState _stateWithGrant() => SharingState(
      connected: true,
      sharedWithMe: [
        SharedProvider(
          id: 's1',
          label: '共有: Mina',
          ownerName: 'Mina',
          providerId: 'shared-s1',
          remainingTokens: 12000,
          budgetTokens: 50000,
          expiresAt: DateTime(2027, 3, 4, 5, 6),
        ),
      ],
    );

/// Counts every request that leaves the app.
class _Wire {
  final paths = <String>[];

  http.Client client() => MockClient.streaming((request, bodyStream) async {
        await bodyStream.drain<void>();
        paths.add(request.url.path);
        return http.StreamedResponse(
          Stream.value(utf8.encode('data: {"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n')),
          200,
          request: request,
        );
      });
}

Future<AppController> _appWith(WidgetTester tester, _Wire wire) async {
  final app = await makeApp(tester);
  app.providers.clientFactory = wire.client;
  await app.providers.save(_own);
  await app.providers.save(_shared);
  await tester.runAsync(() => app.providers.setKey('shared-s1', 'grant-token-for-test'));
  await tester.runAsync(() => app.providers.setKey('gem', 'key-for-test'));
  return app;
}

Future<void> _openModels(WidgetTester tester, AppController app) async {
  setSize(tester, const Size(1280, 3000));
  await tester.pumpWidget(ArceApp(app: app));
  await tester.pump();
  app.openSettings(SettingsSection.providers);
  await tester.pumpAndSettle();
}

TextField _field(WidgetTester tester, String title) => tester.widget<TextField>(find.descendant(of: find.byKey(ValueKey('commit-$title')), matching: find.byType(TextField)).first);

void main() {
  tearDown(() => SharingBackend.current = NotConnectedSharing());

  testWidgets('MODEL-026 the list: a shared provider carries the badge 共有, an own one does not', (tester) async {
    final app = await _appWith(tester, _Wire());
    await _openModels(tester, app);
    final badge = find.descendant(of: find.byKey(const ValueKey('provider-tile-shared-s1')), matching: find.byKey(const ValueKey('provider-shared-badge')));
    expect(badge, findsOneWidget);
    expect(find.descendant(of: badge, matching: find.text('共有')), findsOneWidget);
    expect(find.descendant(of: find.byKey(const ValueKey('provider-tile-gem')), matching: find.byKey(const ValueKey('provider-shared-badge'))), findsNothing);
    expect(find.descendant(of: find.byKey(const ValueKey('provider-tile-local')), matching: find.byKey(const ValueKey('provider-shared-badge'))), findsNothing);
  });

  testWidgets('MODEL-087 the pane of a shared provider: no API key row, the address cannot be edited, budget and end are shown from what the sharing page knows', (tester) async {
    SharingBackend.current = _Sharing(_stateWithGrant());
    final wire = _Wire();
    final app = await _appWith(tester, wire);
    await _openModels(tester, app);
    await tester.tap(find.byKey(const ValueKey('provider-tile-shared-s1')));
    await tester.pumpAndSettle();

    expect(find.byKey(const ValueKey('commit-APIキー')), findsNothing, reason: 'the token is never shown or typed');
    expect(find.text('APIキー'), findsNothing);
    expect(_field(tester, 'Base URL').readOnly, isTrue);
    expect(find.byKey(const ValueKey('commit-Base URL')), findsOneWidget);
    expect(find.text('Mina'), findsOneWidget);
    expect(find.text('12,000 / 50,000'), findsOneWidget);
    expect(find.text('3/4 05:06'), findsOneWidget);
    expect(wire.paths, isEmpty, reason: 'showing the budget asks nobody');

    // an own provider keeps the key row and an editable address
    await tester.tap(find.byKey(const ValueKey('provider-tile-gem')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('commit-APIキー')), findsOneWidget);
    expect(_field(tester, 'Base URL').readOnly, isFalse);
    expect(find.byKey(const ValueKey('shared-remaining')), findsNothing);
  });

  testWidgets('MODEL-087 the pane of a shared provider says when the budget is not known yet', (tester) async {
    final app = await _appWith(tester, _Wire());
    await _openModels(tester, app);
    await tester.tap(find.byKey(const ValueKey('provider-tile-shared-s1')));
    await tester.pumpAndSettle();
    expect(find.text('分かりません'), findsWidgets);
  });

  testWidgets('MODEL-087 the connection test and the model list are off for a shared provider, with the reason in the (i); nothing is sent', (tester) async {
    final wire = _Wire();
    final app = await _appWith(tester, wire);
    await _openModels(tester, app);
    await tester.tap(find.byKey(const ValueKey('provider-tile-shared-s1')));
    await tester.pumpAndSettle();

    final row = tester.widgetList<SettingRow>(find.byType(SettingRow)).firstWhere((r) => r.title == '接続テスト');
    expect(row.info, allOf(contains('確かめません'), contains('オーナーの予算')));
    final test = find.byKey(const ValueKey('provider-test'));
    expect(tester.widget<SoftButton>(test).onTap, isNull);
    await tester.tap(test, warnIfMissed: false);
    expect(tester.widget<SoftButton>(find.byKey(const ValueKey('provider-fetch-models'))).onTap, isNull);
    await tester.pump();
    expect(wire.paths, isEmpty);

    // an own provider can still be tested
    await tester.tap(find.byKey(const ValueKey('provider-tile-gem')));
    await tester.pumpAndSettle();
    expect(tester.widget<SoftButton>(find.byKey(const ValueKey('provider-test'))).onTap, isNotNull);
    expect(tester.widget<SoftButton>(find.byKey(const ValueKey('provider-fetch-models'))).onTap, isNotNull);
  });

  testWidgets('MODEL-030 the button of the list leaves out shared providers: with only those it is off', (tester) async {
    final app = await _appWith(tester, _Wire());
    await tester.runAsync(() => app.providers.remove('gem'));
    await _openModels(tester, app);
    expect(tester.widget<SoftButton>(find.byKey(const ValueKey('providers-check-configured'))).onTap, isNull);
  });

  testWidgets('MODEL-088 the editor of a shared provider: no key field, the address is read-only, no connection check, and saving keeps the token', (tester) async {
    final wire = _Wire();
    final app = await _appWith(tester, wire);
    setSize(tester, const Size(500, 1600));
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(Brightness.light),
      home: Builder(builder: (context) => Scaffold(body: Center(child: TextButton(onPressed: () => openProviderEditor(context, app, app.providers.byId('shared-s1')), child: const Text('open'))))),
    ));
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();

    expect(find.byKey(const ValueKey('provider-shared-note')), findsOneWidget);
    expect(find.text('APIキー'), findsNothing);
    expect(find.text('接続を確認'), findsNothing);
    expect(find.byKey(const ValueKey('provider-kind-json')), findsNothing, reason: 'the JSON form could change the address');
    final url = tester.widget<TextField>(find.widgetWithText(TextField, 'Base URL'));
    expect(url.readOnly, isTrue);
    expect(find.text('モデル一覧を自動で取得'), findsNothing);

    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(app.providers.keyOf('shared-s1'), 'grant-token-for-test', reason: 'saving must not erase the grant token');
    expect(app.providers.byId('shared-s1')!.baseUrl, 'https://relay.example/v1');
    expect(app.providers.byId('shared-s1')!.autoFetchModels, isFalse);
    await tester.pump(const Duration(seconds: 30));
    expect(wire.paths, isEmpty, reason: 'saving does not read the list of a shared provider');

    // an own provider's editor keeps everything
    await tester.pumpWidget(MaterialApp(
      theme: buildTheme(Brightness.light),
      home: Builder(builder: (context) => Scaffold(body: Center(child: TextButton(onPressed: () => openProviderEditor(context, app, app.providers.byId('gem')), child: const Text('open2'))))),
    ));
    await tester.tap(find.text('open2'));
    await tester.pumpAndSettle();
    expect(find.text('APIキー'), findsOneWidget);
    expect(find.text('接続を確認'), findsOneWidget);
    expect(tester.widget<TextField>(find.widgetWithText(TextField, 'Base URL')).readOnly, isFalse);
  });

  group('no automatic or manual availability check reaches a shared provider', () {
    testWidgets('choosing a shared model does not ask it, even with 選んだときに確かめる on', (tester) async {
      final wire = _Wire();
      final app = await _appWith(tester, wire);
      await app.settings.update((s) => s.copyWith(autoCheckSelectedModel: true));
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      wire.paths.clear();
      await app.providers.selectModel('shared-s1', 'm1');
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 300)));
      expect(wire.paths, isEmpty);
      await app.providers.selectModel('shared-s1', 'm2');
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 300)));
      expect(wire.paths, isEmpty);

      // the same setting still works for an own provider
      await app.providers.selectModel('gem', 'flash');
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 300)));
      expect(wire.paths, isNotEmpty, reason: 'the check itself is not broken');
      await tester.pump(const Duration(seconds: 30));
    });

    testWidgets('the manual ways (probe, check, the button of the list, reading the list) refuse and send nothing', (tester) async {
      final wire = _Wire();
      final app = await _appWith(tester, wire);
      await app.providers.selectModel('shared-s1', 'm1');
      await app.providers.setActiveModel('shared-s1', app.providers.byId('shared-s1')!.models.first.id);
      wire.paths.clear();
      late String probe;
      late Map<String, String> check;
      late String all;
      late (int?, String) read;
      await tester.runAsync(() async {
        probe = await app.probeModels('shared-s1', ['m1']);
        check = await app.checkModels('shared-s1', ['m1', 'm2'], refreshList: true);
        all = await app.checkConfiguredModels();
        read = await app.readModelList('shared-s1');
      });
      expect(probe, sharedNoCheckReason);
      expect(check, {'': sharedNoCheckReason});
      expect(all, sharedNoCheckReason);
      expect(read.$1, isNull);
      expect(read.$2, sharedNoCheckReason);
      expect(app.configuredModels(), isEmpty, reason: 'a shared model is not among the ones that are asked');
      expect(wire.paths, isEmpty);
    });

    testWidgets('the models that are set up leave out a shared one wherever it is chosen', (tester) async {
      final app = await _appWith(tester, _Wire());
      await app.settings.update((s) => s.copyWith(codingPlanEnabled: true, titleModel: 'shared-s1|m1', developerModel: 'gem|flash'));
      expect(app.configuredModels(), [('gem', 'flash')]);
    });
  });
}
