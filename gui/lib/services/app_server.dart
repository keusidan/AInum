import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'app_server_socket.dart';
import 'cli_permissions.dart' show CliPermissionMode;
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

/// The command line answered `initialize` with another version of the messages than this app speaks.
class AppServerMismatch extends AppServerException {
  AppServerMismatch(this.theirs) : super('the command line speaks version ${theirs ?? '?'} of the messages, the app $appServerProtocol');

  /// The version the command line said it speaks (null when it said none).
  final Object? theirs;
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

/// A notification the command line sent: `settings/changed`, `secrets/changed`, `sessions/changed`, and the
/// notifications of a turn (`turn/text`, `turn/completed`, `session/title`, `serverRequest/resolved`, ...).
class AppServerNotice {
  const AppServerNotice(this.method, this.params);

  final String method;
  final Map<String, dynamic> params;

  /// The session the notification is about, when it names one.
  String? get sessionId => params['sessionId'] is String ? params['sessionId'] as String : null;

  /// The turn the notification belongs to, when it names one.
  String? get turnId => params['turnId'] is String ? params['turnId'] as String : null;
}

/// A request the command line sends to the app (protocol 3): `turn/approve` or `turn/ask`. Its [id] is a
/// text (`s1`, `s2`, ...), so it never meets the numbers of the app's own requests.
class AppServerRequest {
  const AppServerRequest(this.id, this.method, this.params);

  final String id;
  final String method;
  final Map<String, dynamic> params;

  String? get sessionId => params['sessionId'] is String ? params['sessionId'] as String : null;
  String? get turnId => params['turnId'] is String ? params['turnId'] as String : null;
}

/// Answers one of the command line's requests: what it returns is the `result`; an error it throws goes
/// back as an error answer (which the command line takes as a no).
typedef AppServerRequestHandler = Future<Object?> Function(AppServerRequest request);

/// What `turn/start` asks for: a new message, a new answer in place of the last one, or the rest of the
/// last answer.
enum TurnMode { send, regenerate, resume }

/// A turn that runs in the command line (`turns/active`).
class ActiveTurn {
  const ActiveTurn(this.sessionId, this.turnId, {this.compaction = false});

  final String sessionId;
  final String turnId;

  /// A compaction (`session/compact`), not a reply.
  final bool compaction;
}

/// A folder the command line works in, and its project (`folder/info`).
class CliFolder {
  const CliFolder({this.cwd, this.root, this.trusted = false, this.projectSettings = false});

  final String? cwd;

  /// The project folder: the nearest one upwards with `.ainum/`, `.arce/` or `.git`.
  final String? root;

  /// Whether the project is trusted (`ainum trust`): its own `.ainum/settings.toml` is then read whole.
  final bool trusted;

  /// Whether the project has its own `.ainum/settings.toml`.
  final bool projectSettings;
}

/// One line of `doctor`: [level] is `ok`, `warn`, `error` or `info` (a plain fact).
class DoctorCheck {
  const DoctorCheck(this.level, this.text);

  final String level;
  final String text;
}

/// What `session/context` counted: the tokens of the instructions, the tool definitions, the conversation
/// and the message, and the model's context window (0 when unknown). [error] says why nothing was counted.
class CliContext {
  const CliContext({this.instructions = 0, this.tools = 0, this.conversation = 0, this.input = 0, this.context = 0, this.error});

  final int instructions;
  final int tools;
  final int conversation;
  final int input;
  final int context;
  final String? error;
}

/// What `session/undo` did: whether files were put back, the turn they were changed in, and the files.
class CliUndo {
  const CliUndo({required this.undone, this.turn, this.files = const []});

  final bool undone;
  final int? turn;

  /// The files as the command line shows them (relative to the working folder when inside it).
  final List<String> files;
}

/// The JSON-RPC error code of a session that already runs a turn.
const appServerBusy = -32006;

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
  final _handlers = <String, AppServerRequestHandler>{};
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
        throw AppServerMismatch(info is Map ? info['protocolVersion'] : null);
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
  Future<Object?> call(String method, [Map<String, Object?> params = const {}]) => _request(method, params, timeout);

  /// [call] for a request that may take as long as the work it starts (a compaction): it waits until the
  /// answer comes or the connection ends.
  Future<Object?> callUntilDone(String method, [Map<String, Object?> params = const {}]) => _request(method, params, null);

