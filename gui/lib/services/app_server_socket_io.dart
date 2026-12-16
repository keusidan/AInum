import 'app_server.dart';

/// Only the browser version connects over a WebSocket.
Future<AppServerLink> connectSocket(Uri url) => Future.error(UnsupportedError('no WebSocket outside a browser'));
