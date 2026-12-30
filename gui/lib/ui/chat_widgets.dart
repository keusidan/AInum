import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

import '../core/artifacts.dart';
import '../core/chat_controller.dart';
import '../core/generation.dart';
import '../core/markdown_lite.dart';
import '../core/page_blocks.dart';
import '../core/protocol.dart';
import '../core/safe_url.dart';
import '../core/run_progress.dart';
import '../core/tool_runtime.dart';
import '../services/app_controller.dart';
import '../services/cli_chat.dart' show CliApprovalChoice, CliChatController;
import '../services/settings.dart';
import 'arce_text_field.dart';
import 'app_scope.dart';
import 'embedded_page.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'thinking_icon.dart';
import 'widgets.dart';

Future<void> copyToClipboard(BuildContext context, String text) async {
  final app = ArceScope.maybeOf(context);
  await Clipboard.setData(ClipboardData(text: text));
  app?.showToast('コピーしました');
}

/// Opens a link in the browser. Only web addresses: a link in a reply comes from a model or a search
/// result, and another scheme (intent:, tel:, file: ...) would start another app. False when refused.
Future<bool> openUrl(String url) async {
  final uri = safeWebUri(url);
  if (uri == null) return false;
  return launchUrl(uri, mode: LaunchMode.externalApplication);
}

/// Opens an HTML artifact in the system browser through the local preview server.
Future<void> previewHtml(BuildContext context, String html) async {
  final app = ArceScope.of(context);
  try {
    final uri = await app.preview.publish(html);
    await launchUrl(uri, mode: LaunchMode.externalApplication);
  } catch (e) {
    app.showToast('プレビューを開けませんでした');
  }
}

class MessageView extends StatelessWidget {
  const MessageView({super.key, required this.message, required this.isLast, required this.state});

  final UiMessage message;
  final bool isLast;
  final ChatState state;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final user = message.role == Role.user;
    final time = message.time == null ? '' : formatTime(message.time!);

    if (user) {
      // a full pill, as wide as 86 % of the column at the most, at the right
      return Align(
        alignment: Alignment.centerRight,
        child: LayoutBuilder(
          builder: (context, box) => ConstrainedBox(
            constraints: BoxConstraints(maxWidth: box.maxWidth * .86),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.end,
              children: [
                if (time.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 3, right: 6),
                    child: Text(time, style: ts(context, 11, color: c.faint)),
                  ),
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 11),
                  decoration: BoxDecoration(
                    // the black theme: a soft grey gradient; the light theme keeps its own flat colour
                    color: context.isDark ? null : c.userBubble,
                    gradient: context.isDark ? LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [c.userBubble, c.userBubbleEnd]) : null,
                    borderRadius: BorderRadius.circular(ArceColors.bubbleRadius),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(message.text, style: ts(context, 15, height: 1.75, color: context.isDark ? Colors.white : c.ink)),
                      if (message.attachments.isNotEmpty)
                        Padding(
                          padding: const EdgeInsets.only(top: 6),
                          child: Wrap(spacing: 6, runSpacing: 6, children: [for (final name in message.attachments) FileChip(name: name)]),
                        ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
      );
    }

    // The reply is plain text over the whole width, like a document: no avatar, no name or role above
    // it and no bubble. Only what the user says sits in a bubble.
    final generating = isLast && state.isGenerating;
    final hasContent = message.text.isNotEmpty || message.thinking.isNotEmpty || message.activities.isNotEmpty;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (message.thinking.trim().isNotEmpty)
          ThinkingBlock(
            text: message.thinking,
            live: generating && message.thinkingSince > 0,
            expanded: ArceScope.maybeOf(context)?.settings.value.thinkingExpanded ?? true,
            thinkingMs: message.thinkingMs,
            thinkingSince: message.thinkingSince,
          ),
        if (message.activities.isNotEmpty) ActivityGroup(activities: message.activities, live: generating),
        if (message.text.trim().isNotEmpty || message.finish == FinishReason.error)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 2),
            child: SizedBox(
              width: double.infinity,
              child: RichReply(text: message.text),
            ),
          ),
        if (!generating && hasContent) MessageActions(message: message, isLast: isLast, state: state),
      ],
    );
  }
}

/// A reply written in Markdown: headings, bold / italic / strike / `code`, links, lists, quotes,
/// rules, tables and code blocks (see [MarkdownLite] for what is read).
class RichReply extends StatefulWidget {
  const RichReply({super.key, required this.text});
  final String text;

  @override
  State<RichReply> createState() => _RichReplyState();
}

class _RichReplyState extends State<RichReply> {
  /// The parse of [RichReply.text]. The reply is built again whenever a piece arrives (or the theme
  /// changes), but the Markdown is read again only when the text it is made from changed.
  late List<Block> _blocks;

  @override
  void initState() {
    super.initState();
    _blocks = MarkdownLite.parse(widget.text);
  }

  @override
  void didUpdateWidget(RichReply old) {
    super.didUpdateWidget(old);
    if (old.text != widget.text) _blocks = MarkdownLite.parse(widget.text);
  }

  @override
  Widget build(BuildContext context) => MarkdownBlocks(blocks: _blocks);
}

