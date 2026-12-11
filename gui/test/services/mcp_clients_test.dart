import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/mcp/mcp_server.dart';
import 'package:flutter_test/flutter_test.dart';

import '../ui/app_test.dart' show makeApp;

/// A small MCP server on this machine that counts the requests it gets, by method.
class _CountingServer {
  late final HttpServer _server;
  final methods = <String>[];

  String get url => 'http://${_server.address.host}:${_server.port}/mcp';

  int count(String method) => methods.where((m) => m == method).length;

  Future<void> start() async {
    _server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    _server.listen((request) async {
      final body = jsonDecode(await utf8.decoder.bind(request).join()) as Map<String, Object?>;
      final method = body['method'] as String;
      methods.add(method);
      final id = body['id'];
      final result = switch (method) {
        'initialize' => {
            'protocolVersion': '2025-06-18',
            'capabilities': <String, Object?>{},
            'serverInfo': {'name': 'counting', 'version': '1'},
          },
        'tools/list' => {
            'tools': [
              {
                'name': 'echo',
                'description': 'Says it back',
                'inputSchema': {'type': 'object', 'properties': <String, Object?>{}},
              },
            ],
          },
        _ => null,
      };
      if (id == null) {
        request.response.statusCode = HttpStatus.accepted;
      } else {
        request.response.headers.contentType = ContentType.json;
        request.response.write(jsonEncode({'jsonrpc': '2.0', 'id': id, 'result': result}));
      }
      await request.response.close();
    });
  }

  Future<void> close() => _server.close(force: true);
}

void main() {
  testWidgets('the client of an MCP server is kept between uses, and made again when its settings change', (tester) async {
    final app = await makeApp(tester);
    // the test binding answers every HttpClient with 400; this test talks to a real server on this machine
    final overrides = HttpOverrides.current;
    HttpOverrides.global = null;
    addTearDown(() => HttpOverrides.global = overrides);
    final server = _CountingServer();
    await tester.runAsync(() async {
      await server.start();
      await app.settings.update((s) => s.copyWith(mcpServers: [McpServerConfig(id: 'local', name: 'Local', url: server.url)]));

      expect(await app.probeMcp('local'), contains('echo'));
      expect(await app.probeMcp('local'), contains('echo'));
      // one handshake for both: the second use goes straight to tools/list
      expect(server.count('initialize'), 1);
      expect(server.count('notifications/initialized'), 1);
      expect(server.count('tools/list'), 2);

      // a changed timeout is a new client, so a new handshake
      await app.settings.update((s) => s.copyWith(mcpTimeoutSeconds: s.mcpTimeoutSeconds + 20));
      expect(await app.probeMcp('local'), contains('echo'));
      expect(server.count('initialize'), 2);
      await server.close();
    });
  });
}
