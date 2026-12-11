import 'dart:io';

import 'package:arce_ai_base/src/core/protocol.dart';
import 'package:arce_ai_base/src/core/tool_runtime.dart' show ToolOutcome;
import 'package:arce_ai_base/src/mcp/mcp_tools.dart';
import 'package:arce_ai_base/src/mcp/phone_tool.dart';
import 'package:test/test.dart';

/// `phone`: operate a phone connected to the PC through adb, from the model's JSON.
/// The runner is faked, so the tests never touch a real adb or a real phone.
void main() {
  late Directory workspace;
  late List<List<String>> calls;

  setUp(() {
    workspace = Directory.systemTemp.createTempSync('arce_phone_tool');
    calls = [];
  });
  tearDown(() {
    try {
      workspace.deleteSync(recursive: true);
    } on FileSystemException {
      // the system cleans its temp folder
    }
  });

  /// A fake adb: records the arguments and answers [stdout] / [stderr] with [exit].
  PhoneTool tool({
    bool enabled = true,
    String stdout = '',
    List<int> bytes = const [],
    String stderr = '',
    int exit = 0,
  }) => PhoneTool(
    settings: PhoneSettings(enabled: enabled),
    workspace: workspace,
    run: (exe, args) async {
      calls.add([exe, ...args]);
      return ProcessResult(0, exit, bytes.isNotEmpty ? bytes : stdout, stderr);
    },
  );

  /// What the model writes, read by the app's own parser: the call that reaches the tool.
  McpCall callOf(String arguments) {
    final result = ToolCallParser.parse(
      '{"name":"phone","arguments":$arguments}',
      [Protocol.phone],
    );
    expect(result, isA<ParseOk>(), reason: arguments);
    return (result as ParseOk).call as McpCall;
  }

  Future<ToolOutcome> run(PhoneTool t, String arguments) =>
      t.run(callOf(arguments).arguments);

  group('the parser', () {
    test('a good call parses, with the device and the numbers as ints', () {
      final call = callOf(
        r'{"action":"tap","device":"SER123","x":100,"y":200}',
      );
      expect(call.name, 'phone');
      expect(call.arguments, {
        'action': 'tap',
        'device': 'SER123',
        'x': 100,
        'y': 200,
      });
    });

    test('an action that is not one of the six is refused', () {
      final result = ToolCallParser.parse(
        '{"name":"phone","arguments":{"action":"fly"}}',
        [Protocol.phone],
      );
      expect(result, isA<ParseInvalid>());
    });

    test('a number written as text is refused', () {
      final result = ToolCallParser.parse(
        '{"name":"phone","arguments":{"action":"tap","x":"100","y":200}}',
        [Protocol.phone],
      );
      expect(result, isA<ParseInvalid>());
    });

    test('it is not offered when the tool is not in the allowed list', () {
      final result = ToolCallParser.parse(
        '{"name":"phone","arguments":{"action":"devices"}}',
        [Protocol.ciStatus],
      );
      expect(result, isA<ParseInvalid>());
    });
  });

  group('the tool', () {
    test(
      'it is not offered while off, and offered once the user turns it on',
      () async {
        final off = McpTools(const [], phone: const PhoneSettings());
        expect(
          (await off.definitions()).map((d) => d.name),
          isNot(contains('phone')),
        );
        final on = McpTools(
          const [],
          phone: const PhoneSettings(enabled: true),
        );
        final defs = (await on.definitions()).map((d) => d.name).toList();
        expect(defs, contains('phone'));
      },
    );

    test('a call while off is refused, nothing runs', () async {
      final out = await run(tool(enabled: false), r'{"action":"devices"}');
      expect(out.activity.failed, isTrue);
      expect(calls, isEmpty);
    });

    test(
      'devices lists the phones, with no -s (it names every device)',
      () async {
        final out = await run(
          tool(stdout: 'List of devices attached\nSER123\tdevice\n'),
          r'{"action":"devices"}',
        );
        expect(out.activity.failed, isFalse);
        expect(out.response, contains('SER123'));
        expect(calls.single, ['adb', 'devices']);
      },
    );

    test(
      'tap builds the adb input command, and names the device with -s',
      () async {
        await run(
          tool(),
          r'{"action":"tap","device":"SER123","x":100,"y":200}',
        );
        expect(calls.single, [
          'adb',
          '-s',
          'SER123',
          'shell',
          'input',
          'tap',
          '100',
          '200',
        ]);
      },
    );

    test('tap without x and y is refused before anything runs', () async {
      final out = await run(tool(), r'{"action":"tap","x":100}');
      expect(out.activity.failed, isTrue);
      expect(calls, isEmpty);
    });

    test('input types the text, and key presses the keycode', () async {
      await run(tool(), r'{"action":"input","text":"hello"}');
      expect(calls.single, ['adb', 'shell', 'input', 'text', 'hello']);
      await run(tool(), r'{"action":"key","keycode":3}');
      expect(calls.last, ['adb', 'shell', 'input', 'keyevent', '3']);
    });

    test(
      'shell runs the command on the phone and returns its output',
      () async {
        final out = await run(
          tool(stdout: 'online\n'),
          r'{"action":"shell","command":"getprop sys.boot_completed"}',
        );
        expect(out.response, 'online');
        expect(calls.single, ['adb', 'shell', 'getprop sys.boot_completed']);
      },
    );

    test(
      'a screenshot is written to the workspace and given back as a path',
      () async {
        final png = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        final out = await run(tool(bytes: png), r'{"action":"screencap"}');
        expect(out.activity.failed, isFalse);
        expect(out.response, contains('Screenshot saved to'));
        final name = out.response.split('saved to ').last.split(' (')[0];
        final saved = File(name).readAsBytesSync();
        expect(saved, png);
        expect(calls.single, ['adb', 'exec-out', 'screencap', '-p']);
      },
    );

    test('a screencap for one device names it', () async {
      await run(tool(), r'{"action":"screencap","device":"SER123"}');
      expect(calls.single, [
        'adb',
        '-s',
        'SER123',
        'exec-out',
        'screencap',
        '-p',
      ]);
    });

    test('adb failing says so, with its stderr', () async {
      final out = await run(
        tool(exit: 1, stderr: 'error: no devices/emulators found'),
        r'{"action":"devices"}',
      );
      expect(out.activity.failed, isTrue);
      expect(out.response, contains('no devices/emulators found'));
    });

    test('adb not installed is said, not thrown', () async {
      final t = PhoneTool(
        settings: const PhoneSettings(enabled: true),
        run: (exe, args) async =>
            throw ProcessException(exe, args, 'not found'),
      );
      final out = await t.run({'action': 'devices'});
      expect(out.activity.failed, isTrue);
      expect(out.response, contains('not found'));
    });
  });

  group('approval', () {
    test('every phone action is shown for approval while the tool is on', () {
      final on = McpTools(const [], phone: const PhoneSettings(enabled: true));
      expect(on.approvalRequired('phone', {'action': 'devices'}), isTrue);
      expect(
        on.approvalRequired('phone', {'action': 'shell', 'command': 'rm -r /'}),
        isTrue,
      );
    });

    test('while off there is nothing to approve (the tool is not offered)', () {
      final off = McpTools(const [], phone: const PhoneSettings());
      expect(off.approvalRequired('phone', {'action': 'devices'}), isFalse);
    });
  });
}