/// Blocks one under another. A heading has more room above it than the other blocks.
class MarkdownBlocks extends StatelessWidget {
  const MarkdownBlocks({super.key, required this.blocks});
  final List<Block> blocks;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (var i = 0; i < blocks.length; i++)
          Padding(
            padding: EdgeInsets.only(top: i == 0 ? 0 : (blocks[i] is Heading ? 14 : 8)),
            child: _block(context, blocks[i]),
          ),
      ],
    );
  }

  /// The reply's text: 15 px, line height 1.75, semi-bold with a little letter spacing; the headings above it.
  static const bodySize = 15.0;
  static const bodyHeight = 1.75;
  static const bodyWeight = FontWeight.w600;
  static const bodyLetterSpacing = .3;
  static const _headingSizes = [21.0, 19.0, 17.0, 16.0, 15.0, 15.0];

  Widget _block(BuildContext context, Block block) {
    final c = context.c;
    return switch (block) {
      Paragraph(:final spans) => InlineText(spans: spans, size: bodySize, height: bodyHeight, weight: bodyWeight, letterSpacing: bodyLetterSpacing),
      Heading(:final level, :final spans) => InlineText(spans: spans, size: _headingSizes[level - 1], height: 1.5, weight: FontWeight.w800, letterSpacing: bodyLetterSpacing),
      Rule() => Container(height: 1, margin: const EdgeInsets.symmetric(vertical: 4), color: c.line),
      CodeBlock() => CodeCard(block: block),
      ListBlock(:final items) => Column(crossAxisAlignment: CrossAxisAlignment.start, children: [for (final item in items) _listItem(context, item)]),
      Quote(:final blocks, :final raw) => Container(
        width: double.infinity,
        padding: const EdgeInsets.only(left: 11),
        decoration: BoxDecoration(
          border: Border(left: BorderSide(color: c.line, width: 3)),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            // a long quote is usually a prompt to hand to another AI: it can be copied as it is
            if (_isLongQuote(raw))
              Align(
                alignment: Alignment.centerRight,
                child: _MiniAction(label: 'コピー', onTap: () => copyToClipboard(context, raw)),
              ),
            MarkdownBlocks(blocks: blocks),
          ],
        ),
      ),
      TableBlock() => _table(context, block),
    };
  }

  /// Whether a quote gets a copy button: a few lines, or a long line.
  static bool _isLongQuote(String raw) => raw.length >= 80 || '\n'.allMatches(raw).length >= 2;

  Widget _listItem(BuildContext context, ListItem item) {
    final c = context.c;
    final marker = item.checked != null
        ? Icon(item.checked! ? Icons.check_box : Icons.check_box_outline_blank, size: 16, color: item.checked! ? c.accent : c.muted)
        : Text(item.number != null ? '${item.number}.' : const ['•', '◦', '▪'][item.depth.clamp(0, 2)], style: ts(context, bodySize, height: bodyHeight, color: c.muted, weight: bodyWeight));
    return Padding(
      padding: EdgeInsets.only(left: item.depth * 18.0, top: 2, bottom: 2),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width: 26,
            child: Padding(
              padding: EdgeInsets.only(top: item.checked != null ? 6 : 0, right: 6),
              child: Align(alignment: Alignment.topRight, child: marker),
            ),
          ),
          Expanded(child: InlineText(spans: item.spans, size: bodySize, height: bodyHeight, weight: bodyWeight, letterSpacing: bodyLetterSpacing)),
        ],
      ),
    );
  }

  /// A table scrolls sideways when it is wider than the screen; one cell is at most 280 wide.
  Widget _table(BuildContext context, TableBlock table) {
    final c = context.c;
    Widget cell(List<Span> spans, int column, {bool header = false}) => Padding(
      padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 6),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 280),
        child: InlineText(
          spans: spans,
          size: 13,
          height: 1.6,
          weight: header ? FontWeight.w800 : FontWeight.w600,
          align: switch (table.aligns[column]) {
            ColumnAlign.left => TextAlign.left,
            ColumnAlign.center => TextAlign.center,
            ColumnAlign.right => TextAlign.right,
          },
        ),
      ),
    );
    return ClipRRect(
      borderRadius: BorderRadius.circular(ArceColors.cardRadius),
      child: SingleChildScrollView(
        scrollDirection: Axis.horizontal,
        child: Table(
          defaultColumnWidth: const IntrinsicColumnWidth(),
          border: TableBorder.all(color: c.line),
          children: [
            TableRow(
              decoration: BoxDecoration(color: c.surface),
              children: [for (var col = 0; col < table.header.length; col++) cell(table.header[col], col, header: true)],
            ),
            for (final row in table.rows) TableRow(children: [for (var col = 0; col < row.length; col++) cell(row[col], col)]),
          ],
        ),
      ),
    );
  }
}

/// Styled text of [Span]s; a link opens in the browser when tapped.
class InlineText extends StatefulWidget {
  const InlineText({super.key, required this.spans, required this.size, this.height, this.weight = FontWeight.w400, this.align, this.letterSpacing});

  final List<Span> spans;
  final double size;
  final double? height;
  final FontWeight weight;
  final TextAlign? align;
  final double? letterSpacing;

  @override
  State<InlineText> createState() => _InlineTextState();
}

class _InlineTextState extends State<InlineText> {
  final _recognizers = <TapGestureRecognizer>[];

  void _release() {
    for (final r in _recognizers) {
      r.dispose();
    }
    _recognizers.clear();
  }

  @override
  void dispose() {
    _release();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    _release();
    final base = ts(context, widget.size, height: widget.height, weight: widget.weight, letterSpacing: widget.letterSpacing);
    TextSpan piece(Span s) {
      var style = base;
      if (s.bold) style = style.copyWith(fontWeight: FontWeight.w800);
      if (s.italic) style = style.copyWith(fontStyle: FontStyle.italic);
      if (s.strike) style = style.copyWith(decoration: TextDecoration.lineThrough);
      if (s.code) {
        style = style.copyWith(fontFamily: 'monospace', fontSize: widget.size - 1, backgroundColor: c.surface3.withValues(alpha: .7));
      }
      GestureRecognizer? tap;
      if (s.link != null) {
        final url = s.link!;
        final recognizer = TapGestureRecognizer()..onTap = () => openUrl(url);
        _recognizers.add(recognizer);
        tap = recognizer;
        style = style.copyWith(
          color: c.accent,
          decoration: s.strike ? TextDecoration.combine([TextDecoration.underline, TextDecoration.lineThrough]) : TextDecoration.underline,
          decorationColor: c.accent,
        );
      }
      return TextSpan(text: s.text, style: style, recognizer: tap);
    }

    return Text.rich(
      TextSpan(children: [for (final s in widget.spans) piece(s)]),
      style: base,
      textAlign: widget.align,
    );
  }
}

/// A code block: copy, preview (HTML), and fold. A long block is folded from the start when the
/// setting 長いコードブロックを折りたたむ行数 says so; a block that is still being written is open.
class CodeCard extends StatefulWidget {
  const CodeCard({super.key, required this.block});
  final CodeBlock block;

  @override
  State<CodeCard> createState() => _CodeCardState();
}

class _CodeCardState extends State<CodeCard> {
  bool? _open;

  /// The address of the page shown under the code (once "表示" is pressed, or by itself when the setting says so).
  Uri? _page;
  bool _autoTried = false;

  /// The page this block stands for: an HTML or SVG block is one, and so is a block the tool `show` wrote
  /// (`arce-view`). Null for any other block, and for an `arce-view` block that holds nothing allowed.
  PageSource? _source() {
    final block = widget.block;
    return switch (block.language.toLowerCase()) {
      'html' => HtmlSource(block.code),
      'svg' => SvgSource(block.code),
      'mermaid' => HtmlSource(PageBlocks.pageOfMermaid(block.code), title: '図（Mermaid）'),
      PageBlocks.language => PageBlocks.decode(block.code),
      _ => null,
    };
  }

  Future<void> _togglePage() async {
    if (_page != null) {
      setState(() => _page = null);
      return;
    }
    final app = ArceScope.of(context);
    try {
      final uri = await app.pageAddress(_source()!);
      if (mounted) setState(() => _page = uri);
    } catch (e) {
      app.showToast(e is String ? e : '表示できませんでした');
    }
  }

