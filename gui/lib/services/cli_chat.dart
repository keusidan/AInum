import 'dart:async';

import '../core/agents.dart';
import '../core/attachments.dart';
import '../core/chat_controller.dart';
import '../core/generation.dart';
import '../core/protocol.dart';
import '../core/run_progress.dart';
import '../core/tool_runtime.dart';
import 'app_server.dart';

/// The labels of the card that asks to approve what the command line wants to do. The first and the third
/// are the ones the app's own card has; the second lets the command line run the same thing again in this
/// conversation without asking; [approveAlways] saves it so the command line never asks about it again; the
/// last says no and stops the whole reply.
abstract final class CliApprovalChoice {
  static const approve = ToolApproval.approve;
  static const approveForSession = '実行する（この会話では次から確認しない）';
  static const approveAlways = '実行する（保存して今後は確認しない）';
  static const reject = ToolApproval.reject;
  static const rejectAndStop = '拒否して止める';

  /// Whether [option] is a no (with or without stopping the reply): a reason typed on the card goes with it.
  static bool isNo(String option) => option == reject || option == rejectAndStop;

  /// The `decision` the command line takes for the button [selected].
  static String decisionOf(List<String> selected) {
    if (selected.contains(approveAlways)) return 'acceptAlways';
    if (selected.contains(approveForSession) || selected.contains(ToolApproval.approveAlways)) return 'acceptForSession';
    if (selected.contains(approve)) return 'accept';
    return 'decline';
  }
}

/// What one turn is started with, read when the user sends: the model (`provider|model`), the agent (an
/// agent id or `auto`), and the folder the command line works in. A null leaves the command line's own
/// choice.
class CliTurnOptions {
  const CliTurnOptions({this.model, this.keepModel = true, this.agent, this.cwd, this.permissionMode, this.addDirs = const []});

  final String? model;

  /// Whether the conversation keeps [model] as its own; false runs the turn with it while the
  /// conversation goes on following the model in use.
  final bool keepModel;
  final String? agent;
  final String? cwd;

  /// What the tools may do without asking in this turn (`ask`, `auto-edit`, `plan`, `yolo`); null leaves the
  /// command line's `mode`.
  final String? permissionMode;

  /// Folders besides [cwd] the tools may use without asking in this turn (as `--add-dir`).
  final List<String> addDirs;
}

/// The turns of every chat that runs on the command line, over one connection. It answers the command
/// line's questions (`turn/approve`, `turn/ask`) through the chat they belong to, hands each chat the
/// notifications of its turn, and tells the app the titles the command line writes ([titles]).
///
/// A question for a session no chat runs now is answered at once with a no, so the command line never
/// waits for a card nobody sees.
class CliTurns {
  CliTurns(this.client) {
    client.handle('turn/approve', _approve);
    client.handle('turn/ask', _ask);
    _sub = client.notices.listen(_onNotice);
  }

  final AppServerClient client;
  final _chats = <String, CliChatController>{};
  final _titles = StreamController<(String, String)>.broadcast();
  late final StreamSubscription<AppServerNotice> _sub;

  /// `(sessionId, title)` for each title the command line wrote for a session (`session/title`).
  Stream<(String, String)> get titles => _titles.stream;

  /// Whether a chat runs a turn in session [sessionId] now.
  bool runs(String sessionId) => _chats.containsKey(sessionId);

  void _attach(String sessionId, CliChatController chat) => _chats[sessionId] = chat;

  void _detach(String sessionId, CliChatController chat) {
    if (identical(_chats[sessionId], chat)) _chats.remove(sessionId);
  }

  Future<Object?> _approve(AppServerRequest request) async {
    final chat = _chats[request.sessionId];
    if (chat == null) return {'decision': 'decline'};
    return chat._waitFor(request);
  }

  Future<Object?> _ask(AppServerRequest request) async {
    final chat = _chats[request.sessionId];
    if (chat == null) return {'answer': null};
    return chat._waitFor(request);
  }

  void _onNotice(AppServerNotice notice) {
    switch (notice.method) {
      case 'serverRequest/resolved':
        final id = notice.params['id'];
        if (id is String) {
          for (final chat in _chats.values.toList()) {
            chat._resolved(id);
          }
        }
      case 'session/title':
        final session = notice.sessionId;
        final title = notice.params['title'];
        if (session != null && title is String && title.trim().isNotEmpty) _titles.add((session, title.trim()));
      default:
        if (!notice.method.startsWith('turn/')) return;
        final session = notice.sessionId;
        if (session != null) _chats[session]?._onEvent(notice);
    }
  }

