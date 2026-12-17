import 'dart:io';

import 'package:arce_ai/services/device_model_api.dart';
import 'package:arce_ai/services/device_model_loader.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  final a = File('/models/qwen3-4b.gguf');
  final b = File('/models/gemma-2b.litertlm');

  DeviceModelLoader loader({String? loaded, String? Function(File)? refuse, List<String>? log, String? last}) {
    String? path = loaded;
    String? problem;
    return DeviceModelLoader(
      installed: () => [a, b],
      loadedPath: () => path,
      load: (file) async {
        log?.add(file.path);
        problem = refuse?.call(file);
        if (problem == null) path = file.path;
      },
      restoreLast: () async {
        if (last != null) path = last;
      },
      problem: () => problem,
    );
  }

  test('a model is named by its file name without the extension', () {
    expect(DeviceModelLoader.idOf(a), 'qwen3-4b');
    expect(DeviceModelLoader.idOf(b), 'gemma-2b');
  });

  test('the alias takes the model in memory, or the one used last', () async {
    expect(await loader(loaded: a.path).prepare(DeviceModelApi.alias), isNull);
    expect(await loader(last: b.path).prepare(''), isNull);
    expect(await loader().prepare(DeviceModelApi.alias), contains('No model is loaded'));
  });

  test('a named model is loaded unless it is in memory; a refusal is the message', () async {
    final log = <String>[];
    expect(await loader(loaded: a.path, log: log).prepare('qwen3-4b'), isNull);
    expect(log, isEmpty);
    expect(await loader(loaded: a.path, log: log).prepare('gemma-2b'), isNull);
    expect(log, [b.path]);
    expect(await loader().prepare('llama'), 'The device has no model llama');
    expect(await loader(refuse: (_) => 'too little memory').prepare('gemma-2b'), 'too little memory');
  });

  test('loads run one at a time', () async {
    final log = <String>[];
    final l = loader(log: log);
    final both = await Future.wait([l.prepare('qwen3-4b'), l.prepare('gemma-2b'), l.prepare('gemma-2b')]);
    expect(both, [null, null, null]);
    expect(log, [a.path, b.path], reason: 'the third finds its model in memory');
  });
}
