import 'package:flutter/material.dart';

import '../services/app_controller.dart';
import '../services/cli_chat.dart' show CliChatController;
import '../services/cli_permissions.dart';
import 'arce_text_field.dart';
import 'theme.dart';
import 'widgets.dart';

/// Opens the command line's rules (`[permissions]` allow / ask / deny, which the terminal reads too) and, for
/// the conversation on the screen when it runs on the command line, the tools the user said not to ask about
/// again in it.
Future<void> showCliRules(BuildContext context, AppController app) {
  final chat = app.chat.current;
  final cli = chat is CliChatController ? chat : null;
  return showModalBottomSheet<void>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    builder: (context) => CliRulesSheet(
      rules: app.settings.cliRules,
      onSave: app.settings.setCliRules,
      approvals: cli == null || app.conversationId == null ? null : cli.approvedTools,
      onRevoke: cli?.revokeApproved,
      onSaved: app.showToast,
    ),
  );
}

/// The editor of [rules]: one text box for each list, one rule to a line. [onSave] writes them and gives back the
/// error to show (null: written). [approvals] lists what the conversation on the screen does not ask about again
/// (null: there is none on the command line), and [onRevoke] takes those back (all of them for null).
class CliRulesSheet extends StatefulWidget {
  const CliRulesSheet({
    super.key,
    required this.rules,
    required this.onSave,
    this.approvals,
    this.onRevoke,
    this.onSaved,
  });

  final CliRules rules;
  final Future<String?> Function(CliRules rules) onSave;
  final Future<List<String>> Function()? approvals;
  final Future<void> Function([List<String>? tools])? onRevoke;

  /// Told 「ルールを保存しました」 when the rules were written.
  final void Function(String text)? onSaved;

  @override
  State<CliRulesSheet> createState() => _CliRulesSheetState();
}

class _CliRulesSheetState extends State<CliRulesSheet> {
  late final _allow = TextEditingController(text: widget.rules.allow.join('\n'));
  late final _ask = TextEditingController(text: widget.rules.ask.join('\n'));
  late final _deny = TextEditingController(text: widget.rules.deny.join('\n'));
  String? _error;
  var _saving = false;
  List<String>? _approved;

  @override
  void initState() {
    super.initState();
    _loadApprovals();
  }

  @override
  void dispose() {
    _allow.dispose();
    _ask.dispose();
    _deny.dispose();
    super.dispose();
  }

  Future<void> _loadApprovals() async {
    final load = widget.approvals;
    if (load == null) return;
    try {
      final tools = await load();
      if (mounted) setState(() => _approved = tools);
    } catch (_) {
      // a reply that runs holds the conversation: the list stays unknown
      if (mounted) setState(() => _approved = null);
    }
  }

  Future<void> _revoke([List<String>? tools]) async {
    final revoke = widget.onRevoke;
    if (revoke == null) return;
    try {
      await revoke(tools);
    } catch (_) {}
    await _loadApprovals();
  }

  Future<void> _save() async {
    final rules = CliRules(allow: CliRules.lines(_allow.text), ask: CliRules.lines(_ask.text), deny: CliRules.lines(_deny.text));
    final bad = CliRules.invalid([...rules.allow, ...rules.ask, ...rules.deny]);
    if (bad != null) {
      setState(() => _error = '「$bad」はルールとして読めません（道具の名前か、道具の名前(パターン)）');
      return;
    }
    setState(() {
      _saving = true;
      _error = null;
    });
    final error = await widget.onSave(rules);
    if (!mounted) return;
    setState(() {
      _saving = false;
      _error = error;
    });
    if (error == null) {
      widget.onSaved?.call('ルールを保存しました');
      Navigator.of(context).maybePop();
    }
  }

  Widget _field(BuildContext context, String key, String title, String note, TextEditingController controller) {
    final c = context.c;
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Text(title, style: ts(context, 13, weight: FontWeight.w700)),
        const SizedBox(height: 2),
        Text(note, style: ts(context, 12, color: c.muted, height: 1.5)),
        const SizedBox(height: 6),
        Semantics(
          label: title,
          textField: true,
          child: ArceTextField(
            key: ValueKey(key),
            controller: controller,
            minLines: 2,
            maxLines: 6,
            style: ts(context, 13, family: 'monospace', height: 1.5),
            decoration: InputDecoration(
              isDense: true,
              hintText: '1 行に 1 つ',
              hintStyle: ts(context, 13, color: c.faint),
              constraints: BoxConstraints(minHeight: context.touch(0)),
            ),
          ),
        ),
      ]),
    );
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final approved = _approved;
    return SingleChildScrollView(
      padding: EdgeInsets.fromLTRB(18, 16, 18, sheetBottomPadding(context)),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        Text('ルール（許可・確認・拒否）', style: ts(context, 14, weight: FontWeight.w700)),
        const SizedBox(height: 4),
        Text(
          '道具の名前か、道具の名前(パターン)を 1 行に 1 つ書きます。パターンはコマンド・パス・ホストに合わせます'
          '（例: run_command(git status*)、write_file(src/**)、http_request(api.example.com)）。'
          '拒否は確認と許可より、確認は許可より強く、端末の ainum と共通です。',
          style: ts(context, 12, color: c.muted, height: 1.6),
        ),
        const SizedBox(height: 14),
        _field(context, 'rules-allow', '許可（確認せずに実行）', 'permissions.allow', _allow),
        _field(context, 'rules-ask', '確認（いつも確認する）', 'permissions.ask', _ask),
        _field(context, 'rules-deny', '拒否（実行させない）', 'permissions.deny', _deny),
        if (_error != null)
          Padding(
            padding: const EdgeInsets.only(bottom: 10),
            child: Text(_error!, key: const ValueKey('rules-error'), style: ts(context, 12, color: c.amber, height: 1.5)),
          ),
        Align(
          alignment: Alignment.centerRight,
          child: PrimaryButton(key: const ValueKey('rules-save'), label: _saving ? '保存しています…' : '保存', onTap: _saving ? null : _save),
        ),
        if (widget.approvals != null) ...[
          const SizedBox(height: 18),
          Text('この会話で「次から確認しない」にしたもの', style: ts(context, 13, weight: FontWeight.w700)),
          const SizedBox(height: 6),
          if (approved == null)
            Text('読めませんでした（返信の最中は読めません）', style: ts(context, 12, color: c.muted))
          else if (approved.isEmpty)
            Text('ありません', key: const ValueKey('approved-none'), style: ts(context, 12, color: c.muted))
          else ...[
            for (final tool in approved)
              Row(children: [
                Expanded(child: Text(tool, style: ts(context, 13, family: 'monospace'))),
                SoftButton(key: ValueKey('revoke-$tool'), label: '確認に戻す', height: 32, onTap: () => _revoke([tool])),
              ]),
            const SizedBox(height: 6),
            Align(
              alignment: Alignment.centerLeft,
              child: SoftButton(key: const ValueKey('revoke-all'), label: 'すべて確認に戻す', height: 32, onTap: () => _revoke()),
            ),
          ],
        ],
      ]),
    );
  }
}
