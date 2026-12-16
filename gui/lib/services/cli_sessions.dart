import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';

import '../data/cli_session_codec.dart';
import 'host.dart';

/// The command line's session folder, which holds every conversation of the app too.
///
/// The command line keeps each session in `<id>.jsonl` there and is where conversations live: the
/// app writes each conversation it saves into the folder (in the command line's format, plus records
/// of its own that the command line skips), and reads back what the command line wrote, so a
/// conversation can be continued on either side. The app's database stays as its copy for the
/// history list and the search.
///
/// The folder is the command line's own: `$AINUM_HOME/data/sessions` when AINUM_HOME (or the older
/// ARCE_HOME) is set, else `ainum/sessions` (`arce/` before the command line moved it) in the system's
/// data folder (Linux: `$XDG_DATA_HOME` or `~/.local/share`; macOS:
/// `~/Library/Application Support`; Windows: `%APPDATA%`). On Android the command line runs in the
/// app's Linux environment, whose home is the folder `home` of the app's workspace. iOS and the
/// browser have no command line: their conversations stay in the app alone.
class CliSessions {
  CliSessions(this.dir, {required this.stateFile, this.cwd = ''});

  /// The session folder.
  final Directory dir;

  /// Where the app notes what it last read or wrote of each file, so it reads a file again only
  /// when it changed.
  final File stateFile;

  /// The folder a conversation started in the app is said to belong to (the workspace as the
  /// command line sees it).
  final String cwd;

  Map<String, String> _stamps = {};
  bool _exported = false;
  bool _loaded = false;

  /// The folder for this device, or null where there is none (iOS, the web, and widget tests, which
  /// must never read or change the real folder of the machine they run on).
  static CliSessions? detect({required Directory support, Directory? androidWorkspace, Directory? workspace}) {
    if (Host.web || Host.inFlutterTest || Host.isIOS) return null;
    final path = resolvePath(
      os: Platform.operatingSystem,
      env: Platform.environment,
      androidWorkspace: androidWorkspace?.path,
    );
    if (path == null) return null;
    return CliSessions(
      Directory(path),
      stateFile: File('${support.path}${Platform.pathSeparator}cli_sessions.json'),
      // the command line on Android sees the workspace as /workspace
      cwd: Host.isAndroid ? '/workspace' : (workspace?.path ?? ''),
    );
  }

