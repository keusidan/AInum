import 'dart:convert';

import 'package:arce_ai_base/ai.dart' show CliSettings;

/// The settings of the screen that the command line keeps when the app's chats run on it: whether a
/// command asks first, whether it asks after the model read something from outside, and how long a title
/// the model writes may be. They live in the command line's own keys of `settings.toml`, the ones it
/// reads for every turn, so the terminal and the app share them:
///
/// - "ask before a command" off is the rule `run_command` in `[permissions] allow` (and none in `ask`);
///   on is no such rule. Narrower rules the user wrote (`run_command(git status*)`) are left as they are.
///   A command with a redirection or `$(...)` still asks: the command line allows only plain commands by
///   a rule.
/// - "ask after outside content" is `[permissions] confirm_after_external`.
/// - the title length is the top-level `title_max_chars`.
class CliPermissions {
  const CliPermissions({required this.shellConfirm, required this.afterExternal, required this.titleMaxChars});

  final bool shellConfirm;
  final bool afterExternal;
  final int titleMaxChars;

  /// The command line's defaults: commands ask, they ask after outside content, titles up to 40 characters.
  static const defaults = CliPermissions(shellConfirm: true, afterExternal: true, titleMaxChars: 40);

  /// The rules that let every command run.
  static const _allowAll = ['run_command', 'run_command(*)'];

  /// The keys of the app's table `gui` these settings replace: they are not written there.
  static const guiKeys = ['shellConfirm', 'shellConfirmAlways', 'shellConfirmAfterExternal', 'titleMaxChars'];

  /// What [doc] says.
  factory CliPermissions.read(CliSettings doc) {
    final permissions = _map(doc.valueOf('permissions'));
    final allow = _list(permissions['allow']);
    final ask = _list(permissions['ask']);
    final allowsAll = allow.any(_allowAll.contains) && !ask.any(_allowAll.contains);
    final after = permissions['confirm_after_external'];
    final title = doc.valueOf('title_max_chars');
    return CliPermissions(
      shellConfirm: !allowsAll,
      afterExternal: after is bool ? after : defaults.afterExternal,
      titleMaxChars: title is int && title > 0 ? title : defaults.titleMaxChars,
    );
  }

  /// The table `permissions` of [doc] with these settings in it (everything else kept).
  Map<String, Object?> permissionsFor(CliSettings doc) {
    final permissions = _map(doc.valueOf('permissions'));
    final allow = [for (final r in _list(permissions['allow'])) if (!_allowAll.contains(r)) r];
    final ask = [for (final r in _list(permissions['ask'])) if (!shellConfirm || !_allowAll.contains(r)) r];
    if (!shellConfirm) {
      allow.add('run_command');
      ask.removeWhere(_allowAll.contains);
    }
    return {
      ...permissions,
      'allow': allow,
      'ask': ask,
      'confirm_after_external': afterExternal,
    };
  }

  /// [encoded] (the text [CliSettings.encode] gave for [doc]) with these settings written into it; null when
  /// that cannot be done safely (a value of a kind this does not write), so the caller leaves the file as it is.
  ///
  /// The text is the canonical one [CliSettings.encode] writes (the top-level values first, then one
  /// `[table]` after another), so the table `permissions` is taken out whole and written again at the end,
  /// and `title_max_chars` goes on the first line. The result is read back and checked before it is used.
  String? writeInto(String encoded, CliSettings doc) {
    final permissions = permissionsFor(doc);
    final body = StringBuffer();
    for (final e in permissions.entries) {
      final value = _toml(e.value);
      if (value == null || !RegExp(r'^[A-Za-z0-9_-]+$').hasMatch(e.key)) return null;
      body.writeln('${e.key} = $value');
    }
    final lines = const LineSplitter().convert(encoded);
    final kept = <String>[];
    var inTable = false;
    var skipping = false;
    for (final line in lines) {
      if (line.startsWith('[')) {
        inTable = true;
        final header = line.replaceAll(RegExp(r'[\[\]\s]'), '');
        skipping = header == 'permissions' || header.startsWith('permissions.');
        if (skipping) continue;
      }
      if (skipping) continue;
      if (!inTable && RegExp(r'^\s*title_max_chars\s*=').hasMatch(line)) continue;
      kept.add(line);
    }
    while (kept.isNotEmpty && kept.last.trim().isEmpty) {
      kept.removeLast();
    }
    // the table goes before the app's own table `gui`, which stays the last one of the file
    final block = ['[permissions]', ...const LineSplitter().convert(body.toString()), ''];
    final gui = kept.indexWhere((l) => l.trim() == '[gui]');
    if (gui < 0) {
      kept
        ..add('')
        ..addAll(block.take(block.length - 1));
    } else {
      kept.insertAll(gui, block);
    }
    final text = StringBuffer()..writeln('title_max_chars = $titleMaxChars');
    for (final line in kept) {
      text.writeln(line);
    }
    final out = text.toString();
    // what the file says after this must be what was meant, and everything else what it was
    try {
      final back = CliSettings.parse(out);
      if (jsonEncode(back.valueOf('permissions')) != jsonEncode(permissions)) return null;
      if (back.valueOf('title_max_chars') != titleMaxChars) return null;
      for (final key in const ['model', 'providers', 'fallback', 'fallback_enabled', 'gui', 'mode', 'agent']) {
        if (jsonEncode(back.valueOf(key)) != jsonEncode(doc.valueOf(key))) return null;
      }
    } catch (_) {
      return null;
    }
    return out;
  }

