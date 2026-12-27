import 'dart:async';
import 'dart:convert';

import 'package:arce_ai_base/ai.dart' show CliSettings, CliSettingsFormatException;
import 'package:flutter/foundation.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:http/http.dart' as http;
import 'package:shared_preferences/shared_preferences.dart';

import '../ai/cloudflare_gateway.dart';
import '../ai/fallback.dart';
import '../ai/vision_inference.dart';
import '../ai/model_info.dart';
import '../ai/openai_compatible.dart';
import '../ai/provider.dart';
import '../ai/provider_config.dart';
import '../ai/responses_provider.dart';
import '../ai/thinking_inference.dart';
import 'app_server.dart' show AppServerException;
import 'cli_keys.dart';
import 'cli_settings_file.dart';

/// The providers the user added, which one is in use, and their keys.
///
/// The list and the choice are one JSON document in shared preferences. The keys are kept apart
/// in the platform's secure storage (`provider_key.<id>`), so nothing secret ends up in a file
/// that can be copied, backed up or exported.
///
/// Where the app carries its command line, the model settings are the command line's: the list of
/// providers, the model in use, the fallback rules and their switch live in its `settings.toml`
/// ([cliSettings]), which wins whenever the two differ. The app reads the file when it starts and
/// when it comes back to the front ([reloadFromCli]) and writes every change of those settings
/// into it; what only the app knows about a provider stays in shared preferences, by provider id.
/// On a PC whose command line keeps keys in the system's key store ([cliKeys]), the keys are
/// read and written through it, so both see the same keys.
class ProviderStore extends ChangeNotifier {
  ProviderStore(
    this._prefs, {
    FlutterSecureStorage? secure,
    CliSettingsSource? cliSettings,
    this._cliKeys,
  }) : _secure =
           secure ??
           // the legacy keychain needs no entitlement or provisioning profile, so unsigned builds can use it
           const FlutterSecureStorage(
             mOptions: MacOsOptions(usesDataProtectionKeychain: false),
           ),
       _cliFile = cliSettings;

  static const _listKey = 'providers.v1';
  static const _activeKey = 'providers.active';
  static const _activeModelKey = 'providers.activeModel';
  static const _chosenKey = 'providers.chosen';
  static const _fallbackKey = 'providers.fallback.v1';
  static const _recentKey = 'providers.recent';

  /// The copy of the models.dev catalog that tells how a model takes thinking, and when it was read.
  static const _thinkingCatalogKey = 'thinking.catalog.v1';
  static const _thinkingCatalogAtKey = 'thinking.catalog.at';

  /// Set once the providers the app had before it shared them were added to the command line's
  /// file; from then on a provider that is not in the file is gone.
  static const _cliMigratedKey = 'providers.cli.migrated';

  /// The file's `model` as the app last read or wrote it: an unchanged one does not take the app
  /// away from the device model the user chose after it.
  static const _cliModelKey = 'providers.cli.model';

  final SharedPreferences _prefs;
  final FlutterSecureStorage _secure;
  final CliSettingsSource? _cliFile;
  final CliKeyStore? _cliKeys;

  /// The file could not be read: nothing is written into it until it reads again.
  bool _cliBroken = false;
  bool _cliNoticeShown = false;
  bool? _cliFallbackEnabled;

  /// Writes to the file one after another, never two at once.
  Future<void> _cliQueue = Future<void>.value();

  List<ProviderConfig> _providers = const [];
  final Map<String, String> _keys = {};
  String _active = ProviderList.localId;
  /// The id of the model in use, in the provider [_active]. There is one model in use for the whole app: a
  /// provider has no model of its own, so choosing a provider without its model chooses none
  /// ([activeModel] is null, "モデル未設定"), and a model that leaves its provider is not replaced by another.
  String _activeModel = '';

  /// Set while an older save is read (see [load]): the provider in use then answers with its first model.
  bool _firstModelOnce = false;

  /// Told the `provider|model` of the model in use when it leaves its provider (it is not in use any more).
  void Function(String ref)? onActiveModelLost;
  List<FallbackRule> _fallback = const [];
  List<String> _recent = const [];

  /// The providers as they are stored: what the screens that edit a provider (its key, address, models,
  /// deletion) show. A Cloudflare AI Gateway provider is one entry here, with all its models.
  List<ProviderConfig> get providers => List.unmodifiable(_providers);

  /// [providers] with each Cloudflare AI Gateway provider split into one provider per upstream
  /// ([CloudflareGateway.split]): what the model pickers offer and what answers. A derived provider has no key
  /// of its own ([keyOf] gives its gateway's) and is never stored; the gateway provider keeps the models that
  /// have no upstream prefix. Made again whenever the stored list changes.
  List<ProviderConfig> get expandedProviders {
    if (!identical(_expandedOf, _providers)) {
      _expandedOf = _providers;
      _expanded = List.unmodifiable(CloudflareGateway.split(_providers));
    }
    return _expanded;
  }

  List<ProviderConfig>? _expandedOf;
  List<ProviderConfig> _expanded = const [];

  /// `local` for the device model, otherwise the id of a provider the user added.
  String get activeId => _active;

