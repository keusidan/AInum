import 'dart:io';
import 'host.dart';

/// What [CliSettingsSource.read] found.
class CliSettingsText {
  const CliSettingsText(this.text, {required this.changed});

  /// The whole file.
  final String text;

  /// Whether the file is different from the one read or written last (by its time and size).
  final bool changed;
}

/// Where the command line's settings are read and written: its file on this device
/// ([CliSettingsFile]), or, in the browser version served by `ainum web`, that command line's file
/// through the server.
abstract interface class CliSettingsSource {
  /// Where the file is, as shown to the user.
  String get path;

  /// The file's text, or null when there is no file. [CliSettingsText.changed] says whether it is
  /// another file than the one read or written last.
  Future<CliSettingsText?> read();

  /// Replaces the whole file with [text].
  Future<void> write(String text);
}

/// The command line's own settings file (`settings.toml`), where the app keeps the model settings
/// it shares with the command line.
///
/// The place is the one the command line itself uses: `$AINUM_HOME/config/settings.toml` when
/// AINUM_HOME (or the older ARCE_HOME) is set, else `ainum/settings.toml` (`arce/` before the command
/// line moved it) in the system's settings folder (Linux:
/// `$XDG_CONFIG_HOME` or `~/.config`; macOS: `~/Library/Application Support`; Windows: `%APPDATA%`).
/// On Android the command line runs in the app's Linux environment, whose home is the folder
/// `home` of the app's workspace. iOS and the web have no command line: nothing is shared there.
class CliSettingsFile implements CliSettingsSource {
  CliSettingsFile(this.file);

  final File file;

  DateTime? _modified;
  int? _length;

  @override
  String get path => file.path;

  /// The file for this device, or null where there is none (iOS, the web, and widget tests, which
  /// must never read or change the real file of the machine they run on). [androidWorkspace] is the
  /// app's workspace folder (the one the Linux environment shows as `/workspace`).
  static CliSettingsFile? detect({Directory? androidWorkspace}) {
    if (Host.web || Host.inFlutterTest) return null;
    final path = resolvePath(
      os: Platform.operatingSystem,
      env: Platform.environment,
      androidWorkspace: androidWorkspace?.path,
    );
    return path == null ? null : CliSettingsFile(File(path));
  }

  /// Where the command line keeps its settings on [os] (as `Platform.operatingSystem` names it),
  /// with the environment [env]; null where there is no command line.
  static String? resolvePath({
    required String os,
    required Map<String, String> env,
    String? androidWorkspace,
    bool Function(String path)? exists,
  }) {
    final there = exists ?? (String path) => Directory(path).existsSync();
    final windows = os == 'windows';
    String join(List<String> parts) => parts.join(windows ? r'\' : '/');
    String? value(String name) {
      final v = env[name];
      return v == null || v.isEmpty ? null : v;
    }

    // the command line's folder is `ainum`; an older one is still `arce` until it moves it
    String named(String base) => !there(join([base, 'ainum'])) && there(join([base, 'arce'])) ? 'arce' : 'ainum';

    switch (os) {
      case 'android':
        // the environment's HOME is /workspace/home and it clears every other variable: AINUM_HOME
        // and XDG_CONFIG_HOME never reach the command line there
        if (androidWorkspace == null || androidWorkspace.isEmpty) return null;
        final base = join([androidWorkspace, 'home', '.config']);
        return join([base, named(base), 'settings.toml']);
      case 'linux' || 'macos' || 'windows':
        final ainumHome = value('AINUM_HOME') ?? value('ARCE_HOME');
        if (ainumHome != null) return join([ainumHome, 'config', 'settings.toml']);
        final String? config;
        if (os == 'linux') {
          final xdg = value('XDG_CONFIG_HOME');
          // a relative XDG_CONFIG_HOME is ignored, as the specification says
          final home = value('HOME');
          config = xdg != null && xdg.startsWith('/')
              ? xdg
              : (home == null ? null : join([home, '.config']));
        } else if (os == 'macos') {
          final home = value('HOME');
          config = home == null ? null : join([home, 'Library', 'Application Support']);
        } else {
          config = value('APPDATA');
        }
        return config == null ? null : join([config, named(config), 'settings.toml']);
      default:
        return null;
    }
  }

  /// The file's text, or null when there is no file. [CliSettingsText.changed] says whether it is
  /// another file than the one this object read or wrote last.
  @override
  Future<CliSettingsText?> read() async {
    final FileStat stat;
    try {
      stat = await file.stat();
    } on FileSystemException {
      return null;
    }
    if (stat.type == FileSystemEntityType.notFound) {
      _modified = null;
      _length = null;
      return null;
    }
    final changed = _modified == null || stat.modified != _modified || stat.size != _length;
    final text = await file.readAsString();
    _modified = stat.modified;
    _length = stat.size;
    return CliSettingsText(text, changed: changed);
  }

  /// Replaces the file with [text] in one step: a temporary file in the same folder is written
  /// first and then renamed over it, so the command line never reads half a file. The folder is
  /// made when it is missing.
  @override
  Future<void> write(String text) async {
    final dir = file.parent;
    await dir.create(recursive: true);
    final temp = File(
      '${file.path}.$pid.${DateTime.now().microsecondsSinceEpoch}.tmp',
    );
    try {
      await temp.writeAsString(text, flush: true);
      try {
        await temp.rename(file.path);
      } on FileSystemException {
        // a system that will not rename over an existing file: remove it, then rename
        if (await file.exists()) await file.delete();
        await temp.rename(file.path);
      }
    } finally {
      if (await temp.exists()) {
        try {
          await temp.delete();
        } on FileSystemException {
          // a temporary file left behind does no harm
        }
      }
    }
    final stat = await file.stat();
    _modified = stat.modified;
    _length = stat.size;
  }
}
