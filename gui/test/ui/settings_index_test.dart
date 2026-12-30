import 'dart:io';

import 'package:arce_ai/core/settings_search.dart';
import 'package:arce_ai/core/settings_spec.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai/ui/settings_index.dart';
import 'package:arce_ai/ui/settings_pages.dart' show settingsPages;
import 'package:flutter_test/flutter_test.dart';

/// The text of every file of the UI, as one string: what the screen can say is in it.
String uiSource() => [
      for (final file in Directory('lib/ui').listSync().whereType<File>())
        if (file.path.endsWith('.dart')) file.readAsStringSync(),
    ].join('\n');

void main() {
  final rows = [for (final e in settingsIndex) if (!e.isGroup) e];
  final groups = [for (final e in settingsIndex) if (e.isGroup) e];

  group('the pages', () {
    test('every page of the settings screen has one entry, and there is no other', () {
      expect([for (final g in groups) g.sectionId]..sort(), [for (final p in settingsPages) p.id]..sort());
      expect(groups.map((g) => g.sectionId).toSet(), hasLength(groups.length));
      for (final g in groups) {
        expect(g.title, settingsPageTitles[g.sectionId]);
        expect(g.settingKey, isNull);
      }
    });

    test('the index says the same page names and hints as the settings list', () {
      expect(settingsPageTitles.keys.toSet(), {for (final p in settingsPages) p.id});
      for (final page in settingsPages) {
        expect(page.title, settingsPageTitles[page.id], reason: page.id);
        expect(groups.firstWhere((g) => g.sectionId == page.id).subtitle, page.hint, reason: page.id);
      }
    });

    test('every page has rows of its own', () {
      for (final page in settingsPages) {
        expect(rows.where((e) => e.sectionId.split('.').first == page.id), isNotEmpty, reason: page.id);
      }
    });

    test('every entry says a page or a group of a page that exists', () {
      for (final e in settingsIndex) {
        if (e.isGroup) {
          expect(settingsPageTitles, contains(e.sectionId), reason: e.title);
        } else {
          expect(settingsAnchorTitles, contains(e.sectionId), reason: '${e.title}: ${e.sectionId}');
        }
      }
      for (final anchor in settingsAnchorTitles.keys) {
        expect(settingsPageTitles, contains(anchor.split('.').first), reason: anchor);
      }
    });

    test('SET-027 the title of a page finds the page, first', () {
      for (final page in settingsPages) {
        final hits = SettingsSearch.search(settingsIndex, page.title);
        expect(hits, isNotEmpty, reason: page.title);
        expect(hits.first.entry.isGroup, isTrue, reason: '${page.title}: the page is the first hit');
        expect(hits.first.entry.sectionId, page.id, reason: page.title);
      }
    });

    test('SET-017 a hit says where it is: the page and the group', () {
      expect(settingsBreadcrumb('chat.commands'), 'チャットと作業 › コマンド実行');
      expect(settingsBreadcrumb('share.status'), '共有', reason: 'a group that is the page says it once');
      expect(settingsBreadcrumb('models'), 'モデル設定');
      for (final anchor in settingsAnchorTitles.keys) {
        expect(settingsBreadcrumb(anchor), startsWith(settingsPageTitle(anchor)));
      }
    });

    test('a row inside a 詳細 says which one, so that the search can open it', () {
      final entry = rows.firstWhere((e) => e.title == 'top_k');
      expect(settingsDisclosureOf(entry), 'models.local');
      expect(settingsDisclosureOf(rows.firstWhere((e) => e.title == '口調')), isNull, reason: 'a row that is always visible has none');
    });

    test('the search results are short: no entry carries a long note (the notes are behind the (i))', () {
      for (final e in settingsIndex) {
        expect(e.subtitle.length, lessThanOrEqualTo(28), reason: '${e.sectionId}: ${e.title}');
      }
    });
  });

  group('the rows', () {
    test('no row twice in one group', () {
      final seen = <String>{};
      for (final e in rows) {
        expect(seen.add('${e.sectionId}|${e.title}'), isTrue, reason: '${e.sectionId}: ${e.title}');
      }
    });

    test('every row has a title and some keywords', () {
      for (final e in rows) {
        expect(e.title.trim(), isNotEmpty);
        expect(e.title, e.title.trim(), reason: e.title);
        expect(e.keywords, isNotEmpty, reason: '${e.sectionId}: ${e.title} has no synonym');
      }
    });

    test('the key a row names exists in the settings, and no setting has two rows', () {
      final json = const AppSettings().toJson();
      final keys = <String>[];
      for (final e in settingsIndex) {
        final key = e.settingKey;
        if (key == null) continue;
        expect(json.containsKey(key), isTrue, reason: '${e.title}: $key is not an AppSettings key');
        keys.add(key);
      }
      expect(keys.toSet(), hasLength(keys.length), reason: 'a setting is edited in one place');
    });

    // Settings the chat can change that have no row in the settings screen of their own.
    const noRow = {
      // the 「検索」 button under the chat input is its switch; the settings screen has no row for it
      'searchEnabled',
      // the batch size is only for the chat to change; the screen has no row for it
      'batchSize',
    };

    test('every setting the chat can change has a row, or is in the list of those that have none', () {
      final covered = {for (final e in settingsIndex) if (e.settingKey != null) e.settingKey!};
      final missing = [for (final key in AgentSettings.specs.keys) if (!covered.contains(key) && !noRow.contains(key)) key];
      expect(missing, isEmpty, reason: 'rows are missing for: $missing');
    });

    test('the list of settings without a row is kept honest: each is a setting the chat can change, and has really no row', () {
      final covered = {for (final e in settingsIndex) if (e.settingKey != null) e.settingKey!};
      for (final key in noRow) {
        expect(AgentSettings.isEditable(key), isTrue, reason: key);
        expect(covered, isNot(contains(key)), reason: '$key has a row now: take it out of the list');
      }
    });

    test('the blocked settings that have a row of their own are marked: the chat cannot change them, the screen can', () {
      for (final e in rows) {
        final key = e.settingKey;
        if (key != null && AgentSettings.blocked.contains(key)) {
          expect(AgentSettings.isEditable(key), isFalse, reason: key);
        }
      }
      // and the other way: a key that the chat can change is never in the blocked list
      for (final key in AgentSettings.specs.keys) {
        expect(AgentSettings.blocked, isNot(contains(key)));
      }
    });
  });

  group('what the screen says', () {
    final source = uiSource();

    test('every title is a text of the UI (the index is copied from the screen, not made up)', () {
      for (final e in settingsIndex) {
        expect(source.contains(e.title), isTrue, reason: '${e.sectionId}: "${e.title}" is not in lib/ui');
      }
    });

    test('every note starts as a text of the UI does', () {
      for (final e in settingsIndex) {
        if (e.subtitle.isEmpty) continue;
        final head = e.subtitle.length <= 10 ? e.subtitle : e.subtitle.substring(0, 10);
        expect(source.contains(head), isTrue, reason: '${e.sectionId}: the note of "${e.title}" starts with "$head", which is not in lib/ui');
      }
    });
  });

  group('what people type', () {
    List<SettingsHit> find(String query) => SettingsSearch.search(settingsIndex, query);
    Set<String> sections(String query) => {for (final h in find(query)) h.entry.sectionId};
    Set<String?> keys(String query) => {for (final h in find(query)) h.entry.settingKey};

    test('SET-029 通知 finds the page that has them, and then the four notification settings', () {
      final hits = find('通知');
      expect(hits.first.entry.isGroup, isTrue);
      expect(hits.first.entry.sectionId, 'look');
      expect(hits.skip(1).take(4).map((h) => h.entry.settingKey).toSet(), {'notifyNeedsYou', 'notifyDone', 'notifyFailed', 'notifyOnlyAway'});
    });

    test('SET-016 トークン, token and とーくん find the token rows of every group that has one', () {
      for (final query in ['トークン', 'token', 'とーくん', 'ＴＯＫＥＮ']) {
        expect(sections(query), containsAll(['chat.mcp', 'adv.update', 'data.reports', 'models.provider', 'data.secrets']), reason: query);
      }
    });

    test('temperature finds the online and the local one, and 温度 too', () {
      expect(keys('temperature'), containsAll(['onlineTemperature', 'localTemperature']));
      expect(keys('温度'), containsAll(['onlineTemperature', 'localTemperature']));
      expect(keys('ｔｅｍｐｅｒａｔｕｒｅ'), containsAll(['onlineTemperature', 'localTemperature']));
    });

    test('top_p, top-p and top p', () {
      expect(keys('top_p'), containsAll(['onlineTopP', 'localTopP']));
      expect(keys('top-p'), containsAll(['onlineTopP', 'localTopP']));
    });

    test('タイムアウト and timeout find the timeouts of the limits, the shell and the MCP servers', () {
      for (final query in ['タイムアウト', 'timeout']) {
        expect(keys(query), containsAll(['httpTimeoutSeconds', 'mcpTimeoutSeconds', 'providerTimeoutSeconds', 'shellTimeoutSeconds']), reason: query);
      }
    });

    test('キャッシュ and cache find the KV cache rows', () {
      for (final query in ['キャッシュ', 'cache']) {
        expect(keys(query), containsAll(['kvCache', 'kvSnapshotEnabled']), reason: query);
      }
    });

    test('要約 and 圧縮 find the compaction settings', () {
      for (final query in ['要約', '圧縮']) {
        expect(keys(query), containsAll(['compactEnabled', 'compactAtPercent', 'compactKeepTurns', 'compactSummaryChars', 'compactToolResultChars']), reason: query);
      }
    });

    test('秘密 and 環境変数 find the secrets for commands', () {
      expect(find('秘密').take(2).map((h) => h.entry.title).toSet(), {'秘密を追加', '秘密'}, reason: 'the two rows with it as their title come first');
      expect(keys('秘密'), contains('shellSecrets'));
      expect(keys('環境変数'), contains('shellSecrets'));
    });

    test('the tools people name find the Linux environment', () {
      for (final query in ['opencode', 'agy', 'antigravity', 'proot', 'ubuntu']) {
        expect(sections(query), contains('chat.commands'), reason: query);
      }
    });

    test('通知 does not find the update settings, and a word nobody wrote finds nothing', () {
      expect(sections('通知'), isNot(contains('adv.update')));
      expect(find('ほげふがぴよ'), isEmpty);
      expect(find(''), isEmpty);
    });

    test('SET-028 two words narrow the search', () {
      final both = keys('mcp タイムアウト');
      expect(both, contains('mcpTimeoutSeconds'));
      expect(both, isNot(contains('httpTimeoutSeconds')));
    });
  });
}
