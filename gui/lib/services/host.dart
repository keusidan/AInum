import 'dart:io' show Platform;

import 'package:flutter/foundation.dart';

/// Where the app runs. In a browser `dart:io`'s [Platform] throws, so everything that asks which system it
/// is on asks here; [web] is checked first.
abstract final class Host {
  /// True in a browser. Tests set it to run the app as the browser version does.
  static bool web = kIsWeb;

  static bool get isAndroid => !web && Platform.isAndroid;
  static bool get isIOS => !web && Platform.isIOS;
  static bool get isLinux => !web && Platform.isLinux;
  static bool get isWindows => !web && Platform.isWindows;
  static bool get isMacOS => !web && Platform.isMacOS;

  /// A PC (Linux, Windows, macOS), not a browser.
  static bool get isDesktop => isLinux || isWindows || isMacOS;

  /// `linux`, `android`, … ; `web` in a browser.
  static String get os => web ? 'web' : Platform.operatingSystem;

  /// The system's version line ('' in a browser).
  static String get osVersion => web ? '' : Platform.operatingSystemVersion;

  /// The number of processor cores (a browser does not tell: 4 is assumed).
  static int get cores => web ? 4 : Platform.numberOfProcessors;

  /// True while `flutter test` runs (a browser has no environment).
  static bool get inFlutterTest => !web && Platform.environment.containsKey('FLUTTER_TEST');

  static String get pathSeparator => web ? '/' : Platform.pathSeparator;
}