  void dispose() {
    client.handle('turn/approve', null);
    client.handle('turn/ask', null);
    unawaited(_sub.cancel());
    unawaited(_titles.close());
  }
}

/// One of the command line's questions that waits for the user, with the answer it gets.
class _Waiting {
  _Waiting(this.request);

  final AppServerRequest request;
  final done = Completer<Object?>();

  bool get isApproval => request.method == 'turn/approve';

  /// What the command line takes as "no answer".
  Object? get refusal => isApproval ? {'decision': 'decline'} : {'answer': null};
}

/// A chat that runs its conversation on the command line (protocol 3): each message is a turn there
/// (`turn/start`), and the reply comes back as notifications that this controller turns into the state
/// the screen draws, the same [ChatState] the app's own loop gives. The model, the tools, the approvals
/// and the session file are the command line's; the app shows them and answers the cards.
///
/// [sessionId] is the conversation's session id, or null for a new conversation: [newSessionId] then
/// gives it one before its first turn. [onTurnStarted] is told when a turn starts (the app keeps a row
/// for the conversation meanwhile), [onTurnEnded] when it is over (the app then reads the session file
/// the command line wrote). [pageBlock] turns a page the `show` tool made into the text the reply keeps.
/// A turn the app does not start, with the reason shown in the chat.
class CliTurnRefused implements Exception {
  const CliTurnRefused(this.message);
  final String message;

  @override
  String toString() => message;
}

class CliChatController extends ChatController {
  CliChatController(
    super.engine, {
    required this.turns,
    required this.sessionId,
    required this.newSessionId,
    FutureOr<CliTurnOptions> Function()? options,
    this.onTurnStarted,
    this.onTurnEnded,
    this.pageBlock,
    super.settings,
    super.meter,
    super.onFailure,
  }) : _options = options ?? (() => const CliTurnOptions()),
       _config = settings ?? (() => const GenerationSettings());

  final CliTurns turns;
  final String? Function() sessionId;
  final String Function() newSessionId;
  final FutureOr<CliTurnOptions> Function() _options;
  final GenerationSettings Function() _config;

  /// Told with the session id and what the chat shows when a turn has been asked for.
  final void Function(String sessionId, ConversationSnapshot snapshot)? onTurnStarted;

  /// Told with the session id and how the turn ended (`completed`, `interrupted`, `failed`).
  final void Function(String sessionId, String status)? onTurnEnded;

  /// The text the reply keeps for a page of `turn/page` (an `arce-view` block), or null when the page
  /// cannot be shown here.
  final Future<String?> Function(String title, String path, String? url)? pageBlock;

  AppServerClient get _client => turns.client;

  bool _running = false;
  String? _session;
  String? _turnId;
  Completer<void>? _ended;

  /// The reply message the turn writes into now; null until the turn writes something (and again after
  /// an answer to a question, when the turn goes on in a new message).
  int? _replyId;
  String _text = '';
  String _thinking = '';
  int _thinkingMs = 0;
  int _thinkingSince = 0;
  List<ToolActivity> _activities = const [];
  String? _agent;

  /// The next text starts a new paragraph (a tool ran, or something was shown, since the last text).
  bool _newParagraph = false;
  bool _stopAsked = false;
  String? _errorNotice;
  /// The change a tool made to a file (`turn/toolDiff`), by tool, until the tool ends.
  final _diffs = <String, String>{};

  /// What a tool printed (`turn/toolOutput`), by tool, until the tool ends.
  final _outputs = <String, StringBuffer>{};

  /// The steps of the last plan (`turn/plan`), for the card of the `update_plan` that sent it.
  String _plan = '';
  final _waiting = <_Waiting>[];

  /// Texts given to the reply with `turn/steer`, shown as the user's message when the model goes on.
  final _steered = <String>[];
  bool _toolEnded = false;
  Future<void> _pages = Future.value();
  Timer? _flushTimer;

  static const _flushMs = 50;

  @override
  bool get isRunning => _running || super.isRunning;

  @override
  bool get canCompact => !isRunning && sessionId() != null && state.messages.isNotEmpty;

