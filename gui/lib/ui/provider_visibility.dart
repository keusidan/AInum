import '../ai/provider_config.dart';
import '../services/app_controller.dart';
import '../services/settings.dart';

/// The providers and models the pickers offer: those the user left switched on in 「モデル設定」. A provider that
/// is switched off, and a model that is switched off, stay saved but are left out. The provider and the model in
/// use are never left out, so what answers can always be seen and changed.
///
/// A Cloudflare AI Gateway provider is offered split into one provider per upstream
/// ([ProviderStore.expandedProviders]); a derived provider follows the switches of its gateway provider (the
/// screens that set them show only that one) as well as its own.
List<ProviderConfig> pickableProviders(AppController app) {
  final s = app.settings.value;
  final store = app.providers;
  final inUse = store.isCloud ? '${store.activeId}|${store.activeModelId}' : null;
  bool hidden(String providerId, String modelId) => s.hiddenModels.contains(hiddenKey(providerId, modelId));
  bool shown(ProviderConfig provider, String modelId) =>
      !(hidden(provider.id, modelId) || hidden(provider.ownerId, modelId)) || inUse == hiddenKey(provider.id, modelId);
  bool off(ProviderConfig provider) => s.disabledProviders.contains(provider.id) || s.disabledProviders.contains(provider.ownerId);
  return [
    for (final provider in store.expandedProviders)
      if (!off(provider) || provider.id == store.activeId)
        s.hiddenModels.isEmpty
            ? provider
            : provider.copyWith(
                models: [for (final m in provider.models) if (shown(provider, m.id)) m],
                catalog: [for (final info in provider.catalog) if (shown(provider, info.id)) info],
              ),
  ];
}

/// The key of a model in [AppSettings.hiddenModels].
String hiddenKey(String providerId, String modelId) => '$providerId|$modelId';

/// Whether [providerId] is switched on.
bool providerEnabled(AppSettings s, String providerId) => !s.disabledProviders.contains(providerId);

/// Whether the model is switched on.
bool modelEnabled(AppSettings s, String providerId, String modelId) => !s.hiddenModels.contains(hiddenKey(providerId, modelId));
