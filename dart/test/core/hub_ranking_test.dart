import 'dart:convert';

import 'package:arce_ai_base/src/core/engine.dart';
import 'package:arce_ai_base/src/core/hub_ranking.dart';
import 'package:arce_ai_base/src/core/model_catalog.dart';
import 'package:test/test.dart';

void main() {
  test('the size ranges are the Hub\'s num_parameters ranges', () {
    expect(HubSizeRange.upTo1b.query, 'max:1B');
    expect(HubSizeRange.b1to5.query, 'min:1B,max:5B');
    expect(HubSizeRange.b10to20.query, 'min:10B,max:20B');
    expect([for (final r in HubSizeRange.values) r.label], ['〜1B', '1〜5B', '5〜10B', '10〜20B']);
    final url = HubRanking.listUrl(HubSizeRange.b1to5);
    expect(url, contains('filter=gguf'));
    expect(url, contains('num_parameters=min:1B,max:5B'));
    expect(url, contains('sort=downloads'));
  });

  test('the ranking keeps the listed authors and chat models, by downloads', () {
    final body = jsonEncode([
      {'id': 'someone/Qwen3-0.6B-abliterated-GGUF', 'downloads': 900000, 'pipeline_tag': 'text-generation'},
      {'id': 'unsloth/Qwen3-0.6B-GGUF', 'downloads': 361474, 'pipeline_tag': 'text-generation'},
      {'id': 'Qwen/Qwen2.5-0.5B-Instruct-GGUF', 'downloads': 797930, 'pipeline_tag': 'text-generation'},
      {'id': 'nvidia/parakeet-tdt-0.6b-v3', 'downloads': 547110, 'pipeline_tag': 'automatic-speech-recognition'},
      {'id': 'ggml-org/embeddinggemma-300M-GGUF', 'downloads': 331766},
      {'id': 'ggml-org/gemma-3-1b-it-GGUF', 'downloads': 653061, 'pipeline_tag': 'image-text-to-text'},
      {'no': 'id'},
    ]);
    final ranked = HubRanking.parse(body, authors: const ['qwen', 'unsloth', 'ggml-org', 'nvidia']);
    expect([for (final m in ranked) m.repo], ['Qwen/Qwen2.5-0.5B-Instruct-GGUF', 'ggml-org/gemma-3-1b-it-GGUF', 'unsloth/Qwen3-0.6B-GGUF']);
    expect(ranked.first.displayName, 'Qwen2.5-0.5B-Instruct');
    expect(ranked.first.paramsB, 0.5);
    expect(const HubRankedModel(repo: 'unsloth/gemma-3-270m-it-GGUF', downloads: 1).paramsB, closeTo(0.27, 1e-9));
    // what is kept round-trips through the stored form
    final back = HubRankedModel.fromJson(ranked.last.toJson())!;
    expect(back.repo, ranked.last.repo);
    expect(back.downloads, ranked.last.downloads);
    expect(() => HubRanking.parse('{}', authors: const ['Qwen']), throwsFormatException);
  });

  test('the files of a repository: top-level GGUF weights only, smallest first', () {
    final body = jsonEncode([
      {'type': 'file', 'path': 'README.md', 'size': 10},
      {'type': 'file', 'path': 'Qwen3-0.6B-Q8_0.gguf', 'size': 5, 'lfs': {'size': 639446688}},
      {'type': 'file', 'path': 'Qwen3-0.6B-Q4_K_M.gguf', 'size': 5, 'lfs': {'size': 396705472}},
      {'type': 'file', 'path': 'Qwen3-0.6B-BF16.gguf', 'size': 5, 'lfs': {'size': 1198182208}},
      {'type': 'file', 'path': 'mmproj-F16.gguf', 'size': 5, 'lfs': {'size': 100}},
      {'type': 'file', 'path': 'mtp-Qwen3-0.6B-Q8_0.gguf', 'size': 5, 'lfs': {'size': 100}},
      {'type': 'file', 'path': 'big-Q4_K_M-00001-of-00002.gguf', 'size': 5, 'lfs': {'size': 100}},
      {'type': 'directory', 'path': 'Q2'},
    ]);
    final files = HubRanking.parseTree(body);
    expect([for (final f in files) f.quant], ['Q4_K_M', 'Q8_0', 'BF16']);
    expect(files.last.unquantized, isTrue);
  });

  test('the authors as typed: commas, 、 or spaces; empty is the defaults', () {
    expect(HubRanking.parseAuthors('unsloth, bartowski、Qwen  google,,unsloth'), ['unsloth', 'bartowski', 'Qwen', 'google']);
    expect(HubRanking.parseAuthors('  '), HubRanking.defaultAuthors);
  });

  group('the automatic file', () {
    const q4 = HubFile('m-Q4_K_M.gguf', 400);
    const q5 = HubFile('m-Q5_K_M.gguf', 400);
    const q8 = HubFile('m-Q8_0.gguf', 640);
    const f16 = HubFile('m-F16.gguf', 1200);
    const iq2 = HubFile('m-IQ2_XS.gguf', 200);
    final files = [iq2, q4, q5, q8, f16];

    test('the largest quantized file that fits, never an unquantized one', () {
      expect(HubRanking.pick(files, memoryBytes: 100000)?.path, q8.path);
      expect(HubRanking.pick(files, memoryBytes: 700)?.path, q4.path, reason: 'Q8_0 needs 768; Q4_K_M wins the tie with Q5_K_M');
      expect(HubRanking.pick(files, memoryBytes: 300)?.path, iq2.path);
    });

    test('with the memory unknown, or nothing fitting: Q4_K_M, then Q5_K_M, then Q8_0, else the smallest', () {
      expect(HubRanking.pick(files)?.path, q4.path);
      expect(HubRanking.pick(files, memoryBytes: 10)?.path, q4.path);
      expect(HubRanking.pick(const [q8, f16])?.path, q8.path);
      expect(HubRanking.pick(const [iq2, f16])?.path, iq2.path);
      expect(HubRanking.pick(const [f16])?.path, f16.path, reason: 'only an unquantized file');
      expect(HubRanking.pick(const []), isNull);
    });
  });

  test('a file of the ranking becomes a catalog entry; its memory is the file plus a fifth', () {
    const model = HubRankedModel(repo: 'unsloth/Qwen3-0.6B-GGUF', downloads: 1);
    const file = HubFile('Qwen3-0.6B-Q4_K_M.gguf', 1000);
    final spec = HubRanking.spec(model, file);
    expect(spec.id, 'hub:unsloth/Qwen3-0.6B-GGUF/Qwen3-0.6B-Q4_K_M.gguf');
    expect(spec.displayName, 'Qwen3-0.6B Q4_K_M');
    expect(spec.hfRepo, 'unsloth/Qwen3-0.6B-GGUF');
    expect(MemoryEstimator.totalBytes(spec, 4096, KvCacheType.f16), 1200);
  });
}
