import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'app_server_socket.dart';
import 'cli_keys.dart';
import 'cli_settings_file.dart';
import 'host.dart';

/// One connection to the command line's `app-server`: lines of JSON-RPC 2.0 go out with [send] and come
/// back on [lines]. On a PC it is the standard input and output of the `ainum app-server` the app started;
/// in the browser version served by `ainum web`, a WebSocket to that server.
abstract interface class AppServerLink {
  Stream<String> get lines;
  void send(String line);

  /// Completes when the other side is gone, with what it said about why (may be empty).
  Future<String> get done;

  Future<void> close();
}

/// The version of the messages this app speaks; the command line says its own in `initialize`.
const appServerProtocol = 3;

/// The command line could not be reached, or did not answer as it should.
class AppServerException implements Exception {
  AppServerException(this.message, {this.code, this.data});

  final String message;

  /// The JSON-RPC error code, when the command line answered with an error.
  final int? code;
  final Object? data;

  /// The file changed since it was read (`settings/write` or `sessions/append` with an old revision).
  /// [data] then holds what the command line says of the file now.
  bool get isConflict => code == -32001;

  @override
  String toString() => code == null ? message : '$message ($code)';
}

/// Why the app could not start without its command line: shown in place of the app, with what to do.
class AppServerStartError implements Exception {
  AppServerStartError(this.cause, this.fix, {this.path});

  /// What went wrong, in a sentence.
  final String cause;

  /// What the user can do about it.
  final String fix;

  /// The command line the app tried to start.
  final String? path;

  @override
  String toString() => [cause, if (path != null) '($path)', '', fix].join('\n');
}

/// A notification the command line sent: `settings/changed`, `secrets/changed` or `sessions/changed`.
class AppServerNotice {
  const AppServerNotice(this.method, this.params);

  final String method;
  final Map<String, dynamic> params;
}

/// The app's connection to its command line. Settings, keys and providers are the command line's: the app
/// reads and writes them here instead of keeping a copy of its own.
class AppServerClient {
  AppServerClient(this._link, {this.timeout = const Duration(seconds: 15)}) {
    _sub = _link.lines.listen(_onLine, onDone: () => _gone('the connection closed'));
    unawaited(_link.done.then(_gone));
  }

  final AppServerLink _link;
  final Duration timeout;
  late final StreamSubscription<String> _sub;
  final _pending = <int, Completer<Object?>>{};
  final _notices = StreamController<AppServerNotice>.broadcast();
  var _next = 1;
  String? _goneReason;

  /// What `initialize` answered (the command line's version, where its settings are, …).
  Map<String, dynamic> info = const {};

  /// The connection of the running app, when it has one.
  static AppServerClient? current;

  /// The notifications the command line sends.
  Stream<AppServerNotice> get notices => _notices.stream;

  /// Why the connection ended; null while it is open.
  String? get goneReason => _goneReason;

  /// Connects over [link] and checks that the command line speaks this app's messages.
  static Future<AppServerClient> open(AppServerLink link, {Duration timeout = const Duration(seconds: 15)}) async {
    final client = AppServerClient(link, timeout: timeout);
    try {
      final info = await client.call('initialize', {'client': 'ainum-app'});
      if (info is! Map || info['protocolVersion'] != appServerProtocol) {
        throw AppServerException('the command line speaks version ${info is Map ? info['protocolVersion'] : '?'} of the messages, the app $appServerProtocol');
      }
      client.info = info.cast<String, dynamic>();
      return client;
    } catch (_) {
      await client.close();
      rethrow;
    }
  }

  /// Sends [method] and waits for its result. Throws [AppServerException] for an error answer, a timeout or a
  /// connection that is gone.
  Future<Object?> call(String method, [Map<String, Object?> params = const {}]) {
    final gone = _goneReason;
    if (gone != null) return Future.error(AppServerException('the command line is not running: $gone'));
    final id = _next++;
    final done = Completer<Object?>();
    _pending[id] = done;
    _link.send(jsonEncode({'jsonrpc': '2.0', 'id': id, 'method': method, 'params': params}));
    return done.future.timeout(timeout, onTimeout: () {
      _pending.remove(id);
      throw AppServerException('the command line did not answer $method');
    });
  }

  void _onLine(String line) {
    final trimmed = line.trim();
    if (trimmed.isEmpty) return;
    final Object? message;
    try {
      message = jsonDecode(trimmed);
    } catch (_) {
      return; // not a message of ours
    }
    if (message is List) {
      message.forEach(_onMessage);
    } else {
      _onMessage(message);
    }
  }

  void _onMessage(Object? message) {
    if (message is! Map) return;
    final id = message['id'];
    if (id == null) {
      final method = message['method'];
      final params = message['params'];
      if (method is String) {
        _notices.add(AppServerNotice(method, params is Map ? params.cast<String, dynamic>() : const {}));
      }
      return;
    }
    final done = id is int ? _pending.remove(id) : null;
    if (done == null) return;
    final error = message['error'];
    if (error is Map) {
      done.completeError(AppServerException('${error['message'] ?? 'error'}', code: error['code'] as int?, data: error['data']));
    } else {
      done.complete(message['result']);
    }
  }

