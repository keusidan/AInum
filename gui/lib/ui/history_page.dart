import 'package:flutter/material.dart';

import '../services/app_controller.dart';
import '../services/conversation_search.dart';
import 'app_scope.dart';
import 'arce_text_field.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// A page showing conversation history with search functionality.
class HistoryPage extends StatefulWidget {
  const HistoryPage({super.key});

  @override
  State<HistoryPage> createState() => _HistoryPageState();
}

class _HistoryPageState extends State<HistoryPage> {
  final _searchController = TextEditingController();

  @override
  void dispose() {
    _searchController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final app = ArceScope.of(context);
    final c = context.c;
    final query = _searchController.text.trim();

    return ListenableBuilder(
      listenable: app,
      builder: (context, _) {
        final hits = app.searchConversations(query);
        final isSearching = query.isNotEmpty;

        return SingleChildScrollView(
          padding: const EdgeInsets.fromLTRB(14, 16, 14, 24),
          child: PageColumn(
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              // Search field
              Padding(
                padding: const EdgeInsets.fromLTRB(14, 8, 14, 4),
                child: ArceTextField(
                  controller: _searchController,
                  onChanged: (_) => setState(() {}),
                  textInputAction: TextInputAction.search,
                  style: ts(context, 12, color: c.ink),
                  decoration: InputDecoration(
                    isDense: true,
                    hintText: '履歴を検索',
                    hintStyle: ts(context, 12, color: c.muted),
                    filled: true,
                    fillColor: c.surface2,
                    prefixIcon: Padding(
                      padding: const EdgeInsets.all(12),
                      child: ArceIcon(ArceSvg.search, size: 18, color: c.muted),
                    ),
                    suffixIcon: query.isEmpty
                        ? null
                        : IconTap(
                            svg: ArceSvg.close,
                            size: 15,
                            tooltip: '検索をクリア',
                            color: c.muted,
                            onTap: () {
                              _searchController.clear();
                              setState(() {});
                            },
                          ),
                    border: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(ArceColors.cardRadius),
                      borderSide: BorderSide.none,
                    ),
                  ),
                ),
              ),
              const PageHeading('チャット履歴', ''),
              if (hits.isEmpty)
                Padding(
                  padding: const EdgeInsets.fromLTRB(14, 8, 14, 4),
                  child: Text(
                    isSearching ? '「$query」に一致する会話はありません' : '履歴がありません',
                    style: ts(context, 14, color: c.muted),
                  ),
                ),
              if (hits.isNotEmpty)
                for (final hit in hits)
                  _HistoryTile(
                    hit: hit,
                    active: hit.meta.id == app.conversationId && app.page == AppPage.chat,
                    query: query,
                    onTap: () => app.openConversation(hit.meta.id),
                    onDelete: () => app.deleteConversation(hit.meta.id),
                  ),
              const SizedBox(height: 4),
              Wrap(
                children: [
                  if (hits.isNotEmpty)
                    TextButton(
                      onPressed: () => app.copyConversationsMarkdown(hits.map((h) => h.meta.id).toList()),
                      child: const Text('この会話をコピー（Markdown）'),
                    ),
                  const SizedBox(width: 10),
                  ElevatedButton.icon(
                    onPressed: () => app.newConversation(),
                    icon: const ArceIcon(ArceSvg.plus, size: 18),
                    label: const Text('新しい会話'),
                  ),
                ],
              ),
            ]),
          ),
        );
      },
    );
  }
}

/// A single conversation tile in the history list.
class _HistoryTile extends StatelessWidget {
  const _HistoryTile({
    required this.hit,
    required this.active,
    required this.query,
    required this.onTap,
    required this.onDelete,
  });

  final ConversationHit hit;
  final bool active;
  final String query;
  final VoidCallback onTap;
  final VoidCallback onDelete;

  @override
  Widget build(BuildContext context) {
    final app = ArceScope.of(context);
    final c = context.c;
    final meta = hit.meta;
    final isRunning = app.isRunning(meta.id);
    final snippet = hit.snippet;
    final date = formatDate(meta.updatedAt);
    final subtitle = '${isRunning ? '生成中 · ' : ''}$date · ${meta.messageCount}メッセージ';

    return ListTile(
      selected: active,
      selectedTileColor: c.surface2,
      leading: CircleAvatar(
        backgroundColor: c.surface2,
        child: ArceIcon(ArceSvg.chat, size: 20, color: c.muted),
      ),
      title: _HighlightedText(
        text: meta.title,
        query: query,
        style: ts(context, 11, weight: FontWeight.w700, color: c.ink),
        highlightColor: c.accent,
      ),
      subtitle: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            subtitle,
            style: ts(context, 9, color: isRunning ? c.accent : c.muted),
          ),
          if (snippet != null && snippet.isNotEmpty && query.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(top: 2),
              child: _HighlightedText(
                text: snippet,
                query: query,
                style: ts(context, 10, color: c.muted),
                highlightColor: c.accent,
                maxLines: 2,
              ),
            ),
        ],
      ),
      onTap: onTap,
      trailing: IconTap(
        svg: ArceSvg.close,
        size: 16,
        tooltip: '削除',
        onTap: onDelete,
      ),
    );
  }
}

/// Highlights [query] matches in [text].
class _HighlightedText extends StatelessWidget {
  const _HighlightedText({
    required this.text,
    required this.query,
    required this.style,
    required this.highlightColor,
    this.maxLines = 1,
  });

  final String text;
  final String query;
  final TextStyle style;
  final Color highlightColor;
  final int maxLines;

  @override
  Widget build(BuildContext context) {
    if (query.isEmpty) {
      return Text(text, maxLines: maxLines, overflow: TextOverflow.ellipsis, style: style);
    }
    final lower = text.toLowerCase();
    final q = query.toLowerCase();
    final spans = <InlineSpan>[];
    int start = 0;
    while (true) {
      final index = lower.indexOf(q, start);
      if (index < 0) {
        spans.add(TextSpan(text: text.substring(start)));
        break;
      }
      if (index > start) {
        spans.add(TextSpan(text: text.substring(start, index)));
      }
      spans.add(TextSpan(
        text: text.substring(index, index + q.length),
        style: style.copyWith(color: highlightColor, fontWeight: FontWeight.w700),
      ));
      start = index + q.length;
    }
    return RichText(
      maxLines: maxLines,
      overflow: TextOverflow.ellipsis,
      text: TextSpan(style: style, children: spans),
    );
  }
}
