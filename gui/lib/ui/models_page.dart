import 'dart:io';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';

import '../core/hub_ranking.dart';
import '../core/model_catalog.dart';
import '../services/app_controller.dart';
import '../services/model_manager.dart';
import 'app_scope.dart';
import 'chat_widgets.dart';
import 'settings_kit.dart' show ArceDisclosure, GuideChip;
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

class ModelsPage extends StatefulWidget {
  const ModelsPage({super.key});

  @override
  State<ModelsPage> createState() => _ModelsPageState();
}

class _ModelsPageState extends State<ModelsPage> {
  final _fits = <String, bool>{};

  /// The size button that is on.
  HubSizeRange _range = HubSizeRange.upTo1b;

  /// How many of the ranking are shown (more on もっと見る).
  int _shown = 10;
  AppController? _app;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final app = ArceScope.of(context);
    if (_app != app) {
      _app = app;
      _checkFits();
    }
  }

  Future<void> _checkFits() async {
    final app = _app!;
    for (final spec in app.models.catalog) {
      final ok = await app.models.fits(spec);
      if (!mounted) return;
      setState(() => _fits[spec.id] = ok);
    }
  }

  @override
  Widget build(BuildContext context) {
    final app = ArceScope.of(context);
    return ListenableBuilder(
      listenable: Listenable.merge([app.models, app.settings]),
      builder: (context, _) {
        final models = app.models;
        final c = context.c;
        final loaded = models.isLoaded;
        final forced = app.settings.value.forceExecution;
        final ranked = models.hubRanking[_range] ?? const <HubRankedModel>[];
        final extras = [
          for (final f in models.installed)
            if (ModelCatalog.byFileName(f.uri.pathSegments.last) == null && !_hubOwns(models, f)) f,
        ];
        return SingleChildScrollView(
          padding: const EdgeInsets.fromLTRB(14, 16, 14, 24),
          child: PageColumn(
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              const PageHeading('モデル管理', '端末で使うローカルAIモデルを選択します。'),
              if (!models.supported)
                _Alert(
                  title: 'このOSでは、モデルを読み込めません',
                  text: 'ローカルモデルのダウンロード・ファイルからの追加・整合性の確認・削除はできます。読み込み（推論）は Android 版だけです。このOSの会話は、オンラインモデルかデモ応答です。',
                  tone: BannerTone.info,
                )
              else if (!loaded && models.busy == null)
                _Alert(
                  title: 'モデルが読み込まれていません',
                  text: '「基本モデルを追加」で小さなモデルを取得して、すぐに会話を始められます。',
                  tone: BannerTone.info,
                ),
              ArceCard(
                child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                  Row(children: [
                    Expanded(
                      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                        Text('現在の実行状態', style: ts(context, 15, weight: FontWeight.w600)),
                        const SizedBox(height: 2),
                        Text(
                          loaded
                              ? '${models.loadedName} · ${models.backend ?? ''}'
                              : 'ローカルモデル未導入 · デモ応答のみ',
                          style: ts(context, 12, color: c.faint),
                        ),
                      ]),
                    ),
                    StatusLabel(loaded ? '接続済み' : '未接続', color: loaded ? c.toggleOn : c.muted),
                  ]),
                  if (models.busy != null)
                    Padding(
                      padding: const EdgeInsets.only(top: 10),
                      child: Row(children: [
                        const SizedBox(width: 14, height: 14, child: CircularProgressIndicator(strokeWidth: 2)),
                        const SizedBox(width: 8),
                        Expanded(child: Text(models.busy!, style: ts(context, 12, color: c.muted))),
                      ]),
                    ),
                  if (models.error != null)
                    Padding(
                      padding: const EdgeInsets.only(top: 10),
                      child: Text(models.error!, style: ts(context, 12, color: c.red, height: 1.5)),
                    ),
                  if (!loaded && models.busy == null)
                    Padding(
                      padding: const EdgeInsets.only(top: 12),
                      child: PrimaryButton(
                        label: '${models.supported ? '基本モデルを追加' : '基本モデルをダウンロード'}（${models.basic.displayName}・約${formatGb(models.basic.fileBytes)}）',
                        svg: ArceSvg.bolt,
                        height: 40,
                        onTap: models.addBasicModel,
                      ),
                    ),
                  if (loaded)
                    Padding(
                      padding: const EdgeInsets.only(top: 10),
                      child: Align(alignment: Alignment.centerLeft, child: SoftButton(label: 'モデルを解放', onTap: models.unload)),
                    ),
                ]),
              ),
              if (models.memoryWarning != null) _MemoryWarningCard(models: models),
              Padding(
                padding: const EdgeInsets.fromLTRB(2, 18, 2, 6),
                child: Row(children: [
                  Expanded(child: Text('モデル一覧（Hugging Face のダウンロード数順）', style: ts(context, 12, weight: FontWeight.w700))),
                  if (models.hubLoading)
                    const SizedBox(width: 14, height: 14, child: CircularProgressIndicator(strokeWidth: 2))
                  else
                    IconTap(key: const ValueKey('hub-refresh'), svg: ArceSvg.retry, tooltip: '一覧を取り直す', size: 18, onTap: models.refreshHubRanking),
                ]),
              ),
              Wrap(spacing: 6, runSpacing: 6, children: [
                for (final range in HubSizeRange.values)
                  GuideChip(
                    key: ValueKey('hub-range-${range.name}'),
                    text: range.label,
                    on: range == _range,
                    onTap: () => setState(() {
                      _range = range;
                      _shown = 10;
                    }),
                  ),
              ]),
              const SizedBox(height: 6),
              Text(
                [
                  if (models.hubError != null) models.hubError!,
                  if (ranked.isEmpty && !models.hubLoading) 'まだ一覧がありません。下の組み込みのモデルを使えます。',
                  if (models.hubRankingAt != null) '${_when(models.hubRankingAt!)}に取得 · 公式と主要な量子化元のみ（設定で変更）',
                ].join('\n'),
                key: const ValueKey('hub-note'),
                style: ts(context, 11, color: models.hubError != null ? c.amber : c.muted, height: 1.5),
              ),
              const SizedBox(height: 8),
              for (final model in ranked.take(_shown))
                _HubModelCard(key: ValueKey('hub-${model.repo}'), models: models, model: model, forced: forced),
              if (ranked.length > _shown)
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: SoftButton(label: 'もっと見る（あと ${ranked.length - _shown} 件）', onTap: () => setState(() => _shown += 10)),
                ),
              if (ranked.isEmpty)
                for (final spec in models.catalog)
                  _ModelCard(models: models, spec: spec, fits: forced || (_fits[spec.id] ?? true))
              else
                ArceDisclosure(
                  id: 'models.builtin',
                  label: '組み込みのモデル',
                  hint: 'Qwen3 · GGUF / LiteRT-LM',
                  children: [
                    for (final spec in models.catalog)
                      _ModelCard(models: models, spec: spec, fits: forced || (_fits[spec.id] ?? true)),
                  ],
                ),
              for (final file in extras) _ImportedCard(models: models, file: file),
              Padding(
                  padding: const EdgeInsets.only(top: 4, bottom: 10),
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: SoftButton(
                      label: 'ファイルから追加（.gguf / .litertlm）',
                      svg: ArceSvg.plus,
                      onTap: () async {
                        final file = await FilePicker.pickFile(type: FileType.any);
                        final path = file?.path;
                        if (path == null) return;
                        if (!path.endsWith('.gguf') && !path.endsWith('.litertlm')) {
                          app.showToast('.gguf または .litertlm のファイルを選んでください');
                          return;
                        }
                        await models.import(path);
                      },
                    ),
                  ),
                ),
              const InfoBox('モデルのサイズ・RAM使用量は量子化方式や設定によって変わります。ダウンロードしたモデルはこの端末に保存され、アプリをアンインストールすると消えます。'),
            ]),
          ),
        );
      },
    );
  }
}

