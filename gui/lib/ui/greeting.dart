/// The one line that greets the user above an empty conversation, chosen by the time of day.
library;

/// The parts of a day that have their own greetings.
enum DayPart {
  /// 0:00 to 4:59.
  lateNight,

  /// 5:00 to 7:59.
  earlyMorning,

  /// 8:00 to 10:59.
  morning,

  /// 11:00 to 16:59.
  afternoon,

  /// 17:00 to 19:59.
  evening,

  /// 20:00 to 23:59.
  night,
}

DayPart dayPartOf(DateTime time) {
  final h = time.hour;
  if (h < 5) return DayPart.lateNight;
  if (h < 8) return DayPart.earlyMorning;
  if (h < 11) return DayPart.morning;
  if (h < 17) return DayPart.afternoon;
  if (h < 20) return DayPart.evening;
  return DayPart.night;
}

const Map<DayPart, List<String>> greetings = {
  DayPart.lateNight: [
    '夜更かしですね。何を考えましょうか。',
    'こんな時間まで、おつかれさまです。',
    '静かな夜ですね。ゆっくり話しましょう。',
  ],
  DayPart.earlyMorning: [
    '早起きですね。今日は何から始めましょうか。',
    'おはようございます。朝早くからおつかれさまです。',
  ],
  DayPart.morning: [
    'おはようございます。今日は何を調べましょうか。',
    'おはようございます。今日も一緒にやっていきましょう。',
  ],
  DayPart.afternoon: [
    'こんにちは。何を考えましょうか。',
    'こんにちは。気になっていることはありますか。',
  ],
  DayPart.evening: [
    'おつかれさまです。夕方ですね。',
    'こんばんは。今日はどんな一日でしたか。',
  ],
  DayPart.night: [
    'こんばんは。今夜は何を考えましょうか。',
    'こんばんは。一日おつかれさまです。',
  ],
};

/// The greeting for [time]; [pick] chooses among the lines of that part of the day, so the same screen keeps its
/// line while it is shown.
String greetingFor(DateTime time, int pick) {
  final lines = greetings[dayPartOf(time)]!;
  return lines[pick.abs() % lines.length];
}

/// The clock the greeting is read from; tests set it.
DateTime Function() greetingClock = DateTime.now;
