import 'dart:convert';

import 'package:arce_ai/services/host.dart';
import 'package:arce_ai/services/local_server.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

void main() {
  final token = 'ab' * 32;
  final page = Uri.parse('http://127.0.0.1:37511/?t=$token');

  /// A server like `ainum web`: it answers only with the token, and keeps one settings file.
  MockClient server({List<http.Request>? seen, String? settings, Set<String> keys = const {'openai'}}) {
    var text = settings;
    var stamp = 1;
    return MockClient((request) async {
      seen?.add(request);
      if (!request.url.path.startsWith('/__ainum/')) return http.Response('page', 200);
      if (request.headers['X-Ainum-Token'] != token) return http.Response('no', 403);
      switch (request.url.path) {
        case '/__ainum/info':
          return http.Response(jsonEncode({'app': 'ainum', 'version': '2.0.8'}), 200);
        case '/__ainum/cli/keys':
          return http.Response(jsonEncode({'ids': keys.toList()}), 200);
        case '/__ainum/cli/settings':
          if (request.method == 'PUT') {
            text = request.body;
            stamp++;
            return http.Response(jsonEncode({'stamp': '$stamp'}), 200);
          }
          return http.Response(jsonEncode({'path': '/home/me/.config/arce/settings.toml', 'text': text, 'stamp': '$stamp'}), 200);
        case '/__ainum/fetch':
          return http.Response('proxied ${request.method} ${request.headers['X-Ainum-Url']} ${request.body}', 200);
        default:
          return http.Response('none', 404);
      }
    });
  }

  setUp(() => Host.web = true);
  tearDown(() {
    Host.web = false;
    LocalServer.current = null;
  });

  group('detect', () {
    test('finds the server the page came from, with the providers it has keys for', () async {
      final found = await LocalServer.detect(page: page, direct: server());
      expect(found, isNotNull);
      expect(LocalServer.current, same(found));
      expect(found!.origin, Uri.parse('http://127.0.0.1:37511'));
      expect(found.keyIds, {'openai'});
    });

    test('nothing outside a browser', () async {
      Host.web = false;
      expect(await LocalServer.detect(page: page, direct: server()), isNull);
    });

    test('nothing without a token, with a malformed one, or on another host', () async {
      expect(await LocalServer.detect(page: Uri.parse('http://127.0.0.1:37511/'), direct: server()), isNull);
      expect(await LocalServer.detect(page: Uri.parse('http://127.0.0.1:37511/?t=abc'), direct: server()), isNull);
      expect(await LocalServer.detect(page: Uri.parse('https://keusidan.github.io/AInum/?t=$token'), direct: server()), isNull);
    });

    test('nothing when the address answers with something else', () async {
      final other = MockClient((_) async => http.Response('{"app":"other"}', 200));
      expect(await LocalServer.detect(page: page, direct: other), isNull);
      final refused = MockClient((_) async => http.Response('no', 403));
      expect(await LocalServer.detect(page: page, direct: refused), isNull);
      final down = MockClient((_) async => throw http.ClientException('refused'));
      expect(await LocalServer.detect(page: page, direct: down), isNull);
    });
  });

  test('settings are read and written through the server, and report a change once', () async {
    final found = (await LocalServer.detect(page: page, direct: server(settings: 'model = "a"\n')))!;
    final settings = found.settings;
    final first = await settings.read();
    expect(first!.text, 'model = "a"\n');
    expect(first.changed, isTrue);
    expect(settings.path, '/home/me/.config/arce/settings.toml');
    expect((await settings.read())!.changed, isFalse);
    await settings.write('model = "b"\n');
    final after = await settings.read();
    expect(after!.text, 'model = "b"\n');
    // the app's own write is not news to it
    expect(after.changed, isFalse);
  });

  test('a missing settings file reads as none', () async {
    final found = (await LocalServer.detect(page: page, direct: server()))!;
    expect(await found.settings.read(), isNull);
  });

  group('the client', () {
    test('sends a request for another site through the server with the token', () async {
      final seen = <http.Request>[];
      final found = (await LocalServer.detect(page: page, direct: server(seen: seen)))!;
      final client = found.client();
      final r = await client.post(
        Uri.parse('https://api.openai.com/v1/chat/completions'),
        headers: {'Content-Type': 'application/json'},
        body: '{"x":1}',
      );
      expect(r.body, 'proxied POST https://api.openai.com/v1/chat/completions {"x":1}');
      final sent = seen.last;
      expect(sent.url.toString(), 'http://127.0.0.1:37511/__ainum/fetch');
      expect(sent.headers['X-Ainum-Token'], token);
      expect(sent.headers['Content-Type'], 'application/json');
      // no key in the browser: the server adds it
      expect(sent.headers.containsKey('Authorization'), isFalse);
    });

    test("sends a request for the page's own address straight there", () async {
      final seen = <http.Request>[];
      final found = (await LocalServer.detect(page: page, direct: server(seen: seen)))!;
      final r = await found.client().get(Uri.parse('http://127.0.0.1:37511/sqlite3.wasm'));
      expect(r.body, 'page');
      expect(seen.last.url.path, '/sqlite3.wasm');
      expect(seen.last.headers.containsKey('X-Ainum-Token'), isFalse);
    });

    test('runWithClient routes the default client through the server', () async {
      final seen = <http.Request>[];
      final found = (await LocalServer.detect(page: page, direct: server(seen: seen)))!;
      await http.runWithClient(() => http.Client().get(Uri.parse('https://huggingface.co/api/models')), found.client);
      expect(seen.last.headers['X-Ainum-Url'], 'https://huggingface.co/api/models');
    });
  });
}
