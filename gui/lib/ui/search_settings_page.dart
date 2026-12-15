import 'package:flutter/material.dart';

import '../core/search.dart';
import '../services/app_controller.dart';
import '../services/settings.dart';
import 'search_widgets.dart';
import 'settings_kit.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// The 「検索」 page: what all searches share, the order the sources are tried in, the search servers on this
/// device or network, the online APIs, and the summaries that need no key.
class SearchSettings extends StatelessWidget {
  const SearchSettings({super.key, required this.app, required this.rows});

  final AppController app;
  final SettingsRows rows;

  @override
  Widget build(BuildContext context) {
    final s = rows.s;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingsAnchor(
          section: 'search.common',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('共通', info: 'どの検索先にも使う設定です。'),
            SettingsCard(children: [
              rows.number('searchResultCount', '検索結果の件数', s.searchResultCount, const [3, 5, 8, 10, 15], (x, v) => x.copyWith(searchResultCount: v),
                  info: 'Web検索で使う結果の数です。'),
              rows.number('httpTimeoutSeconds', '検索・天気の待ち', s.httpTimeoutSeconds, const [10, 20, 30, 60], (x, v) => x.copyWith(httpTimeoutSeconds: v),
                  unit: ' 秒', info: 'この秒数で通信をあきらめ、次の検索先を試します。', last: true),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'search.order',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('使う順番', info: '上から順に試します。結果が出なかったり失敗したりしたら、次の検索先に進みます。'),
            SearchOrderCard(app: app, settings: s),
          ]),
        ),
        SettingsAnchor(
          section: 'search.local',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('ローカル（自分のサーバー）', info: 'この端末や家のネットワークで動く検索サーバーです（SearXNG など）。検索語が外のサービスに直接渡りません。'),
            SettingsCard(children: [
              rows.text('searxngUrl', 'SearXNG アドレス', s.searxngUrl, 'http://192.168.0.10:8080', (x, v) => x.copyWith(searxngUrl: v),
                  info: '自分の SearXNG のアドレスです。JSON の出力（format=json）を有効にしておきます。', last: true),
            ]),
            const SizedBox(height: 10),
            const SearchApiSection(
              local: true,
              title: 'ほかのサーバー',
              info: 'この端末やネットワークのアドレスを持つ検索先です。SearXNG を何台も使うときや、JSON を返すほかのサーバーに使います。',
              addLabel: 'サーバーを追加',
              preset: 'SearXNG',
            ),
          ]),
        ),
        SettingsAnchor(
          section: 'search.online',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('オンライン API'),
            const SearchApiSection(local: false),
          ]),
        ),
        SettingsAnchor(
          section: 'search.free',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('キー不要'),
            SettingsCard(children: [
              rows.toggle('searchDuckDuckGo', 'DuckDuckGo', s.searchDuckDuckGo, (x, v) => x.copyWith(searchDuckDuckGo: v),
                  info: 'キーなしで使える DuckDuckGo の要約（Instant Answer）です。百科事典のような短い答えだけで、普通の検索結果は返しません。', last: true),
            ]),
          ]),
        ),
      ],
    );
  }
}

/// The sources in the order they are tried, each with buttons to move it up or down.
class SearchOrderCard extends StatelessWidget {
  const SearchOrderCard({super.key, required this.app, required this.settings});

  final AppController app;
  final AppSettings settings;

  @override
  Widget build(BuildContext context) {
    final s = settings;
    final apis = {for (final api in s.searchApis) if (api.enabled) api.id: api};
    final order = SearchOrder.resolve(
      s.searchOrder,
      searxngSet: s.searxngUrl.trim().isNotEmpty,
      apiIds: apis.keys.toList(),
      duckDuckGo: s.searchDuckDuckGo,
    );
    if (order.isEmpty) {
      return ArceCard(
        child: Text('使える検索先がありません。下で SearXNG のアドレスか検索 API を入れてください。', style: ts(context, 11, color: context.c.muted)),
      );
    }
    void move(String id, int by) {
      app.settings.update((x) => x.copyWith(searchOrder: SearchOrder.move(order, id, by)));
    }

    return SettingsCard(children: [
      for (var i = 0; i < order.length; i++)
        SettingRow(
          key: ValueKey('search-order-${order[i]}'),
          title: _name(order[i], apis),
          subtitle: '${i + 1} 番目・${_kind(order[i], apis)}',
          last: i == order.length - 1,
          trailing: Row(mainAxisSize: MainAxisSize.min, children: [
            IconTap(svg: ArceSvg.chevronUp, tooltip: '上へ', onTap: i == 0 ? null : () => move(order[i], -1)),
            IconTap(svg: ArceSvg.chevronDown, tooltip: '下へ', onTap: i == order.length - 1 ? null : () => move(order[i], 1)),
          ]),
        ),
    ]);
  }

  static String _name(String id, Map<String, SearchApiConfig> apis) {
    if (id == SearchOrder.searxng) return 'SearXNG';
    if (id == SearchOrder.duckDuckGo) return 'DuckDuckGo';
    final api = apis[id.substring(SearchOrder.apiPrefix.length)];
    if (api == null) return id;
    return api.name.isEmpty ? api.id : api.name;
  }

  static String _kind(String id, Map<String, SearchApiConfig> apis) {
    if (id == SearchOrder.searxng) return 'ローカル';
    if (id == SearchOrder.duckDuckGo) return 'キー不要の要約';
    final api = apis[id.substring(SearchOrder.apiPrefix.length)];
    return api != null && api.isLocal ? 'ローカル' : 'オンライン API';
  }
}
