import 'package:arce_ai_base/tokens.dart';
import 'package:test/test.dart';

void main() {
  test('ArceRgb converts to hex, ARGB, and parses valid hex strings', () {
    const c = ArceRgb(0x5D, 0x67, 0xE8);
    expect(c.toHex(), '#5D67E8');
    expect(c.argb, 0xFF5D67E8);
    expect(ArceRgb.tryFromHex('#5d67e8'), c);
    expect(ArceRgb.tryFromHex('  #5D67E8  '), c);
    expect(ArceRgb.tryFromHex('5D67E8'), isNull);
    expect(ArceRgb.tryFromHex('#GGGGGG'), isNull);
    expect(ArceRgb.tryFromHex('#12345'), isNull);
  });

  test('ArcePalette light and dark expose all 17 canonical token keys', () {
    final lightMap = ArcePalette.light.toMap();
    final darkMap = ArcePalette.dark.toMap();
    expect(lightMap, hasLength(17));
    expect(darkMap, hasLength(17));
    expect(lightMap.keys.toSet(), darkMap.keys.toSet());
    expect(ArcePalette.light.bg.toHex(), '#F6F7FA');
    expect(ArcePalette.dark.bg.toHex(), '#101116');
  });
}
