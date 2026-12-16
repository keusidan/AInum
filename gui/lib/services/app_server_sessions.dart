import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../data/cli_session_codec.dart';
import 'app_server.dart';
import 'session_store.dart';

/// The command line's sessions folder through its `app-server`: the app never opens a session file
/// itself, it asks the command line to list, read, append to, rename and delete them.
///
/// What is written is decided as `CliSessions` decides it ([SessionWrite.records]), from the text
/// `sessions/read` gives. The write names the revision that was read, so the command line refuses it
/// (a conflict) when the file changed in between; then the file is read and the decision made once
/// more: a change the app only adds to goes through, and otherwise the app holds its write back until
/// it has read what the other side wrote.
///
/// The stamps are the command line's revisions (`<mtime ms>:<size>`, the stamps `CliSessions` keeps),
/// kept as `CliSessions` keeps them (see [state]), so nothing is read again after a switch from one to
/// the other when the folder is the same.
class AppServerSessions implements SessionStore {
  AppServerSessions(this._client, {required this.state, this.cwd = ''});

  final AppServerClient _client;

  /// Where the stamps are kept between starts: `cli_sessions.json` in the app's data folder, or the
  /// browser's storage ([PrefsSessionState]).
  final SessionStateStorage state;

  /// The folder a conversation started in the app is said to belong to (the workspace as the
  /// command line sees it).
  final String cwd;

  Map<String, String> _stamps = {};
  bool _exported = false;
  bool _loaded = false;
  String? _dir;

  /// The sessions folder as the command line sees it; null until it has been asked.
  String? get dir => _dir;

  @override
  bool get exported => _exported;

  Future<void> _load() async {
    if (_loaded) return;
    // the folder the stamps belong to; when the command line cannot be asked, this is tried again
    await _list();
    _loaded = true;
    try {
      final text = await state.read();
      if (text == null) return;
      final json = jsonDecode(text);
      if (json is! Map) return;
      // another folder than the one noted (AINUM_HOME changed): start over, and lose nothing
      if (json['dir'] != _dir) return;
      _exported = json['exported'] == true;
      final files = json['files'];
      if (files is Map) {
        _stamps = {
          for (final e in files.entries)
            if (e.key is String && e.value is String) e.key as String: e.value as String,
        };
      }
    } catch (e) {
      debugPrint('could not read the session stamps: $e');
    }
  }

  Future<void> _saveState() async {
    try {
      await state.write(jsonEncode({'dir': _dir, 'exported': _exported, 'files': _stamps}));
    } catch (e) {
      debugPrint('could not write the session stamps: $e');
    }
  }

  /// The session files in the folder, with their revisions.
  Future<Map<String, _Entry>> _list() async {
    final r = await _client.call('sessions/list');
    if (r is! Map) throw AppServerException('sessions/list: no answer');
    final dir = r['dir'];
    if (dir is String) _dir = dir;
    final sessions = r['sessions'];
    return {
      if (sessions is List)
        for (final s in sessions)
          if (s is Map && s['id'] is String && validSessionId(s['id'] as String))
            s['id'] as String: _Entry(s['revision'] as String?, _time(s['modified'])),
    };
  }

  /// The text of the file [id] and its revision; a null text when there is no file.
  Future<({String? text, String? revision, DateTime? modified})> _read(String id) async {
    final r = await _client.call('sessions/read', {'id': id});
    if (r is! Map) throw AppServerException('sessions/read: no answer');
    final text = r['text'];
    if (text is! String) return (text: null, revision: null, modified: null);
    return (text: text, revision: r['revision'] as String?, modified: _time(r['modified']));
  }

  static DateTime? _time(Object? ms) => ms is num ? DateTime.fromMillisecondsSinceEpoch(ms.toInt()) : null;

  static String? _revisionOf(Object? answer) => answer is Map ? answer['revision'] as String? : null;

