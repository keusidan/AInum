import 'dart:convert';

import 'http_get.dart';
import 'model_catalog.dart';

/// The size buttons of the model list: a range of parameters (in billions), as the Hub's `num_parameters` filter
/// takes it.
enum HubSizeRange {
  upTo1b('〜1B', null, 1),
  b1to5('1〜5B', 1, 5),
  b5to10('5〜10B', 5, 10),
  b10to20('10〜20B', 10, 20);

  const HubSizeRange(this.label, this.minB, this.maxB);

  final String label;
  final int? minB;
  final int maxB;

  /// `min:1B,max:5B` (or `max:1B`).
  String get query => [if (minB != null) 'min:${minB}B', 'max:${maxB}B'].join(',');

  static HubSizeRange? byName(String name) {
    for (final r in values) {
      if (r.name == name) return r;
    }
    return null;
  }
}

/// One repository of the ranking.
class HubRankedModel {
  const HubRankedModel({required this.repo, required this.downloads, this.pipelineTag});

  /// `unsloth/Qwen3-0.6B-GGUF`
  final String repo;
  final int downloads;
  final String? pipelineTag;

  String get author => repo.split('/').first;
  String get name => repo.split('/').last;

  /// The name without the `-GGUF` that the quantizers add.
  String get displayName => name.replaceFirst(RegExp(r'[-_.]?gguf$', caseSensitive: false), '');

  /// The parameters in billions, read from the name (`Qwen3-0.6B`, `gemma-3-270m`).
  double? get paramsB {
    final b = RegExp(r'(?<![a-zA-Z])(\d+(?:\.\d+)?)[bB](?![a-zA-Z])').firstMatch(name);
    if (b != null) return double.tryParse(b.group(1)!);
    final m = RegExp(r'(?<![a-zA-Z])(\d+(?:\.\d+)?)[mM](?![a-zA-Z])').firstMatch(name);
    if (m != null) return (double.tryParse(m.group(1)!) ?? 0) / 1000;
    return null;
  }

  Map<String, Object?> toJson() => {'id': repo, 'd': downloads, if (pipelineTag != null) 't': pipelineTag};

  static HubRankedModel? fromJson(Object? json) {
    if (json is! Map) return null;
    final id = json['id'];
    if (id is! String || !id.contains('/')) return null;
    final downloads = json['downloads'] ?? json['d'];
    final tag = json['pipeline_tag'] ?? json['t'];
    return HubRankedModel(repo: id, downloads: downloads is num ? downloads.toInt() : 0, pipelineTag: tag is String ? tag : null);
  }
}

/// A GGUF file of a repository.
class HubFile {
  const HubFile(this.path, this.bytes);

  final String path;
  final int bytes;

  String get fileName => path.split('/').last;

  /// `Q4_K_M`, `Q8_0`, `IQ4_XS`, `F16`, … read from the file name; null when it names none.
  String? get quant {
    final m = RegExp(r'(?:^|[-_.])((?:I?Q\d+(?:_[A-Z0-9]+)*)|BF16|F16|F32)(?=[-_.])', caseSensitive: false).firstMatch(fileName);
    return m?.group(1)?.toUpperCase();
  }

  /// Weights this app can download and load: a top-level `.gguf`, not a vision projector, not a multi-token
  /// prediction head (`mtp-…`, which only helps its main model and cannot run alone), not one part of a file split
  /// in several.
  bool get usable =>
      !path.contains('/') &&
      fileName.toLowerCase().endsWith('.gguf') &&
      !fileName.toLowerCase().contains('mmproj') &&
      !RegExp(r'(?:^|[-_.])mtp[-_.]', caseSensitive: false).hasMatch(fileName) &&
      !RegExp(r'-\d{5}-of-\d{5}\.gguf$').hasMatch(fileName);

  /// Not quantized (`F16`, `BF16`, `F32`): left out of the automatic choice.
  bool get unquantized => const {'F16', 'BF16', 'F32'}.contains(quant);
}

/// The model list from the Hugging Face Hub: the GGUF repositories of the trusted authors, by downloads, in one
/// range of sizes. The requests are the Hub's public `api/models` listing and `tree` of a repository.
abstract final class HubRanking {
  /// The official model makers and the main quantizers; the user can edit the list in the settings.
  static const defaultAuthors = [
    'Qwen',
    'google',
    'meta-llama',
    'microsoft',
    'mistralai',
    'ibm-granite',
    'HuggingFaceTB',
    'LiquidAI',
    'deepseek-ai',
    'openai',
    'nvidia',
    'allenai',
    'ggml-org',
    'unsloth',
    'bartowski',
    'lmstudio-community',
  ];

  /// The authors typed in the settings (separated by commas, 、 or spaces); empty means the defaults.
  static List<String> parseAuthors(String text) {
    final out = <String>[];
    for (final a in text.split(RegExp(r'[,、\s]+'))) {
      if (a.isNotEmpty && !out.contains(a)) out.add(a);
    }
    return out.isEmpty ? defaultAuthors : out;
  }

