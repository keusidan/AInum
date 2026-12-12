// The sharing against the REAL relay binary (rust: `cargo build -p ainum-relay`, target/debug/ainum-relay).
//
// Two devices in one process, each with its own preferences, secret store, settings and provider store:
//  * the owner has a provider with a FAKE api key whose "provider" is a local HTTP server;
//  * the guest joins with the invitation, the owner approves, the guest chats through the provider the app made for it
//    (the same code path as any provider), the owner pauses and revokes.
// The fake key must not appear in anything the relay or the guest saw or stored.
//
// Skipped (with the reason) when the relay binary is not there. Set AINUM_RELAY_BIN to use another path
// (AINUM_RELAY_BIN=none forces the skip).
import 'dart:convert';
import 'dart:io';

import 'package:arce_ai/ai/provider.dart';
import 'package:arce_ai/ai/provider_config.dart';
import 'package:arce_ai/core/reply_event.dart';
import 'package:arce_ai/services/provider_store.dart';
import 'package:arce_ai/services/reply_notifier.dart';
import 'package:arce_ai/services/settings.dart';
import 'package:arce_ai/services/sharing_owner.dart' show ownerCaps;
import 'package:arce_ai/services/sharing_secrets.dart';
import 'package:arce_ai/services/sharing_service.dart';
import 'package:arce_ai/ui/sharing_state.dart';
import 'package:arce_ai_base/collab.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

const fakeKey = 'sk-FAKE-owner-key-0123456789abcdef-NOT-REAL';
const secretPrompt = 'SECRET-PROMPT-TEXT-4711';

String? findRelay() {
  if (Platform.environment['AINUM_RELAY_BIN'] == 'none') return null;
  for (final c in [Platform.environment['AINUM_RELAY_BIN'], '../target/debug/ainum-relay', '../target/release/ainum-relay']) {
    if (c != null && c.isNotEmpty && File(c).existsSync()) return File(c).absolute.path;
  }
  return null;
}

final String? relayBin = findRelay();
final String? skipReason = relayBin == null
    ? 'relay binary not found: run `cargo build -p ainum-relay` in the repository root '
        '(expected ../target/debug/ainum-relay relative to gui/, or set AINUM_RELAY_BIN)'
    : null;

/// A fake OpenAI-compatible provider: records the keys and bodies it was called with.
class FakeProvider {
  late HttpServer server;
  final keysSeen = <String>[];
  final bodies = <String>[];

  Future<void> start() async {
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((req) async {
      final body = await utf8.decodeStream(req);
      bodies.add(body);
      keysSeen.add((req.headers.value('authorization') ?? '').replaceFirst('Bearer ', ''));
      final stream = jsonDecode(body)['stream'] == true;
      if (stream) {
        req.response.bufferOutput = false;
        req.response.headers.contentType = ContentType('text', 'event-stream');
        for (final part in ['he', 'llo', ' world']) {
          req.response.write('data: {"choices":[{"delta":{"content":"$part"}}]}\n\n');
          await req.response.flush();
          await Future<void>.delayed(const Duration(milliseconds: 20));
        }
        req.response.write('data: {"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":5}}\n\ndata: [DONE]\n\n');
        await req.response.close();
      } else {
        req.response.headers.contentType = ContentType.json;
        req.response.write('{"choices":[{"message":{"role":"assistant","content":"hello world"}}],"usage":{"prompt_tokens":4,"completion_tokens":2}}');
        await req.response.close();
      }
    });
  }

  Future<void> stop() => server.close(force: true);
}

class RecordingNotifier extends ReplyNotifier {
  RecordingNotifier();
  final events = <ReplyEvent>[];

  @override
  bool get supported => true;

  @override
  Future<void> show(ReplyEvent event, {String group = ''}) async => events.add(event);
}

/// One device: its own preferences and secret stores, settings, providers and sharing service.
class Device {
  Device(this.prefs, this.settings, this.providers, this.secrets, this.service, this.notifier);

  final SharedPreferences prefs;
  final SettingsStore settings;
  final ProviderStore providers;
  final MemorySharingSecrets secrets;
  SharingService service;
  final RecordingNotifier notifier;

  SharingState get state => service.state;
}