  /// True when replies go to a cloud provider rather than the model on the device.
  bool get isCloud => _active != ProviderList.localId;

  /// The provider in use, or null for the device model.
  ProviderConfig? get active => byId(_active);

  /// The model in use, or null for the device model and when no model of [active] is chosen. A model the
  /// provider's list offers but that is not set up yet (chosen in the command line) is used as the list has it.
  ModelConfig? get activeModel => _activeModel.isEmpty ? null : active?.resolveModel(_activeModel);

  /// True when an online provider is in use but none of its models is chosen.
  bool get modelUnset => isCloud && activeModel == null;

  String get activeModelId => activeModel?.id ?? '';

  /// The provider [id] to use: a stored one (a gateway provider with all its models), or one derived from a
  /// gateway provider ([expandedProviders]).
  ProviderConfig? byId(String id) => storedById(id) ?? _derivedById(id);

  /// The stored provider [id] only, never a derived one: for the screens that edit a provider.
  ProviderConfig? storedById(String id) {
    for (final provider in _providers) {
      if (provider.id == id) return provider;
    }
    return null;
  }

  ProviderConfig? _derivedById(String id) {
    for (final provider in expandedProviders) {
      if (provider.isDerived && provider.id == id) return provider;
    }
    return null;
  }

  /// The stored provider [id] belongs to: the gateway provider of a derived one, else [id] itself.
  String ownerOf(String id) => byId(id)?.ownerId ?? id;

  /// What the screen calls model [modelId] of provider [providerId]: for a provider derived from a gateway, the
  /// model's name there (the id without the upstream's prefix, unless the user named it); else the id.
  String modelNameOf(String providerId, String modelId) {
    final provider = byId(providerId);
    if (provider == null || !provider.isDerived) return modelId;
    return provider.modelById(modelId)?.name ?? modelId;
  }

  /// Why the command line's key store did not give or take a key the last time the app asked (never a key);
  /// null when it did. The settings screen shows it, because the app no longer keeps such a key itself.
  String? get keyProblem => _keyProblem;
  String? _keyProblem;

  /// The key of [id]; empty when none is set, or when secure storage is unavailable here. A provider derived
  /// from a gateway provider has its gateway's key.
  String keyOf(String id) => _keys[ownerOf(id)] ?? '';

  /// The providers whose key only the command line behind `ainum web` holds: the browser never sees
  /// it, and the server adds it to each request for that provider.
  Set<String> serverKeyIds = const {};

  bool hasKey(String id) => keyOf(id).trim().isNotEmpty || serverKeyIds.contains(ownerOf(id));

  /// [cliSettings] and [cliKeys] share the settings and the keys with the command line (see the
  /// class); without them the app keeps everything itself.
  static Future<ProviderStore> load({
    FlutterSecureStorage? secure,
    CliSettingsSource? cliSettings,
    CliKeyStore? cliKeys,
    bool appFieldsInFile = false,
  }) async {
    final store = ProviderStore(
      await SharedPreferences.getInstance(),
      secure: secure,
      cliSettings: cliSettings,
      cliKeys: cliKeys,
    ).._guiProvidersInFile = appFieldsInFile && cliSettings != null;
    store._providers = ProviderList.decode(store._prefs.getString(_listKey));
    // checked below, once the command line's list is known
    store._active = store._prefs.getString(_activeKey) ?? ProviderList.localId;
    store._activeModel = store._prefs.getString(_activeModelKey) ?? '';
    // A save from before there was one model for the whole app (a model for each provider, or none written at
    // all): the model of the provider in use is the model in use, and a provider that was used with no model
    // picked answered with its first one, which is then the model in use. Only once: later, no model is no model.
    final older = store._prefs.containsKey(_chosenKey) || !store._prefs.containsKey(_activeModelKey);
    if (older && store._activeModel.isEmpty) {
      try {
        final chosen = jsonDecode(store._prefs.getString(_chosenKey) ?? '{}');
        if (chosen is Map && chosen[store._active] is String) store._activeModel = chosen[store._active] as String;
      } catch (_) {
        // a damaged note only means the first model
      }
      store._firstModelOnce = true;
    }
    await store._prefs.remove(_chosenKey);
    try {
      final raw = store._prefs.getString(_fallbackKey);
      if (raw != null && raw.isNotEmpty) store._fallback = FallbackRule.decodeList(jsonDecode(raw));
    } catch (_) {
      // a damaged list of rules only means no fallback until the user sets it again
    }
    store._recent = store._prefs.getStringList(_recentKey) ?? const [];
    final catalog = store._prefs.getString(_thinkingCatalogKey);
    if (catalog != null) store._thinkingCatalog = ModelsDevCatalog.parse(catalog);
    await store._syncFromCli(force: true);
    store._routeActive();
    // a provider that was removed must not stay selected
    if (store.byId(store._active) == null) store._active = ProviderList.localId;
    final migrated = store._firstModelOnce;
    // the file names no model (else it would be in use now): the first one taken from the older save goes there too
    final firstTaken = migrated && store.activeModel == null && (store.active?.defaultModel != null);
    if (firstTaken) store._activeModel = store.active!.defaultModel!.id;
    store._firstModelOnce = false;
    // a model that was removed from its provider is not chosen any more
    if (store.activeModel == null) store._activeModel = '';
    if (migrated) await store._persistActive(toCli: firstTaken);
    await store._loadKeys();
    return store;
  }