/// "3 分前" / "2 時間前" / "12/16 4:10".
String _when(DateTime at) {
  final ago = DateTime.now().difference(at);
  if (ago.inMinutes < 1) return 'さっき';
  if (ago.inMinutes < 60) return '${ago.inMinutes} 分前';
  if (ago.inHours < 24) return '${ago.inHours} 時間前';
  return '${at.month}/${at.day} ${at.hour}:${at.minute.toString().padLeft(2, '0')}';
}

/// Whether [file] is the file of a model the ranking shows (so it is not listed again as an imported one).
bool _hubOwns(ModelManager models, File file) {
  final name = file.uri.pathSegments.last;
  for (final list in models.hubRanking.values) {
    for (final model in list) {
      if (models.hubFileOf(model)?.fileName == name) return true;
    }
  }
  return false;
}

/// 4.0 -> "4", 0.6 -> "0.6".
String _params(double b) => b == b.roundToDouble() ? '${b.toInt()}' : '$b';

/// "1.2万" / "350万" downloads.
String _count(int n) => n >= 10000 ? '${(n / 10000).toStringAsFixed(n >= 1000000 ? 0 : 1)}万' : '$n';

/// One repository of the ranking: its files are read when it is shown; the file that fits this device is offered,
/// and the others are a tap away.
class _HubModelCard extends StatefulWidget {
  const _HubModelCard({super.key, required this.models, required this.model, required this.forced});

