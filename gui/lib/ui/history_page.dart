import 'package:flutter/material.dart';

import '../services/app_controller.dart';
import 'app_scope.dart';
import 'arce_text_field.dart';
import 'history_panel.dart';
import 'shell_parts.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// Every conversation on one page (すべて表示 of the drawer), written like the drawer: the title, 新しい会話, the
/// search field and the rows (the title and the time; 消去 asks before it deletes).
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

  Future<void> _clear(AppController app, String id, String title) async {
    if (!await confirmClearConversation(context, title: title)) return;
    await app.deleteConversation(id);
  }

  @override
  Widget build(BuildContext context) {
    final app = ArceScope.of(context);
    final c = context.c;
    final query = _searchController.text.trim();
    OutlineInputBorder border(Color color) =>
        OutlineInputBorder(borderRadius: BorderRadius.circular(ArceColors.radius), borderSide: BorderSide(color: color));

    return ListenableBuilder(
      listenable: app,
      builder: (context, _) {
        final hits = app.searchConversations(query);
        return SingleChildScrollView(
          padding: const EdgeInsets.fromLTRB(14, 16, 14, 24),
          child: PageColumn(
            child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
              const PageHeading('チャット履歴', ''),
              PrimaryChromeButton(label: '新しい会話', onTap: app.newConversation),
              const SizedBox(height: 12),
              ArceTextField(
                controller: _searchController,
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
                  border: border(c.controlBorder),
                  enabledBorder: border(c.controlBorder),
                  focusedBorder: border(c.focus),
                ),
              ),
              const SizedBox(height: 14),
              if (hits.isEmpty)
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 10),
                  child: Text(
                    query.isNotEmpty ? '「$query」に一致する会話はありません' : '履歴はまだありません',
                    style: ts(context, 13, color: c.faint, height: 1.5),
                  ),
                )
              else
                DecoratedBox(
                  decoration: BoxDecoration(border: Border(top: BorderSide(color: c.divider))),
                  child: Column(children: [
                    for (final hit in hits)
                      HistoryTile(
                        hit: hit,
                        active: hit.meta.id == app.conversationId && app.page == AppPage.chat,
                        running: app.isRunning(hit.meta.id),
                        onTap: () => app.openConversation(hit.meta.id),
                        onClear: () => _clear(app, hit.meta.id, hit.meta.title),
                      ),
                  ]),
                ),
              if (hits.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(top: 14),
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: ChromeButton(
                      label: 'この会話をコピー（Markdown）',
                      onTap: () => app.copyConversationsMarkdown(hits.map((h) => h.meta.id).toList()),
                    ),
                  ),
                ),
            ]),
          ),
        );
      },
    );
  }
}