  /// The last count of the command line, and what it was counted for (session, messages, model).
  CliContext? _context;
  String? _contextKey;

  /// The tokens the next request would take as the command line counts them (`session/context`): its
  /// instructions and tool definitions (MCP servers' too) and the conversation as it keeps it. Counted
  /// again when the conversation or the model changed; null when the command line cannot say.
  Future<CliContext?> commandLineContext() async {
    // while a reply runs the command line holds the session: the last count stands
    if (isRunning) return _context;
    try {
      final options = await _options();
      final key = '${sessionId()}|${state.messages.length}|${options.model}|${options.cwd}';
      if (key == _contextKey && _context != null) return _context;
      final c = await _client.sessionContext(sessionId(), model: options.model, cwd: options.cwd);
      if (c.error != null) return null;
      _context = c;
      _contextKey = key;
      return c;
    } catch (_) {
      return null;
    }
  }

  @override
  Future<PromptParts> promptParts(String draft) async => PromptParts(
    system: '',
    tools: '',
    conversation: [for (final m in state.messages) m.text].join('\n\n'),
    draft: draft,
  );

  @override
  Future<void> send(String text, {List<Attachment> attachments = const []}) => _send(text, attachments: attachments);

  /// Sends [input] as the message while the chat shows [shown] (a `/` command shows as typed, and the
  /// command line gets what it stands for).
  Future<void> sendExpanded(String shown, String input) => _send(shown, input: input);

  Future<void> _send(String text, {List<Attachment> attachments = const [], String? input}) {
    if ((text.trim().isEmpty && attachments.isEmpty) || isRunning) return Future.value();
    final limits = _config().attachments;
    final kept = attachments.take(limits.maxFiles).toList();
    final composed = input ?? AttachmentPolicy.compose(text, [for (final a in kept) if (a.image == null) a], limits: limits);
    final images = [for (final a in kept) if (a.image != null) a.image!.dataUrl];
    countUserInput();
    updateState(
      (s) => s.copyWith(
        messages: [
          ...s.messages,
          UiMessage(
            id: takeMessageId(),
            role: Role.user,
            text: text,
            attachments: [for (final a in attachments) a.name],
            time: DateTime.now(),
          ),
        ],
      ),
    );
    return _begin(TurnMode.send, input: composed, images: images);
  }

  @override
  Future<void> regenerate() {
    final messages = state.messages;
    if (isRunning || messages.isEmpty || messages.last.role != Role.assistant) return Future.value();
    updateState((s) => s.copyWith(messages: s.messages.sublist(0, s.messages.length - 1)));
    return _begin(TurnMode.regenerate);
  }

  @override
  Future<void> continueReply() {
    if (!state.canContinue || isRunning) return Future.value();
    final last = state.messages.last;
    return _begin(TurnMode.resume, resume: last);
  }

  @override
  void stop() {
    final session = _session;
    if (!_running || session == null) return;
    _stopAsked = true;
    if (_turnId != null) unawaited(_client.interruptTurn(session).catchError((_) => false));
  }

  @override
  Future<String> compactNow() async {
    final session = sessionId();
    if (isRunning) return '返信の最中は要約できません';
    if (session == null) return '要約する会話がありません';
    _running = true;
    meter.begin();
    meter.stage('会話の前半を要約しています');
    notifyListeners();
    try {
      await _client.compactSession(session);
      onTurnEnded?.call(session, 'completed');
      return '会話の前半を要約しました。次の返信から、この要約を使います';
    } on AppServerException catch (e) {
      return e.code == appServerBusy ? '返信の最中は要約できません' : '要約できませんでした: ${e.message}';
    } finally {
      _running = false;
      meter.end();
      notifyListeners();
    }
  }

  /// Whether 「元に戻す」 can be offered: the conversation has a session on the command line, a reply in it,
  /// and no reply runs.
  bool get canUndo => !isRunning && sessionId() != null && state.messages.any((m) => m.role == Role.assistant);

