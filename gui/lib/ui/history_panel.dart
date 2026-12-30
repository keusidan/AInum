import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';

import '../services/app_controller.dart';
import '../services/conversation_search.dart';
import 'arce_text_field.dart';
import 'shell_parts.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// A search box and the conversations below it: every conversation while the box is empty, the ones that
/// match in their title or in a message while something is typed. It is the body of the history drawer.
///
/// A row is the title and the time. With [withClear] a long press (a right click with a mouse) on a row shows
/// 消去, which asks before it deletes the conversation.
class HistoryPanel extends StatefulWidget {
  const HistoryPanel({super.key, required this.app, this.onOpen, this.withClear = false});

  final AppController app;

  /// Called after a conversation was opened (the drawer closes itself with it).
  final VoidCallback? onOpen;

  /// Whether a long press on a row offers 消去 (the history drawer always does).
  final bool withClear;

  @override
  State<HistoryPanel> createState() => _HistoryPanelState();
}

class _HistoryPanelState extends State<HistoryPanel> {
  final _controller = TextEditingController();

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  void _open(ConversationHit hit) {
    widget.app.openConversation(hit.meta.id);
    widget.onOpen?.call();
  }

  Future<void> _clear(ConversationHit hit) async {
    if (!await confirmClearConversation(context, title: hit.meta.title)) return;
    await widget.app.deleteConversation(hit.meta.id);
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return ListenableBuilder(
      listenable: widget.app,
      builder: (context, _) {
        final query = _controller.text.trim();
        final shown = widget.app.searchConversations(query);

        final field = Padding(
          padding: const EdgeInsets.fromLTRB(16, 0, 16, 14),
          child: ArceTextField(
            key: const ValueKey('history-search'),
            controller: _controller,
            onChanged: (_) => setState(() {}),
            textInputAction: TextInputAction.search,
            style: ts(context, 14),
            decoration: InputDecoration(
              isDense: true,
              hintText: '履歴を検索',
              hintStyle: ts(context, 14, color: c.muted),
              filled: true,
              fillColor: c.field,
              contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 13),
              constraints: BoxConstraints(minHeight: context.touch(44)),
              suffixIcon: query.isEmpty
                  ? null
                  : IconTap(svg: ArceSvg.close, size: 15, tooltip: '検索をクリア', color: c.muted, onTap: () => setState(_controller.clear)),
              border: OutlineInputBorder(borderRadius: BorderRadius.circular(ArceColors.radius), borderSide: BorderSide(color: c.controlBorder)),
              enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(ArceColors.radius), borderSide: BorderSide(color: c.controlBorder)),
              focusedBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(ArceColors.radius), borderSide: BorderSide(color: c.focus)),
            ),
          ),
        );

        final Widget list = shown.isEmpty
            ? Align(
                alignment: Alignment.topLeft,
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(16, 14, 16, 10),
                  child: Text(
                    query.isEmpty ? '履歴はまだありません' : '「$query」に一致する会話はありません',
                    style: ts(context, 13, color: c.faint, height: 1.5),
                  ),
                ),
              )
            : ListView(
                children: [
                  for (final hit in shown)
                    HistoryTile(
                      hit: hit,
                      active: hit.meta.id == widget.app.conversationId && widget.app.page == AppPage.chat,
                      running: widget.app.isRunning(hit.meta.id),
                      onTap: () => _open(hit),
                      onClear: widget.withClear ? () => _clear(hit) : null,
                    ),
                ],
              );
        return Column(children: [
          field,
          Expanded(child: DecoratedBox(decoration: BoxDecoration(border: Border(top: BorderSide(color: c.divider))), child: list)),
        ]);
      },
    );
  }
}

/// One conversation of the list: its title and its time (and the matching line when searching). The one that
/// is open is lit. With [onClear], a long press (a right click with a mouse) shows a small menu with 消去 where
/// the finger or the pointer is; the row itself carries no delete button.
class HistoryTile extends StatelessWidget {
  const HistoryTile({super.key, required this.hit, required this.onTap, this.onClear, this.active = false, this.running = false});

  final ConversationHit hit;
  final VoidCallback onTap;

