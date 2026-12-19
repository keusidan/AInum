import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/core/chat_controller.dart';
import 'package:arce_ai/services/app_server.dart';
import 'package:arce_ai/services/app_server_sessions.dart';
import 'package:arce_ai/services/cli_sessions.dart' show FileSessionState;
import 'package:arce_ai/services/conversation_database.dart';
import 'package:arce_ai_base/ai.dart' show CliSettings;
import 'package:arce_ai/services/provider_store.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A command line in memory that answers as `ainum app-server` does.
class FakeServer implements AppServerLink {
  FakeServer({this.protocol = appServerProtocol});

  final int protocol;
  final _out = StreamController<String>.broadcast();
  final _done = Completer<String>();
  String? text;
  int writes = 0;
  final secrets = <String, String>{};

  /// Changes the file as someone else would, just before the next write arrives.
  String? sneakIn;

  String? get revision => text == null ? null : 'r${text.hashCode}-${text!.length}';

  @override
  Stream<String> get lines => _out.stream;

  @override
  Future<String> get done => _done.future;

  void notify(String method) => _out.add(jsonEncode({'jsonrpc': '2.0', 'method': method, 'params': {}}));

  void end(String why) {
    if (!_done.isCompleted) _done.complete(why);
  }

  @override
  void send(String line) {
    final m = jsonDecode(line) as Map;
    final id = m['id'];
    final params = (m['params'] as Map?) ?? {};
    Object? result;
    Map<String, Object?>? error;
    switch (m['method']) {
      case 'initialize':
        result = {'protocolVersion': protocol, 'version': 'test', 'settingsPath': '/x/settings.toml'};
      case 'settings/read':
        result = {'path': '/x/settings.toml', 'text': text, 'revision': revision};
      case 'settings/write':
        if (sneakIn != null) {
          text = sneakIn;
          sneakIn = null;
        }
        if (params['baseRevision'] != revision) {
          error = {'code': -32001, 'message': 'changed', 'data': {'text': text, 'revision': revision}};
        } else {
          text = params['text'] as String;
          writes++;
          result = {'revision': revision};
        }
      case 'secrets/list':
        result = {'ids': secrets.keys.toList()};
      case 'secrets/get':
        result = {
          'values': {for (final id in params['ids'] as List) if (secrets[id] != null) id: secrets[id]},
        };
      case 'secrets/set':
        secrets[params['id'] as String] = params['value'] as String;
        result = {};
      case 'secrets/remove':
        result = {'removed': secrets.remove(params['id']) != null};
      default:
        error = {'code': -32601, 'message': 'no such method'};
    }
    scheduleMicrotask(() => _out.add(jsonEncode({
          'jsonrpc': '2.0',
          'id': id,
          if (error != null) 'error': error else 'result': result,
        })));
  }

  @override
  Future<void> close() async => end('closed');
}