  /// The keys of [only] (every provider when null): the command line's when it keeps them, else the
  /// app's own. A key that only the app has is moved to the command line once, and then removed
  /// from the app's storage; when both have one, the command line's is the one kept.
  Future<void> _loadKeys({Iterable<String>? only}) async {
    final wanted = only?.toSet();
    final providers = [
      for (final p in _providers)
        if (wanted == null || wanted.contains(p.id)) p,
    ];
    final bridge = _cliKeys;
    final fromCli = bridge == null || providers.isEmpty
        ? null
        : await bridge.getAll([for (final p in providers) p.id]);
    String? problem;
    for (final provider in providers) {
      var stored = '';
      try {
        stored = await _secure.read(key: provider.keyRef) ?? '';
      } catch (_) {
        // no secure storage here: the key was only kept in memory
      }
      if (bridge == null || !CliKeys.validId(provider.id)) {
        _keys[provider.id] = stored;
        continue;
      }
      // the command line keeps the keys: the app never uses one of its own beside it, so a key that works
      // in the app works in a terminal too
      if (fromCli == null) {
        _keys[provider.id] = '';
        problem = 'コマンドライン（ainum）からキーを読めませんでした: ${bridge.lastError ?? '理由不明'}';
        continue;
      }
      final shared = fromCli[provider.id] ?? '';
      if (shared.isNotEmpty) {
        _keys[provider.id] = shared;
        if (stored.isNotEmpty) await _forgetStoredKey(provider.keyRef);
      } else if (stored.isNotEmpty) {
        // a key an older version kept in the app: it moves to the command line, and stays where it was
        // until the command line has it
        if (await bridge.set(provider.id, stored)) {
          _keys[provider.id] = stored;
          await _forgetStoredKey(provider.keyRef);
        } else {
          _keys[provider.id] = '';
          problem = '${provider.label} のキーをコマンドライン（ainum）に移せませんでした: ${bridge.lastError ?? '理由不明'}';
        }
      } else {
        _keys[provider.id] = '';
      }
    }
    if (bridge != null) _keyProblem = problem;
  }

  Future<void> _forgetStoredKey(String ref) async {
    try {
      await _secure.delete(key: ref);
    } catch (_) {
      // without a keyring there is nothing to remove
    }
  }

  /// Reads the command line's settings again when the file changed (the app calls this when it comes
  /// back to the front), and the keys the command line keeps.
  Future<void> reloadFromCli() async {
    if (_cliFile == null && _cliKeys == null) return;
    await _cliQueue;
    await _syncFromCli();
    if (byId(_active) == null) _active = ProviderList.localId;
    if (_cliKeys != null) await _loadKeys();
    notifyListeners();
  }

  /// Whether the fallback is used, as the command line's file says; null when it does not say (or
  /// nothing is shared). The app's own switch follows it ([onCliFallbackEnabled]).
  bool? get cliFallbackEnabled => _cliFile == null ? null : _cliFallbackEnabled;

  /// Told the file's fallback switch each time the file is read and says one.
  void Function(bool on)? onCliFallbackEnabled;

  /// Writes the fallback switch into the command line's file, when it differs from the file's
  /// (a file that does not say counts as on, the command line's default).
  Future<void> setFallbackEnabled(bool on) async {
    if (_cliFile == null || on == (_cliFallbackEnabled ?? true)) return;
    _cliFallbackEnabled = on;
    await _writeCli((doc) => doc.fallbackEnabled = on);
  }

  /// Takes the shared settings from the command line's file. [force] reads it even when it did not
  /// change since it was read last.
  Future<void> _syncFromCli({bool force = false}) async {
    final file = _cliFile;
    if (file == null) return;
    final migrated = _prefs.getBool(_cliMigratedKey) ?? false;
    final CliSettingsText? read;
    try {
      read = await file.read();
    } catch (_) {
      _cliTrouble();
      return;
    }
    if (read == null) {
      _cliBroken = false;
      // no file yet: the app's settings become the file's, once
      if (!migrated) {
        await _prefs.setBool(_cliMigratedKey, true);
        if (_providers.isNotEmpty || _fallback.isNotEmpty) {
          await _writeCli((doc) {
            doc.setProviders(_providers);
            if (_fallback.isNotEmpty) doc.fallback = _fallback;
            final ref = _activeRef;
            if (ref != null) doc.model = ref;
          });
        }
      }
      return;
    }
    if (!force && !read.changed) return;
    final CliSettings doc;
    try {
      doc = CliSettings.parse(read.text);
    } on CliSettingsFormatException {
      _cliTrouble();
      return;
    }
    final onlyHere = migrated
        ? const <ProviderConfig>[]
        : [
            for (final p in _providers)
              if (!doc.providerIds.contains(p.id)) p,
          ];
    final fallbackHere = !migrated && doc.fallback == null && _fallback.isNotEmpty;
    final modelHere = !migrated && doc.model == null ? _activeRef : null;
    await _applyCli(doc, keep: onlyHere);
    // the app's own fields of the providers go into the file once, when it has none yet
    if (_guiProvidersInFile && doc.guiProviders == null && _providers.isNotEmpty) await _writeCli((_) {});
    if (!migrated) {
      await _prefs.setBool(_cliMigratedKey, true);
      // the providers (and rules) the app had before it shared them go into the file, once
      if (onlyHere.isNotEmpty || fallbackHere || modelHere != null) {
        await _writeCli((out) {
          for (final p in onlyHere) {
            out.upsertProvider(p);
          }
          if (fallbackHere) out.fallback = _fallback;
          if (modelHere != null) out.model = modelHere;
        });
      }
    }
  }

