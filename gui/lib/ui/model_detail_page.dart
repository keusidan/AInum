import 'dart:async';

import 'package:flutter/material.dart';

import '../ai/fallback.dart';
import '../ai/model_availability.dart' show ModelMarks;
import '../ai/model_tree.dart';
import '../ai/provider_config.dart';
import '../services/app_controller.dart';
import 'model_tree_view.dart';
import 'settings_kit.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// [ModelDetailBody] on a page of its own (opened from the thinking sheet), for the places that have no settings page
/// around them.
class ModelDetailPage extends StatelessWidget {
  const ModelDetailPage({super.key, required this.app});

  final AppController app;

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      backgroundColor: context.c.bg,
      appBar: AppBar(title: Text('モデルの詳細', style: ts(context, 15, weight: FontWeight.w700))),
      body: SafeArea(
        child: ListView(padding: const EdgeInsets.fromLTRB(16, 4, 16, 24), children: [ModelDetailBody(app: app)]),
      ),
    );
  }
}

/// The model lists, the models used last, which models a key can use, the fallback rules (what to use when a model
/// cannot be used), and the check of a request against the model's context before it is sent. These are the many
/// settings behind the 詳細 of 「オンライン共通」 in the models page.
class ModelDetailBody extends StatefulWidget {
  const ModelDetailBody({super.key, required this.app});

  final AppController app;

  @override
  State<ModelDetailBody> createState() => _ModelDetailBodyState();
}

class _ModelDetailBodyState extends State<ModelDetailBody> {
  /// What the last action of a provider (reading its list) answered.
  final _notes = <String, String>{};
  String? _mcpNote;
  bool _mcpBusy = false;

  AppController get app => widget.app;

  /// "3 時間前" and the like, for the age of a model list.
  static String ago(int? at, {int? now}) {
    if (at == null) return '未取得';
    final minutes = (((now ?? DateTime.now().millisecondsSinceEpoch) - at) / 60000).floor();
    if (minutes < 1) return 'たった今';
    if (minutes < 60) return '$minutes 分前';
    if (minutes < 60 * 24) return '${minutes ~/ 60} 時間前';
    return '${minutes ~/ (60 * 24)} 日前';
  }

  /// A rule's model reference in words: `*`, `provider|*`, `provider|model`, `provider|`.
  String refLabel(String ref) {
    if (ref == '*') return 'すべてのモデル';
    final parsed = FallbackRule.parseRef(ref);
    if (parsed == null) return ref;
    final (providerId, model) = parsed;
    final provider = app.providers.byId(providerId);
    final name = provider == null ? providerId : (provider.label.isEmpty ? provider.id : provider.label);
    if (model == '*') return '$name のすべてのモデル';
    if (model.isEmpty) return '$name の最初のモデル';
    return '$name · ${app.providers.modelNameOf(providerId, model)}';
  }

  Future<void> _read(ProviderConfig config) async {
    setState(() => _notes[config.id] = '読み込んでいます…');
    final message = await app.refreshModelList(config.id);
    if (mounted) setState(() => _notes[config.id] = message);
  }

  Future<void> _probeMcp() async {
    final servers = [for (final s in app.settings.value.mcpServers) if (s.enabled) s];
    if (servers.isEmpty) {
      setState(() => _mcpNote = '有効な MCP サーバーがありません');
      return;
    }
    setState(() {
      _mcpBusy = true;
      _mcpNote = '調べています…';
    });
    final lines = <String>[];
    for (final server in servers) {
      lines.add('${server.name}: ${await app.probeMcp(server.id)}');
      if (mounted) setState(() => _mcpNote = lines.join('\n\n'));
    }
    if (mounted) setState(() => _mcpBusy = false);
  }

