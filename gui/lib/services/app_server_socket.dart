/// The WebSocket to `ainum web`'s `/__ainum/rpc`: the browser's own WebSocket in a browser; elsewhere there
/// is none (a PC starts its command line instead).
library;

export 'app_server_socket_io.dart' if (dart.library.js_interop) 'app_server_socket_web.dart';
