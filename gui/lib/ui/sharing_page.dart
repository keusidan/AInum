import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../services/app_controller.dart';
import '../services/sharing_messages.dart';
import 'app_scope.dart';
import 'arce_text_field.dart';
import 'settings_kit.dart';
import 'sharing_state.dart';
import 'theme.dart';
import 'widgets.dart';

/// Sharing with other people: a guest part (ask for access, what is shared with me) and an owner part (the link to the
/// relay, requests waiting, access given). It shows a [SharingController] (`sharing_state.dart`): the real one is
/// `SharingService`, set as [SharingBackend.current] when the app starts. Without one the page says it is not connected,
/// shows nothing, and the request button is off.
class SharingSettings extends StatefulWidget {
  const SharingSettings({super.key, this.controller});

  /// Null for [SharingBackend.current].
  final SharingController? controller;

  @override
  State<SharingSettings> createState() => _SharingSettingsState();
}

class _SharingSettingsState extends State<SharingSettings> {
  SharingController? _refreshed;
  bool _inviteOpen = false;

  @override
  Widget build(BuildContext context) {
    final fixed = widget.controller;
    if (fixed != null) return _page(context, fixed);
    return ValueListenableBuilder<SharingController>(
      valueListenable: SharingBackend.listenable,
      builder: (context, backend, _) => _page(context, backend),
    );
  }

  Widget _page(BuildContext context, SharingController backend) {
    // looking at the relays again when the page is opened (and when another controller is given)
    if (!identical(_refreshed, backend)) {
      _refreshed = backend;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) unawaited(backend.refresh());
      });
    }
    return ListenableBuilder(
      listenable: backend,
      builder: (context, _) {
        final state = backend.state;
        _showInvite(backend, state);
        return _SharingBody(backend: backend, state: state);
      },
    );
  }

  /// A new invitation is shown once, in a dialog with the copy buttons; closing it forgets it.
  void _showInvite(SharingController backend, SharingState state) {
    final invite = state.freshInvite;
    if (invite == null || _inviteOpen) return;
    _inviteOpen = true;
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      if (!mounted) return;
      await showDialog<void>(context: context, barrierDismissible: false, builder: (context) => _InviteDialog(invite: invite));
      backend.dismissInvite();
      _inviteOpen = false;
    });
  }
}

class _SharingBody extends StatelessWidget {
  const _SharingBody({required this.backend, required this.state});

  final SharingController backend;
  final SharingState state;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final app = ArceScope.of(context);
    final on = state.connected;
    final owner = state.owner;
    final real = backend.supportsInvites;

    Future<void> act(Future<String> Function() run) async => app.showToast(await run());

    final statusColor = switch (owner.link) {
      OwnerLink.unreachable || OwnerLink.rejected || OwnerLink.incompatible => c.red,
      OwnerLink.connected => c.green,
      _ => on ? c.green : c.amber,
    };
    final statusSoft = switch (owner.link) {
      OwnerLink.unreachable || OwnerLink.rejected || OwnerLink.incompatible => c.redSoft,
      OwnerLink.connected => c.greenSoft,
      _ => on ? c.greenSoft : c.amberSoft,
    };