  Future<void> _editRule(FallbackRule? existing) async {
    final rule = await showModalBottomSheet<FallbackRule>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      builder: (context) => _RuleEditor(app: app, existing: existing, label: refLabel),
    );
    if (rule == null) return;
    final rules = [...app.providers.fallbackRules];
    final at = existing == null ? -1 : rules.indexWhere((r) => identical(r, existing) || r.toJson().toString() == existing.toJson().toString());
    if (at >= 0) {
      rules[at] = rule;
    } else {
      rules.add(rule);
    }
    await app.providers.setFallbackRules(rules);
  }

  Future<void> _deleteRule(FallbackRule rule) async {
    final rules = [
      for (final r in app.providers.fallbackRules)
        if (r.toJson().toString() != rule.toJson().toString()) r,
    ];
    await app.providers.setFallbackRules(rules);
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: Listenable.merge([app, app.settings, app.providers, app.availability]),
      builder: (context, _) {
        final s = app.settings.value;
        final rows = SettingsRows(s, (f) => unawaited(app.settings.update(f)));
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ..._lists(context, rows),
            ..._recent(context, rows),
            ..._availability(context, rows),
            ..._fallback(context, rows),
            ..._tokens(context, rows),
          ],
        );
      },
    );
  }

  // ---- model lists ----

  List<Widget> _lists(BuildContext context, SettingsRows rows) {
    final c = context.c;
    final s = rows.s;
    final providers = app.providers.providers;
    return [
      const SectionTitle(
        'モデル一覧',
        info: '提供元の /models から、使えるモデルの一覧を読み込みます。プロバイダを保存したときと、一覧が古くなったときに、'
            'アプリが自動で読み込みます。読み込んだ一覧は設定には足さず、選んだモデルだけが「設定済み」になります。',
      ),
      rows.toggle('modelListAutoFetch', '自動で取得する', s.modelListAutoFetch, (x, v) => x.copyWith(modelListAutoFetch: v),
          info: 'オフにすると、「更新」を押したときだけ読み込みます。既定：オン'),
      rows.number('modelListRefreshHours', '取り直す間隔', s.modelListRefreshHours, const [1, 6, 12, 24, 72, 168], (x, v) => x.copyWith(modelListRefreshHours: v),
          unit: ' 時間', info: '一覧がこの時間より古いとき、起動したときに読み直します。', last: providers.isEmpty),
      for (var i = 0; i < providers.length; i++) _providerRow(context, c, providers[i], last: i == providers.length - 1),
    ];
  }

  Widget _providerRow(BuildContext context, ArceColors c, ProviderConfig config, {required bool last}) {
    final reading = app.isReadingModelList(config.id);
    final note = _notes[config.id];
    return SettingsRowFrame(
      title: config.label.isEmpty ? config.id : config.label,
      last: last,
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Row(children: [
          Expanded(
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              Text(config.label.isEmpty ? config.id : config.label, style: ts(context, 12, weight: FontWeight.w600)),
              Text(
                '${config.catalog.length} 件 · 取得 ${ago(config.catalogAt)} · 設定済み ${config.models.length} 件',
                style: ts(context, 12, color: c.muted),
              ),
            ]),
          ),
          SoftButton(label: reading ? '読み込み中…' : '今すぐ', height: 32, onTap: reading ? null : () => _read(config)),
          const SizedBox(width: 10),
          ArceSwitch(
            label: '${config.label.isEmpty ? config.id : config.label} の一覧を自動で取得',
            value: config.autoFetchModels,
            onChanged: (v) => unawaited(app.providers.save(config.copyWith(autoFetchModels: v))),
          ),
        ]),
        if (note != null) Padding(padding: const EdgeInsets.only(bottom: 4), child: Text(note, style: ts(context, 12, color: c.muted, height: 1.5))),
      ]),
    );
  }

  // ---- recently used ----

  List<Widget> _recent(BuildContext context, SettingsRows rows) {
    final c = context.c;
    final recent = app.providers.recentRefs;
    return [
      const SectionTitle('最近使った'),
      rows.number('recentModelCount', '覚える数', rows.s.recentModelCount, const [0, 4, 8, 12, 20, 30], (x, v) => x.copyWith(recentModelCount: v),
          info: 'モデルの一覧と、分担モードの選択画面の先頭に、最近使った順で出します。0 でなしです。', last: recent.isEmpty),
      if (recent.isNotEmpty) ...[
        for (final ref in recent)
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 3),
            child: Text('· ${refLabel(ref)}', style: ts(context, 11, color: c.ink)),
          ),
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 8),
          child: Align(
            alignment: Alignment.centerLeft,
            child: SoftButton(label: '履歴を消す', height: 32, onTap: () => unawaited(app.providers.clearRecent())),
          ),
        ),
      ],
    ];
  }

  // ---- which models this key can use ----

  List<Widget> _availability(BuildContext context, SettingsRows rows) {
    final s = rows.s;
    return [
      const SectionTitle(
        '使えるか',
        info: '提供元のモデル一覧は、そのサービスが持っているモデルです。いまのキー（たとえば Gemini の無料枠）で使えるとは限りません。'
            '使えないモデルは、いま設定しているモデルだけを調べます（答えるモデル・分担モードのモデル・タイトル用のモデル）。'
            'まず、そのキーで読めるモデル一覧（Gemini なら models.list）を取り、一覧にないモデルや、チャットに対応していないモデルに印を付けます（問い合わせも回数も使いません）。'
            '一覧にあっても、無料枠などで使えないことがあります。それは、短い問い合わせも送るか、実際に送って「このキーでは使えない」と返ったときに、印が付きます。'
            '印は灰色の表示と理由で出て、最後に並びます。覚えているのは、使える・使えないとその理由、調べた時刻だけです（キーも、やり取りの内容も保存しません）。',
      ),
      rows.toggle('hideUnusableModels', '使えないものを隠す', s.hideUnusableModels, (x, v) => x.copyWith(hideUnusableModels: v),
          info: 'オフ（既定）では、使えないと分かったモデルを灰色にして最後に並べます。使っているモデルは、隠れません。'),
      rows.toggle('autoCheckSelectedModel', '選んだときに確かめる', s.autoCheckSelectedModel, (x, v) => x.copyWith(autoCheckSelectedModel: v),
          info: '答えるモデルを変えたとき、そのモデル 1 つを確かめます（モデル一覧で判断します。印が新しければ確かめません）。使えないときは、そう知らせます。'),
      rows.toggle('modelCheckAsksToo', '短い問い合わせも送る', s.modelCheckAsksToo, (x, v) => x.copyWith(modelCheckAsksToo: v),
          info: 'オフ（既定）では、モデル一覧だけで判断します（回数を使いません）。オンにすると、無料枠で使えないモデルまで分かります（確かめるたびに、回数を 1 回ずつ使います）。'),
      rows.toggle('markBlockedModels', '送信で分かったら印', s.markBlockedModels, (x, v) => x.copyWith(markBlockedModels: v),
          info: '「このキー（プラン）では使えない」という答えが返ったモデルに、印を付けます。'),
      rows.number('modelAvailabilityTrustDays', '印を信じる日数', s.modelAvailabilityTrustDays, const [1, 3, 7, 14, 30, 90], (x, v) => x.copyWith(modelAvailabilityTrustDays: v),
          unit: ' 日', info: 'この日数が過ぎた印は外します（プランは変わるため）。'),
      rows.number('modelProbeConcurrency', '確かめる同時数', s.modelProbeConcurrency, const [1, 2, 3, 5, 8], (x, v) => x.copyWith(modelProbeConcurrency: v),
          info: '「設定中のモデルを確かめる」が、同時に問い合わせるモデルの数です。'),
      rows.number('modelProbeTimeoutSeconds', '確かめる待ち時間', s.modelProbeTimeoutSeconds, const [10, 20, 30, 60, 120], (x, v) => x.copyWith(modelProbeTimeoutSeconds: v),
          unit: ' 秒', info: '1 つのモデルの返事を待つ時間です。過ぎたら一時的な失敗として扱い、印は付けません。'),
      SettingRow(
        title: '印をすべて消す',
        subtitle: '${app.availability.length} 件',
        dynamicNote: true,
        info: '覚えている「使える・使えない」を、すべて忘れます。',
        last: true,
        trailing: SoftButton(label: '消す', height: 32, onTap: app.availability.length == 0 ? null : () => unawaited(app.availability.clear())),
      ),
    ];
  }

  // ---- fallback ----

  List<Widget> _fallback(BuildContext context, SettingsRows rows) {
    final c = context.c;
    final rules = app.providers.fallbackRules;
    return [
      const SectionTitle(
        '切り替え',
        info: '使っているモデルが 403・429・5xx などで答えられないとき、決めておいた別のモデルに自動で切り替えます（フォールバック）。'
            '例: OrcaRouter の無料モデルが使えなければ、DeepInfra の DeepSeek を使う。'
            '返信を書き始めたあとの失敗では切り替えません（途中まで書いたモデルのままにします）。'
            '切り替えると、会話の内容は切り替え先の提供元にも送られます。そのためルールはこの画面だけで決め、チャットからは変えられません。',
      ),
      rows.toggle('fallbackEnabled', 'フォールバックを使う', rows.s.fallbackEnabled, (x, v) => x.copyWith(fallbackEnabled: v),
          info: 'オフにすると、ルールは残したまま、切り替えません。', last: rules.isEmpty),
      for (var i = 0; i < rules.length; i++)
        SettingsRowFrame(
          title: refLabel(rules[i].from),
          child: Row(children: [
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text(refLabel(rules[i].from), style: ts(context, 12, weight: FontWeight.w700)),
                for (var t = 0; t < rules[i].targets.length; t++) Text('${t + 1}. ${refLabel(rules[i].targets[t])}', style: ts(context, 12, color: c.muted)),
                Text(
                  rules[i].statuses.isEmpty ? '切り替える失敗: 既定' : '切り替える失敗: ${(rules[i].statuses.toList()..sort()).join('・')} と 5xx・接続の失敗',
                  style: ts(context, 11, color: c.faint),
                ),
              ]),
            ),
            IconTap(svg: ArceSvg.pencil, size: 15, tooltip: '編集', onTap: () => _editRule(rules[i])),
            IconTap(svg: ArceSvg.close, size: 15, tooltip: '削除', onTap: () => _deleteRule(rules[i])),
          ]),
        ),
      Padding(
        padding: const EdgeInsets.symmetric(vertical: 8),
        child: Align(
          alignment: Alignment.centerLeft,
          child: SoftButton(label: 'ルールを追加', svg: ArceSvg.plus, onTap: () => _editRule(null)),
        ),
      ),
    ];
  }

  // ---- token precheck ----

  List<Widget> _tokens(BuildContext context, SettingsRows rows) {
    final s = rows.s;
    final active = app.providers.activeModel;
    return [
      const SectionTitle(
        '送る前のチェック',
        info: '送る前に、指示とツールの定義（MCP サーバーが公開するものを含む）の長さを見積もります。'
            'モデルの文脈に収まらないと分かったら、待たせずに先にエラーにして、どの MCP サーバーが大きいかを知らせます。'
            '文脈の長さが分からないモデルは調べられません。見積もりは目安です。',
      ),
      rows.toggle('tokenPrecheck', '送る前に確かめる', s.tokenPrecheck, (x, v) => x.copyWith(tokenPrecheck: v),
          subtitle: active?.contextTokens == null ? '文脈の長さが未設定です' : '文脈: ${active!.contextTokens} トークン',
          info: '使用中のモデルの文脈の長さは、モデルの編集の「上限を取得」で調べられます。'),
      rows.number('tokenOverheadPercent', '指示の割合の上限', s.tokenOverheadPercent, const [40, 50, 60, 70, 80, 90, 100], (x, v) => x.copyWith(tokenOverheadPercent: v),
          unit: '%', max: 100, info: '指示とツール定義に使ってよい割合です。これを超えると、送らずにエラーにします。'),
      SettingRow(
        title: 'ツール定義の大きさ',
        subtitle: _mcpNote == null ? '' : '',
        info: '有効な MCP サーバーに聞いて、毎回の送信に足されるトークン数を調べます。',
        last: _mcpNote == null,
        trailing: SoftButton(label: _mcpBusy ? '調べ中…' : '調べる', height: 32, onTap: _mcpBusy ? null : _probeMcp),
      ),
      if (_mcpNote != null) SettingsNote(_mcpNote!),
    ];
  }
}