  /// The app's state from the file [doc]; [keep] are providers of the app to keep after the file's.
  Future<void> _applyCli(
    CliSettings doc, {
    List<ProviderConfig> keep = const [],
  }) async {
    _cliBroken = false;
    _cliNoticeShown = false;
    final listed = doc.providers(base: _guiBase(doc));
    if (listed != null) _providers = [...listed, ...keep];
    final ref = doc.model;
    if (ref != null) {
      final (providerId, modelId) = FallbackRule.parseRef(ref) ?? ('', '');
      final provider = byId(providerId);
      // the device model the user chose stays chosen until the file names another model
      final keepDevice = _active == ProviderList.localId && ref == _prefs.getString(_cliModelKey);
      if (provider != null && !keepDevice) {
        _active = provider.id;
        _activeModel = provider.resolveModel(modelId) != null ? modelId : '';
        _routeActive();
      }
      await _prefs.setString(_cliModelKey, ref);
    }
    final rules = doc.fallback;
    if (rules != null) _fallback = rules;
    _cliFallbackEnabled = doc.fallbackEnabled;
    if (byId(_active) == null) _active = ProviderList.localId;
    _dropLostModel();
    await _persistList();
    await _persistActive(toCli: false);
    await _persistFallback();
    final enabled = doc.fallbackEnabled;
    if (enabled != null) onCliFallbackEnabled?.call(enabled);
    notifyListeners();
  }

  /// When the model in use is a model of an upstream chosen in a gateway provider itself (a reference written
  /// before the split, or its own settings list), the provider derived for that upstream is the one in use, as
  /// the pickers show it. The same model answers, with the same key.
  void _routeActive() {
    final provider = storedById(_active);
    final model = _activeModel;
    if (provider == null || provider.modelById(model) == null) return;
    final routed = CloudflareGateway.providerIdFor(provider, model);
    if (routed == _active) return;
    _active = routed;
  }

  /// When the model in use has left its provider (or the provider went), no model is chosen any more, and
  /// [onActiveModelLost] is told which one it was. Nothing else is chosen in its place. True when it was dropped.
  bool _dropLostModel() {
    if (!isCloud || _activeModel.isEmpty || activeModel != null) return false;
    final lost = '$_active|$_activeModel';
    _activeModel = '';
    onActiveModelLost?.call(lost);
    return true;
  }

  /// `provider|model` of the cloud model in use; null for the device model.
  String? get _activeRef {
    if (!isCloud) return null;
    final model = activeModelId;
    return model.isEmpty ? null : '$_active|$model';
  }

  /// Changes the command line's file by [change], keeping everything else in it. A file that cannot
  /// be read is not written (the user is told once); a file that changed since the app read it is
  /// read into the app as well.
  Future<void> _writeCli(void Function(CliSettings doc) change) {
    final file = _cliFile;
    if (file == null) return Future<void>.value();
    final next = _cliQueue.then((_) async {
      // a file that changed between reading and writing it is read again (the command line refuses the
      // write then, so nobody's change is lost)
      for (var attempt = 0; attempt < 3; attempt++) {
        try {
          if (await _writeCliOnce(file, change)) return;
        } on AppServerException catch (e) {
          if (e.isConflict) continue;
          debugPrint('settings.toml: $e');
          return;
        } catch (e) {
          // the app's own copy stays; the next change tries again
          debugPrint('settings.toml: $e');
          return;
        }
      }
    });
    _cliQueue = next;
    return next;
  }

  /// One read and write of [_writeCli]; true when it is done (written, or nothing to write).
  Future<bool> _writeCliOnce(CliSettingsSource file, void Function(CliSettings doc) change) async {
    final read = await file.read();
    final CliSettings doc;
    if (read == null) {
      doc = CliSettings.empty();
    } else {
      try {
        doc = CliSettings.parse(read.text);
      } on CliSettingsFormatException {
        _cliTrouble();
        return true;
      }
    }
    final before = doc.encode();
    // a file without the list starts from the app's whole list, so no provider is lost
    if (!doc.hasProviders) doc.setProviders(_providers);
    change(doc);
    _writeGuiProviders(doc);
    final after = doc.encode();
    if (read == null || after != before) await file.write(after);
    _cliBroken = false;
    if (read != null && read.changed) {
      // someone else changed the file meanwhile: what they wrote reaches the app now
      final known = {for (final p in _providers) p.id};
      await _applyCli(doc);
      await _loadKeys(only: [for (final p in _providers) if (!known.contains(p.id)) p.id]);
    }
    return true;
  }