    return SettingsAnchor(
      section: 'share.status',
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        const SectionTitle('共有'),
        SettingsCard(children: [
          SettingRow(
            title: 'オーナーの接続',
            info: '自分のプロバイダを人に使わせるときの、リレーとのつながりです。リレーは、ゲストとこの端末を引き合わせるだけの小さなサーバーで、'
                'APIキーは渡りません（呼び出しは、この端末が自分のキーで行います）。ただし、会話の内容は、リレーを通るあいだ、リレーから見えます。'
                '信頼できるリレーを選ぶか、自分で動かしてください。',
            last: !real,
            trailing: StatusLabel(state.statusLabel ?? (on ? '接続中' : '未接続'), color: statusColor, background: statusSoft),
          ),
          if (real)
            SettingRow(
              title: '最新の状態',
              info: 'リレーに、申請と予算の残りをもう一度聞きます。この画面を開くたびにも、自動で聞きます。',
              last: true,
              trailing: SoftButton(key: const ValueKey('share-refresh'), label: '更新', height: 32, onTap: () => act(backend.refresh)),
            ),
        ]),
        if (state.problem.isNotEmpty) SettingsNote(state.problem, warning: true),
        if (!on && !owner.available) const SettingsNote('共有の機能は、まだつながっていません。いまは何も外に出ません。'),
        _guestSection(context, act, app),
        _ownerSection(context, act, app),
      ]),
    );
  }

  // ------------------------------------------------------------------------------------------------ guest

  Widget _guestSection(BuildContext context, Future<void> Function(Future<String> Function()) act, AppController app) {
    final real = backend.supportsInvites;
    return SettingsAnchor(
      section: 'share.guest',
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        const SectionTitle('ゲスト', info: '人のプロバイダを、その人の許可を得て使う側です。許可されると、モデル設定に「共有: 相手の名前」が加わり、ふつうのプロバイダと同じように、チャットで選べます。'),
        SettingsCard(children: [
          SettingRow(
            title: 'アクセスを申請',
            info: '共有してほしい人に、アクセスを申請します。相手から受け取った招待（ainum-collab:// で始まる文）を貼ります。許可されると、「共有されたもの」に出ます。'
                '相手のオーナーが、この端末のキーの指紋を見て決めます。',
            trailing: SoftButton(
              key: const ValueKey('share-request'),
              label: '申請する',
              height: 32,
              onTap: state.requestEnabled && !state.busy ? () => _askOwner(context, act) : null,
            ),
          ),
          for (final r in state.myRequests)
            _ShareTile(
              title: r.who,
              detail: r.detail.isEmpty ? '${r.providerLabel} · 返事待ち' : '${r.providerLabel} · ${r.detail}',
              warning: r.phase != RequestPhase.pending,
              actions: [
                if (real)
                  SoftButton(
                    key: ValueKey('share-dismiss-${r.id}'),
                    label: r.phase == RequestPhase.pending ? '取り下げる' : '消す',
                    height: 32,
                    onTap: state.busy ? null : () => act(() => backend.dismissRequest(r.id)),
                  ),
              ],
            ),
          SettingRow(
            title: '共有されたもの',
            subtitle: '${state.sharedWithMe.length} 件',
            dynamicNote: true,
            info: '許可されたプロバイダです。チャットでは、モデル設定の「共有: 相手の名前」から選びます。オーナーの端末が止まっているあいだは、答えが返りません。',
            last: state.sharedWithMe.isEmpty,
            trailing: const SizedBox.shrink(),
          ),
          for (var i = 0; i < state.sharedWithMe.length; i++) _sharedTile(state.sharedWithMe[i], i == state.sharedWithMe.length - 1, act),
        ]),
      ]),
    );
  }

  Widget _sharedTile(SharedProvider s, bool last, Future<void> Function(Future<String> Function()) act) {
    final lines = <String>[
      '${s.ownerName} から${s.expiresAt == null ? '' : ' · ${formatWhen(s.expiresAt!)} まで'}',
      if (s.remainingTokens != null && s.budgetTokens != null)
        '残り ${formatTokens(s.remainingTokens!)} / ${formatTokens(s.budgetTokens!)} トークン${s.windowEndsAt == null ? '' : ' · ${formatWhen(s.windowEndsAt!)} にもどる'}',
    ];
    return _ShareTile(
      title: s.label,
      detail: lines.join('\n'),
      warning: s.status != ShareStatus.active,
      extra: [if (s.detail.isNotEmpty) s.detail, if (s.problem.isNotEmpty) s.problem],
      last: last,
      actions: [
        if (backend.supportsInvites)
          SoftButton(key: ValueKey('share-leave-${s.id}'), label: 'やめる', height: 32, onTap: state.busy ? null : () => act(() => backend.leave(s.id))),
      ],
    );
  }

  // ------------------------------------------------------------------------------------------------ owner

  Widget _ownerSection(BuildContext context, Future<void> Function(Future<String> Function()) act, AppController app) {
    final owner = state.owner;
    final c = context.c;
    return SettingsAnchor(
      section: 'share.owner',
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        const SectionTitle('オーナー', info: '自分のプロバイダを、人に使わせる側です。許可はいつでも取り消せます。許可したモデルの呼び出しは、この端末が、自分のキーで行います。キーは、誰にも渡りません。'),
        SettingsCard(children: [
          if (owner.available) ...[
            SettingRow(
              title: '共有する',
              subtitle: owner.detail,
              dynamicNote: true,
              info: 'オンのあいだ（アプリが動いているあいだ）、この端末がリレーにつながり、申請を受け、許可した人の呼び出しに答えます。'
                  'オフにすると、答えません（許可は残ります）。端末が眠っているときは、つながりが切れることがあります。',
              trailing: ArceSwitch(
                key: const ValueKey('share-owner-switch'),
                value: owner.enabled,
                onChanged: state.busy ? (_) {} : (v) => act(() => backend.setOwnerSharing(v)),
              ),
            ),
            SettingRow(
              title: 'リレー',
              subtitle: owner.registered ? '${Uri.tryParse(owner.relayUrl)?.host ?? owner.relayUrl} · ${owner.name}' : '登録していません',
              dynamicNote: true,
              info: 'リレーは、ゲストとこの端末を引き合わせる小さなサーバーです。登録すると、招待（アドレス・オーナーの ID・コード）を作れます。'
                  '解除すると、出していた許可は、すべて終わります。',
              trailing: owner.registered
                  ? SoftButton(key: const ValueKey('share-unregister'), label: '解除', height: 32, onTap: state.busy ? null : () => _confirmUnregister(context, act))
                  : SoftButton(key: const ValueKey('share-register'), label: '登録する', height: 32, onTap: state.busy ? null : () => _register(context, act)),
              last: !owner.registered,
            ),
            if (owner.registered)
              SettingRow(
                title: '招待の作り直し',
                info: '新しい招待を作ります。前の招待は、その時から使えません。コードは、作った時に一度だけ見られます（リレーは、コードの要約だけを持ちます）。',
                last: true,
                trailing: SoftButton(key: const ValueKey('share-rotate'), label: '作り直す', height: 32, onTap: state.busy ? null : () => act(backend.rotatePairingCode)),
              ),
          ],
          SettingRow(
            title: '承認待ち',
            subtitle: '${state.pendingRequests.length} 件',
            dynamicNote: true,
            info: '人からのアクセスの申請です。許可するまで、何も共有されません。許可の前に、相手のキーの指紋を、相手に直接聞いて確かめられます。',
            last: state.pendingRequests.isEmpty,
            trailing: const SizedBox.shrink(),
          ),
          for (var i = 0; i < state.pendingRequests.length; i++) _pendingTile(context, state.pendingRequests[i], i == state.pendingRequests.length - 1, act),
          SettingRow(
            title: '許可中',
            subtitle: '${state.grants.length} 件',
            dynamicNote: true,
            info: 'いま使わせているアクセスです。取り消すと、その人は次の呼び出しから使えなくなります（いま流れている答えは、最後まで届きます）。',
            last: state.grants.isEmpty,
            trailing: const SizedBox.shrink(),
          ),
          for (var i = 0; i < state.grants.length; i++) _grantTile(context, state.grants[i], i == state.grants.length - 1, act),
        ]),
        if (owner.available && owner.registered) ..._modelNotes(c),
      ]),
    );
  }

  /// Why no model can be handed out (or which ones cannot), so that a missing key is seen before a guest asks.
  List<Widget> _modelNotes(ArceColors c) {
    final models = state.owner.models;
    final ready = models.where((m) => m.available).length;
    final lacking = models.where((m) => !m.available).toList();
    return [
      SettingsNote(ready == 0 ? '共有できるモデルが、まだありません。モデル設定で、キーのあるプロバイダとモデルを用意してください。' : '共有できるモデル: $ready 個', warning: ready == 0),
      for (final m in lacking.take(5)) SettingsNote('${m.providerLabel} / ${m.id}: ${m.reason}', warning: true),
    ];
  }

  Widget _pendingTile(BuildContext context, AccessRequest r, bool last, Future<void> Function(Future<String> Function()) act) {
    final lines = <String>[
      if (r.providerLabel.isNotEmpty) r.providerLabel,
      if (r.fingerprint.isNotEmpty) '指紋 ${r.fingerprint}',
      if (r.note.isNotEmpty) 'ひとこと: ${r.note}',
    ];
    return _ShareTile(
      title: r.who,
      detail: lines.join('\n'),
      last: last,
      actions: [
        SoftButton(key: ValueKey('share-approve-${r.id}'), label: '許可', height: 32, onTap: state.busy ? null : () => _approve(context, r, act)),
        SoftButton(label: '断る', height: 32, onTap: state.busy ? null : () => act(() => backend.deny(r.id))),
        if (state.owner.available) SoftButton(label: 'ブロック', height: 32, onTap: state.busy ? null : () => act(() => backend.block(r.id))),
      ],
    );
  }

  Widget _grantTile(BuildContext context, AccessGrant g, bool last, Future<void> Function(Future<String> Function()) act) {
    final lines = <String>[
      if (g.providerLabel.isNotEmpty) g.providerLabel,
      if (g.budgetTokens != null)
        '使用 ${formatTokens(g.usedTokens)} · 残り ${g.remainingTokens == null ? '—' : formatTokens(g.remainingTokens!)} / ${formatTokens(g.budgetTokens!)} トークン'
            '${g.periodSecs == null ? '（期間全体）' : '（${formatSpan(g.periodSecs!)}ごと）'}',
      if (g.totalRequests > 0) '呼び出し ${g.totalRequests} 回',
      if (g.expiresAt != null) '${formatWhen(g.expiresAt!)} まで',
      switch (g.status) {
        ShareStatus.paused => '一時停止中',
        ShareStatus.expired => '期限切れ',
        ShareStatus.revoked => '取り消し済み',
        ShareStatus.active => '',
      },
    ].where((e) => e.isNotEmpty).toList();
    final managed = state.owner.available;
    return _ShareTile(
      title: g.guest,
      detail: lines.join('\n'),
      warning: g.status != ShareStatus.active,
      extra: [if (g.detail.isNotEmpty) g.detail],
      last: last,
      actions: [
        if (managed && !g.ended)
          SoftButton(
            key: ValueKey('share-pause-${g.id}'),
            label: g.paused ? '再開' : '一時停止',
            height: 32,
            onTap: state.busy ? null : () => act(() => backend.setGrantPaused(g.id, !g.paused)),
          ),
        if (managed && !g.ended) SoftButton(key: ValueKey('share-edit-${g.id}'), label: '変更', height: 32, onTap: state.busy ? null : () => _edit(context, g, act)),
        if (!g.ended) SoftButton(label: '取り消す', height: 32, onTap: state.busy ? null : () => act(() => backend.revoke(g.id))),
      ],
    );
  }

  // ------------------------------------------------------------------------------------------------ dialogs

  Future<void> _askOwner(BuildContext context, Future<void> Function(Future<String> Function()) act) async {
    if (!backend.supportsInvites) {
      final owner = await showDialog<String>(context: context, builder: (context) => const _AskOwnerDialog());
      if (owner != null && owner.isNotEmpty) await act(() => backend.requestAccess(owner));
      return;
    }
    final result = await showDialog<_InviteRequest>(context: context, builder: (context) => const _RequestDialog());
    if (result != null) await act(() => backend.requestWithInvite(result.invite, guestName: result.name, note: result.note));
  }

  Future<void> _register(BuildContext context, Future<void> Function(Future<String> Function()) act) async {
    final result = await showDialog<_RegisterInput>(context: context, builder: (context) => _RegisterDialog(relayUrl: state.owner.relayUrl));
    if (result != null) await act(() => backend.registerOwner(relayUrl: result.relayUrl, name: result.name, registrationCode: result.code));
  }

  Future<void> _confirmUnregister(BuildContext context, Future<void> Function(Future<String> Function()) act) async {
    final yes = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('登録を解除'),
        content: const Text('リレーから、この端末を外します。出していた許可は、すべて終わり、ゲストは使えなくなります。元には戻せません。'),
        actions: [
          TextButton(onPressed: () => Navigator.of(context).pop(false), child: const Text('やめる')),
          TextButton(onPressed: () => Navigator.of(context).pop(true), child: const Text('解除する')),
        ],
      ),
    );
    if (yes == true) await act(backend.unregisterOwner);
  }

  Future<void> _approve(BuildContext context, AccessRequest r, Future<void> Function(Future<String> Function()) act) async {
    final form = await backend.approvalFormFor(r.id);
    if (form == null) {
      await act(() => backend.approve(r.id));
      return;
    }
    if (!context.mounted) return;
    final input = await showDialog<ScopeInput>(context: context, builder: (context) => _ScopeDialog(backend: backend, form: form, confirm: '許可する'));
    if (input != null) await act(() => backend.approveWith(r.id, input));
  }

  Future<void> _edit(BuildContext context, AccessGrant g, Future<void> Function(Future<String> Function()) act) async {
    final form = await backend.editFormFor(g.id);
    if (form == null) {
      await act(() async => 'この許可は、もう変更できません');
      return;
    }
    if (!context.mounted) return;
    final input = await showDialog<ScopeInput>(context: context, builder: (context) => _ScopeDialog(backend: backend, form: form, confirm: '変更する'));
    if (input != null) await act(() => backend.updateGrant(g.id, input));
  }
}