  final ModelManager models;
  final HubRankedModel model;
  final bool forced;

  @override
  State<_HubModelCard> createState() => _HubModelCardState();
}

class _HubModelCardState extends State<_HubModelCard> {
  bool _files = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) widget.models.loadHubFiles(widget.model);
    });
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final models = widget.models;
    final model = widget.model;
    final header = Text(
      '${model.author} · ${_count(model.downloads)} ダウンロード${model.paramsB == null ? '' : ' · ${_params(model.paramsB!)}B'}',
      style: ts(context, 11, color: c.muted),
    );
    final spec = models.hubSpec(model);
    if (spec == null) {
      final known = models.hubFiles[model.repo];
      return ArceCard(
        margin: const EdgeInsets.only(bottom: 8),
        padding: const EdgeInsets.all(12),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          header,
          const SizedBox(height: 3),
          Text(model.displayName, style: ts(context, 15, weight: FontWeight.w600)),
          const SizedBox(height: 3),
          Text(known == null ? 'ファイルを調べています…' : 'このリポジトリには使える GGUF がありません', style: ts(context, 12, color: c.muted)),
        ]),
      );
    }
    final files = models.hubFiles[model.repo] ?? const <HubFile>[];
    final fits = widget.forced || models.hubFits(spec);
    return _ModelCard(
      models: models,
      spec: spec,
      fits: fits,
      header: header,
      below: files.length < 2
          ? null
          : Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              InkWell(
                key: ValueKey('hub-files-${model.repo}'),
                onTap: () => setState(() => _files = !_files),
                child: Padding(
                  padding: const EdgeInsets.symmetric(vertical: 4),
                  child: Text(
                    _files ? 'ファイルを閉じる' : '${spec.fileName.split('.').first.split('-').last} を自動で選びました · ほかのファイル（${files.length - 1}）',
                    style: ts(context, 11, color: c.accent),
                  ),
                ),
              ),
              if (_files)
                Wrap(spacing: 6, runSpacing: 6, children: [
                  for (final f in files)
                    GuideChip(
                      key: ValueKey('hub-file-${f.path}'),
                      text: '${f.quant ?? f.fileName} ${formatGb(f.bytes)}',
                      on: f.path == spec.fileName,
                      onTap: () => models.chooseHubFile(model, f),
                    ),
                ]),
            ]),
    );
  }
}