  /// The app's own fields of each provider, for [CliSettings.providers]: the file's `gui_providers` first
  /// (the app's latest change of a provider wins over it), then what the app had. The catalog a provider
  /// sent is only ever the app's copy (it can be long, and it is read again from the provider).
  List<ProviderConfig> _guiBase(CliSettings doc, {bool appFirst = false}) {
    final tables = doc.guiProviders;
    if (tables == null) return _providers;
    final mine = {for (final p in _providers) p.id: p};
    final out = <String, ProviderConfig>{};
    for (final table in tables) {
      final id = table['id'];
      if (id is! String || id.isEmpty) continue;
      final own = mine[id]?.toJson();
      out[id] = ProviderConfig.fromJson({...table, if (own != null && own['catalog'] != null) 'catalog': own['catalog']});
    }
    for (final p in _providers) {
      if (appFirst || !out.containsKey(p.id)) out[p.id] = p;
    }
    return out.values.toList();
  }

  /// Writes the app's own fields of each provider of [doc] into its `gui_providers`, where the command
  /// line has its file.
  void _writeGuiProviders(CliSettings doc) {
    if (!_guiProvidersInFile) return;
    final merged = doc.providers(base: _guiBase(doc, appFirst: true)) ?? const <ProviderConfig>[];
    doc.guiProviders = [
      for (final p in merged) {...p.toJson()}..remove('catalog'),
    ];
  }

  /// Whether the app's own fields of the providers go into the command line's file too (where the app
  /// runs with its command line, not where it only shares the file).
  bool _guiProvidersInFile = false;

  void _cliTrouble() {
    _cliBroken = true;
    if (_cliNoticeShown) return;
    _cliNoticeShown = true;
    _notice(
      'コマンドラインの設定ファイルを読めないため、モデルの設定を同期していません。'
      'ファイルを直すと、また同期します（${_cliFile?.path ?? ''}）',
    );
  }

  /// Whether the command line's file could not be read the last time (nothing is written to it then).
  bool get cliSettingsBroken => _cliBroken;

  /// Writes a provider table that is only for the command line into its file (the device model's local
  /// API: see `DeviceModelApi.cliProviderTable`), replacing the one with the same id. The app does not
  /// list it. Nothing is written where the app shares no file with a command line.
  Future<void> setCliProviderTable(Map<String, Object?> table) =>
      _writeCli((doc) => doc.upsertProviderTable(Map<String, dynamic>.of(table)));

  /// Adds [config] or replaces the provider with the same id. A provider derived from a gateway provider is not
  /// stored itself: its models are written into its gateway provider ([_mergeDerived]).
  Future<void> save(ProviderConfig config) async {
    if (config.isDerived) {
      final parent = storedById(config.keyFrom);
      if (parent == null) return;
      return save(_mergeDerived(parent, config));
    }
    // the providers derived from it before the change (a model's upstream may have gone with the model)
    final mine = {
      config.id,
      for (final p in expandedProviders)
        if (p.ownerId == config.id) p.id,
    };
    _providers = [
      for (final provider in _providers)
        if (provider.id != config.id) provider,
      config,
    ];
    // a derived provider in use whose last model went: its gateway provider is the one in use (with no model)
    if (mine.contains(_active) && byId(_active) == null) _active = config.id;
    // a model in use that is gone is no longer chosen
    final lostChoice = mine.contains(_active) && _dropLostModel();
    notifyListeners();
    await _persistList();
    await _writeCli((doc) => doc.upsertProvider(config));
    if (lostChoice) await _persistActive();
  }

  /// [parent] with the models of [derived] (a provider [expandedProviders] made from it) written back: a model
  /// it already has is replaced, keeping the parent's name of it (the derived one shows a shorter name), and a
  /// new one is added with the upstream's prefix ([CloudflareGateway.withPrefix]). Nothing else of [derived] is
  /// kept, and no model is removed from [parent].
  static ProviderConfig _mergeDerived(ProviderConfig parent, ProviderConfig derived) {
    final changed = {for (final m in derived.models) m.id: m};
    final models = <ModelConfig>[
      for (final m in parent.models)
        if (changed.remove(m.id) case final c?) c.copyWith(name: m.name) else m,
    ];
    for (final m in changed.values) {
      final id = CloudflareGateway.withPrefix(derived, m.id);
      if (models.any((kept) => kept.id == id)) continue;
      // a name that only repeats the id (with or without the prefix) is the id again
      final named = m.name.trim().isNotEmpty && m.name != m.id && id != '${derived.splitPrefix}${m.name}';
      models.add(ModelConfig.fromJson({...m.toJson(), 'id': id, 'name': named ? m.name : id}));
    }
    return parent.copyWith(models: models);
  }

