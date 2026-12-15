import 'package:sqlite3/common.dart';
import 'package:sqlite3/sqlite3.dart';

/// Nothing to load: the native library comes with the app.
Future<void> prepareSqlite() async {}

CommonDatabase openSqlite(String path) => sqlite3.open(path);

CommonDatabase openSqliteMemory() => sqlite3.openInMemory();
