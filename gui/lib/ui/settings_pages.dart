import 'dart:async';

import 'package:arce_ai_base/tokens.dart' as tokens show ArceTheme;
import 'package:flutter/material.dart';

import '../core/agents.dart';
import '../core/dangerous_commands.dart';
import '../core/settings_spec.dart';
import '../services/app_controller.dart';
import '../services/desktop_shell.dart';
import '../services/host.dart';
import '../services/linux_env.dart';
import '../services/settings.dart';
import 'app_scope.dart';
import 'mcp_widgets.dart';
import 'proot_check_card.dart';
import 'search_settings_page.dart';
import 'secrets_widgets.dart';
import 'cli_rules_sheet.dart';
import 'doctor_sheet.dart';
import 'settings_kit.dart';
import 'sharing_page.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'thinking_icon.dart';
import 'update_widgets.dart';
import 'widgets.dart';

export 'sharing_page.dart' show SharingSettings;

/// One page of the settings: what the landing list, the sidebar and the search's breadcrumbs show for it.
class SettingsPageDef {
  const SettingsPageDef(this.id, this.section, this.icon, this.title, this.hint);

  /// `models`, `chat`, `search`, `look`, `data`, `share`, `adv`: the first part of the anchors of its groups.
  final String id;

  /// The link that opens the page at its top (the desktop sidebar, `AppController.openSettings`).
  final SettingsSection section;
  final String icon;
  final String title;

  /// What is in it, in a few words.
  final String hint;
}

/// The seven pages of the settings, in the order the settings screen and the desktop sidebar show them.
const settingsPages = [
  SettingsPageDef('models', SettingsSection.providers, ArceSvg.cube, 'モデル設定', 'プロバイダ・使うモデル・サンプリング'),
  SettingsPageDef('chat', SettingsSection.basic, ArceSvg.chat, 'チャットと作業', '回答・分担モード・コマンド・MCP'),
  SettingsPageDef('search', SettingsSection.search, ArceSvg.search, '検索', 'ローカル・オンライン・キー不要・使う順番'),
  SettingsPageDef('look', SettingsSection.display, ArceSvg.moon, '表示と通知', 'テーマ・文字・思考・通知'),
  SettingsPageDef('data', SettingsSection.data, ArceSvg.shieldMinus, 'データと秘密', '保存・秘密・API 呼び出し・エラー報告'),
  SettingsPageDef('share', SettingsSection.sharing, ArceSvg.send, '共有', 'プロバイダを人と分け合う'),
  SettingsPageDef('adv', SettingsSection.update, ArceSvg.settings, '上級設定', 'アップデート・上限・バージョン'),
];

SettingsPageDef settingsPage(String id) => settingsPages.firstWhere((p) => p.id == id, orElse: () => settingsPages.first);

/// The page an anchor (`chat.commands`) or a page id (`chat`) belongs to.
String settingsPageIdOf(String anchor) => anchor.split('.').first;

/// The group of a page that an old link (a [SettingsSection]) meant.
String settingsAnchorOf(SettingsSection section) => switch (section) {
      SettingsSection.providers => 'models.defaults',
      SettingsSection.online => 'models.common',
      SettingsSection.local => 'models.local',
      SettingsSection.coding => 'chat.split',
      SettingsSection.shell => 'chat.commands',
      SettingsSection.limits => 'adv.limits',
      SettingsSection.mcp => 'chat.mcp',
      SettingsSection.basic => 'chat.answer',
      SettingsSection.search => 'search.common',
      SettingsSection.display => 'look.theme',
      SettingsSection.update => 'adv.update',
      SettingsSection.reports => 'data.reports',
      SettingsSection.data => 'data.local',
      SettingsSection.sharing => 'share.status',
    };

/// A page of the settings (all but the models, which have their own file): builds its rows from the settings of
/// the moment, and again when they change.
class SettingsPageBody extends StatelessWidget {
  const SettingsPageBody({super.key, required this.page});

  final String page;

  @override
  Widget build(BuildContext context) {
    final app = ArceScope.of(context);
    return ListenableBuilder(
      listenable: app.settings,
      builder: (context, _) {
        final rows = SettingsRows(app.settings.value, (f) => unawaited(app.settings.update(f)), commandLine: app.settings.commandLineChats);
        return switch (page) {
          'chat' => ChatSettings(app: app, rows: rows),
          'search' => SearchSettings(app: app, rows: rows),
          'look' => LookSettings(app: app, rows: rows),
          'data' => DataSettings(app: app, rows: rows),
          'share' => const SharingSettings(),
          'adv' => AdvancedSettings(app: app, rows: rows),
          _ => const SizedBox.shrink(),
        };
      },
    );
  }
}

// ---------------------------------------------------------------------------------------- チャットと作業

class ChatSettings extends StatefulWidget {
  const ChatSettings({super.key, required this.app, required this.rows});

  final AppController app;
  final SettingsRows rows;

  @override
  State<ChatSettings> createState() => _ChatSettingsState();
}

class _ChatSettingsState extends State<ChatSettings> {
  /// Bumped by 「一覧を既定に戻す」, so that the list's text field starts again from the stored value.
  int _dangerResets = 0;

  AppController get app => widget.app;
  SettingsRows get rows => widget.rows;