  bool sameAs(CliPermissions other) =>
      shellConfirm == other.shellConfirm && afterExternal == other.afterExternal && titleMaxChars == other.titleMaxChars;

  static Map<String, Object?> _map(Object? raw) =>
      raw is Map ? {for (final e in raw.entries) '${e.key}': e.value} : <String, Object?>{};

  static List<String> _list(Object? raw) => [
    if (raw is List)
      for (final r in raw)
        if (r is String) r,
  ];

  /// [value] as a TOML value; null for a kind this does not write (a table, a date).
  static String? _toml(Object? value) {
    if (value is bool || value is int) return '$value';
    if (value is double) return value.isFinite ? (value == value.roundToDouble() ? value.toStringAsFixed(1) : '$value') : null;
    // a JSON string is a TOML basic string (both escape the same characters)
    if (value is String) return jsonEncode(value);
    if (value is List) {
      final items = <String>[];
      for (final v in value) {
        final t = _toml(v);
        if (t == null) return null;
        items.add(t);
      }
      return '[${items.join(', ')}]';
    }
    return null;
  }
}

/// What the command line's tools may do without asking (its `mode`, `--mode`, `/mode`, Shift+Tab in the
/// terminal): `ask` asks before writing, running or sending; `auto-edit` writes files in the working folder
/// without asking; `plan` only reads; `yolo` asks nothing (deny rules still hold, and with one set a
/// command line that cannot be read in full asks).
abstract final class CliPermissionMode {
  /// In the order Shift+Tab goes through them.
  static const values = ['ask', 'auto-edit', 'plan', 'yolo'];

  /// [mode] in the command line's own spelling (it also takes `default`, `edit`, `auto`, ...).
  static String normal(String mode) => switch (mode.trim().toLowerCase().replaceAll('_', '-')) {
    'ask' || 'default' => 'ask',
    'auto-edit' || 'autoedit' || 'edit' => 'auto-edit',
    'plan' => 'plan',
    'yolo' || 'auto' || 'full' => 'yolo',
    final other => other,
  };

  /// The word the chat bar shows.
  static String label(String mode) => switch (mode) {
    'auto-edit' => '編集は自動',
    'plan' => '計画だけ',
    'yolo' => 'すべて許可',
    _ => '確認する',
  };

  /// What it means, in a sentence.
  static String note(String mode) => switch (mode) {
    'auto-edit' => '作業フォルダーのファイルは確認せずに書きます。コマンドは確認します',
    'plan' => '読むだけで、ファイルを書かずコマンドも実行しません',
    'yolo' => '何も確認しません（拒否のルールは守り、拒否のルールがあると、読み切れないコマンドの行だけは確認します）',
    _ => 'ファイルを書く・コマンドを実行する・送る前に確認します',
  };

  /// The one after [mode].
  static String next(String mode) => values[(values.indexOf(normal(mode)) + 1) % values.length];
}

/// The command line's own rules of `[permissions]`: `allow` runs a tool without asking, `ask` always asks,
/// `deny` never lets it run. A rule is `tool` or `tool(pattern)`, the pattern a glob over the command, the
/// path or the host (`run_command(git status*)`, `write_file(src/**)`, `http_request(api.example.com)`). Deny
/// wins over the others, ask over allow.
class CliRules {
  const CliRules({this.allow = const [], this.ask = const [], this.deny = const []});

  final List<String> allow;
  final List<String> ask;
  final List<String> deny;

  int get count => allow.length + ask.length + deny.length;

  /// What [doc] says.
  factory CliRules.read(CliSettings doc) {
    final p = CliPermissions._map(doc.valueOf('permissions'));
    return CliRules(allow: CliPermissions._list(p['allow']), ask: CliPermissions._list(p['ask']), deny: CliPermissions._list(p['deny']));
  }

  /// Writes these rules into [doc] (the rest of `[permissions]` kept).
  void writeTo(CliSettings doc) {
    doc
      ..setAt(const ['permissions', 'allow'], allow)
      ..setAt(const ['permissions', 'ask'], ask)
      ..setAt(const ['permissions', 'deny'], deny);
  }

  /// The rules of [text], one to a line (empty lines and spaces around a rule left out).
  static List<String> lines(String text) => [
    for (final l in text.split('\n'))
      if (l.trim().isNotEmpty) l.trim(),
  ];

  static final _rule = RegExp(r'^[A-Za-z0-9_.\-]+(\(.*\))?$');

  /// The first rule of [rules] the command line cannot read (it would warn and leave it out), or null.
  static String? invalid(List<String> rules) {
    for (final r in rules) {
      if (!_rule.hasMatch(r)) return r;
    }
    return null;
  }

  bool sameAs(CliRules other) =>
      jsonEncode(allow) == jsonEncode(other.allow) && jsonEncode(ask) == jsonEncode(other.ask) && jsonEncode(deny) == jsonEncode(other.deny);
}
