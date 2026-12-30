import 'dart:async';

import 'package:flutter/material.dart';

import '../ai/model_availability.dart' show ModelAvailability;
import '../ai/provider_config.dart';
import '../ai/vision_inference.dart';
import '../core/hub_ranking.dart';
import '../core/coding_plan.dart';
import '../core/engine.dart' show KvCacheType;
import '../services/app_controller.dart';
import '../services/host.dart';
import '../services/settings.dart';
import '../services/sharing_guest.dart' show isSharedProviderId;
import '../services/sharing_messages.dart' show formatTokens, formatWhen;
import 'app_scope.dart';
import 'arce_text_field.dart';
import 'model_detail_page.dart';
import 'provider_visibility.dart';
import 'provider_widgets.dart';
import 'settings_kit.dart';
import 'sharing_state.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// The width of the page's own column from which the models are shown in two panes (the list, and what the chosen
/// item has). The page lives in the 820 dp column of the shell, which leaves it about 790 dp.
const modelsTwoPaneWidth = 760.0;

/// Anchors of the groups of the models page (`SettingsSectionScope`): the search and the old links name them.
abstract final class ModelsAnchor {
  static const defaults = 'models.defaults';
  static const common = 'models.common';
  static const local = 'models.local';
  static const provider = 'models.provider';
}

/// What a connection test of a provider found: the dot in the list and the line under the Test button.
class _Check {
  const _Check(this.ok, this.text);
  final bool ok;
  final String text;
}

/// 「モデル設定」: everything that decides which model answers and how it runs, in one place.
///
/// Two panes on a wide window: on the left what is chosen (the models for each job, the providers, what all
/// online models share), on the right the item that is chosen. On a phone the list is the page, and an item opens
/// over it (back returns).
class ModelsSettings extends StatefulWidget {
  const ModelsSettings({super.key, this.request, this.back});

  /// A pane another part of the app asks for (`local`, `common`, `p:<provider id>`); null for none.
  final ValueNotifier<String?>? request;

  /// Where the page's own back button looks first: while a provider is open over the list (phone), it holds the way
  /// back to the list, so the page has one back button, not two. Without it the pane shows its own back row.
  final ValueNotifier<VoidCallback?>? back;

  @override
  State<ModelsSettings> createState() => _ModelsSettingsState();
}

class _ModelsSettingsState extends State<ModelsSettings> {
  /// The item shown at the right (wide) or over the list (narrow); null for the list alone on a phone.
  String? _pane;
  final _checks = <String, _Check>{};

  @override
  void initState() {
    super.initState();
    widget.request?.addListener(_ask);
    WidgetsBinding.instance.addPostFrameCallback((_) => _ask());
  }

  @override
  void didUpdateWidget(ModelsSettings old) {
    super.didUpdateWidget(old);
    if (old.request != widget.request) {
      old.request?.removeListener(_ask);
      widget.request?.addListener(_ask);
    }
  }

  @override
  void dispose() {
    widget.request?.removeListener(_ask);
    super.dispose();
  }

  // the settings page forgets this when it leaves the models page (it owns the notifier); a late call does nothing
  void _closePane() {
    if (mounted) _open(null);
  }

  /// Tells the page's back button whether a pane is open over the list (after the frame: not while building).
  void _publishBack(bool open) {
    final back = widget.back;
    bool done(ValueNotifier<VoidCallback?> b) => open ? b.value == _closePane : b.value == null;
    if (back == null || done(back)) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || done(back)) return;
      back.value = open ? _closePane : null;
    });
  }

  void _ask() {
    final wanted = widget.request?.value;
    if (wanted == null || !mounted) return;
    widget.request!.value = null;
    // an empty request is the list itself
    setState(() => _pane = wanted.isEmpty ? null : wanted);
  }

  void _open(String? pane) => setState(() => _pane = pane);

  @override
  Widget build(BuildContext context) {
    final app = ArceScope.of(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        final wide = constraints.maxWidth >= modelsTwoPaneWidth;
        return ListenableBuilder(
          listenable: Listenable.merge([app, app.settings, app.providers, app.availability]),
          builder: (context, _) {
            final s = app.settings.value;
            final rows = SettingsRows(s, (f) => unawaited(app.settings.update(f)));
            // a provider that was deleted while its pane was open
            var pane = _pane;
            if (pane != null && pane.startsWith('p:') && app.providers.storedById(pane.substring(2)) == null) pane = null;
            if (Host.web && pane == 'local') pane = null;
            if (wide && pane == null) pane = Host.web ? 'common' : 'local';
            final list = _ModelList(app: app, rows: rows, selected: pane, checks: _checks, onOpen: _open, wide: wide);
            _publishBack(!wide && pane != null);
            if (wide) {
              return Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  SizedBox(width: 372, child: list),
                  const SizedBox(width: 16),
                  // the title of the pane stands level with the first section title of the list
                  Expanded(child: Padding(padding: const EdgeInsets.only(top: 21), child: _Pane(key: ValueKey(pane), app: app, rows: rows, pane: pane!, checks: _checks, onChecked: () => setState(() {}), onGone: () => _open(null), wide: true))),
                ],
              );
            }
            if (pane == null) return list;
            final paneView = Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (widget.back == null) _PaneBack(onBack: () => _open(null)),
                _Pane(key: ValueKey(pane), app: app, rows: rows, pane: pane, checks: _checks, onChecked: () => setState(() {}), onGone: () => _open(null), wide: false),
              ],
            );
            // inside the settings page, its own back (button and system back) closes the pane first; alone, the
            // system back is caught here
            if (widget.back != null) return paneView;
            return PopScope(
              canPop: false,
              onPopInvokedWithResult: (didPop, _) {
                if (!didPop) _open(null);
              },
              child: paneView,
            );
          },
        );
      },
    );
  }
}

class _PaneBack extends StatelessWidget {
  const _PaneBack({required this.onBack});
  final VoidCallback onBack;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.only(bottom: 6),
        child: Row(children: [
          IconTap(key: const ValueKey('models-back'), svg: ArceSvg.chevronLeft, tooltip: 'モデル設定の一覧へ戻る', onTap: onBack),
          Text('モデル設定', style: ts(context, 12, color: context.c.muted)),
        ]),
      );
}

// ---------------------------------------------------------------------------------------------- the list

/// The list: the model for each job, the providers (the device model among them), and what all online models share.
class _ModelList extends StatelessWidget {
  const _ModelList({
    required this.app,
    required this.rows,
    required this.selected,
    required this.checks,
    required this.onOpen,
    required this.wide,
  });

  final AppController app;
  final SettingsRows rows;
  final String? selected;
  final Map<String, _Check> checks;
  final ValueChanged<String?> onOpen;
  final bool wide;