  /// Puts back the files the last turn that changed any had before it (`session/undo`, as `/undo` on the
  /// command line), and says what happened in a line for the screen.
  Future<String> undoFiles() async {
    final session = sessionId();
    if (isRunning) return '返信の最中は元に戻せません';
    if (session == null) return '元に戻すファイルの変更はありません';
    try {
      final r = await _client.undoSession(session);
      if (!r.undone) return '元に戻すファイルの変更はありません';
      // the command line told the model in the session file: the app reads it again
      onTurnEnded?.call(session, 'completed');
      return r.files.isEmpty ? 'ファイルの変更を元に戻しました' : '元に戻しました: ${r.files.join('、')}';
    } on AppServerException catch (e) {
      return e.code == appServerBusy ? '返信の最中は元に戻せません' : '元に戻せませんでした: ${e.message}';
    } catch (e) {
      return '元に戻せませんでした: $e';
    }
  }

  /// The tools the user said not to ask about again in this conversation (「この会話では次から確認しない」).
  Future<List<String>> approvedTools() async {
    final session = sessionId();
    if (session == null) return const [];
    return _client.sessionApprovals(session);
  }

  /// [tools] (every one when null) ask again in this conversation from the next call on.
  Future<void> revokeApproved([List<String>? tools]) async {
    final session = sessionId();
    if (session == null) return;
    await _client.revokeApprovals(session, tools);
  }

  /// Puts the texts queued with [interject] into the reply that runs: the command line reads them at its
  /// next break between two tools. Called when a tool starts, so the break is the one after it.
  void _steer() {
    final session = _session;
    final texts = state.queued;
    if (session == null || texts.isEmpty) return;
    final text = texts.join('\n\n');
    unawaited(() async {
      try {
        if (!await _client.steerTurn(session, text)) return;
      } catch (_) {
        return;
      }
      if (!_running) return;
      // taken by the reply: no longer queued, shown as the user's message when the model goes on
      countUserInput();
      _steered.add(text);
      updateState((s) => s.copyWith(queued: [for (final q in s.queued) if (!texts.contains(q)) q]));
    }());
  }

  @override
  Future<void> answer(List<String> selected, String? freeText) async {
    if (state.pendingQuestion == null || _waiting.isEmpty) return;
    final waiting = _waiting.removeAt(0);
    final free = freeText != null && freeText.trim().isNotEmpty ? freeText.trim() : null;
    if (waiting.isApproval) {
      final decision = CliApprovalChoice.decisionOf(selected);
      waiting.done.complete({'decision': decision, if (decision == 'decline' && free != null) 'reason': free});
      _takeCard();
      if (selected.contains(CliApprovalChoice.rejectAndStop)) {
        // the no reaches the command line first, then the reply stops (as the terminal's R does)
        stop();
        return;
      }
    } else {
      final answer = [...selected, ?free].join(', ');
      waiting.done.complete({'answer': answer});
      countUserInput();
      _takeCard();
      // the reply goes on under the answer, as in a chat of the app's own
      _flushNow();
      _endMessage();
      updateState(
        (s) => s.copyWith(
          messages: [...s.messages, UiMessage(id: takeMessageId(), role: Role.user, text: answer, time: DateTime.now())],
        ),
      );
    }
    _showNextCard();
  }

  Future<void> _begin(TurnMode mode, {String input = '', List<String> images = const [], UiMessage? resume}) async {
    final session = sessionId() ?? newSessionId();
    _session = session;
    _running = true;
    _turnId = null;
    _stopAsked = false;
    _errorNotice = null;
    _diffs.clear();
    _outputs.clear();
    _plan = '';
    _steered.clear();
    _toolEnded = false;
    _newParagraph = false;
    _agent = null;
    if (resume != null) {
      _replyId = resume.id;
      _text = resume.text;
      _thinking = resume.thinking;
      _thinkingMs = resume.thinkingMs;
      _activities = resume.activities;
      _agent = resume.agent;
      _newParagraph = true;
      _replace(resume.id, (m) => _rebuild(m, keepFinish: false));
    } else {
      _endMessage();
    }
    final ended = Completer<void>();
    _ended = ended;
    turns._attach(session, this);
    meter.begin();
    meter.stage('送信しています（返信を待っています）');
    updateState((s) => s.copyWith(task: TaskState.generation, error: null, notice: null));
    onTurnStarted?.call(session, snapshot());
    try {
      final options = await _options();
      final id = await _client.startTurn(
        session,
        input: input,
        images: images,
        model: options.model,
        keepModel: options.keepModel,
        agent: options.agent,
        // the chat's thinking switch; the command line still weighs it against its effort setting
        thinking: state.thinkingEnabled,
        mode: mode,
        cwd: options.cwd,
        permissionMode: options.permissionMode,
        addDirs: options.addDirs,
      );
      // the turn's first notifications may have come before this answer
      if (_running && identical(_ended, ended)) {
        _turnId ??= id;
        if (_stopAsked) unawaited(_client.interruptTurn(session).catchError((_) => false));
      }
    } catch (e) {
      final message = e is AppServerException
          ? (e.code == appServerBusy ? 'この会話では、別の返信がまだ続いています（コマンドライン）' : e.message)
          : '$e';
      if (_running && identical(_ended, ended)) _finish('failed', message);
    }
    return ended.future;
  }

