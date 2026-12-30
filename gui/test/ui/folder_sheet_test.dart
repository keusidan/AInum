import 'package:arce_ai/services/app_server.dart' show CliFolder;
import 'package:arce_ai/ui/folder_sheet.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// A conversation's folders in memory, with the picks the test hands the sheet.
class _Folders implements FolderChoices {
  @override
  final String? workspace = '/data/workspace';
  @override
  String? folder;
  @override
  List<String> extraFolders = [];
  final picks = <String?>[];
  final trusted = <String, bool>{};
  final said = <String>[];

  String get _cwd => folder ?? workspace!;

  @override
  void setFolder(String? path) => folder = path;
  @override
  void addExtraFolder(String path) => extraFolders = [...extraFolders, path];
  @override
  void removeExtraFolder(String path) => extraFolders = [for (final f in extraFolders) if (f != path) f];
  @override
  Future<CliFolder?> info() async => CliFolder(cwd: _cwd, root: _cwd, trusted: trusted[_cwd] ?? false, projectSettings: _cwd != workspace);
  @override
  Future<String> trust(bool on) async {
    trusted[_cwd] = on;
    return on ? '$_cwd を信頼しました' : '$_cwd を信頼しないようにしました';
  }

  @override
  Future<String?> pickFolder(String title) async => picks.removeAt(0);
  @override
  void say(String text) => said.add(text);
}

void main() {
  testWidgets('COMP-055 the folder of a conversation: change it, go back to the workspace, add folders, trust the project', (tester) async {
    tester.view.physicalSize = const Size(1280, 1000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final f = _Folders();
    await tester.pumpWidget(MaterialApp(theme: buildTheme(Brightness.dark), home: Scaffold(body: FolderSheet(choices: f))));
    await tester.pumpAndSettle();
    expect(find.text('/data/workspace'), findsOneWidget);
    expect(find.text('（ワークスペース）'), findsOneWidget);
    expect(find.byKey(const ValueKey('folder-workspace')), findsNothing);

    // the dialog closed without a folder: nothing changes
    f.picks.add(null);
    await tester.tap(find.byKey(const ValueKey('folder-change')));
    await tester.pumpAndSettle();
    expect(f.folder, isNull);

    f.picks.add('/home/me/project');
    await tester.tap(find.byKey(const ValueKey('folder-change')));
    await tester.pumpAndSettle();
    expect(f.folder, '/home/me/project');
    expect(find.text('/home/me/project'), findsOneWidget);
    expect(find.textContaining('.ainum/settings.toml があります'), findsOneWidget);

    // trust its project
    await tester.tap(find.byKey(const ValueKey('folder-trust')));
    await tester.pumpAndSettle();
    expect(f.trusted['/home/me/project'], isTrue);
    expect(f.said, ['/home/me/project を信頼しました']);

    // another folder the tools may use, and taken out again
    f.picks.add('/home/me/shared');
    await tester.tap(find.byKey(const ValueKey('folder-add')));
    await tester.pumpAndSettle();
    expect(f.extraFolders, ['/home/me/shared']);
    await tester.tap(find.byKey(const ValueKey('folder-remove-/home/me/shared')));
    await tester.pumpAndSettle();
    expect(f.extraFolders, isEmpty);

    await tester.tap(find.byKey(const ValueKey('folder-workspace')));
    await tester.pumpAndSettle();
    expect(f.folder, isNull);
    expect(find.text('（ワークスペース）'), findsOneWidget);
    expect(folderName('/home/me/project/'), 'project');
    expect(folderName(r'C:\Users\me\work'), 'work');
  });
}
