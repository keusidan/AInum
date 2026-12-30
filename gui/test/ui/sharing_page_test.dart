import 'package:arce_ai_base/collab.dart' show approvalDefaultBudgetTokens, approvalDefaultConcurrency, approvalDefaultRequestsPerMinute, approvalDefaultPeriodSecs, approvalDefaultTtlSecs;
import 'package:arce_ai/ui/app_scope.dart';
import 'package:arce_ai/ui/arce_text_field.dart';
import 'package:arce_ai/ui/settings_pages.dart';
import 'package:arce_ai/ui/sharing_state.dart';
import 'package:arce_ai/ui/theme.dart';
import 'package:arce_ai/ui/widgets.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show makeApp, setSize;

/// A controller that knows the whole sharing page: the state is set by the test, every action is recorded.
class FakeOwnerSharing extends SharingController {
  FakeOwnerSharing(this._state);

  SharingState _state;
  final calls = <String>[];
  ApprovalForm? form;
  String? problem;
  bool dismissed = false;
  int refreshes = 0;

  @override
  SharingState get state => _state;

  void set(SharingState state) {
    _state = state;
    notifyListeners();
  }

  @override
  bool get supportsInvites => true;

  @override
  Future<String> requestAccess(String owner) async => 'no';

  @override
  Future<String> requestWithInvite(String invite, {String guestName = '', String note = ''}) async {
    calls.add('invite:$invite|$guestName|$note');
    return '申請しました';
  }

  @override
  Future<String> approve(String requestId) async => 'no';

  @override
  Future<String> deny(String requestId) async {
    calls.add('deny:$requestId');
    return '断りました';
  }

  @override
  Future<String> block(String requestId) async {
    calls.add('block:$requestId');
    return 'ブロックしました';
  }

  @override
  Future<String> revoke(String grantId) async {
    calls.add('revoke:$grantId');
    return '取り消しました';
  }

  @override
  Future<String> refresh() async {
    refreshes++;
    return '';
  }

  @override
  Future<String> leave(String sharedId) async {
    calls.add('leave:$sharedId');
    return 'やめました';
  }

  @override
  Future<String> dismissRequest(String requestId) async {
    calls.add('dismiss:$requestId');
    return '取り下げました';
  }

  @override
  Future<String> setOwnerSharing(bool on) async {
    calls.add('sharing:$on');
    return on ? 'オンにしました' : 'オフにしました';
  }

  @override
  Future<String> registerOwner({required String relayUrl, required String name, String registrationCode = ''}) async {
    calls.add('register:$relayUrl|$name|$registrationCode');
    return '登録しました';
  }

  @override
  Future<String> unregisterOwner() async {
    calls.add('unregister');
    return '解除しました';
  }

  @override
  Future<String> rotatePairingCode() async {
    calls.add('rotate');
    return '作り直しました';
  }

  @override
  void dismissInvite() {
    dismissed = true;
    _state = SharingState(
      connected: _state.connected,
      statusLabel: _state.statusLabel,
      canRequest: _state.canRequest,
      owner: _state.owner,
      pendingRequests: _state.pendingRequests,
      grants: _state.grants,
    );
  }

  @override
  Future<ApprovalForm?> approvalFormFor(String requestId) async => form;

  @override
  Future<String> approveWith(String requestId, ScopeInput input) async {
    calls.add('approveWith:$requestId|${input.models.join(',')}|${input.budgetTokens}|${input.periodSecs}|${input.requestsPerMinute}|${input.ttlSecs}|${input.allowTools}');
    return '許可しました';
  }

  @override
  Future<ApprovalForm?> editFormFor(String grantId) async => form;

  @override
  Future<String> updateGrant(String grantId, ScopeInput input) async {
    calls.add('update:$grantId|${input.models.join(',')}|${input.budgetTokens}');
    return '変更しました';
  }

  @override
  Future<String> setGrantPaused(String grantId, bool paused) async {
    calls.add('pause:$grantId:$paused');
    return paused ? '止めました' : '再開しました';
  }

  @override
  String? scopeProblem(ScopeInput input, {ScopeCaps? caps}) {
    caps ??= const ScopeCaps();
    if (problem != null) return problem;
    if (input.budgetTokens > caps.maxBudgetTokens) return '予算が上限を超えています。上限以下の数にしてください。';
    if (input.models.isEmpty) return 'モデルを1つ以上選んでください。';
    return null;
  }
}

