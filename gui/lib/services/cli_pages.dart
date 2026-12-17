import 'dart:convert';
import 'dart:io';

import '../core/page_blocks.dart';

/// Turns a page the command line's `show` tool made (`turn/page`: a title, a file path and, for a program
/// that serves the page, its address) into the `arce-view` block a reply keeps, so the chat draws it the
/// way it draws the pages of its own `show` tool.
///
/// A page served on this device stays an address ([PortSource]); a file of the workspace stays a path in it
/// ([WorkspaceSource]), so it is read again when it is shown; any other file (the pages the command line
/// saves next to its session) is read now and kept whole in the reply.
abstract final class CliPages {
  /// A file larger than this is not kept in the reply.
  static const maxBytes = 4 * 1024 * 1024;

  /// The block for the page, or null when there is nothing to show (no such file, too large, an address
  /// that is not this device's).
  ///
  /// [workspace] is the app's workspace folder; [workspaceInCli] is the path the command line sees it at
  /// (`/workspace` on Android, the same folder on a PC).
  static Future<String?> block({
    required String title,
    required String path,
    String? url,
    Directory? workspace,
    String? workspaceInCli,
  }) async {
    final source = await sourceOf(title: title, path: path, url: url, workspace: workspace, workspaceInCli: workspaceInCli);
    return source == null ? null : PageBlocks.encode(source);
  }

  static Future<PageSource?> sourceOf({
    required String title,
    required String path,
    String? url,
    Directory? workspace,
    String? workspaceInCli,
  }) async {
    final address = url == null ? null : Uri.tryParse(url);
    if (address != null && (address.host == '127.0.0.1' || address.host == 'localhost') && address.hasPort) {
      final rest = address.hasQuery ? '${address.path}?${address.query}' : address.path;
      final port = PageBlocks.portSource(address.port, rest.isEmpty ? '/' : rest, title: title);
      if (port != null) return port;
    }
    if (path.isEmpty) return null;
    final inWorkspace = _workspacePath(path, workspace: workspace, workspaceInCli: workspaceInCli);
    if (inWorkspace != null) return WorkspaceSource(inWorkspace, title: title);
    final type = FileSystemEntity.typeSync(path);
    final file = switch (type) {
      FileSystemEntityType.directory => File('$path${Platform.pathSeparator}index.html'),
      FileSystemEntityType.file => File(path),
      _ => null,
    };
    if (file == null || !file.existsSync()) return null;
    final length = await file.length();
    if (length > maxBytes) return null;
    final name = file.path.toLowerCase();
    final image = _imageType(name);
    if (image != null) {
      final data = base64Encode(await file.readAsBytes());
      return HtmlSource(
        '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">'
        '<body style="margin:0;display:flex;justify-content:center"><img style="max-width:100%" src="data:$image;base64,$data"></body>',
        title: title,
      );
    }
    final text = await file.readAsString().catchError((_) => '');
    if (text.trim().isEmpty) return null;
    if (name.endsWith('.svg')) return SvgSource(text, title: title);
    if (name.endsWith('.html') || name.endsWith('.htm')) return HtmlSource(text, title: title);
    // any other text is shown as it is
    return HtmlSource(
      '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">'
      '<pre style="white-space:pre-wrap;font:13px monospace;margin:12px">${const HtmlEscape().convert(text)}</pre>',
      title: title,
    );
  }

  /// [path] below the workspace, as [WorkspaceSource] takes it; null when it is not in the workspace.
  static String? _workspacePath(String path, {Directory? workspace, String? workspaceInCli}) {
    final normal = path.replaceAll('\\', '/');
    for (final root in [workspaceInCli, workspace?.path]) {
      if (root == null || root.isEmpty) continue;
      final base = root.replaceAll('\\', '/').replaceFirst(RegExp(r'/+$'), '');
      if (normal != base && !normal.startsWith('$base/')) continue;
      final rest = normal.substring(base.length).replaceFirst(RegExp(r'^/+'), '');
      final clean = PageBlocks.cleanWorkspacePath(rest);
      // the workspace itself has no path below it: its page is read as a folder
      return clean == null || clean.isEmpty ? null : clean;
    }
    return null;
  }

  static String? _imageType(String name) {
    if (name.endsWith('.png')) return 'image/png';
    if (name.endsWith('.jpg') || name.endsWith('.jpeg')) return 'image/jpeg';
    if (name.endsWith('.gif')) return 'image/gif';
    if (name.endsWith('.webp')) return 'image/webp';
    return null;
  }
}