  /// A question of the command line for this chat; answered when the user presses a button, or with a
  /// no when the turn ends first.
  Future<Object?> _waitFor(AppServerRequest request) {
    final waiting = _Waiting(request);
    if (!_running) return Future.value(waiting.refusal);
    _waiting.add(waiting);
    if (_waiting.length == 1) _showNextCard();
    return waiting.done.future;
  }

  /// The command line no longer waits for request [id] (the turn was stopped, or another client answered).
  void _resolved(String id) {
    final index = _waiting.indexWhere((w) => w.request.id == id);
    if (index < 0) return;
    final waiting = _waiting.removeAt(index);
    if (!waiting.done.isCompleted) waiting.done.complete(waiting.refusal);
    if (index == 0) {
      _takeCard();
      _showNextCard();
    }
  }

  /// Shows the card of the first question that waits.
  void _showNextCard() {
    if (_waiting.isEmpty || !_running) return;
    final request = _waiting.first.request;
    _flushNow();
    final id = _ensureReply();
    if (_waiting.first.isApproval) {
      final approval = CommandLineApproval.fromParams(request.params);
      final tile = QuestionTile(
        title: approval.title,
        options: [
          CliApprovalChoice.approve,
          if (approval.canRemember) CliApprovalChoice.approveForSession,
          if (approval.canSave) CliApprovalChoice.approveAlways,
          CliApprovalChoice.reject,
          CliApprovalChoice.rejectAndStop,
        ],
        allowFreeInput: false,
        multiSelect: false,
      );
      _replace(id, (m) => m.withQuestion(tile, tool: McpCall(approval.tool, const {})));
      meter.stage('確認を待っています', detail: approval.title);
      updateState((s) => s.copyWith(task: TaskState.userWait, approval: approval));
    } else {
      final question = request.params['question'];
      final raw = request.params['options'];
      final options = [
        if (raw is List)
          for (final o in raw)
            if (o is String && o.trim().isNotEmpty) o,
      ];
      final tile = QuestionTile(
        title: question is String ? question : '',
        options: options.take(QuestionTile.maxOptions).toList(),
        // a question with no choices always takes a typed answer
        allowFreeInput: request.params['allowFreeInput'] != false || options.isEmpty,
        multiSelect: request.params['multiSelect'] == true && options.length > 1,
      );
      _replace(id, (m) => m.withQuestion(tile));
      meter.stage('答えを待っています');
      updateState((s) => s.copyWith(task: TaskState.userWait, approval: null));
    }
  }

  /// Takes the card that is shown away; the reply goes on.
  void _takeCard() {
    final id = _replyId;
    if (id != null) _replace(id, (m) => m.withQuestion(null));
    updateState((s) => s.copyWith(task: _running ? TaskState.generation : s.task, approval: null));
  }