// ---------------------------------------------------------------------------------------------------- dialogs

/// The question of 「アクセスを申請」 for a controller that takes one line: it owns its text controller, so the controller
/// outlives the closing animation.
class _AskOwnerDialog extends StatefulWidget {
  const _AskOwnerDialog();

  @override
  State<_AskOwnerDialog> createState() => _AskOwnerDialogState();
}

class _AskOwnerDialogState extends State<_AskOwnerDialog> {
  final _controller = TextEditingController();

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
        title: const Text('アクセスを申請'),
        content: ArceTextField(controller: _controller, autofocus: true, decoration: const InputDecoration(labelText: '相手の名前かアドレス')),
        actions: [
          TextButton(onPressed: () => Navigator.of(context).pop(), child: const Text('やめる')),
          TextButton(onPressed: () => Navigator.of(context).pop(_controller.text.trim()), child: const Text('申請する')),
        ],
      );
}

class _InviteRequest {
  const _InviteRequest(this.invite, this.name, this.note);
  final String invite;
  final String name;
  final String note;
}

/// 「アクセスを申請」 with an invitation: the text the owner gave, the name the owner will see, a note.
class _RequestDialog extends StatefulWidget {
  const _RequestDialog();

  @override
  State<_RequestDialog> createState() => _RequestDialogState();
}