  /// With the setting 自動で開く on, a page opens once when it has been written in full.
  void _openByItself(PageSource? source, int height) {
    if (_autoTried || source == null || !widget.block.closed || height <= 0) return;
    if (!(ArceScope.maybeOf(context)?.settings.value.autoShowPages ?? false)) return;
    _autoTried = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && _page == null) _togglePage();
    });
  }

  int get _lines => '\n'.allMatches(widget.block.code).length + 1;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final block = widget.block;
    final foldFrom = ArceScope.maybeOf(context)?.settings.value.codeFoldLines ?? 0;
    final open = _open ?? (!block.closed || foldFrom <= 0 || _lines <= foldFrom);
    final isHtml = block.language.toLowerCase() == 'html';
    final pageHeight = ArceScope.maybeOf(context)?.settings.value.inlinePreviewHeight ?? 0;
    final source = block.closed ? _source() : null;
    // a block the tool `show` wrote is a card for the page, not code: its text is the address of the page
    final isView = source != null && block.language.toLowerCase() == PageBlocks.language;
    final canShow = source != null && pageHeight > 0;
    _openByItself(source, pageHeight);
    return Container(
      width: double.infinity,
      decoration: BoxDecoration(
        color: c.surface,
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        border: Border.all(color: c.line),
      ),
      clipBehavior: Clip.antiAlias,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Material(
            color: Colors.transparent,
            shape: Border(bottom: BorderSide(color: open && !isView ? c.line : Colors.transparent)),
            child: InkWell(
              onTap: () => setState(() => _open = !open),
              child: ConstrainedBox(
                constraints: BoxConstraints(minHeight: context.touch(0)),
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(10, 4, 4, 4),
                  child: Row(
                    children: [
                      ArceIcon(open ? ArceSvg.chevronDown : ArceSvg.chevronRight, size: 13, color: c.muted),
                      const SizedBox(width: 4),
                      Expanded(
                        child: Text(
                          isView ? _describe(source) : '${block.language.isEmpty ? 'code' : block.language}${open ? '' : '  ·  $_lines行'}',
                          style: ts(context, 12, color: c.muted, weight: FontWeight.w700),
                        ),
                      ),
                      if (!block.closed)
                        Padding(
                          padding: const EdgeInsets.only(right: 8),
                          child: Text('生成中…', style: ts(context, 12, color: c.muted)),
                        ),
                      if (canShow) _MiniAction(label: _page == null ? '表示' : '閉じる', onTap: _togglePage),
                      if (isHtml && block.closed) _MiniAction(label: 'ブラウザ', onTap: () => previewHtml(context, block.code)),
                      if (isView && _page != null) _MiniAction(label: 'ブラウザ', onTap: () => openUrl(_page.toString())),
                      if (!isView) _MiniAction(label: 'コピー', onTap: () => copyToClipboard(context, block.code)),
                    ],
                  ),
                ),
              ),
            ),
          ),
          if (open && !isView) ...[
            SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              padding: const EdgeInsets.all(10),
              child: Text(
                block.code,
                style: ts(context, 12, height: 1.5, family: 'monospace', color: c.ink),
              ),
            ),
            // a long block has its buttons at the end too: the ones in the header are far away by then
            if (block.closed && _lines > 14)
              Padding(
                padding: const EdgeInsets.fromLTRB(4, 0, 4, 4),
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.end,
                  children: [
                    _MiniAction(label: '折りたたむ', onTap: () => setState(() => _open = false)),
                    _MiniAction(label: 'コピー', onTap: () => copyToClipboard(context, block.code)),
                  ],
                ),
              ),
          ],
          // the page is drawn by [EmbeddedPage] (a WebView, or what stands in for it)
          if (_page != null) EmbeddedPage(address: _page!, height: pageHeight.toDouble()),
        ],
      ),
    );
  }
}

/// What a page is, in a few words, for the head of its card.
String _describe(PageSource source) {
  if (source.title.isNotEmpty) return source.title;
  return switch (source) {
    HtmlSource() => 'ページ（HTML）',
    SvgSource() => '図（SVG）',
    WorkspaceSource() => '/workspace/${source.path}',
    PortSource() => '127.0.0.1:${source.port}${source.path}',
  };
}

class _MiniAction extends StatelessWidget {
  const _MiniAction({super.key, required this.label, required this.onTap});
  final String label;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    // a small pill with a 1 dp border (コピー under a reply); on a phone the tap area is 48 dp tall around it
    return InkWell(
      borderRadius: BorderRadius.circular(999),
      onTap: onTap,
      child: ConstrainedBox(
        constraints: BoxConstraints(minHeight: context.touch(0)),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 3, vertical: 4),
          child: Center(
            widthFactor: 1,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 3),
              decoration: BoxDecoration(
                color: c.control,
                borderRadius: BorderRadius.circular(999),
                border: Border.all(color: c.controlBorder),
              ),
              child: Text(label, style: ts(context, 11, color: c.muted)),
            ),
          ),
        ),
      ),
    );
  }
}

class MessageActions extends StatelessWidget {
  const MessageActions({super.key, required this.message, required this.isLast, required this.state});
  final UiMessage message;
  final bool isLast;
  final ChatState state;

  @override
  Widget build(BuildContext context) {
    final app = ArceScope.of(context);
    return Padding(
      padding: const EdgeInsets.only(top: 4),
      child: Wrap(
        children: [
          if (message.text.isNotEmpty) _MiniAction(label: 'コピー', onTap: () => copyToClipboard(context, message.text)),
          if (isLast && !state.isGenerating && message.question == null) _MiniAction(label: '再試行', onTap: () => app.chat.regenerate()),
          // only a chat on the command line keeps the files a turn changed (the app's own loop has no undo)
          if (app.chat.current case final CliChatController cli when isLast && !state.isGenerating && message.activities.isNotEmpty && cli.canUndo)
            _MiniAction(
              key: const ValueKey('undo-files'),
              label: '元に戻す',
              onTap: () async => app.showToast(await cli.undoFiles()),
            ),
        ],
      ),
    );
  }
}

/// The model's reasoning, as the apps that run models on the device show it: a header that counts
/// the seconds while the model thinks ("考えています… 12秒") and says how long it thought afterwards
/// ("思考（12.3秒）"); under it the text itself, which streams in while the model thinks (in a box of
/// limited height that follows the newest line) and stays to be read afterwards. A tap on the header
/// folds and unfolds it. While the model thinks it is open; after that it follows the setting
/// 思考の内容を開いたまま表示, unless the reader has opened or folded it.
class ThinkingBlock extends StatefulWidget {
  const ThinkingBlock({super.key, required this.text, required this.live, this.expanded = true, this.thinkingMs = 0, this.thinkingSince = 0});

