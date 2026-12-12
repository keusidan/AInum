// The honest states of the sharing service that need no relay: what it says when nothing can be reached, when an
// address or an invitation is wrong, and which models cannot be shared (and why). Every message is Japanese and says
// what to do next. Preferences and secrets are fakes; keys are fake.
import 'dart:io';

import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/services/provider_store.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai/services/sharing_secrets.dart';
import 'package:arce_ai/services/sharing_service.dart';
import 'package:arce_ai/ui/sharing_state.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

final _japanese = RegExp(r'[぀-ヿ一-鿿]');

Future<(SharingService, MemorySharingSecrets, ProviderStore, SettingsStore, SharedPreferences)> _service() async {
  SharedPreferences.setMockInitialValues({});
  SharedPreferences.resetStatic();
  FlutterSecureStorage.setMockInitialValues({});
  final prefs = await SharedPreferences.getInstance();
  final settings = SettingsStore(prefs);
  final providers = ProviderStore(prefs, secure: const FlutterSecureStorage());
  final secrets = MemorySharingSecrets();
  final service = SharingService(
    settings: settings,
    providers: providers,
    prefs: prefs,
    secrets: secrets,
    guestPollInterval: const Duration(seconds: 30),
  );
  await service.start();
  return (service, secrets, providers, settings, prefs);
}