class _RequestDialogState extends State<_RequestDialog> {
  final _invite = TextEditingController();
  final _name = TextEditingController();
  final _note = TextEditingController();

  @override
  void dispose() {
    _invite.dispose();
    _name.dispose();
    _note.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
        title: const Text('アクセスを申請'),
        content: SingleChildScrollView(
          child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            ArceTextField(
              key: const ValueKey('request-invite'),
              controller: _invite,
              autofocus: true,
              minLines: 2,
              maxLines: 4,
              decoration: const InputDecoration(labelText: '招待（ainum-collab://… を貼る）'),
            ),
            const SizedBox(height: 10),
            ArceTextField(key: const ValueKey('request-name'), controller: _name, maxLength: 64, decoration: const InputDecoration(labelText: 'あなたの名前（相手に見えます）')),
            ArceTextField(key: const ValueKey('request-note'), controller: _note, maxLength: 500, maxLines: 3, minLines: 1, decoration: const InputDecoration(labelText: 'ひとこと（使い道など）')),
          ]),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.of(context).pop(), child: const Text('やめる')),
          TextButton(
            key: const ValueKey('request-send'),
            onPressed: () => Navigator.of(context).pop(_InviteRequest(_invite.text.trim(), _name.text.trim(), _note.text.trim())),
            child: const Text('申請する'),
          ),
        ],
      );
}

