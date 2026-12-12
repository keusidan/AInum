/// The production [Upstream]: `POST <base URL>/chat/completions` to the owner's provider with the key as a
/// bearer token.
///
/// Security properties: the key goes into the `Authorization` header of this one call and nowhere else;
/// redirects are NOT followed (the key must not be sent to a host the owner did not choose); the destination
/// has to pass the application's destination check ([SecretHosts.problem]: https, no user info, no private or
/// local address) unless the owner explicitly allowed a local/insecure endpoint; errors thrown carry no
/// request or key data.
library;

import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import '../core/secret_placeholders.dart' show SecretHosts;
import 'owner_agent.dart';

/// Where a provider id leads.
class UpstreamEndpoint {
  const UpstreamEndpoint(this.baseUrl, {this.allowLocalOrInsecure = false});

  /// The provider's OpenAI-compatible base URL, e.g. `https://api.example.com/v1`.
  final String baseUrl;

  /// The owner explicitly allowed an `http` and/or private-address endpoint (a local model server).
  /// Off by default; the key is then sent in the clear to that address, so only use it for a machine the
  /// owner controls.
  final bool allowLocalOrInsecure;
}

class OpenAiUpstream implements Upstream {
  OpenAiUpstream({
    required Map<String, UpstreamEndpoint> endpoints,
    HttpClient? client,
    this.connectTimeout = const Duration(seconds: 30),
    this.responseTimeout = const Duration(seconds: 120),
    this.idleTimeout = const Duration(seconds: 120),
  }) : endpoints = Map.of(endpoints),
       _client = client ?? HttpClient();

  /// provider id (the values of `OwnerAgentConfig.models`) -> endpoint. May be changed while running.
  final Map<String, UpstreamEndpoint> endpoints;
  final HttpClient _client;

  /// Time allowed to connect.
  final Duration connectTimeout;

  /// Time allowed until the provider starts to answer.
  final Duration responseTimeout;

  /// A body that stays silent this long is cut.
  final Duration idleTimeout;

  Uri _target(UpstreamEndpoint e) {
    final base = e.baseUrl.trim().replaceAll(RegExp(r'/+$'), '');
    final url = '$base/chat/completions';
    final uri = Uri.tryParse(url);
    if (uri == null || !uri.hasScheme || uri.host.isEmpty) {
      throw const UpstreamError('the provider address is not valid');
    }
    if (e.allowLocalOrInsecure) {
      if (uri.scheme != 'http' && uri.scheme != 'https') {
        throw const UpstreamError('the provider address is not http(s)');
      }
      if (uri.userInfo.isNotEmpty) {
        throw const UpstreamError('the provider address has a user name');
      }
      return uri;
    }
    final problem = SecretHosts.problem(url, [uri.host]);
    if (problem != null)
      throw const UpstreamError('the provider address is not allowed');
    return uri;
  }

  @override
  Future<UpstreamResponse> chat(UpstreamRequest request) async {
    final endpoint = endpoints[request.upstreamId];
    if (endpoint == null) {
      throw const UpstreamError('no provider address for this model');
    }
    final uri = _target(endpoint);
    _client.connectionTimeout = connectTimeout;
    final HttpClientRequest req;
    try {
      req = await _client.postUrl(uri).timeout(connectTimeout);
    } on Object {
      throw const UpstreamError('could not connect to the provider');
    }
    req.followRedirects = false;
    req.headers.set('Content-Type', 'application/json');
    req.headers.set(
      'Accept',
      request.stream ? 'text/event-stream' : 'application/json',
    );
    req.headers.set('Authorization', 'Bearer ${request.apiKey.expose()}');
    req.contentLength = request.body.length;
    req.add(request.body);
    // stop the call when the job is cancelled
    unawaited(request.cancel.whenCancelled.then((_) => req.abort()));
    final HttpClientResponse resp;
    try {
      resp = await req.close().timeout(responseTimeout);
    } on Object {
      req.abort();
      throw const UpstreamError('the provider did not answer');
    }
    final body = resp.cast<List<int>>().timeout(
      idleTimeout,
      onTimeout: (sink) {
        sink.addError(const UpstreamError('the provider stopped answering'));
        sink.close();
      },
    );
    return UpstreamResponse(
      status: resp.statusCode,
      contentType: resp.headers.contentType?.toString(),
      body: body.map((c) => c is Uint8List ? c : Uint8List.fromList(c)),
    );
  }

  void close() => _client.close(force: true);
}
