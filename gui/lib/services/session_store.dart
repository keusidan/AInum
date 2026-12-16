import '../data/cli_session_codec.dart';

/// The command line's sessions, as the app's conversation database keeps them in step.
///
/// Every conversation of the app is a session file `<id>.jsonl` in the command line's sessions
/// folder too (see [CliSessionCodec] for what it holds), so a conversation can be continued on either
/// side. Two ways to reach that folder implement this: `CliSessions` reads and writes the files
/// itself (where the app has no `app-server` to ask), and `AppServerSessions` goes through the
/// command line's `app-server` (a PC or an Android phone with the command line the app carries, and
/// the browser version served by `ainum web`).
///
/// Each keeps a stamp of every file as it last read or wrote it, so it reads a file again only when
/// it changed, and never writes over what the command line added and the app has not read yet.
abstract interface class SessionStore {
  /// Writes what changed in the app's conversation [id] since the file was written: the new model
  /// messages (or the whole history when it was changed rather than continued), what the screen
  /// shows, the title, and who answered. See [SessionWrite.records] for what is written when.
  Future<void> write(
    String id,
    Map<String, Object?> snapshot, {
    required String title,
    String? provider,
    String? model,
    String? ref,
  });

  /// Notes a new title for [id], when the folder has its file.
  Future<void> rename(String id, String title);

  /// Moves the session [id] (its file, and its folder of file backups) into `.trash` in the session
  /// folder, where the command line does not look.
  Future<void> trash(String id);

  /// The sessions whose file changed since the app last read or wrote it, with what each holds now,
  /// and the ids whose file is gone. The ids in [skip] are left for later.
  Future<CliChanges> changes({Set<String> skip = const {}});

  /// The ids of the sessions the folder holds now.
  Future<Set<String>> ids();

  /// Notes that [change] has been taken into the app.
  void taken(CliChanged change);

  /// Forgets the files that are gone.
  void forget(Iterable<String> ids);

  /// Whether every conversation the app had before the folder was shared has been written there.
  bool get exported;

  /// Notes that the conversations the app had before have all been written to the folder.
  void markExported();

  /// Keeps the stamps (and [exported]) for the next start.
  Future<void> save();

  /// An event each time something in the folder may have changed; the app then reads [changes]. Several
  /// events can come for one change, so a listener waits a moment before it reads.
  Stream<void> get changed;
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

/// Whether [id] can be a session file's name (the command line's own rule for ids).
bool validSessionId(String id) => RegExp(r'^[a-z0-9][a-z0-9_.\-]{0,63}$').hasMatch(id);

/// Where a [SessionStore] keeps its stamps between starts: the text of `cli_sessions.json`,
/// `{"dir": …, "exported": …, "files": {id: stamp}}`.
abstract interface class SessionStateStorage {
  Future<String?> read();
  Future<void> write(String text);
}

/// What the app writes to a session file, decided the same way whichever way the file is reached.
class SessionWrite {
  const SessionWrite._();

  /// The records to append to the file of conversation [id] so that it holds [snapshot] (the app's
  /// conversation as `ConversationSnapshot` JSON). [old] is the file's text, null when there is no
  /// file; [changedOutside] says the file is not as the app last read or wrote it.
  ///
  /// A new file gets the whole conversation. An existing one gets the new model messages when the app
  /// only went on from what the file holds (and the file has no call waiting for its result), and a
  /// `replace` record with the whole history otherwise; then what the screen shows from the first
  /// message that changed, who answered when that changed, and the title when it changed.
  ///
  /// When the command line has added to the conversation since the app last read it and the app has
  /// nothing past that, the answer is empty: the app has not caught up yet and would otherwise cut off
  /// what the command line wrote. It is empty too when nothing changed.
  static List<Map<String, Object?>> records(
    String id,
    Map<String, Object?> snapshot, {
    required String? old,
    required bool changedOutside,
    required String title,
    required String cwd,
    String? provider,
    String? model,
    String? ref,
  }) {
    final turns = _maps(snapshot['history']);
    final messages = _maps(snapshot['messages']);
    if (messages.isEmpty) return const [];
    final records = <Map<String, Object?>>[];

    if (old == null) {
      final history = CliSessionCodec.toCliMessages(turns);
      final first = messages.first['time'];
      records
        ..add(CliSessionCodec.metaRecord(
          id: id,
          created: rfc3339(first is int ? DateTime.fromMillisecondsSinceEpoch(first) : DateTime.now()),
          cwd: cwd,
          model: model ?? '',
        ))
        ..add(CliSessionCodec.titleRecord(title))
        ..addAll(history.map(CliSessionCodec.msgRecord))
        ..add(CliSessionCodec.guiMetaRecord(provider: provider, model: model, ref: ref))
        ..add(CliSessionCodec.guiRecord(from: 0, hist: history.length, messages: messages));
      return records;
    }

    final file = CliSessionCodec.parse(old);
    final fileTurns = CliSessionCodec.toGuiHistory(file.history);
    final common = CliSessionCodec.commonTurns(fileTurns, turns);
    var hist = file.history.length;
    if (common == fileTurns.length && common == turns.length) {
      // the same history
    } else if (common == turns.length && changedOutside) {
      // the command line went on and the app has not read it yet: leave the file alone
      return const [];
    } else if (common == fileTurns.length && !CliSessionCodec.hasOpenCalls(file.history)) {
      final tail = CliSessionCodec.toCliMessages(turns.sublist(common), firstIndex: common);
      records.addAll(tail.map(CliSessionCodec.msgRecord));
      hist += tail.length;
    } else {
      final all = CliSessionCodec.toCliMessages(turns);
      records.add(CliSessionCodec.replaceRecord(all));
      hist = all.length;
    }
    final shown = file.display ?? const <Map<String, Object?>>[];
    final from = file.display == null ? 0 : CliSessionCodec.commonMessages(shown, messages);
    if (from < shown.length || from < messages.length || file.display == null || hist != file.covered) {
      records.add(CliSessionCodec.guiRecord(from: from, hist: hist, messages: messages.sublist(from)));
    }
    if (provider != file.provider || model != file.modelId || ref != file.modelRef) {
      records.add(CliSessionCodec.guiMetaRecord(provider: provider, model: model, ref: ref));
    }
    if (title.isNotEmpty && title != file.title) records.add(CliSessionCodec.titleRecord(title));
    return records;
  }

  /// Whether [snapshot] has nothing to write (a conversation with no message yet).
  static bool isEmpty(Map<String, Object?> snapshot) => _maps(snapshot['messages']).isEmpty;

  /// [records] as lines of a session file, without the last line's end.
  static String lines(List<Map<String, Object?>> records) => records.map(CliSessionCodec.line).join('\n');

  /// [at] as the command line writes times: `2026-12-16T19:45:00.123+09:00`.
  static String rfc3339(DateTime at) {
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