const _form = ApprovalForm(
  who: 'Ren',
  fingerprint: 'AAAA BBBB CCCC DDDD',
  note: '週末だけ使いたい',
  models: [
    ShareableModel(id: 'flash', providerLabel: 'Gemini'),
    ShareableModel(id: 'pro', providerLabel: 'Gemini'),
    ShareableModel(id: 'mini', providerLabel: 'Other', available: false, reason: 'キーがありません'),
  ],
  initial: ScopeInput(models: ['flash'], budgetTokens: 100000, periodSecs: 86400, requestsPerMinute: 30, maxConcurrency: 2, ttlSecs: 86400),
  caps: ScopeCaps(maxBudgetTokens: 5000000),
);

SharingState _full({InviteInfo? invite}) => SharingState(
      connected: true,
      statusLabel: '接続中',
      canRequest: true,
      freshInvite: invite,
      owner: const OwnerState(
        available: true,
        registered: true,
        enabled: true,
        link: OwnerLink.connected,
        detail: 'つながっています',
        relayUrl: 'https://relay.example',
        name: 'Aki',
        models: [ShareableModel(id: 'flash', providerLabel: 'Gemini'), ShareableModel(id: 'mini', providerLabel: 'Other', available: false, reason: 'キーがありません')],
      ),
      sharedWithMe: [
        SharedProvider(
          id: 's1',
          label: '共有: Mina',
          ownerName: 'Mina',
          providerId: 'shared-s1',
          remainingTokens: 49984,
          budgetTokens: 50000,
          expiresAt: DateTime(2027),
        ),
      ],
      myRequests: [AccessRequest(id: 'r1', who: 'Sora', providerLabel: '共有', at: DateTime(2026), detail: '返事を待っています')],
      pendingRequests: [AccessRequest(id: 'p1', who: 'Ren', providerLabel: 'Gemini', at: DateTime(2026), fingerprint: 'AAAA BBBB CCCC DDDD', note: '週末だけ使いたい')],
      grants: [AccessGrant(id: 'g1', guest: 'Kou', providerLabel: 'Gemini', usedTokens: 16, remainingTokens: 99984, budgetTokens: 100000, periodSecs: 86400)],
    );

Future<void> pumpPage(WidgetTester tester, SharingController sharing, {Size size = const Size(411, 3000)}) async {
  setSize(tester, size);
  final app = await makeApp(tester);
  await tester.pumpWidget(MaterialApp(
    theme: buildTheme(Brightness.dark),
    home: ArceScope(app: app, child: Scaffold(body: SingleChildScrollView(child: SharingSettings(controller: sharing)))),
  ));
  await tester.pump();
}

/// A test of the page: the toasts of the actions have run out when it ends.
void page(String description, Future<void> Function(WidgetTester tester) body) => testWidgets(description, (tester) async {
      await body(tester);
      await tester.pump(const Duration(seconds: 30));
    });