void main() {
  test('nothing registered: the owner side says so, and nothing is sent anywhere', () async {
    final (service, secrets, _, _, _) = await _service();
    addTearDown(service.dispose);
    final owner = service.state.owner;
    expect(owner.available, isTrue);
    expect(owner.registered, isFalse);
    expect(owner.link, OwnerLink.notRegistered);
    expect(owner.detail, matches(_japanese));
    expect(secrets.values, isEmpty, reason: 'no key is made before the person registers');
    expect(service.state.pendingRequests, isEmpty);
  });

  test('a relay address that is not https is refused with what to do (http only for this device)', () async {
    final (service, secrets, _, _, prefs) = await _service();
    addTearDown(service.dispose);
    final line = await service.registerOwner(relayUrl: 'http://relay.example.com', name: 'Aki');
    expect(line, matches(_japanese));
    expect(line, contains('https'));
    expect(service.state.owner.registered, isFalse);
    expect(secrets.values, isEmpty);
    expect(prefs.getString('sharing.owner.v1'), isNull);

    final empty = await service.registerOwner(relayUrl: '', name: 'Aki');
    expect(empty, matches(_japanese));
    final noName = await service.registerOwner(relayUrl: 'https://relay.example.com', name: '  ');
    expect(noName, matches(_japanese));
    expect(service.state.owner.registered, isFalse);
  });

  test('a relay that does not answer: the message says so and what to check; nothing stays behind', () async {
    final (service, secrets, _, _, prefs) = await _service();
    addTearDown(service.dispose);
    // a port nobody listens to
    final probe = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    final port = probe.port;
    await probe.close();
    final line = await service.registerOwner(relayUrl: 'http://127.0.0.1:$port', name: 'Aki');
    expect(line, matches(_japanese));
    expect(line, anyOf(contains('届きません'), contains('つなが')), reason: line);
    expect(service.state.owner.registered, isFalse);
    expect(prefs.getString('sharing.owner.v1'), isNull, reason: 'no record of a registration that did not happen');
    expect(secrets.values.keys.where((k) => k.startsWith('collab.owner')), isEmpty, reason: 'and no key of it');
    expect(service.state.busy, isFalse);
  });

  test('a wrong invitation is refused in Japanese before anything is made or sent', () async {
    final (service, secrets, providers, _, prefs) = await _service();
    addTearDown(service.dispose);
    for (final bad in ['', 'hello', 'https://example.com', 'ainum-collab://invite?relay=&owner=&code=']) {
      final line = await service.requestWithInvite(bad, guestName: 'Mina');
      expect(line, matches(_japanese), reason: 'invite "$bad"');
    }
    // a relay that is not https and not this device
    final http = await service.requestWithInvite('ainum-collab://invite?relay=${Uri.encodeComponent('http://relay.example.com')}&owner=own_${'a' * 24}&code=ABCDE-FGHJK', guestName: 'Mina');
    expect(http, matches(_japanese));
    expect(http, contains('https'));
    expect(service.state.myRequests, isEmpty);
    expect(secrets.values, isEmpty, reason: 'no key was made for a request that was not sent');
    expect(providers.providers, isEmpty);
    expect(prefs.getString('sharing.guest.v1'), isNull);
  });

  test('a relay that does not answer to a request: the request is not kept, and the message says what to do', () async {
    final (service, secrets, providers, _, _) = await _service();
    addTearDown(service.dispose);
    final probe = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    final port = probe.port;
    await probe.close();
    final invite = 'ainum-collab://invite?relay=${Uri.encodeComponent('http://127.0.0.1:$port')}&owner=own_${'a' * 24}&code=ABCDE-FGHJK';
    final line = await service.requestWithInvite(invite, guestName: 'Mina', note: 'お願いします');
    expect(line, matches(_japanese));
    expect(service.state.myRequests, isEmpty);
    expect(providers.providers, isEmpty);
    expect(secrets.values.keys.where((k) => k.contains('.token')), isEmpty);
  });

  test('which models can be shared, and why one cannot: no key, extra headers, another API, a duplicate name', () async {
    final (service, _, providers, _, _) = await _service();
    addTearDown(service.dispose);
    await providers.save(const ProviderConfig(id: 'keyed', label: 'Keyed', baseUrl: 'https://api.example.com/v1', models: [ModelConfig(id: 'm1', name: 'm1')]));
    await providers.setKey('keyed', 'sk-FAKE-1');
    await providers.save(const ProviderConfig(id: 'nokey', label: 'No key', baseUrl: 'https://other.example.com/v1', models: [ModelConfig(id: 'm2', name: 'm2')]));
    await providers.save(const ProviderConfig(id: 'dup', label: 'Dup', baseUrl: 'https://dup.example.com/v1', models: [ModelConfig(id: 'm1', name: 'm1')]));
    await providers.setKey('dup', 'sk-FAKE-2');
    await providers.save(const ProviderConfig(id: 'hdr', label: 'Headers', baseUrl: 'https://h.example.com/v1', models: [ModelConfig(id: 'm3', name: 'm3')], headers: {'X-A': 'b'}));
    await providers.setKey('hdr', 'sk-FAKE-3');
    // what others share with this device is never passed on
    await providers.save(const ProviderConfig(id: 'shared-x', label: '共有: Z', baseUrl: 'https://relay.example.com/v1', models: [ModelConfig(id: 'm9', name: 'm9')]));
    await providers.setKey('shared-x', 'agt_FAKE');
    await Future<void>.delayed(const Duration(milliseconds: 50));

    final models = service.state.owner.models;
    ShareableModel find(String provider, String id) => models.firstWhere((m) => m.providerLabel == provider && m.id == id);
    expect(find('Keyed', 'm1').available, isTrue);
    expect(find('No key', 'm2').available, isFalse);
    expect(find('No key', 'm2').reason, matches(_japanese));
    expect(find('Dup', 'm1').available, isFalse, reason: 'two providers cannot hand out the same model name');
    expect(find('Headers', 'm3').available, isFalse);
    expect(models.where((m) => m.id == 'm9'), isEmpty);
  });

  test('settings: the two keys have the safe defaults, and survive a round trip', () {
    const s = AppSettings();
    expect(s.sharingOwnerEnabled, isFalse);
    expect(s.sharingRelayUrl, '');
    final back = AppSettings.fromJson(s.copyWith(sharingOwnerEnabled: true, sharingRelayUrl: ' https://relay.example.com ').toJson());
    expect(back.sharingOwnerEnabled, isTrue);
    expect(back.sharingRelayUrl, 'https://relay.example.com');
    expect(AppSettings.fromJson(const {}).sharingOwnerEnabled, isFalse);
  });
}
