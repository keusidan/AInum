import 'package:arce_ai/services/cli_permissions.dart';
import 'package:arce_ai/services/cli_settings_file.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai_base/ai.dart' show CliSettings;
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A settings file in memory.
class _Source implements CliSettingsSource {
  _Source(this.text);

  String? text;
  int writes = 0;

  @override
  String get path => '/x/settings.toml';

  @override
  Future<CliSettingsText?> read() async => text == null ? null : CliSettingsText(text!, changed: false);

  @override
  Future<void> write(String text) async {
    this.text = text;
    writes++;
  }
}

void main() {
  group('CliPermissions', () {
    test('reads the command line defaults from a file that says nothing', () {
      final p = CliPermissions.read(CliSettings.parse('model = "a|b"\n'));
      expect(p.shellConfirm, isTrue);
      expect(p.afterExternal, isTrue);
      expect(p.titleMaxChars, 40);
    });

    test('a rule that allows every command is "do not ask"; a narrower one is not', () {
      expect(CliPermissions.read(CliSettings.parse('[permissions]\nallow = ["run_command"]\n')).shellConfirm, isFalse);
      expect(CliPermissions.read(CliSettings.parse('[permissions]\nallow = ["run_command(*)"]\n')).shellConfirm, isFalse);
      expect(CliPermissions.read(CliSettings.parse('[permissions]\nallow = ["run_command(git *)"]\n')).shellConfirm, isTrue);
      // an ask rule wins over the allow rule
      expect(
        CliPermissions.read(CliSettings.parse('[permissions]\nallow = ["run_command"]\nask = ["run_command"]\n')).shellConfirm,
        isTrue,
      );
      final p = CliPermissions.read(CliSettings.parse('title_max_chars = 25\n[permissions]\nconfirm_after_external = false\n'));
      expect(p.afterExternal, isFalse);
      expect(p.titleMaxChars, 25);
    });

    test('writes the rules and keeps everything else of the file', () {
      final doc = CliSettings.parse(
        'model = "a|b"\ntitle_max_chars = 30\n\n[permissions]\nallow = ["run_command(git *)", "web_fetch"]\n'
        'deny = ["run_command(rm *)"]\nhttp_timeout_secs = 20\n\n[[providers]]\nid = "a"\nbase_url = "http://x"\n\n'
        '[gui]\nmaxTokens = 10\n',
      );
      const off = CliPermissions(shellConfirm: false, afterExternal: false, titleMaxChars: 50);
      final text = off.writeInto(doc.encode(), doc)!;
      final back = CliSettings.parse(text);
      final permissions = back.valueOf('permissions') as Map;
      expect(permissions['allow'], ['run_command(git *)', 'web_fetch', 'run_command']);
      expect(permissions['deny'], ['run_command(rm *)']);
      expect(permissions['http_timeout_secs'], 20);
      expect(permissions['confirm_after_external'], isFalse);
      expect(back.valueOf('title_max_chars'), 50);
      expect(back.model, 'a|b');
      expect(back.providerIds, ['a']);
      expect(back.gui, {'maxTokens': 10});
      expect(text.substring(text.lastIndexOf('\n[')), startsWith('\n[gui]'), reason: 'the table gui stays last');
      expect(CliPermissions.read(back).sameAs(off), isTrue);

      // and back on: only the rule that allows every command goes
      const on = CliPermissions(shellConfirm: true, afterExternal: true, titleMaxChars: 50);
      final again = CliSettings.parse(on.writeInto(back.encode(), back)!);
      expect((again.valueOf('permissions') as Map)['allow'], ['run_command(git *)', 'web_fetch']);
      expect(CliPermissions.read(again).sameAs(on), isTrue);
    });

    test('an empty file gets the keys', () {
      final doc = CliSettings.empty();
      const off = CliPermissions(shellConfirm: false, afterExternal: true, titleMaxChars: 40);
      final back = CliSettings.parse(off.writeInto(doc.encode(), doc)!);
      expect(CliPermissions.read(back).shellConfirm, isFalse);
    });
  });

  group('SettingsStore with the chats on the command line', () {
    setUp(() => SharedPreferences.setMockInitialValues({'settings.cli.migrated': true}));

    test('the switches show what the command line does, and a change is written into its keys', () async {
      final source = _Source('[gui]\nshellConfirm = false\ntitleMaxChars = 20\n');
      final store = await SettingsStore.load(cliSettings: source, commandLineChats: true);
      // the command line asks before a command (no rule allows them): the app's old value is not used
      expect(store.value.shellConfirm, isTrue);
      expect(store.value.titleMaxChars, 40);
      await store.update((s) => s.copyWith(maxTokens: 1234));
      var doc = CliSettings.parse(source.text!);
      expect(doc.valueOf('permissions'), isNull, reason: 'nothing the user did not change is written');
      expect(doc.gui?.containsKey('shellConfirm'), isFalse);
      expect(doc.gui?['maxTokens'], 1234);

      await store.update((s) => s.copyWith(shellConfirm: false, titleMaxChars: 24));
      doc = CliSettings.parse(source.text!);
      expect((doc.valueOf('permissions') as Map)['allow'], ['run_command']);
      expect(doc.valueOf('title_max_chars'), 24);
      expect(doc.gui?.containsKey('titleMaxChars'), isFalse);

      // a change made in the file is read, and not undone by the next write
      source.text = source.text!.replaceFirst('title_max_chars = 24', 'title_max_chars = 33');
      await store.reloadFromCli();
      expect(store.value.titleMaxChars, 33);
      await store.update((s) => s.copyWith(maxTokens: 99));
      expect(CliSettings.parse(source.text!).valueOf('title_max_chars'), 33);
    });

    test('without the command line chats the switches stay in the table gui', () async {
      final source = _Source('[gui]\nshellConfirmAlways = true\n');
      final store = await SettingsStore.load(cliSettings: source);
      expect(store.value.shellConfirm, isTrue);
      await store.update((s) => s.copyWith(titleMaxChars: 20));
      final doc = CliSettings.parse(source.text!);
      expect(doc.gui?['titleMaxChars'], 20);
      expect(doc.valueOf('title_max_chars'), isNull);
    });
  });
}