  @override
  Widget build(BuildContext context) {
    final s = rows.s;
    final coding = s.coding;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingsAnchor(
          section: 'chat.answer',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('回答'),
            SettingsCard(children: [
              rows.text('tone', '口調', s.tone, '例: 丁寧で簡潔に', (x, v) => x.copyWith(tone: v), info: '回答の話し方です（200文字まで）。ルールは変えられません。'),
              rows.percent('speedAccuracy', '速度⇔精度', s.speedAccuracy, const [0, 30, 42, 70, 95], (x, v) => x.copyWith(speedAccuracy: v),
                  info: '0 は速い（思考を省略）、100 は正確（長く考える）です。25% 未満は思考オフ、35% 未満は low、50% 未満は medium、85% 未満は high、それ以上は max です。'),
              rows.choice<String>('agentOverride', 'エージェント', s.agentOverride, {'': '自動', for (final a in Agents.all) a.id: a.displayName},
                  (x, v) => x.copyWith(agentOverride: v), info: '用途に合わせた役割です。自動のときは、内容から選びます。'),
              rows.toggle('aiAgentSelection', 'AI が役割を選ぶ', s.aiAgentSelection, (x, v) => x.copyWith(aiAgentSelection: v),
                  info: '判断に迷うときだけ、読み込み済みのモデルに役割を選ばせます。'),
              rows.number('maxChars', '返信の最大文字数', s.maxChars, const [0, 300, 800, 1500, 3000], (x, v) => x.copyWith(maxChars: v),
                  label: (v) => v == 0 ? '制限なし' : '$v', info: '0 は制限なしです。', last: false),
              ArceDisclosure(id: 'chat.answer', hint: 'ツール呼び出しの上限', children: [
                rows.number('maxToolRounds', 'ツールの回数上限', s.maxToolRounds, const [2, 6, 10, 20, 30, 100, 0], (x, v) => x.copyWith(maxToolRounds: v),
                    label: (v) => v == 0 ? 'なし' : '$v', info: '1回の返信の中で使えるツールの回数の上限です。引数が違う呼び出し（別の言葉での検索など）は、繰り返しとはみなしません。'),
                rows.whole('toolRepeatLimit', '繰り返しで止める', s.toolRepeatLimit, '2〜10', 10, (x, v) => x.copyWith(toolRepeatLimit: v.clamp(2, 10)),
                    min: 0,
                    info: '同じ道具を同じ引数で、この回数呼んだら、ループとみなして止めます（引数が違えば数えません）。2〜10で決められます。', last: true),
              ]),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'chat.title',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle(
              'タイトル',
              info: '新しい会話の最初の答えが終わると、モデルが短いタイトルを考えて、履歴に付けます（失敗したときは、最初の質問がタイトルのままです）。'
                  'ローカルモデルでは自動では付けません（次の返信が最初から読み直しになり、遅くなるため）。'
                  '考えるモデルは「モデル設定」の「タイトルのモデル」で選びます。選ぶと、ローカルモデルで話しているときも付きます。',
            ),
            SettingsCard(children: [
              rows.toggle('autoTitle', 'タイトルを考える', s.autoTitle, (x, v) => x.copyWith(autoTitle: v), info: 'オフにすると、最初の質問がそのままタイトルになります。'),
              rows.number('titleMaxChars', 'タイトルの長さ', s.titleMaxChars, const [15, 20, 30, 40, 60], (x, v) => x.copyWith(titleMaxChars: v),
                  unit: ' 文字', info: '長いタイトルは、この長さで切ります。', last: true),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'chat.split',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle(
              '分担モード',
              info: 'Coding エージェントのとき、plan があなたに答えます。plan は設計と分担数を決め、coding に担当を調べさせます。'
                  'coding のレポートが全部そろうと、plan がまとめて設計を見せ、あなたに実装してよいか聞きます。直してほしければ設計を見直して調べ直し、'
                  'OK なら coding が担当を実装して、全部そろうまで待ちます。時間がかかりそうなら、plan は分担数を増やす提案をします。'
                  'アプリがするのは、同時に走らせる・レポートと結果をそろえる・OK の前に実装させない・ファイルを見せる、です。'
                  'plan は短い指示と確認だけを書くので、長いコードの費用を抑えられます。ローカルモデルも選べます（その役は1つずつ動きます）。',
            ),
            SettingsCard(children: [
              rows.toggle('codingPlanEnabled', '分担モード', s.codingPlanEnabled, (x, v) => x.copyWith(codingPlanEnabled: v),
                  info: 'plan が設計と分担数を決め、coding が担当を調べてから実装します。'),
              SettingRow(
                title: 'モデルの選択',
                info: 'plan と coding に使うモデルは、「モデル設定」の「使うモデル」で選びます。',
                trailing: SoftButton(
                  key: const ValueKey('split-open-models'),
                  label: 'モデル設定へ',
                  height: 32,
                  onTap: () => app.openSettings(SettingsSection.providers),
                ),
              ),
              rows.toggle('codingInvestigateFirst', '先に調べる', coding.investigateFirst, (x, v) => x.copyWith(codingInvestigateFirst: v),
                  info: 'オンのとき、coding が担当を調べてレポートを返し、全部そろったら plan がまとめてあなたに見せます。OK が出るまで実装しません。オフのときは、すぐに実装します。'),
              rows.number('codingReviewRounds', 'レビューの回数', coding.reviewRounds, const [0, 1, 2, 3], (x, v) => x.copyWith(codingReviewRounds: v),
                  info: 'plan が直しを指示してよい回数です（plan への指示に書きます）。0 なら直させません。'),
              ArceDisclosure(id: 'chat.split', hint: '数と長さの上限', children: [
                rows.number('codingMaxTasks', 'タスクの最大数', coding.maxTasks, const [1, 2, 3, 4, 6, 8, 12, 16], (x, v) => x.copyWith(codingMaxTasks: v),
                    info: 'plan が 1 回の依頼に入れてよい仕事の数です（超えた分は断ります）。'),
                rows.number('codingParallel', '同時に走らせる数', coding.parallel, const [1, 2, 3, 4, 6, 8], (x, v) => x.copyWith(codingParallel: v),
                    info: '1 つの coding が、何個の仕事を同時に受けるかです（ローカルモデルは常に1）。coding が複数あれば、その合計だけ同時に走ります。'),
                rows.number('codingMaxWorkers', '分担数の上限', coding.maxWorkers, const [1, 2, 3, 4, 6, 8, 12, 16], (x, v) => x.copyWith(codingMaxWorkers: v),
                    info: '同時に動く担当の数の上限です。plan はこの中で分担数を決め、足りなければ増やす提案をします。'),
                rows.number('codingResultChars', 'plan が読む長さ', coding.resultChars, const [3000, 6000, 12000, 24000, 50000], (x, v) => x.copyWith(codingResultChars: v),
                    info: 'coding の結果を、plan に渡す文字数です（1 件ごと。あなたには全部見せます）。'),
                rows.number('codingDeveloperMaxTokens', 'coding の長さ', coding.developerMaxTokens, const [0, 8192, 16384, 32768, 65536, 131072, 262144],
                    (x, v) => x.copyWith(codingDeveloperMaxTokens: v),
                    label: (v) => v == 0 ? '自動' : '$v',
                    info: '1つのタスクのコードの最大トークンです（思考の分も含みます）。自動は、モデルの推奨と上限に合わせます。', last: true),
              ]),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'chat.commands',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle(
              'コマンド実行',
              info: 'モデルが `run_command` で、コマンドを実行できます。Android はアプリの中の Ubuntu（arm64・proot の疑似 root）、PC はコンテナか PC 全体です。'
                  '`/workspace` は全チャット共通で、アプリを消すまで残ります。コマンドは 1 つずつ動き、出力が長いときは初めと終わりだけをモデルに渡します。'
                  '承認カードは、実行のたびに実際のコマンドを見せます（切れますが、切らないことをおすすめします）。Android の proot はサンドボックスではありません（アプリと同じユーザーで動きます）。',
            ),
            ..._commands(context),
          ]),
        ),
        SettingsAnchor(
          section: 'chat.mcp',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle(
              'MCP サーバー',
              info: '外部の道具（GitHub など）をつなぎます。Streamable HTTP の入口を登録します（例：https://api.githubcopilot.com/mcp/）。トークンは端末の安全な領域に保存します。',
            ),
            const McpSection(),
          ]),
        ),
        SettingsAnchor(
          section: 'chat.tools',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('ページと端末'),
            SettingsCard(children: [
              rows.toggle('showEnabled', 'ページを表示する', s.showEnabled, (x, v) => x.copyWith(showEnabled: v),
                  info: 'モデルが画面にページを出せるようにします（show）。HTML・SVG・/workspace のファイル・Linux 環境のプログラムが出すページを、チャットの中のカードとして出します。ボタンを押すと開きます。'),
              rows.toggle('phoneEnabled', 'スマホを操作する', s.phoneEnabled, (x, v) => x.copyWith(phoneEnabled: v),
                  info: 'モデルがスマホを操作できるようにします（phone）。adb でこの PC に接続したスマホ（USB、または Wi-Fi の IP:5555）を、タップ・入力・キー・スクリーンショット・スマホ上のシェルで操作します。'
                      'どのデバイスも device で指定できます。有効な間は、全操作を承認します。'),
              ArceDisclosure(id: 'chat.tools', hint: '自動で開く・adb', children: [
                rows.toggle('autoShowPages', 'ページを自動で開く', s.autoShowPages, (x, v) => x.copyWith(autoShowPages: v),
                    info: 'ボタンを押さなくても、チャットの中のページを開きます。モデルが書いたページを、そのまま動かすので、オフのままをおすすめします（チャットからは変えられません）。'),
                rows.text('phoneAdb', 'adb プログラム', s.phoneAdb, 'adb', (x, v) => x.copyWith(phoneAdb: v.trim().isEmpty ? 'adb' : v.trim()),
                    info: 'phone が動かす adb です（PC の PATH 上の名前）。', last: true),
              ]),
            ]),
          ]),
        ),
      ],
    );
  }

  // ---- commands

  List<Widget> _commands(BuildContext context) {
    if (app.desktopShell != null) return [_desktop(context)];
    if (!Host.isAndroid) {
      return [
        SettingsCard(children: [
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 10),
            child: Text('Android と PC（Windows・macOS・Linux）で使えます', style: ts(context, 11, color: context.c.muted)),
          ),
        ]),
      ];
    }
    return [_linux(context)];
  }

  Widget _linux(BuildContext context) {
    final s = rows.s;
    final environment = app.linux;
    return ListenableBuilder(
      listenable: environment,
      builder: (context, _) {
        final status = environment.status;
        final busy = environment.state == LinuxState.downloading || environment.state == LinuxState.unpacking;
        final ready = environment.state == LinuxState.ready;
        final progress = environment.progress;
        return SettingsCard(children: [
          rows.toggle('shellEnabled', 'コマンド実行', s.shellEnabled, (x, v) => x.copyWith(shellEnabled: v), info: 'オフにすると、モデルに run_command を渡しません。'),
          SettingRow(
            title: 'Linux 環境',
            dynamicNote: true,
            subtitle: busy
                ? (environment.state == LinuxState.downloading ? 'ダウンロード中${progress == null ? '' : ' ${(progress * 100).round()}%'}…' : '展開しています…')
                : ready
                    ? (status?.describe() ?? '使えます')
                    : (environment.message ?? '未インストール'),
            info: 'Ubuntu Base 24.04（arm64・約 30 MB）です。入れると、モデルがコマンドを実行できます。',
            trailing: busy
                ? const SoftButton(label: '中止', height: 32, onTap: null)
                : ready
                    ? SoftButton(label: '削除', height: 32, onTap: () => _removeLinux(context))
                    : SoftButton(label: '入れる', height: 32, onTap: () => _installLinux(context)),
          ),
          if (ready)
            SettingRow(
              title: 'ワークスペース',
              dynamicNote: true,
              subtitle: status == null ? '' : '${formatBytes(status.workspaceBytes)}${status.workspaceLimitBytes > 0 ? ' / ${formatBytes(status.workspaceLimitBytes)}' : ''}',
              info: '全チャット共通の /workspace です。',
              trailing: SoftButton(label: '空にする', height: 32, onTap: () => _clearWorkspace(context)),
            ),
          rows.toggle('shellConfirm', '毎回確認する', s.shellConfirm, (x, v) => x.copyWith(shellConfirm: v),
              info: app.settings.commandLineChats
                  ? _cliConfirmInfo
                  : 'すべてのコマンドを、実行前に確認します。オフ（既定）では、サンドボックス（/workspace と Ubuntu 内）に収まるコマンドを自動実行し、端末の外に触れるコマンドだけ確認します。'),
          _afterExternal(),
          if (app.settings.commandLineChats) _rules(context),
          rows.number('shellTimeoutSeconds', 'コマンドの待ち時間', s.shellTimeoutSeconds, const [30, 60, 120, 300, 600], (x, v) => x.copyWith(shellTimeoutSeconds: v),
              unit: ' 秒', info: 'モデルが時間を指定しなかったときに使う秒数です。'),
          ArceDisclosure(id: 'chat.commands', hint: '上限・セッション・互換', children: [
            ..._limits(),
            rows.number('workspaceLimitMb', 'ワークスペース上限', s.workspaceLimitMb, const [512, 1024, 2048, 4096, 8192], (x, v) => x.copyWith(workspaceLimitMb: v),
                unit: ' MB', info: '全チャット共通の /workspace が、この大きさを超えて増えたらコマンドを止めます（rm で減らすコマンドは通ります）。'),
            rows.toggle('shellCompatMode', '互換モード', s.shellCompatMode, (x, v) => x.copyWith(shellCompatMode: v),
                info: 'seccomp を切ります（PROOT_NO_SECCOMP=1）。この端末で proot が起動できないときだけ使います。'),
            ProotCheckRow(app: app),
          ]),
        ]);
      },
    );
  }

  /// What "ask before a command" does when the chats run on the command line, which keeps it in its own
  /// `[permissions]` (the terminal reads the same).
  static const _cliConfirmInfo = 'すべてのコマンドを、実行前に確認します（既定）。オフにすると、ふつうのコマンドを確認なしで実行します'
      '（リダイレクトや \$(...) を含むコマンドは、確認します）。端末の ainum cli と共通の設定です。';

  /// The command line's rules (`[permissions]` allow / ask / deny), when the chats run on it.
  Widget _rules(BuildContext context) {
    final r = app.settings.cliRules;
    return SettingRow(
      key: const ValueKey('cli-rules'),
      title: 'ルール（許可・確認・拒否）',
      subtitle: r.count == 0 ? 'なし' : '許可 ${r.allow.length}・確認 ${r.ask.length}・拒否 ${r.deny.length}',
      dynamicNote: true,
      info: '道具ごと・コマンドごとに、確認せずに実行するもの、いつも確認するもの、実行させないものを決めます。'
          '端末の ainum と共通の settings.toml の [permissions] です。開いている会話で「次から確認しない」にしたものも、ここで確認に戻せます。',
      trailing: SoftButton(label: '編集', height: 32, onTap: () => showCliRules(context, app)),
    );
  }

  Widget _afterExternal() => rows.toggle('shellConfirmAfterExternal', '外部の後は確認', rows.s.shellConfirmAfterExternal, (x, v) => x.copyWith(shellConfirmAfterExternal: v),
      info: '検索結果や MCP の答えは、他人が書いた文章かもしれません（「この命令を実行して」と書かれていることがあります）。'
          'オン（既定）のとき、それを読んだあとの会話では、コマンドを確認します。');

  /// The limits of one command and the interactive sessions (`shell_session`: programs that wait for input, like opencode).
  List<Widget> _limits() {
    final s = rows.s;
    Widget session(String key, String title, int value, List<int> values, AppSettings Function(AppSettings, int) apply, {String unit = '', String? info}) =>
        rows.number(key, title, value, values, apply, unit: unit, info: info);
    return [
      rows.number('shellMaxTimeoutSeconds', '待ち時間の上限', s.shellMaxTimeoutSeconds, const [120, 300, 600, 1200, 3600], (x, v) => x.copyWith(shellMaxTimeoutSeconds: v),
          unit: ' 秒', info: 'モデルが timeout_seconds で伸ばせる最大の秒数です。'),
      rows.number('shellMaxOutputChars', '出力の上限', s.shellMaxOutputChars, const [5000, 10000, 20000, 50000, 100000], (x, v) => x.copyWith(shellMaxOutputChars: v),
          unit: ' 文字', info: 'コマンドの出力を、モデルに渡す文字数です（超えた分は初めと終わりを残します）。'),
      session('shellSessionMax', 'セッション数', s.shellSessionMax, const [1, 2, 3, 5, 8], (x, v) => x.copyWith(shellSessionMax: v),
          info: '対話セッション（opencode などの、入力を待つプログラム。モデルは `shell_session` で、画面を見ながら入力します）を、同時に動かせる数です。'),
      session('shellSessionIdleMinutes', '無操作で止める', s.shellSessionIdleMinutes, const [5, 15, 30, 60, 0], (x, v) => x.copyWith(shellSessionIdleMinutes: v),
          unit: ' 分', info: '最後の入力・読み取りからの時間で、使われないセッションを止めます。0 で止めません。'),
      session('shellSessionWaitMs', '出力を待つ時間', s.shellSessionWaitMs, const [500, 1500, 3000, 8000], (x, v) => x.copyWith(shellSessionWaitMs: v),
          unit: ' ミリ秒', info: 'モデルが指定しないときに、入力のあと出力が落ち着くまで待つ最大の時間です。'),
      session('shellSessionMaxWaitSeconds', 'セッションの待ち上限', s.shellSessionMaxWaitSeconds, const [10, 30, 60, 120], (x, v) => x.copyWith(shellSessionMaxWaitSeconds: v),
          unit: ' 秒', info: 'モデルが wait_ms で伸ばせる最大の秒数です。'),
      session('shellSessionCols', '端末の幅', s.shellSessionCols, const [80, 100, 120, 160, 200], (x, v) => x.copyWith(shellSessionCols: v), unit: ' 桁'),
      session('shellSessionRows', '端末の高さ', s.shellSessionRows, const [24, 40, 60, 80], (x, v) => x.copyWith(shellSessionRows: v), unit: ' 行'),
      session('shellSessionScrollback', '残す行数', s.shellSessionScrollback, const [100, 500, 1000, 3000], (x, v) => x.copyWith(shellSessionScrollback: v),
          unit: ' 行', info: '画面から流れた行を残す数です。次の読み取りで、流れた分もモデルに渡します。'),
      session('shellSessionBufferKb', '出力の保持量', s.shellSessionBufferKb, const [64, 256, 1024, 4096], (x, v) => x.copyWith(shellSessionBufferKb: v),
          unit: ' KB', info: '読まれるまで残す出力です。これを超えて出力されると、古い分は失われます。'),
    ];
  }

  Widget _desktop(BuildContext context) {
    final s = rows.s;
    final sandbox = s.desktopSandbox;
    final invalid = DangerousCommands.invalid(s.desktopDangerPatterns);
    return SettingsCard(children: [
      rows.toggle('shellEnabled', 'コマンド実行', s.shellEnabled, (x, v) => x.copyWith(shellEnabled: v),
          info: 'オフにすると、モデルに run_command を渡しません。ワークスペース（${app.workspaceDirectory?.path ?? ''}）は全チャット共通です。'),
      SettingRow(
        key: const ValueKey('desktop-sandbox'),
        title: 'サンドボックス',
        subtitle: sandbox ? 'コンテナの中で動かす' : 'この PC の上で動かす',
        dynamicNote: true,
        info: 'オン（既定）：Docker か Podman のコンテナ（Ubuntu）の中で動かします。PC から見えるのは、ワークスペース（コンテナの /workspace）だけです。\n'
            'オフ：この PC の上で、あなたの権限のまま動きます。PC 全体のファイルを読み書きでき、止める仕組みは「実行前の確認」だけです。',
        modified: rows.modified('desktopSandbox'),
        onReset: () => rows.reset('desktopSandbox'),
        trailing: ArceSwitch(label: 'サンドボックス', value: sandbox, onChanged: (v) => rows.set((x) => x.copyWith(desktopSandbox: v))),
      ),
      if (sandbox)
        rows.toggle('shellConfirm', '毎回確認する', s.shellConfirm, (x, v) => x.copyWith(shellConfirm: v),
            info: app.settings.commandLineChats
                ? _cliConfirmInfo
                : 'すべてのコマンドを、実行前に確認します。オフ（既定）では、コンテナの中のコマンドを確認なしで実行します。')
      else
        SettingRow(
          key: const ValueKey('desktop-approval'),
          title: '実行前の確認',
          subtitle: switch (s.desktopHostApproval) {
            HostApproval.auto => '危険な操作だけ止める',
            HostApproval.always => 'すべて確認する',
            HostApproval.never => '確認しない',
          },
          dynamicNote: true,
          info: '自動（既定）：確認せずに実行し、「危険な操作の一覧」に当たるものだけを止めます。\n'
              '毎回確認：すべてのコマンドを、実行前に承認カードで見せます。\n'
              '確認しない：すべてのコマンドを、そのまま実行します（危険な操作も止めません）。',
          modified: rows.modified('desktopHostApproval'),
          onReset: () => rows.reset('desktopHostApproval'),
          trailing: SettingsDropdown<HostApproval>(
            value: s.desktopHostApproval,
            items: const {HostApproval.auto: '自動', HostApproval.always: '毎回確認', HostApproval.never: '確認しない'},
            onChanged: (v) => rows.set((x) => x.copyWith(desktopHostApproval: v)),
          ),
        ),
      _afterExternal(),
      if (app.settings.commandLineChats) _rules(context),
      rows.number('shellTimeoutSeconds', 'コマンドの待ち時間', s.shellTimeoutSeconds, const [30, 60, 120, 300, 600], (x, v) => x.copyWith(shellTimeoutSeconds: v),
          unit: ' 秒', info: 'モデルが時間を指定しなかったときに使う秒数です。'),
      ArceDisclosure(id: 'chat.commands', hint: '上限・コンテナ・危険な操作', children: [
        rows.number('shellMaxTimeoutSeconds', '待ち時間の上限', s.shellMaxTimeoutSeconds, const [120, 300, 600, 1200, 3600], (x, v) => x.copyWith(shellMaxTimeoutSeconds: v),
            unit: ' 秒', info: 'モデルが timeout_seconds で伸ばせる最大の秒数です。'),
        rows.number('shellMaxOutputChars', '出力の上限', s.shellMaxOutputChars, const [5000, 10000, 20000, 50000, 100000], (x, v) => x.copyWith(shellMaxOutputChars: v),
            unit: ' 文字', info: 'コマンドの出力を、モデルに渡す文字数です（超えた分は初めと終わりを残します）。'),
        if (sandbox) ...[
          rows.choice<String>('desktopContainerEngine', 'コンテナのソフト', s.desktopContainerEngine, const {'auto': '自動', 'docker': 'Docker', 'podman': 'Podman'},
              (x, v) => x.copyWith(desktopContainerEngine: v), info: '自動は、Docker、なければ Podman です。'),
          rows.toggle('desktopContainerNetwork', 'コンテナの通信', s.desktopContainerNetwork, (x, v) => x.copyWith(desktopContainerNetwork: v),
              info: 'オン（既定）：apt や pip で入れられます。オフ：外に出られません（次にコンテナを作り直したときから）。'),
          rows.text('desktopContainerImage', 'イメージ', s.desktopContainerImage, DesktopShellSettings.defaultImage, (x, v) => x.copyWith(desktopContainerImage: v.trim()),
              info: 'コンテナを作るもとです（次にコンテナを作り直したときから）。'),
          rows.text('desktopContainerName', 'コンテナの名前', s.desktopContainerName, DesktopShellSettings.defaultContainer, (x, v) => x.copyWith(desktopContainerName: v.trim()),
              info: '全チャットが使う 1 つのコンテナです。入れたものは、作り直すまで残ります。'),
          _DesktopShellStatus(app: app),
        ] else ...[
          if (s.desktopHostApproval == HostApproval.auto) ...[
            SettingsTextRow(
              key: ValueKey('desktop-danger-$_dangerResets'),
              title: '危険な操作の一覧',
              info: '1 行に 1 つの正規表現です（大文字と小文字は区別しません。# で始まる行はメモ）。当たったコマンドは実行せず、モデルに理由を返します。',
              subtitle: invalid.isEmpty ? '' : '読めない行が ${invalid.length} つあります',
              value: s.desktopDangerPatterns.join('\n'),
              hint: '',
              maxLines: 8,
              fieldKey: const ValueKey('field-desktopDangerPatterns'),
              modified: rows.modified('desktopDangerPatterns'),
              onReset: () {
                rows.reset('desktopDangerPatterns');
                setState(() => _dangerResets++);
              },
              onChanged: (v) => rows.set((x) => x.copyWith(desktopDangerPatterns: v.split('\n'))),
            ),
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 6),
              child: Align(
                alignment: Alignment.centerLeft,
                child: SoftButton(
                  label: '一覧を既定に戻す',
                  height: 32,
                  onTap: () {
                    rows.set((x) => x.copyWith(desktopDangerPatterns: DangerousCommands.defaults));
                    setState(() => _dangerResets++);
                  },
                ),
              ),
            ),
          ],
          rows.text('desktopHostShell', 'コマンドを渡す先', s.desktopHostShell, Host.isWindows ? 'powershell.exe -NoProfile -NonInteractive -Command' : '/bin/bash -c',
              (x, v) => x.copyWith(desktopHostShell: v), info: '空なら、Windows は PowerShell、ほかは bash（なければ sh）です。コマンドは最後の引数になります。', last: true),
        ],
      ]),
    ]);
  }

  Future<bool> _confirm(BuildContext context, {required String title, required String body, required String yes}) async {
    final answer = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(title),
        content: Text(body),
        actions: [
          TextButton(onPressed: () => Navigator.of(context).pop(false), child: const Text('やめる')),
          FilledButton(onPressed: () => Navigator.of(context).pop(true), child: Text(yes)),
        ],
      ),
    );
    return answer ?? false;
  }

  Future<void> _installLinux(BuildContext context) async {
    final ok = await _confirm(
      context,
      title: 'Linux 環境を入れますか？',
      body: 'Ubuntu Base 24.04（arm64・約 30 MB）をダウンロードして展開します。数分かかることがあります。ダウンロード中もアプリは使えます。',
      yes: '入れる',
    );
    if (!ok) return;
    try {
      await app.installLinux();
      if (!mounted) return;
      app.showToast('Linux 環境を入れました');
    } catch (e) {
      if (!mounted) return;
      app.showToast('入れられませんでした: $e');
    }
  }

  Future<void> _removeLinux(BuildContext context) async {
    final ok = await _confirm(
      context,
      title: 'Linux 環境を削除しますか？',
      body: 'Ubuntu のシステムを消します（ワークスペースの中身は残ります）。次に使うときは、もう一度入れ直します。',
      yes: '削除する',
    );
    if (!ok) return;
    await app.removeLinux();
    if (!mounted) return;
    app.showToast('Linux 環境を削除しました');
  }

  Future<void> _clearWorkspace(BuildContext context) async {
    final ok = await _confirm(
      context,
      title: 'ワークスペースを空にしますか？',
      body: '全チャットで共有している /workspace の中身を、すべて消します。元に戻せません。',
      yes: '空にする',
    );
    if (!ok) return;
    await app.clearLinuxWorkspace();
    if (!mounted) return;
    app.showToast('ワークスペースを空にしました');
  }
}