void main() {
  group('Sharing page, owner and guest flows', () {
    page('SHARE-002 opening the page looks at the relays once', (tester) async {
      final sharing = FakeOwnerSharing(_full());
      await pumpPage(tester, sharing);
      await tester.pump();
      expect(sharing.refreshes, 1);
      sharing.set(_full());
      await tester.pump();
      expect(sharing.refreshes, 1, reason: 'a change of the state is not a reason to ask again');
    });

    page('SHARE-011 SHARE-023 SHARE-024 SHARE-032 both sides are shown with the words of the terms', (tester) async {
      await pumpPage(tester, FakeOwnerSharing(_full()));
      for (final word in ['ゲスト', 'オーナー', '承認待ち', '許可中', 'アクセスを申請', '共有されたもの', '共有する']) {
        expect(find.text(word), findsOneWidget, reason: word);
      }
      expect(find.text('共有: Mina'), findsOneWidget);
      expect(find.textContaining('残り 49,984 / 50,000'), findsOneWidget);
      expect(find.textContaining('AAAA BBBB CCCC DDDD'), findsOneWidget, reason: 'the fingerprint of the guest');
      expect(find.textContaining('週末だけ使いたい'), findsOneWidget, reason: 'the note of the guest');
      expect(find.textContaining('使用 16'), findsOneWidget);
      expect(find.textContaining('キーがありません'), findsOneWidget, reason: 'a model without a key is said, before a guest asks');
    });

    page('SHARE-007 the guest sends an invitation with a name and a note', (tester) async {
      final sharing = FakeOwnerSharing(_full());
      await pumpPage(tester, sharing);
      await tester.tap(find.byKey(const ValueKey('share-request')));
      await tester.pumpAndSettle();
      expect(find.byType(ArceTextField), findsNWidgets(3));
      await tester.enterText(find.byKey(const ValueKey('request-invite')), 'ainum-collab://invite?relay=https%3A%2F%2Fr.example&owner=o&code=ABCDE-FGHJK');
      await tester.enterText(find.byKey(const ValueKey('request-name')), 'Mina');
      await tester.enterText(find.byKey(const ValueKey('request-note')), 'よろしく');
      await tester.tap(find.byKey(const ValueKey('request-send')));
      await tester.pumpAndSettle();
      expect(sharing.calls, ['invite:ainum-collab://invite?relay=https%3A%2F%2Fr.example&owner=o&code=ABCDE-FGHJK|Mina|よろしく']);
    });

    page('SHARE-010 SHARE-012 the guest leaves a shared provider and withdraws a request', (tester) async {
      final sharing = FakeOwnerSharing(_full());
      await pumpPage(tester, sharing);
      await tester.tap(find.byKey(const ValueKey('share-leave-s1')));
      await tester.tap(find.byKey(const ValueKey('share-dismiss-r1')));
      await tester.pump();
      expect(sharing.calls, ['leave:s1', 'dismiss:r1']);
    });

    page('SHARE-003 SHARE-004 SHARE-006 the request button waits while the service is not reachable', (tester) async {
      final sharing = FakeOwnerSharing(const SharingState(connected: false, canRequest: false, statusLabel: '接続できません', problem: 'リレーに届きません。アドレスと回線を確かめてください。'));
      await pumpPage(tester, sharing);
      expect(find.text('接続できません'), findsOneWidget);
      expect(find.textContaining('リレーに届きません'), findsOneWidget);
      expect(tester.widget<SoftButton>(find.byKey(const ValueKey('share-request'))).onTap, isNull);
    });

    page('SHARE-017 SHARE-019 registering sends the address, the name and the code; the invitation is shown once with copy buttons', (tester) async {
      final sharing = FakeOwnerSharing(const SharingState(
        connected: false,
        owner: OwnerState(available: true, link: OwnerLink.notRegistered, detail: '登録していません'),
      ));
      await pumpPage(tester, sharing);
      await tester.tap(find.byKey(const ValueKey('share-register')));
      await tester.pumpAndSettle();
      await tester.enterText(find.byKey(const ValueKey('register-url')), 'https://relay.example');
      await tester.enterText(find.byKey(const ValueKey('register-name')), 'Aki');
      await tester.enterText(find.byKey(const ValueKey('register-code')), 'reg-1');
      await tester.tap(find.byKey(const ValueKey('register-send')));
      await tester.pumpAndSettle();
      expect(sharing.calls, ['register:https://relay.example|Aki|reg-1']);

      // the service hands out a fresh invitation
      final copied = <String>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
        if (call.method == 'Clipboard.setData') copied.add((call.arguments as Map)['text'] as String);
        return null;
      });
      addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(SystemChannels.platform, null));
      sharing.set(SharingState(
        owner: const OwnerState(available: true, registered: true, link: OwnerLink.off, relayUrl: 'https://relay.example', name: 'Aki'),
        freshInvite: const InviteInfo(text: 'ainum-collab://invite?relay=x&owner=o&code=ABCDE-FGHJK', code: 'ABCDE-FGHJK'),
      ));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('invite-code')), findsOneWidget);
      expect(find.text('ABCDE-FGHJK'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('invite-copy')));
      await tester.tap(find.byKey(const ValueKey('invite-copy-code')));
      await tester.pump();
      expect(copied, ['ainum-collab://invite?relay=x&owner=o&code=ABCDE-FGHJK', 'ABCDE-FGHJK']);
      await tester.tap(find.byKey(const ValueKey('invite-close')));
      await tester.pumpAndSettle();
      expect(sharing.dismissed, isTrue);
      expect(find.byKey(const ValueKey('invite-code')), findsNothing, reason: 'shown once');
      await tester.pump(const Duration(seconds: 30));
    });

    page('SHARE-014 SHARE-016 SHARE-020 SHARE-021 the switch, the new code and the unregistering reach the controller', (tester) async {
      final sharing = FakeOwnerSharing(_full());
      await pumpPage(tester, sharing);
      await tester.tap(find.byKey(const ValueKey('share-owner-switch')));
      await tester.tap(find.byKey(const ValueKey('share-rotate')));
      await tester.pump();
      expect(sharing.calls, ['sharing:false', 'rotate']);
      await tester.tap(find.byKey(const ValueKey('share-unregister')));
      await tester.pumpAndSettle();
      expect(sharing.calls.length, 2, reason: 'a confirmation comes first');
      await tester.tap(find.text('解除する'));
      await tester.pumpAndSettle();
      expect(sharing.calls.last, 'unregister');
      await tester.pump(const Duration(seconds: 30));
    });

    page('SHARE-026 approval: only the models that can be given are on offer, and what is over the limit is refused (not lowered)', (tester) async {
      final sharing = FakeOwnerSharing(_full())..form = _form;
      await pumpPage(tester, sharing, size: const Size(600, 3000));
      await tester.tap(find.byKey(const ValueKey('share-approve-p1')));
      await tester.pumpAndSettle();
      expect(find.textContaining('AAAA BBBB CCCC DDDD'), findsWidgets);
      // the model without a key cannot be ticked
      final mini = tester.widget<CheckboxListTile>(find.byKey(const ValueKey('scope-model-mini')));
      expect(mini.onChanged, isNull);
      expect(find.textContaining('キーがありません'), findsWidgets);

      // over the cap: the problem is written, the button is off
      await tester.enterText(find.byKey(const ValueKey('scope-budget')), '9000000');
      await tester.pump();
      expect(find.byKey(const ValueKey('scope-problem')), findsOneWidget);
      expect(tester.widget<TextButton>(find.byKey(const ValueKey('scope-confirm'))).onPressed, isNull);

      // a second model, a fair budget
      await tester.tap(find.byKey(const ValueKey('scope-model-pro')));
      await tester.enterText(find.byKey(const ValueKey('scope-budget')), '200000');
      await tester.pump();
      expect(find.byKey(const ValueKey('scope-problem')), findsNothing);
      await tester.tap(find.byKey(const ValueKey('scope-confirm')));
      await tester.pumpAndSettle();
      expect(sharing.calls, ['approveWith:p1|flash,pro|200000|86400|30|86400|false']);
    });

    page('SHARE-027 approval without a model to share says why and cannot be confirmed', (tester) async {
      final sharing = FakeOwnerSharing(_full())
        ..form = const ApprovalForm(
          who: 'Ren',
          models: [ShareableModel(id: 'mini', providerLabel: 'Other', available: false, reason: 'キーがありません')],
          initial: ScopeInput(models: [], budgetTokens: 1000, periodSecs: null, requestsPerMinute: 10, maxConcurrency: 1, ttlSecs: 3600),
          blocker: '共有できるモデルがありません。モデル設定で、キーのあるプロバイダを用意してください。',
        );
      await pumpPage(tester, sharing, size: const Size(600, 3000));
      await tester.tap(find.byKey(const ValueKey('share-approve-p1')));
      await tester.pumpAndSettle();
      expect(find.textContaining('共有できるモデルがありません'), findsWidgets);
      expect(tester.widget<TextButton>(find.byKey(const ValueKey('scope-confirm'))).onPressed, isNull);
      expect(sharing.calls, isEmpty);
    });

    page('SHARE-028 approval starts from 400,000 tokens (over the whole grant), 60 a minute, 4 at once, 7 days, no tools and no model chosen', (tester) async {
      final sharing = FakeOwnerSharing(_full())
        ..form = const ApprovalForm(
          who: 'Ren',
          models: [ShareableModel(id: 'flash', providerLabel: 'Gemini'), ShareableModel(id: 'pro', providerLabel: 'Gemini')],
          initial: ScopeInput(
            models: [],
            budgetTokens: approvalDefaultBudgetTokens,
            periodSecs: approvalDefaultPeriodSecs,
            requestsPerMinute: approvalDefaultRequestsPerMinute,
            maxConcurrency: approvalDefaultConcurrency,
            ttlSecs: approvalDefaultTtlSecs,
          ),
        );
      await pumpPage(tester, sharing, size: const Size(600, 3000));
      await tester.tap(find.byKey(const ValueKey('share-approve-p1')));
      await tester.pumpAndSettle();
      String text(String key) => tester.widget<ArceTextField>(find.byKey(ValueKey(key))).controller.text;
      expect(text('scope-budget'), '400000');
      expect(text('scope-rpm'), '60');
      expect(text('scope-concurrency'), '4');
      expect(find.text('期間全体'), findsWidgets, reason: 'a budget without a period is spent over the whole grant');
      expect(find.textContaining('上限 5,000,000'), findsOneWidget, reason: 'the ceilings are the same as before');
      expect(find.textContaining('上限 120'), findsOneWidget);
      expect(find.textContaining('上限 4'), findsOneWidget);
      expect(find.text('7 日'), findsWidgets);
      expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('scope-tools'))).value, isFalse);
      for (final id in ['flash', 'pro']) {
        expect(tester.widget<CheckboxListTile>(find.byKey(ValueKey('scope-model-$id'))).value, isFalse, reason: 'the owner chooses');
      }
      expect(tester.widget<TextButton>(find.byKey(const ValueKey('scope-confirm'))).onPressed, isNull, reason: 'no model, no approval');

      await tester.tap(find.byKey(const ValueKey('scope-model-flash')));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('scope-confirm')));
      await tester.pumpAndSettle();
      expect(sharing.calls, ['approveWith:p1|flash|400000|$approvalDefaultPeriodSecs|60|604800|false']);
    });

    page('SHARE-030 SHARE-031 deny and block reach the controller; pause, change and revoke work on a grant', (tester) async {
      final sharing = FakeOwnerSharing(_full())..form = _form;
      await pumpPage(tester, sharing, size: const Size(600, 3000));
      await tester.tap(find.text('断る'));
      await tester.tap(find.text('ブロック'));
      await tester.tap(find.byKey(const ValueKey('share-pause-g1')));
      await tester.tap(find.text('取り消す'));
      await tester.pump();
      expect(sharing.calls, ['deny:p1', 'block:p1', 'pause:g1:true', 'revoke:g1']);

      await tester.tap(find.byKey(const ValueKey('share-edit-g1')));
      await tester.pumpAndSettle();
      await tester.enterText(find.byKey(const ValueKey('scope-budget')), '300000');
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('scope-confirm')));
      await tester.pumpAndSettle();
      expect(sharing.calls.last, 'update:g1|flash|300000');
    });

    page('SHARE-031 a paused grant offers 再開; an ended one offers nothing', (tester) async {
      final sharing = FakeOwnerSharing(const SharingState(
        connected: true,
        owner: OwnerState(available: true, registered: true, link: OwnerLink.connected),
        grants: [
          AccessGrant(id: 'g1', guest: 'Kou', providerLabel: 'Gemini', status: ShareStatus.paused),
          AccessGrant(id: 'g2', guest: 'Yui', providerLabel: 'Gemini', status: ShareStatus.revoked),
        ],
      ));
      await pumpPage(tester, sharing);
      expect(find.text('再開'), findsOneWidget);
      expect(find.text('取り消す'), findsOneWidget, reason: 'only the grant that is not over');
      expect(find.text('取り消し済み'), findsNothing, reason: 'it is a line of the tile, with the provider');
      expect(find.textContaining('取り消し済み'), findsOneWidget);
    });

    page('SHARE-034 honest owner states: the detail line says what to do', (tester) async {
      for (final (link, detail) in [
        (OwnerLink.unreachable, 'リレーに届きません。回線とアドレスを確かめてください。'),
        (OwnerLink.rejected, 'リレーが登録を認めません。登録し直してください。'),
        (OwnerLink.connecting, 'つなぎ中です。'),
      ]) {
        final sharing = FakeOwnerSharing(SharingState(owner: OwnerState(available: true, registered: true, enabled: true, link: link, detail: detail)));
        await pumpPage(tester, sharing);
        expect(find.textContaining(detail), findsOneWidget, reason: '$link');
      }
    });

    page('SHARE-037 the rows follow the copy rules: short titles, short notes, not too many rows', (tester) async {
      final sharing = FakeOwnerSharing(_full());
      await pumpPage(tester, sharing);
      final rows = tester.widgetList<SettingRow>(find.byType(SettingRow, skipOffstage: false)).toList();
      expect(rows.length, lessThanOrEqualTo(25));
      for (final row in rows) {
        expect(row.title.runes.length, lessThanOrEqualTo(SettingRow.maxTitleChars), reason: row.title);
        if (!row.dynamicNote) expect(row.subtitle.runes.length, lessThanOrEqualTo(SettingRow.maxNoteChars), reason: row.subtitle);
      }
    });

    page('SHARE-008 a controller that only knows the first four actions still works (one line to ask)', (tester) async {
      final sharing = _Legacy();
      await pumpPage(tester, sharing);
      await tester.tap(find.byKey(const ValueKey('share-request')));
      await tester.pumpAndSettle();
      expect(find.byType(ArceTextField), findsOneWidget);
    });
  });
}

class _Legacy extends SharingController {
  @override
  SharingState get state => const SharingState(connected: true);

  @override
  Future<String> requestAccess(String owner) async => '';

  @override
  Future<String> approve(String requestId) async => '';

  @override
  Future<String> deny(String requestId) async => '';

  @override
  Future<String> revoke(String grantId) async => '';
}