  final String text;
  final bool live;
  final bool expanded;

  /// How long the thinking that has ended took.
  final int thinkingMs;

  /// When the thinking that is going on began (epoch milliseconds); 0 when it is not going on.
  final int thinkingSince;

  /// "12秒", "1分05秒"; one decimal under ten seconds ("3.4秒").
  static String duration(int ms) {
    final seconds = ms / 1000;
    if (seconds < 10) return '${seconds.toStringAsFixed(1)}秒';
    final whole = seconds.round();
    if (whole < 60) return '$whole秒';
    return '${whole ~/ 60}分${(whole % 60).toString().padLeft(2, '0')}秒';
  }

  @override
  State<ThinkingBlock> createState() => _ThinkingBlockState();
}

class _ThinkingBlockState extends State<ThinkingBlock> {
  bool? _open;
  Timer? _tick;
  final _scroll = ScrollController();

  @override
  void initState() {
    super.initState();
    _syncTimer();
  }

  @override
  void didUpdateWidget(ThinkingBlock old) {
    super.didUpdateWidget(old);
    _syncTimer();
    // while it thinks, the box follows the newest line (unless the reader scrolled up to read)
    if (widget.live && widget.text != old.text) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!_scroll.hasClients) return;
        final position = _scroll.position;
        if (position.maxScrollExtent - position.pixels < 80) _scroll.jumpTo(position.maxScrollExtent);
      });
    }
  }

  void _syncTimer() {
    final running = widget.live && widget.thinkingSince > 0;
    if (running && _tick == null) {
      _tick = Timer.periodic(const Duration(seconds: 1), (_) {
        if (mounted) setState(() {});
      });
    } else if (!running && _tick != null) {
      _tick!.cancel();
      _tick = null;
    }
  }

  @override
  void dispose() {
    _tick?.cancel();
    _scroll.dispose();
    super.dispose();
  }

  int get _elapsedMs {
    if (widget.live && widget.thinkingSince > 0) {
      return widget.thinkingMs + DateTime.now().millisecondsSinceEpoch - widget.thinkingSince;
    }
    return widget.thinkingMs;
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final open = _open ?? (widget.live || widget.expanded);
    final text = widget.text.trim();
    final elapsed = _elapsedMs;
    final title = widget.live ? (elapsed >= 1000 ? '考えています… ${ThinkingBlock.duration(elapsed)}' : '考えています…') : (elapsed > 0 ? '思考（${ThinkingBlock.duration(elapsed)}）' : '思考プロセス');
    // no box: the logo mark (moving while the model thinks, still afterwards), the words 思考（12秒） in plain
    // ink, and a small arrow that folds the text
    return Padding(
      padding: const EdgeInsets.only(bottom: 6),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          InkWell(
            borderRadius: BorderRadius.circular(ArceColors.radius),
            onTap: () => setState(() => _open = !open),
            child: ConstrainedBox(
              constraints: BoxConstraints(minHeight: context.touch(0)),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 6),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    ThinkingIcon(key: const ValueKey('thinking-mark'), style: ThinkingStyle.brand, size: 18, animate: widget.live),
                    const SizedBox(width: 6),
                    Flexible(
                      child: Text(title, style: ts(context, 13, weight: FontWeight.w700, color: widget.live ? c.ink : c.muted)),
                    ),
                    const SizedBox(width: 8),
                    ArceIcon(open ? ArceSvg.chevronUp : ArceSvg.chevronDown, size: 12, color: c.muted),
                  ],
                ),
              ),
            ),
          ),
          if (open)
            Padding(
              padding: const EdgeInsets.fromLTRB(2, 2, 2, 8),
              child: Container(
                padding: const EdgeInsets.only(left: 12),
                decoration: BoxDecoration(
                  border: Border(left: BorderSide(color: c.line, width: 2)),
                ),
                // while it thinks the box is as high as it needs, up to a limit, and scrolls; afterwards
                // a long thought has a limit too, so it does not push the answer off the screen
                constraints: BoxConstraints(maxHeight: widget.live ? 190 : 340),
                child: SingleChildScrollView(
                  controller: _scroll,
                  child: Text(text, style: ts(context, 13, color: c.muted, height: 1.7)),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// The tools a reply used, as one line that folds: "ツールを 3 回使いました" with an arrow, and under it a card for
/// each use. It is open while the reply is being written, so the uses can be followed as they come, and folded
/// afterwards, so a long list does not push the answer down; a tap on the line opens or folds it.
class ActivityGroup extends StatefulWidget {
  const ActivityGroup({super.key, required this.activities, required this.live});

  final List<ToolActivity> activities;
  final bool live;

  /// "ツールを 3 回使いました（失敗 1）" afterwards, "ツールを使っています（3 回）" while the reply is written.
  static String title(List<ToolActivity> activities, {required bool live}) {
    final count = activities.length;
    final failed = activities.where((a) => a.failed).length;
    final failures = failed > 0 ? '・失敗 $failed' : '';
    return live ? 'ツールを使っています（$count 回$failures）' : 'ツールを $count 回使いました${failed > 0 ? '（失敗 $failed）' : ''}';
  }

  @override
  State<ActivityGroup> createState() => _ActivityGroupState();
}

class _ActivityGroupState extends State<ActivityGroup> {
  bool? _open;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final open = _open ?? widget.live;
    final failed = widget.activities.any((a) => a.failed);
    return Padding(
      padding: const EdgeInsets.only(bottom: 4),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          InkWell(
            key: const ValueKey('activity-group'),
            borderRadius: BorderRadius.circular(ArceColors.radius),
            onTap: () => setState(() => _open = !open),
            child: ConstrainedBox(
              constraints: BoxConstraints(minHeight: context.touch(0)),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 6),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Flexible(
                      child: Text(
                        ActivityGroup.title(widget.activities, live: widget.live),
                        style: ts(context, 13, weight: FontWeight.w700, color: failed ? c.amber : (widget.live ? c.ink : c.muted)),
                      ),
                    ),
                    const SizedBox(width: 8),
                    ArceIcon(open ? ArceSvg.chevronUp : ArceSvg.chevronDown, size: 12, color: c.muted),
                  ],
                ),
              ),
            ),
          ),
          if (open)
            Padding(
              padding: const EdgeInsets.only(left: 2),
              child: Column(children: [for (final activity in widget.activities) ActivityView(activity: activity)]),
            ),
        ],
      ),
    );
  }
}

/// What a tool did (search results, weather, time), with its sources as links.
class ActivityView extends StatefulWidget {
  const ActivityView({super.key, required this.activity});
  final ToolActivity activity;

