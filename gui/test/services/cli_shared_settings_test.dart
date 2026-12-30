import 'package:arce_ai/services/cli_permissions.dart';
import 'package:arce_ai/services/cli_settings_file.dart';
import 'package:arce_ai/services/cli_shared_settings.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai_base/ai.dart' show CliSettings;
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A settings file in memory.
class _Source implements CliSettingsSource {
  _Source(this.text);

  String? text;

  @override
  String get path => '/x/settings.toml';

  @override
  Future<CliSettingsText?> read() async => text == null ? null : CliSettingsText(text!, changed: false);

  @override
  Future<void> write(String text) async => this.text = text;
}

void main() {
  test('every shared key names an app setting, and the command line defaults read as app values', () {
    expect(CliShared.read(CliSettings.empty())['mcpOnDemand'], isTrue);
    expect(CliShared.read(CliSettings.empty())['mcpOnDemandTokens'], 0);
    final app = const AppSettings().toJson();
    for (final k in CliShared.keys) {
      expect(app.containsKey(k.app), isTrue, reason: '${k.app} is a field of the app settings');
    }
    final read = CliShared.read(CliSettings.empty());
    expect(AppSettings.fromJson({...app, ...read}).speedAccuracy, .6, reason: 'the command line default effort');
    expect(read['httpRequestConfirm'], 'all', reason: 'the command line asks before every request by default');
    expect(read['onlineTemperature'], -1, reason: 'no key: the model\'s own temperature');
  });

  group('SettingsStore with the chats on the command line', () {
    setUp(() => SharedPreferences.setMockInitialValues({'settings.cli.migrated': true, 'settings.cli.shared.migrated': true}));

    test('SET-108 the rules (許可・確認・拒否) are the command line\'s [permissions], written there with the rest kept', () async {
      final source = _Source('mode = "plan"\n[permissions]\nallow = ["read_file"]\ndeny = ["run_command(rm -rf*)"]\nhttp_max_redirects = 3\n[gui]\n');
      final store = await SettingsStore.load(cliSettings: source, commandLineChats: true);
      expect(store.cliRules.allow, ['read_file']);
      expect(store.cliRules.ask, isEmpty);
      expect(store.cliRules.deny, ['run_command(rm -rf*)']);
      expect(store.cliPermissionMode, 'plan', reason: 'the file\'s mode is the chat bar\'s first choice');
      expect(store.value.shellConfirm, isTrue);

      // a rule the command line cannot read is not written
      expect(await store.setCliRules(const CliRules(allow: ['run command'])), contains('run command'));
      expect(CliSettings.parse(source.text!).valueAt(const ['permissions', 'allow']), ['read_file']);

      final error = await store.setCliRules(const CliRules(
        allow: ['read_file', 'run_command'],
        ask: ['write_file(src/**)'],
        deny: ['run_command(rm -rf*)', 'http_request(evil.example)'],
      ));
      expect(error, isNull);
      final doc = CliSettings.parse(source.text!);
      expect(doc.valueAt(const ['permissions', 'allow']), ['read_file', 'run_command']);
      expect(doc.valueAt(const ['permissions', 'ask']), ['write_file(src/**)']);
      expect(doc.valueAt(const ['permissions', 'deny']), ['run_command(rm -rf*)', 'http_request(evil.example)']);
      expect(doc.valueAt(const ['permissions', 'http_max_redirects']), 3, reason: 'the rest of [permissions] is kept');
      expect(doc.valueOf('mode'), 'plan');
      expect(store.cliRules.ask, ['write_file(src/**)']);
      expect(store.value.shellConfirm, isFalse, reason: 'run_command in allow: commands run without asking, as the switch says');
    });

    test('SET-105 the settings the command line reads show its values, and a change goes into its own keys', () async {
      final source = _Source('effort = 0.3\n[search]\nenabled = false\n[coding]\ndevelopers = ["a|x", "b|y"]\n[gui]\nsearchEnabled = true\n');
      final store = await SettingsStore.load(cliSettings: source, commandLineChats: true);
      expect(store.value.speedAccuracy, .3);
      expect(store.value.searchEnabled, isFalse, reason: 'the file\'s key, not the app\'s old copy');
      expect(store.value.developerModel, 'a|x');
      expect(store.value.developerModelsMore, 'b|y');

      await store.update(
        (s) => s.copyWith(
          searchEnabled: true,
          speedAccuracy: .95,
          codingPlanEnabled: true,
          tone: '丁寧に',
          onlineTemperature: .5,
          shellTimeoutSeconds: 300,
          phoneEnabled: true,
          httpRequestConfirm: 'never',
          developerModelsMore: 'b|y\nc|z',
        ),
      );
      final doc = CliSettings.parse(source.text!);
      expect(doc.valueAt(const ['search', 'enabled']), isTrue);
      expect(doc.valueOf('effort'), .95);
      expect(doc.valueAt(const ['coding', 'enabled']), isTrue);
      expect(doc.valueAt(const ['coding', 'developers']), ['a|x', 'b|y', 'c|z']);
      expect(doc.valueOf('tone'), '丁寧に');
      expect(doc.valueAt(const ['online', 'temperature']), .5);
      expect(doc.valueAt(const ['limits', 'command_timeout_secs']), 300);
      expect(doc.valueAt(const ['phone', 'enabled']), isTrue);
      expect(doc.valueAt(const ['permissions', 'http_confirm']), 'never');
      for (final key in ['searchEnabled', 'speedAccuracy', 'codingPlanEnabled', 'tone', 'developerModel']) {
        expect(doc.gui?.containsKey(key), isFalse, reason: '$key is not kept twice');
      }
      expect(doc.valueAt(const ['online', 'top_p']), isNull, reason: 'what the user did not change is not written');

      await store.update((s) => s.copyWith(onlineTemperature: -1));
      expect(CliSettings.parse(source.text!).valueAt(const ['online', 'temperature']), isNull, reason: '-1 is the model\'s own: no key');
    });

    test('SET-112 the reply length cap and 分担\'s 先に調べる and 分担数の上限 show the command line\'s keys and are written there', () async {
      final source = _Source('max_reply_chars = 800\n[coding]\nmax_workers = 6\n');
      final store = await SettingsStore.load(cliSettings: source, commandLineChats: true);
      expect(store.value.maxChars, 800);
      expect(store.value.codingMaxWorkers, 6);
      expect(store.value.codingInvestigateFirst, isTrue, reason: 'the command line\'s default when the file says nothing');

      await store.update((s) => s.copyWith(maxChars: 0, codingInvestigateFirst: false, codingMaxWorkers: 2));
      final doc = CliSettings.parse(source.text!);
      expect(doc.valueOf('max_reply_chars'), 0);
      expect(doc.valueAt(const ['coding', 'investigate_first']), isFalse);
      expect(doc.valueAt(const ['coding', 'max_workers']), 2);
      for (final key in ['maxChars', 'codingInvestigateFirst', 'codingMaxWorkers']) {
        expect(doc.gui?.containsKey(key), isFalse, reason: '$key is not kept twice');
      }
    });

    test('SET-117 探して呼ぶ and 切り替える大きさ are the command line\'s tools.on_demand and tools.on_demand_tokens', () async {
      final empty = _Source('[gui]\nmcpOnDemand = false\nmcpOnDemandTokens = 2000\n');
      final defaults = await SettingsStore.load(cliSettings: empty, commandLineChats: true);
      expect(defaults.value.mcpOnDemand, isTrue, reason: 'the command line default when the file says nothing, not the app\'s old copy');
      expect(defaults.value.mcpOnDemandTokens, 0);

      final source = _Source('[tools]\non_demand = false\non_demand_tokens = 3000\n');
      final store = await SettingsStore.load(cliSettings: source, commandLineChats: true);
      expect(store.value.mcpOnDemand, isFalse);
      expect(store.value.mcpOnDemandTokens, 3000);
      await store.update((s) => s.copyWith(mcpOnDemand: true, mcpOnDemandTokens: 0));
      final doc = CliSettings.parse(source.text!);
      expect(doc.valueAt(const ['tools', 'on_demand']), isTrue);
      expect(doc.valueAt(const ['tools', 'on_demand_tokens']), 0);
      for (final key in ['mcpOnDemand', 'mcpOnDemandTokens']) {
        expect(doc.gui?.containsKey(key), isFalse, reason: '$key is not kept twice');
      }
    });

    test('SET-107 a change made in the file is read, and the next write does not undo it', () async {
      final source = _Source('[gui]\nmaxTokens = 10\n');
      final store = await SettingsStore.load(cliSettings: source, commandLineChats: true);
      await store.update((s) => s.copyWith(searchResultCount: 9));
      source.text = source.text!.replaceFirst('max_results = 9', 'max_results = 3');
      await store.reloadFromCli();
      expect(store.value.searchResultCount, 3);
      await store.update((s) => s.copyWith(maxTokens: 11));
      expect(CliSettings.parse(source.text!).valueAt(const ['search', 'max_results']), 3);
    });
  });

  test('SET-106 the first time, what the user had changed in the app moves into the command line\'s keys; what the file says wins', () async {
    SharedPreferences.setMockInitialValues({'settings.cli.migrated': true});
    final source = _Source('[search]\nmax_results = 4\n[gui]\nsearchEnabled = false\nsearchResultCount = 12\ncodingPlanEnabled = true\n');
    final store = await SettingsStore.load(cliSettings: source, commandLineChats: true);
    expect(store.value.searchEnabled, isFalse, reason: 'changed in the app, the file says nothing');
    expect(store.value.codingPlanEnabled, isTrue);
    expect(store.value.searchResultCount, 4, reason: 'the file says it: the file wins');
    final doc = CliSettings.parse(source.text!);
    expect(doc.valueAt(const ['search', 'enabled']), isFalse);
    expect(doc.valueAt(const ['coding', 'enabled']), isTrue);
    expect(doc.valueAt(const ['search', 'max_results']), 4);
    expect(doc.gui?.containsKey('searchEnabled'), isFalse);
    // a second start does not move anything again
    final again = await SettingsStore.load(cliSettings: source, commandLineChats: true);
    expect(again.value.searchEnabled, isFalse);
  });

  group('SettingsStore with the chats on the command line: titles and the agent choice', () {
    setUp(() => SharedPreferences.setMockInitialValues({'settings.cli.migrated': true, 'settings.cli.shared.migrated': true}));

    test('SET-113 タイトルを考える・タイトルのモデル・AI が役割を選ぶ are kept in the command line\'s own keys', () async {
      final source = _Source('[title]\nauto = false\nmodel = "p|m"\n');
      final store = await SettingsStore.load(cliSettings: source, commandLineChats: true);
      expect(store.value.autoTitle, isFalse);
      expect(store.value.titleModel, 'p|m');
      expect(store.value.aiAgentSelection, isTrue, reason: 'the command line default');
      await store.update((s) => s.copyWith(autoTitle: true, aiAgentSelection: false, titleModel: ''));
      final doc = CliSettings.parse(source.text!);
      expect(doc.valueAt(const ['title', 'auto']), isTrue);
      expect(doc.valueAt(const ['title', 'model']), '');
      expect(doc.valueOf('agent_auto'), isFalse);
      for (final key in ['autoTitle', 'titleModel', 'aiAgentSelection']) {
        expect(doc.gui?.containsKey(key), isFalse, reason: '$key is not kept twice');
      }
    });

    test('SET-114 a title or agent choice kept only in the app\'s table is still read, and moves into the command line\'s key', () async {
      final source = _Source('[gui]\nautoTitle = false\ntitleModel = "a|x"\nmaxTokens = 10\n');
      final store = await SettingsStore.load(cliSettings: source, commandLineChats: true);
      expect(store.value.autoTitle, isFalse, reason: 'the app\'s copy, as the command line reads it too');
      expect(store.value.titleModel, 'a|x');
      expect(store.value.aiAgentSelection, isTrue);
      await store.update((s) => s.copyWith(maxTokens: 11));
      final doc = CliSettings.parse(source.text!);
      expect(doc.valueAt(const ['title', 'auto']), isFalse, reason: 'moved with the next write');
      expect(doc.valueAt(const ['title', 'model']), 'a|x');
      expect(doc.valueOf('agent_auto'), isNull, reason: 'the default is not written');
      expect(doc.gui?.containsKey('autoTitle'), isFalse);
      final again = await SettingsStore.load(cliSettings: source, commandLineChats: true);
      expect(again.value.autoTitle, isFalse);
      expect(again.value.titleModel, 'a|x');
    });
  });
}
