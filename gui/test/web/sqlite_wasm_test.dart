// The browser version opens its database with web/sqlite3.wasm. That file is not built here: it is the one
// published with the sqlite3 package's version, and it must match that version's Dart code. So it is checked
// against the hash the package itself lists for it (lib/src/hook/asset_hashes.dart of the resolved package).
@TestOn('vm')
library;

import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('web/sqlite3.wasm is the file the resolved sqlite3 package expects', () {
    final config = jsonDecode(File('.dart_tool/package_config.json').readAsStringSync()) as Map<String, Object?>;
    final packages = (config['packages']! as List).cast<Map<String, Object?>>();
    final root = packages.firstWhere((p) => p['name'] == 'sqlite3')['rootUri']! as String;
    final base = Uri.parse('${File('.dart_tool/package_config.json').absolute.uri}').resolve(root.endsWith('/') ? root : '$root/');
    final hashes = File.fromUri(base.resolve('lib/src/hook/asset_hashes.dart')).readAsStringSync();
    final expected = RegExp(r"'sqlite3\.wasm':\s*'([0-9a-f]{64})'").firstMatch(hashes)?.group(1);
    expect(expected, isNotNull, reason: 'the package lists a hash for sqlite3.wasm');
    final actual = sha256.convert(File('web/sqlite3.wasm').readAsBytesSync()).toString();
    expect(actual, expected, reason: 'download sqlite3.wasm of the same sqlite3 version again');
  });
}
