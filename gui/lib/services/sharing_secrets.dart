import 'package:flutter_secure_storage/flutter_secure_storage.dart';

/// Where the sharing keeps its secrets: this device's keys (the seed of an Ed25519 key) and the token a guest was
/// given. Nothing of it goes into shared preferences, a file, a log or a message.
///
/// It is the platform's secure storage, opened the same way as the app's other secrets (`ProviderStore`,
/// `SettingsStore`). A write that fails THROWS: a token is shown once, so the caller must know that it was not kept.
abstract interface class SharingSecrets {
  Future<String?> read(String name);
  Future<void> write(String name, String value);
  Future<void> delete(String name);
}

/// The names a secret is kept under.
abstract final class SharingSecretNames {
  static const ownerSeed = 'collab.owner.seed';
  static String guestSeed(String localId) => 'collab.guest.$localId.seed';
  static String guestToken(String localId) => 'collab.guest.$localId.token';
}

class SecureSharingSecrets implements SharingSecrets {
  SecureSharingSecrets({FlutterSecureStorage? storage})
      : _storage = storage ??
            // the legacy keychain needs no entitlement or provisioning profile, so unsigned builds can use it
            const FlutterSecureStorage(mOptions: MacOsOptions(usesDataProtectionKeychain: false));

  final FlutterSecureStorage _storage;

  @override
  Future<String?> read(String name) => _storage.read(key: name);

  @override
  Future<void> write(String name, String value) => _storage.write(key: name, value: value);

  @override
  Future<void> delete(String name) => _storage.delete(key: name);
}

/// Keeps the secrets in memory only (a platform without a keystore, or a test).
class MemorySharingSecrets implements SharingSecrets {
  final Map<String, String> values = {};

  @override
  Future<String?> read(String name) async => values[name];

  @override
  Future<void> write(String name, String value) async => values[name] = value;

  @override
  Future<void> delete(String name) async => values.remove(name);
}
