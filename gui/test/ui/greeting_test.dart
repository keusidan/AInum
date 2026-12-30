import 'package:arce_ai/app.dart';
import 'package:arce_ai/ui/greeting.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show makeApp, setSize;

void main() {
  tearDown(() => greetingClock = DateTime.now);

  DateTime at(int hour, [int minute = 0]) => DateTime(2026, 12, 16, hour, minute);

  test('CHAT-001 each hour falls in its part of the day', () {
    expect(dayPartOf(at(0)), DayPart.lateNight);
    expect(dayPartOf(at(4, 59)), DayPart.lateNight);
    expect(dayPartOf(at(5)), DayPart.earlyMorning);
    expect(dayPartOf(at(7, 59)), DayPart.earlyMorning);
    expect(dayPartOf(at(8)), DayPart.morning);
    expect(dayPartOf(at(10, 59)), DayPart.morning);
    expect(dayPartOf(at(11)), DayPart.afternoon);
    expect(dayPartOf(at(16, 59)), DayPart.afternoon);
    expect(dayPartOf(at(17)), DayPart.evening);
    expect(dayPartOf(at(19, 59)), DayPart.evening);
    expect(dayPartOf(at(20)), DayPart.night);
    expect(dayPartOf(at(23, 59)), DayPart.night);
  });

  test('CHAT-001 every part of the day has lines, and the pick chooses among them', () {
    for (final part in DayPart.values) {
      expect(greetings[part], isNotEmpty, reason: part.name);
    }
    expect(greetingFor(at(2), 0), greetings[DayPart.lateNight]![0]);
    expect(greetingFor(at(6), 1), greetings[DayPart.earlyMorning]![1]);
    expect(greetingFor(at(13), 5), greetings[DayPart.afternoon]![5 % greetings[DayPart.afternoon]!.length]);
    expect(greetingFor(at(21), -3), isIn(greetings[DayPart.night]!));
  });

  testWidgets('CHAT-001 an empty conversation is greeted for the time of day', (tester) async {
    greetingClock = () => at(2, 30);
    setSize(tester, const Size(1280, 800));
    final app = await makeApp(tester);
    await tester.pumpWidget(ArceApp(app: app));
    await tester.pump();
    final line = tester.widget<Text>(find.byKey(const ValueKey('welcome-greeting'))).data;
    expect(line, isIn(greetings[DayPart.lateNight]!));
  });
}
