import 'dart:async';
import 'dart:io';

import 'package:arce_ai_base/collab.dart';

/// Every sentence the sharing says about a failure, in Japanese, each with what to do next. The names are those of the
/// terms list: ゲスト, オーナー, プロバイダ, 承認待ち, 許可中, 秘密. A message never holds a key, a token, a request body or a
/// pairing code: the relay's own text (English) is not passed on, only its code decides which sentence is said.

/// The tokens of a budget, with a separator: 50,000.
String formatTokens(int n) {
  final digits = n.abs().toString();
  final out = StringBuffer(n < 0 ? '-' : '');
  for (var i = 0; i < digits.length; i++) {
    if (i > 0 && (digits.length - i) % 3 == 0) out.write(',');
    out.write(digits[i]);
  }
  return out.toString();
}

/// A length of time as one number and a unit: 30 分, 6 時間, 2 日.
String formatSpan(int secs) {
  if (secs < 60) return '$secs 秒';
  if (secs < 3600) return '${(secs / 60).round()} 分';
  if (secs < 86400) {
    final hours = secs / 3600;
    return hours == hours.roundToDouble() ? '${hours.round()} 時間' : '${hours.toStringAsFixed(1)} 時間';
  }
  final days = secs / 86400;
  return days == days.roundToDouble() ? '${days.round()} 日' : '${days.toStringAsFixed(1)} 日';
}

/// A date and time for a line of the page (`12/31 18:30`), in the device's time.
String formatWhen(DateTime at) {
  String two(int n) => n.toString().padLeft(2, '0');
  final local = at.toLocal();
  return '${local.month}/${local.day} ${two(local.hour)}:${two(local.minute)}';
}

/// What a relay address may be: https, or http for the machine itself (a relay run for a test). Anything else would
/// send tokens and prompts in the clear. Returns the reason in words, or null when the address is fine.
String? relayAddressProblem(Uri? uri) {
  if (uri == null || !uri.hasScheme || uri.host.isEmpty) return 'リレーのアドレスは https://… の形で入れてください';
  if (uri.userInfo.isNotEmpty) return 'リレーのアドレスに、ユーザー名やパスワードは入れられません';
  if (uri.scheme == 'https') return null;
  if (uri.scheme == 'http' && isLoopbackHost(uri.host)) return null;
  return uri.scheme == 'http'
      ? 'http のリレーは使えません（会話の内容が暗号化されずに流れます）。https のアドレスを入れてください'
      : 'リレーのアドレスは https://… の形で入れてください';
}

bool isLoopbackHost(String host) {
  final h = host.toLowerCase();
  return h == 'localhost' || h == '::1' || h == '[::1]' || RegExp(r'^127\.\d+\.\d+\.\d+$').hasMatch(h);
}

/// Where the failure happened, so the same code can say a different next step.
enum SharingCall { guestRequest, guestPoll, guestRead, owner, ownerRegister }

/// The sentence for a failure of any kind (an answer of the relay, no network, a time-out, a bad answer).
String describeFailure(Object error, SharingCall call) {
  if (error is CollabApiException) return _api(error, call);
  if (error is TimeoutException) return 'リレーが応えません。しばらくしてから、もう一度試してください';
  if (error is HandshakeException || error is TlsException || error is CertificateException) {
    return 'リレーとの安全な接続を作れません。アドレスが正しい https か確かめてください';
  }
  if (error is SocketException || error is HttpException || error is WebSocketException) {
    return 'リレーにつながりません。アドレスと通信を確かめて、もう一度試してください';
  }
  if (error is FormatException) return 'リレーの答えを読めませんでした。リレーが対応している版か確かめてください';
  return 'うまくいきませんでした。もう一度試してください';
}

String _api(CollabApiException e, SharingCall call) {
  final code = e.code;
  switch (code) {
    case 'invalid_invite':
      return '招待が合っていません。相手に招待を作り直してもらい、新しい招待を貼ってください';
    case 'already_pending':
      return 'この相手には、もう申請しています。返事を待つか、申請を取り下げてからやり直してください';
    case 'owner_inbox_full':
      return '相手の承認待ちがいっぱいです。しばらくしてから、もう一度申請してください';
    case 'pairing_rate_limited':
      return '招待の入力が続けて合わなかったため、しばらく申請できません。時間をおいてください';
    case 'ip_rate_limited':
    case 'rate_limited':
      return '呼び出しが多すぎます。少し待ってから、もう一度試してください';
    case 'scope_invalid':
      return '内容がリレーの上限を超えています。数を減らして、もう一度試してください';
    case 'registration_code_invalid':
      return '登録コードが合っていません。リレーの運営者に確かめてください';
    case 'owners_full':
      return 'このリレーは、これ以上オーナーを登録できません。別のリレーを使ってください';
    case 'already_registered':
      return 'この端末のキーは、すでにこのリレーにあります。いったん登録を解除してから、やり直してください';
    case 'request_not_pending':
      return 'その申請は、すでに処理されています。一覧を更新します';
    case 'unknown_request':
      return '申請が見つかりません。期限が切れたか、取り下げられた可能性があります';
    case 'unknown_grant':
      return 'その許可が見つかりません。一覧を更新します';
    case 'grant_final':
      return 'この許可は、取り消し済みか期限切れで、もう変更できません';
    case 'too_many_grants':
      return '許可の数が上限です。使っていない許可を取り消してから、もう一度試してください';
    case 'signature_timestamp':
      return 'この端末の時計がずれています。時刻を合わせてから、もう一度試してください';
    case 'model_not_granted':
    case 'route_not_granted':
    case 'tools_not_allowed':
      return 'オーナーが許可していない使い方です。許可の内容を確かめてください';
    case 'grant_paused':
      return 'オーナーが、この共有を一時停止しています。再開されるまで使えません';
    case 'grant_revoked':
      return 'この共有は、オーナーに取り消されました。必要なら、もう一度申請してください';
    case 'grant_expired':
      return 'この共有は、期限が切れました。必要なら、もう一度申請してください';
    case 'invalid_token':
    case 'missing_token':
      return 'この共有は、もう使えません（取り消されたか、期限切れです）。もう一度申請してください';
    case 'owner_unavailable':
      return 'オーナーの端末が、いまオフラインです。つながるまで待ってください';
    case 'budget_exceeded':
      return '予算を使い切りました。次の期間まで待つか、オーナーに増やしてもらってください';
  }
  if (e.status == 401) {
    return switch (call) {
      SharingCall.owner || SharingCall.ownerRegister =>
        'リレーが、この端末をオーナーとして認めません。登録が消えた可能性があります。登録し直してください',
      _ => 'リレーが、この端末の署名を認めません。もう一度申請してください',
    };
  }
  if (e.status == 429) {
    final wait = e.retryAfterSecs;
    return wait == null ? '呼び出しが多すぎます。少し待ってから、もう一度試してください' : '呼び出しが多すぎます。${formatSpan(wait)}ほど待ってから、もう一度試してください';
  }
  if (e.status == 404) return 'リレーに、その宛先がありません。アドレスが正しいか確かめてください';
  if (e.status >= 500) return 'リレーの調子が悪いようです（${e.status}）。しばらくしてから、もう一度試してください';
  return 'リレーに断られました（${e.status}）。内容を確かめて、もう一度試してください';
}

