import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'host.dart';

/// What a run of the command line gave back.
class CliRunResult {
  const CliRunResult(this.exitCode, this.stdout, this.stderr);

  final int exitCode;
  final String stdout;
  final String stderr;

  bool get ok => exitCode == 0;
}

/// Runs [executable] with [arguments]; [stdin] (a key, never an argument) goes to its standard input.
typedef CliRunner = Future<CliRunResult> Function(
  String executable,
  List<String> arguments, {
  String? stdin,
});

/// Where the app reads and writes the keys the command line keeps: [CliKeys] runs `ainum secrets …`
/// for each request; `AppServerKeys` asks the running `ainum app-server`.
abstract interface class CliKeyStore {
  /// The stored keys of [ids]; ids without a value are not in the map. Null when the command line
  /// could not answer.
  Future<Map<String, String>?> getAll(Iterable<String> ids);

  /// Stores [value] as the key of [id]; false when the command line did not.
  Future<bool> set(String id, String value);

  /// Removes the key of [id]; true also when there was none.
  Future<bool> remove(String id);

  /// Why the last [getAll], [set] or [remove] did not do what was asked (never a key); null after one that did.
  String? get lastError;
}

/// The API keys of a PC, kept in the system's key store by the command line the app carries.
///
/// The command line owns the key store (service `AInum`, one entry per provider id); the app asks
/// it through `ainum secrets …`, so a key set in either is the same key in both. A value only ever
/// travels on the command's standard input or output, never in its arguments, and is never logged.
/// Every method answers null or false when the command line did not do what was asked, so the
/// caller can keep the key in the app's own secure storage instead.
class CliKeys implements CliKeyStore {
  CliKeys(this.executable, {CliRunner? runner}) : _run = runner ?? runProcess;

  final String executable;
  final CliRunner _run;

  @override
  String? lastError;

  /// What the command line said when it failed: the end of its error output, which never holds a key.
  static String _said(CliRunResult r) {
    final text = (r.stderr.trim().isNotEmpty ? r.stderr : r.stdout).trim();
    final tail = text.length > 300 ? text.substring(text.length - 300) : text;
    return tail.isEmpty ? 'exit ${r.exitCode}' : tail;
  }

  /// The ids the command line accepts for a secret.
  static final _validId = RegExp(r'^[a-z0-9][a-z0-9_.\-]{0,63}$');

  static bool validId(String id) => _validId.hasMatch(id);

  /// Where the bundled command line is, next to the app's own program ([resolvedExecutable]):
  /// `bin/ainum` beside it on Linux, `bin\ainum.exe` on Windows, `Contents/Resources/bin/ainum` of
  /// the app bundle on macOS. Null on any other system.
  static String? bundledPath({
    required String os,
    required String resolvedExecutable,
  }) {
    final windows = os == 'windows';
    final sep = windows ? r'\' : '/';
    final cut = resolvedExecutable.lastIndexOf(windows ? RegExp(r'[\\/]') : RegExp('/'));
    if (cut < 0) return null;
    final dir = resolvedExecutable.substring(0, cut);
    switch (os) {
      case 'linux':
        return '$dir${sep}bin${sep}ainum';
      case 'windows':
        return '$dir${sep}bin${sep}ainum.exe';
      case 'macos':
        // <App>.app/Contents/MacOS/<program> -> <App>.app/Contents/Resources/bin/ainum
        final contents = dir.lastIndexOf('/');
        if (contents < 0 || !dir.endsWith('/MacOS')) return null;
        return '${dir.substring(0, contents)}/Resources/bin/ainum';
      default:
        return null;
    }
  }

  /// The bridge when the app carries its command line and that command line keeps keys in the
  /// system's key store; null otherwise (then the app keeps keys itself). Never in widget tests,
  /// which must not touch the key store of the machine they run on.
  static Future<CliKeys?> detect({CliRunner? runner}) async {
    if (Host.web || Host.inFlutterTest) return null;
    final path = bundledPath(
      os: Platform.operatingSystem,
      resolvedExecutable: Platform.resolvedExecutable,
    );
    if (path == null || !File(path).existsSync()) return null;
    return probe(path, runner: runner);
  }

  /// The bridge for the command line at [path] when it says its keys go to the key store.
  static Future<CliKeys?> probe(String path, {CliRunner? runner}) async {
    const args = ['secrets', 'backend'];
    try {
      // the app waits for this answer when it starts: a key store that does not answer soon is none
      final result = runner == null
          ? await runProcess(path, args, timeout: const Duration(seconds: 5))
          : await runner(path, args);
      if (result.ok && result.stdout.trim() == 'keyring') return CliKeys(path, runner: runner);
    } catch (_) {
      // a command line that does not start is the same as none
    }
    return null;
  }

  /// The stored keys of [ids] (the command line's key store first, then its own file); ids without
  /// a value are not in the map. Null when the command line could not answer.
  @override
  Future<Map<String, String>?> getAll(Iterable<String> ids) async {
    final asked = [for (final id in ids) if (validId(id)) id];
    if (asked.isEmpty) return const {};
    try {
      final result = await _run(executable, ['secrets', 'get', '--json', ...asked]);
      if (!result.ok) {
        lastError = _said(result);
        return null;
      }
      lastError = null;
      // the object is the one line of the answer that is JSON
      for (final line in const LineSplitter().convert(result.stdout).reversed) {
        final trimmed = line.trim();
        if (!trimmed.startsWith('{')) continue;
        final decoded = jsonDecode(trimmed);
        if (decoded is! Map) return null;
        return {
          for (final entry in decoded.entries)
            if (entry.key is String && entry.value is String && (entry.value as String).isNotEmpty)
              entry.key as String: entry.value as String,
        };
      }
      lastError = 'the command line gave no list of keys';
      return null;
    } catch (e) {
      lastError = '$e';
      return null;
    }
  }

  /// Stores [value] as the key of [id]; false when the command line did not.
  @override
  Future<bool> set(String id, String value) async {
    if (!validId(id) || value.trim().isEmpty) return false;
    try {
      final result = await _run(executable, ['secrets', 'set', id], stdin: value.trim());
      lastError = result.ok ? null : _said(result);
      return result.ok;
    } catch (e) {
      lastError = '$e';
      return false;
    }
  }

  /// Removes the key of [id]; true also when there was none.
  @override
  Future<bool> remove(String id) async {
    if (!validId(id)) return false;
    try {
      final result = await _run(executable, ['secrets', 'rm', id]);
      final said = '${result.stdout}\n${result.stderr}'.toLowerCase();
      final done = result.ok || said.contains('no secret') || said.contains('not found');
      lastError = done ? null : _said(result);
      return done;
    } catch (e) {
      lastError = '$e';
      return false;
    }
  }

  /// The real runner: the program is started directly (no shell), the value is written to its
  /// standard input, which is then closed, and it gets [timeout] to finish.
  static Future<CliRunResult> runProcess(
    String executable,
    List<String> arguments, {
    String? stdin,
    Duration timeout = const Duration(seconds: 20),
  }) async {
    final process = await Process.start(executable, arguments);
    final out = process.stdout.transform(utf8.decoder).join();
    final err = process.stderr.transform(utf8.decoder).join();
    try {
      if (stdin != null) process.stdin.write(stdin);
      await process.stdin.close();
    } catch (_) {
      // a program that ended before reading its input: its exit code says what happened
    }
    final int code;
    try {
      code = await process.exitCode.timeout(timeout);
    } on TimeoutException {
      process.kill();
      return const CliRunResult(-1, '', 'timed out');
    }
    return CliRunResult(code, await out, await err);
  }
}