  Future<Object?> _request(String method, Map<String, Object?> params, Duration? within) {
    final gone = _goneReason;
    if (gone != null) return Future.error(AppServerException('the command line is not running: $gone'));
    final id = _next++;
    final done = Completer<Object?>();
    _pending[id] = done;
    _link.send(jsonEncode({'jsonrpc': '2.0', 'id': id, 'method': method, 'params': params}));
    if (within == null) return done.future;
    return done.future.timeout(within, onTimeout: () {
      _pending.remove(id);
      throw AppServerException('the command line did not answer $method');
    });
  }

  /// Answers the command line's requests [method] with [handler] (null: no one answers them, and each is
  /// refused at once). A request is answered when its handler is done, while the messages that come
  /// meanwhile are read as usual: a question that waits for the user holds nothing up.
  void handle(String method, AppServerRequestHandler? handler) {
    if (handler == null) {
      _handlers.remove(method);
    } else {
      _handlers[method] = handler;
    }
  }

  void _onRequest(String id, String method, Map<String, dynamic> params) {
    final handler = _handlers[method];
    void answer(Map<String, Object?> body) {
      if (_goneReason != null) return;
      _link.send(jsonEncode({'jsonrpc': '2.0', 'id': id, ...body}));
    }

    if (handler == null) {
      answer({'error': {'code': -32601, 'message': 'the app does not answer $method'}});
      return;
    }
    unawaited(Future<Object?>.sync(() => handler(AppServerRequest(id, method, params))).then(
      (result) => answer({'result': result}),
      onError: (Object e) => answer({'error': {'code': -32603, 'message': '$e'}}),
    ));
  }

  /// `turn/start`: starts a reply in session [sessionId] and gives back its turn id; the reply itself comes as
  /// notifications ([notices], `turn/...`). [model] is `provider|model` (or `provider/model`), [agent] an
  /// agent id or `auto`, [permissionMode] what the tools may do without asking ([CliPermissionMode]); all
  /// apply to this turn only. Throws [AppServerException] with [appServerBusy] when a
  /// turn already runs in that session.
  Future<String> startTurn(
    String sessionId, {
    String input = '',
    List<String> images = const [],
    String? model,
    bool keepModel = true,
    String? agent,
    bool? thinking,
    TurnMode mode = TurnMode.send,
    String? cwd,
    String? permissionMode,
    List<String> addDirs = const [],
  }) async {
    final r = await call('turn/start', {
      'sessionId': sessionId,
      if (mode == TurnMode.send) 'input': input,
      if (mode == TurnMode.send && images.isNotEmpty) 'images': images,
      if (model != null && model.isNotEmpty) 'model': model,
      if (model != null && model.isNotEmpty && !keepModel) 'keepModel': false,
      if (agent != null && agent.isNotEmpty) 'agent': agent,
      'thinking': ?thinking,
      'mode': switch (mode) {
        TurnMode.send => 'send',
        TurnMode.regenerate => 'regenerate',
        TurnMode.resume => 'continue',
      },
      if (cwd != null && cwd.isNotEmpty) 'cwd': cwd,
      if (permissionMode != null && permissionMode.isNotEmpty) 'permissionMode': permissionMode,
      if (addDirs.isNotEmpty) 'addDirs': addDirs,
    });
    final id = r is Map ? r['turnId'] : null;
    if (id is! String) throw AppServerException('turn/start: no turn id');
    return id;
  }

  /// `turn/interrupt`: stops the turn of [sessionId]; false when none runs.
  Future<bool> interruptTurn(String sessionId) async {
    final r = await call('turn/interrupt', {'sessionId': sessionId});
    return r is Map && r['interrupted'] == true;
  }

  /// `turn/steer`: gives [text] to the reply that runs in [sessionId], read at its next break between two
  /// tools (or before it ends); false when no reply runs there.
  Future<bool> steerTurn(String sessionId, String text) async {
    final r = await call('turn/steer', {'sessionId': sessionId, 'text': text});
    return r is Map && r['queued'] == true;
  }

  /// `turns/active`: the turns that run now.
  Future<List<ActiveTurn>> activeTurns() async {
    final r = await call('turns/active');
    final turns = r is Map ? r['turns'] : null;
    return [
      if (turns is List)
        for (final t in turns)
          if (t is Map && t['sessionId'] is String && t['turnId'] is String)
            ActiveTurn(t['sessionId'] as String, t['turnId'] as String, compaction: t['kind'] == 'compact'),
    ];
  }

  /// `session/compact`: has the command line summarize the earlier part of session [sessionId]; completes
  /// when that is done (it takes as long as a reply).
  Future<void> compactSession(String sessionId) async {
    await callUntilDone('session/compact', {'sessionId': sessionId});
  }

