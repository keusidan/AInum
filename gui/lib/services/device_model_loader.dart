import 'dart:io';

import 'device_model_api.dart';

/// Puts the model a request of the device model API names into memory (its `prepareModel`): the command
/// line on the phone asks for a model by the name the API lists ([idOf]), or for [DeviceModelApi.alias],
/// which is whatever the app has in memory (the one used last when none is).
///
/// What it answers is the message the request fails with, in the API's words; null when the model is in
/// memory. Loads run one at a time.
class DeviceModelLoader {
  DeviceModelLoader({
    required this.installed,
    required this.loadedPath,
    required this.load,
    required this.problem,
    this.restoreLast,
  });

  /// The model files on the device.
  final List<File> Function() installed;

  /// The file in memory; null when none is.
  final String? Function() loadedPath;

  /// Loads [file] (it may decline: too little memory, an engine error; [problem] then says why).
  final Future<void> Function(File file) load;

  /// Loads the model used last, when it fits.
  final Future<void> Function()? restoreLast;

  /// Why the last load left the model out of memory; null when it did not say.
  final String? Function() problem;

  Future<void> _queue = Future.value();

  /// The name a file is listed under: its name without the extension.
  static String idOf(File f) {
    final name = f.uri.pathSegments.last;
    final dot = name.lastIndexOf('.');
    return dot > 0 ? name.substring(0, dot) : name;
  }

  Future<String?> prepare(String modelId) {
    final next = _queue.then((_) => _prepare(modelId.trim()));
    _queue = next.then((_) {}, onError: (_) {});
    return next;
  }

  Future<String?> _prepare(String wanted) async {
    if (wanted.isEmpty || wanted == DeviceModelApi.alias) {
      if (loadedPath() != null) return null;
      await restoreLast?.call();
      if (loadedPath() != null) return null;
      return problem() ?? 'No model is loaded on the device: load one in the app first';
    }
    final file = installed().where((f) => idOf(f) == wanted).firstOrNull;
    if (file == null) return 'The device has no model $wanted';
    if (loadedPath() == file.path) return null;
    await load(file);
    if (loadedPath() == file.path) return null;
    return problem() ?? 'The model $wanted could not be loaded';
  }
}