  void _onEvent(AppServerNotice notice) {
    if (!_running) return;
    final turn = notice.turnId;
    if (turn != null) {
      if (_turnId == null) {
        _turnId = turn;
        if (_stopAsked) unawaited(_client.interruptTurn(_session!).catchError((_) => false));
      } else if (turn != _turnId) {
        return;
      }
    }
    final p = notice.params;
    switch (notice.method) {
      case 'turn/started':
        final agent = p['agent'];
        if (agent is String && agent.isNotEmpty) _agent = Agents.byId(agent)?.displayName ?? agent;
        final id = _replyId;
        if (id != null) _replace(id, (m) => m.withAgent(_agent));
      case 'turn/text':
        final delta = p['delta'];
        if (delta is! String || delta.isEmpty) return;
        _goOn();
        _ensureReply();
        if (_newParagraph && _text.trim().isNotEmpty) _text = '${_text.trimRight()}\n\n';
        _newParagraph = false;
        _text += delta;
        _closeThinking();
        _schedule(TaskState.generation, '回答を書いています');
      case 'turn/reasoning':
        final delta = p['delta'];
        if (delta is! String || delta.isEmpty) return;
        _goOn();
        _ensureReply();
        if (_thinkingSince == 0) {
          _thinkingSince = DateTime.now().millisecondsSinceEpoch;
          if (_thinking.trim().isNotEmpty) _thinking = '${_thinking.trimRight()}\n\n';
        }
        _thinking += delta;
        _schedule(TaskState.thinking, '考えています');
      case 'turn/reasoningEnd':
        final secs = p['secs'];
        if (_thinkingSince != 0) {
          _thinkingMs += secs is num ? (secs * 1000).round() : DateTime.now().millisecondsSinceEpoch - _thinkingSince;
          _thinkingSince = 0;
        }
        _flushNow();
      case 'turn/toolStart':
        _goOn();
        _ensureReply();
        _closeThinking();
        _flushNow();
        _newParagraph = true;
        final name = p['name'] is String ? p['name'] as String : '';
        final summary = p['summary'] is String ? p['summary'] as String : '';
        meter.stage('ツールを実行しています', detail: summary.isNotEmpty ? summary : name);
        updateState((s) => s.copyWith(task: TaskState.generation));
        _steer();
      case 'turn/toolOutput':
        final name = p['name'];
        final line = p['line'];
        if (line is! String) return;
        if (line.trim().isNotEmpty) meter.detail(line.trim());
        if (name is String) _keepOutput(name, line);
      case 'turn/toolDiff':
        final name = p['name'];
        final diff = p['diff'];
        if (name is String && diff is String) _diffs[name] = diff;
      case 'turn/toolEnd':
        final name = p['name'] is String ? p['name'] as String : 'tool';
        final summary = p['summary'] is String ? p['summary'] as String : name;
        final diff = _diffs.remove(name) ?? '';
        final output = _outputs.remove(name)?.toString().trimRight() ?? '';
        final stat = _diffStat(diff);
        final plan = name == 'update_plan' ? _plan : '';
        _ensureReply();
        _activities = [
          ..._activities,
          ToolActivity(
            name,
            stat.isEmpty ? summary : '$summary（$stat）',
            failed: p['ok'] != true,
            // the card opens to the change, else to what the tool printed, else to the plan
            detail: diff.trim().isNotEmpty ? diff.trimRight() : (output.isNotEmpty ? output : plan),
          ),
        ];
        _toolEnded = true;
        meter.toolRun();
        _flushNow();
      case 'turn/notice':
        final level = p['level'];
        final message = p['message'] is String ? (p['message'] as String).trim() : '';
        if (message.isEmpty) return;
        if (level == 'error') {
          _errorNotice = message;
        } else if (level == 'warn') {
          // a stop the user asked for needs no word
          if (_stopAsked && message == 'Stopped') return;
          updateState((s) => s.copyWith(notice: message));
        } else {
          meter.detail(message);
        }
      case 'turn/status':
        final message = p['message'];
        if (message is String && message.trim().isNotEmpty) meter.detail(message.trim());
      case 'turn/plan':
        final items = p['items'];
        if (items is List) {
          meter.detail(_planLine(items));
          _plan = planChecklist(items);
        }
      case 'turn/shown':
        final markdown = p['markdown'];
        if (markdown is! String || markdown.trim().isEmpty) return;
        _goOn();
        _ensureReply();
        _appendBlock(markdown.trim());
        _flushNow();
      case 'turn/page':
        final title = p['title'] is String ? p['title'] as String : '';
        final path = p['path'] is String ? p['path'] as String : '';
        final url = p['url'] is String ? p['url'] as String : null;
        _ensureReply();
        final make = pageBlock;
        // pages come in their order: each waits for the one before it
        _pages = _pages.then((_) async {
          String? block;
          try {
            block = make == null ? null : await make(title, path, url);
          } catch (_) {
            block = null;
          }
          if (!_running) return;
          _appendBlock(block ?? '（ページ: ${title.isNotEmpty ? title : path}）');
          _flushNow();
        });
      case 'turn/completed':
        final status = p['status'] is String ? p['status'] as String : 'failed';
        final error = p['error'] is String ? p['error'] as String : null;
        final m = p['meter'];
        unawaited(_pages.then((_) {
          if (m is Map) _countFrom(m);
          _finish(status, error);
        }));
    }
  }

