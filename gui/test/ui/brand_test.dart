import 'dart:io';

import 'package:arce_ai/app.dart';
import 'package:arce_ai/ui/shell_parts.dart' show AinumLogo;
import 'package:arce_ai/ui/widgets.dart';
import 'package:flutter/material.dart' show AssetImage, Image, Size, ValueKey;
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show makeApp, setSize;

void main() {
  testWidgets('NAV-022 the product is called AInum on the screen, with the AInum mark, and the old name is not shown', (tester) async {
    setSize(tester, const Size(1280, 900));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    expect(find.text('AInum'), findsWidgets);
    expect(find.textContaining('ARCE'), findsNothing);
    expect(find.byType(AinumLogo), findsOneWidget, reason: 'the header shows the AInum logo image; the mark is for the start screen');
    final logo = tester.widget<Image>(find.byKey(const ValueKey('ainum-logo')));
    expect((logo.image as AssetImage).assetName, anyOf(AinumLogo.lightAsset, AinumLogo.darkAsset));
    for (final asset in [AinumLogo.lightAsset, AinumLogo.darkAsset]) {
      expect(File(asset).existsSync(), isTrue, reason: '$asset is the logo that was handed over (brand/ainum-logo.png), cut to its edges');
    }
    expect(File(AinumMark.asset).existsSync(), isTrue);
    expect(File('pubspec.yaml').readAsStringSync(), contains('assets/brand/'), reason: 'the mark is a declared asset');
  });

  test('pubspec: the version is at least 2.0.0 and the number after + is the one the release workflow derives from it', () {
    final match = RegExp(r'^version:\s*(\d+)\.(\d+)\.(\d+)\+(\d+)\s*$', multiLine: true).firstMatch(File('pubspec.yaml').readAsStringSync())!;
    final (major, minor, patch, build) = (int.parse(match[1]!), int.parse(match[2]!), int.parse(match[3]!), int.parse(match[4]!));
    expect(major * 1000000 + minor * 1000 + patch, greaterThanOrEqualTo(2000000), reason: 'AInum starts at 2.0.0');
    expect(build, major * 1000000 + minor * 1000 + patch);
  });
}
