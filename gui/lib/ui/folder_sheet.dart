import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';

import '../services/app_controller.dart';
import '../services/app_server.dart' show CliFolder;
import 'theme.dart';
import 'widgets.dart';

/// What the folder sheet reads and changes: the folder the conversation on the screen works in, the folders it
/// added, and whether its project is trusted. [AppController] gives them for a chat on the command line (PC).
abstract interface class FolderChoices {
  /// The app's workspace, used when the conversation chose no folder.
  String? get workspace;

  /// The folder the conversation chose (null: the workspace).
  String? get folder;
  List<String> get extraFolders;
  void setFolder(String? path);
  void addExtraFolder(String path);
  void removeExtraFolder(String path);
  Future<CliFolder?> info();

  /// Trusts the folder's project (or stops); the line to show.
  Future<String> trust(bool trusted);

  /// Asks the user for a folder (null: none chosen).
  Future<String?> pickFolder(String title);
  void say(String text);
}

class _AppFolders implements FolderChoices {
  _AppFolders(this.app);

  final AppController app;

  @override
  String? get workspace => app.workspaceDirectory?.path;
  @override
  String? get folder => app.conversationFolder;
  @override
  List<String> get extraFolders => app.extraFolders;
  @override
  void setFolder(String? path) => app.setConversationFolder(path);
  @override
  void addExtraFolder(String path) => app.addExtraFolder(path);
  @override
  void removeExtraFolder(String path) => app.removeExtraFolder(path);
  @override
  Future<CliFolder?> info() => app.conversationFolderInfo();
  @override
  Future<String> trust(bool trusted) => app.trustConversationFolder(trusted);
  @override
  Future<String?> pickFolder(String title) => FilePicker.getDirectoryPath(dialogTitle: title);
  @override
  void say(String text) => app.showToast(text);
}

/// The last part of [path] (`/home/me/project` → `project`).
String folderName(String path) {
  final parts = path.split(RegExp(r'[\\/]')).where((p) => p.isNotEmpty).toList();
  return parts.isEmpty ? path : parts.last;
}

/// Opens the folder of the conversation on the screen (PC, a chat on the command line).
Future<void> showFolderSheet(BuildContext context, AppController app) => showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      builder: (context) => FolderSheet(choices: _AppFolders(app)),
    );

/// The folder the command line works in for this conversation (`-C`): 「変える」 picks another, 「ワークスペースに戻す」
/// goes back to the app's workspace; the folders the tools may use besides it (`/add-dir`); and whether its
/// project is trusted (`ainum trust`), so that the project's own settings are read whole.
class FolderSheet extends StatefulWidget {
  const FolderSheet({super.key, required this.choices});

  final FolderChoices choices;

  @override
  State<FolderSheet> createState() => _FolderSheetState();
}

class _FolderSheetState extends State<FolderSheet> {
  CliFolder? _info;
  var _busy = false;

  FolderChoices get _c => widget.choices;

  @override
  void initState() {
    super.initState();
    _read();
  }

  Future<void> _read() async {
    try {
      final info = await _c.info();
      if (mounted) setState(() => _info = info);
    } catch (_) {
      if (mounted) setState(() => _info = null);
    }
  }

  Future<void> _change() async {
    final path = await _c.pickFolder('この会話の作業フォルダー');
    if (path == null) return;
    _c.setFolder(path);
    setState(() => _info = null);
    await _read();
  }

  Future<void> _add() async {
    final path = await _c.pickFolder('ツールが使ってよいフォルダーを足す');
    if (path == null) return;
    setState(() => _c.addExtraFolder(path));
  }

  Future<void> _trust(bool on) async {
    setState(() => _busy = true);
    _c.say(await _c.trust(on));
    await _read();
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final folder = _c.folder ?? _c.workspace ?? '';
    final info = _info;
    return SingleChildScrollView(
      padding: EdgeInsets.fromLTRB(18, 16, 18, sheetBottomPadding(context)),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        Text('作業フォルダー', style: ts(context, 14, weight: FontWeight.w700)),
        const SizedBox(height: 4),
        Text('この会話でコマンドラインが読み書きし、コマンドを実行するフォルダーです。次の返信から使います。',
            style: ts(context, 12, color: c.muted, height: 1.6)),
        const SizedBox(height: 10),
        SelectableText(folder, key: const ValueKey('folder-path'), style: ts(context, 13, family: 'monospace')),
        if (_c.folder == null) Text('（ワークスペース）', style: ts(context, 12, color: c.muted)),
        const SizedBox(height: 8),
        Wrap(spacing: 8, runSpacing: 8, children: [
          PrimaryButton(key: const ValueKey('folder-change'), label: '変える', onTap: _change),
          if (_c.folder != null)
            SoftButton(
              key: const ValueKey('folder-workspace'),
              label: 'ワークスペースに戻す',
              onTap: () async {
                _c.setFolder(null);
                setState(() => _info = null);
                await _read();
              },
            ),
        ]),
        const SizedBox(height: 18),
        Text('ほかに使ってよいフォルダー', style: ts(context, 13, weight: FontWeight.w700)),
        const SizedBox(height: 2),
        Text('ツールが確認せずに読み書きしてよいフォルダーを、作業フォルダーのほかに足します（/add-dir）。この会話だけです。',
            style: ts(context, 12, color: c.muted, height: 1.6)),
        const SizedBox(height: 6),
        for (final extra in _c.extraFolders)
          Row(children: [
            Expanded(child: Text(extra, style: ts(context, 13, family: 'monospace'))),
            SoftButton(key: ValueKey('folder-remove-$extra'), label: '外す', height: 32, onTap: () => setState(() => _c.removeExtraFolder(extra))),
          ]),
        Align(
          alignment: Alignment.centerLeft,
          child: SoftButton(key: const ValueKey('folder-add'), label: 'フォルダーを足す', height: 32, onTap: _add),
        ),
        const SizedBox(height: 18),
        Row(children: [
          Expanded(
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              Text('このプロジェクトを信頼する', style: ts(context, 13, weight: FontWeight.w700)),
              const SizedBox(height: 2),
              Text(
                info?.root == null
                    ? '調べています…'
                    : '${info!.root}${info.projectSettings ? '（.ainum/settings.toml があります）' : ''}。'
                        '信頼すると、そのプロジェクトの設定の接続先・フック・権限も読みます（ainum trust）。',
                style: ts(context, 12, color: c.muted, height: 1.6),
              ),
            ]),
          ),
          ArceSwitch(
            key: const ValueKey('folder-trust'),
            label: 'このプロジェクトを信頼する',
            value: info?.trusted ?? false,
            onChanged: info?.root == null || _busy ? null : _trust,
          ),
        ]),
      ]),
    );
  }
}