  @override
  Widget build(BuildContext context) {
    final s = rows.s;
    final store = app.providers;
    final coding = s.coding;
    final providers = store.providers;
    final active = store.isCloud ? '${store.active?.label ?? store.activeId} · ${store.modelNameOf(store.activeId, store.activeModelId)}' : app.localModelLabel;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingsAnchor(
          section: ModelsAnchor.defaults,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              const SectionTitle('使うモデル', info: '仕事ごとに、どのモデルを使うかを決めます。モデルは下のプロバイダに登録したものから選びます。'),
              SettingsCard(
                children: [
                  SettingRow(
                    title: '会話のモデル',
                    info: 'すべてのプロバイダのモデルから、答えるモデルを選びます。チャットの上のモデル名からも選べます。',
                    trailing: SizedBox(
                      width: 168,
                      child: _PickerButton(key: const ValueKey('providers-pick-any'), label: active, onTap: () => pickAnyModel(context, app)),
                    ),
                  ),
                  rows.toggle('codingPlannerFollows', 'plan は会話と同じ', s.codingPlannerFollows, (x, v) => x.copyWith(codingPlannerFollows: v),
                      info: '分担モードの plan に、会話のモデルを使います（切り替えると、コーディングの依頼もそのモデルで答えます）。'
                          'オフにすると、下で決めたモデルに固定します。既定：オン'),
                  if (!s.codingPlannerFollows)
                    rows.modelRef(app, 'plannerModel', 'plan のモデル', s.plannerModel, (x, v) => x.copyWith(plannerModel: v),
                        info: 'あなたに答え、仕事を分けて渡し、結果を確認します。高性能なモデル向きです。'),
                  rows.modelRef(app, 'developerModel', 'coding のモデル', s.developerModel, (x, v) => x.copyWith(developerModel: v),
                      info: 'コードを書きます。安いモデルやローカルモデル向きです。'),
                  ..._moreDevelopers(),
                  rows.modelRef(app, 'titleModel', 'タイトルのモデル', s.titleModel, (x, v) => x.copyWith(titleModel: v),
                      info: '会話のタイトルを考えるモデルです。未選択なら、使用中のオンラインモデルを使います（安いモデルにすると節約できます）。'
                          'ローカルモデルで話しているときは、ここでオンラインモデルを選ぶと付きます。',
                      last: true),
                ],
              ),
              if (_problem(coding) case final problem?) SettingsNote(problem, warning: true),
            ],
          ),
        ),
        SettingsAnchor(
          section: ModelsAnchor.provider,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              SectionTitle(
                'プロバイダ',
                info: 'OpenAI 互換の API ならどれでも使えます（OpenAI、Groq、OpenRouter、Ollama、LM Studio など）。'
                    'Base URL は /chat/completions より前までです。複数の提供元を 1 つにまとめる Cloudflare AI Gateway は、'
                    '「プロバイダを追加」で選びます。',
              ),
              SettingsCard(
                children: [
                  if (!Host.web)
                    _ProviderTile(
                      key: const ValueKey('provider-tile-local'),
                    title: 'ローカル（この端末）',
                    detail: app.models.isLoaded ? (app.models.loadedName ?? '読み込み済み') : '未読み込み',
                    dot: app.models.isLoaded ? context.c.green : context.c.faint,
                    inUse: !store.isCloud,
                    selected: selected == 'local',
                    onTap: () => onOpen('local'),
                    last: providers.isEmpty,
                  ),
                  if (Host.web && providers.isEmpty)
                    const SettingRow(
                      key: ValueKey('provider-web-empty'),
                      title: 'プロバイダなし',
                      subtitle: '下の「プロバイダを追加」から登録します',
                      trailing: SizedBox.shrink(),
                      last: true,
                    ),
                  for (var i = 0; i < providers.length; i++)
                    _ProviderTile(
                      key: ValueKey('provider-tile-${providers[i].id}'),
                      title: providers[i].label.isEmpty ? providers[i].id : providers[i].label,
                      // a provider has no model of its own: the one in use is chosen for the whole app
                      detail: providers[i].knownIds.isEmpty ? 'モデル未追加' : '${providers[i].knownIds.length} 件のモデル',
                      dot: _dot(context, providers[i]),
                      inUse: store.ownerOf(store.activeId) == providers[i].id,
                      shared: isSharedProviderId(providers[i].id),
                      off: !providerEnabled(s, providers[i].id),
                      selected: selected == 'p:${providers[i].id}',
                      onTap: () => onOpen('p:${providers[i].id}'),
                      last: i == providers.length - 1,
                    ),
                ],
              ),
              Padding(
                padding: const EdgeInsets.only(bottom: 10),
                child: Wrap(spacing: 8, runSpacing: 8, children: [
                  SoftButton(label: 'プロバイダを追加', svg: ArceSvg.plus, onTap: () => openProviderEditor(context, app, null)),
                  SoftButton(
                    key: const ValueKey('providers-read-all'),
                    label: '全モデルを読み込む',
                    svg: ArceSvg.retry,
                    onTap: providers.isEmpty ? null : () async => app.showToast(await app.refreshAllModelLists()),
                  ),
                  SoftButton(
                    key: const ValueKey('providers-check-configured'),
                    label: providers.any((p) => app.isProbing(p.id)) ? '確かめています…' : '使えるか確かめる',
                    svg: ArceSvg.shield,
                    // a shared provider is never asked (it would spend the owner's budget), so with only those there is nothing to check
                    onTap: providers.every((p) => isSharedProviderId(p.id)) ? null : () async => app.showToast(await app.checkConfiguredModels()),
                  ),
                ]),
              ),
            ],
          ),
        ),
        SettingsAnchor(
          section: ModelsAnchor.common,
          child: SettingsCard(
            children: [
              _ProviderTile(
                key: const ValueKey('provider-tile-common'),
                title: 'オンライン共通',
                detail: '既定値・待ち時間・切り替え',
                dot: null,
                selected: selected == 'common',
                onTap: () => onOpen('common'),
                last: true,
              ),
            ],
          ),
        ),
      ],
    );
  }

  Color _dot(BuildContext context, ProviderConfig config) {
    final c = context.c;
    final check = checks[config.id];
    if (check != null) return check.ok ? c.green : c.red;
    return app.providers.hasKey(config.id) && config.models.isNotEmpty ? c.muted : c.amber;
  }

  String? _problem(CodingSettings coding) {
    if (!coding.enabled) return null;
    if (coding.developers.isEmpty) return 'coding のモデルを 1 つ以上選ぶと、分担が始まります。';
    if (!coding.plannerFollowsModel && coding.planner.isEmpty) return 'plan のモデルを選ぶか、「plan は会話と同じ」をオンにすると、分担が始まります。';
    final local = '${CodingSettings.localProvider}|';
    if (((!coding.plannerFollowsModel && coding.planner.startsWith(local)) || coding.developers.any((d) => d.startsWith(local))) && !app.models.isLoaded) {
      return 'ローカルモデルを選んでいますが、まだ読み込まれていません。読み込むまで、いつもどおり1つのモデルで答えます。';
    }
    return null;
  }

  /// The coding models after the first: each can be changed or removed, and one more is added by choosing a model in
  /// the last row. The jobs of one `delegate` call are spread over all of them.
  List<Widget> _moreDevelopers() {
    final more = rows.s.coding.moreDevelopers;
    void save(List<String> refs) => rows.set((x) => x.copyWith(developerModelsMore: refs.where((r) => r.trim().isNotEmpty).join('\n')));
    return [
      for (var i = 0; i < more.length; i++)
        SettingRow(
          title: 'coding 追加 ${i + 1}',
          info: '仕事を分け合って、同時に書きます。',
          trailing: Row(mainAxisSize: MainAxisSize.min, children: [
            ModelRefField(
              app: app,
              value: more[i],
              title: 'coding の追加モデル ${i + 1}',
              width: 130,
              onChanged: (v) => save([for (var j = 0; j < more.length; j++) j == i ? v : more[j]]),
            ),
            IconTap(svg: ArceSvg.close, tooltip: '外す', onTap: () => save([for (var j = 0; j < more.length; j++) if (j != i) more[j]])),
          ]),
        ),
      SettingRow(
        title: 'coding を追加',
        info: '右で選ぶと、coding が増えます（安いモデルを並べると速くなります）。',
        trailing: ModelRefField(
          app: app,
          value: '',
          title: 'coding の追加モデル',
          width: 168,
          onChanged: (v) {
            if (v.isNotEmpty) save([...more, v]);
          },
        ),
      ),
    ];
  }
}