  Future<void> remove(String id) async {
    // the providers derived from it go with it
    final gone = {
      id,
      for (final p in expandedProviders)
        if (p.ownerId == id) p.id,
    };
    final wasActive = gone.contains(_active);
    _providers = [
      for (final provider in _providers)
        if (provider.id != id) provider,
    ];
    _keys.remove(id);
    if (wasActive) {
      _active = ProviderList.localId;
      _activeModel = '';
    }
    notifyListeners();
    await _persistList();
    await _writeCli((doc) => doc.removeProvider(id));
    // the file's default model went with it: the same one named there again later is a new choice
    final named = FallbackRule.parseRef(_prefs.getString(_cliModelKey) ?? '')?.$1;
    if (gone.contains(named)) await _prefs.remove(_cliModelKey);
    await _persistActive();
    final bridge = _cliKeys;
    if (bridge != null) await bridge.remove(id);
    try {
      await _secure.delete(
        key: ProviderConfig(id: id, label: '', baseUrl: '').keyRef,
      );
    } catch (_) {
      // without a keyring the key was only in memory
    }
  }

  /// Selects [id], or the device model when it is [ProviderList.localId]. A provider is selected with no model
  /// ([modelUnset]) unless it is already the one in use: a model is chosen with [setActiveModel].
  Future<void> setActive(String id) async {
    final next = id == ProviderList.localId || byId(id) == null ? ProviderList.localId : id;
    if (next != _active) _activeModel = '';
    _active = next;
    notifyListeners();
    await _persistActive();
  }

  /// Chooses the model [id] of [providerId], and makes that provider the one in use. A model of an upstream
  /// chosen in a gateway provider itself is used through the provider derived for it.
  Future<void> setActiveModel(String providerId, String id) async {
    final provider = byId(providerId);
    if (provider == null || provider.modelById(id) == null) return;
    final routed = CloudflareGateway.providerIdFor(provider, id);
    _active = routed;
    _activeModel = id;
    notifyListeners();
    await _persistActive();
  }

  /// Chooses the model [modelId] of [providerId] and makes that provider the one in use. A model
  /// that is only in the provider's catalog is set up first (with what the provider says about it),
  /// so it keeps its own settings from then on.
  Future<bool> selectModel(String providerId, String modelId) async {
    final provider = byId(providerId);
    if (provider == null) return false;
    if (provider.isDerived && provider.modelById(modelId) == null) {
      // a derived provider stores a new model in its gateway provider, with the upstream's prefix
      final stored = CloudflareGateway.withPrefix(provider, modelId);
      if (provider.modelById(stored) == null) {
        final made = provider.resolveModel(modelId);
        if (made == null) return false;
        await save(provider.copyWith(models: [...provider.models, made]));
      }
      await setActiveModel(providerId, stored);
      return true;
    }
    if (provider.modelById(modelId) == null) {
      final made = provider.resolveModel(modelId);
      if (made == null) return false;
      await save(provider.copyWith(models: [...provider.models, made]));
    }
    await setActiveModel(providerId, modelId);
    return true;
  }

  /// Replaces the catalog of [providerId] with what its model list offered now, and fills in the
  /// limits of the models already set up (nothing the user typed is replaced). Returns how many
  /// models are new to the catalog; null when the provider is gone.
  /// The models in [gone] are removed from those set up (a gateway's provider no longer offers them), and
  /// [autoFetch] sets whether the list is read by itself from now on.
  Future<int?> updateCatalog(String providerId, List<ModelInfo> infos, {int? now, Set<String> gone = const {}, bool? autoFetch}) async {
    final provider = byId(providerId);
    if (provider == null) return null;
    final before = {for (final info in provider.catalog) info.id};
    final byIdInfo = {for (final info in infos) info.id: info};
    await save(
      provider.copyWith(
        catalog: infos,
        catalogAt: now ?? DateTime.now().millisecondsSinceEpoch,
        autoFetchModels: autoFetch,
        models: [
          for (final model in provider.models)
            if (!gone.contains(model.id))
              byIdInfo.containsKey(model.id) ? model.mergeInfo(byIdInfo[model.id]!) : model,
        ],
      ),
    );
    return infos.where((info) => !before.contains(info.id)).length;
  }

  /// The models used last, newest first, as `provider|model`.
  List<String> get recentRefs => List.unmodifiable(_recent);

  /// Notes that [modelId] of [providerId] answered, keeping the [keep] newest. Listeners are told
  /// only when the order changed, so answering again with the same model costs nothing.
  Future<void> markUsed(String providerId, String modelId, {int keep = 8}) async {
    if (providerId.isEmpty || modelId.isEmpty || keep <= 0) return;
    final ref = '$providerId|$modelId';
    if (_recent.isNotEmpty && _recent.first == ref && _recent.length <= keep) return;
    _recent = [ref, for (final r in _recent) if (r != ref) r].take(keep).toList();
    notifyListeners();
    await _prefs.setStringList(_recentKey, _recent);
  }

  Future<void> clearRecent() async {
    if (_recent.isEmpty) return;
    _recent = const [];
    notifyListeners();
    await _prefs.remove(_recentKey);
  }

  List<FallbackRule> get fallbackRules => List.unmodifiable(_fallback);