  /// The model goes on after the texts the user put in the reply: they are shown as the user's message
  /// once a tool has ended, and the reply goes on in a new message under it.
  void _goOn() {
    if (_steered.isEmpty || !_toolEnded) return;
    _flushNow();
    _endMessage();
    final text = _steered.join('\n\n');
    _steered.clear();
    _toolEnded = false;
    updateState(
      (s) => s.copyWith(
        messages: [...s.messages, UiMessage(id: takeMessageId(), role: Role.user, text: text, time: DateTime.now())],
      ),
    );
  }

  void _appendBlock(String block) {
    _text = _text.trim().isEmpty ? block : '${_text.trimRight()}\n\n$block';
    _newParagraph = true;
  }

  void _closeThinking() {
    if (_thinkingSince == 0) return;
    _thinkingMs += DateTime.now().millisecondsSinceEpoch - _thinkingSince;
    _thinkingSince = 0;
  }

  /// The message the turn writes into, made when it first writes.
  int _ensureReply() {
    final id = _replyId;
    if (id != null) return id;
    final next = takeMessageId();
    _replyId = next;
    updateState(
      (s) => s.copyWith(
        messages: [
          ...s.messages,
          UiMessage(id: next, role: Role.assistant, text: '', agent: _agent, time: DateTime.now()),
        ],
      ),
    );
    return next;
  }

  /// The next thing the turn writes goes into a new message.
  void _endMessage() {
    _replyId = null;
    _text = '';
    _thinking = '';
    _thinkingMs = 0;
    _thinkingSince = 0;
    _activities = const [];
    _newParagraph = false;
  }

  TaskState _streamTask = TaskState.generation;
  String _streamStage = '';

  void _schedule(TaskState task, String stage) {
    _streamTask = task;
    _streamStage = stage;
    _flushTimer ??= Timer(const Duration(milliseconds: _flushMs), _flushNow);
  }

  /// Writes what streamed in into the reply message.
  void _flushNow() {
    _flushTimer?.cancel();
    _flushTimer = null;
    final id = _replyId;
    if (id == null) return;
    if (_streamStage.isNotEmpty) {
      meter.stage(_streamStage, detail: _streamTask == TaskState.thinking ? ThinkingHeadline.of(_thinking) : '');
      _streamStage = '';
    }
    _replace(id, (m) => _rebuild(m));
    if (_running && state.task != TaskState.userWait) updateState((s) => s.copyWith(task: _streamTask));
  }

  UiMessage _rebuild(UiMessage m, {bool keepFinish = true, FinishReason? finish}) => UiMessage(
    id: m.id,
    role: m.role,
    text: m.id == _replyId ? _text : m.text,
    thinking: m.id == _replyId ? _thinking : m.thinking,
    thinkingMs: m.id == _replyId ? _thinkingMs : m.thinkingMs,
    thinkingSince: m.id == _replyId ? _thinkingSince : m.thinkingSince,
    question: m.question,
    tool: m.tool,
    finish: finish ?? (keepFinish ? m.finish : null),
    activities: m.id == _replyId ? _activities : m.activities,
    agent: m.id == _replyId ? (_agent ?? m.agent) : m.agent,
    attachments: m.attachments,
    time: m.time,
  );

  void _replace(int id, UiMessage Function(UiMessage) change) => updateState(
    (s) => s.copyWith(messages: [for (final m in s.messages) m.id == id ? change(m) : m]),
  );

  /// Takes the command line's counts of the turn: requests, tools and tokens.
  void _countFrom(Map<dynamic, dynamic> m) {
    final p = meter.progress;
    if (p == null) return;
    int n(String key) => m[key] is num ? (m[key] as num).toInt() : 0;
    final developer = n('developerRequests');
    final model = n('requests') - developer;
    for (var i = p.modelRequests; i < model; i++) {
      meter.modelRequest();
    }
    for (var i = p.developerRequests; i < developer; i++) {
      meter.developerRequest();
    }
    for (var i = p.toolRuns; i < n('tools'); i++) {
      meter.toolRun();
    }
    meter.usage(
      promptTokens: n('inputTokens') - p.inputTokens,
      completionTokens: n('outputTokens') - p.outputTokens,
      cachedTokens: m['cachedTokens'] is num ? n('cachedTokens') - p.cachedTokens : null,
    );
  }

