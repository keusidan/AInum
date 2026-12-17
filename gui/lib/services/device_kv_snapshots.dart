import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';

import '../core/engine.dart';
import 'kv_snapshots.dart';

/// The KV caches of the conversations the local API answers (see `DeviceModelApi`), one file per
/// conversation key, so a conversation that continues after another one used the device model
/// does not evaluate its whole history again.
///
/// These are kept apart from the app's own chats (`KvSnapshotService`): the key is whatever the
/// client sends (a session of the command line), not a conversation of the app's database, so the
/// files live in their own folder, are named by a hash of the key, and the one used longest ago
/// goes first once all of them together pass the size the user allowed. The file's modification
/// time is its last use.
///
/// A file is only valid for the setup [fingerprint] names (model, context size, KV type, build);
/// the fingerprint is part of the name, and the engine checks the tokens of a loaded cache against
/// the next prompt anyway, so a wrong file only costs time.
class DeviceKvSnapshots {
  DeviceKvSnapshots({
    required this.directory,
    required this.engine,
    required this.config,
    required this.fingerprint,
  });

  /// The folder of the files (e.g. `<app support>/kv_api`). Not `kv/`: `KvSnapshotService` deletes
  /// files there that its own index does not know.
  final Directory directory;
  final KvStatePersistence engine;
  final KvSnapshotConfig Function() config;

  /// The setup a cache is made with now; null when nothing can be kept (no llama.cpp model).
  final String? Function() fingerprint;

  static const _suffix = '.kv';

  /// The file name for [key] made with [fingerprint].
  static String fileName(String key, String fingerprint) => '${_hash(key)}.$fingerprint$_suffix';

  static String _hash(String key) => sha256.convert(utf8.encode(key)).toString().substring(0, 32);

  Future<void> _tail = Future.value();

  Future<T> _serialize<T>(Future<T> Function() job) {
    final run = _tail.then((_) => job());
    _tail = run.then<void>((_) {}, onError: (Object _) {});
    return run;
  }

  File _file(String name) => File('${directory.path}${Platform.pathSeparator}$name');

  /// Writes what the engine holds now as the cache of [key]. False when nothing was kept.
  Future<bool> save(String key) => _serialize(() async {
        final c = config();
        final fp = fingerprint();
        if (!c.enabled || c.maxBytes <= 0 || fp == null) return false;
        final name = fileName(key, fp);
        final file = _file(name);
        final temporary = File('${file.path}.tmp');
        try {
          await directory.create(recursive: true);
          final written = await engine.saveKvState(temporary.path, minTokens: c.minTokens);
          if (written <= 0 || !await temporary.exists()) return false;
          if (await temporary.length() > c.maxBytes) return false;
          await temporary.rename(file.path);
          // one cache per key: one made with another setup goes
          final prefix = '${_hash(key)}.';
          for (final other in await _files()) {
            final n = other.uri.pathSegments.last;
            if (n.startsWith(prefix) && n != name) await _delete(other);
          }
          await _enforce(c.maxBytes, keep: name);
          return true;
        } catch (e) {
          debugPrint('could not save the KV cache of the local API: $e');
          return false;
        } finally {
          await _delete(temporary);
        }
      });

  /// Gives the engine the saved cache of [key], if there is one for the current setup.
  Future<bool> restore(String key) => _serialize(() async {
        final fp = fingerprint();
        if (!config().enabled || fp == null) return false;
        final file = _file(fileName(key, fp));
        try {
          if (!await file.exists()) return false;
          final tokens = await engine.loadKvState(file.path);
          if (tokens <= 0) {
            // refused (another engine build, damage): it will never load
            await _delete(file);
            return false;
          }
          await file.setLastModified(DateTime.now());
          return true;
        } catch (e) {
          debugPrint('could not read the KV cache of the local API: $e');
          return false;
        }
      });

  /// Size of the saved caches.
  Future<int> totalBytes() async {
    var total = 0;
    for (final f in await _files()) {
      try {
        total += await f.length();
      } on FileSystemException {
        // gone in the meantime
      }
    }
    return total;
  }

  /// Removes every saved cache.
  Future<void> clear() => _serialize(() async {
        for (final f in await _files()) {
          await _delete(f);
        }
      });

  Future<List<File>> _files() async {
    if (!await directory.exists()) return const [];
    return [
      await for (final e in directory.list())
        if (e is File && e.path.endsWith(_suffix)) e,
    ];
  }

  /// Keeps the total under [limit], the one used longest ago going first; [keep] (just saved) goes last.
  Future<void> _enforce(int limit, {required String keep}) async {
    final entries = <(File, DateTime, int)>[];
    for (final f in await _files()) {
      try {
        final stat = await f.stat();
        entries.add((f, stat.modified, stat.size));
      } on FileSystemException {
        continue;
      }
    }
    entries.sort((a, b) {
      final aKeep = a.$1.uri.pathSegments.last == keep;
      final bKeep = b.$1.uri.pathSegments.last == keep;
      if (aKeep != bKeep) return aKeep ? 1 : -1;
      return a.$2.compareTo(b.$2);
    });
    var total = entries.fold<int>(0, (sum, e) => sum + e.$3);
    for (final (file, _, size) in entries) {
      if (total <= limit) break;
      await _delete(file);
      total -= size;
    }
  }

  Future<void> _delete(File file) async {
    try {
      if (await file.exists()) await file.delete();
    } on FileSystemException {
      // removed the next time
    }
  }
}
