import 'dart:io';

import 'package:arce_ai/core/page_blocks.dart';
import 'package:arce_ai/services/cli_pages.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  late Directory root;
  late Directory workspace;

  setUp(() {
    root = Directory.systemTemp.createTempSync('cli_pages');
    workspace = Directory('${root.path}/workspace')..createSync();
  });
  tearDown(() => root.deleteSync(recursive: true));

  Future<PageSource?> source(String path, {String? url, String? inCli}) =>
      CliPages.sourceOf(title: 'T', path: path, url: url, workspace: workspace, workspaceInCli: inCli ?? workspace.path);

  test('a page a program serves on this device stays its address', () async {
    final s = await source('/somewhere/x.html', url: 'http://127.0.0.1:8080/app?x=1');
    expect(s, isA<PortSource>());
    expect((s as PortSource).port, 8080);
    expect(s.path, '/app?x=1');
    expect(s.title, 'T');
  });

  test('a file of the workspace stays a path in it, as the command line on a PC or a phone names it', () async {
    final pc = await source('${workspace.path}/site/index.html');
    expect((pc as WorkspaceSource).path, 'site/index.html');
    final phone = await source('/workspace/site', inCli: '/workspace');
    expect((phone as WorkspaceSource).path, 'site');
  });

  test('a saved page is read into the reply; a picture is put in a page; nothing for a missing file', () async {
    final html = File('${root.path}/pages/p.html')
      ..createSync(recursive: true)
      ..writeAsStringSync('<h1>Hi</h1>');
    expect(((await source(html.path)) as HtmlSource).html, '<h1>Hi</h1>');
    final svg = File('${root.path}/pages/p.svg')..writeAsStringSync('<svg/>');
    expect(((await source(svg.path)) as SvgSource).svg, '<svg/>');
    final png = File('${root.path}/pages/p.png')..writeAsBytesSync([1, 2, 3]);
    expect(((await source(png.path)) as HtmlSource).html, contains('data:image/png;base64,AQID'));
    final folder = Directory('${root.path}/pages/site')..createSync();
    File('${folder.path}/index.html').writeAsStringSync('<p>site</p>');
    expect(((await source(folder.path)) as HtmlSource).html, '<p>site</p>');
    final text = File('${root.path}/pages/notes.md')..writeAsStringSync('a < b');
    expect(((await source(text.path)) as HtmlSource).html, contains('a &lt; b'));
    expect(await source('${root.path}/pages/none.html'), isNull);

    final block = await CliPages.block(title: 'T', path: html.path, workspace: workspace);
    expect(PageBlocks.decode(block!.split('\n')[1]), isA<HtmlSource>());
  });
}