  /// The host of [url] without `www.` (`huggingface.co`), or null when it has none.
  static String? siteOf(String url) {
    final host = Uri.tryParse(url)?.host ?? '';
    if (host.isEmpty) return null;
    return host.startsWith('www.') ? host.substring(4) : host;
  }

  @override
  State<ActivityView> createState() => _ActivityViewState();
}

class _ActivityViewState extends State<ActivityView> {
  bool _open = false;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final a = widget.activity;
    // the site the result came from leads the line in its own colour (`huggingface.co · …`); no icon
    final site = a.failed || a.links.isEmpty ? null : ActivityView.siteOf(a.links.first.url);
    final textColor = a.failed ? c.amber : c.muted;
    return Container(
      width: double.infinity,
      margin: const EdgeInsets.only(top: 2, bottom: 8),
      decoration: BoxDecoration(
        color: c.surface,
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        border: Border.all(color: a.failed ? c.amber.withValues(alpha: .45) : c.line),
      ),
      child: Column(
        children: [
          InkWell(
            borderRadius: BorderRadius.circular(ArceColors.cardRadius),
            onTap: a.links.isEmpty && a.detail.isEmpty ? null : () => setState(() => _open = !_open),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              child: Row(
                children: [
                  Expanded(
                    child: Text.rich(
                      TextSpan(children: [
                        if (site != null) TextSpan(text: '$site · ', style: ts(context, 13, color: c.source, height: 1.65)),
                        TextSpan(text: a.summary),
                      ]),
                      style: ts(context, 13, color: textColor, height: 1.65),
                    ),
                  ),
                  if (a.links.isNotEmpty || a.detail.isNotEmpty) ArceIcon(_open ? ArceSvg.chevronUp : ArceSvg.chevronDown, size: 15, color: c.muted),
                ],
              ),
            ),
          ),
          if (_open && a.detail.isNotEmpty) ActivityDetail(activity: a),
          if (_open)
            for (final link in a.links)
              InkWell(
                onTap: () => openUrl(link.url),
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(12, 0, 12, 10),
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: Text.rich(
                      TextSpan(
                        children: [
                          TextSpan(
                            text: link.title,
                            style: ts(context, 13, color: c.source, weight: FontWeight.w600, height: 1.5),
                            recognizer: TapGestureRecognizer()..onTap = () => openUrl(link.url),
                          ),
                          TextSpan(
                            text: '\n${link.url}',
                            style: ts(context, 11, color: c.faint, height: 1.5),
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
              ),
        ],
      ),
    );
  }
}

/// What a tool card opens to besides its sources: the change a tool made (a diff, its added lines green and its
/// removed lines red), what a command printed, or the steps of a plan. In a box of limited height that scrolls,
/// in a fixed-width font; the text can be selected.
class ActivityDetail extends StatelessWidget {
  const ActivityDetail({super.key, required this.activity});

  final ToolActivity activity;

  /// The colour of one line of a diff (null: the usual one).
  static Color? diffColour(ArceColors c, String line) {
    if (line.startsWith('+++') || line.startsWith('---')) return c.muted;
    if (line.startsWith('+')) return c.green;
    if (line.startsWith('-')) return c.red;
    if (line.startsWith('@@')) return c.accent;
    return null;
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final diff = activity.detailIsDiff;
    final style = ts(context, 12, color: c.ink, height: 1.5, family: 'monospace');
    final lines = activity.detail.split('\n');
    return Container(
      key: const ValueKey('activity-detail'),
      width: double.infinity,
      margin: const EdgeInsets.fromLTRB(12, 0, 12, 10),
      constraints: const BoxConstraints(maxHeight: 280),
      decoration: BoxDecoration(color: c.surface2, borderRadius: BorderRadius.circular(ArceColors.cardRadius), border: Border.all(color: c.line)),
      child: SingleChildScrollView(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
        child: SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          child: SelectableText.rich(
            TextSpan(children: [
              for (var i = 0; i < lines.length; i++)
                TextSpan(
                  text: i == lines.length - 1 ? lines[i] : '${lines[i]}\n',
                  style: diff ? TextStyle(color: diffColour(c, lines[i])) : null,
                ),
            ]),
            style: style,
          ),
        ),
      ),
    );
  }
}

class FileChip extends StatelessWidget {
  const FileChip({super.key, required this.name, this.onRemove});
  final String name;
  final VoidCallback? onRemove;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Container(
      constraints: const BoxConstraints(maxWidth: 220),
      padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 5),
      decoration: BoxDecoration(color: c.surface2, borderRadius: BorderRadius.circular(ArceColors.cardRadius)),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          ArceIcon(ArceSvg.file, size: 12, color: c.muted),
          const SizedBox(width: 5),
          Flexible(
            child: Text(
              name,
              overflow: TextOverflow.ellipsis,
              style: ts(context, 12, color: c.muted),
            ),
          ),
          if (onRemove != null) ...[
            const SizedBox(width: 5),
            InkWell(
              onTap: onRemove,
              child: ArceIcon(ArceSvg.close, size: 12, color: c.muted),
            ),
          ],
        ],
      ),
    );
  }
}

/// The card shown while a reply is being produced: icon, current phase, and the steps so far.
class ThinkingCard extends StatefulWidget {
  const ThinkingCard({super.key, required this.task, required this.style});

  final TaskState task;
  final ThinkingStyle style;

  @override
  State<ThinkingCard> createState() => _ThinkingCardState();
}

class _ThinkingCardState extends State<ThinkingCard> {
  bool _closed = false;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final searching = widget.task == TaskState.search;
    final title = switch (widget.task) {
      TaskState.search => '検索しています…',
      TaskState.thinking => '考えています…',
      _ => '回答を生成しています…',
    };
    // 0: preparing, 1: reasoning or searching, 2: writing the answer
    final active = widget.task == TaskState.generation ? 2 : 1;
    final steps = ['入力を受け付けました', searching ? '検索しています' : '内容を考えています', '回答を書いています'];
    return Container(
      margin: const EdgeInsets.fromLTRB(0, 3, 0, 4),
      padding: const EdgeInsets.symmetric(horizontal: 13, vertical: 12),
      decoration: BoxDecoration(
        color: c.surface,
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        border: Border.all(color: c.line),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              ThinkingIcon(style: widget.style),
              const SizedBox(width: 10),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [Text(title, style: ts(context, 13, weight: FontWeight.w700))],
                ),
              ),
              IconTap(svg: _closed ? ArceSvg.chevronDown : ArceSvg.chevronUp, size: 17, onTap: () => setState(() => _closed = !_closed), tooltip: _closed ? '詳細を開く' : '詳細を折りたたむ'),
            ],
          ),
          if (!_closed)
            Padding(
              padding: const EdgeInsets.only(left: 42, top: 8),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  for (var i = 0; i < steps.length; i++)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 7),
                      child: Row(
                        children: [
                          ArceIcon(i < active ? ArceSvg.check : ArceSvg.clock, size: 12, color: i < active ? c.green : (i == active ? c.accent : c.faint)),
                          const SizedBox(width: 8),
                          Text(steps[i], style: ts(context, 11, color: i == active ? c.ink : c.muted)),
                        ],
                      ),
                    ),
                ],
              ),
            ),
        ],
      ),
    );
  }
}