  Future<void> setFallbackRules(List<FallbackRule> rules) async {
    _fallback = List.of(rules);
    notifyListeners();
    await _persistFallback();
    final written = List.of(_fallback);
    await _writeCli((doc) => doc.fallback = written);
  }

  Future<void> _persistFallback() =>
      _prefs.setString(_fallbackKey, jsonEncode([for (final r in _fallback) r.toJson()]));

  /// The models to try after [primary] fails, from the most specific rule that covers it; null
  /// when no rule does, or none of its models can be used (a removed or incomplete provider).
  FallbackPlan? fallbackPlanFor(AiProvider primary) {
    final rule = FallbackPolicy.ruleFor(_fallback, primary.id, primary.modelId);
    if (rule == null) return null;
    final targets = <AiProvider>[];
    for (final ref in rule.targets) {
      final parsed = FallbackRule.parseRef(ref);
      if (parsed == null) continue;
      final (providerId, modelId) = parsed;
      final config = byId(providerId);
      if (config == null || !config.isComplete) continue;
      final model = modelId.isEmpty || modelId == '*' ? config.defaultModel : config.resolveModel(modelId);
      if (model == null || (providerId == primary.id && model.id == primary.modelId)) continue;
      targets.add(build(config, model: model));
    }
    if (targets.isEmpty) return null;
    return FallbackPlan(
      targets: targets,
      statuses: rule.statuses.isEmpty ? FallbackPolicy.defaultStatuses : rule.statuses,
    );
  }

  Future<void> setKey(String id, String key) async {
    // a derived provider has no key of its own: the key is its gateway provider's
    id = ownerOf(id);
    final before = _keys[id] ?? '';
    _keys[id] = key.trim();
    notifyListeners();
    final ref = ProviderConfig(id: id, label: '', baseUrl: '').keyRef;
    final bridge = _cliKeys;
    if (bridge != null && CliKeys.validId(id)) {
      // the command line's key store holds it; the app keeps no copy of its own, also when the command line
      // fails: the key then counts as not saved, and the settings screen says why
      final done = key.trim().isEmpty ? await bridge.remove(id) : await bridge.set(id, key.trim());
      if (done) {
        _keyProblem = null;
        await _forgetStoredKey(ref);
      } else {
        _keys[id] = before;
        _keyProblem = 'キーをコマンドライン（ainum）に保存できませんでした: ${bridge.lastError ?? '理由不明'}';
      }
      notifyListeners();
      return;
    }
    try {
      if (key.trim().isEmpty) {
        await _secure.delete(key: ref);
      } else {
        await _secure.write(key: ref, value: key.trim());
      }
    } catch (_) {
      // keep the key for this run only when the system keyring is missing
    }
  }

  /// The provider in use, ready to send requests; null for the device model, or when the stored
  /// settings are not usable yet (the screen then shows what is missing instead of sending).
  /// How long a request to an online model may take before it gives up (a setting). Providers
  /// built after it changes use the new value.
  Duration requestTimeout = const Duration(seconds: 120);

  /// How long a request of a model on the flex tier may take (flex answers more slowly).
  Duration flexTimeout = const Duration(seconds: 900);

  /// Makes the HTTP client of a provider that is built without one (tests give a scripted one).
  http.Client Function()? clientFactory;

  ModelsDevCatalog? _thinkingCatalog;

  /// The models.dev catalog as last read (see [refreshThinkingCatalog]); null before the first read.
  ModelsDevCatalog? get thinkingCatalog => _thinkingCatalog;

  /// When [thinkingCatalog] was read.
  DateTime? get thinkingCatalogAt {
    final ms = _prefs.getInt(_thinkingCatalogAtKey);
    return ms == null ? null : DateTime.fromMillisecondsSinceEpoch(ms);
  }

  /// How [model] at [config] sends thinking: the user's own choice, or the guess (see [ThinkingInference]).
  ThinkingGuess? thinkingGuess(ProviderConfig config, ModelConfig model) =>
      ThinkingInference.infer(baseUrl: config.baseUrl, modelId: model.id, catalog: _thinkingCatalog);

  /// Reads the models.dev catalog again when the copy is older than [maxAge] (or [force]); keeps only
  /// what tells how thinking is sent. Only a GET of the public catalog; nothing about the user is sent.
  /// Returns whether a new copy was kept.
  Future<bool> refreshThinkingCatalog({http.Client? client, bool force = false, Duration maxAge = const Duration(days: 1)}) async {
    final at = thinkingCatalogAt;
    if (!force && _thinkingCatalog != null && at != null && DateTime.now().difference(at) < maxAge) return false;
    final owned = client == null && clientFactory == null;
    final c = client ?? clientFactory?.call() ?? http.Client();
    try {
      final response = await c
          .get(Uri.parse(ModelsDevCatalog.url), headers: const {'Accept': 'application/json', 'User-Agent': 'AInum'})
          .timeout(const Duration(seconds: 30));
      if (response.statusCode != 200) return false;
      final parsed = ModelsDevCatalog.parse(utf8.decode(response.bodyBytes));
      if (parsed == null || parsed.isEmpty) return false;
      _thinkingCatalog = parsed;
      await _prefs.setString(_thinkingCatalogKey, parsed.compact());
      await _prefs.setInt(_thinkingCatalogAtKey, DateTime.now().millisecondsSinceEpoch);
      notifyListeners();
      return true;
    } catch (e) {
      debugPrint('could not read the models.dev catalog: $e');
      return false;
    } finally {
      if (owned) c.close();
    }
  }