  void _gone(String reason) {
    if (_goneReason != null) return;
    _goneReason = reason.trim().isEmpty ? 'it ended' : reason.trim();
    for (final done in _pending.values) {
      done.completeError(AppServerException('the command line is not running: $_goneReason'));
    }
    _pending.clear();
  }

  Future<void> close() async {
    _gone('closed by the app');
    await _sub.cancel();
    await _link.close();
    await _notices.close();
  }

  /// The command line's settings file, through this connection. Each user of the file takes its own (each
  /// keeps the revision it read, so one never writes over what another wrote without reading it).
  AppServerSettings settingsSource() => AppServerSettings(this);

  /// The command line's keys, through this connection (only where it gives them out).
  late final AppServerKeys keys = AppServerKeys(this);

  /// The ids that have a stored secret (never a value).
  Future<Set<String>> secretIds() async {
    final r = await call('secrets/list');
    final ids = r is Map ? r['ids'] : null;
    return {if (ids is List) for (final id in ids) '$id'};
  }

  /// Starts the command line the app carries, on a PC or an Android phone. Null where the app runs without
  /// one: in a browser (`ainum web` connects with [connectWeb]), on iOS, in widget tests, in a development
  /// build that carries none (it keeps using the file directly then), and in an APK for a CPU the command
  /// line is not built for (only arm64 is). Throws [AppServerStartError] when the command line is there (or
  /// should be) and does not start.
  ///
  /// On Android it is `libainum_native.so` in the app's native library folder (Android starts programs only
  /// from there), run without proot. Its home is the one the Linux environment gives the other copy of the
  /// command line ([androidWorkspace]/home, `/workspace/home` inside), so both read the same settings.toml
  /// and secrets.json.
  static Future<AppServerClient?> startBundled({
    Map<String, String>? environment,
    Directory? androidWorkspace,
    String? androidLibraryDir,
    String? deviceToken,
  }) async {
    if (Host.web || Host.inFlutterTest) return null;
    if (Host.isAndroid) return _startOnAndroid(androidWorkspace, androidLibraryDir ?? await _nativeLibraryDir(), deviceToken);
    if (!Host.isDesktop) return null;
    final env = environment ?? Platform.environment;
    final override = env['AINUM_APP_SERVER'] ?? '';
    final path = override.isNotEmpty
        ? override
        : CliKeys.bundledPath(os: Platform.operatingSystem, resolvedExecutable: Platform.resolvedExecutable);
    if (path == null || !File(path).existsSync()) {
      if (!kReleaseMode && override.isEmpty) return null;
      throw AppServerStartError(
        'AInum に同梱されているコマンドライン（ainum）が見つかりません。設定とキーはコマンドラインが管理しているため、これがないと起動できません。',
        'AInum を入れ直してください。zip を展開した場合は、bin フォルダごと同じ場所に置いてください。',
        path: path,
      );
    }
    return _startAt(path);
  }

  static Future<String?> _nativeLibraryDir() async {
    try {
      return await const MethodChannel('ai.arce.app/system').invokeMethod<String>('nativeLibraryDir');
    } catch (e) {
      debugPrint('app-server: no native library folder ($e)');
      return null;
    }
  }

  static Future<AppServerClient?> _startOnAndroid(Directory? workspace, String? libraryDir, String? deviceToken) async {
    if (workspace == null || libraryDir == null || libraryDir.isEmpty) return null;
    final path = '$libraryDir/libainum_native.so';
    // only the arm64 APK carries it (an x86_64 emulator, or a dry-run build, keeps using the file directly)
    if (!File(path).existsSync()) return null;
    final home = Directory('${workspace.path}/home');
    try {
      home.createSync(recursive: true);
    } catch (_) {
      // it then says itself what it cannot open
    }
    return _startAt(path, environment: androidEnvironment(home.path, deviceToken: deviceToken));
  }

  /// What the Android copy of the command line is started with: the Linux environment's home, the secrets
  /// file (an Android phone has no key store the command line can use; the copy inside proot uses the same
  /// file), the sign that the app updates it, and the token of the device model's local API ([deviceToken],
  /// the secret of the provider `device`; it is never written to the secrets file).
  @visibleForTesting
  static Map<String, String> androidEnvironment(String home, {String? deviceToken}) => {
        'HOME': home,
        'AINUM_SECRET_BACKEND': 'file',
        'AINUM_BUNDLED': 'android',
        if (deviceToken != null && deviceToken.isNotEmpty) 'AINUM_SECRET_DEVICE': deviceToken,
      };