Future<Device> newDevice({bool background = true, Duration poll = const Duration(milliseconds: 100)}) async {
  SharedPreferences.setMockInitialValues({});
  SharedPreferences.resetStatic();
  final prefs = await SharedPreferences.getInstance();
  final settings = SettingsStore(prefs);
  final providers = ProviderStore(prefs, secure: const FlutterSecureStorage());
  final secrets = MemorySharingSecrets();
  final notifier = RecordingNotifier();
  final service = SharingService(
    settings: settings,
    providers: providers,
    prefs: prefs,
    secrets: secrets,
    notifier: notifier,
    inForeground: () => !background,
    guestPollInterval: poll,
    socketInitialBackoff: const Duration(milliseconds: 100),
    socketMaxBackoff: const Duration(seconds: 1),
  );
  return Device(prefs, settings, providers, secrets, service, notifier);
}

Future<void> until(bool Function() cond, {Duration timeout = const Duration(seconds: 15), String? what}) async {
  final end = DateTime.now().add(timeout);
  while (!cond()) {
    if (DateTime.now().isAfter(end)) fail('timeout waiting for ${what ?? 'condition'}');
    await Future<void>.delayed(const Duration(milliseconds: 25));
  }
}

/// Everything a device keeps, as one text: its preferences and its secret store.
String dump(Device d) => [
      for (final k in d.prefs.getKeys()) '$k=${d.prefs.get(k)}',
      for (final e in d.secrets.values.entries) 'secret:${e.key}',
    ].join('\n');

Future<String> chat(Device guest, String providerId, {String model = 'm1', String prompt = secretPrompt}) async {
  final config = guest.providers.byId(providerId)!;
  final provider = guest.providers.build(config, model: config.modelById(model) ?? ModelConfig(id: model, name: model));
  final out = StringBuffer();
  await for (final delta in provider.stream(AiRequest(messages: [AiMessage(AiRole.user, text: prompt)], model: model, maxTokens: 100))) {
    if (delta is TextDelta) out.write(delta.text);
  }
  return out.toString();
}

