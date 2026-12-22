import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/ai/fallback.dart';
import 'package:arce_ai/ai/model_info.dart';
import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/services/cli_keys.dart';
import 'package:arce_ai/services/cli_settings_file.dart';
import 'package:arce_ai/services/device_model_api.dart';
import 'package:arce_ai/services/provider_store.dart';
import 'package:arce_ai_base/ai.dart' show CliSettings;
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// The command line's file as it may look: a provider with fields only the command line has, and
/// keys the app does not share.
const _cliFile = '''
model = "cli|m1"
mode = "auto-edit"
fallback_enabled = false

[limits]
max_tool_rounds = 12

[[fallback]]
from = "cli|m1"
targets = ["cli|m2"]

[[providers]]
id = "cli"
name = "From the command line"
base_url = "https://cli.example/v1"
api_key_env = "CLI_TEST_KEY"
stream_usage = false

[[providers.models]]
id = "m1"
temperature = 0.3

[[providers.models]]
id = "m2"
''';

const _gui = ProviderConfig(
  id: 'gui',
  label: 'Only in the app',
  baseUrl: 'https://gui.example/v1',
  models: [ModelConfig(id: 'g1', name: 'G1')],
);

/// The command line's provider as the app saved it before, with what only the app knows.
const _cliAsSaved = ProviderConfig(
  id: 'cli',
  label: 'old name',
  baseUrl: 'https://old.example/v1',
  catalog: [ModelInfo('m9', contextTokens: 4096)],
  catalogAt: 7,
  api: ProviderApi.responses,
  models: [ModelConfig(id: 'm1', name: 'm1', vision: true, serviceTier: 'flex')],
);

void _prefs(Map<String, Object> values) => SharedPreferences.setMockInitialValues(values);

Map<String, Object> _saved(List<ProviderConfig> providers, {String? active}) => {
  'providers.v1': ProviderList.encode(providers),
  'providers.active': ?active,
};

/// A command line that keeps keys in memory and notes what it was run with.
class FakeCli {
  final keys = <String, String>{};
  final calls = <List<String>>[];
  final inputs = <String?>[];
  String backend = 'keyring';
  bool broken = false;

  Future<CliRunResult> run(String executable, List<String> arguments, {String? stdin}) async {
    calls.add(arguments);
    inputs.add(stdin);
    if (broken) return const CliRunResult(1, '', 'Error: the key store is locked');
    switch (arguments) {
      case ['secrets', 'backend']:
        return CliRunResult(0, '$backend\n', '');
      case ['secrets', 'get', '--json', ...final ids]:
        return CliRunResult(0, '${jsonEncode({for (final id in ids) if (keys[id] != null) id: keys[id]})}\n', '');
      case ['secrets', 'set', final id]:
        keys[id] = stdin!.trim();
        return const CliRunResult(0, 'Saved', '');
      case ['secrets', 'rm', final id]:
        if (keys.remove(id) == null) return CliRunResult(1, '', 'Error: no secret $id');
        return const CliRunResult(0, 'Removed', '');
    }
    return const CliRunResult(2, '', 'unknown command');
  }
}

