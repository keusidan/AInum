/// Opens SQLite: the native library on a device and a PC, the WebAssembly build with its files in IndexedDB
/// in a browser.
library;

export 'sqlite_open_io.dart' if (dart.library.js_interop) 'sqlite_open_web.dart';