  /// `session/undo`: puts back the files the last turn of session [sessionId] that changed any had before it,
  /// as `/undo` does on the command line (the model is told). Throws [AppServerException] with
  /// [appServerBusy] while a turn runs there.
  Future<CliUndo> undoSession(String sessionId) async {
    final r = await call('session/undo', {'sessionId': sessionId});
    final files = r is Map ? r['files'] : null;
    return CliUndo(
      undone: r is Map && r['undone'] == true,
      turn: r is Map && r['turn'] is int ? r['turn'] as int : null,
      files: [
        if (files is List)
          for (final f in files)
            if (f is String) f,
      ],
    );
  }

  /// `session/context`: the tokens the next request of session [sessionId] would take, in the parts the
  /// command line's `/context` counts, with [input] as the message and [model] (`provider|model`) as the
  /// model. A session without a file (or a null [sessionId]) is counted as a new conversation in [cwd].
  Future<CliContext> sessionContext(String? sessionId, {String input = '', String? model, String? cwd}) async {
    final r = await call('session/context', {
      'sessionId': ?sessionId,
      if (input.isNotEmpty) 'input': input,
      if (model != null && model.isNotEmpty) 'model': model,
      if (cwd != null && cwd.isNotEmpty) 'cwd': cwd,
    });
    final m = r is Map ? r : const {};
    int n(String key) => m[key] is num ? (m[key] as num).toInt() : 0;
    return CliContext(
      instructions: n('instructions'),
      tools: n('tools'),
      conversation: n('conversation'),
      input: n('input'),
      context: n('context'),
      error: m['error'] is String ? m['error'] as String : null,
    );
  }

  /// `session/approvals`: the tools the user said not to ask about again in session [sessionId]
  /// (「この会話では次から確認しない」); none when the command line has not loaded the session.
  Future<List<String>> sessionApprovals(String sessionId) async {
    final r = await call('session/approvals', {'sessionId': sessionId});
    return _texts(r is Map ? r['tools'] : null);
  }

  /// `session/revoke`: [tools] (every one when null) ask again in session [sessionId]; the ones taken back.
  Future<List<String>> revokeApprovals(String sessionId, [List<String>? tools]) async {
    final r = await call('session/revoke', {'sessionId': sessionId, 'tools': ?tools});
    return _texts(r is Map ? r['revoked'] : null);
  }

  static List<String> _texts(Object? list) => [
    if (list is List)
      for (final t in list)
        if (t is String) t,
  ];

  /// `doctor`: what `ainum doctor` checks (with [ping], `--ping`: whether each provider answers), one entry a
  /// line, in the command line's words. It takes as long as the providers take to answer.
  Future<List<DoctorCheck>> doctor({bool ping = false, String? cwd}) async {
    final r = await callUntilDone('doctor', {'ping': ping, if (cwd != null && cwd.isNotEmpty) 'cwd': cwd});
    final checks = r is Map ? r['checks'] : null;
    return [
      if (checks is List)
        for (final c in checks)
          if (c is Map && c['text'] is String) DoctorCheck('${c['level'] ?? 'info'}', c['text'] as String),
    ];
  }

  /// `commands/list`: the command line's own commands (`/init`, `/memory`) and the custom ones of the project
  /// of [cwd] and of the user, as the raw list (`{name, description, kind}`).
  Future<List<Object?>> listCommands({String? cwd}) async {
    final r = await call('commands/list', {if (cwd != null && cwd.isNotEmpty) 'cwd': cwd});
    final list = r is Map ? r['commands'] : null;
    return list is List ? list : const [];
  }

  /// `commands/expand`: the message `/name args` sends (`/init`, or a custom command with its arguments).
  Future<String> expandCommand(String name, String args, {String? cwd}) async {
    final r = await call('commands/expand', {'name': name, 'args': args, if (cwd != null && cwd.isNotEmpty) 'cwd': cwd});
    final input = r is Map ? r['input'] : null;
    if (input is! String) throw AppServerException('commands/expand: no message');
    return input;
  }

  /// `memory/add`: adds `- text` to AGENTS.md at the root of the project of [cwd] (as `/memory`); its path.
  Future<String> addMemory(String text, {String? cwd}) async {
    final r = await call('memory/add', {'text': text, if (cwd != null && cwd.isNotEmpty) 'cwd': cwd});
    return r is Map && r['path'] is String ? r['path'] as String : 'AGENTS.md';
  }

