import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/services/app_server.dart';
import 'package:arce_ai/services/provider_store.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A command line in memory that answers as `ainum app-server` does.
class FakeServer implements AppServerLink {
  FakeServer({this.protocol = 1});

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
  setUp(() {
    SharedPreferences.setMockInitialValues({});
    FlutterSecureStorage.setMockInitialValues({});
  });

  test('a command line that speaks another version of the messages is refused', () async {
    await expectLater(AppServerClient.open(FakeServer(protocol: 99)), throwsA(isA<AppServerException>()));
  });

  test('settings are read and written with their revision; a stale write is a conflict', () async {
    final server = FakeServer()..text = 'model = "a|b"\n';
    final client = await AppServerClient.open(server);
    final first = await client.settings.read();
    expect(first!.text, 'model = "a|b"\n');
    expect(first.changed, isTrue);
    expect((await client.settings.read())!.changed, isFalse);
    await client.settings.write('model = "c|d"\n');
    expect(server.text, 'model = "c|d"\n');
    expect((await client.settings.read())!.changed, isFalse, reason: 'its own write is not a change');
    server.text = 'model = "e|f"\n';
    await expectLater(
      client.settings.write('model = "g|h"\n'),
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
    final store = await ProviderStore.load(cliSettings: client.settings, cliKeys: client.keys);
    expect([for (final p in store.providers) p.id], ['groq']);
    expect(store.keyOf('groq'), 'gsk-1');

    // someone adds a provider in a terminal while the app writes: neither change is lost
    server.sneakIn = '${server.text}\n[[providers]]\nid = "openai"\nlabel = "OpenAI"\nbase_url = "https://api.openai.com/v1"\n';
    await store.save(store.byId('groq')!.copyWith(label: 'Groq 2'));
    expect(server.text, contains('openai'));
    expect(server.text, contains('Groq 2'));
    expect([for (final p in store.providers) p.id], containsAll(['groq', 'openai']));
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
    expect(client.info['protocolVersion'], 1);
    expect(await client.settings.read(), isNull);
    await client.settings.write('model = "a|b"\n');
    expect(File('${home.path}/config/settings.toml').readAsStringSync(), 'model = "a|b"\n');
    expect(await client.keys.set('groq', 'gsk-test'), isTrue);
    expect(await client.keys.getAll(['groq']), {'groq': 'gsk-test'});
    final changed = client.notices.firstWhere((n) => n.method == 'settings/changed');
    File('${home.path}/config/settings.toml').writeAsStringSync('model = "c|d"\n');
    await changed.timeout(const Duration(seconds: 5));
    expect((await client.settings.read())!.text, 'model = "c|d"\n');
    final run = await Process.run(real, ['secrets', 'get', '--json', 'groq'], environment: env);
    expect(run.stdout, contains('gsk-test'), reason: 'the command line in a terminal sees the same key');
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
