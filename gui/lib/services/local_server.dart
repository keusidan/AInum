import 'dart:async';
import 'dart:convert';

import 'package:http/http.dart' as http;

import 'cli_settings_file.dart';
import 'host.dart';

/// `ainum web`: the command line serving the browser version on this computer.
///
/// The page was opened from `http://127.0.0.1:<port>/?t=<token>`. With the token, the page may ask the
/// command line for its settings file (shared as the desktop app shares it) and send requests through it
/// ([client]): a browser may not read most other sites by itself, and the command line adds its own key
/// to a request for one of its providers, so the key never comes to the page.
class LocalServer {
  LocalServer(this.origin, this.token, {http.Client? direct}) : _direct = direct ?? http.Client();

  /// The page's own address (scheme, host and port).
  final Uri origin;

  /// The token of the address the page was opened from.
  final String token;

  /// A client that goes straight to the network, for the server's own endpoints.
  final http.Client _direct;

  /// The server the page came from, when there is one ([detect] found it).
  static LocalServer? current;

  /// The ids of the providers the command line has a key for (read by [readKeyIds]).
  Set<String> keyIds = const {};

  Map<String, String> get _auth => {'X-Ainum-Token': token};

  Uri _endpoint(String path) => origin.replace(path: path, query: null, fragment: null);

  /// The server the page was served by, or null (not in a browser, no token in the address, or a page
  /// served by anything else, such as GitHub Pages).
  static Future<LocalServer?> detect({Uri? page, http.Client? direct}) async {
    if (!Host.web) return null;
    final base = page ?? Uri.base;
    final token = base.queryParameters['t'] ?? '';
    if (!RegExp(r'^[0-9a-f]{64}$').hasMatch(token)) return null;
    if (base.host != '127.0.0.1' && base.host != 'localhost') return null;
    final server = LocalServer(Uri(scheme: base.scheme, host: base.host, port: base.port), token, direct: direct);
    try {
      final r = await server._direct.get(server._endpoint('/__ainum/info'), headers: server._auth).timeout(const Duration(seconds: 5));
      if (r.statusCode != 200) return null;
      final body = jsonDecode(r.body);
      if (body is! Map || body['app'] != 'ainum') return null;
    } catch (_) {
      return null;
    }
    await server.readKeyIds();
    return current = server;
  }

  /// Reads which providers the command line has a key for.
  Future<void> readKeyIds() async {
    try {
      final r = await _direct.get(_endpoint('/__ainum/cli/keys'), headers: _auth);
      final body = jsonDecode(r.body);
      if (r.statusCode == 200 && body is Map && body['ids'] is List) {
        keyIds = {for (final id in body['ids'] as List) '$id'};
      }
    } catch (_) {
      // no ids: the app shows those providers without a key
    }
  }

  /// The command line's settings file, through the server.
  late final CliSettingsSource settings = _ServerSettings(this);

  /// A client that sends every request through the server (requests to the page's own address go
  /// straight there).
  http.Client client() => LocalProxyClient(this);
}

/// The command line's settings file, read and written through `ainum web`.
class _ServerSettings implements CliSettingsSource {
  _ServerSettings(this.server);

  final LocalServer server;
  String? _stamp;
  String _path = 'settings.toml';

  @override
  String get path => _path;

  @override
  Future<CliSettingsText?> read() async {
    final r = await server._direct.get(server._endpoint('/__ainum/cli/settings'), headers: server._auth);
    if (r.statusCode != 200) throw StateError('ainum web: ${r.statusCode} ${r.body}');
    final body = jsonDecode(utf8.decode(r.bodyBytes)) as Map;
    _path = '${body['path'] ?? _path}';
    final text = body['text'];
    if (text is! String) {
      _stamp = null;
      return null;
    }
    final stamp = '${body['stamp']}';
    final changed = _stamp == null || stamp != _stamp;
    _stamp = stamp;
    return CliSettingsText(text, changed: changed);
  }

  @override
  Future<void> write(String text) async {
    final r = await server._direct.put(
      server._endpoint('/__ainum/cli/settings'),
      headers: {...server._auth, 'Content-Type': 'text/plain; charset=utf-8'},
      body: utf8.encode(text),
    );
    if (r.statusCode != 200) throw StateError('ainum web: ${r.statusCode} ${r.body}');
    final body = jsonDecode(r.body);
    if (body is Map) _stamp = '${body['stamp']}';
  }
}

/// Sends a request to `/__ainum/fetch` of the server with its address in `X-Ainum-Url`; the server makes
/// it and streams the answer back as it came.
class LocalProxyClient extends http.BaseClient {
  LocalProxyClient(this.server, {http.Client? inner}) : _inner = inner ?? server._direct;

  final LocalServer server;
  final http.Client _inner;

  /// The request that goes to the server for [request] (the same one when it is for the page's own address).
  http.BaseRequest wrap(http.BaseRequest request, Stream<List<int>> body) {
    final url = request.url;
    final same = url.scheme == server.origin.scheme && url.host == server.origin.host && url.port == server.origin.port;
    final out = http.StreamedRequest(request.method, same ? url : server._endpoint('/__ainum/fetch'))
      ..followRedirects = request.followRedirects
      ..maxRedirects = request.maxRedirects
      ..persistentConnection = request.persistentConnection;
    out.headers.addAll(request.headers);
    if (!same) {
      out.headers.addAll(server._auth);
      out.headers['X-Ainum-Url'] = url.toString();
    }
    if (request.contentLength != null) out.contentLength = request.contentLength;
    body.listen(out.sink.add, onError: out.sink.addError, onDone: out.sink.close, cancelOnError: true);
    return out;
  }

  @override
  Future<http.StreamedResponse> send(http.BaseRequest request) async {
    final forwarded = wrap(request, request.finalize());
    final r = await _inner.send(forwarded);
    return http.StreamedResponse(
      r.stream,
      r.statusCode,
      contentLength: r.contentLength,
      request: request,
      headers: r.headers,
      isRedirect: r.isRedirect,
      persistentConnection: r.persistentConnection,
      reasonPhrase: r.reasonPhrase,
    );
  }

  @override
  void close() {}
}