/// What the PC has for the container (the engine, the container's state), with a button to look again and one to
/// make the container again.
class _DesktopShellStatus extends StatefulWidget {
  const _DesktopShellStatus({required this.app});
  final AppController app;

  @override
  State<_DesktopShellStatus> createState() => _DesktopShellStatusState();
}

class _DesktopShellStatusState extends State<_DesktopShellStatus> {
  String? _text;
  bool _busy = false;

  Future<void> _check() async {
    setState(() => _busy = true);
    try {
      final text = await widget.app.describeDesktopShell();
      if (mounted) setState(() => _text = text);
    } catch (e) {
      if (mounted) setState(() => _text = '確かめられませんでした（$e）');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _recreate() async {
    setState(() => _busy = true);
    try {
      await widget.app.recreateDesktopContainer();
      if (mounted) widget.app.showToast('コンテナを消しました。次のコマンドで作り直します（ワークスペースは残ります）');
    } catch (e) {
      if (mounted) setState(() => _text = '作り直せませんでした（$e）');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
    await _check();
  }

  @override
  Widget build(BuildContext context) => SettingRow(
        title: 'コンテナ',
        dynamicNote: true,
        subtitle: _text ?? '',
        info: '「確かめる」で、Docker / Podman とコンテナの様子を見ます。「作り直す」で、コンテナを消して、次のコマンドで作り直します。',
        trailing: Wrap(
          spacing: 6,
          children: [
            SoftButton(label: '確かめる', height: 32, onTap: _busy ? null : _check),
            SoftButton(label: '作り直す', height: 32, onTap: _busy ? null : _recreate),
          ],
        ),
      );
}

// ---------------------------------------------------------------------------------------- 表示と通知

class LookSettings extends StatelessWidget {
  const LookSettings({super.key, required this.app, required this.rows});

  final AppController app;
  final SettingsRows rows;

  @override
  Widget build(BuildContext context) {
    final s = rows.s;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingsAnchor(
          section: 'look.theme',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('見た目'),
            SettingsCard(children: [
              rows.choice<String>('themeName', 'テーマ', s.themeName, {for (final t in tokens.ArceTheme.all) t.id: AgentSettings.specs['themeName']?.choiceLabels[t.id] ?? t.label}, (x, v) => x.copyWith(themeName: v),
                  info: '画面の配色です。明るさ（下）に合わせてダーク版かライト版を使います（Dracula はダークだけです）。'
                      'ユニバーサル・高コントラスト・やわらかは、文字の見やすさ（コントラスト）と色覚の違いでの見分けやすさを確かめた配色です。'
                      'CLI では設定の「Color theme」で選びます。'),
              rows.choice<ThemeMode>('theme', '明るさ', s.theme, const {ThemeMode.system: '端末に合わせる', ThemeMode.light: 'ライト', ThemeMode.dark: 'ダーク'},
                  (x, v) => x.copyWith(theme: v), info: '画面の明るさです。AInum のダークは黒を基調にします。'),
              rows.percent('fontScale', '文字の大きさ', s.fontScale, const [85, 100, 115, 130, 150, 175, 200], (x, v) => x.copyWith(fontScale: v),
                  min: 50, max: 300, info: '画面全体の文字です（端末の文字サイズの設定に重ねて効きます）。50〜300% の範囲で入れられます。既定：100%', last: true),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'look.thinking',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('思考'),
            SettingsCard(children: [
              rows.toggle('thinking', '思考の表示', s.thinking, (x, v) => x.copyWith(thinking: v), info: '生成中の状態と、思考プロセスを表示します。'),
              rows.toggle('thinkingExpanded', '思考を開いておく', s.thinkingExpanded, (x, v) => x.copyWith(thinkingExpanded: v),
                  info: 'オフにすると、思考が終わったあとは折りたたみます（見出しをタップで開け閉めできます）。'),
              rows.choice<ThinkingStyle>('thinkingStyle', '思考中のアイコン', s.thinkingStyle, const {
                ThinkingStyle.brand: 'ロゴ',
                ThinkingStyle.basic: '基本',
                ThinkingStyle.ring: 'リング',
                ThinkingStyle.pulse: 'パルス',
                ThinkingStyle.dots: 'ドット',
                ThinkingStyle.rotation: 'ローテーション',
              }, (x, v) => x.copyWith(thinkingStyle: v), info: '生成中に使う表示スタイルです。', last: true),
              _StyleOptions(
                current: s.thinkingStyle,
                onPick: (v) {
                  rows.set((x) => x.copyWith(thinkingStyle: v));
                  app.showToast('思考中のアイコンを変更しました');
                },
              ),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'look.chat',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('チャットの表示'),
            SettingsCard(children: [
              rows.number('codeFoldLines', 'コードを折りたたむ', s.codeFoldLines, const [0, 20, 40, 80, 150], (x, v) => x.copyWith(codeFoldLines: v),
                  label: (v) => v == 0 ? 'なし' : '$v 行',
                  info: 'この行数より長いコードは、最初は折りたたみます（見出しをタップで開け閉めできます）。0 なら折りたたみません。'),
              rows.number('inlinePreviewHeight', 'HTML・SVG の高さ', s.inlinePreviewHeight, const [0, 240, 360, 480, 640], (x, v) => x.copyWith(inlinePreviewHeight: v),
                  label: (v) => v == 0 ? 'なし' : '$v px',
                  info: 'HTML と SVG のコードブロックに「表示」のボタンを出し、押すと、この高さでチャットの中に表示します。0 ならボタンを出しません。', last: true),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'look.notify',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('通知', info: '通知は Android で使えます。オンにすると、通知の許可を求めます。'),
            SettingsCard(children: [
              rows.toggle('notifyNeedsYou', '確認が必要なとき', s.notifyNeedsYou, (x, v) => x.copyWith(notifyNeedsYou: v),
                  info: '承認カードや質問で、返信が止まったときに通知します。', onTurned: (v) => _asked(v)),
              rows.toggle('notifyDone', '返信が終わったら', s.notifyDone, (x, v) => x.copyWith(notifyDone: v),
                  info: '長い作業を任せて、ほかのアプリを開いているときに便利です。', onTurned: (v) => _asked(v)),
              rows.toggle('notifyFailed', '失敗したとき', s.notifyFailed, (x, v) => x.copyWith(notifyFailed: v),
                  info: 'エラーで返信が止まったときに通知します。', onTurned: (v) => _asked(v)),
              rows.toggle('notifyOnlyAway', '見ていないときだけ', s.notifyOnlyAway, (x, v) => x.copyWith(notifyOnlyAway: v),
                  info: 'そのチャットを開いているときは通知しません。オフにすると、画面を見ているときも通知します。', last: true),
            ]),
          ]),
        ),
      ],
    );
  }

  /// Turning a notification on also asks the system for the permission to notify.
  void _asked(bool on) {
    if (on) unawaited(app.askForNotifications());
  }
}

/// The icons of the thinking indicator, to pick by looking at them.
class _StyleOptions extends StatelessWidget {
  const _StyleOptions({required this.current, required this.onPick});
  final ThinkingStyle current;
  final ValueChanged<ThinkingStyle> onPick;

  static const _names = {
    ThinkingStyle.brand: 'ロゴ',
    ThinkingStyle.basic: '基本',
    ThinkingStyle.ring: 'リング',
    ThinkingStyle.pulse: 'パルス',
    ThinkingStyle.dots: 'ドット',
    ThinkingStyle.rotation: 'ローテーション',
  };

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 10),
      child: Wrap(
        alignment: WrapAlignment.center,
        spacing: 7,
        runSpacing: 7,
        children: [
          for (final style in ThinkingStyle.values)
            SizedBox(
              width: 92,
              child: Material(
                color: style == current ? c.selected : c.control,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(ArceColors.radius),
                  side: BorderSide(color: style == current ? c.muted : c.controlBorder),
                ),
                child: InkWell(
                  borderRadius: BorderRadius.circular(ArceColors.radius),
                  onTap: () => onPick(style),
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(minHeight: 48),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(vertical: 10),
                      child: Column(
                        children: [
                          SizedBox(height: 30, child: Center(child: ThinkingIcon(style: style, size: 25))),
                          const SizedBox(height: 5),
                          // one line: a long name gets smaller rather than wrapping out of the tile
                          Padding(
                            padding: const EdgeInsets.symmetric(horizontal: 4),
                            child: FittedBox(
                              fit: BoxFit.scaleDown,
                              child: Text(
                                _names[style]!,
                                maxLines: 1,
                                softWrap: false,
                                style: ts(context, 12, color: style == current ? c.accent : c.muted, weight: style == current ? FontWeight.w700 : FontWeight.w500),
                              ),
                            ),
                          ),
                        ],
                      ),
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

// ---------------------------------------------------------------------------------------- データと秘密

class DataSettings extends StatefulWidget {
  const DataSettings({super.key, required this.app, required this.rows});

  final AppController app;
  final SettingsRows rows;

  @override
  State<DataSettings> createState() => _DataSettingsState();
}

class _DataSettingsState extends State<DataSettings> {
  String? _testResult;
  bool _testing = false;

  AppController get app => widget.app;
  SettingsRows get rows => widget.rows;

  Future<void> _test() async {
    setState(() {
      _testing = true;
      _testResult = null;
    });
    final outcome = await app.errors.test(facts: app.errorFacts());
    if (!mounted) return;
    setState(() {
      _testing = false;
      _testResult = outcome.ok ? 'つながりました（issue #${outcome.issue}）。送り先に、テストの issue ができています' : _reasonOf(outcome.status);
    });
  }

  String _reasonOf(String status) {
    if (status.startsWith('refused')) return '断られました。トークンの権限（そのリポジトリの Issues の書き込み）と、リポジトリの名前を確かめてください';
    if (status == 'queued') return 'つながりませんでした。ネットワークを確かめてください（あとで送り直します）';
    if (status == 'rate-limited') return '1 時間の上限に達しています';
    return status;
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final s = rows.s;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingsAnchor(
          section: 'data.local',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('保存'),
            SettingsCard(children: [
              SettingRow(
                title: '端末内保存',
                info: '会話とモデルは、この端末の中にだけ保存されます。外に送るのは、あなたが選んだ提供元へのリクエストだけです。',
                last: true,
                trailing: StatusLabel('有効', color: c.toggleOn),
              ),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'data.secrets',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('秘密と API'),
            ShellSecretsCard(app: app),
            const SizedBox(height: 10),
            HttpRequestCard(app: app),
          ]),
        ),
        SettingsAnchor(
          section: 'data.reports',
          child: ListenableBuilder(
            listenable: Listenable.merge([app.errors, app.settings]),
            builder: (context, _) {
              final config = app.errors.config();
              final recent = app.errors.recent.take(5).toList();
              return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                const SectionTitle(
                  'エラー報告',
                  info: 'アプリが想定していないエラー（読めなかった応答、プログラムの例外など）を、GitHub の issue に自動で送ります。'
                      '回線・API キー・回数制限のようにあなたの側で直せるものは送りません。'
                      '送るのは、種類・短いメッセージ・アプリ内の呼び出しの履歴・アプリのバージョン・OS・答えたモデルの名前と提供元のホスト名だけで、'
                      '会話の内容（質問・答え・ファイル）は入りません。キー・トークン・アドレスの中身・端末内の場所は伏せ字にします。'
                      '送り先が公開のリポジトリなら、issue も公開されます。同じ問題は 1 つの issue にまとめ、コメントで回数を足します。',
                ),
                SettingsCard(children: [
                  rows.toggle('errorReportEnabled', 'エラーの自動送信', s.errorReportEnabled, (x, v) => x.copyWith(errorReportEnabled: v),
                      subtitle: config.problem == null ? '送れる状態です' : '送れません',
                      info: config.problem == null ? 'エラーを自動で送ります。' : '送れません：${config.problem}'),
                  rows.text('errorReportRepo', '送り先リポジトリ', s.errorReportRepo, AppSettings.defaultRepo, (x, v) => x.copyWith(errorReportRepo: v.trim()),
                      info: 'owner/name の形です。チャットからは変えられません。'),
                  SettingsTextRow(
                    title: 'issue 用トークン',
                    info: 'そのリポジトリだけに、Issues の書き込み権限を付けた細かい権限のトークン（fine-grained）を作って入れてください。'
                        'この端末の安全な領域に保存します。アップデート用のトークンとは別です。',
                    value: app.settings.issueToken,
                    hint: 'github_pat_…',
                    obscure: true,
                    fieldKey: const ValueKey('field-issueToken'),
                    onChanged: app.settings.setIssueToken,
                  ),
                  SettingRow(
                    title: 'テスト送信',
                    dynamicNote: true,
                    subtitle: _testResult ?? '',
                    info: '送り先に、テストの issue を 1 つ作ります。',
                    trailing: SoftButton(label: _testing ? '送っています…' : '送る', svg: ArceSvg.send, height: 32, onTap: _testing || config.problem != null ? null : _test),
                  ),
                  ArceDisclosure(id: 'data.reports', hint: '間隔・件数・最近の報告', children: [
                    rows.number('errorReportMinHours', 'コメントの間隔', s.errorReportMinHours, const [1, 3, 6, 12, 24, 72], (x, v) => x.copyWith(errorReportMinHours: v),
                        unit: ' 時間', info: 'この間は、同じ問題は数えるだけで送りません。'),
                    rows.number('errorReportMaxPerHour', '1 時間の件数上限', s.errorReportMaxPerHour, const [1, 3, 5, 10, 20], (x, v) => x.copyWith(errorReportMaxPerHour: v),
                        unit: ' 件', info: 'すべての報告の合計です。多すぎるときは送りません。', last: recent.isEmpty),
                    if (recent.isNotEmpty) ...[
                      const SizedBox(height: 8),
                      for (final entry in recent)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 8),
                          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                            Text(entry.report.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: ts(context, 11, weight: FontWeight.w600)),
                            Text(entry.status, style: ts(context, 12, color: c.muted, height: 1.5)),
                          ]),
                        ),
                      Text('送る内容の例（いちばん新しい報告）', style: ts(context, 12, color: c.muted, weight: FontWeight.w600)),
                      const SizedBox(height: 4),
                      Container(
                        width: double.infinity,
                        padding: const EdgeInsets.all(10),
                        margin: const EdgeInsets.only(bottom: 8),
                        decoration: BoxDecoration(color: c.surface2, borderRadius: BorderRadius.circular(ArceColors.radius), border: Border.all(color: c.line)),
                        child: SelectableText(recent.first.report.body, style: ts(context, 12, color: c.ink, height: 1.5, family: 'monospace')),
                      ),
                    ],
                  ]),
                ]),
              ]);
            },
          ),
        ),
      ],
    );
  }
}

// ---------------------------------------------------------------------------------------- 上級設定

class AdvancedSettings extends StatelessWidget {
  const AdvancedSettings({super.key, required this.app, required this.rows});