/// An ask_user question: pick an option, several options, or type an answer.
class QuestionCard extends StatefulWidget {
  const QuestionCard({super.key, required this.tile, required this.onAnswer});

  final QuestionTile tile;
  final void Function(List<String> selected, String? freeText) onAnswer;

  @override
  State<QuestionCard> createState() => _QuestionCardState();
}

class _QuestionCardState extends State<QuestionCard> {
  final _picked = <String>{};
  final _free = TextEditingController();

  @override
  void dispose() {
    _free.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final tile = widget.tile;
    // a single choice with no free text answers on tap
    final instant = !tile.multiSelect && !tile.allowFreeInput;
    return Container(
      margin: const EdgeInsets.fromLTRB(39, 4, 0, 4),
      padding: const EdgeInsets.all(13),
      decoration: BoxDecoration(
        color: c.surface,
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        border: Border.all(color: c.accent.withValues(alpha: .5)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(tile.title, style: ts(context, 13, weight: FontWeight.w700, height: 1.5)),
          const SizedBox(height: 10),
          Wrap(
            spacing: 7,
            runSpacing: 7,
            children: [
              for (final option in tile.options)
                _OptionChip(
                  label: option,
                  selected: _picked.contains(option),
                  multi: tile.multiSelect,
                  onTap: () {
                    if (instant) {
                      widget.onAnswer([option], null);
                    } else if (tile.multiSelect) {
                      setState(() => _picked.contains(option) ? _picked.remove(option) : _picked.add(option));
                    } else {
                      setState(
                        () => _picked
                          ..clear()
                          ..add(option),
                      );
                    }
                  },
                ),
            ],
          ),
          if (tile.allowFreeInput) ...[
            const SizedBox(height: 10),
            ArceTextField(
              controller: _free,
              // 「決定」 wakes as soon as there is text, with no option picked
              onChanged: (_) => setState(() {}),
              style: ts(context, 12),
              decoration: InputDecoration(
                isDense: true,
                hintText: '自由入力',
                hintStyle: ts(context, 12, color: c.faint),
                border: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(ArceColors.cardRadius),
                  borderSide: BorderSide(color: c.line),
                ),
                enabledBorder: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(ArceColors.cardRadius),
                  borderSide: BorderSide(color: c.line),
                ),
                focusedBorder: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(ArceColors.cardRadius),
                  borderSide: BorderSide(color: c.accent),
                ),
              ),
              onSubmitted: (_) => _submit(),
            ),
          ],
          if (!instant) ...[
            const SizedBox(height: 10),
            Align(
              alignment: Alignment.centerRight,
              child: PrimaryButton(label: '決定', onTap: (_picked.isEmpty && _free.text.trim().isEmpty) ? null : _submit),
            ),
          ],
        ],
      ),
    );
  }

  void _submit() {
    if (_picked.isEmpty && _free.text.trim().isEmpty) return;
    widget.onAnswer(_picked.toList(), _free.text);
  }
}

/// The size of the next request in tokens, above the input box: what is typed counts too, so a long
/// paste shows its cost before it is sent. It reads "約 12,340 トークン"; a tap opens the parts, "約 12,340 トークン
/// （会話 8,000・入力 340・指示 1,500・道具 2,500）／文脈 131,072（9%）", and another tap closes them. Amber when it
/// takes most of the context, red when it does not fit, and then the share of the context is said in words too
/// (not by the colour alone). An estimate (a third of the UTF-8 bytes), meant to show the size and the trend.
class PromptTokenLine extends StatefulWidget {
  const PromptTokenLine({super.key, required this.app, required this.draft, this.delay = const Duration(milliseconds: 350)});

  final AppController app;

  /// What would be sent: the typed text with the attachments' text.
  final ValueListenable<String> draft;

  /// How long the typing must pause before the count is made again.
  final Duration delay;

  /// "12,340"
  static String group(int n) => n.toString().replaceAllMapped(RegExp(r'\B(?=(\d{3})+(?!\d))'), (_) => ',');

  /// The short line for [t]: the total, and the share of the context once it takes most of it (80 % or more).
  static String brief(PromptTokens t) {
    final ratio = t.ratio;
    final share = ratio == null || ratio < .8 ? '' : '（文脈の ${(ratio * 100).round()}%）';
    return '約 ${group(t.total)} トークン$share';
  }

  /// The line for [t]: the total, the parts, and the context when it is known.
  static String describe(PromptTokens t) {
    final parts = '会話 ${group(t.conversation)}・入力 ${group(t.draft)}・指示 ${group(t.system)}・道具 ${group(t.tools)}';
    final context = t.context;
    final ratio = t.ratio;
    final tail = context == null || ratio == null ? '' : '／文脈 ${group(context)}（${(ratio * 100).round()}%）';
    return '約 ${group(t.total)} トークン（$parts）$tail';
  }

  @override
  State<PromptTokenLine> createState() => _PromptTokenLineState();
}

class _PromptTokenLineState extends State<PromptTokenLine> {
  PromptTokens? _tokens;
  Timer? _wait;

  /// Whether the parts are shown (a tap on the line).
  var _open = false;
  var _generation = 0;

  @override
  void initState() {
    super.initState();
    widget.draft.addListener(_schedule);
    widget.app.chat.addListener(_schedule);
    widget.app.settings.addListener(_schedule);
    // another model (or its context size) changes the share of the context
    widget.app.providers.addListener(_schedule);
    _schedule();
  }

  @override
  void dispose() {
    _wait?.cancel();
    widget.draft.removeListener(_schedule);
    widget.app.chat.removeListener(_schedule);
    widget.app.settings.removeListener(_schedule);
    widget.app.providers.removeListener(_schedule);
    super.dispose();
  }

  void _schedule() {
    _wait?.cancel();
    _wait = Timer(widget.delay, _count);
  }