  /// What a chat model is tagged with on the Hub (or nothing); speech, embeddings and rankers are left out.
  static const chatTags = {'text-generation', 'image-text-to-text', 'any-to-any'};

  /// How many repositories the Hub is asked for per range (they are filtered by author afterwards).
  static const fetchLimit = 1000;

  /// How many are kept per range.
  static const keep = 30;

  static String listUrl(HubSizeRange range) =>
      'https://huggingface.co/api/models?filter=gguf&num_parameters=${range.query}&sort=downloads&limit=$fetchLimit'
      '&expand=downloads&expand=pipeline_tag';

  static String treeUrl(String repo) => 'https://huggingface.co/api/models/$repo/tree/main';

  /// The ranking of [range] from the answer of [listUrl]: the repositories of [authors] (case does not matter),
  /// chat models only, by downloads, at most [keep].
  static List<HubRankedModel> parse(String body, {required List<String> authors}) {
    final decoded = jsonDecode(body);
    if (decoded is! List) throw const FormatException('the Hub answered something other than a list');
    final allowed = {for (final a in authors) a.trim().toLowerCase()}..remove('');
    final out = <HubRankedModel>[];
    for (final item in decoded) {
      final model = HubRankedModel.fromJson(item);
      if (model == null) continue;
      if (!allowed.contains(model.author.toLowerCase())) continue;
      final tag = model.pipelineTag;
      if (tag != null && !chatTags.contains(tag)) continue;
      if (tag == null && RegExp(r'embed|rerank|asr|tts|whisper|guard', caseSensitive: false).hasMatch(model.name)) continue;
      out.add(model);
    }
    out.sort((a, b) => b.downloads.compareTo(a.downloads));
    return out.take(keep).toList();
  }

  static Future<List<HubRankedModel>> fetch(HttpGet get, HubSizeRange range, {required List<String> authors}) async =>
      parse(await get(listUrl(range), const {'Accept': 'application/json'}), authors: authors);

  /// The GGUF files of a repository from the answer of [treeUrl].
  static List<HubFile> parseTree(String body) {
    final decoded = jsonDecode(body);
    if (decoded is! List) throw const FormatException('the Hub answered something other than a list');
    final out = <HubFile>[];
    for (final e in decoded) {
      if (e is! Map || e['type'] == 'directory') continue;
      final path = e['path'];
      final lfs = e['lfs'];
      final size = (lfs is Map ? lfs['size'] : null) ?? e['size'];
      if (path is! String || size is! num) continue;
      final file = HubFile(path, size.toInt());
      if (file.usable) out.add(file);
    }
    out.sort((a, b) => a.bytes.compareTo(b.bytes));
    return out;
  }

  static Future<List<HubFile>> files(HttpGet get, String repo) async =>
      parseTree(await get(treeUrl(repo), const {'Accept': 'application/json'}));

  /// On a tie of size (or when the memory is unknown), these come first.
  static const preferred = ['Q4_K_M', 'Q5_K_M', 'Q8_0'];

  /// The file to offer: the largest quantized one that fits in [memoryBytes] (the file plus a fifth for the
  /// context), or, when the memory is unknown or none fits, the first of [preferred] that the repository has, else
  /// its smallest file.
  static HubFile? pick(List<HubFile> files, {int? memoryBytes}) {
    final quantized = [for (final f in files) if (!f.unquantized) f];
    final pool = quantized.isEmpty ? files : quantized;
    if (pool.isEmpty) return null;
    int rank(HubFile f) {
      final i = preferred.indexOf(f.quant ?? '');
      return i < 0 ? preferred.length : i;
    }

    if (memoryBytes != null) {
      final fitting = [for (final f in pool) if (f.bytes + f.bytes ~/ 5 <= memoryBytes) f];
      if (fitting.isNotEmpty) {
        fitting.sort((a, b) {
          final bySize = b.bytes.compareTo(a.bytes);
          return bySize != 0 ? bySize : rank(a).compareTo(rank(b));
        });
        return fitting.first;
      }
    }
    for (final q in preferred) {
      for (final f in pool) {
        if (f.quant == q) return f;
      }
    }
    return pool.first;
  }

  /// A catalog entry for one file of the ranking, so that it downloads, verifies and loads like the built-in ones.
  /// The layers are unknown, so the memory estimate is the file plus a fifth (see [MemoryEstimator]).
  static ModelSpec spec(HubRankedModel model, HubFile file) => ModelSpec(
        id: 'hub:${model.repo}/${file.path}',
        displayName: '${model.displayName}${file.quant == null ? '' : ' ${file.quant}'}',
        hfRepo: model.repo,
        fileName: file.path,
        fileBytes: file.bytes,
        layers: 0,
        kvHeads: 0,
        headDim: 0,
        thinking: ThinkingSupport.none,
      );
}
