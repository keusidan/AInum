import 'dart:async';
import 'dart:convert';
import 'dart:io';

import '../core/protocol.dart';
import '../core/tool_runtime.dart';

/// What `phone` reads from the settings.
class PhoneSettings {
  const PhoneSettings({this.enabled = false, this.adb = 'adb'});

  /// Whether the tool is offered at all. Off by default: it reaches a phone the
  /// user connected, so the user turns it on once they want it.
  final bool enabled;

  /// The adb program on the PC.
  final String adb;
}

/// Operate a phone connected to the user's PC through adb (USB, or over Wi-Fi
/// as `IP:5555`). The app runs the matching `adb` command on the PC with the
/// user's own rights; the model never sees the phone's data except what these
/// actions return.
class PhoneTool {
  PhoneTool({required this.settings, this.workspace, ProcessRunner? run})
    : _run = run ?? _runProcess;

  final PhoneSettings settings;

  /// The app workspace folder on the PC, where a screenshot is written; null
  /// where there is none (the screenshot is then returned as base64).
  final Directory? workspace;

  final ProcessRunner _run;

  ToolDefinition? definition() => settings.enabled ? Protocol.phone : null;

  /// Builds the adb arguments for one action; null with the reason in [error]
  /// when the action is missing what it needs.
  (List<String>, String?) _args(Map<String, Object?> a) {
    final action = '${a['action'] ?? ''}';
    final device = '${a['device'] ?? ''}'.trim();
    // a device is named with -s before the subcommand, except `devices` itself
    List<String> withDevice(List<String> sub) =>
        device.isEmpty ? sub : ['-s', device, ...sub];
    switch (action) {
      case 'devices':
        return (['devices'], null);
      case 'screencap':
        return (withDevice(['exec-out', 'screencap', '-p']), null);
      case 'tap':
        final x = a['x'];
        final y = a['y'];
        if (x is! num || y is! num)
          return (
            const [],
            'tap needs x and y (screen pixels, top-left origin).',
          );
        return (
          withDevice(['shell', 'input', 'tap', '${x.toInt()}', '${y.toInt()}']),
          null,
        );
      case 'input':
        final text = '${a['text'] ?? ''}';
        if (text.isEmpty) return (const [], 'input needs text.');
        return (withDevice(['shell', 'input', 'text', text]), null);
      case 'key':
        final key = a['keycode'];
        if (key is! num) return (const [], 'key needs keycode.');
        return (
          withDevice(['shell', 'input', 'keyevent', '${key.toInt()}']),
          null,
        );
      case 'shell':
        final command = '${a['command'] ?? ''}'.trim();
        if (command.isEmpty) return (const [], 'shell needs command.');
        return (withDevice(['shell', command]), null);
      default:
        return (const [], 'unknown action "$action".');
    }
  }

  Future<ToolOutcome> run(Map<String, Object?> arguments) async {
    if (!settings.enabled)
      return _refuse('phone is turned off in the settings.', '設定でオフです');
    final (args, error) = _args(arguments);
    if (error != null) return _refuse(error, '引数が読めません');
    final action = '${arguments['action'] ?? ''}';
    try {
      final result = await _run(settings.adb, args);
      final err = _decode(result.stderr).trim();
      if (result.exitCode != 0 && err.isNotEmpty) {
        return ToolOutcome(
          'adb $action failed (exit ${result.exitCode}): $err',
          ToolActivity(
            'Phone',
            'adb $action が失敗: ${_short(err)}',
            failed: true,
          ),
        );
      }
      switch (action) {
        case 'devices':
          return ToolOutcome(
            _decode(result.stdout),
            ToolActivity('Phone', '接続中のデバイス一覧'),
          );
        case 'screencap':
          // the PNG bytes, kept raw: decoding them to text would corrupt the image
          final png = result.stdout is List<int>
              ? result.stdout as List<int>
              : utf8.encoder.convert(_decode(result.stdout));
          return await _screenshot(png);
        default:
          final text = _decode(result.stdout).trim();
          return ToolOutcome(
            text.isEmpty ? 'adb $action finished.' : text,
            ToolActivity('Phone', 'adb $action'),
          );
      }
    } on ProcessException catch (e) {
      return _refuse(
        'adb could not be run: ${e.executable} was not found. '
            'Install the Android platform-tools and put adb on the PATH.',
        'adb が見つかりません',
      );
    } catch (e) {
      return _refuse('adb $action could not be run: $e', '実行できませんでした');
    }
  }

  /// A screencap prints PNG bytes; put them in the workspace (when there is one)
  /// so the user can open them, and tell the model the path.
  Future<ToolOutcome> _screenshot(List<int> png) async {
    final root = workspace;
    if (root == null) {
      return ToolOutcome(
        'Screenshot taken (${png.length} bytes of PNG). There is no workspace '
        'on this device to save it to; show it another way.',
        ToolActivity('Phone', 'スクリーンショット（保存先なし）'),
      );
    }
    final name =
        'screenshot_${DateTime.now().toIso8601String().replaceAll(':', '-')}.png';
    final file = File('${root.path}/$name');
    file.writeAsBytesSync(png);
    return ToolOutcome(
      'Screenshot saved to ${file.path} (${png.length} bytes). '
      'Show it with the show tool (path).',
      ToolActivity('Phone', 'スクリーンショット: $name'),
    );
  }

  static String _decode(Object raw) {
    final bytes = raw is List<int> ? raw : utf8.encoder.convert('$raw');
    return utf8.decode(bytes, allowMalformed: true);
  }

  static String _short(String s) =>
      s.length > 120 ? '${s.substring(0, 120)}…' : s;

  ToolOutcome _refuse(String response, String summary) =>
      ToolOutcome(response, ToolActivity('Phone', summary, failed: true));
}

/// A program that is run to its end, as far as [PhoneTool] needs one.
typedef ProcessRunner = Future<ProcessResult> Function(
  String executable,
  List<String> arguments,
);

Future<ProcessResult> _runProcess(String executable, List<String> arguments) =>
    Process.run(executable, arguments, stdoutEncoding: null);