class _Alert extends StatelessWidget {
  const _Alert({required this.title, required this.text, this.tone = BannerTone.warning});
  final String title;
  final String text;
  final BannerTone tone;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    // the card of a tool's result: a 1 dp border, a warning has its colour in the border and the title
    final warning = tone == BannerTone.warning;
    return Container(
      width: double.infinity,
      margin: const EdgeInsets.only(bottom: 12),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: c.surface,
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        border: Border.all(color: warning ? c.amber.withValues(alpha: .45) : c.line),
      ),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Text(title, style: ts(context, 13, weight: FontWeight.w700, color: warning ? c.amber : c.ink)),
        const SizedBox(height: 3),
        Text(text, style: ts(context, 13, color: warning ? c.amber : c.muted, height: 1.65)),
      ]),
    );
  }
}

class _MemoryWarningCard extends StatelessWidget {
  const _MemoryWarningCard({required this.models});
  final ModelManager models;

  @override
  Widget build(BuildContext context) {
    final w = models.memoryWarning!;
    final c = context.c;
    return ArceCard(
      borderColor: c.amber.withValues(alpha: .45),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Text('メモリが足りない可能性があります', style: ts(context, 13, weight: FontWeight.w700, color: c.amber)),
        const SizedBox(height: 6),
        Text(
          '${w.file.uri.pathSegments.last} の推定使用量は ${formatGb(w.estimatedBytes)}、空きメモリは ${formatGb(w.availableBytes)} です。'
          '設定は自動では変更しません。続けるか、コンテキスト長などを下げてからやり直してください。',
          style: ts(context, 13, color: c.amber, height: 1.65),
        ),
        const SizedBox(height: 10),
        Row(children: [
          SoftButton(label: 'キャンセル', onTap: models.dismissMemoryWarning),
          const SizedBox(width: 8),
          PrimaryButton(label: 'このまま読み込む', onTap: () => models.load(w.file, confirmed: true)),
        ]),
      ]),
    );
  }
}

class _ModelCard extends StatelessWidget {
  const _ModelCard({required this.models, required this.spec, required this.fits, this.header, this.below});

  final ModelManager models;
  final ModelSpec spec;
  final bool fits;

  /// Above the name (who published it, how many downloads), for a model of the ranking.
  final Widget? header;

