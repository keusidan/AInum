import 'dart:async';
import 'dart:js_interop';

import 'package:web/web.dart' as web;

import 'app_server.dart';

/// Opens the browser's WebSocket to [url]; each text message is one line of JSON-RPC.
Future<AppServerLink> connectSocket(Uri url) async {
  final socket = web.WebSocket(url.toString());
  final lines = StreamController<String>.broadcast();
  final done = Completer<String>();
  final opened = Completer<void>();
  socket.onopen = ((web.Event _) {
    if (!opened.isCompleted) opened.complete();
  }).toJS;
  socket.onmessage = ((web.MessageEvent e) {
    final data = e.data;
    if (data.isA<JSString>()) lines.add((data as JSString).toDart);
  }).toJS;
  socket.onerror = ((web.Event _) {
    if (!opened.isCompleted) opened.completeError(StateError('the WebSocket did not open'));
  }).toJS;
  socket.onclose = ((web.CloseEvent e) {
    if (!opened.isCompleted) opened.completeError(StateError('the WebSocket closed (${e.code})'));
    if (!done.isCompleted) done.complete('the WebSocket closed (${e.code} ${e.reason})');
    unawaited(lines.close());
  }).toJS;
  await opened.future.timeout(const Duration(seconds: 5));
  return _SocketLink(socket, lines.stream, done.future);
}

class _SocketLink implements AppServerLink {
  _SocketLink(this._socket, this.lines, this.done);

  final web.WebSocket _socket;

  @override
  final Stream<String> lines;

  @override
  final Future<String> done;

  @override
  void send(String line) {
    if (_socket.readyState == web.WebSocket.OPEN) _socket.send(line.toJS);
  }

  @override
  Future<void> close() async => _socket.close();
}