  /// Told something the user should read that happened outside any screen (the app turned a provider's
  /// cache switch off because the server refused it). The app shows it as a toast. A notice from
  /// before it was set (the command line's file could not be read at start) is told when it is set.
  void Function(String message)? get onNotice => _onNotice;

  set onNotice(void Function(String message)? listener) {
    _onNotice = listener;
    final pending = _pendingNotice;
    if (listener == null || pending == null) return;
    _pendingNotice = null;
    scheduleMicrotask(() => listener(pending));
  }

  void Function(String message)? _onNotice;
  String? _pendingNotice;

  void _notice(String message) {
    final listener = _onNotice;
    if (listener == null) {
      _pendingNotice = message;
    } else {
      listener(message);
    }
  }

  /// Sets the prompt-cache switch of provider [id] without moving it in the list (a [save] puts the
  /// provider last). A provider that is not there is left alone.
  Future<void> setPromptCache(String id, bool on) async {
    id = ownerOf(id);
    final at = _providers.indexWhere((p) => p.id == id);
    if (at < 0 || _providers[at].promptCache == on) return;
    _providers = [..._providers]..[at] = _providers[at].copyWith(promptCache: on);
    notifyListeners();
    await _persistList();
    final changed = _providers[at];
    await _writeCli((doc) => doc.upsertProvider(changed));
  }

  AiProvider? buildActive({http.Client? client}) {
    final config = active;
    final model = activeModel;
    if (config == null || model == null || !config.isComplete) return null;
    return build(config, model: model, client: client);
  }

  /// A provider built from [config] and its saved key (a derived provider's gateway key); used by the
  /// connection check as well.
  AiProvider build(
    ProviderConfig config, {
    ModelConfig? model,
    http.Client? client,
  }) {
    final given = model ?? config.defaultModel;
    // a model the user has not said takes images or not: what the providers' lists say about it or its family
    final picked = given == null ? null : VisionInference.resolve(given, config, expandedProviders);
    // a model whose way of sending thinking the user has not chosen gets the guessed one
    final chosen = picked == null ? null : ThinkingInference.resolve(picked, baseUrl: config.baseUrl, catalog: _thinkingCatalog);
    final effectiveTimeout =
        (chosen?.isFlex ?? false) ||
                (config.api == ProviderApi.responses && config.background)
            ? flexTimeout
            : requestTimeout;
    final resolvedClient = client ?? clientFactory?.call();
    void handleCacheRefused(String reason) {
      unawaited(setPromptCache(config.ownerId, false));
      onNotice?.call('${config.label}: $reason');
    }

    if (config.api == ProviderApi.responses) {
      return OpenAiResponsesProvider(
        id: config.id,
        label: config.label,
        baseUrl: config.baseUrl,
        model: chosen?.id ?? '',
        modelConfig: chosen,
        apiKey: keyOf(config.ownerId),
        headers: config.headers,
        keyHeader: config.keyHeader,
        modelPrefix: config.splitPrefix,
        body: config.body,
        supportsTools: config.supportsTools,
        promptCache: config.promptCache,
        promptCacheField: config.promptCacheField,
        // the server refused the cache field: the switch goes off, and the user is told why
        onCacheRefused: handleCacheRefused,
        client: resolvedClient,
        timeout: effectiveTimeout,
        useBackground: config.background,
      );
    }

    return OpenAiCompatibleProvider(
      id: config.id,
      label: config.label,
      baseUrl: config.baseUrl,
      model: chosen?.id ?? '',
      modelConfig: chosen,
      apiKey: keyOf(config.ownerId),
      headers: config.headers,
      keyHeader: config.keyHeader,
      modelPrefix: config.splitPrefix,
      body: config.body,
      supportsTools: config.supportsTools,
      promptCache: config.promptCache,
      promptCacheField: config.promptCacheField,
      // the server refused the cache field: the switch goes off, and the user is told why
      onCacheRefused: handleCacheRefused,
      client: resolvedClient,
      timeout: effectiveTimeout,
    );
  }

  Future<void> _persistList() =>
      _prefs.setString(_listKey, ProviderList.encode(_providers));

  /// Saves the choice; [toCli] also writes the cloud model in use as the command line's `model` (the
  /// device model is the app's own choice and does not change the file).
  Future<void> _persistActive({bool toCli = true}) async {
    await _prefs.setString(_activeKey, _active);
    await _prefs.setString(_activeModelKey, _activeModel);
    final ref = _activeRef;
    if (!toCli || ref == null || _cliFile == null) return;
    await _prefs.setString(_cliModelKey, ref);
    await _writeCli((doc) => doc.model = ref);
  }
}