  /// Ends the turn: [status] is `completed`, `interrupted` or `failed`.
  void _finish(String status, String? error) {
    if (!_running) return;
    _closeThinking();
    _flushNow();
    for (final w in _waiting) {
      if (!w.done.isCompleted) w.done.complete(w.refusal);
    }
    _waiting.clear();
    if (state.pendingQuestion != null) _takeCard();
    final finish = switch (status) {
      'completed' => FinishReason.eog,
      'interrupted' => FinishReason.cancelled,
      _ => FinishReason.error,
    };
    // a reply that stopped or failed before it wrote anything still gets its message: the screen offers
    // to try again (or go on) under it
    final id = finish == FinishReason.eog ? _replyId : _ensureReply();
    if (id != null) _replace(id, (m) => _rebuild(m, finish: finish));
    final failure = finish == FinishReason.error ? (error ?? _errorNotice ?? '返信が失敗しました') : null;
    _running = false;
    meter.end();
    final session = _session;
    if (session != null) turns._detach(session, this);
    updateState(
      (s) => s.copyWith(
        task: switch (finish) {
          FinishReason.cancelled => TaskState.cancelled,
          FinishReason.error => TaskState.error,
          _ => TaskState.completed,
        },
        error: failure,
        approval: null,
      ),
    );
    _endMessage();
    if (failure != null) onFailure?.call(failure);
    if (session != null) onTurnEnded?.call(session, status);
    final ended = _ended;
    _ended = null;
    if (ended != null && !ended.isCompleted) ended.complete();
    // what the user wrote meanwhile and the reply did not read is the next message
    if (failure == null && state.queued.isNotEmpty) {
      final text = state.queued.join('\n\n');
      updateState((s) => s.copyWith(queued: const []));
      unawaited(send(text));
    }
  }

  /// The most of a tool's output a card keeps (the start is dropped past it, as a terminal scrolls).
  static const maxOutputChars = 20000;

  void _keepOutput(String name, String line) {
    final out = _outputs.putIfAbsent(name, StringBuffer.new);
    out.writeln(line);
    if (out.length > maxOutputChars * 2) {
      final text = out.toString();
      out
        ..clear()
        ..write('…\n${text.substring(text.length - maxOutputChars)}');
    }
  }

  /// The steps of a plan as a checklist, one to a line: ✓ done, ▶ going on, ・ still to do.
  static String planChecklist(List<dynamic> items) => [
    for (final i in items)
      if (i is Map && i['step'] is String)
        '${switch ('${i['status'] ?? ''}') {
          'completed' || 'done' => '✓',
          'in_progress' => '▶',
          _ => '・',
        }} ${i['step']}',
  ].join('\n');

  /// `+3 −1` for a unified diff.
  static String _diffStat(String diff) {
    var added = 0;
    var removed = 0;
    for (final line in diff.split('\n')) {
      if (line.startsWith('+++') || line.startsWith('---')) continue;
      if (line.startsWith('+')) added++;
      if (line.startsWith('-')) removed++;
    }
    if (added == 0 && removed == 0) return '';
    return '+$added −$removed';
  }

  /// The line under the step for a plan: how far it is, and the step that is going on.
  static String _planLine(List<dynamic> items) {
    final steps = [
      for (final i in items)
        if (i is Map && i['step'] is String) (i['step'] as String, '${i['status'] ?? ''}'),
    ];
    if (steps.isEmpty) return '';
    final done = steps.where((s) => s.$2 == 'completed' || s.$2 == 'done').length;
    final now = steps.where((s) => s.$2 == 'in_progress').firstOrNull ?? steps.where((s) => s.$2 != 'completed' && s.$2 != 'done').firstOrNull;
    return '計画 $done/${steps.length}${now == null ? '' : ': ${now.$1}'}';
  }

  @override
  void restore(ConversationSnapshot snapshot) {
    if (_running) return;
    super.restore(snapshot);
  }

  @override
  void dispose() {
    _flushTimer?.cancel();
    final session = _session;
    if (session != null) turns._detach(session, this);
    for (final w in _waiting) {
      if (!w.done.isCompleted) w.done.complete(w.refusal);
    }
    _waiting.clear();
    super.dispose();
  }
}