/// One fallback rule: the model it covers, the models to try, and which failures count.
class _RuleEditor extends StatefulWidget {
  const _RuleEditor({required this.app, required this.existing, required this.label});

  final AppController app;
  final FallbackRule? existing;
  final String Function(String ref) label;

  @override
  State<_RuleEditor> createState() => _RuleEditorState();
}

class _RuleEditorState extends State<_RuleEditor> {
  late String _from = widget.existing?.from ?? '';
  late final List<String> _targets = [...?widget.existing?.targets];
  late final Set<int> _statuses = {...?widget.existing?.statuses};

  static const _statusChoices = [401, 403, 404, 408, 429];

  // the models a rule names are the ones that answer: a gateway provider split per upstream
  List<ProviderConfig> get _providers => widget.app.providers.expandedProviders;

  /// The "any model" choices placed above the tree when the covered model is chosen.
  List<TreeLeaf> get _fromRoots => [
        const TreeLeaf('*', 'すべてのモデル'),
        for (final p in _providers) TreeLeaf('${p.id}|*', '${p.label.isEmpty ? p.id : p.label} のすべてのモデル'),
      ];

  Future<void> _pickFrom() async {
    final picked = await showModelPicker(
      context,
      title: 'どのモデルが使えないとき',
      selectedKey: _from,
      note: '特定のモデル、ある提供元のすべてのモデル、またはすべてのモデルを選べます。より細かく指定したルールが先に使われます',
      // a model this key cannot use is greyed but never hidden here: it is just the one a rule may be for
      build: (query) => ModelTrees.forPicker(_providers, query: query, recent: widget.app.providers.recentRefs, rootLeaves: _fromRoots, marks: ModelMarks(lookup: widget.app.modelMarks.lookup)),
    );
    if (picked != null) setState(() => _from = picked);
  }