void main() {
  late Directory dir;
  late CliSettingsFile file;

  setUp(() {
    dir = Directory.systemTemp.createTempSync('arce_cli_sync');
    file = CliSettingsFile(File('${dir.path}/config/arce/settings.toml'));
    FlutterSecureStorage.setMockInitialValues({});
  });
  tearDown(() => dir.deleteSync(recursive: true));

  CliSettings fileNow() => CliSettings.parse(file.file.readAsStringSync());

  Future<ProviderStore> load({CliKeys? keys}) => ProviderStore.load(cliSettings: file, cliKeys: keys);

  group('where the command line keeps its settings', () {
    String? at(String os, Map<String, String> env, {String? workspace}) =>
        CliSettingsFile.resolvePath(os: os, env: env, androidWorkspace: workspace);

    test('ARCE_HOME (the older name) first, then the system settings folder, as the command line does', () {
      expect(at('linux', {'ARCE_HOME': '/opt/arce', 'HOME': '/home/u'}), '/opt/arce/config/settings.toml');
      expect(at('linux', {'XDG_CONFIG_HOME': '/xdg', 'HOME': '/home/u'}), '/xdg/ainum/settings.toml');
      expect(at('linux', {'XDG_CONFIG_HOME': 'relative', 'HOME': '/home/u'}), '/home/u/.config/ainum/settings.toml');
      expect(at('linux', {'HOME': '/home/u'}), '/home/u/.config/ainum/settings.toml');
      expect(at('linux', {}), isNull);
      expect(at('macos', {'HOME': '/Users/u'}), '/Users/u/Library/Application Support/ainum/settings.toml');
      expect(at('windows', {'APPDATA': r'C:\Users\u\AppData\Roaming'}), r'C:\Users\u\AppData\Roaming\ainum\settings.toml');
      expect(at('windows', {'ARCE_HOME': r'D:\arce', 'APPDATA': r'C:\x'}), r'D:\arce\config\settings.toml');
    });

    test('AINUM_HOME before ARCE_HOME, and the older arce folder until the command line moves it', () {
      expect(at('linux', {'AINUM_HOME': '/opt/ainum', 'ARCE_HOME': '/opt/arce'}), '/opt/ainum/config/settings.toml');
      expect(
        CliSettingsFile.resolvePath(os: 'linux', env: {'HOME': '/home/u'}, exists: (p) => p == '/home/u/.config/arce'),
        '/home/u/.config/arce/settings.toml',
      );
    });

    test("Android: the home of the app's Linux environment; iOS: none", () {
      expect(
        at('android', {'ARCE_HOME': '/ignored'}, workspace: '/data/user/0/ai.arce.app/files/workspace'),
        '/data/user/0/ai.arce.app/files/workspace/home/.config/ainum/settings.toml',
      );
      expect(at('android', {}), isNull);
      expect(at('ios', {'HOME': '/x'}), isNull);
    });

    test('widget tests never get the real file', () {
      expect(CliSettingsFile.detect(), isNull);
    });
  });

  group('the bundled command line', () {
    test('is in bin next to the program (inside Resources of a macOS bundle)', () {
      expect(CliKeys.bundledPath(os: 'linux', resolvedExecutable: '/opt/ainum/ainum'), '/opt/ainum/bin/ainum');
      expect(CliKeys.bundledPath(os: 'windows', resolvedExecutable: r'C:\Apps\AInum\ainum.exe'), r'C:\Apps\AInum\bin\ainum.exe');
      expect(
        CliKeys.bundledPath(os: 'macos', resolvedExecutable: '/Applications/AInum.app/Contents/MacOS/AInum'),
        '/Applications/AInum.app/Contents/Resources/bin/ainum',
      );
      expect(CliKeys.bundledPath(os: 'android', resolvedExecutable: '/system/bin/app_process'), isNull);
      expect(CliKeys.bundledPath(os: 'ios', resolvedExecutable: '/var/app/Runner'), isNull);
    });

    test('is used for keys only when it says they go to the key store', () async {
      final cli = FakeCli();
      expect(await CliKeys.probe('/x/ainum', runner: cli.run), isNotNull);
      cli.backend = 'file';
      expect(await CliKeys.probe('/x/ainum', runner: cli.run), isNull);
      cli.broken = true;
      expect(await CliKeys.probe('/x/ainum', runner: cli.run), isNull);
      expect(await CliKeys.detect(runner: cli.run), isNull, reason: 'never in widget tests');
    });
  });

  group('the settings file', () {
    test('is written in one step, its folder made, and no temporary file is left', () async {
      await file.write('model = "a|b"\n');
      expect(file.file.readAsStringSync(), 'model = "a|b"\n');
      expect(file.file.parent.listSync().map((e) => e.path.split(Platform.pathSeparator).last), ['settings.toml']);
      await file.write('model = "c|d"\n');
      expect(file.file.readAsStringSync(), 'model = "c|d"\n');
    });

    test('says whether it changed since it was read or written last', () async {
      expect(await file.read(), isNull);
      await file.write('x = 1\n');
      expect((await file.read())!.changed, isFalse);
      file.file.writeAsStringSync('x = 12345\n');
      expect((await file.read())!.changed, isTrue);
      expect((await file.read())!.changed, isFalse);
    });
  });

  group('providers, CLI first', () {
    test("the file's providers become the app's, with what only the app knows kept by id", () async {
      await file.write(_cliFile);
      _prefs(_saved([_cliAsSaved]));
      final store = await load();
      final cli = store.byId('cli')!;
      expect(cli.label, 'From the command line');
      expect(cli.baseUrl, 'https://cli.example/v1');
      expect((cli.catalogAt, cli.api, cli.catalog.single.id), (7, ProviderApi.responses, 'm9'));
      expect(cli.models.map((m) => m.id), ['m1', 'm2']);
      expect((cli.models.first.vision, cli.models.first.serviceTier), (true, 'flex'));
      expect(cli.models.first.param('temperature'), 0.3);
    });

    test('a provider only the app had goes into the file once; after that, one missing from the file is gone', () async {
      await file.write(_cliFile);
      _prefs(_saved([_gui]));
      final store = await load();
      expect(store.providers.map((p) => p.id), ['cli', 'gui']);
      expect(fileNow().providerIds, ['cli', 'gui']);
      expect(fileNow().providerTable('cli')!['api_key_env'], 'CLI_TEST_KEY', reason: "the command line's own field stays");
      expect(fileNow().valueOf('mode'), 'auto-edit', reason: 'and every key the app does not share');
      expect(fileNow().valueOf('limits'), {'max_tool_rounds': 12});

      // the command line removes it
      final doc = fileNow()..removeProvider('gui');
      await file.write(doc.encode());
      final again = await load();
      expect(again.providers.map((p) => p.id), ['cli']);
    });

    test('with no file yet, the app writes its own settings into a new one', () async {
      _prefs(_saved([_gui], active: 'gui'));
      final store = await load();
      expect(store.providers.map((p) => p.id), ['gui']);
      expect(fileNow().providerIds, ['gui']);
      expect(fileNow().model, 'gui|g1');
    });

    test('saving, removing and choosing in the app write the file; the device model does not change it', () async {
      await file.write(_cliFile);
      _prefs({});
      final store = await load();
      await store.save(store.byId('cli')!.copyWith(label: 'Renamed'));
      expect(fileNow().providers()!.single.label, 'Renamed');
      expect(fileNow().providerTable('cli')!['stream_usage'], false);

      await store.save(_gui);
      await store.setActiveModel('gui', 'g1');
      expect(fileNow().model, 'gui|g1');
      await store.setActive(ProviderList.localId);
      expect(fileNow().model, 'gui|g1', reason: "the device model is the app's own choice");

      await store.remove('gui');
      expect(fileNow().providerIds, ['cli']);
      expect(fileNow().model, isNull, reason: 'the default model named the removed provider');
      expect(store.isCloud, isFalse, reason: 'no other model is chosen in its place');
      file.file.writeAsStringSync(_cliFile.replaceFirst('"cli|m1"', '"gui|g1"').replaceFirst('id = "cli"', 'id = "gui"').replaceFirst('id = "m1"', 'id = "g1"'));
      await store.reloadFromCli();
      expect(store.activeId, 'gui', reason: 'named again in the file: chosen again');
    });

    test("the device model's local API goes into the file for the command line, and the app does not list it", () async {
      await file.write(_cliFile);
      _prefs({});
      final store = await load();
      await store.setCliProviderTable(DeviceModelApi.cliProviderTable(Uri.parse('http://127.0.0.1:4100/v1'), contextTokens: 8192));
      expect(fileNow().providerIds, ['cli', 'device']);
      expect(fileNow().providerTable('device')!['base_url'], 'http://127.0.0.1:4100/v1');
      expect(store.byId('device'), isNull);
      // the app's own changes keep it
      await store.save(_gui);
      expect(fileNow().providerIds, ['cli', 'device', 'gui']);
      await store.reloadFromCli();
      expect(store.providers.map((p) => p.id), ['cli', 'gui']);
      // the app keeps no fields of its own for it
      expect((fileNow().guiProviders ?? const []).map((t) => t['id']), isNot(contains('device')));
    });

    test('model = "p|m" chooses the provider and the model; a demo or unknown one leaves the choice', () async {
      await file.write(_cliFile.replaceFirst('model = "cli|m1"', 'model = "cli|m2"'));
      _prefs({});
      var store = await load();
      expect((store.activeId, store.activeModelId), ('cli', 'm2'));

      await file.write(_cliFile.replaceFirst('model = "cli|m1"', 'model = "demo|arce-demo"'));
      _prefs(_saved([_gui], active: 'gui'));
      store = await load();
      expect(store.activeId, 'gui');
    });

    test('the device model chosen in the app stays after a restart until the file names another model', () async {
      await file.write(_cliFile);
      _prefs({});
      final store = await load();
      expect(store.activeId, 'cli');
      await store.setActive(ProviderList.localId);
      final again = await ProviderStore.load(cliSettings: CliSettingsFile(file.file));
      expect(again.activeId, ProviderList.localId);

      final doc = fileNow()..model = 'cli|m2';
      await file.write(doc.encode());
      final third = await ProviderStore.load(cliSettings: CliSettingsFile(file.file));
      expect((third.activeId, third.activeModelId), ('cli', 'm2'));
    });

    test('fallback rules and their switch: the file wins, and a change in the app is written there', () async {
      await file.write(_cliFile);
      _prefs({
        'providers.fallback.v1': jsonEncode([const FallbackRule(from: '*', targets: ['x|y']).toJson()]),
      });
      final store = await load();
      expect(store.fallbackRules.single.from, 'cli|m1');
      expect(store.cliFallbackEnabled, isFalse);

      await store.setFallbackRules([const FallbackRule(from: 'cli|*', targets: ['cli|m2'], statuses: {429})]);
      expect(fileNow().fallback!.single.from, 'cli|*');
      expect(fileNow().fallback!.single.statuses, {429});
      await store.setFallbackEnabled(true);
      expect(fileNow().fallbackEnabled, isTrue);
    });

    test('a change made by the command line while the app runs reaches it when it comes back', () async {
      await file.write(_cliFile);
      _prefs({});
      final store = await load();
      var told = 0;
      store.addListener(() => told++);
      final doc = fileNow()
        ..upsertProvider(const ProviderConfig(id: 'added', label: 'Added later', baseUrl: 'https://added.example/v1', models: [ModelConfig(id: 'a', name: 'a')]))
        ..fallbackEnabled = true;
      file.file.writeAsStringSync(doc.encode());
      bool? switched;
      store.onCliFallbackEnabled = (on) => switched = on;
      await store.reloadFromCli();
      expect(store.byId('added')?.label, 'Added later');
      expect(switched, isTrue);
      expect(told, greaterThan(0));
    });

    test('a provider added by the command line is not lost when the app writes before it reloads', () async {
      await file.write(_cliFile);
      _prefs({});
      final store = await load();
      final doc = fileNow()..upsertProvider(const ProviderConfig(id: 'added', label: 'Added', baseUrl: 'https://added.example/v1'));
      file.file.writeAsStringSync(doc.encode());
      await store.save(_gui);
      expect(fileNow().providerIds, ['cli', 'added', 'gui']);
      expect(store.byId('added'), isNotNull, reason: 'and the app has it at once');
    });

    test('a file that cannot be read is never overwritten; the app keeps its own and says so once', () async {
      const broken = 'providers = [ this is not toml';
      file.file.parent.createSync(recursive: true);
      file.file.writeAsStringSync(broken);
      _prefs(_saved([_gui], active: 'gui'));
      final store = await load();
      final notices = <String>[];
      store.onNotice = notices.add;
      await Future<void>.delayed(Duration.zero);
      expect(store.providers.map((p) => p.id), ['gui']);
      expect(store.cliSettingsBroken, isTrue);
      await store.save(_gui.copyWith(label: 'changed'));
      await store.setActiveModel('gui', 'g1');
      expect(file.file.readAsStringSync(), broken);
      expect(notices, hasLength(1));
      expect(notices.single, contains('設定ファイル'));
    });
  });

  group('keys through the command line', () {
    test("a key only the app had moves to the key store once; when both have one, the command line's is kept", () async {
      FlutterSecureStorage.setMockInitialValues({
        'provider_key.cli': 'sk-test-app-old',
        'provider_key.gui': 'sk-test-app-only',
      });
      final cli = FakeCli()..keys['cli'] = 'sk-test-cli';
      await file.write(_cliFile);
      _prefs(_saved([_gui]));
      final store = await load(keys: CliKeys('/x/ainum', runner: cli.run));
      expect(store.keyOf('cli'), 'sk-test-cli');
      expect(store.keyOf('gui'), 'sk-test-app-only');
      expect(cli.keys['gui'], 'sk-test-app-only');
      const secure = FlutterSecureStorage();
      expect(await secure.read(key: 'provider_key.gui'), isNull);
      expect(await secure.read(key: 'provider_key.cli'), isNull);
      // a value travels only on standard input
      for (final args in cli.calls) {
        expect(args.any((a) => a.contains('sk-test')), isFalse, reason: '$args');
      }
      expect(cli.inputs, contains('sk-test-app-only'));
    });

    test('setting, clearing and removing a key go to the command line; an absent key is not an error', () async {
      final cli = FakeCli();
      await file.write(_cliFile);
      _prefs({});
      final store = await load(keys: CliKeys('/x/ainum', runner: cli.run));
      await store.setKey('cli', ' sk-test-new ');
      expect(cli.keys['cli'], 'sk-test-new');
      expect(store.keyOf('cli'), 'sk-test-new');
      await store.setKey('cli', '');
      expect(cli.keys.containsKey('cli'), isFalse);
      await store.setKey('cli', '');
      expect(await const FlutterSecureStorage().read(key: 'provider_key.cli'), isNull, reason: 'rm of an absent key counted as done');
      await store.save(_gui);
      await store.setKey('gui', 'sk-test-g');
      await store.remove('gui');
      expect(cli.keys.containsKey('gui'), isFalse);
    });

    test('when the command line fails, the app keeps no key of its own and says why', () async {
      final cli = FakeCli()..broken = true;
      FlutterSecureStorage.setMockInitialValues({'provider_key.cli': 'sk-test-app'});
      await file.write(_cliFile);
      _prefs({});
      final store = await load(keys: CliKeys('/x/ainum', runner: cli.run));
      // a key only an older app kept is not used beside the command line, and not thrown away either
      expect(store.keyOf('cli'), isEmpty);
      expect(store.keyProblem, allOf(contains('コマンドライン'), contains('the key store is locked')));
      expect(await const FlutterSecureStorage().read(key: 'provider_key.cli'), 'sk-test-app');
      await store.setKey('cli', 'sk-test-next');
      expect(store.keyOf('cli'), isEmpty, reason: 'not saved anywhere, so not shown as saved');
      expect(store.keyProblem, startsWith('キーをコマンドライン（ainum）に保存できませんでした'));
      expect(store.keyProblem, isNot(contains('sk-test')));
      expect(await const FlutterSecureStorage().read(key: 'provider_key.cli'), 'sk-test-app', reason: 'the new key is not kept in the app');
      // once the command line works again, the key the older app kept moves to it
      cli.broken = false;
      await store.reloadFromCli();
      expect(cli.keys['cli'], 'sk-test-app');
      expect(store.keyOf('cli'), 'sk-test-app');
      expect(store.keyProblem, isNull);
      expect(await const FlutterSecureStorage().read(key: 'provider_key.cli'), isNull);
    });

    test('a provider id the command line does not accept keeps its key in the app', () async {
      final cli = FakeCli();
      _prefs(_saved([const ProviderConfig(id: 'Upper Case', label: 'U', baseUrl: 'https://u.example/v1')]));
      final store = await ProviderStore.load(cliKeys: CliKeys('/x/ainum', runner: cli.run));
      await store.setKey('Upper Case', 'sk-test-u');
      expect(cli.keys, isEmpty);
      expect(await const FlutterSecureStorage().read(key: 'provider_key.Upper Case'), 'sk-test-u');
    });
  });
}