class _RegisterInput {
  const _RegisterInput(this.relayUrl, this.name, this.code);
  final String relayUrl;
  final String name;
  final String code;
}

class _RegisterDialog extends StatefulWidget {
  const _RegisterDialog({required this.relayUrl});

  final String relayUrl;

  @override
  State<_RegisterDialog> createState() => _RegisterDialogState();
}

class _RegisterDialogState extends State<_RegisterDialog> {
  late final _url = TextEditingController(text: widget.relayUrl);
  final _name = TextEditingController();
  final _code = TextEditingController();

  @override
  void dispose() {
    _url.dispose();
    _name.dispose();
    _code.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
        title: const Text('リレーに登録'),
        content: SingleChildScrollView(
          child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            ArceTextField(
              key: const ValueKey('register-url'),
              controller: _url,
              keyboardType: TextInputType.url,
              decoration: const InputDecoration(labelText: 'リレーのアドレス（https://…）'),
            ),
            const SizedBox(height: 10),
            ArceTextField(key: const ValueKey('register-name'), controller: _name, maxLength: 64, decoration: const InputDecoration(labelText: 'あなたの名前（ゲストに見えます）')),
            ArceTextField(key: const ValueKey('register-code'), controller: _code, obscure: true, decoration: const InputDecoration(labelText: '登録コード（リレーが求めるときだけ）')),
            const SizedBox(height: 8),
            Text('リレーは、通信の途中の会話の内容を見られます。信頼できるリレーを選んでください。APIキーは、リレーに渡りません。', style: ts(context, 10.5, color: context.c.muted, height: 1.5)),
          ]),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.of(context).pop(), child: const Text('やめる')),
          TextButton(
            key: const ValueKey('register-send'),
            onPressed: () => Navigator.of(context).pop(_RegisterInput(_url.text.trim(), _name.text.trim(), _code.text.trim())),
            child: const Text('登録する'),
          ),
        ],
      );
}