/// A button that looks like a field: the current choice, and a tap to change it.
class _PickerButton extends StatelessWidget {
  const _PickerButton({super.key, required this.label, required this.onTap});
  final String label;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(ArceColors.radius),
      child: Container(
        constraints: BoxConstraints(minHeight: context.touch(40)),
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
        decoration: BoxDecoration(color: c.surface2, borderRadius: BorderRadius.circular(ArceColors.radius), border: Border.all(color: c.line)),
        child: Row(children: [
          Expanded(child: Text(label, maxLines: 2, overflow: TextOverflow.ellipsis, style: ts(context, 11, weight: FontWeight.w600))),
          const SizedBox(width: 4),
          ArceIcon(ArceSvg.chevronDown, size: 14, color: c.muted),
        ]),
      ),
    );
  }
}

/// One item of the list: a status dot, the name, what it uses now, and (when it answers) 「使用中」.
class _ProviderTile extends StatelessWidget {
  const _ProviderTile({
    super.key,
    required this.title,
    required this.detail,
    required this.dot,
    required this.selected,
    required this.onTap,
    this.inUse = false,
    this.shared = false,
    this.off = false,
    this.last = false,
  });

  final String title;
  final String detail;
  final Color? dot;
  final bool selected;
  final bool inUse;

  /// A provider that someone else shares with this device: it carries the badge 共有.
  final bool shared;
  final bool off;
  final bool last;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return InkWell(
      onTap: onTap,
      child: Container(
        color: selected ? c.surface2 : null,
        child: SettingsRowFrame(
          title: title,
          last: last,
          child: Row(children: [
            SizedBox(width: 12, child: dot == null ? null : StatusDot(color: dot!)),
            const SizedBox(width: 8),
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: ts(context, 12, weight: FontWeight.w600, color: off ? c.faint : c.ink)),
                Text(detail, maxLines: 1, overflow: TextOverflow.ellipsis, style: ts(context, 12, color: c.muted)),
              ]),
            ),
            if (shared) ...[const SizedBox(width: 6), const StatusLabel('共有', key: ValueKey('provider-shared-badge'))],
            if (off) ...[const SizedBox(width: 6), const StatusLabel('オフ')],
            if (inUse) ...[const SizedBox(width: 6), StatusLabel('使用中', color: c.toggleOn)],
            const SizedBox(width: 4),
            ArceIcon(ArceSvg.chevronRight, size: 14, color: c.muted),
          ]),
        ),
      ),
    );
  }
}

// ---------------------------------------------------------------------------------------------- the panes

class _Pane extends StatelessWidget {
  const _Pane({
    super.key,
    required this.app,
    required this.rows,
    required this.pane,
    required this.checks,
    required this.onChecked,
    required this.onGone,
    required this.wide,
  });

  final AppController app;
  final SettingsRows rows;
  final String pane;
  final Map<String, _Check> checks;
  final VoidCallback onChecked;
  final VoidCallback onGone;
  final bool wide;

  @override
  Widget build(BuildContext context) {
    if (pane == 'common') return _CommonPane(app: app, rows: rows);
    if (pane.startsWith('p:')) {
      // only a stored provider is edited: one derived from a gateway has no key, address or models of its own
      final config = app.providers.storedById(pane.substring(2));
      if (config != null) return _ProviderPane(app: app, rows: rows, config: config, checks: checks, onChecked: onChecked, onGone: onGone);
    }
    if (Host.web) return _CommonPane(app: app, rows: rows);
    return _LocalPane(app: app, rows: rows);
  }
}

/// The device model, in the shape of a provider.
class _LocalPane extends StatelessWidget {
  const _LocalPane({required this.app, required this.rows});

  final AppController app;
  final SettingsRows rows;

