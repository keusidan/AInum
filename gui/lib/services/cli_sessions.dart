import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';

import '../data/cli_session_codec.dart';
import 'host.dart';
import 'session_store.dart';

export 'session_store.dart' show CliChanged, CliChanges;

/// The command line's session folder, which holds every conversation of the app too.
///
/// The command line keeps each session in `<id>.jsonl` there and is where conversations live. A chat
/// the command line answers (the app's turns through `app-server`, the terminal, `ainum -p`) is
/// written there by the command line alone, with a `reply` record per turn that says who answered and
/// how ([CliSession.ranOnCli]); the app only reads it back. A conversation the app answers itself (no
/// command line to run it) is written by the app (in the command line's format, plus `gui` and
/// `gui_meta` records that the command line skips), so it can be continued on either side. The app's
/// database stays as its copy for the history list and the search.
///
/// The folder is the command line's own: `$AINUM_HOME/data/sessions` when AINUM_HOME (or the older
/// ARCE_HOME) is set, else `ainum/sessions` (`arce/` before the command line moved it) in the system's
/// data folder (Linux: `$XDG_DATA_HOME` or `~/.local/share`; macOS:
/// `~/Library/Application Support`; Windows: `%APPDATA%`). On Android the command line runs in the
/// app's Linux environment, whose home is the folder `home` of the app's workspace. iOS and the
/// standalone browser version have no command line: their conversations stay in the app alone (the
/// browser version served by `ainum web` reaches that command line's folder through it).
///
/// This reads and writes the files itself, which the app does only where it has no `app-server` to ask
/// (see `AppServerSessions`).
class CliSessions implements SessionStore {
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
      // the command line runs as a program of the app (its commands see the folder as /workspace on Android)
      cwd: workspace?.path ?? '',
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
  static bool validId(String id) => validSessionId(id);

  String get _sep => Platform.pathSeparator;

  File fileOf(String id) => File('${dir.path}$_sep$id.jsonl');

  @override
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

  @override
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
    if (SessionWrite.isEmpty(snapshot)) return;
    final file = fileOf(id);
    final stamp = await _stampOf(file);
    final records = SessionWrite.records(
      id,
      snapshot,
      old: stamp == null ? null : await file.readAsString(),
      changedOutside: _stamps[id] != stamp,
      title: title,
      cwd: cwd,
      provider: provider,
      model: model,
      ref: ref,
    );
    if (records.isEmpty) return;
    await _append(file, records);
  }

  @override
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
      '${SessionWrite.lines(records)}\n',
      mode: FileMode.append,
      flush: true,
    );
    final stamp = await _stampOf(file);
    final id = file.uri.pathSegments.last.replaceAll(RegExp(r'\.jsonl$'), '');
    if (stamp != null) _stamps[id] = stamp;
    await _saveState();
  }

  @override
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

  @override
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

  @override
  void taken(CliChanged change) => _stamps[change.id] = change.stamp;

  @override
  void forget(Iterable<String> ids) => _stamps.removeWhere((id, _) => ids.contains(id));

  @override
  void markExported() => _exported = true;

  @override
  Future<void> save() => _saveState();

  @override
  Future<Set<String>> ids() async {
    final found = <String>{};
    if (!await dir.exists()) return found;
    await for (final entity in dir.list()) {
      if (entity is! File || !entity.path.endsWith('.jsonl')) continue;
      final name = entity.uri.pathSegments.last;
      final id = name.substring(0, name.length - '.jsonl'.length);
      if (validId(id)) found.add(id);
    }
    return found;
  }

  /// The folder as the system reports changes in it (created first, so there is one to watch). Only a
  /// PC reports them; the app watches nothing elsewhere.
  @override
  Stream<void> get changed {
    StreamSubscription<FileSystemEvent>? watch;
    late final StreamController<void> out;
    out = StreamController<void>(
      onListen: () async {
        try {
          await dir.create(recursive: true);
          if (!out.hasListener) return;
          watch = dir.watch().listen((_) => out.add(null), onError: out.addError);
        } catch (e) {
          out.addError(e);
        }
      },
      onCancel: () => watch?.cancel(),
    );
    return out.stream;
  }
}

/// A [SessionStore]'s stamps in a file (`cli_sessions.json` in the app's data folder).
class FileSessionState implements SessionStateStorage {
  FileSessionState(this.file);

  final File file;

  @override
  Future<String?> read() async => await file.exists() ? await file.readAsString() : null;

  @override
  Future<void> write(String text) async {
    await file.parent.create(recursive: true);
    await file.writeAsString(text);
  }
}