  @override
  Future<void> write(
    String id,
    Map<String, Object?> snapshot, {
    required String title,
    String? provider,
    String? model,
    String? ref,
  }) async {
    if (!validSessionId(id)) return;
    await _load();
    if (SessionWrite.isEmpty(snapshot)) return;
    for (var attempt = 0;; attempt++) {
      final file = await _read(id);
      final records = SessionWrite.records(
        id,
        snapshot,
        old: file.text,
        changedOutside: _stamps[id] != file.revision,
        title: title,
        cwd: cwd,
        provider: provider,
        model: model,
        ref: ref,
      );
      if (records.isEmpty) return;
      try {
        final done = await _client.call('sessions/append', {
          'id': id,
          'text': SessionWrite.lines(records),
          'baseRevision': file.revision,
        });
        final revision = _revisionOf(done);
        if (revision != null) _stamps[id] = revision;
        await _saveState();
        return;
      } on AppServerException catch (e) {
        // the file changed since it was read: read it again and decide once more
        if (!e.isConflict || attempt > 0) rethrow;
      }
    }
  }

  @override
  Future<void> rename(String id, String title) async {
    if (!validSessionId(id)) return;
    await _load();
    final before = (await _list())[id]?.revision;
    if (before == null) return;
    final unseen = _stamps[id] != before;
    final revision = _revisionOf(await _client.call('sessions/rename', {'id': id, 'title': title}));
    if (unseen) {
      // a change the app has not read yet stays to be read
      _stamps.remove(id);
    } else if (revision != null) {
      _stamps[id] = revision;
    }
    await _saveState();
  }

  @override
  Future<void> trash(String id) async {
    if (!validSessionId(id)) return;
    try {
      await _load();
      await _client.call('sessions/delete', {'id': id});
    } catch (e) {
      // the app's copy is deleted all the same; the file is taken in again on the next look
      debugPrint('could not move session $id to the trash: $e');
    }
    _stamps.remove(id);
    if (_loaded) await _saveState();
  }

  @override
  Future<CliChanges> changes({Set<String> skip = const {}}) async {
    await _load();
    final changed = <CliChanged>[];
    final listed = await _list();
    for (final MapEntry(key: id, value: entry) in listed.entries) {
      if (skip.contains(id)) continue;
      if (entry.revision == null || _stamps[id] == entry.revision) continue;
      try {
        final file = await _read(id);
        final text = file.text;
        final revision = file.revision;
        // gone since it was listed: the next look says so
        if (text == null || revision == null) continue;
        final modified = file.modified ?? entry.modified ?? DateTime.now();
        changed.add(CliChanged(id, CliSessionCodec.parse(text), modified, revision));
      } catch (e) {
        debugPrint('could not read session $id: $e');
      }
    }
    final gone = [
      for (final id in _stamps.keys)
        if (!listed.containsKey(id) && !skip.contains(id)) id,
    ];
    return CliChanges(changed, gone);
  }

  @override
  Future<Set<String>> ids() async => (await _list()).keys.toSet();

  @override
  void taken(CliChanged change) => _stamps[change.id] = change.stamp;

  @override
  void forget(Iterable<String> ids) => _stamps.removeWhere((id, _) => ids.contains(id));

  @override
  void markExported() => _exported = true;

  @override
  Future<void> save() async {
    if (_loaded) await _saveState();
  }

  /// The command line's `sessions/changed` notifications: it watches the folder itself, and says
  /// nothing of the changes made through this connection.
  @override
  Stream<void> get changed => _client.notices.where((n) => n.method == 'sessions/changed').map<void>((_) {});
}

class _Entry {
  const _Entry(this.revision, this.modified);

  final String? revision;
  final DateTime? modified;
}

/// A [SessionStore]'s stamps in the browser's storage (the browser version has no data folder).
class PrefsSessionState implements SessionStateStorage {
  PrefsSessionState({this.key = 'cli_sessions'});

  final String key;

  @override
  Future<String?> read() async => (await SharedPreferences.getInstance()).getString(key);

  @override
  Future<void> write(String text) async {
    await (await SharedPreferences.getInstance()).setString(key, text);
  }
}
