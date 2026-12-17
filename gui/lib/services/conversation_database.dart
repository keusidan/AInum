import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:path_provider/path_provider.dart';

import '../core/chat_controller.dart';
import '../data/cli_session_codec.dart';
import '../data/conversation_snapshot_store.dart';
import '../data/legacy_import.dart';
import '../data/llm_db.dart';
import '../data/llm_db_io.dart';
import 'host.dart';
import 'session_store.dart';

/// One row of the history list.
class ConversationMeta {
  const ConversationMeta({
    required this.id,
    required this.title,
    required this.updatedAt,
    required this.messageCount,
    required this.generating,
  });

  final String id;
  final String title;
  final DateTime updatedAt;
  final int messageCount;

  /// A generation was still running when the app last stopped, so it can be resumed.
  final bool generating;
}

/// The app's chat history: the LLM database, plus the one-time import of the old JSON files.
///
/// Settings, provider definitions and keys are deliberately not here; they stay in the settings
/// JSON and the secure storage.
class ConversationDatabase {
  ConversationDatabase._(this._db, this.store, this._support, [this.cli]);

  final LlmDatabase _db;
  final ConversationSnapshotStore store;
  final Directory _support;

  /// The command line's session folder, where every conversation is written too (null where there
  /// is no command line: iOS, the standalone browser version, tests).
  final SessionStore? cli;

  /// Makes the block of a page the command line's `show` tool made, for a reply read back from its
  /// session file (null: the reply keeps the page's placeholder line).
  Future<String?> Function(String title, String path, String? url)? pageBlock;

  /// The app's data folder; the paths in the `assets` table are relative to it. A browser has none (a
  /// placeholder that is never read).
  Directory get supportDirectory => _support;

  /// The saved KV caches (see `KvSnapshotService`), oldest use first.
  List<AssetRow> kvAssets() => _db.assetsByMime(LlmDatabase.kvMime);

  String addKvAsset({required String relPath, required int byteSize, required String conversationId}) =>
      _db.addAsset(
        relPath: relPath,
        mime: LlmDatabase.kvMime,
        byteSize: byteSize,
        // a KV cache is checked by the engine when it is loaded, not by a hash of its bytes
        sha256: '',
        conversationId: conversationId,
      );

  void deleteAsset(String id) => _db.deleteAsset(id);

  void touchAsset(String id) => _db.touchAsset(id);

  /// [supportDirectory] replaces the platform's app-data folder (tests use a temporary one).
  /// [cli] makes the database a copy of the command line's sessions (see [SessionStore]); it is built
  /// from the app-data folder (in the browser, a placeholder that is never read).
  static Future<ConversationDatabase> open({
    Directory? supportDirectory,
    SessionStore? Function(Directory support)? cli,
  }) async {
    if (Host.web) {
      // the history lives in the browser's IndexedDB; there are no old JSON files to carry over
      final db = await openLlmDatabase(supportDirectory: supportDirectory);
      final support = supportDirectory ?? Directory('/');
      return ConversationDatabase._(db, ConversationSnapshotStore(db), support, cli?.call(support));
    }
    final support = supportDirectory ?? await getApplicationSupportDirectory();
    final db = await openLlmDatabase(supportDirectory: support);
    final database = ConversationDatabase._(db, ConversationSnapshotStore(db), support, cli?.call(support));
    await database.importLegacy();
    return database;
  }

  /// Carries the old `conversations/*.json` files over to the database. Safe to run on every
  /// launch: a conversation that is already there is skipped, not duplicated.
  Future<LegacyImportSummary> importLegacy() async {
    final dir = Directory('${_support.path}${Platform.pathSeparator}conversations');
    if (!await dir.exists()) return const LegacyImportSummary(0, 0, 0);

    final files = <Map<String, Object?>>[];
    await for (final entity in dir.list()) {
      if (entity is! File || !entity.path.endsWith('.json')) continue;
      try {
        files.add((jsonDecode(await entity.readAsString()) as Map).cast<String, Object?>());
      } catch (e) {
        debugPrint('could not read ${entity.path}: $e');
      }
    }
    final summary = importLegacyAll(_db, files);
    if (summary.imported > 0 || summary.failed > 0) {
      debugPrint('legacy conversations: $summary');
    }
    return summary;
  }

  Future<List<ConversationMeta>> list() async => [
        for (final c in store.list())
          ConversationMeta(
            id: c.id,
            title: c.title,
            updatedAt: c.updatedAt,
            messageCount: c.messageCount,
            generating: c.generating,
          ),
      ];

  /// Saves the whole conversation; returns the id it was stored under.
  ///
  /// [providerId] and [modelId] record who answered, so a conversation keeps saying which engine
  /// wrote it even after the user switches to another one.
  Future<String> save(
    String? id,
    ConversationSnapshot snapshot, {
    required bool generating,
    String providerId = 'local',
    String modelId = '',
  }) async {
    final json = snapshot.toJson();
    final saved = store.save(
      id,
      json,
      generating: generating,
      providerId: providerId,
      modelId: modelId,
    );
    await _writeCli(saved, json, providerId: providerId, modelId: modelId);
    return saved;
  }

  /// Saves the conversation in the app's database only, under [id]: for a conversation whose reply the
  /// command line writes (its session file is the command line's alone, and [syncFromCli] takes it in
  /// once the reply is over).
  void saveLocal(
    String id,
    ConversationSnapshot snapshot, {
    required bool generating,
    String providerId = 'local',
    String modelId = '',
  }) {
    if (snapshot.messages.isEmpty) return;
    store.save(id, snapshot.toJson(), generating: generating, providerId: providerId, modelId: modelId);
  }