  Future<void> _addTarget() async {
    final picked = await showModelPicker(
      context,
      title: '代わりに使うモデル',
      selectedKey: null,
      build: (query) => ModelTrees.forPicker(_providers, query: query, recent: widget.app.providers.recentRefs, marks: widget.app.modelMarks),
    );
    if (picked != null && !_targets.contains(picked)) setState(() => _targets.add(picked));
  }

  void _move(int i, int by) {
    final j = i + by;
    if (j < 0 || j >= _targets.length) return;
    setState(() => _targets.insert(j, _targets.removeAt(i)));
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final ready = _from.isNotEmpty && _targets.isNotEmpty;
    return Padding(
      padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
      child: SingleChildScrollView(
        padding: EdgeInsets.fromLTRB(16, 16, 16, sheetBottomPadding(context)),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Text(widget.existing == null ? 'ルールを追加' : 'ルールを編集', style: ts(context, 14, weight: FontWeight.w700)),
          const SizedBox(height: 12),
          Text('どのモデルが使えないとき', style: ts(context, 11, weight: FontWeight.w700)),
          const SizedBox(height: 6),
          InkWell(
            borderRadius: BorderRadius.circular(ArceColors.cardRadius),
            onTap: _pickFrom,
            child: Container(
              width: double.infinity,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 10),
              decoration: BoxDecoration(color: c.surface2, borderRadius: BorderRadius.circular(ArceColors.cardRadius), border: Border.all(color: c.line)),
              child: Row(children: [
                Expanded(child: Text(_from.isEmpty ? '選んでください' : widget.label(_from), style: ts(context, 12, weight: FontWeight.w600, color: _from.isEmpty ? c.muted : c.ink))),
                ArceIcon(ArceSvg.chevronDown, size: 14, color: c.muted),
              ]),
            ),
          ),
          const SizedBox(height: 14),
          Text('代わりに使うモデル（上から順に試します）', style: ts(context, 11, weight: FontWeight.w700)),
          const SizedBox(height: 6),
          for (var i = 0; i < _targets.length; i++)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 3),
              child: Row(children: [
                Text('${i + 1}.', style: ts(context, 12, color: c.muted)),
                const SizedBox(width: 6),
                Expanded(child: Text(widget.label(_targets[i]), style: ts(context, 11))),
                IconTap(svg: ArceSvg.chevronUp, size: 15, tooltip: '上へ', onTap: i == 0 ? null : () => _move(i, -1)),
                const SizedBox(width: 6),
                IconTap(svg: ArceSvg.chevronDown, size: 15, tooltip: '下へ', onTap: i == _targets.length - 1 ? null : () => _move(i, 1)),
                const SizedBox(width: 6),
                IconTap(svg: ArceSvg.close, size: 15, tooltip: '外す', onTap: () => setState(() => _targets.removeAt(i))),
              ]),
            ),
          const SizedBox(height: 6),
          SoftButton(label: 'モデルを追加', svg: ArceSvg.plus, height: 32, onTap: _addTarget),
          const SizedBox(height: 14),
          Text('切り替える失敗', style: ts(context, 11, weight: FontWeight.w700)),
          const SizedBox(height: 4),
          Text(
            '何も選ばなければ ${FallbackPolicy.defaultStatuses.toList().join('・')} です。5xx と、接続できない・時間切れは、いつでも切り替えます。',
            style: ts(context, 11, color: c.muted, height: 1.5),
          ),
          const SizedBox(height: 6),
          Wrap(spacing: 8, runSpacing: 4, children: [
            for (final code in _statusChoices)
              FilterChip(
                label: Text('$code', style: ts(context, 12)),
                selected: _statuses.contains(code),
                onSelected: (on) => setState(() => on ? _statuses.add(code) : _statuses.remove(code)),
              ),
          ]),
          const SizedBox(height: 18),
          Row(children: [
            SoftButton(label: 'やめる', onTap: () => Navigator.of(context).pop()),
            const SizedBox(width: 8),
            PrimaryButton(
              label: '保存',
              onTap: ready ? () => Navigator.of(context).pop(FallbackRule(from: _from, targets: List.of(_targets), statuses: Set.of(_statuses))) : null,
            ),
          ]),
        ]),
      ),
    );
  }
}