/// The invitation just made: shown once (the relay keeps only a summary of the code).
class _InviteDialog extends StatelessWidget {
  const _InviteDialog({required this.invite});

  final InviteInfo invite;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    Future<void> copy(String text, String what) async {
      await Clipboard.setData(ClipboardData(text: text));
      if (context.mounted) ArceScope.maybeOf(context)?.showToast('$what をコピーしました');
    }

    return AlertDialog(
      title: const Text('招待ができました'),
      content: SingleChildScrollView(
        child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Text('この画面を閉じると、もう見られません。ゲストに、この招待を渡してください（コードは、招待に入っています）。', style: ts(context, 11, color: c.muted, height: 1.5)),
          const SizedBox(height: 10),
          Text('コード', style: ts(context, 10.5, color: c.muted)),
          SelectableText(invite.code, key: const ValueKey('invite-code'), style: ts(context, 18, weight: FontWeight.w700, letterSpacing: 2)),
          const SizedBox(height: 10),
          Text('招待', style: ts(context, 10.5, color: c.muted)),
          SelectableText(invite.text, key: const ValueKey('invite-text'), style: ts(context, 11, height: 1.5)),
        ]),
      ),
      actions: [
        TextButton(key: const ValueKey('invite-copy-code'), onPressed: () => copy(invite.code, 'コード'), child: const Text('コードをコピー')),
        TextButton(key: const ValueKey('invite-copy'), onPressed: () => copy(invite.text, '招待'), child: const Text('招待をコピー')),
        TextButton(key: const ValueKey('invite-close'), onPressed: () => Navigator.of(context).pop(), child: const Text('閉じる')),
      ],
    );
  }
}

