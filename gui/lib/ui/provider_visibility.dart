import '../ai/provider_config.dart';
import '../services/app_controller.dart';
import '../services/settings.dart';

/// The providers and models the pickers offer: those the user left switched on in 「モデル設定」. A provider that
/// is switched off, and a model that is switched off, stay saved but are left out. The provider and the model in
/// use are never left out, so what answers can always be seen and changed.
List<ProviderConfig> pickableProviders(AppController app) {
  final s = app.settings.value;
  final store = app.providers;
  final inUse = store.isCloud ? '${store.activeId}|${store.activeModelId}' : null;
  bool shown(String providerId, String modelId) => !s.hiddenModels.contains(hiddenKey(providerId, modelId)) || inUse == hiddenKey(providerId, modelId);
  return [
    for (final provider in store.providers)
      if (!s.disabledProviders.contains(provider.id) || provider.id == store.activeId)
        s.hiddenModels.isEmpty
            ? provider
            : provider.copyWith(
                models: [for (final m in provider.models) if (shown(provider.id, m.id)) m],
                catalog: [for (final info in provider.catalog) if (shown(provider.id, info.id)) info],
              ),
  ];
}

/// The key of a model in [AppSettings.hiddenModels].
String hiddenKey(String providerId, String modelId) => '$providerId|$modelId';

/// Whether [providerId] is switched on.
bool providerEnabled(AppSettings s, String providerId) => !s.disabledProviders.contains(providerId);

/// Whether the model is switched on.
bool modelEnabled(AppSettings s, String providerId, String modelId) => !s.hiddenModels.contains(hiddenKey(providerId, modelId));