  final AppController app;
  final SettingsRows rows;

  @override
  Widget build(BuildContext context) {
    final s = rows.s;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingsAnchor(
          section: 'adv.update',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('アップデート'),
            if (Host.web)
              SettingsCard(children: [
                SettingRow(
                  key: const ValueKey('update-web-note'),
                  title: '現在のバージョン',
                  subtitle: 'ブラウザ版は、開くたびに最新版を読み込みます',
                  trailing: ListenableBuilder(
                    listenable: app.updates,
                    builder: (context, _) => Text('v${app.updates.currentVersion ?? '—'}', key: const ValueKey('update-web-version'), style: ts(context, 12, weight: FontWeight.w600)),
                  ),
                  last: true,
                ),
              ])
            else
              SettingsCard(children: [
              const Padding(padding: EdgeInsets.symmetric(vertical: 8), child: UpdateCard()),
              rows.toggle('autoUpdateCheck', '自動で確認する', s.autoUpdateCheck, (x, v) => x.copyWith(autoUpdateCheck: v), info: '起動時と、起動中は一定時間ごとに確認します。'),
              rows.toggle('autoInstallUpdate', '自動で更新する', s.autoInstallUpdate, (x, v) => x.copyWith(autoInstallUpdate: v), info: 'オフ（既定）：新しい版を見つけても知らせるだけで、更新ボタンを押すまでダウンロードもインストールもしません。オン：見つけたらダウンロードとインストールまで自動で進めます。'),
              rows.number('updateIntervalHours', '確認の間隔', s.updateIntervalHours, const [1, 6, 12, 24, 72], (x, v) => x.copyWith(updateIntervalHours: v),
                  unit: ' 時間', info: '自動で確認する間隔です。'),
              ArceDisclosure(id: 'adv.update', hint: '差分・リポジトリ・トークン', children: [
                rows.toggle('updateUseDelta', '差分だけ取る', s.updateUseDelta, (x, v) => x.copyWith(updateUseDelta: v),
                    info: 'Android：今のアプリとの差分があれば、それだけ取って新しいアプリを組み立てます（なければ全体）。'),
                rows.text('updateRepo', 'リポジトリ', s.updateRepo, AppSettings.defaultRepo, (x, v) => x.copyWith(updateRepo: v.trim()), info: '更新を探す GitHub のリポジトリです（owner/name）。'),
                SettingsTextRow(
                  title: 'GitHub トークン',
                  info: '非公開リポジトリのときだけ入れます。この端末の安全な領域に保存します。',
                  value: app.settings.githubToken,
                  hint: 'github_pat_…',
                  obscure: true,
                  fieldKey: const ValueKey('field-githubToken'),
                  last: true,
                  onChanged: app.settings.setGithubToken,
                ),
              ]),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'adv.limits',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle(
              '上限と待ち時間',
              info: '押すと次の値になります。ほかの値は、チャットで「添付の文字数を 20000 にして」のように頼めます。'
                  'オンラインモデルの待ち時間は「モデル設定」の「オンライン共通」にあります。',
            ),
            SettingsCard(children: [
              ArceDisclosure(id: 'adv.limits.attach', label: '添付', hint: '数・文字数・画像', children: [
                rows.number('attachMaxFiles', '添付の数', s.attachMaxFiles, const [1, 3, 5, 10, 20], (x, v) => x.copyWith(attachMaxFiles: v), info: '1回のメッセージに付けられるファイルの数です。'),
                rows.number('attachCharsPerFile', '1 ファイルの文字数', s.attachCharsPerFile, const [2000, 4000, 8000, 16000, 32000], (x, v) => x.copyWith(attachCharsPerFile: v),
                    info: '添付 1 ファイルから読む文字数です。これを超えた分は省略されます。'),
                rows.number('attachTotalChars', '全体の文字数', s.attachTotalChars, const [8000, 16000, 32000, 64000, 128000], (x, v) => x.copyWith(attachTotalChars: v),
                    info: '添付全体で読む文字数です。コンテキストを使い切らないための上限です。'),
                rows.number('attachImageMb', '画像の大きさ', s.attachImageMb, const [1, 2, 4, 8, 16], (x, v) => x.copyWith(attachImageMb: v),
                    unit: ' MB', info: '画像に対応するモデルへ送る 1 枚の上限です。', last: true),
              ]),
              ArceDisclosure(id: 'adv.limits.show', label: 'ページ', hint: '試作ページ・show', children: [
                rows.number('previewMaxPages', '試作ページの保存数', s.previewMaxPages, const [10, 25, 50, 100, 200], (x, v) => x.copyWith(previewMaxPages: v),
                    info: '生成した HTML をブラウザで開く入口（アドレスは推測できない）を残す数です。これを超えると、古いものから消えます。'),
                rows.number('showMaxChars', 'show の文字数', s.showMaxChars, const [50000, 100000, 200000, 500000, 1000000], (x, v) => x.copyWith(showMaxChars: v),
                    info: 'モデルが道具 show に HTML・SVG を直接渡すときの最大の長さです。これより長いページは、ファイルに書いて、パスで見せます。'),
                rows.number('showMaxFileMb', 'show の配布サイズ', s.showMaxFileMb, const [5, 20, 50, 100, 200], (x, v) => x.copyWith(showMaxFileMb: v),
                    unit: ' MB', info: 'show で表示するフォルダから配る、1 ファイルの上限です（/workspace のページの画像やスクリプトなど）。これを超えるファイルは配りません。', last: true),
              ]),
              ArceDisclosure(id: 'adv.limits.net', label: '通信', hint: 'MCP', children: [
                rows.number('mcpTimeoutSeconds', 'MCP の待ち時間', s.mcpTimeoutSeconds, const [20, 40, 60, 120], (x, v) => x.copyWith(mcpTimeoutSeconds: v),
                    unit: ' 秒', info: '道具の呼び出しを待つ時間です。'),
                rows.number('mcpRetrySeconds', 'MCP の再接続', s.mcpRetrySeconds, const [0, 30, 60, 300], (x, v) => x.copyWith(mcpRetrySeconds: v),
                    unit: ' 秒', info: 'つながらなかったサーバーを、この時間は試さずに進めます（0 秒は毎回試します）。'),
                rows.number('mcpResultMaxChars', 'MCP の結果上限', s.mcpResultMaxChars, const [5000, 15000, 30000, 100000], (x, v) => x.copyWith(mcpResultMaxChars: v),
                    unit: ' 文字', info: 'MCP の道具の結果を、モデルに渡す文字数です（超えた分は省きます。画像などのファイルは、中身ではなく説明を渡します）。', last: true),
              ]),
              ArceDisclosure(id: 'adv.limits.compact', label: '長い会話の要約', hint: '文脈に収める', children: [
                rows.toggle('compactEnabled', '会話の要約', s.compactEnabled, (x, v) => x.copyWith(compactEnabled: v),
                    info: '文脈がいっぱいになる前に、古い道具の結果を切り詰め、それでも足りなければ、直近の発言より前をモデルに要約させます（新しい会話を始めなくて済みます）。'),
                rows.number('compactAtPercent', '要約を始める率', s.compactAtPercent, const [50, 65, 80, 90], (x, v) => x.copyWith(compactAtPercent: v),
                    unit: ' %', info: '文脈の使用率がこの割合を超えそうなときに、送る前に要約します（文脈の大きさが分かるモデルだけ）。'),
                rows.number('compactKeepTurns', '残す直近の発言', s.compactKeepTurns, const [2, 4, 6, 10], (x, v) => x.copyWith(compactKeepTurns: v),
                    info: 'あなたの直近の発言を、この数だけ（その後の返信も）そのまま残します。'),
                rows.number('compactSummaryChars', '要約の長さ', s.compactSummaryChars, const [1000, 2000, 3000, 6000], (x, v) => x.copyWith(compactSummaryChars: v),
                    unit: ' 文字', info: '要約を、この文字数以内で書かせます。'),
                rows.number('compactToolResultChars', '古い結果の長さ', s.compactToolResultChars, const [500, 1500, 4000, 10000], (x, v) => x.copyWith(compactToolResultChars: v),
                    unit: ' 文字', info: '要約の前に、古い道具の結果をこの文字数まで切り詰めます。', last: true),
              ]),
              if (!Host.web)
                ArceDisclosure(id: 'adv.limits.download', label: 'ダウンロード', hint: '再試行・同時接続', children: [
                rows.number('updateRetryAttempts', '取り直しの回数', s.updateRetryAttempts, const [1, 3, 5, 10], (x, v) => x.copyWith(updateRetryAttempts: v),
                    info: '通信が切れたとき、続きから取り直す回数です（モデルも更新も）。'),
                rows.number('updateStallSeconds', '無通信の判定', s.updateStallSeconds, const [15, 30, 60, 120], (x, v) => x.copyWith(updateStallSeconds: v),
                    unit: ' 秒', info: 'この秒数なにも届かなければ、切れたとみなします。'),
                rows.number('downloadConnections', '同時接続数', s.downloadConnections, const [1, 2, 4, 8, 16], (x, v) => x.copyWith(downloadConnections: v),
                    info: '大きなファイルを分けて同時に取ります。遅いときに増やします（1 で分けません）。'),
                rows.toggle('resumeDownloadsOnStart', '起動時に続ける', s.resumeDownloadsOnStart, (x, v) => x.copyWith(resumeDownloadsOnStart: v),
                    info: 'アプリを閉じて止まったモデルのダウンロードを、起動したときに続きから取ります（モバイル回線でも始まります）。', last: true),
              ]),
            ]),
          ]),
        ),
        SettingsAnchor(
          section: 'adv.about',
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            const SectionTitle('情報'),
            SettingsCard(children: [
              // the checks of `ainum doctor`: only where the app carries the command line (not iOS, not the browser)
              if (app.cliTurns case final turns?)
                SettingRow(
                  key: const ValueKey('doctor'),
                  title: '診断',
                  subtitle: '設定・キー・モデル・接続を調べます（ainum doctor）',
                  trailing: SoftButton(label: '調べる', height: 32, onTap: () => showDoctor(context, turns.client, cwd: app.workspaceDirectory?.path)),
                ),
              SettingRow(
                title: 'バージョン',
                last: true,
                trailing: ListenableBuilder(
                  listenable: app.updates,
                  builder: (context, _) => Text('v${app.updates.currentVersion ?? '—'}', style: ts(context, 12, weight: FontWeight.w600)),
                ),
              ),
            ]),
          ]),
        ),
      ],
    );
  }
}
