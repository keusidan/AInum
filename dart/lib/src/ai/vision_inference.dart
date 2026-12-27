import 'provider_config.dart';

/// Whether a model takes images, when the user has not said so in the model's settings.
///
/// The name alone ([ModelConfig.guessVision]) misses most models: a provider's own name for a model
/// (`deepseek-v4.1-flash-1017-unc-fast`) says nothing about images. What the providers' model lists say is
/// better evidence, so it is asked first: the provider's own list, then any provider's model of the same
/// family, whose name is the same or one name with a variant's suffix added to the other
/// (`deepseek-ai/DeepSeek-V4.1-Flash-1017` for `deepseek-v4.1-flash-1017-unc-fast`). The name guess comes last.
abstract final class VisionInference {
  /// What the lists say about model [id] of [config], or null when nothing does. [all] are the providers to
  /// look in for the same family (the provider itself counts too).
  static bool? evidence(
    ProviderConfig config,
    String id,
    Iterable<ProviderConfig> all,
  ) {
    final own = config.catalogInfo(id)?.vision;
    if (own != null) return own;
    final target = _norm(id);
    var bestScore = 0;
    bool? best;
    void consider(String other, bool vision) {
      final score = _family(target, _norm(other));
      if (score == 0 || score < bestScore) return;
      // the closest name wins; between two as close, a list that says images wins
      best = score > bestScore ? vision : (best == true || vision);
      bestScore = score;
    }

    for (final provider in {config, ...all}) {
      for (final m in provider.models) {
        final v = m.vision;
        if (v != null && !(provider.id == config.id && m.id == id))
          consider(m.id, v);
      }
      for (final info in provider.catalog) {
        final v = info.vision;
        if (v != null && !(provider.id == config.id && info.id == id))
          consider(info.id, v);
      }
    }
    return best;
  }

  /// What the chat acts on for model [id] of [config]: the user's choice, else [evidence], else the name guess.
  static bool supports(
    ProviderConfig config,
    String id,
    Iterable<ProviderConfig> all,
  ) =>
      config.modelById(id)?.vision ??
      evidence(config, id, all) ??
      ModelConfig.guessVision(id);

  /// [model] with [ModelConfig.vision] filled from [evidence] when the user has not set it (nothing is saved).
  static ModelConfig resolve(
    ModelConfig model,
    ProviderConfig config,
    Iterable<ProviderConfig> all,
  ) {
    if (model.vision != null) return model;
    final found = evidence(config, model.id, all);
    return found == null ? model : model.copyWith(vision: found);
  }

  /// The model's own name: the last part of its id, in lower case.
  static String _norm(String id) {
    final slash = id.lastIndexOf('/');
    return (slash >= 0 ? id.substring(slash + 1) : id).trim().toLowerCase();
  }

  /// How close two names are as one family: the length of the shorter when they are the same or one is the
  /// other with a suffix after `-`, `_`, `.` or `:`; 0 otherwise, and for names too short to tell anything.
  static int _family(String a, String b) {
    if (a.isEmpty || b.isEmpty) return 0;
    if (a == b) return 1 << 20;
    final (short, long) = a.length < b.length ? (a, b) : (b, a);
    if (short.length < 8 || !long.startsWith(short)) return 0;
    return '-_.:'.contains(long[short.length]) ? short.length : 0;
  }
}