  /// Where the command line keeps its sessions on [os] (as `Platform.operatingSystem` names it),
  /// with the environment [env]; null where there is no command line.
  static String? resolvePath({
    required String os,
    required Map<String, String> env,
    String? androidWorkspace,
    bool Function(String path)? exists,
  }) {
    final there = exists ?? (String path) => Directory(path).existsSync();
    final windows = os == 'windows';
    String join(List<String> parts) => parts.join(windows ? r'\' : '/');
    String? value(String name) {
      final v = env[name];
      return v == null || v.isEmpty ? null : v;
    }

    // the command line's folder is `ainum`; an older one is still `arce` until it moves it
    String named(String base) => !there(join([base, 'ainum'])) && there(join([base, 'arce'])) ? 'arce' : 'ainum';

    switch (os) {
      case 'android':
        // the environment's HOME is /workspace/home and it clears every other variable
        if (androidWorkspace == null || androidWorkspace.isEmpty) return null;
        final base = join([androidWorkspace, 'home', '.local', 'share']);
        return join([base, named(base), 'sessions']);
      case 'linux' || 'macos' || 'windows':
        final ainumHome = value('AINUM_HOME') ?? value('ARCE_HOME');
        if (ainumHome != null) return join([ainumHome, 'data', 'sessions']);
        final String? data;
        if (os == 'linux') {
          final xdg = value('XDG_DATA_HOME');
          // a relative XDG_DATA_HOME is ignored, as the specification says
          final home = value('HOME');
          data = xdg != null && xdg.startsWith('/') ? xdg : (home == null ? null : join([home, '.local', 'share']));
        } else if (os == 'macos') {
          final home = value('HOME');
          data = home == null ? null : join([home, 'Library', 'Application Support']);
        } else {
          data = value('APPDATA');
        }
        return data == null ? null : join([data, named(data), 'sessions']);
      default:
        return null;
    }
  }

  /// Whether [id] can be a session file's name (the command line's own rule for ids).
  static bool validId(String id) => RegExp(r'^[a-z0-9][a-z0-9_.\-]{0,63}$').hasMatch(id);

  String get _sep => Platform.pathSeparator;

  File fileOf(String id) => File('${dir.path}$_sep$id.jsonl');

  /// Whether every conversation the app had before the folder was shared has been written there.
  bool get exported => _exported;

  Future<void> _load() async {
    if (_loaded) return;
    _loaded = true;
    try {
      if (!await stateFile.exists()) return;
      final json = jsonDecode(await stateFile.readAsString());
      if (json is! Map) return;
      // another folder than the one noted (AINUM_HOME changed): start over, and lose nothing
      if (json['dir'] != dir.path) return;
      _exported = json['exported'] == true;
      final files = json['files'];
      if (files is Map) {
        _stamps = {
          for (final e in files.entries)
            if (e.key is String && e.value is String) e.key as String: e.value as String,
        };
      }
    } catch (e) {
      debugPrint('could not read ${stateFile.path}: $e');
    }
  }

  Future<void> _saveState() async {
    try {
      await stateFile.parent.create(recursive: true);
      await stateFile.writeAsString(jsonEncode({'dir': dir.path, 'exported': _exported, 'files': _stamps}));
    } catch (e) {
      debugPrint('could not write ${stateFile.path}: $e');
    }
  }

  static Future<String?> _stampOf(File file) async {
    try {
      final stat = await file.stat();
      if (stat.type == FileSystemEntityType.notFound) return null;
      return '${stat.modified.millisecondsSinceEpoch}:${stat.size}';
    } on FileSystemException {
      return null;
    }
  }

  /// Writes what changed in the app's conversation [id] since the file was written: the new model
  /// messages (or the whole history when it was changed rather than continued), what the screen
  /// shows, the title, and who answered.
  ///
  /// When the command line has added to the conversation since the app last read it and the app
  /// has nothing past that, nothing is written: the app has not caught up yet and would otherwise
  /// cut off what the command line wrote.
  Future<void> write(
    String id,
    Map<String, Object?> snapshot, {
    required String title,
    String? provider,
    String? model,
    String? ref,
  }) async {
    if (!validId(id)) return;
    await _load();
    final turns = _maps(snapshot['history']);
    final messages = _maps(snapshot['messages']);
    if (messages.isEmpty) return;
    final file = fileOf(id);
    final stamp = await _stampOf(file);
    final records = <Map<String, Object?>>[];

    if (stamp == null) {
      final history = CliSessionCodec.toCliMessages(turns);
      final first = messages.first['time'];
      records
        ..add(CliSessionCodec.metaRecord(
          id: id,
          created: _rfc3339(first is int ? DateTime.fromMillisecondsSinceEpoch(first) : DateTime.now()),
          cwd: cwd,
          model: model ?? '',
        ))
        ..add(CliSessionCodec.titleRecord(title))
        ..addAll(history.map(CliSessionCodec.msgRecord))
        ..add(CliSessionCodec.guiMetaRecord(provider: provider, model: model, ref: ref))
        ..add(CliSessionCodec.guiRecord(from: 0, hist: history.length, messages: messages));
    } else {
      final old = CliSessionCodec.parse(await file.readAsString());
      final fileTurns = CliSessionCodec.toGuiHistory(old.history);
      final common = CliSessionCodec.commonTurns(fileTurns, turns);
      final changedOutside = _stamps[id] != stamp;
      var hist = old.history.length;
      if (common == fileTurns.length && common == turns.length) {
        // the same history
      } else if (common == turns.length && changedOutside) {
        // the command line went on and the app has not read it yet: leave the file alone
        return;
      } else if (common == fileTurns.length && !CliSessionCodec.hasOpenCalls(old.history)) {
        final tail = CliSessionCodec.toCliMessages(turns.sublist(common), firstIndex: common);
        records.addAll(tail.map(CliSessionCodec.msgRecord));
        hist += tail.length;
      } else {
        final all = CliSessionCodec.toCliMessages(turns);
        records.add(CliSessionCodec.replaceRecord(all));
        hist = all.length;
      }
      final shown = old.display ?? const <Map<String, Object?>>[];
      final from = old.display == null ? 0 : CliSessionCodec.commonMessages(shown, messages);
      if (from < shown.length || from < messages.length || old.display == null || hist != old.covered) {
        records.add(CliSessionCodec.guiRecord(from: from, hist: hist, messages: messages.sublist(from)));
      }
      if (provider != old.provider || model != old.modelId || ref != old.modelRef) {
        records.add(CliSessionCodec.guiMetaRecord(provider: provider, model: model, ref: ref));
      }
      if (title.isNotEmpty && title != old.title) records.add(CliSessionCodec.titleRecord(title));
    }
    if (records.isEmpty) return;
    await _append(file, records);
  }

  /// Notes a new title for [id], when the folder has its file.
  Future<void> rename(String id, String title) async {
    if (!validId(id)) return;
    await _load();
    final file = fileOf(id);
    final stamp = await _stampOf(file);
    if (stamp == null) return;
    final unseen = _stamps[id] != stamp;
    await _append(file, [CliSessionCodec.titleRecord(title)]);
    // a change the app has not read yet stays to be read
    if (unseen) {
      _stamps.remove(id);
      await _saveState();
    }
  }

  Future<void> _append(File file, List<Map<String, Object?>> records) async {
    await dir.create(recursive: true);
    await file.writeAsString(
      '${records.map(CliSessionCodec.line).join('\n')}\n',
      mode: FileMode.append,
      flush: true,
    );
    final stamp = await _stampOf(file);
    final id = file.uri.pathSegments.last.replaceAll(RegExp(r'\.jsonl$'), '');
    if (stamp != null) _stamps[id] = stamp;
    await _saveState();
  }

  /// Moves the session [id] (its file, and its folder of file backups) into `.trash` in the session
  /// folder, where the command line does not look.
  Future<void> trash(String id) async {
    if (!validId(id)) return;
    await _load();
    final trash = Directory('${dir.path}$_sep.trash');
    final suffix = DateTime.now().millisecondsSinceEpoch;
    Future<void> move(FileSystemEntity entity, String name) async {
      if (!await entity.exists()) return;
      await trash.create(recursive: true);
      var target = '${trash.path}$_sep$name';
      if (await FileSystemEntity.type(target) != FileSystemEntityType.notFound) {
        target = '${trash.path}$_sep$suffix-$name';
      }
      await entity.rename(target);
    }

    try {
      await move(fileOf(id), '$id.jsonl');
      await move(Directory('${dir.path}$_sep$id'), id);
    } catch (e) {
      debugPrint('could not move session $id to the trash: $e');
    }
    _stamps.remove(id);
    await _saveState();
  }

  /// The sessions whose file changed since the app last read or wrote it, with what each holds now,
  /// and the ids whose file is gone.
  Future<CliChanges> changes({Set<String> skip = const {}}) async {
    await _load();
    final changed = <CliChanged>[];
    final seen = <String>{};
    if (await dir.exists()) {
      await for (final entity in dir.list()) {
        if (entity is! File || !entity.path.endsWith('.jsonl')) continue;
        final name = entity.uri.pathSegments.last;
        final id = name.substring(0, name.length - '.jsonl'.length);
        if (!validId(id)) continue;
        seen.add(id);
        if (skip.contains(id)) continue;
        final stamp = await _stampOf(entity);
        if (stamp == null || _stamps[id] == stamp) continue;
        try {
          final session = CliSessionCodec.parse(await entity.readAsString());
          final modified = (await entity.stat()).modified;
          changed.add(CliChanged(id, session, modified, stamp));
        } catch (e) {
          debugPrint('could not read session $id: $e');
        }
      }
    }
    final gone = [
      for (final id in _stamps.keys)
        if (!seen.contains(id) && !skip.contains(id)) id,
    ];
    return CliChanges(changed, gone);
  }

  /// Notes that [change] has been taken into the app.
  void taken(CliChanged change) => _stamps[change.id] = change.stamp;

  /// Forgets the files that are gone.
  void forget(Iterable<String> ids) => _stamps.removeWhere((id, _) => ids.contains(id));

  /// Notes that the conversations the app had before have all been written to the folder.
  void markExported() => _exported = true;

  Future<void> save() => _saveState();

  /// [at] as the command line writes times: `2026-12-16T19:45:00.123+09:00`.
  static String _rfc3339(DateTime at) {
    final local = at.toLocal();
    final offset = local.timeZoneOffset;
    final sign = offset.isNegative ? '-' : '+';
    final minutes = offset.inMinutes.abs();
    String two(int n) => n.toString().padLeft(2, '0');
    final base = local.toIso8601String();
    // toIso8601String of a local time has no zone; it may carry microseconds
    final trimmed = base.contains('.') ? base.substring(0, base.indexOf('.') + 4) : base;
    return '$trimmed$sign${two(minutes ~/ 60)}:${two(minutes % 60)}';
  }

  static List<Map<String, Object?>> _maps(Object? value) => [
        for (final entry in (value as List? ?? const []))
          if (entry is Map) entry.cast<String, Object?>(),
      ];
}

/// A session file the app has not read in its present state.
class CliChanged {
  const CliChanged(this.id, this.session, this.modified, this.stamp);

  final String id;
  final CliSession session;
  final DateTime modified;
  final String stamp;
}

class CliChanges {
  const CliChanges(this.changed, this.gone);

  final List<CliChanged> changed;

  /// Sessions the app had read or written whose file is no longer in the folder.
  final List<String> gone;
}
