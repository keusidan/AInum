import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/ai/thinking_config.dart';
import 'package:arce_ai/ai/thinking_inference.dart';
import 'package:arce_ai/app.dart';
import 'package:arce_ai/ui/thinking_level_slider.dart';
import 'package:arce_ai/ui/thinking_sheet.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show makeApp, setSize;

ProviderConfig provider(ThinkingFormat format, {ThinkingMode mode = ThinkingMode.auto, String effort = ''}) => ProviderConfig(
      id: 'gem',
      label: 'Gemini',
      baseUrl: 'https://gemini.example/v1beta/openai',
      models: [ModelConfig(id: 'gemini-3.5-flash', name: 'flash', thinking: ThinkingConfig(format: format, mode: mode, effort: effort))],
    );

/// The slider under the chat's 思考 button: how much the model thinks, without the menu.
void main() {
  Future<void> open(WidgetTester tester, dynamic app) async {
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    // the slider is under the 思考 text button, which opens it
    expect(find.byType(ThinkingLevelSlider), findsNothing);
    await tester.tap(find.byKey(const ValueKey('tool-thinking')));
    await tester.pump();
  }

  /// Moves the thumb to the middle of step [step] of [steps] and lets go.
  Future<void> dragTo(WidgetTester tester, int step, int steps) async {
    final box = tester.getRect(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.byType(Slider)));
    // the track is inset by the thumb's overlay, so the ends of the track are a little inside the box
    const inset = 14.0;
    final width = box.width - 2 * inset;
    final x = box.left + inset + width * step / (steps - 1);
    await tester.tapAt(Offset(x, box.center.dy));
    await tester.pump(const Duration(milliseconds: 300));
  }

  testWidgets('COMP-034 an online model whose format names the levels: the steps are オフ・自動 and the levels; the one picked is saved to the model', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await app.providers.save(provider(ThinkingFormat.openaiEffort));
    await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
    await open(tester, app);

    expect(find.byType(ThinkingLevelSlider), findsOneWidget);
    expect(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.text('自動')), findsOneWidget, reason: 'nothing picked yet');
    final slider = tester.widget<Slider>(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.byType(Slider)));
    expect(slider.divisions, 4, reason: 'オフ・自動・低・中・高');

    // 高 is the last step
    await dragTo(tester, 4, 5);
    var saved = app.providers.byId('gem')!.models.single.thinking;
    expect((saved.mode, saved.effort), (ThinkingMode.on, 'high'));
    expect(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.text('高')), findsOneWidget);

    // オフ is the first
    await dragTo(tester, 0, 5);
    saved = app.providers.byId('gem')!.models.single.thinking;
    expect(saved.mode, ThinkingMode.off);
    expect(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.text('オフ')), findsOneWidget);

    // 自動 clears the effort again
    await dragTo(tester, 1, 5);
    saved = app.providers.byId('gem')!.models.single.thinking;
    expect((saved.mode, saved.effort), (ThinkingMode.auto, ''));
  });

  testWidgets('COMP-035 DeepSeek and Z.ai name 低・高・最大, not 中', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await app.providers.save(provider(ThinkingFormat.deepseekApi, mode: ThinkingMode.on, effort: 'max'));
    await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
    await open(tester, app);
    final slider = tester.widget<Slider>(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.byType(Slider)));
    expect(slider.divisions, 4, reason: 'オフ・自動・低・高・最大');
    expect(slider.value, 4, reason: 'max is the last step');
    expect(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.text('最大')), findsOneWidget);
  });

  testWidgets('COMP-036 a model with no format sends nothing: the slider is greyed out and a tap opens the menu', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await app.providers.save(provider(ThinkingFormat.none));
    await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
    await open(tester, app);

    final slider = tester.widget<Slider>(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.byType(Slider)));
    expect(slider.onChanged, isNull, reason: 'nothing to move');
    expect(find.text('未設定'), findsOneWidget);
    await tester.tap(find.byType(ThinkingLevelSlider));
    await tester.pump(const Duration(milliseconds: 400));
    expect(find.text('考える量'), findsOneWidget, reason: 'the menu, where the format is chosen');
    expect(app.providers.byId('gem')!.models.single.thinking.format, ThinkingFormat.none);
  });

  testWidgets('COMP-037 nothing tells how thinking is sent: the menu says to choose by hand', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await app.providers.save(provider(ThinkingFormat.none));
    await app.providers.setActiveModel('gem', app.providers.byId('gem')!.models.first.id);
    await open(tester, app);
    await tester.tap(find.byType(ThinkingLevelSlider));
    await tester.pump(const Duration(milliseconds: 400));
    expect(find.byKey(const ValueKey('thinking-guess-unknown')), findsOneWidget);
    expect(find.text(ThinkingInference.unknownMessage), findsOneWidget);
    expect(find.byKey(const ValueKey('thinking-probe')), findsOneWidget, reason: 'the 試して判定 button, sent only on a press');
  });

  testWidgets('COMP-038 a known address: the way is guessed, the slider moves, and choosing by hand is kept', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await app.providers.save(ProviderConfig(
      id: 'or',
      label: 'OpenRouter',
      baseUrl: 'https://openrouter.ai/api/v1',
      models: const [ModelConfig(id: 'qwen/qwen3-8b', name: 'qwen')],
    ));
    await app.providers.setActiveModel('or', app.providers.byId('or')!.models.first.id);
    await open(tester, app);
    final slider = tester.widget<Slider>(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.byType(Slider)));
    expect(slider.onChanged, isNotNull, reason: 'the guessed way names the levels');
    expect(slider.divisions, 4);
    // what is sent: the guess, while the saved setting stays unchosen
    expect(app.providers.buildActive()!.modelConfig!.thinking.format, ThinkingFormat.openRouter);
    expect(app.providers.byId('or')!.models.single.thinking.format, ThinkingFormat.none);

    showThinkingSheet(tester.element(find.byType(ThinkingLevelSlider)), app).ignore();
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    expect(find.byKey(const ValueKey('thinking-guess-line')), findsOneWidget);
    expect(find.text('送らない'), findsOneWidget);
    await tester.ensureVisible(find.text('送らない'));
    await tester.pump();
    await tester.tap(find.text('送らない'));
    await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
    await tester.pump(const Duration(milliseconds: 300));
    final saved = app.providers.byId('or')!.models.single.thinking;
    expect((saved.format, saved.manual), (ThinkingFormat.none, true));
    expect(app.providers.buildActive()!.modelConfig!.thinking.format, ThinkingFormat.none, reason: 'a hand-chosen 送らない is not guessed over');
  });

  testWidgets('COMP-039 the device model: the slider is 速度⇔精度, and the fast end says オフ', (tester) async {
    setSize(tester, const Size(411, 860));
    final app = await makeApp(tester);
    await open(tester, app);

    expect(app.providers.active, isNull, reason: 'no online model: the device model answers');
    expect(find.text('50%'), findsOneWidget, reason: 'the default 0.5');
    await dragTo(tester, 20, 21);
    expect(app.settings.value.speedAccuracy, closeTo(1.0, 0.001));
    expect(find.text('100%'), findsOneWidget);
    await dragTo(tester, 2, 21);
    expect(app.settings.value.speedAccuracy, closeTo(0.1, 0.001));
    expect(find.descendant(of: find.byType(ThinkingLevelSlider), matching: find.text('オフ')), findsOneWidget, reason: 'below 25% the device model does not think');
  });
}