/// How long one budget lasts, and how long the access lasts: the choices of the form.
const _periodChoices = <int?, String>{3600: '1 時間', 86400: '24 時間', 604800: '7 日', null: '期間全体'};
const _ttlChoices = <int, String>{3600: '1 時間', 86400: '24 時間', 604800: '7 日', 2592000: '30 日'};

/// The form of an approval (or of a change): the models that are on, the budget, how fast, how long. What is over the
/// limit is not accepted (and not lowered): the form says which limit, and the button waits.
class _ScopeDialog extends StatefulWidget {
  const _ScopeDialog({required this.backend, required this.form, required this.confirm});

  final SharingController backend;
  final ApprovalForm form;
  final String confirm;

  @override
  State<_ScopeDialog> createState() => _ScopeDialogState();
}

class _ScopeDialogState extends State<_ScopeDialog> {
  late final Set<String> _models = {...widget.form.initial.models};
  late final _budget = TextEditingController(text: '${widget.form.initial.budgetTokens}');
  late final _rpm = TextEditingController(text: '${widget.form.initial.requestsPerMinute}');
  late final _concurrency = TextEditingController(text: '${widget.form.initial.maxConcurrency}');
  late int? _period = widget.form.initial.periodSecs;
  late int _ttl = widget.form.initial.ttlSecs;
  late bool _tools = widget.form.initial.allowTools;

  @override
  void dispose() {
    _budget.dispose();
    _rpm.dispose();
    _concurrency.dispose();
    super.dispose();
  }

  int _number(TextEditingController c) => int.tryParse(c.text.trim().replaceAll(',', '')) ?? 0;