/// The sentence for a scope the owner's limits refuse; the limit is named, and nothing was changed (it is not clamped).
String scopeErrorText(ScopeError error, ScopeLimits limits) {
  return switch (error) {
    ScopeError.modelsEmpty => 'モデルを 1 つ以上選んでください',
    ScopeError.modelsTooMany => 'モデルが多すぎます（最大 ${limits.maxModels} 個）。数を減らしてください',
    ScopeError.modelInvalid => 'モデルの名前が正しくありません。モデル設定で確かめてください',
    ScopeError.modelDuplicate => '同じモデルが重なっています',
    ScopeError.modelNotEnabled => '選んだモデルは、いま共有できません。キーのあるプロバイダのモデルだけ選べます',
    ScopeError.budgetZero => '予算は 1 トークン以上にしてください',
    ScopeError.budgetOverLimit => '予算が上限（${formatTokens(limits.maxBudgetTokens)} トークン）を超えています。上限以下にしてください',
    ScopeError.periodInvalid => '予算の期間を選び直してください',
    ScopeError.rpmZero => '1 分あたりの回数は 1 以上にしてください',
    ScopeError.rpmOverLimit => '1 分あたりの回数が上限（${limits.maxRequestsPerMinute} 回）を超えています。上限以下にしてください',
    ScopeError.concurrencyZero => '同時に使える数は 1 以上にしてください',
    ScopeError.concurrencyOverLimit => '同時に使える数が上限（${limits.maxConcurrency}）を超えています。上限以下にしてください',
    ScopeError.routesEmpty || ScopeError.routeUnknown => '許可できない種類の呼び出しです',
    ScopeError.toolsNotPermitted => 'ツールの呼び出しは、許可できません',
    ScopeError.ttlTooShort => '期間が短すぎます（${formatSpan(limits.minTtlSecs)} 以上にしてください）',
    ScopeError.ttlOverLimit => '期間が上限（${formatSpan(limits.maxTtlSecs)}）を超えています。上限以下にしてください',
  };
}

/// The sentence for a grant the owner's agent refused to record or change.
String grantExceptionText(GrantException e, ScopeLimits limits) {
  return switch (e.kind) {
    GrantErrorKind.scope => e.scopeError == null ? '許可の内容が、上限を超えています' : scopeErrorText(e.scopeError!, limits),
    GrantErrorKind.unknown => 'この端末に、その許可の記録がありません。一覧を更新します',
    GrantErrorKind.notAllowed => 'この許可は、取り消し済みか期限切れで、もう変更できません',
    GrantErrorKind.wrongOwner => 'その許可は、この端末のオーナーのものではありません',
    GrantErrorKind.badGuestKey => 'ゲストのキーが正しくありません。承認しないでください',
  };
}

/// The state of the owner's socket in words (what happens now, and what to do when it does not work).
String ownerSocketText(OwnerSocketStatus status) {
  switch (status.state) {
    case OwnerSocketState.stopped:
      return 'オフです';
    case OwnerSocketState.connecting:
      return 'リレーにつないでいます…';
    case OwnerSocketState.connected:
      return 'つながっています。この端末が答えます';
    case OwnerSocketState.incompatible:
      return 'このリレーは、対応していない版です。リレーを更新するか、別のリレーを使ってください';
    case OwnerSocketState.backoff:
      final error = status.error ?? '';
      final wait = status.retryIn == null ? '' : '${formatSpan(status.retryIn!.inSeconds < 1 ? 1 : status.retryIn!.inSeconds)}後に、もう一度試します。';
      if (error.startsWith('websocket')) {
        return 'リレーが接続を受け付けません。登録が消えた可能性があります。$wait登録し直してください';
      }
      if (error == 'no hello' || error.startsWith('hello') || error.startsWith('incompatible')) {
        return 'リレーが応えません。リレーのアドレスと版を確かめてください。$wait';
      }
      return 'リレーにつながりません。通信とアドレスを確かめてください。$wait';
  }
}