  Future<void> _count() async {
    final mine = ++_generation;
    try {
      final tokens = await widget.app.promptTokens(widget.draft.value);
      if (mounted && mine == _generation) setState(() => _tokens = tokens);
    } catch (_) {
      // a count that cannot be made (a tool list that does not answer) leaves the last one
    }
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final t = _tokens;
    if (t == null) return const SizedBox(height: 14);
    final ratio = t.ratio;
    final color = ratio == null
        ? c.faint
        : ratio >= 1
        ? c.red
        : ratio >= .8
        ? c.amber
        : c.faint;
    final canCompact = widget.app.chat.canCompact;
    // at least 14 dp, and as tall as its text at a large text scale (a fixed height cut the letters off)
    return ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 14),
      child: Row(
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          Flexible(
            child: Semantics(
              button: true,
              expanded: _open,
              hint: _open ? '内訳を閉じる' : '内訳を見る',
              child: InkWell(
                key: const ValueKey('prompt-tokens-tap'),
                onTap: () => setState(() => _open = !_open),
                child: ConstrainedBox(
                  // a finger's size on a phone, like every other thing tapped
                  constraints: BoxConstraints(minHeight: context.touch(24), minWidth: context.touch(24)),
                  child: Center(
                    widthFactor: 1,
                    child: Text(
                      _open ? PromptTokenLine.describe(t) : PromptTokenLine.brief(t),
                      key: const ValueKey('prompt-tokens'),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: ts(context, 11, color: color),
                    ),
                  ),
                ),
              ),
            ),
          ),
          if (canCompact) ...[
            const SizedBox(width: 8),
            InkWell(
              key: const ValueKey('compact-now'),
              onTap: _compact,
              child: ConstrainedBox(
                constraints: BoxConstraints(minHeight: context.touch(24)),
                child: Center(
                  widthFactor: 1,
                  child: Text(
                    '会話を要約する',
                    style: ts(context, 11, color: c.accent, weight: FontWeight.w700),
                  ),
                ),
              ),
            ),
          ],
        ],
      ),
    );
  }

  Future<void> _compact() async {
    final app = widget.app;
    app.showToast('会話の前半を要約しています…');
    app.showToast(await app.chat.compactNow());
    _schedule();
  }
}

/// The question before a tool runs: what it is (the command as it is, or the tool and its arguments one to
/// a line, a long value folded with its size and a button that opens all of it), why it asks when that
/// is not obvious, and three buttons: run it, run it and do not ask again about this tool, and stop. It
/// replaces the plain question card for a tool call, whose text used to be a dumped map. The buttons
/// answer at once and only once.
class ToolApprovalCard extends StatefulWidget {
  const ToolApprovalCard({super.key, required this.call, required this.tile, required this.onAnswer, this.approval});

  final McpCall call;
  final QuestionTile tile;
  final void Function(List<String> selected, String? freeText) onAnswer;

  /// What the command line asks to approve, in a chat that runs on it: the card then shows its title
  /// (the command, or what is written where), its detail (a diff, the arguments) and why it asks, and a
  /// "no" can carry a reason for the model.
  final CommandLineApproval? approval;

  @override
  State<ToolApprovalCard> createState() => _ToolApprovalCardState();
}

class _ToolApprovalCardState extends State<ToolApprovalCard> {
  /// The button that was pressed; every button is dead after that (a second press used to run the tool twice).
  String? _answered;
  final _open = <String>{};
  final _reason = TextEditingController();

  bool get _sent => _answered != null;

  void _answer(String option) {
    if (_sent) return;
    setState(() => _answered = option);
    final reason = _reason.text.trim();
    widget.onAnswer([option], CliApprovalChoice.isNo(option) && reason.isNotEmpty ? reason : null);
  }

  @override
  void dispose() {
    _reason.dispose();
    super.dispose();
  }

  /// The body of a card the command line asked for.
  List<Widget> _commandLineBody(BuildContext context, CommandLineApproval a) {
    final c = context.c;
    final detail = a.detail.trim();
    return [
      _box(context, a.title),
      if (detail.isNotEmpty) ...[
        const SizedBox(height: 7),
        _box(context, detail, maxHeight: 260),
      ],
      if (a.outside)
        Padding(
          padding: const EdgeInsets.only(top: 6),
          child: Text('作業フォルダーの外に触れます', style: ts(context, 12, color: c.amber, height: 1.5)),
        ),
      if (a.secret)
        Padding(
          padding: const EdgeInsets.only(top: 6),
          child: Text('秘密の値（キーなど）を使います', style: ts(context, 12, color: c.amber, height: 1.5)),
        ),
      const SizedBox(height: 8),
      ArceTextField(
        key: const ValueKey('approval-reason'),
        controller: _reason,
        readOnly: _sent,
        style: ts(context, 12),
        decoration: InputDecoration(
          isDense: true,
          hintText: 'やめる理由（任意。モデルに伝えます）',
          hintStyle: ts(context, 12, color: c.faint),
          border: OutlineInputBorder(
            borderRadius: BorderRadius.circular(ArceColors.cardRadius),
            borderSide: BorderSide(color: c.line),
          ),
        ),
      ),
      const SizedBox(height: 4),
    ];
  }

  String _full(Object? value) => value is String ? value : const JsonEncoder.withIndent('  ').convert(value);