  /// Under the card's text (the other files of the repository).
  final Widget? below;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final app = ArceScope.of(context);
    final file = models.fileOf(spec);
    final selected = models.loadedPath == file.path;
    final state = models.downloadStateOf(spec);
    final ctx = app.settings.value.contextLength;
    final ram = MemoryEstimator.totalBytes(spec, ctx, app.settings.value.kvCache);
    // a download works on every platform; loading (the button of an installed model) only where the engine runs
    final usable = fits || state is DownloadInstalled;
    return Opacity(
      opacity: fits ? 1 : .55,
      child: Container(
        margin: const EdgeInsets.only(bottom: 8),
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(ArceColors.cardRadius),
          // the model in use: the row of the history that is open (a lighter fill and a lighter border)
          color: selected ? c.selected : c.surface,
          border: Border.all(color: selected ? c.controlBorder : c.line),
        ),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                if (header != null) ...[header!, const SizedBox(height: 3)],
                Text(spec.displayName, style: ts(context, 15, weight: FontWeight.w600)),
                const SizedBox(height: 3),
                Text(
                  '${formatGb(spec.fileBytes)} · 推定RAM ${formatGb(ram)}（ctx $ctx）\n'
                  '${spec.format == ModelFormat.gguf ? 'GGUF · llama.cpp' : 'LiteRT-LM'}${spec.npuSoc != null ? ' · NPU' : ''}'
                  '${fits ? '' : '\nこの端末のメモリでは動作しない可能性があります（強制実行で解除）'}',
                  style: ts(context, 12, color: c.muted, height: 1.5),
                ),
              ]),
            ),
            const SizedBox(width: 8),
            _action(context, state, selected, usable, file),
          ]),
          if (below != null) Padding(padding: const EdgeInsets.only(top: 6), child: below!),
          if (state is DownloadRunning) ...[
            const SizedBox(height: 10),
            LinearProgressIndicator(
              value: state.total == 0 ? null : (state.done / state.total).clamp(0.0, 1.0),
              minHeight: 4,
              borderRadius: BorderRadius.circular(ArceColors.radius),
              backgroundColor: c.surface3,
            ),
            const SizedBox(height: 4),
            Text('${formatGb(state.done)} / ${formatGb(state.total)}', style: ts(context, 11, color: c.muted)),
          ],
          if (state is DownloadPaused && state.reason != null)
            Padding(padding: const EdgeInsets.only(top: 8), child: Text(state.reason!, style: ts(context, 12, color: c.red, height: 1.5))),
          if (state is DownloadFailed)
            Padding(padding: const EdgeInsets.only(top: 8), child: Text(state.reason, style: ts(context, 12, color: c.red, height: 1.5))),
        ]),
      ),
    );
  }

  Widget _action(BuildContext context, DownloadState state, bool selected, bool usable, File file) {
    final c = context.c;
    switch (state) {
      case DownloadInstalled():
        return Column(crossAxisAlignment: CrossAxisAlignment.end, children: [
          SoftButton(
            label: selected ? '使用中' : (models.supported ? '読み込み' : 'Android のみ'),
            onTap: !models.supported || selected ? null : () => models.load(file),
          ),
          if (!selected)
            Padding(
              padding: const EdgeInsets.only(top: 6),
              child: Row(mainAxisSize: MainAxisSize.min, children: [
                _TextAction('整合性', () => models.verify(spec)),
                const SizedBox(width: 10),
                _TextAction('削除', () => models.delete(file, spec: spec)),
              ]),
            ),
        ]);
      case DownloadRunning():
        return SoftButton(label: '一時停止', onTap: () => models.pauseDownload(spec));
      case DownloadPaused():
        return Column(crossAxisAlignment: CrossAxisAlignment.end, children: [
          PrimaryButton(label: '再開', onTap: () => models.startDownload(spec)),
          Padding(
            padding: const EdgeInsets.only(top: 6),
            child: _TextAction('破棄', () => models.discardPartial(spec)),
          ),
        ]);
      case DownloadVerifying():
        return Row(mainAxisSize: MainAxisSize.min, children: [
          const SizedBox(width: 14, height: 14, child: CircularProgressIndicator(strokeWidth: 2)),
          const SizedBox(width: 6),
          Text('確認中', style: ts(context, 12, color: c.muted)),
        ]);
      case DownloadFailed():
        return PrimaryButton(label: '再試行', onTap: usable ? () => models.startDownload(spec) : null);
      case DownloadIdle():
        return PrimaryButton(label: 'ダウンロード', onTap: usable ? () => models.startDownload(spec) : null);
    }
  }
}

class _ImportedCard extends StatelessWidget {
  const _ImportedCard({required this.models, required this.file});
  final ModelManager models;
  final File file;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final name = file.uri.pathSegments.last;
    final selected = models.loadedPath == file.path;
    return ArceCard(
      margin: const EdgeInsets.only(bottom: 8),
      padding: const EdgeInsets.all(12),
      borderColor: selected ? c.accent : null,
      radius: 14,
      child: Row(children: [
        Expanded(
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Text(name, style: ts(context, 12, weight: FontWeight.w700)),
            const SizedBox(height: 3),
            Text('取り込み済みのファイル', style: ts(context, 12, color: c.muted)),
          ]),
        ),
        SoftButton(
          label: selected ? '使用中' : (models.supported ? '読み込み' : 'Android のみ'),
          onTap: selected || !models.supported ? null : () => models.load(file),
        ),
        const SizedBox(width: 8),
        if (!selected) _TextAction('削除', () => models.delete(file)),
      ]),
    );
  }
}

class _TextAction extends StatelessWidget {
  const _TextAction(this.label, this.onTap);
  final String label;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => InkWell(
        onTap: onTap,
        child: Text(label, style: ts(context, 12, weight: FontWeight.w600, color: context.c.accent)),
      );
}
