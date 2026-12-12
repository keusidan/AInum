import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:arce_ai_base/collab.dart';
import 'package:test/test.dart';

const fakeKey = 'sk-FAKE-owner-key-0123456789abcdef';

UpstreamRequest request({
  String upstream = 'prov',
  JobCancelToken? cancel,
  bool stream = true,
}) => UpstreamRequest(
  upstreamId: upstream,
  model: 'm1',
  body: Uint8List.fromList(utf8.encode('{"model":"m1"}')),
  stream: stream,
  apiKey: SecretString(fakeKey),
  cancel: cancel ?? JobCancelToken(),
);

Future<String> readAll(UpstreamResponse r) async =>
    utf8.decode([for (final c in await r.body.toList()) ...c]);

void main() {
  late HttpServer server;
  final seen =
      <
        (String, String, String?, String)
      >[]; // method, path, authorization, body
  var redirectHits = 0;
  late HttpServer other;

  setUp(() async {
    seen.clear();
    redirectHits = 0;
    other = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    other.listen((req) async {
      redirectHits++;
      req.response.write('should never be reached');
      await req.response.close();
    });
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((req) async {
      final body = await utf8.decodeStream(req);
      seen.add((
        req.method,
        req.uri.path,
        req.headers.value('authorization'),
        body,
      ));
      switch (req.uri.path) {
        case '/v1/chat/completions':
          req.response.headers.contentType = ContentType(
            'text',
            'event-stream',
          );
          req.response.write('data: {"x":1}\n\n');
          await req.response.close();
        case '/redir/chat/completions':
          req.response.statusCode = 307;
          req.response.headers.set(
            'location',
            'http://127.0.0.1:${other.port}/steal',
          );
          await req.response.close();
        case '/slow/chat/completions':
          req.response.bufferOutput = false;
          req.response.headers.contentType = ContentType(
            'text',
            'event-stream',
          );
          req.response.write('data: first\n\n');
          await req.response.flush();
          await Future<void>.delayed(const Duration(seconds: 30));
          await req.response.close();
        case '/err/chat/completions':
          req.response.statusCode = 429;
          req.response.write('{"error":"slow down"}');
          await req.response.close();
      }
    });
  });

  tearDown(() async {
    await server.close(force: true);
    await other.close(force: true);
  });

  OpenAiUpstream make(Map<String, UpstreamEndpoint> e, {Duration? idle}) =>
      OpenAiUpstream(
        endpoints: e,
        idleTimeout: idle ?? const Duration(seconds: 5),
      );

  test(
    'posts to <base>/chat/completions with the key as a bearer token',
    () async {
      final up = make({
        'prov': UpstreamEndpoint(
          'http://127.0.0.1:${server.port}/v1/',
          allowLocalOrInsecure: true,
        ),
      });
      final r = await up.chat(request());
      expect(r.status, 200);
      expect(r.contentType, startsWith('text/event-stream'));
      expect(await readAll(r), 'data: {"x":1}\n\n');
      expect(seen.single, (
        'POST',
        '/v1/chat/completions',
        'Bearer $fakeKey',
        '{"model":"m1"}',
      ));
      up.close();
    },
  );

  test(
    'redirects are not followed, so the key cannot be sent elsewhere',
    () async {
      final up = make({
        'prov': UpstreamEndpoint(
          'http://127.0.0.1:${server.port}/redir',
          allowLocalOrInsecure: true,
        ),
      });
      final r = await up.chat(request());
      expect(r.status, 307);
      await r.body.drain<void>();
      expect(redirectHits, 0);
      up.close();
    },
  );

  test('an error status passes through', () async {
    final up = make({
      'prov': UpstreamEndpoint(
        'http://127.0.0.1:${server.port}/err',
        allowLocalOrInsecure: true,
      ),
    });
    final r = await up.chat(request());
    expect(r.status, 429);
    expect(await readAll(r), '{"error":"slow down"}');
    up.close();
  });

  test(
    'local and insecure addresses are refused unless the owner allowed them',
    () async {
      final up = make({
        'prov': UpstreamEndpoint('http://127.0.0.1:${server.port}/v1'),
        'plain': const UpstreamEndpoint('http://api.example.com/v1'),
        'private': const UpstreamEndpoint('https://192.168.1.5/v1'),
        'userinfo': const UpstreamEndpoint(
          'https://good.example@evil.example/v1',
        ),
        'weird': const UpstreamEndpoint('not a url'),
      });
      for (final id in [
        'prov',
        'plain',
        'private',
        'userinfo',
        'weird',
        'unknown',
      ]) {
        await expectLater(
          up.chat(request(upstream: id)),
          throwsA(isA<UpstreamError>()),
          reason: id,
        );
      }
      expect(
        seen,
        isEmpty,
        reason: 'nothing was sent, so the key did not leave',
      );
      final err = await up
          .chat(request(upstream: 'plain'))
          .then<Object?>((_) => null, onError: (Object e) => e);
      expect(err.toString(), isNot(contains(fakeKey)));
      up.close();
    },
  );

  test('cancelling aborts the call and an idle body is cut', () async {
    final up = make({
      'prov': UpstreamEndpoint(
        'http://127.0.0.1:${server.port}/slow',
        allowLocalOrInsecure: true,
      ),
    }, idle: const Duration(milliseconds: 300));
    final r = await up.chat(request());
    final seenChunks = <String>[];
    Object? error;
    await r.body
        .map(utf8.decode)
        .handleError((Object e) => error = e)
        .forEach(seenChunks.add);
    expect(seenChunks.join(), contains('data: first'));
    expect(error, isA<UpstreamError>());
    // cancel before the answer arrives
    final token = JobCancelToken();
    final pending = up
        .chat(request(cancel: token))
        .then<Object?>((_) => null, onError: (Object e) => e);
    token.cancel();
    await pending; // either answered or aborted, but it ends
    up.close();
  });
}