  Widget _box(BuildContext context, String text, {double maxHeight = 220}) {
    final c = context.c;
    return Container(
      width: double.infinity,
      constraints: BoxConstraints(maxHeight: maxHeight),
      padding: const EdgeInsets.all(9),
      decoration: BoxDecoration(
        color: c.surface2,
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        border: Border.all(color: c.line),
      ),
      child: SingleChildScrollView(
        child: SelectableText(
          text,
          style: ts(context, 12, height: 1.5, family: 'monospace', color: c.ink),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final call = widget.call;
    final approval = widget.approval;
    final shell = approval != null ? approval.kind == 'command' : call.name == Protocol.runCommandName;
    final lines = widget.tile.title.split('\n');
    final note = approval != null
        ? (approval.reason.trim().isEmpty ? '' : '（${approval.reason.trim()}）')
        : lines.length > 1 && lines[1].startsWith('（') ? lines[1] : '';
    final body = <Widget>[];
    if (approval != null) {
      body.addAll(_commandLineBody(context, approval));
    } else if (shell) {
      final cwd = '${call.arguments['cwd'] ?? '/workspace'}';
      final seconds = call.arguments['timeout_seconds'];
      body
        ..add(_box(context, '\$ ${call.arguments['command'] ?? ''}'))
        ..add(
          Padding(
            padding: const EdgeInsets.only(top: 5),
            child: Text('場所: $cwd${seconds is num ? '・最大 ${seconds.toInt()} 秒' : ''}', style: ts(context, 12, color: c.muted)),
          ),
        );
    } else {
      for (final entry in call.arguments.entries) {
        final value = entry.value;
        final full = _full(value);
        final long = full.length > 240;
        final open = _open.contains(entry.key);
        body.add(
          Padding(
            padding: const EdgeInsets.only(bottom: 7),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  entry.key,
                  style: ts(context, 12, weight: FontWeight.w700, color: c.muted),
                ),
                const SizedBox(height: 2),
                if (open) _box(context, full, maxHeight: 260) else Text(ToolApproval.summarize(value), style: ts(context, 12, height: 1.45, family: long ? 'monospace' : null)),
                if (long)
                  InkWell(
                    onTap: () => setState(() => open ? _open.remove(entry.key) : _open.add(entry.key)),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(vertical: 3),
                      child: Text(
                        open ? '閉じる' : '全文を見る（${full.length} 文字）',
                        style: ts(context, 12, color: c.accent, weight: FontWeight.w600),
                      ),
                    ),
                  ),
              ],
            ),
          ),
        );
      }
      if (call.arguments.isEmpty) body.add(Text('（引数なし）', style: ts(context, 11, color: c.muted)));
    }
    return Container(
      key: const ValueKey('tool-approval'),
      margin: const EdgeInsets.fromLTRB(0, 4, 0, 4),
      padding: const EdgeInsets.all(13),
      decoration: BoxDecoration(
        color: c.surface,
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        border: Border.all(color: c.accent.withValues(alpha: .5)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              ArceIcon(ArceSvg.alert, size: 16, color: c.amber),
              const SizedBox(width: 7),
              Expanded(
                child: Text(shell ? 'このコマンドを実行しますか？' : 'この道具を実行しますか？', style: ts(context, 13, weight: FontWeight.w700)),
              ),
            ],
          ),
          if (!shell || approval != null)
            Padding(
              padding: const EdgeInsets.only(top: 5, bottom: 8),
              child: Text(
                ToolApproval.label(call.name),
                style: ts(context, 12.5, weight: FontWeight.w700, color: c.accent),
              ),
            )
          else
            const SizedBox(height: 8),
          if (note.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: Text(note.substring(1, note.length - 1), style: ts(context, 12, color: c.amber, height: 1.5)),
            ),
          ...body,
          const SizedBox(height: 4),
          Wrap(
            spacing: 7,
            runSpacing: 7,
            children: [
              for (final option in widget.tile.options)
                if (option == ToolApproval.approve)
                  PrimaryButton(label: _answered != null && !CliApprovalChoice.isNo(_answered!) ? '実行しています…' : option, onTap: _sent ? null : () => _answer(option))
                else
                  SoftButton(label: option, onTap: _sent ? null : () => _answer(option)),
            ],
          ),
        ],
      ),
    );
  }
}

class _OptionChip extends StatelessWidget {
  const _OptionChip({required this.label, required this.selected, required this.multi, required this.onTap});
  final String label;
  final bool selected;
  final bool multi;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Material(
      color: selected ? c.selected : c.control,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        side: BorderSide(color: selected ? c.muted : c.controlBorder),
      ),
      child: InkWell(
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 8),
          child: Text(
            multi ? '${selected ? '☑' : '☐'} $label' : label,
            style: ts(context, 12, color: selected ? c.accent : c.ink, weight: selected ? FontWeight.w700 : FontWeight.w500),
          ),
        ),
      ),
    );
  }
}

/// The chat's own place for "not working" messages.
/// Says that the reply is going on and what it is doing: the step, a line more (what the model is
/// thinking about, the search word, the job), the number of requests and tools, and the time that
/// counts every second. When the reply is over it stays as one quiet line with the totals.
class RunStatus extends StatefulWidget {
  const RunStatus({super.key, required this.progress});

  final RunProgress progress;

  @override
  State<RunStatus> createState() => _RunStatusState();
}

class _RunStatusState extends State<RunStatus> {
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    _syncTimer();
  }

  @override
  void didUpdateWidget(RunStatus old) {
    super.didUpdateWidget(old);
    _syncTimer();
  }

  void _syncTimer() {
    if (widget.progress.running && _tick == null) {
      _tick = Timer.periodic(const Duration(seconds: 1), (_) {
        if (mounted) setState(() {});
      });
    } else if (!widget.progress.running && _tick != null) {
      _tick!.cancel();
      _tick = null;
    }
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final p = widget.progress;
    final elapsed = RunProgress.clock(p.elapsedMs(DateTime.now().millisecondsSinceEpoch));
    if (!p.running) {
      if (p.requests == 0) return const SizedBox.shrink();
      return Padding(
        padding: const EdgeInsets.fromLTRB(2, 0, 2, 4),
        child: Text('${p.counts} · 所要 $elapsed', style: ts(context, 12, color: c.faint)),
      );
    }
    final stats = [if (p.round > 1) '${p.round} 回目の返信', p.counts, elapsed].join(' · ');
    return Container(
      key: const ValueKey('run-status'),
      width: double.infinity,
      margin: const EdgeInsets.only(bottom: 6),
      padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 8),
      decoration: BoxDecoration(
        color: c.surface,
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        border: Border.all(color: c.line),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: SizedBox(width: 12, height: 12, child: CircularProgressIndicator(strokeWidth: 1.8, color: c.accent)),
          ),
          const SizedBox(width: 9),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(p.stage.isEmpty ? '準備しています' : p.stage, style: ts(context, 12, weight: FontWeight.w600)),
                if (p.detail.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(top: 2),
                    child: Text(
                      p.detail,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: ts(context, 11, color: c.muted, height: 1.4),
                    ),
                  ),
                Padding(
                  padding: const EdgeInsets.only(top: 3),
                  child: Text(stats, style: ts(context, 12, color: c.faint)),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class NoticeBanner extends StatelessWidget {
  const NoticeBanner({super.key, required this.text, required this.tone, this.action});

  final String text;
  final BannerTone tone;
  final Widget? action;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    // the card of a tool's result with a 1 dp border; a warning or an error has its colour in the border and the text
    final (border, fg) = switch (tone) {
      BannerTone.warning => (c.amber.withValues(alpha: .45), c.amber),
      BannerTone.error => (c.red.withValues(alpha: .45), c.red),
      BannerTone.info => (c.line, c.muted),
    };
    return Container(
      margin: const EdgeInsets.only(top: 6),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(color: c.surface, borderRadius: BorderRadius.circular(ArceColors.cardRadius), border: Border.all(color: border)),
      child: Row(
        children: [
          Expanded(
            child: Text(text, style: ts(context, 13, color: fg, height: 1.65)),
          ),
          ?action,
        ],
      ),
    );
  }
}

enum BannerTone { warning, error, info }

/// The artifacts of one conversation, newest last (used by the chat tabs and Artifacts page).
List<ArtifactItem> artifactsOf(AppController app) => Artifacts.extract(app.chat.state.messages);