  static Future<AppServerClient> _startAt(String path, {Map<String, String>? environment}) async {
    final ProcessLink link;
    try {
      link = await ProcessLink.start(path, ['app-server'], environment: environment);
    } catch (e) {
      throw AppServerStartError(
        'コマンドライン（ainum）を起動できませんでした: $e',
        'ファイルに実行の許可があるか、セキュリティソフトに止められていないかを確かめてください。直らなければ AInum を入れ直してください。',
        path: path,
      );
    }
    try {
      return current = await open(link);
    } catch (e) {
      final said = await link.done.timeout(const Duration(milliseconds: 300), onTimeout: () => '');
      final old = said.contains('app-server') || said.contains('unrecognized subcommand');
      throw AppServerStartError(
        old
            ? '同梱のコマンドライン（ainum）が古く、アプリとつなげません。'
            : 'コマンドライン（ainum）がアプリに応答しませんでした: ${said.isNotEmpty ? said : e}',
        old
            ? 'AInum を最新版に更新するか、入れ直してください。'
            : '設定ファイル（settings.toml）が壊れていないか、`ainum doctor` で確かめてください。直らなければ AInum を入れ直してください。',
        path: path,
      );
    }
  }

  /// Connects to `ainum web`'s server at [origin] with the page's [token].
  static Future<AppServerClient?> connectWeb(Uri origin, String token) async {
    final url = origin.replace(
      scheme: origin.scheme == 'https' ? 'wss' : 'ws',
      path: '/__ainum/rpc',
      queryParameters: {'t': token},
      fragment: null,
    );
    try {
      return current = await open(await connectSocket(url));
    } catch (e) {
      debugPrint('ainum web: $e');
      return null;
    }
  }
}

/// The standard input and output of a started `ainum app-server`.
class ProcessLink implements AppServerLink {
  ProcessLink._(this._process) {
    lines = _process.stdout.transform(utf8.decoder).transform(const LineSplitter()).asBroadcastStream();
    // its error output is kept (the end of it) to say why it stopped; it never carries a key
    _process.stderr.transform(utf8.decoder).listen((text) {
      _err.write(text);
      if (_err.length > 4096) {
        final tail = _err.toString().substring(_err.length - 2048);
        _err
          ..clear()
          ..write(tail);
      }
    }, onError: (_) {});
    done = _process.exitCode.then((code) => '${_err.toString().trim()}${_err.isEmpty ? '' : ' '}(exit $code)'.trim());
  }

  static Future<ProcessLink> start(String executable, List<String> arguments, {Map<String, String>? environment}) async =>
      ProcessLink._(await Process.start(executable, arguments, environment: environment));

  final Process _process;
  final _err = StringBuffer();

  @override
  late final Stream<String> lines;

  @override
  late final Future<String> done;

  @override
  void send(String line) {
    try {
      _process.stdin.writeln(line);
    } catch (_) {
      // it ended: [done] says why
    }
  }

  @override
  Future<void> close() async {
    try {
      await _process.stdin.close();
    } catch (_) {}
    // it ends when its input closes; one that does not is stopped
    await _process.exitCode.timeout(const Duration(seconds: 2), onTimeout: () {
      _process.kill();
      return -1;
    });
  }
}

/// The command line's settings file through its `app-server`. A write names the revision it read, so a
/// change made meanwhile by someone else is never overwritten without being read first.
class AppServerSettings implements CliSettingsSource {
  AppServerSettings(this._client);

  final AppServerClient _client;
  String? _revision;
  String _path = 'settings.toml';
  var _read = false;

  @override
  String get path => _path;

  @override
  Future<CliSettingsText?> read() async {
    final r = await _client.call('settings/read');
    if (r is! Map) throw AppServerException('settings/read: no answer');
    _path = '${r['path'] ?? _path}';
    final text = r['text'];
    final revision = r['revision'] as String?;
    final changed = !_read || revision != _revision;
    _read = true;
    _revision = revision;
    if (text is! String) return null;
    return CliSettingsText(text, changed: changed);
  }

  @override
  Future<void> write(String text) async {
    final r = await _client.call('settings/write', {'text': text, 'baseRevision': _revision});
    if (r is Map) _revision = r['revision'] as String?;
  }
}

/// The command line's keys through its `app-server`.
class AppServerKeys implements CliKeyStore {
  AppServerKeys(this._client);

  final AppServerClient _client;

  @override
  Future<Map<String, String>?> getAll(Iterable<String> ids) async {
    final asked = [for (final id in ids) if (CliKeys.validId(id)) id];
    if (asked.isEmpty) return const {};
    try {
      final r = await _client.call('secrets/get', {'ids': asked});
      final values = r is Map ? r['values'] : null;
      if (values is! Map) return null;
      return {
        for (final e in values.entries)
          if (e.value is String && (e.value as String).isNotEmpty) '${e.key}': e.value as String,
      };
    } catch (_) {
      return null;
    }
  }

  @override
  Future<bool> set(String id, String value) async {
    if (!CliKeys.validId(id) || value.trim().isEmpty) return false;
    try {
      await _client.call('secrets/set', {'id': id, 'value': value.trim()});
      return true;
    } catch (_) {
      return false;
    }
  }

  @override
  Future<bool> remove(String id) async {
    if (!CliKeys.validId(id)) return false;
    try {
      await _client.call('secrets/remove', {'id': id});
      return true;
    } catch (_) {
      return false;
    }
  }
}