  /// Sets the title the command line wrote for conversation [id] (its file has it already).
  void renameLocal(String id, String title) {
    if (_db.conversation(id) != null) store.rename(id, title);
  }

  Future<void> _writeCli(String id, Map<String, Object?> json, {required String providerId, required String modelId}) async {
    final cli = this.cli;
    if (cli == null) return;
    final row = _db.conversation(id);
    try {
      await cli.write(
        id,
        json,
        title: row?.title ?? '',
        provider: providerId,
        model: modelId,
        ref: row?.modelRef,
      );
    } catch (e) {
      // the app's own copy is saved; the command line's file is caught up on the next save
      debugPrint('could not write session $id for the command line: $e');
    }
  }

  /// Swaps the placeholder of each page in [messages] for the page's block ([pageBlock]).
  Future<void> _putPages(List<Map<String, Object?>> messages) async {
    for (final m in messages) {
      final pages = m.remove(CliSessionCodec.pagesKey);
      final make = pageBlock;
      if (pages is! List || make == null) continue;
      var text = m['text'] as String? ?? '';
      for (final p in pages) {
        if (p is! Map) continue;
        final placeholder = p['placeholder'];
        if (placeholder is! String || !text.contains(placeholder)) continue;
        String? block;
        try {
          block = await make(p['title'] as String? ?? '', p['path'] as String? ?? '', p['url'] as String?);
        } catch (_) {
          block = null;
        }
        if (block != null) text = text.replaceFirst(placeholder, block);
      }
      m['text'] = text;
    }
  }

  /// Takes into the database what the command line changed in its sessions folder: new and changed
  /// sessions are written over the app's copy, and a session whose file is gone is removed. [busy]
  /// are the conversations being answered now, which are left for later. The first time, every
  /// conversation the app had is written to the folder. Returns the ids that changed.
  Future<Set<String>> syncFromCli({Set<String> busy = const {}}) async {
    final cli = this.cli;
    if (cli == null) return const {};
    final changed = <String>{};
    final found = await cli.changes(skip: busy);
    for (final change in found.changed) {
      try {
        final s = change.session;
        final snapshot = CliSessionCodec.toSnapshot(s, modifiedMs: change.modified.millisecondsSinceEpoch);
        if (snapshot != null) {
          await _putPages((snapshot['messages'] as List).cast<Map<String, Object?>>());
          store.save(
            change.id,
            snapshot,
            generating: false,
            providerId: s.provider ?? 'cli',
            modelId: s.modelId ?? s.model,
          );
          final messages = (snapshot['messages'] as List).cast<Map<String, Object?>>();
          final title = s.title.trim().isNotEmpty ? s.title.trim() : ConversationSnapshotStore.titleOf(messages);
          if (_db.conversation(change.id)?.title != title) store.rename(change.id, title);
          if (s.knowsModelRef) _db.setModelRef(change.id, s.modelRef);
          _db.setUpdatedAt(change.id, change.modified);
          changed.add(change.id);
        }
        cli.taken(change);
      } catch (e) {
        debugPrint('could not take session ${change.id}: $e');
      }
    }
    for (final id in found.gone) {
      if (_db.conversation(id) == null) continue;
      await _deleteRow(id);
      changed.add(id);
    }
    cli.forget(found.gone);
    if (!cli.exported) {
      final there = await cli.ids();
      for (final c in store.list(limit: 1 << 30)) {
        if (there.contains(c.id)) continue;
        final json = store.read(c.id);
        final row = _db.conversation(c.id);
        if (json == null || row == null || (json['messages'] as List).isEmpty) continue;
        try {
          await cli.write(c.id, json, title: row.title, provider: row.providerId, model: row.modelId, ref: row.modelRef);
        } catch (e) {
          debugPrint('could not write session ${c.id} for the command line: $e');
        }
      }
      cli.markExported();
    }
    await cli.save();
    return changed;
  }

  Future<ConversationSnapshot?> get(String id) async {
    final json = store.read(id);
    if (json == null) return null;
    try {
      return ConversationSnapshot.fromJson(json);
    } catch (e) {
      // one damaged conversation must not take the history list down with it
      debugPrint('could not read conversation $id: $e');
      return null;
    }
  }

  /// Deletes conversation [id]; the command line's file of it goes to the folder's trash.
  Future<void> delete(String id) async {
    await _deleteRow(id);
    await cli?.trash(id);
  }

  Future<void> _deleteRow(String id) async {
    final files = store.delete(id);
    // the browser version keeps no files beside the database
    if (Host.web) return;
    for (final relPath in files) {
      try {
        final file = File('${_support.path}${Platform.pathSeparator}$relPath');
        if (await file.exists()) await file.delete();
      } catch (e) {
        debugPrint('could not delete $relPath: $e');
      }
    }
  }

  Future<void> clearGenerating(String id) async => store.clearGenerating(id);

  /// Replaces the title of conversation [id].
  Future<void> rename(String id, String title) async {
    store.rename(id, title);
    try {
      await cli?.rename(id, title);
    } catch (e) {
      debugPrint('could not rename session $id for the command line: $e');
    }
  }

  /// The model conversation [id] answers with, in the `provider|model` form; null when it follows
  /// the app's active model (or the conversation is gone).
  String? modelRefOf(String id) => _db.conversation(id)?.modelRef;

  /// Sets the model conversation [id] answers with, or null to follow the app's active model.
  Future<void> setModel(String id, String? ref) async => _db.setModelRef(id, ref);

  /// Message text across every conversation.
  List<SearchHit> search(String query, {int limit = 50}) => store.search(query, limit: limit);

  void close() => _db.close();
}
