import 'package:flutter/material.dart';

import '../services/app_server.dart';
import 'chat_widgets.dart' show copyToClipboard;
import 'theme.dart';
import 'widgets.dart';

/// Opens 診断: what `ainum doctor` checks (the settings, the key store, the model, each provider's key, the MCP
/// servers, the sessions), asked of the command line the app carries.
Future<void> showDoctor(BuildContext context, AppServerClient client, {String? cwd}) => showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      builder: (context) => DoctorSheet(run: (ping) => client.doctor(ping: ping, cwd: cwd)),
    );

/// The checks of [run] (with `ping`: whether each provider answers too), one to a line with its mark: ✓ fine,
/// ▲ a warning, ✕ an error, · a plain fact. They run when the sheet opens and again on 「もう一度」.
class DoctorSheet extends StatefulWidget {
  const DoctorSheet({super.key, required this.run});

  final Future<List<DoctorCheck>> Function(bool ping) run;

  /// The mark of a check's [level].
  static String mark(String level) => switch (level) {
        'ok' => '✓',
        'warn' => '▲',
        'error' => '✕',
        _ => '·',
      };

  @override
  State<DoctorSheet> createState() => _DoctorSheetState();
}

class _DoctorSheetState extends State<DoctorSheet> {
  var _ping = false;
  var _running = false;
  List<DoctorCheck>? _checks;
  String? _error;

  @override
  void initState() {
    super.initState();
    _check();
  }

  Future<void> _check() async {
    setState(() {
      _running = true;
      _error = null;
    });
    try {
      final checks = await widget.run(_ping);
      if (mounted) setState(() => _checks = checks);
    } catch (e) {
      if (mounted) setState(() => _error = '調べられませんでした: $e');
    } finally {
      if (mounted) setState(() => _running = false);
    }
  }

  Color _colour(ArceColors c, String level) => switch (level) {
        'ok' => c.green,
        'warn' => c.amber,
        'error' => c.red,
        _ => c.muted,
      };

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final checks = _checks;
    return SingleChildScrollView(
      padding: EdgeInsets.fromLTRB(18, 16, 18, sheetBottomPadding(context)),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        Text('診断', style: ts(context, 14, weight: FontWeight.w700)),
        const SizedBox(height: 4),
        Text('コマンドライン（ainum doctor）が、設定・キーの保存先・モデル・各プロバイダのキー・MCP・会話の保存先を調べます。',
            style: ts(context, 12, color: c.muted, height: 1.6)),
        const SizedBox(height: 10),
        Row(children: [
          Expanded(child: Text('接続も確かめる（各プロバイダのモデル一覧を取ります）', style: ts(context, 13))),
          ArceSwitch(
            label: '接続も確かめる',
            value: _ping,
            onChanged: _running ? null : (v) => setState(() => _ping = v),
          ),
        ]),
        const SizedBox(height: 8),
        Wrap(spacing: 8, runSpacing: 8, children: [
          PrimaryButton(key: const ValueKey('doctor-run'), label: _running ? '調べています…' : 'もう一度', onTap: _running ? null : _check),
          if (checks != null && checks.isNotEmpty)
            SoftButton(
              key: const ValueKey('doctor-copy'),
              label: 'コピー',
              onTap: () => copyToClipboard(context, [for (final k in checks) '${DoctorSheet.mark(k.level)} ${k.text}'].join('\n')),
            ),
        ]),
        const SizedBox(height: 12),
        if (_error != null) Text(_error!, style: ts(context, 12, color: c.amber, height: 1.5)),
        if (checks != null)
          for (final k in checks)
            Padding(
              padding: const EdgeInsets.only(bottom: 6),
              child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
                SizedBox(width: 20, child: Text(DoctorSheet.mark(k.level), style: ts(context, 13, weight: FontWeight.w700, color: _colour(c, k.level)))),
                Expanded(child: SelectableText(k.text, style: ts(context, 12.5, color: k.level == 'info' ? c.muted : c.ink, height: 1.5))),
              ]),
            ),
      ]),
    );
  }
}
