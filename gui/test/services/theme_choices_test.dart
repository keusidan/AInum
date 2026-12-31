import 'package:arce_ai/core/settings_spec.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai_base/tokens.dart' as tokens show ArceTheme;
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('SET-118 every theme is a choice; the own three follow AInum with Japanese names, and AInum stays the default', () {
    final spec = AgentSettings.specs['themeName']!;
    expect(spec.choices, [for (final t in tokens.ArceTheme.all) t.id]);
    expect(spec.choices.take(4), ['ainum', 'universal', 'contrast', 'soft']);
    expect([for (final id in ['universal', 'contrast', 'soft']) spec.choiceLabels[id]], ['ユニバーサル', '高コントラスト', 'やわらか']);
    for (final id in ['universal', 'contrast', 'soft']) {
      expect(tokens.ArceTheme.byId(id).light, isNotNull, reason: '$id has a light side too');
    }
    expect(const AppSettings().themeName, tokens.ArceTheme.defaultId);
  });
}