  @override
  Widget build(BuildContext context) {
    final s = rows.s;
    final c = context.c;
    final inUse = !app.providers.isCloud;
    final loaded = app.models.isLoaded;
    return SettingsAnchor(
      section: ModelsAnchor.local,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _PaneTitle(
            title: 'ローカル（この端末）',
            dot: loaded ? c.green : c.faint,
            info: 'この端末の中だけで動きます（外部に送りません）。推論は Android のみです。',
          ),
          SettingsCard(
            children: [
              _UseRow(inUse: inUse, onUse: () => app.setActiveProvider(ProviderList.localId)),
              SettingRow(
                title: 'モデルファイル',
                subtitle: loaded ? (app.models.loadedName ?? '読み込み済み') : '未読み込み',
                dynamicNote: true,
                trailing: SoftButton(label: '管理', height: 32, onTap: () => app.goTo(AppPage.models)),
              ),
              rows.decimal('localTemperature', 'temperature', s.localTemperature, '0.6 / 0.7', 2, (x, v) => x.copyWith(localTemperature: v),
                  info: '大きいほど表現がばらつきます（0〜2）。空欄はアプリの既定値（思考の有無で 0.6 / 0.7）です。'),
              rows.decimal('localTopP', 'top_p', s.localTopP, '0.95 / 0.8', 1, (x, v) => x.copyWith(localTopP: v),
                  info: '選ぶ言葉の範囲です（0〜1）。空欄はアプリの既定値です。'),
              rows.whole('localMaxTokens', '最大トークン', s.localMaxTokens, '${s.maxTokens}', 32768, (x, v) => x.copyWith(localMaxTokens: v),
                  info: '1回の返信の長さの基準です。空欄は共通の値（${s.maxTokens}）を使います。'),
              rows.number('contextLength', 'コンテキスト長', s.contextLength, const [2048, 4096, 8192, 16384], (x, v) => x.copyWith(contextLength: v),
                  info: 'モデルが一度に扱う長さです。大きいほどメモリを使います。次にモデルを読み込むときに反映されます。既定：4096', last: true),
              ArceDisclosure(
                id: 'models.local',
                hint: 'top_k・スレッド・GPU・KV キャッシュ',
                children: [
                  rows.whole('localTopK', 'top_k', s.localTopK, '20', 200, (x, v) => x.copyWith(localTopK: v), info: '候補にする言葉の数です。0 は既定（20）です。'),
                  rows.decimal('localMinP', 'min_p', s.localMinP, '0', 1, (x, v) => x.copyWith(localMinP: v), info: '確率がこれ未満の言葉を除きます（0〜1）。'),
                  rows.decimal('localDryMultiplier', 'DRY（繰り返しの抑制）', s.localDryMultiplier, '0.8', 5, (x, v) => x.copyWith(localDryMultiplier: v),
                      info: '大きいほど、同じ言い回しの繰り返しを避けます。0 でオフです。'),
                  rows.text('localPrompt', '追加プロンプト', s.localPrompt, '例: 簡潔に答えてください', (x, v) => x.copyWith(localPrompt: v),
                      maxLines: 3, info: 'ローカルモデルにだけ送る指示です（2000文字まで）。'),
                  rows.number('threads', 'CPU Threads', s.threads, const [0, 1, 2, 4, 8], (x, v) => x.copyWith(threads: v),
                      label: (v) => v == 0 ? 'Auto' : '$v', info: 'Auto は端末のコア数から決めます。次にモデルを読み込むときに反映されます。'),
                  rows.toggle('hyperLoad', 'HyperLoad', s.hyperLoad, (x, v) => x.copyWith(hyperLoad: v),
                      info: 'CPU を使い切って高速化します。発熱と消費電力が増えます。'),
                  rows.choice<GpuOffload>('gpuOffload', 'GPU オフロード', s.gpuOffload,
                      const {GpuOffload.auto: 'Auto', GpuOffload.cpuOnly: 'CPUのみ', GpuOffload.gpuPriority: 'GPU優先', GpuOffload.maxGpu: '最大'},
                      (x, v) => x.copyWith(gpuOffload: v),
                      info: 'GPU に任せる量です（対応する端末のみ）。次にモデルを読み込むときに反映されます。'),
                  rows.cycle<KvCacheType>('kvCache', 'KV キャッシュ', s.kvCache, KvCacheType.values, (x, v) => x.copyWith(kvCache: v),
                      label: (v) => switch (v) { KvCacheType.f16 => 'F16', KvCacheType.q8_0 => 'Q8_0', KvCacheType.q4_0 => 'Q4_0' },
                      info: 'Q8_0 でメモリが約半分、Q4_0 で約3分の1になります。小さいほど精度は少し落ちます。'),
                  rows.toggle('kvSnapshotEnabled', 'キャッシュ保存', s.kvSnapshotEnabled, (x, v) => x.copyWith(kvSnapshotEnabled: v),
                      info: '会話の途中までの計算結果をファイルに保存し、開き直したときの待ち時間を省きます。'
                          'Android の llama.cpp のみで、1つの会話で数百MBになることがあります。オフにすると保存済みのファイルを消します。',
                      onTurned: (v) {
                        // off means the files are not wanted any more
                        if (!v) app.clearKvSnapshots();
                      }),
                  if (s.kvSnapshotEnabled) ...[
                    rows.number('kvSnapshotMaxMb', '保存の上限', s.kvSnapshotMaxMb, const [256, 512, 1024, 2048, 4096], (x, v) => x.copyWith(kvSnapshotMaxMb: v),
                        unit: ' MB', info: '合計がこれを超えたら、いちばん長く使っていない会話の分から消します。'),
                    rows.number('kvSnapshotMinTokens', '保存する最小の長さ', s.kvSnapshotMinTokens, const [256, 512, 1024, 2048], (x, v) => x.copyWith(kvSnapshotMinTokens: v),
                        label: (v) => '$v トークン', info: 'これより短いプロンプトは、計算し直すほうが速いので保存しません。'),
                    SettingRow(
                      title: '保存済みのキャッシュ',
                      subtitle: app.canSaveKv ? '合計 ${(app.kvSnapshotBytes / 1048576).toStringAsFixed(1)} MB' : 'この端末（OS）では保存できません',
                      dynamicNote: true,
                      trailing: SoftButton(label: 'すべて削除', onTap: app.clearKvSnapshots),
                    ),
                  ],
                  rows.toggle('hubRankingOnline', 'HF から一覧を取る', s.hubRankingOnline, (x, v) => x.copyWith(hubRankingOnline: v),
                      info: '起動したとき、モデル管理の一覧を Hugging Face から取ります（GGUF のダウンロード数順、サイズごと）。公開の一覧を読むだけで、何も送りません。'
                          'オフのときは、前に取った一覧か組み込みのモデルを出します。'),
                  rows.text('hubAuthors', '一覧の公開元', s.hubAuthors.join(', '), HubRanking.defaultAuthors.take(3).join(', '),
                      (x, v) => x.copyWith(hubAuthors: HubRanking.parseAuthors(v)),
                      maxLines: 3,
                      info: '一覧に出す Hugging Face のアカウントです（カンマ区切り）。既定はモデルの公式と主要な量子化元（${HubRanking.defaultAuthors.join(', ')}）。空にすると既定に戻ります。次に一覧を取るときに反映されます。'),
                  rows.toggle('forceExecution', '強制実行', s.forceExecution, (x, v) => x.copyWith(forceExecution: v),
                      info: 'メモリ不足の警告があっても、モデルの選択を許可します。', last: true),
                ],
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// What all the online models share: the defaults, how long to wait, and how the lists and fallbacks work.
class _CommonPane extends StatelessWidget {
  const _CommonPane({required this.app, required this.rows});

  final AppController app;
  final SettingsRows rows;

  @override
  Widget build(BuildContext context) {
    final s = rows.s;
    return SettingsAnchor(
      section: ModelsAnchor.common,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          const _PaneTitle(
            title: 'オンライン共通',
            info: 'オンラインモデルだけに効く既定値です（ローカルモデルは別）。モデルごとの設定があれば、そちらが先です。空欄はアプリの既定値です。',
          ),
          SettingsCard(
            children: [
              rows.decimal('onlineTemperature', 'temperature', s.onlineTemperature, '0.7', 2, (x, v) => x.copyWith(onlineTemperature: v),
                  info: '大きいほど表現がばらつきます（0〜2）。空欄はアプリの既定値（0.7）です。'),
              rows.decimal('onlineTopP', 'top_p', s.onlineTopP, '0.95', 1, (x, v) => x.copyWith(onlineTopP: v), info: '選ぶ言葉の範囲です（0〜1）。'),
              rows.whole('onlineMaxTokens', '最大トークン', s.onlineMaxTokens, '${s.maxTokens}', 1048576, (x, v) => x.copyWith(onlineMaxTokens: v),
                  info: '1回の返信の長さの基準です（思考の分も含みます）。空欄は、モデルの推奨か共通の値（${s.maxTokens}）を使います。'),
              rows.number('providerTimeoutSeconds', '応答の待ち時間', s.providerTimeoutSeconds, const [30, 60, 120, 300, 600], (x, v) => x.copyWith(providerTimeoutSeconds: v),
                  unit: ' 秒', info: '最初の応答までに待つ時間です。この時間を過ぎると、通信をあきらめます。既定：120 秒', last: true),
              ArceDisclosure(
                id: 'models.common',
                hint: '共通の長さ・一覧・切り替え・チェック',
                children: [
                  rows.number('maxTokens', '共通の最大トークン', s.maxTokens, const [1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072, 262144], (x, v) => x.copyWith(maxTokens: v),
                      info: '1回の返信の長さの目安です（思考の分も含みます）。ローカル・オンラインで別に決めたとき、'
                          'また DeepSeek V4・GLM-5 のように公式の推奨があるモデルでは、そちらが先です。'),
                  rows.text('onlinePrompt', '追加プロンプト', s.onlinePrompt, '例: 回答は必ず日本語で', (x, v) => x.copyWith(onlinePrompt: v),
                      maxLines: 3, info: 'オンラインモデルにだけ送る指示です（2000文字まで）。'),
                  rows.toggle('onlineUseModelMax', 'モデルの最大出力', s.onlineUseModelMax, (x, v) => x.copyWith(onlineUseModelMax: v),
                      info: '最大トークンが空欄のとき、そのモデルが返せる最大の長さ（提供元の一覧から取得）で頼みます。取得できなければ共通の値です。'),
                  rows.toggle('autoFetchModelInfo', '上限を自動で調べる', s.autoFetchModelInfo, (x, v) => x.copyWith(autoFetchModelInfo: v),
                      info: '使い始めたモデルのコンテキスト長・最大出力・画像対応を、提供元のモデル一覧から調べて保存します。'),
                  rows.toggle('fetchModelInfoFromHub', 'Hugging Face も使う', s.fetchModelInfoFromHub, (x, v) => x.copyWith(fetchModelInfoFromHub: v),
                      info: '提供元が上限を返さないとき、モデル名（owner/name）だけを huggingface.co に送って、コンテキスト長を読みます。既定：オフ'),
                  rows.toggle('thinkingCatalogOnline', '思考の送り方を models.dev で調べる', s.thinkingCatalogOnline, (x, v) => x.copyWith(thinkingCatalogOnline: v),
                      info: '起動時（1日1回まで）に公開カタログ models.dev を読み、思考の送り方が決まっていないモデルの送り方を推定します。読むだけで、何も送りません。既定：オン'),
                  rows.number('flexTimeoutSeconds', 'flex の待ち時間', s.flexTimeoutSeconds, const [300, 600, 900, 1800, 3600], (x, v) => x.copyWith(flexTimeoutSeconds: v),
                      unit: ' 秒', info: 'service_tier を flex にしたモデル（安くて遅い処理）を待つ時間です。'),
                  rows.number('retryLimit', '書き直しの回数', s.retryLimit, const [0, 1, 2, 3], (x, v) => x.copyWith(retryLimit: v),
                      info: '途中で切れたツール呼び出しを書き直す回数です。空の返信も、この回数まで同じ依頼をやり直します。既定：2'),
                  ModelDetailBody(app: app),
                ],
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// The title of a pane: the name, a dot, and an (i).
class _PaneTitle extends StatelessWidget {
  const _PaneTitle({required this.title, this.dot, this.info});

  final String title;
  final Color? dot;
  final String? info;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.fromLTRB(2, 2, 0, 8),
        child: Row(children: [
          if (dot != null) ...[StatusDot(color: dot!), const SizedBox(width: 10)],
          Flexible(child: Text(title, style: ts(context, 15, weight: FontWeight.w700))),
          if (info != null) InfoButton(info!, label: '$titleの説明'),
        ]),
      );
}

/// 「答えに使う」: whether this provider is the one that answers, and the way to make it so.
class _UseRow extends StatelessWidget {
  const _UseRow({required this.inUse, required this.onUse});

  final bool inUse;
  final VoidCallback onUse;

  @override
  Widget build(BuildContext context) => SettingRow(
        title: '答えに使う',
        info: '使うと、チャットはこのプロバイダ（のモデル）で答えます。どれか 1 つだけが使われます。',
        trailing: inUse
            ? StatusLabel('使用中', color: context.c.toggleOn)
            : SoftButton(key: const ValueKey('provider-use'), label: '使う', height: 32, onTap: onUse),
      );
}

// ------------------------------------------------------------------------------------- one provider

/// One online provider: whether it is on, its address and key, a test, its models, and (under 詳細) the rest.
class _ProviderPane extends StatefulWidget {
  const _ProviderPane({
    required this.app,
    required this.rows,
    required this.config,
    required this.checks,
    required this.onChecked,
    required this.onGone,
  });

  final AppController app;
  final SettingsRows rows;
  final ProviderConfig config;
  final Map<String, _Check> checks;
  final VoidCallback onChecked;
  final VoidCallback onGone;

  @override
  State<_ProviderPane> createState() => _ProviderPaneState();
}

class _ProviderPaneState extends State<_ProviderPane> {
  late final TextEditingController _url = TextEditingController(text: widget.config.baseUrl);
  late final TextEditingController _key = TextEditingController();
  late final TextEditingController _label = TextEditingController(text: widget.config.label);
  final _urlFocus = FocusNode();
  final _labelFocus = FocusNode();
  final _query = TextEditingController();
  bool _testing = false;
  bool _onlyOn = false;
  int _shown = 30;
  String? _note;

  AppController get app => widget.app;
  ProviderConfig get config => app.providers.byId(widget.config.id) ?? widget.config;

  /// A provider that someone else shares: its address and key are the owner's, and it is never tested or listed by the app.
  bool get _shared => isSharedProviderId(widget.config.id);

  @override
  void initState() {
    super.initState();
    _urlFocus.addListener(() {
      if (!_urlFocus.hasFocus) unawaited(_saveUrl());
    });
    _labelFocus.addListener(() {
      if (!_labelFocus.hasFocus) unawaited(_saveLabel());
    });
  }

  @override
  void dispose() {
    for (final controller in [_url, _key, _label, _query]) {
      controller.dispose();
    }
    _urlFocus.dispose();
    _labelFocus.dispose();
    super.dispose();
  }

  Future<void> _saveUrl() async {
    if (_shared) return;
    final text = _url.text.trim();
    if (text == config.baseUrl) return;
    await app.providers.save(config.copyWith(baseUrl: text));
  }

  Future<void> _saveLabel() async {
    final text = _label.text.trim();
    if (text.isEmpty || text == config.label) return;
    await app.providers.save(config.copyWith(label: text));
  }

  Future<void> _saveKey() async {
    if (_shared) return;
    final text = _key.text.trim();
    if (text.isEmpty) return;
    await app.providers.setKey(config.id, text);
    final problem = app.providers.keyProblem;
    if (problem == null) _key.clear();
    if (mounted) setState(() => _note = problem ?? 'キーを保存しました');
  }

  /// "Saving does not verify": reads the model list with what is typed, and says how long it took, or why not.
  Future<void> _test() async {
    if (_shared) return; // the owner's budget is not spent on a test
    await _saveUrl();
    await _saveKey();
    final id = config.id;
    if (config.baseUrl.trim().isEmpty) {
      _finish(id, false, 'Base URL（https://…）を入れてください');
      return;
    }
    setState(() {
      _testing = true;
      _note = null;
    });
    final watch = Stopwatch()..start();
    final (count, message) = await app.readModelList(id);
    watch.stop();
    if (!mounted) return;
    if (count == null) {
      _finish(id, false, _humanReason(message));
    } else {
      _finish(id, true, 'つながりました · ${watch.elapsedMilliseconds} ms · $count 件のモデル');
    }
  }

  void _finish(String id, bool ok, String text) {
    widget.checks[id] = _Check(ok, text);
    widget.onChecked();
    if (mounted) setState(() => _testing = false);
  }

  /// The reason in words a person can act on.
  static String _humanReason(String message) {
    final m = message.toLowerCase();
    if (m.contains('401') || m.contains('403') || m.contains('unauthorized') || m.contains('invalid api key')) {
      return '401: キーが受け付けられません。キーを確かめてください';
    }
    if (m.contains('404')) return '404: Base URL の末尾を /v1 にしてみてください';
    if (m.contains('429')) return '429: 回数制限です。少し待ってからやり直してください';
    if (m.contains('timeout') || m.contains('タイムアウト') || m.contains('socket') || m.contains('接続')) return 'つながりません: $message';
    return message;
  }

  Future<void> _addModel() async {
    final name = await showDialog<String>(context: context, builder: (context) => const _AddModelDialog());
    if (name == null || name.isEmpty) return;
    if (config.modelById(name) != null) {
      setState(() => _note = 'そのモデルはすでにあります');
      return;
    }
    await app.providers.save(config.copyWith(models: [...config.models, config.resolveModel(name) ?? ModelConfig(id: name, name: name)]));
    if (mounted) setState(() => _note = '$name を追加しました');
  }

  Future<void> _fetch() async {
    if (_shared) return;
    setState(() => _note = 'モデル一覧を読み込んでいます…');
    final message = await app.refreshModelList(config.id);
    if (mounted) setState(() => _note = message);
  }

  Future<void> _setModelOn(String modelId, bool on) {
    final key = hiddenKey(config.id, modelId);
    return app.settings.update((s) => s.copyWith(hiddenModels: [for (final k in s.hiddenModels) if (k != key) k, if (!on) key]));
  }

  Future<void> _setAll(bool on) {
    final prefix = '${config.id}|';
    final all = [for (final id in config.knownIds) hiddenKey(config.id, id)];
    return app.settings.update((s) => s.copyWith(hiddenModels: [
          for (final k in s.hiddenModels)
            if (!k.startsWith(prefix)) k,
          if (!on) ...all,
        ]));
  }

  Future<void> _setProviderOn(bool on) async {
    if (!on && app.providers.ownerOf(app.providers.activeId) == config.id) {
      setState(() => _note = '使用中のプロバイダは切れません。先に別のモデルを選んでください');
      return;
    }
    await app.settings.update((s) => s.copyWith(disabledProviders: [for (final k in s.disabledProviders) if (k != config.id) k, if (!on) config.id]));
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final s = widget.rows.s;
    final config = this.config;
    final store = app.providers;
    final check = widget.checks[config.id];
    final on = providerEnabled(s, config.id);
    final shared = _shared;
    final hasKey = store.hasKey(config.id);
    // a shared provider's key is the grant token: its end is not shown either
    final key = shared ? '' : store.keyOf(config.id).trim();
    final last4 = key.length >= 4 ? key.substring(key.length - 4) : '';
    return SettingsAnchor(
      section: ModelsAnchor.provider,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _PaneTitle(title: config.label.isEmpty ? config.id : config.label, dot: check == null ? (hasKey ? c.muted : c.amber) : (check.ok ? c.green : c.red)),
          SettingsCard(
            children: [
              SettingRow(
                title: '有効',
                info: 'オフにすると、モデルの選択に出ません（設定は残ります）。使用中のプロバイダは切れません。',
                trailing: ArceSwitch(key: const ValueKey('provider-enabled'), label: '有効', value: on, onChanged: _setProviderOn),
              ),
              _CommitRow(
                title: 'Base URL',
                controller: _url,
                focus: _urlFocus,
                hint: 'https://api.openai.com/v1',
                onCommit: _saveUrl,
                readOnly: shared,
                info: shared ? 'オーナーが決めたリレーのアドレスです。ここでは変えられません。' : '/chat/completions より前までです。例: https://api.openai.com/v1',
                below: shared ? null : ListenableBuilder(listenable: _url, builder: (context, _) => ClearTextWarning(url: _url.text, what: 'APIキー')),
              ),
              if (!shared)
                _CommitRow(
                  title: 'APIキー',
                  info: 'この端末の安全な領域に保存します。入力したあとは表示されません（末尾 4 文字だけ確かめられます）。',
                  controller: _key,
                  hint: hasKey ? '保存済み${last4.isEmpty ? '' : '（末尾 $last4）'}' : 'sk-…',
                  obscure: true,
                  onCommit: _saveKey,
                  actionLabel: '保存',
                ),
              if (shared) _SharedStanding(providerId: config.id),
              SettingRow(
                title: '接続テスト',
                info: shared
                    ? '共有されたプロバイダは、確かめません。テストの 1 回ごとに、オーナーの予算を使うためです。つながるかは、チャットで話してみると分かります。'
                    : '保存しただけでは確かめません。テストは、モデル一覧を読んで、つながったか・かかった時間を見ます。',
                last: true,
                trailing: SoftButton(key: const ValueKey('provider-test'), label: _testing ? '確認中…' : 'テスト', height: 32, onTap: _testing || shared ? null : _test),
              ),
              if (check != null)
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: Text(check.text, key: const ValueKey('provider-check'), style: ts(context, 11, color: check.ok ? c.green : c.red, height: 1.5)),
                ),
            ],
          ),
          ..._modelsSection(context, config, s),
          SettingsCard(
            children: [
              ArceDisclosure(
                id: 'models.provider.${config.id}',
                alias: 'models.provider',
                hint: '名前・通信方式・ツール・キャッシュ',
                children: [
                  _CommitRow(title: '名前', controller: _label, focus: _labelFocus, hint: 'OpenAI / Groq / 自宅の Ollama', onCommit: _saveLabel),
                  rows.toggleLike(
                    title: 'ツール呼び出し',
                    value: config.supportsTools,
                    info: '検索や設定の変更などを、モデルが自分で呼べるようにします。対応しないモデルではオフにします。',
                    onChanged: (v) => app.providers.save(config.copyWith(supportsTools: v)),
                  ),
                  rows.toggleLike(
                    title: '一覧の自動取得',
                    value: config.autoFetchModels,
                    info: '保存したときと、一覧が古くなったときに、提供元の /models を読みます。一覧を返さない提供元ではオフにします。',
                    onChanged: (v) => app.providers.save(config.copyWith(autoFetchModels: v)),
                  ),
                  rows.toggleLike(
                    title: 'キャッシュの印',
                    value: config.promptCache,
                    info: '同じ会話のリクエストに同じ印（${config.promptCacheField}）を付けて送ります。OpenAI など、この印でキャッシュの当たりを良くできる提供元向けです。'
                        '提供元が自分で行うキャッシュは、オフにしても止まりません。知らない項目を断るサーバーでは、断られたら自動でオフにします。既定：オフ',
                    onChanged: (v) => app.providers.save(config.copyWith(promptCache: v)),
                  ),
                  SettingRow(
                    title: '通信方式',
                    subtitle: config.api == ProviderApi.responses ? 'Responses（/responses）' : 'Chat Completions',
                    dynamicNote: true,
                    info: 'OpenAI 互換の API の呼び方です。Responses を選ぶと background などの項目も使えます（編集の画面で切り替えます）。',
                    trailing: SoftButton(label: '接続を編集', height: 32, onTap: () => openProviderEditor(context, app, config)),
                  ),
                  SettingRow(
                    title: 'このプロバイダを削除',
                    info: '保存した API キーも消えます。元に戻せません。',
                    last: true,
                    trailing: SoftButton(key: const ValueKey('provider-delete'), label: '削除', height: 32, onTap: () async {
                      final gone = await confirmDeleteProvider(context, app, config);
                      if (gone) widget.onGone();
                    }),
                  ),
                ],
              ),
            ],
          ),
        ],
      ),
    );
  }

  SettingsRows get rows => widget.rows;

  List<Widget> _modelsSection(BuildContext context, ProviderConfig config, AppSettings s) {
    final c = context.c;
    final reading = app.isReadingModelList(config.id);
    final all = config.knownIds;
    final query = _query.text.trim().toLowerCase();
    var ids = [
      for (final id in all)
        if ((query.isEmpty || id.toLowerCase().contains(query)) && (!_onlyOn || modelEnabled(s, config.id, id))) id,
    ];
    final more = ids.length > _shown;
    if (more) ids = ids.sublist(0, _shown);
    return [
      SectionTitle(
        'モデル',
        info: '使うモデルを選びます。オンのモデルだけが、モデルの選択に出ます。オフにしても、設定は残ります。'
            '選んだモデルは「設定済み」になり、パラメータとプロンプトをモデルごとに保存できます。',
      ),
      SettingsCard(
        children: [
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 8),
            child: Row(children: [
              // the list of a shared provider is what the grant says: reading it again would use the owner's budget
              SoftButton(key: const ValueKey('provider-fetch-models'), label: reading ? '読み込み中…' : '一覧を取得', svg: ArceSvg.retry, height: 36, onTap: reading || _shared ? null : _fetch),
              const SizedBox(width: 8),
              SoftButton(label: '追加', svg: ArceSvg.plus, height: 36, onTap: _addModel),
              const Spacer(),
              Text('${all.length} 件', style: ts(context, 11, color: c.muted)),
            ]),
          ),
          if (all.length > 8)
            Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: Row(children: [
                Expanded(
                  child: ArceTextField(
                    key: const ValueKey('provider-model-search'),
                    controller: _query,
                    onChanged: (_) => setState(() => _shown = 30),
                    style: ts(context, 12),
                    decoration: InputDecoration(
                      isDense: true,
                      hintText: 'モデルを検索',
                      hintStyle: ts(context, 12, color: c.faint),
                      prefixIcon: Padding(padding: const EdgeInsets.all(11), child: ArceIcon(ArceSvg.search, size: 14, color: c.muted)),
                      prefixIconConstraints: const BoxConstraints(minWidth: 36, minHeight: 36),
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                FilterChip(
                  key: const ValueKey('provider-only-on'),
                  label: Text('オンのみ', style: ts(context, 11)),
                  selected: _onlyOn,
                  onSelected: (v) => setState(() => _onlyOn = v),
                ),
              ]),
            ),
          if (all.length > 30)
            Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: Wrap(spacing: 8, children: [
                SoftButton(label: 'すべてオン', height: 32, onTap: () => _setAll(true)),
                SoftButton(label: 'すべてオフ', height: 32, onTap: () => _setAll(false)),
              ]),
            ),
          if (all.isEmpty)
            SettingsNote(reading ? '読み込んでいます…' : 'モデルがまだありません。「一覧を取得」で提供元の一覧を読むか、「追加」で名前を入れてください。', warning: !reading),
          for (var i = 0; i < ids.length; i++)
            _ModelRow(
              key: ValueKey('model-row-${ids[i]}'),
              app: app,
              config: config,
              id: ids[i],
              on: modelEnabled(s, config.id, ids[i]),
              // a model of an upstream of a gateway answers through the provider derived from this one
              inUse: app.providers.isCloud && app.providers.ownerOf(app.providers.activeId) == config.id && app.providers.activeModelId == ids[i],
              last: i == ids.length - 1 && !more,
              onSwitch: (v) => _setModelOn(ids[i], v),
              onPick: () async {
                if (await app.providers.selectModel(config.id, ids[i])) app.showToast('${config.label} · ${ids[i]} で答えます');
              },
              onEdit: () async {
                final saved = config.resolveModel(ids[i]);
                if (saved == null) return;
                await showModalBottomSheet<void>(
                  context: context,
                  isScrollControlled: true,
                  builder: (context) => ModelEditor(app: app, provider: config, model: saved),
                );
                if (mounted) setState(() {});
              },
            ),
          if (more)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 8),
              child: SoftButton(label: 'さらに表示', height: 36, onTap: () => setState(() => _shown += 30)),
            ),
        ],
      ),
      if (_note != null)
        SettingsNote(_note!)
      else if (app.providers.keyProblem != null)
        SettingsNote(app.providers.keyProblem!),
    ];
  }
}

/// A switch row that is not a key of the settings (a property of the provider).
extension on SettingsRows {
  Widget toggleLike({required String title, required bool value, required Future<void> Function(bool) onChanged, String? info}) => SettingRow(
        title: title,
        info: info,
        trailing: ArceSwitch(label: title, value: value, onChanged: (v) => unawaited(onChanged(v))),
      );
}

/// A title with a field under it that is saved when the person is done (Enter, a tap elsewhere, or the button).
class _CommitRow extends StatelessWidget {
  const _CommitRow({
    required this.title,
    required this.controller,
    required this.hint,
    required this.onCommit,
    this.info,
    this.focus,
    this.obscure = false,
    this.actionLabel,
    this.below,
    this.readOnly = false,
  });

  final String title;
  final String? info;

  /// The value is shown but cannot be changed.
  final bool readOnly;
  final TextEditingController controller;
  final FocusNode? focus;
  final String hint;
  final bool obscure;
  final Future<void> Function() onCommit;
  final String? actionLabel;
  final Widget? below;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return SettingsRowFrame(
      title: title,
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Row(children: [
          Flexible(child: Text(title, style: ts(context, 12, weight: FontWeight.w600, height: 1.35))),
          if (info != null) InfoButton(info!, label: '$titleの説明'),
        ]),
        Row(children: [
          Expanded(
            child: ArceTextField(
              key: ValueKey('commit-$title'),
              controller: controller,
              focusNode: focus,
              obscure: obscure,
              readOnly: readOnly,
              onSubmitted: (_) => onCommit(),
              style: ts(context, 12),
              decoration: InputDecoration(
                isDense: true,
                hintText: hint,
                hintStyle: ts(context, 12, color: c.faint),
                filled: true,
                fillColor: c.surface2,
                contentPadding: const EdgeInsets.symmetric(horizontal: 10, vertical: 11),
                constraints: BoxConstraints(minHeight: context.touch(40)),
              ),
            ),
          ),
          if (actionLabel != null) ...[
            const SizedBox(width: 8),
            ListenableBuilder(
              listenable: controller,
              builder: (context, _) => SoftButton(label: actionLabel!, height: 40, onTap: controller.text.trim().isEmpty ? null : onCommit),
            ),
          ],
        ]),
        ?below,
        const SizedBox(height: 4),
      ]),
    );
  }
}

/// What the owner gave a shared provider, from what the sharing page already knows (nothing is asked of the network):
/// what is left of the budget and when the access ends.
class _SharedStanding extends StatelessWidget {
  const _SharedStanding({required this.providerId});

  final String providerId;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return ValueListenableBuilder<SharingController>(
      valueListenable: SharingBackend.listenable,
      builder: (context, controller, _) => ListenableBuilder(
        listenable: controller,
        builder: (context, _) {
          SharedProvider? grant;
          for (final p in controller.state.sharedWithMe) {
            if (p.providerId == providerId) grant = p;
          }
          Widget value(String text, Key key) => ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 190),
                child: Text(text, key: key, textAlign: TextAlign.right, style: ts(context, 12, weight: FontWeight.w600, color: c.ink)),
              );
          final left = grant?.remainingTokens;
          final budget = grant?.budgetTokens;
          final budgetText = grant == null
              ? '分かりません'
              : left == null || budget == null
                  ? 'まだ分かりません'
                  : '${formatTokens(left)} / ${formatTokens(budget)}';
          final expires = grant?.expiresAt;
          return Column(children: [
            SettingRow(
              title: 'オーナー',
              info: 'この provider を共有している人です。モデルと予算は、その人が決めています。',
              trailing: value(grant == null || grant.ownerName.isEmpty ? '—' : grant.ownerName, const ValueKey('shared-owner')),
            ),
            SettingRow(
              title: '残りの予算',
              info: '今の期間に、あと使えるトークンの数と、全体の予算です。共有ページで最新にできます（ここでは問い合わせません）。',
              trailing: value(budgetText, const ValueKey('shared-remaining')),
            ),
            SettingRow(
              title: '期限',
              info: '共有が終わる日時です。それまでの間、オーナーの予算の中で使えます。',
              trailing: value(grant == null ? '分かりません' : (expires == null ? 'なし' : formatWhen(expires)), const ValueKey('shared-expires')),
            ),
          ]);
        },
      ),
    );
  }
}

