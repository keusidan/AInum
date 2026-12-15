import 'package:sqlite3/wasm.dart';

WasmSqlite3? _sqlite;

/// Loads `sqlite3.wasm` (next to the page) once and keeps the database files in the browser's IndexedDB
/// (the database `ainum`), so the history stays after the tab is closed.
Future<void> prepareSqlite() async {
  if (_sqlite != null) return;
  final sqlite = await WasmSqlite3.loadFromUrl(Uri.parse('sqlite3.wasm'));
  sqlite.registerVirtualFileSystem(await IndexedDbFileSystem.open(dbName: 'ainum'), makeDefault: true);
  _sqlite = sqlite;
}

WasmSqlite3 get _loaded => _sqlite ?? (throw StateError('prepareSqlite() has not finished'));

CommonDatabase openSqlite(String path) => _loaded.open(path);

CommonDatabase openSqliteMemory() => _loaded.openInMemory();