  /// 消去 of this row's long-press menu, when it has one.
  final VoidCallback? onClear;
  final bool active;

  /// The conversation is being answered now (maybe in the background).
  final bool running;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final snippet = hit.snippet;
    return Container(
      decoration: BoxDecoration(color: active ? c.selected : null, border: Border(bottom: BorderSide(color: c.divider))),
      child: Row(crossAxisAlignment: CrossAxisAlignment.center, children: [
        Expanded(
          child: Semantics(
            customSemanticsActions: onClear == null ? null : {const CustomSemanticsAction(label: '消去'): onClear!},
            child: InkWell(
              key: ValueKey('history-row-${hit.meta.id}'),
              onTap: onTap,
              onLongPress: onClear == null ? null : () => _menu(context, null),
              onSecondaryTapUp: onClear == null ? null : (d) => _menu(context, d.globalPosition),
              child: Padding(
                padding: const EdgeInsets.fromLTRB(16, 12, 16, 12),
                child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                  Row(crossAxisAlignment: CrossAxisAlignment.baseline, textBaseline: TextBaseline.alphabetic, children: [
                    Expanded(
                      child: Text(
                        hit.meta.title,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: ts(context, 14, weight: active ? FontWeight.w600 : FontWeight.w400, color: active ? c.ink : c.ink.withValues(alpha: .88), height: 1.5),
                      ),
                    ),
                    const SizedBox(width: 10),
                    if (running) ...[
                      Text('生成中', style: ts(context, 11, color: c.accent, weight: FontWeight.w600)),
                      const SizedBox(width: 8),
                    ],
                    Text(formatDate(hit.meta.updatedAt), style: ts(context, 11, color: active ? c.muted : c.faint)),
                  ]),
                  if (snippet != null) ...[
                    const SizedBox(height: 3),
                    HighlightedSnippet(snippet, color: c.muted, highlight: c.accent),
                  ],
                ]),
              ),
            ),
          ),
        ),
      ]),
    );
  }

  /// The long-press menu: 消去 at [at] (a right click), or at the middle of the row (a long press).
  Future<void> _menu(BuildContext context, Offset? at) async {
    final c = context.c;
    final box = context.findRenderObject()! as RenderBox;
    final overlay = Overlay.of(context).context.findRenderObject()! as RenderBox;
    final point = overlay.globalToLocal(at ?? box.localToGlobal(box.size.center(Offset.zero)));
    final picked = await showMenu<bool>(
      context: context,
      position: RelativeRect.fromRect(point & const Size(1, 1), Offset.zero & overlay.size),
      items: [
        PopupMenuItem<bool>(
          key: ValueKey('history-clear-${hit.meta.id}'),
          value: true,
          child: Text('消去', style: ts(context, 14, weight: FontWeight.w700, color: c.red)),
        ),
      ],
    );
    if (picked == true) onClear?.call();
  }
}

/// A search snippet whose matched part is written between `[` and `]`; the brackets are not shown.
class HighlightedSnippet extends StatelessWidget {
  const HighlightedSnippet(this.text, {super.key, required this.color, required this.highlight});

  final String text;
  final Color color;
  final Color highlight;

  /// The text split into plain and matched parts, in order.
  static List<(String, bool)> parts(String text) {
    final out = <(String, bool)>[];
    var cursor = 0;
    for (final m in RegExp(r'\[(.*?)\]', dotAll: true).allMatches(text)) {
      if (m.start > cursor) out.add((text.substring(cursor, m.start), false));
      out.add((m.group(1)!, true));
      cursor = m.end;
    }
    if (cursor < text.length) out.add((text.substring(cursor), false));
    return out;
  }

  @override
  Widget build(BuildContext context) {
    final base = ts(context, 11, color: color, height: 1.45);
    return Text.rich(
      TextSpan(children: [
        for (final (part, matched) in parts(text.replaceAll('\n', ' ')))
          TextSpan(
            text: part,
            style: matched ? base.copyWith(color: highlight, fontWeight: FontWeight.w700) : base,
          ),
      ]),
      maxLines: 2,
      overflow: TextOverflow.ellipsis,
    );
  }
}