  ScopeInput get _input => ScopeInput(
        models: [for (final m in widget.form.models) if (_models.contains(m.id)) m.id],
        budgetTokens: _number(_budget),
        periodSecs: _period,
        requestsPerMinute: _number(_rpm),
        maxConcurrency: _number(_concurrency),
        ttlSecs: _ttl,
        allowTools: _tools,
      );

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final form = widget.form;
    final problem = form.blocker.isNotEmpty ? form.blocker : widget.backend.scopeProblem(_input, caps: form.caps);
    final periods = {..._periodChoices};
    if (!periods.containsKey(_period)) periods[_period] = _period == null ? '期間全体' : formatSpan(_period!);
    final ttls = {..._ttlChoices};
    if (!ttls.containsKey(_ttl)) ttls[_ttl] = formatSpan(_ttl);
    Widget field(String key, String label, TextEditingController controller, String hint) => Padding(
          padding: const EdgeInsets.only(top: 8),
          child: ArceTextField(
            key: ValueKey(key),
            controller: controller,
            keyboardType: TextInputType.number,
            onChanged: (_) => setState(() {}),
            decoration: InputDecoration(labelText: label, helperText: hint, isDense: true),
          ),
        );
    return AlertDialog(
      title: Text('${form.who} さんに許可'),
      content: SizedBox(
        width: 420,
        child: SingleChildScrollView(
          child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            if (form.fingerprint.isNotEmpty) Text('キーの指紋 ${form.fingerprint}\n本人に別の方法で聞いて、同じか確かめられます。', style: ts(context, 10.5, color: c.muted, height: 1.5)),
            if (form.note.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 6), child: Text('ひとこと: ${form.note}', style: ts(context, 11, height: 1.5))),
            Padding(
              padding: const EdgeInsets.only(top: 6),
              child: Text('許可すると、この端末が、あなたのキーで、その人の呼び出しに答えます。内容は、この端末には残しませんが、リレーを通るあいだは、リレーから見えます。',
                  style: ts(context, 10.5, color: c.muted, height: 1.5)),
            ),
            const SizedBox(height: 8),
            Text('使わせるモデル', style: ts(context, 11, weight: FontWeight.w700)),
            if (form.requestedModels.isNotEmpty) Text('相手の希望: ${form.requestedModels.join('、')}', style: ts(context, 10.5, color: c.muted, height: 1.5)),
            if (form.models.isEmpty) Text('共有できるモデルがありません', style: ts(context, 11, color: c.amber)),
            for (final m in form.models)
              CheckboxListTile(
                key: ValueKey('scope-model-${m.id}'),
                dense: true,
                contentPadding: EdgeInsets.zero,
                controlAffinity: ListTileControlAffinity.leading,
                title: Text(m.id, style: ts(context, 12)),
                subtitle: Text(m.available ? m.providerLabel : '${m.providerLabel} · ${m.reason}', style: ts(context, 10, color: m.available ? c.muted : c.amber)),
                value: _models.contains(m.id),
                onChanged: m.available
                    ? (v) => setState(() {
                          if (v == true) {
                            _models.add(m.id);
                          } else {
                            _models.remove(m.id);
                          }
                        })
                    : null,
              ),
            field('scope-budget', '予算（トークン）', _budget, '上限 ${formatTokens(form.caps.maxBudgetTokens)}'),
            Row(children: [
              Text('予算の期間', style: ts(context, 11)),
              const Spacer(),
              DropdownButton<int?>(
                key: const ValueKey('scope-period'),
                value: _period,
                isDense: true,
                items: [for (final e in periods.entries) DropdownMenuItem<int?>(value: e.key, child: Text(e.value))],
                onChanged: (v) => setState(() => _period = v),
              ),
            ]),
            field('scope-rpm', '1 分あたりの回数', _rpm, '上限 ${form.caps.maxRequestsPerMinute}'),
            field('scope-concurrency', '同時に使える数', _concurrency, '上限 ${form.caps.maxConcurrency}'),
            Row(children: [
              Text('許可の長さ', style: ts(context, 11)),
              const Spacer(),
              DropdownButton<int>(
                key: const ValueKey('scope-ttl'),
                value: _ttl,
                isDense: true,
                items: [for (final e in ttls.entries) DropdownMenuItem<int>(value: e.key, child: Text(e.value))],
                onChanged: (v) => setState(() => _ttl = v ?? _ttl),
              ),
            ]),
            SwitchListTile(
              key: const ValueKey('scope-tools'),
              dense: true,
              contentPadding: EdgeInsets.zero,
              title: Text('ツールの呼び出しも許す', style: ts(context, 11)),
              value: _tools,
              onChanged: (v) => setState(() => _tools = v),
            ),
            if (problem != null) Padding(padding: const EdgeInsets.only(top: 6), child: Text(problem, key: const ValueKey('scope-problem'), style: ts(context, 11, color: c.red, height: 1.5))),
          ]),
        ),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.of(context).pop(), child: const Text('やめる')),
        TextButton(key: const ValueKey('scope-confirm'), onPressed: problem == null ? () => Navigator.of(context).pop(_input) : null, child: Text(widget.confirm)),
      ],
    );
  }
}

/// One line of a list on the sharing page: who or what, a short detail, and buttons.
class _ShareTile extends StatelessWidget {
  const _ShareTile({required this.title, required this.detail, this.actions = const [], this.last = false, this.warning = false, this.extra = const []});

  final String title;
  final String detail;
  final List<Widget> actions;
  final bool last;
  final bool warning;

  /// More lines the app writes (what to do, what went wrong), in the colour of a warning.
  final List<String> extra;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return SettingsRowFrame(
      title: title,
      last: last,
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 4),
        child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Text(title, style: ts(context, 12, weight: FontWeight.w600)),
          if (detail.isNotEmpty) Text(detail, style: ts(context, 10.5, color: warning ? c.amber : c.muted, height: 1.45)),
          for (final line in extra) Text(line, style: ts(context, 10.5, color: c.amber, height: 1.45)),
          if (actions.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 6), child: Wrap(spacing: 6, runSpacing: 6, children: actions)),
        ]),
      ),
    );
  }
}