void main() {
  group('startFailure', () {
    test('keeps the app\'s reason when the program only ended because the app closed it', () {
      expect(AppServerClient.startFailure(AppServerException('the command line did not answer initialize'), '(exit 0)'),
          'the command line did not answer initialize');
    });
    test('adds what the program said when it failed on its own', () {
      expect(AppServerClient.startFailure(AppServerException('the command line is not running'), 'boom (exit 1)'),
          'the command line is not running / boom (exit 1)');
    });
    test('uses what the program said when the app has no reason', () {
      expect(AppServerClient.startFailure('', '(exit 2)'), '(exit 2)');
    });
  });

  setUp(() {
    SharedPreferences.setMockInitialValues({});
    FlutterSecureStorage.setMockInitialValues({});
  });

  test('a command line that speaks another version of the messages is refused', () async {
    await expectLater(AppServerClient.open(FakeServer(protocol: 99)), throwsA(isA<AppServerMismatch>().having((e) => e.theirs, "theirs", 99)));
  });

  test('settings are read and written with their revision; a stale write is a conflict', () async {
    final server = FakeServer()..text = 'model = "a|b"\n';
    final client = await AppServerClient.open(server);
    final src = client.settingsSource();
    final first = await src.read();
    expect(first!.text, 'model = "a|b"\n');
    expect(first.changed, isTrue);
    expect((await src.read())!.changed, isFalse);
    await src.write('model = "c|d"\n');
    expect(server.text, 'model = "c|d"\n');
    expect((await src.read())!.changed, isFalse, reason: 'its own write is not a change');
    server.text = 'model = "e|f"\n';
    await expectLater(
      src.write('model = "g|h"\n'),
      throwsA(isA<AppServerException>().having((e) => e.isConflict, 'conflict', isTrue)),
    );
    expect(server.text, 'model = "e|f"\n', reason: 'nobody else\'s change is overwritten');
  });

  test('keys go to the command line and come back from it', () async {
    final server = FakeServer();
    final client = await AppServerClient.open(server);
    expect(await client.keys.set('groq', ' gsk-1 '), isTrue);
    expect(server.secrets, {'groq': 'gsk-1'});
    expect(await client.keys.getAll(['groq', 'openai', 'Bad Id']), {'groq': 'gsk-1'});
    expect(await client.secretIds(), {'groq'});
    expect(await client.keys.remove('groq'), isTrue);
    expect(server.secrets, isEmpty);
  });

  test('notifications reach the app; a command line that ends fails what was waiting', () async {
    final server = FakeServer();
    final client = await AppServerClient.open(server);
    final seen = <String>[];
    client.notices.listen((n) => seen.add(n.method));
    server.notify('settings/changed');
    await pumpEventQueue();
    expect(seen, ['settings/changed']);
    server.end('it crashed');
    await pumpEventQueue();
    expect(client.goneReason, 'it crashed');
    await expectLater(client.call('settings/read'), throwsA(isA<AppServerException>()));
  });

  test('providers live in the command line: a change made meanwhile is read, then written over', () async {
    final server = FakeServer()
      ..text = '[[providers]]\nid = "groq"\nlabel = "Groq"\nbase_url = "https://api.groq.com/openai/v1"\n';
    server.secrets['groq'] = 'gsk-1';
    final client = await AppServerClient.open(server);
    final store = await ProviderStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys);
    expect([for (final p in store.providers) p.id], ['groq']);
    expect(store.keyOf('groq'), 'gsk-1');

    // someone adds a provider in a terminal while the app writes: neither change is lost
    server.sneakIn = '${server.text}\n[[providers]]\nid = "openai"\nlabel = "OpenAI"\nbase_url = "https://api.openai.com/v1"\n';
    await store.save(store.byId('groq')!.copyWith(label: 'Groq 2'));
    expect(server.text, contains('openai'));
    expect(server.text, contains('Groq 2'));
    expect([for (final p in store.providers) p.id], containsAll(['groq', 'openai']));
  });

  test('what only the app knows about a provider is in the file too, without the catalog', () async {
    final server = FakeServer()
      ..text = '[[providers]]\nid = "groq"\nname = "Groq"\nbase_url = "https://api.groq.com/openai/v1"\n';
    final client = await AppServerClient.open(server);
    final store = await ProviderStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys, appFieldsInFile: true);
    expect(server.text, contains('gui_providers'), reason: 'written once at the first start');
    await store.save(store.byId('groq')!.copyWith(autoFetchModels: false, catalog: const []));
    expect(CliSettings.parse(server.text!).guiProviders!.single['autoFetch'], false);
    expect(server.text, isNot(contains('catalog')));

    // another install of the app (nothing of its own yet) gets it from the file
    SharedPreferences.setMockInitialValues({});
    final fresh = await ProviderStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys, appFieldsInFile: true);
    expect(fresh.byId('groq')!.autoFetchModels, isFalse);
    expect(fresh.byId('groq')!.label, 'Groq');
  });

  group('the app\'s own settings and tokens live in the command line', () {
    test('the first start copies them over and keeps the app\'s copy; later ones read the file', () async {
      SharedPreferences.setMockInitialValues({'settings.v1': '{"maxTokens":1234,"theme":"dark"}'});
      FlutterSecureStorage.setMockInitialValues({'github_token': 'ghp-old', 'search_key_brave': 'BSA-1'});
      final server = FakeServer()..text = 'model = "a|b"\n';
      final client = await AppServerClient.open(server);
      final store = await SettingsStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys);
      expect(store.value.maxTokens, 1234);
      expect(server.text, contains('[gui]'));
      expect(server.text, contains('maxTokens = 1234'));
      final gui = CliSettings.parse(server.text!).gui!;
      expect(gui.containsKey('thinking'), isFalse, reason: 'a value left at its default is not written');
      expect(gui['desktopContainerName'], 'arce-workspace', reason: 'an older install keeps its container');
      expect(store.value.desktopContainerName, 'arce-workspace');
      expect(CliSettings.parse(server.text!).model, 'a|b', reason: 'the command line\'s own keys stay');
      expect(server.secrets['gui.github'], 'ghp-old');
      final prefs = await SharedPreferences.getInstance();
      expect(prefs.getString('settings.v1'), contains('1234'), reason: 'the backup stays');

      await store.update((s) => s.copyWith(maxTokens: 999));
      expect(server.text, contains('maxTokens = 999'));
      expect(prefs.getString('settings.v1'), contains('1234'), reason: 'the backup is not written any more');
      await store.setGithubToken('ghp-new');
      expect(server.secrets['gui.github'], 'ghp-new');
      await store.setGithubToken('');
      expect(server.secrets.containsKey('gui.github'), isFalse);

      // a token the user took away in a terminal does not come back from the backup
      final again = await SettingsStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys);
      expect(again.githubToken, '');
      expect(again.value.maxTokens, 999);
    });

    test('a new install writes only what was changed, and its container has the new name', () async {
      SharedPreferences.setMockInitialValues({});
      final server = FakeServer()..text = 'model = "a|b"\n';
      final client = await AppServerClient.open(server);
      final store = await SettingsStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys);
      expect(store.value.desktopContainerName, 'ainum-workspace');
      await store.update((s) => s.copyWith(maxTokens: 777));
      expect(CliSettings.parse(server.text!).gui, {'maxTokens': 777});
      final again = await SettingsStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys);
      expect(jsonEncode(again.value.toJson()), jsonEncode(store.value.toJson()), reason: 'the defaults fill the rest');
    });

    test('a change made in the file reaches the app', () async {
      final server = FakeServer()..text = '[gui]\nmaxTokens = 10\n';
      final client = await AppServerClient.open(server);
      final store = await SettingsStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys);
      expect(store.value.maxTokens, 10);
      server.text = '[gui]\nmaxTokens = 20\n';
      var told = 0;
      store.addListener(() => told++);
      await store.reloadFromCli();
      expect(store.value.maxTokens, 20);
      expect(told, 1);
    });

    test('secret ids the command line accepts, and two names never meet', () {
      expect(cliSecretId('github_token'), 'gui.github');
      expect(cliSecretId('search_key_brave-search'), 'gui.search.brave-search');
      expect(cliSecretId('mcp_token_abc'), 'gui.mcp.abc');
      final a = cliSecretId('shell_secret.MY_KEY');
      final b = cliSecretId('shell_secret.my_key');
      expect(a, isNot(b));
      for (final id in [a, b, cliSecretId('shell_secret.${'x' * 80}'), cliSecretId('shell_secret.日本')]) {
        expect(RegExp(r'^[a-z0-9][a-z0-9_.\-]{0,63}$').hasMatch(id), isTrue, reason: id);
      }
    });
  });

  // a real `ainum` when AINUM_TEST_APP_SERVER names one (the app's CI builds none), with its own home
  final real = Platform.environment['AINUM_TEST_APP_SERVER'] ?? '';
  test('the real command line: settings, keys and a change made in a terminal', () async {
    final home = Directory.systemTemp.createTempSync('ainum_app_server');
    addTearDown(() => home.deleteSync(recursive: true));
    final env = {...Platform.environment, 'AINUM_HOME': home.path, 'AINUM_SECRET_BACKEND': 'file'};
    final process = await Process.start(real, ['app-server'], environment: env);
    final link = _RealLink(process);
    final client = await AppServerClient.open(link);
    addTearDown(client.close);
    final src = client.settingsSource();
    expect(client.info['protocolVersion'], appServerProtocol);
    expect(await src.read(), isNull);
    await src.write('model = "a|b"\n');
    expect(File('${home.path}/config/settings.toml').readAsStringSync(), 'model = "a|b"\n');
    expect(await client.keys.set('groq', 'gsk-test'), isTrue);
    expect(await client.keys.getAll(['groq']), {'groq': 'gsk-test'});
    final changed = client.notices.firstWhere((n) => n.method == 'settings/changed');
    File('${home.path}/config/settings.toml').writeAsStringSync('model = "c|d"\n');
    await changed.timeout(const Duration(seconds: 5));
    expect((await src.read())!.text, 'model = "c|d"\n');
    final run = await Process.run(real, ['secrets', 'get', '--json', 'groq'], environment: env);
    expect(run.stdout, contains('gsk-test'), reason: 'the command line in a terminal sees the same key');

    // the app's own settings in the table `gui`: the command line keeps them when it changes the file
    final store = await SettingsStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys);
    await store.update((s) => s.copyWith(maxTokens: 4321));
    await store.setGithubToken('ghp-test');
    final set = await Process.run(real, ['config', 'set', 'model', 'x|y'], environment: env);
    expect(set.exitCode, 0, reason: '${set.stderr}');
    final after = CliSettings.parse(File('${home.path}/config/settings.toml').readAsStringSync());
    expect(after.model, 'x|y');
    expect(after.gui?['maxTokens'], 4321);
    expect(after.gui?.containsKey('desktopDangerPatterns'), isFalse, reason: 'defaults are not written');
    final again = await SettingsStore.load(cliSettings: client.settingsSource(), cliKeys: client.keys);
    expect(jsonEncode(again.value.toJson()), jsonEncode(store.value.toJson()));
    expect(again.githubToken, 'ghp-test');

    // a comment written by hand survives a change made in the app, and the table `gui` stays last
    final file = File('${home.path}/config/settings.toml');
    file.writeAsStringSync('# my note\n${file.readAsStringSync()}');
    await again.update((s) => s.copyWith(maxTokens: 5555));
    final text = file.readAsStringSync();
    expect(text, startsWith('# my note\nmodel = "x|y"'));
    expect(text.substring(text.lastIndexOf('[')), startsWith('[gui]'));
    expect(CliSettings.parse(text).gui?['maxTokens'], 5555);
  }, skip: real.isEmpty ? 'AINUM_TEST_APP_SERVER is not set' : false);

  test('the real command line: session files through the app-server', () async {
    final home = Directory.systemTemp.createTempSync('ainum_app_server_sessions');
    addTearDown(() => home.deleteSync(recursive: true));
    final env = {...Platform.environment, 'AINUM_HOME': home.path, 'AINUM_SECRET_BACKEND': 'file'};
    final process = await Process.start(real, ['app-server'], environment: env);
    final client = await AppServerClient.open(_RealLink(process));
    addTearDown(client.close);
    final list = await client.call('sessions/list') as Map;
    // the folder the app itself used before (see CliSessions.resolvePath), so its stamps carry over
    expect(list['dir'], '${home.path}/data/sessions');
    expect(list['sessions'], isEmpty);
    final dir = list['dir'] as String;

    final support = Directory('${home.path}/support');
    final db = await ConversationDatabase.open(
      supportDirectory: support,
      cli: (s) => AppServerSessions(client, state: FileSessionState(File('${s.path}/cli_sessions.json')), cwd: '/w'),
    );
    addTearDown(db.close);
    final id = await db.save(
      null,
      ConversationSnapshot.fromJson({
        'messages': [
          {'id': 0, 'role': 'user', 'text': 'hello', 'time': 1700000000000},
          {'id': 1, 'role': 'assistant', 'text': 'hi', 'time': 1700000000000},
        ],
        'history': [
          {'type': 'user', 'text': 'hello'},
          {'type': 'assistant', 'text': 'hi', 'toolCallJson': null},
        ],
        'nextId': 2,
      }),
      generating: false,
    );
    final file = File('$dir/$id.jsonl');
    final kinds = [for (final l in file.readAsLinesSync()) (jsonDecode(l) as Map)['t']];
    expect(kinds, ['meta', 'title', 'msg', 'msg', 'gui_meta', 'gui']);
    // the server's revision is the stamp the app kept before: mtime in ms and size
    final stat = file.statSync();
    final revision = '${stat.modified.millisecondsSinceEpoch}:${stat.size}';
    final state = jsonDecode(File('${support.path}/cli_sessions.json').readAsStringSync()) as Map;
    expect(state['dir'], dir);
    expect(state['files'], {id: revision});
    final read = await client.call('sessions/read', {'id': id}) as Map;
    expect(read['revision'], revision);
    expect(read['text'], file.readAsStringSync());

    Matcher code(int code) => throwsA(isA<AppServerException>().having((e) => e.code, 'code', code));
    await expectLater(client.call('sessions/append', {'id': id, 'text': '{"t":"turn"}', 'baseRevision': '1:1'}), code(-32001));
    await expectLater(client.call('sessions/append', {'id': id, 'text': 'not json', 'baseRevision': revision}), code(-32005));
    await expectLater(client.call('sessions/read', {'id': 'Bad Id'}), code(-32602));
    expect(file.statSync().size, stat.size, reason: 'nothing written by a refused append');
    expect(await db.syncFromCli(), isEmpty, reason: 'the app\'s own write is not read back');

    // the command line in a terminal goes on with it: the server says so, and the app takes it in
    final changed = client.notices.firstWhere((n) => n.method == 'sessions/changed');
    file.writeAsStringSync('${jsonEncode({'t': 'msg', 'm': {'role': 'user', 'content': 'from terminal'}})}\n', mode: FileMode.append);
    final notice = await changed.timeout(const Duration(seconds: 5));
    expect([for (final c in notice.params['changed'] as List) (c as Map)['id']], contains(id));
    expect(await db.syncFromCli(), {id});
    expect((await db.get(id))!.messages.last.text, 'from terminal');

    await db.rename(id, 'Renamed');
    expect(jsonDecode(file.readAsLinesSync().last), {'t': 'title', 'title': 'Renamed'});
    await db.delete(id);
    expect(file.existsSync(), isFalse);
    expect(File('$dir/.trash/$id.jsonl').existsSync(), isTrue);
  }, skip: real.isEmpty ? 'AINUM_TEST_APP_SERVER is not set' : false);

  test('on Android the app starts the command line with the home of the Linux environment', () {
    expect(AppServerClient.androidEnvironment('/data/ws/home'), {
      'HOME': '/data/ws/home',
      'AINUM_SECRET_BACKEND': 'file',
      'AINUM_BUNDLED': 'android',
    });
    // the device model's local API: its token is the command line's secret of the provider `device`
    expect(AppServerClient.androidEnvironment('/data/ws/home', deviceToken: 'tok-123')['AINUM_SECRET_DEVICE'], 'tok-123');
    expect(AppServerClient.androidEnvironment('/data/ws/home', deviceToken: '').containsKey('AINUM_SECRET_DEVICE'), isFalse);
  });

  // The Android copy and the copy inside proot see one home (the app's workspace/home, /workspace/home
  // inside): what one writes the other reads. Shown here with the PC build, which finds its folders the same way.
  test('the real command line started as on Android shares its files with a terminal of the same home', () async {
    final ws = Directory.systemTemp.createTempSync('ainum_android_home');
    addTearDown(() => ws.deleteSync(recursive: true));
    final home = '${ws.path}/home';
    Directory(home).createSync();
    final parent = Map.of(Platform.environment)
      ..removeWhere((k, _) => k.startsWith('XDG_') || k == 'AINUM_HOME' || k == 'ARCE_HOME');
    final process = await Process.start(real, ['app-server'],
        environment: {...parent, ...AppServerClient.androidEnvironment(home)}, includeParentEnvironment: false);
    final client = await AppServerClient.open(_RealLink(process));
    addTearDown(client.close);
    await client.settingsSource().write('model = "a|b"\n');
    expect(File('$home/.config/ainum/settings.toml').readAsStringSync(), 'model = "a|b"\n');
    expect(await client.keys.set('groq', 'gsk-test'), isTrue);
    final terminal = {...parent, 'HOME': home};
    final run = await Process.run(real, ['secrets', 'get', '--json', 'groq'], environment: terminal, includeParentEnvironment: false);
    expect(run.stdout, contains('gsk-test'), reason: '${run.stderr}');
    final shown = await Process.run(real, ['config', 'get', 'model'], environment: terminal, includeParentEnvironment: false);
    expect('${shown.stdout}', contains('a|b'), reason: '${shown.stderr}');
  }, skip: real.isEmpty ? 'AINUM_TEST_APP_SERVER is not set' : false);
}

class _RealLink implements AppServerLink {
  _RealLink(this._p) : lines = _p.stdout.transform(utf8.decoder).transform(const LineSplitter()).asBroadcastStream();

  final Process _p;

  @override
  final Stream<String> lines;

  @override
  Future<String> get done => _p.exitCode.then((c) => 'exit $c');

  @override
  void send(String line) => _p.stdin.writeln(line);

  @override
  Future<void> close() async {
    await _p.stdin.close();
    await _p.exitCode;
  }
}
