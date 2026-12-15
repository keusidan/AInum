import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:path_provider/path_provider.dart';

import 'llm_db.dart';
import 'sqlite_open.dart';

/// Opens (or creates) the chat history database in the app's support directory (in a browser: in its
/// IndexedDB).
///
/// Kept apart from `llm_db.dart` so the schema and the queries can be tested without Flutter.
Future<LlmDatabase> openLlmDatabase({Directory? supportDirectory}) async {
  await prepareSqlite();
  if (kIsWeb) return LlmDatabase.open('/arce_llm.db');
  final support = supportDirectory ?? await getApplicationSupportDirectory();
  final dir = Directory('${support.path}${Platform.pathSeparator}llm');
  await dir.create(recursive: true);
  return LlmDatabase.open('${dir.path}${Platform.pathSeparator}arce_llm.db');
}