/// One model of the list: its switch, its name with what it can do, and the buttons to use it and to edit it.
class _ModelRow extends StatelessWidget {
  const _ModelRow({
    super.key,
    required this.app,
    required this.config,
    required this.id,
    required this.on,
    required this.inUse,
    required this.last,
    required this.onSwitch,
    required this.onPick,
    required this.onEdit,
  });

  final AppController app;
  final ProviderConfig config;
  final String id;
  final bool on;
  final bool inUse;
  final bool last;
  final ValueChanged<bool> onSwitch;
  final VoidCallback onPick;
  final VoidCallback onEdit;

  static String _tokens(int n) => n >= 1000000 ? '${(n / 1000000).toStringAsFixed(n % 1000000 == 0 ? 0 : 1)}M' : n >= 1000 ? '${(n / 1000).round()}k' : '$n';

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final saved = config.modelById(id);
    final model = config.resolveModel(id);
    final info = config.catalogInfo(id);
    final context0 = model?.contextTokens ?? info?.contextTokens;
    final mark = app.modelMarks.of(config.id, id);
    final blocked = mark != null && mark.availability == ModelAvailability.blocked;
    final chips = <String>[
      if (context0 != null) _tokens(context0),
      if (info?.tools == true) 'ツール',
      if (VisionInference.supports(config, id, app.providers.expandedProviders)) '画像',
      if (info?.reasoning == true || (model != null && model.thinking.format.name != 'none')) '思考',
      if (saved != null) '設定済み',
    ];
    return SettingsRowFrame(
      title: id,
      last: last,
      child: Row(children: [
        ArceSwitch(key: ValueKey('model-switch-$id'), label: '$id を一覧に出す', value: on, onChanged: onSwitch),
        const SizedBox(width: 6),
        Expanded(
          child: InkWell(
            onTap: onPick,
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 4),
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text(id, maxLines: 2, overflow: TextOverflow.ellipsis, style: ts(context, 12, weight: inUse ? FontWeight.w700 : FontWeight.w500, color: on ? (inUse ? c.accent : c.ink) : c.faint)),
                if (chips.isNotEmpty || blocked)
                  Padding(
                    padding: const EdgeInsets.only(top: 3),
                    child: Wrap(spacing: 4, runSpacing: 3, children: [
                      for (final chip in chips) _Chip(chip),
                      if (blocked) Tooltip(message: mark.reason, child: _Chip('使えません', key: const ValueKey('model-blocked'), color: c.red)),
                    ]),
                  ),
              ]),
            ),
          ),
        ),
        if (inUse) StatusLabel('使用中', color: c.toggleOn) else SoftButton(label: '使う', height: 32, onTap: on ? onPick : null),
        IconTap(svg: ArceSvg.pencil, onTap: onEdit, tooltip: '$id を編集', size: 15),
      ]),
    );
  }
}