  /// `files/list`: the files under [cwd] a message can name as `@path` (what `.gitignore` leaves out is left
  /// out), those whose path holds [query] first by name.
  Future<List<String>> listFiles({String? cwd, String query = '', int limit = 20}) async {
    final r = await call('files/list', {if (cwd != null && cwd.isNotEmpty) 'cwd': cwd, if (query.isNotEmpty) 'query': query, 'limit': limit});
    return _texts(r is Map ? r['files'] : null);
  }

  /// `folder/info`: the folder [cwd] (or the one session [sessionId] works in) and its project: whether it is
  /// trusted, whether it has its own settings. [CliFolder.cwd] is null when the session names no folder.
  Future<CliFolder> folderInfo({String? cwd, String? sessionId}) async {
    final r = await call('folder/info', {if (cwd != null && cwd.isNotEmpty) 'cwd': cwd, 'sessionId': ?sessionId});
    final m = r is Map ? r : const {};
    return CliFolder(
      cwd: m['cwd'] is String ? m['cwd'] as String : null,
      root: m['root'] is String ? m['root'] as String : null,
      trusted: m['trusted'] == true,
      projectSettings: m['projectSettings'] == true,
    );
  }

  /// `folder/trust`: trusts the project of [cwd] (or stops, as `ainum trust --off`); the project's root.
  Future<String> trustFolder(String cwd, {required bool trusted}) async {
    final r = await call('folder/trust', {'cwd': cwd, 'trusted': trusted});
    return r is Map && r['root'] is String ? r['root'] as String : cwd;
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
    final requested = message['method'];
    if (id is String && requested is String) {
      final params = message['params'];
      _onRequest(id, requested, params is Map ? params.cast<String, dynamic>() : const {});
      return;
    }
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
      if (e is AppServerMismatch) {
        throw AppServerStartError(
          '同梱のコマンドライン（ainum）とアプリの版が合わず、つなげません（やり取りの版: コマンドライン ${e.theirs ?? '不明'}、アプリ $appServerProtocol）。',
          '`ainum gui update` でアプリと中のコマンドラインを同じ版にそろえるか、AInum を入れ直してください。',
          path: path,
        );
      }
      final old = said.contains('app-server') || said.contains('unrecognized subcommand');
      throw AppServerStartError(
        old
            ? '同梱のコマンドライン（ainum）が古く、アプリとつなげません。'
            : 'コマンドライン（ainum）がアプリに応答しませんでした: ${startFailure(e, said)}',
        old
            ? 'AInum を最新版に更新するか、入れ直してください。'
            : '設定ファイル（settings.toml）が壊れていないか、`ainum doctor` で確かめてください。直らなければ AInum を入れ直してください。',
        path: path,
      );
    }
  }

  /// Why the first exchange with the command line failed: what went wrong on the app's side ([error], such
  /// as no answer in time), then what the program said as it ended ([said]: its error output and exit code).
  /// A program that only ended with code 0 and said nothing was closed by the app after the failure, so that
  /// adds nothing and is left out.
  static String startFailure(Object error, String said) {
    final reason = '$error'.trim();
    final ended = said.trim();
    if (ended.isEmpty || ended == '(exit 0)') return reason;
    if (reason.isEmpty) return ended;
    return '$reason / $ended';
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
  String? lastError;

  @override
  Future<Map<String, String>?> getAll(Iterable<String> ids) async {
    final asked = [for (final id in ids) if (CliKeys.validId(id)) id];
    if (asked.isEmpty) return const {};
    try {
      final r = await _client.call('secrets/get', {'ids': asked});
      final values = r is Map ? r['values'] : null;
      if (values is! Map) {
        lastError = 'the command line gave no list of keys';
        return null;
      }
      lastError = null;
      return {
        for (final e in values.entries)
          if (e.value is String && (e.value as String).isNotEmpty) '${e.key}': e.value as String,
      };
    } catch (e) {
      lastError = '$e';
      return null;
    }
  }

  @override
  Future<bool> set(String id, String value) async {
    if (!CliKeys.validId(id) || value.trim().isEmpty) return false;
    try {
      await _client.call('secrets/set', {'id': id, 'value': value.trim()});
      lastError = null;
      return true;
    } catch (e) {
      lastError = '$e';
      return false;
    }
  }

  @override
  Future<bool> remove(String id) async {
    if (!CliKeys.validId(id)) return false;
    try {
      await _client.call('secrets/remove', {'id': id});
      lastError = null;
      return true;
    } catch (e) {
      lastError = '$e';
      return false;
    }
  }
}
