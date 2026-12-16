import 'package:arce_ai/services/linux_env.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('a key id becomes AINUM_SECRET_<ID>, as the command line names it', () {
    expect(secretEnvName('open-router.key'), 'AINUM_SECRET_OPEN_ROUTER_KEY');
    expect(secretEnvName('openai'), 'AINUM_SECRET_OPENAI');
    expect(secretEnvName('Gemini2'), 'AINUM_SECRET_GEMINI2');
    // only ASCII letters and digits stay: each other character (even one outside the BMP) is one `_`
    expect(secretEnvName('café ß😀'), 'AINUM_SECRET_CAF____');
    expect(legacySecretEnvName('openai'), 'ARCE_SECRET_OPENAI');
  });

  test('a terminal the user opens gets every provider key that has a value', () {
    final keys = {'openai': 'sk-test-123', 'local': '', 'groq': '  gsk-test-456  '};
    expect(userTerminalSecrets(keys.keys, (id) => keys[id] ?? ''), {
      'AINUM_SECRET_OPENAI': 'sk-test-123',
      'ARCE_SECRET_OPENAI': 'sk-test-123',
      'AINUM_SECRET_GROQ': 'gsk-test-456',
      'ARCE_SECRET_GROQ': 'gsk-test-456',
    });
  });

  test('names the Android side would refuse, or that two keys share, are left out', () {
    final keys = {
      'x' * 60: 'sk-test-long',
      'open-ai': 'sk-test-1',
      'open_ai': 'sk-test-2',
      'same-key': 'sk-test-3',
      'same_key': 'sk-test-3',
    };
    expect(userTerminalSecrets(keys.keys, (id) => keys[id]!), {'AINUM_SECRET_SAME_KEY': 'sk-test-3', 'ARCE_SECRET_SAME_KEY': 'sk-test-3'});
  });
}