/// A small label on a model: what it can do.
class _Chip extends StatelessWidget {
  const _Chip(this.text, {super.key, this.color});
  final String text;
  final Color? color;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
      decoration: BoxDecoration(border: Border.all(color: color ?? c.line), borderRadius: BorderRadius.circular(ArceColors.radius)),
      child: Text(text, style: ts(context, 11, color: color ?? c.muted)),
    );
  }
}

/// 「モデルを追加」: the name of a model. The dialog owns its text box, so the box lives as long as the dialog is
/// drawn, its closing animation included (a box thrown away on the answer broke the frames after it).
class _AddModelDialog extends StatefulWidget {
  const _AddModelDialog();

  @override
  State<_AddModelDialog> createState() => _AddModelDialogState();
}

class _AddModelDialogState extends State<_AddModelDialog> {
  final _controller = TextEditingController();

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
        title: const Text('モデルを追加'),
        content: ArceTextField(controller: _controller, autofocus: true, decoration: const InputDecoration(labelText: 'モデル名', hintText: 'gpt-4o-mini')),
        actions: [
          TextButton(onPressed: () => Navigator.of(context).pop(), child: const Text('やめる')),
          TextButton(onPressed: () => Navigator.of(context).pop(_controller.text.trim()), child: const Text('追加')),
        ],
      );
}