void main() {
  if (skipReason != null) {
    test('real relay: join -> approve -> chat -> revoke', () {}, skip: skipReason);
    return;
  }
  FlutterSecureStorage.setMockInitialValues({});

  late Process relayProc;
  late Directory tmp;
  late Uri relayUrl;
  late FakeProvider provider;
  late Device owner;
  late Device guest;
  final relayLog = <String>[];

  setUpAll(() async {
    tmp = await Directory.systemTemp.createTemp('ainum-sharing-it');
    final probe = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    final port = probe.port;
    await probe.close();
    relayProc = await Process.start(relayBin!, ['--listen', '127.0.0.1:$port', '--state-file', '${tmp.path}/relay-state.json', '--snapshot-interval-secs', '1', '--verbose']);
    relayProc.stderr.transform(utf8.decoder).listen(relayLog.add);
    relayProc.stdout.transform(utf8.decoder).listen(relayLog.add);
    relayUrl = Uri.parse('http://127.0.0.1:$port');
    final conn = RelayConnection(relayUrl);
    final end = DateTime.now().add(const Duration(seconds: 10));
    while (true) {
      try {
        final r = await conn.send(const SignedRequest(method: 'GET', target: '/healthz', headers: [], body: []));
        if (r.ok) break;
      } on Object {
        // not up yet
      }
      if (DateTime.now().isAfter(end)) fail('the relay did not start: ${relayLog.join()}');
      await Future<void>.delayed(const Duration(milliseconds: 50));
    }
    conn.close();
    provider = FakeProvider();
    await provider.start();
    owner = await newDevice();
    // the owner's provider (a local address: the owner allows it, as the setting says)
    await owner.settings.update((s) => s.copyWith(httpRequestAllowInsecure: true));
    await owner.providers.save(ProviderConfig(
      id: 'prov',
      label: 'Fake',
      baseUrl: 'http://127.0.0.1:${provider.server.port}/v1',
      models: const [ModelConfig(id: 'm1', name: 'm1'), ModelConfig(id: 'm2', name: 'm2')],
    ));
    await owner.providers.setKey('prov', fakeKey);
    guest = await newDevice(background: false);
    await owner.service.start();
    await guest.service.start();
  });

  tearDownAll(() async {
    owner.service.dispose();
    guest.service.dispose();
    relayProc.kill();
    await relayProc.exitCode.timeout(const Duration(seconds: 5), onTimeout: () => -1);
    await provider.stop();
    await tmp.delete(recursive: true);
  });

  late InviteInfo invite;
  late String sharedId;
  late String grantId;

  test('the owner registers: the invitation is shown once, with the code; nothing is on yet', () async {
    expect(owner.state.owner.registered, isFalse);
    expect(owner.state.owner.link, OwnerLink.notRegistered);
    final text = await owner.service.registerOwner(relayUrl: relayUrl.toString(), name: 'Alice');
    expect(text, startsWith('登録しました'));
    final fresh = owner.state.freshInvite!;
    invite = fresh;
    expect(Invite.parse(fresh.text), isNotNull);
    expect(fresh.text, contains(fresh.code));
    expect(fresh.code, matches(RegExp(r'^[A-Z2-9]{5}-[A-Z2-9]{5}$')));
    expect(owner.state.owner.registered, isTrue);
    expect(owner.state.owner.enabled, isFalse, reason: 'registering does not switch sharing on');
    expect(owner.settings.value.sharingRelayUrl, relayUrl.toString());
    expect(owner.secrets.values.keys, contains('collab.owner.seed'));
    expect(dump(owner), isNot(contains(owner.secrets.values['collab.owner.seed']!)), reason: 'the seed is only in the secret store');
    owner.service.dismissInvite();
    expect(owner.state.freshInvite, isNull, reason: 'shown once');
    expect(await owner.service.setOwnerSharing(true), contains('オン'));
    await until(() => owner.state.owner.link == OwnerLink.connected, what: 'the owner socket');
    expect(owner.state.statusLabel, '接続中');
    expect(owner.state.owner.models.where((m) => m.available).map((m) => m.id), ['m1', 'm2']);
  });

  test('guest: a wrong invitation is refused in words; a good one makes a pending request and a notification at the owner', () async {
    expect(await guest.service.requestWithInvite('hello'), contains('招待を読めません'));
    final wrong = Invite(relayUrl: relayUrl, ownerId: Invite.parse(invite.text)!.ownerId, pairingCode: 'AAAAA-AAAAA').toText();
    expect(await guest.service.requestWithInvite(wrong, guestName: 'Bob'), contains('招待が合っていません'));
    expect(guest.state.myRequests, isEmpty);
    expect(await guest.service.requestWithInvite('ainum-collab://invite?relay=http%3A%2F%2Fexample.com&owner=own_${'a' * 24}&code=AAAAA-AAAAA'), contains('http'));

    final text = await guest.service.requestWithInvite(invite.text, guestName: 'Bob', note: 'please let me try');
    expect(text, contains('申請しました'));
    expect(guest.state.myRequests.single.phase, RequestPhase.pending);
    expect(guest.state.myRequests.single.detail, startsWith('返事待ち'));
    // asking twice is refused while the first waits
    expect(await guest.service.requestWithInvite(invite.text, guestName: 'Bob'), contains('もう申請しています'));

    final seedName = guest.secrets.values.keys.firstWhere((k) => k.endsWith('.seed'));
    final guestKey = KeyPair.fromSeedB64(guest.secrets.values[seedName]!)!;
    expect(dump(guest), isNot(contains(guestKey.seed)), reason: 'the guest seed is only in the secret store');

    await until(() => owner.state.pendingRequests.isNotEmpty, what: 'the request at the owner');
    final pending = owner.state.pendingRequests.single;
    expect(pending.who, 'Bob');
    expect(pending.note, 'please let me try');
    expect(pending.fingerprint, guestKey.fingerprintText, reason: 'the owner can check the key out of band');
    expect(owner.notifier.events, hasLength(1), reason: 'the app was in the background');
    expect(owner.notifier.events.single.kind, ReplyEventKind.needsYou);
    expect(owner.notifier.events.single.body, contains('Bob'));
  });

  test('owner: the form offers only models that are on; over the caps is refused, not lowered', () async {
    final id = owner.state.pendingRequests.single.id;
    final form = (await owner.service.approvalFormFor(id))!;
    expect(form.blocker, isEmpty);
    expect(form.models.map((m) => m.id), ['m1', 'm2']);
    // what the form is filled with: no model is chosen for the owner; 400,000 tokens over the whole grant, 60 a minute, 4 at once, 7 days, no tools
    expect(form.initial.models, isEmpty);
    expect(form.initial.budgetTokens, 400000);
    expect(form.initial.requestsPerMinute, 60);
    expect(form.initial.maxConcurrency, 4);
    expect(form.initial.ttlSecs, 7 * 86400);
    expect(form.initial.periodSecs, isNull, reason: 'no period: the budget is spent over the whole grant');
    expect(form.initial.allowTools, isFalse);
    expect(owner.service.scopeProblem(form.initial), contains('1 つ以上'), reason: 'the owner has to choose a model first');
    // the ceilings did not change
    expect(ownerCaps.maxBudgetTokens, 5000000);
    expect(ownerCaps.maxRequestsPerMinute, 120);
    expect(ownerCaps.maxConcurrency, 4);
    expect(ownerCaps.minTtlSecs, 300);
    expect(ownerCaps.maxTtlSecs, 30 * 86400);

    final base = form.initial.copyWith(models: ['m1']);
    ScopeInput over(ScopeInput i) => i;
    final tooMuch = base.copyWith(budgetTokens: ownerCaps.maxBudgetTokens + 1);
    expect(owner.service.scopeProblem(over(tooMuch)), contains('上限'));
    final tooFast = base.copyWith(requestsPerMinute: ownerCaps.maxRequestsPerMinute + 1);
    expect(owner.service.scopeProblem(tooFast), contains('上限'));
    final tooLong = base.copyWith(ttlSecs: ownerCaps.maxTtlSecs + 1);
    expect(owner.service.scopeProblem(tooLong), contains('上限'));
    final notOn = form.initial.copyWith(models: ['not-a-model']);
    expect(owner.service.scopeProblem(notOn), contains('共有できません'));
    expect(owner.service.scopeProblem(form.initial.copyWith(models: [])), contains('1 つ以上'));
    expect(owner.service.scopeProblem(base), isNull);

    expect(await owner.service.approveWith(id, tooMuch), contains('上限'));
    expect(owner.state.pendingRequests, hasLength(1), reason: 'a refused approval gives nothing and keeps the request');
    expect(owner.state.grants, isEmpty);
    expect(await owner.service.approve(id), contains('決めてから'), reason: 'there is no approval without choosing');
  });

  test('approve -> the guest stores the token at once, gets the provider, and chats through it; the key never leaves the owner', () async {
    final id = owner.state.pendingRequests.single.id;
    final scope = ScopeInput(models: const ['m1'], budgetTokens: 50000, periodSecs: 3600, requestsPerMinute: 30, maxConcurrency: 2, ttlSecs: 3600);
    expect(await owner.service.approveWith(id, scope), contains('許可しました'));
    expect(owner.state.pendingRequests, isEmpty);
    grantId = owner.state.grants.single.id;
    expect(owner.state.grants.single.guest, 'Bob');
    expect(owner.state.grants.single.models, ['m1']);

    await until(() => guest.state.sharedWithMe.isNotEmpty, what: 'the guest to collect the grant');
    final shared = guest.state.sharedWithMe.single;
    sharedId = shared.id;
    expect(shared.label, '共有: Alice');
    expect(shared.providerId, 'shared-$sharedId');
    expect(shared.models, ['m1']);
    expect(shared.status, ShareStatus.active);
    expect(guest.state.myRequests, isEmpty, reason: 'the request is done');
    expect(guest.state.sharedWithMe.single.budgetTokens, 50000);
    expect(guest.state.sharedWithMe.single.expiresAt, isNotNull);

    final token = guest.secrets.values['collab.guest.$sharedId.token']!;
    expect(looksLikeToken(token), isTrue, reason: 'the token is in the secret store');
    expect(dump(guest), isNot(contains(token)), reason: 'the token is in no preference');
    final config = guest.providers.byId('shared-$sharedId')!;
    expect(config.label, '共有: Alice');
    expect(config.baseUrl, '${relayUrl.toString()}/v1');
    expect(config.models.map((m) => m.id), ['m1']);
    expect(config.supportsTools, isFalse, reason: 'tools are off unless the owner allowed them');
    expect(guest.providers.keyOf('shared-$sharedId'), token, reason: 'the key of the shared provider is the token');
    expect(guest.providers.hasKey('shared-$sharedId'), isTrue);

    // chat through the provider the app made, like for any provider
    final answer = await chat(guest, 'shared-$sharedId');
    expect(answer, 'hello world');
    expect(provider.keysSeen.last, fakeKey, reason: 'the provider got the owner key, from the owner device only');
    expect(provider.bodies.last, contains(secretPrompt));
    expect(provider.keysSeen.toSet(), {fakeKey});
    expect(provider.keysSeen, isNot(contains(token)));

    // the budget moves with what was used
    await until(() => owner.state.grants.single.usedTokens > 0, what: 'the owner meter');
    expect(owner.state.grants.single.usedTokens, 16);
    expect(owner.state.grants.single.totalRequests, 1);
    expect(await guest.service.refresh(), '更新しました');
    expect(guest.state.sharedWithMe.single.remainingTokens, 50000 - 16);
  });

  test('a model that was not granted is refused; the owner can pause, edit and revoke', () async {
    // m2 is on at the owner but not granted
    final config = guest.providers.byId('shared-$sharedId')!;
    final p = guest.providers.build(config, model: const ModelConfig(id: 'm2', name: 'm2'));
    await expectLater(
      p.stream(const AiRequest(messages: [AiMessage(AiRole.user, text: 'x')], model: 'm2')).drain<void>(),
      throwsA(isA<AiProviderException>().having((e) => e.statusCode, 'status', 403)),
    );

    expect(await owner.service.setGrantPaused(grantId, true), contains('一時停止'));
    expect(owner.state.grants.single.status, ShareStatus.paused);
    await expectLater(chat(guest, 'shared-$sharedId'), throwsA(isA<AiProviderException>().having((e) => e.statusCode, 'status', 403)));
    await guest.service.refresh();
    expect(guest.state.sharedWithMe.single.status, ShareStatus.paused);
    expect(guest.state.sharedWithMe.single.detail, contains('一時停止'));
    expect(await owner.service.setGrantPaused(grantId, false), contains('再開'));
    expect(await chat(guest, 'shared-$sharedId'), 'hello world');

    // edit: the models of the grant change and the guest's provider follows
    final form = (await owner.service.editFormFor(grantId))!;
    expect(form.initial.models, ['m1']);
    expect(await owner.service.updateGrant(grantId, form.initial.copyWith(models: ['m1', 'm2'], budgetTokens: ownerCaps.maxBudgetTokens + 1)), contains('上限'));
    expect(await owner.service.updateGrant(grantId, form.initial.copyWith(models: ['m1', 'm2'])), contains('変更しました'));
    await guest.service.refresh();
    expect(guest.state.sharedWithMe.single.models, ['m1', 'm2']);
    expect(guest.providers.byId('shared-$sharedId')!.models.map((m) => m.id), ['m1', 'm2']);

    await owner.service.flush();
    // the owner restarts: the grants and their meters come back from the saved state
    final used = owner.state.grants.single.usedTokens;
    owner.service.dispose();
    owner.service = SharingService(
      settings: owner.settings,
      providers: owner.providers,
      prefs: owner.prefs,
      secrets: owner.secrets,
      notifier: owner.notifier,
      inForeground: () => false,
      socketInitialBackoff: const Duration(milliseconds: 100),
    );
    await owner.service.start();
    expect(owner.state.owner.registered, isTrue);
    expect(owner.state.grants.single.id, grantId);
    expect(owner.state.grants.single.usedTokens, used);
    await until(() => owner.state.owner.link == OwnerLink.connected, what: 'the owner socket after the restart');
    expect(await chat(guest, 'shared-$sharedId'), 'hello world', reason: 'answered by the restarted owner');
  });

  test('revoke: the guest cannot chat any more and the page says why; leaving removes the provider and the secrets', () async {
    expect(await owner.service.revoke(grantId), contains('取り消しました'));
    expect(owner.state.grants.single.status, ShareStatus.revoked);
    expect(owner.state.grants.single.ended, isTrue);
    await expectLater(chat(guest, 'shared-$sharedId'), throwsA(isA<AiProviderException>().having((e) => e.statusCode, 'status', 401)));
    await guest.service.refresh();
    expect(guest.state.sharedWithMe.single.status, ShareStatus.revoked);
    expect(guest.state.sharedWithMe.single.detail, contains('取り消され'));

    expect(await guest.service.leave(sharedId), contains('やめました'));
    expect(guest.state.sharedWithMe, isEmpty);
    expect(guest.providers.byId('shared-$sharedId'), isNull);
    expect(guest.providers.keyOf('shared-$sharedId'), isEmpty);
    expect(guest.secrets.values.keys.where((k) => k.startsWith('collab.guest')), isEmpty, reason: 'the token and the key are gone');
  });

  test('deny and block; a withdrawn request; the owner can make a new invitation', () async {
    Future<String> askAs(String name) => guest.service.requestWithInvite(invite.text, guestName: name);
    expect(await askAs('Carol'), contains('申請しました'));
    await until(() => owner.state.pendingRequests.length == 1, what: 'the request of Carol');
    expect(await owner.service.deny(owner.state.pendingRequests.single.id), contains('断りました'));
    await until(() => guest.state.myRequests.single.phase == RequestPhase.denied, what: 'the denial');
    expect(guest.state.myRequests.single.detail, contains('断られました'));
    expect(await guest.service.dismissRequest(guest.state.myRequests.single.id), '消しました');
    expect(guest.state.myRequests, isEmpty);

    expect(await askAs('Dave'), contains('申請しました'));
    await until(() => owner.state.pendingRequests.length == 1, what: 'the request of Dave');
    expect(await guest.service.dismissRequest(guest.state.myRequests.single.id), '申請を取り下げました');
    await until(() => owner.state.pendingRequests.isEmpty, what: 'the withdrawal at the owner');

    // the invitation: a new code ends the old one
    expect(await owner.service.rotatePairingCode(), contains('作り直しました'));
    final fresh = owner.state.freshInvite!;
    expect(fresh.code, isNot(invite.code));
    expect(await askAs('Erin'), contains('招待が合っていません'), reason: 'the old code does not work');
    expect(await guest.service.requestWithInvite(fresh.text, guestName: 'Erin'), contains('申請しました'));
    await until(() => owner.state.pendingRequests.length == 1, what: 'the request of Erin');
    expect(await owner.service.block(owner.state.pendingRequests.single.id), contains('ブロック'));
    await until(() => guest.state.myRequests.single.phase == RequestPhase.denied, what: 'the block');
    expect(await guest.service.dismissRequest(guest.state.myRequests.single.id), '消しました');
    owner.service.dismissInvite();
  });

  test('the owner switches sharing off: it says so, and the link goes off', () async {
    expect(await owner.service.setOwnerSharing(false), contains('オフ'));
    expect(owner.state.owner.link, OwnerLink.off);
    expect(owner.state.statusLabel, 'オフ');
    expect(owner.settings.value.sharingOwnerEnabled, isFalse);
  });

  test('the fake key reaches the provider and nothing else: not the relay, not its log or snapshot, not the guest', () async {
    owner.service.dispose();
    relayProc.kill(ProcessSignal.sigint);
    expect(await relayProc.exitCode.timeout(const Duration(seconds: 15)), 0);
    final snapshot = File('${tmp.path}/relay-state.json').readAsStringSync();
    await Future<void>.delayed(const Duration(milliseconds: 100));
    final log = relayLog.join();
    expect(provider.keysSeen, isNotEmpty);
    expect(provider.keysSeen.toSet(), {fakeKey});
    expect(log, isNotEmpty);
    final forms = [fakeKey, base64.encode(utf8.encode(fakeKey)), 'sk-FAKE-owner-key'];
    final seenByOthers = {
      'relay log': log,
      'relay snapshot': snapshot,
      'guest preferences and secret names': dump(guest),
      'guest secrets': guest.secrets.values.values.join('\n'),
      'owner agent state': owner.prefs.getString('sharing.agent.v1') ?? '',
      'owner sharing record': owner.prefs.getString('sharing.owner.v1') ?? '',
      'owner settings': owner.prefs.getString('settings.v1') ?? jsonEncode(owner.settings.value.toJson()),
    };
    for (final form in forms) {
      seenByOthers.forEach((where, text) => expect(text, isNot(contains(form)), reason: 'the key is in $where'));
    }
    expect(owner.prefs.getString('sharing.agent.v1'), isNotNull);
    expect(log, isNot(contains(secretPrompt)));
    expect(snapshot, isNot(contains(secretPrompt)));
  });
}
