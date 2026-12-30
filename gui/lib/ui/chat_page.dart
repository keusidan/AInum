import 'dart:async';
import 'dart:io';
import 'dart:math' as math;

import 'package:file_picker/file_picker.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';

import '../core/attachments.dart';
import '../core/chat_controller.dart';
import '../core/generation.dart' show FinishReason;
import '../services/app_controller.dart';
import '../services/app_server.dart' show AppServerException;
import '../services/cli_chat.dart' show CliChatController;
import '../services/cli_permissions.dart' show CliPermissionMode;
import '../services/at_mention.dart';
import '../services/slash_commands.dart';
import 'arce_text_field.dart';
import 'app_scope.dart';
import 'chat_widgets.dart';
import 'folder_sheet.dart';
import 'greeting.dart';
import 'history_page.dart' show saveConversationsMarkdown;
import 'provider_widgets.dart' show pickChatModel;
import 'shell_parts.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'thinking_level_slider.dart';
import 'thinking_sheet.dart';
import 'widgets.dart';

class ChatPage extends StatefulWidget {
  const ChatPage({super.key});

  @override
  State<ChatPage> createState() => _ChatPageState();
}

class _ChatPageState extends State<ChatPage> {
  final _input = TextEditingController();
  final _focus = FocusNode();
  final _scroll = ScrollController();
  final _attachments = <Attachment>[];

  /// What would be sent (the typed text with the attachments' text): the token count above the input reads it.
  final _draft = ValueNotifier<String>('');
  AppController? _app;
  int _lastCount = 0;

  /// A jump to the newest message is waiting for the end of this frame.
  bool _scrollQueued = false;

  /// Whether the view keeps the newest message on screen. On by default and whenever a new
  /// message arrives; only the user scrolling up turns it off, and scrolling back to the bottom
  /// turns it on again.
  bool _followBottom = true;

  /// Whether the user is scrolling the list now (programmatic jumps do not set this).
  bool _userScrolling = false;

  /// The input has the keyboard focus: the composer's border turns to the focus colour and a ring.
  bool _focused = false;

  /// The slider of the 思考 button is open under the tools.
  bool _thinkingOpen = false;

  /// The `/` commands the input offers, read when the user types a `/` at the start ([AppController.slashCommands]).
  List<SlashCommand> _slash = const [];
  bool _slashAsked = false;

  /// The `@` being typed and the files of the working folder that match it (chats on the command line only).
  AtMention? _mention;
  List<String> _files = const [];
  Timer? _filesWait;

  void _onFocus() {
    if (_focused != _focus.hasFocus) setState(() => _focused = _focus.hasFocus);
  }

  void _syncDraft() {
    final app = _app;
    if (app == null) return;
    _draft.value = AttachmentPolicy.compose(_input.text, _attachments, limits: app.settings.value.attachmentLimits);
    if (_input.text.isEmpty) {
      app.unsentText.remove(app.conversationId);
    } else {
      app.unsentText[app.conversationId] = _input.text;
    }
  }

  bool get _desktop => const {TargetPlatform.windows, TargetPlatform.linux, TargetPlatform.macOS}.contains(defaultTargetPlatform);

  @override
  void initState() {
    super.initState();
    _focus.addListener(_onFocus);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final app = ArceScope.of(context);
    if (_app != app) {
      _app?.chat.removeListener(_onChat);
      _app = app..chat.addListener(_onChat);
      _lastCount = app.chat.state.messages.length;
      _followBottom = true;
      // what was typed before another page was opened
      final unsent = app.unsentText[app.conversationId];
      if (unsent != null && _input.text.isEmpty) _input.text = unsent;
      // coming back from another page: show the latest messages, not the top of the list
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (_scroll.hasClients) _scroll.jumpTo(_scroll.position.maxScrollExtent);
      });
    }
  }

  @override
  void dispose() {
    _filesWait?.cancel();
    _app?.chat.removeListener(_onChat);
    _draft.dispose();
    _input.dispose();
    _focus.removeListener(_onFocus);
    _focus.dispose();
    _scroll.dispose();
    super.dispose();
  }

  void _onChat() {
    final count = _app!.chat.state.messages.length;
    final grew = count != _lastCount;
    _lastCount = count;
    if (grew) _followBottom = true;
    if (!_followBottom || !_scroll.hasClients) return;
    // one jump per frame: a reply sends many pieces, and each of them used to queue its own jump
    if (_scrollQueued) return;
    _scrollQueued = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _scrollQueued = false;
      if (!_followBottom || !_scroll.hasClients) return;
      _scroll.jumpTo(_scroll.position.maxScrollExtent);
    });
  }

  /// Tracks the user's own scrolling so the view follows the newest message only while the user
  /// wants it to: scrolling away from the bottom stops following, scrolling back to the bottom
  /// resumes it. Programmatic jumps never change the flag.
  bool _onScrollNotification(ScrollNotification n) {
    if (n is ScrollStartNotification) {
      if (n.dragDetails != null) _userScrolling = true;
      return false;
    }
    if (n is UserScrollNotification) {
      if (n.direction != ScrollDirection.idle) {
        _userScrolling = true;
      } else if (_userScrolling) {
        _followBottom = n.metrics.pixels >= n.metrics.maxScrollExtent - 120;
        _userScrolling = false;
      }
      return false;
    }
    if (n is ScrollUpdateNotification && (_userScrolling || n.dragDetails != null)) {
      _followBottom = n.metrics.pixels >= n.metrics.maxScrollExtent - 120;
    } else if (n is ScrollEndNotification && _userScrolling) {
      _followBottom = n.metrics.pixels >= n.metrics.maxScrollExtent - 120;
      _userScrolling = false;
    }
    return false;
  }

  Future<void> _pickFiles() async {
    final app = ArceScope.of(context);
    final files = await FilePicker.pickFiles();
    final limits = app.settings.value.attachmentLimits;
    for (final file in files) {
      final path = file.path;
      if (path == null) continue;
      if (_attachments.length >= limits.maxFiles) {
        app.showToast('添付できるのは${limits.maxFiles}ファイルまでです（設定で変えられます）');
        break;
      }
      try {
        // a picture for a model that can see, text for any other file
        final attachment = AttachmentReader.read(
          file.name,
          await File(path).readAsBytes(),
          acceptImages: app.acceptsImages,
          maxImageBytes: limits.maxImageBytes,
        );
        setState(() => _attachments.add(attachment));
        _syncDraft();
      } on AttachmentException catch (e) {
        app.showToast(e.message);
      } catch (_) {
        app.showToast('${file.name} を読み込めませんでした');
      }
    }
  }

  /// Reads the `/` commands once the input starts with a `/` (again for each new `/`).
  void _askSlash(AppController app) {
    if (!_input.text.startsWith('/')) {
      _slashAsked = false;
      return;
    }
    if (_slashAsked) return;
    _slashAsked = true;
    unawaited(app.slashCommands().then((list) {
      if (mounted) setState(() => _slash = list);
    }));
  }

  /// Looks for the files that match the `@` being typed, a moment after the last key (only where the chat runs on
  /// the command line, which attaches `@path`).
  void _askFiles(AppController app) {
    _filesWait?.cancel();
    final caret = _input.selection.isValid ? _input.selection.baseOffset : _input.text.length;
    final mention = app.cliTurns == null ? null : AtMention.at(_input.text, caret);
    if (mention == null) {
      if (_mention != null || _files.isNotEmpty) {
        setState(() {
          _mention = null;
          _files = const [];
        });
      }
      return;
    }
    _mention = mention;
    _filesWait = Timer(const Duration(milliseconds: 150), () async {
      final files = await app.workingFolderFiles(mention.query);
      if (!mounted || _mention?.start != mention.start) return;
      setState(() => _files = files);
    });
  }

  /// Puts `@path ` in place of the `@` being typed.
  void _pickFile(String path) {
    final mention = _mention;
    if (mention == null) return;
    final caret = _input.selection.isValid ? _input.selection.baseOffset : _input.text.length;
    final (text, at) = mention.replace(_input.text, caret, path);
    _input.value = TextEditingValue(text: text, selection: TextSelection.collapsed(offset: at));
    _filesWait?.cancel();
    setState(() {
      _mention = null;
      _files = const [];
    });
    _syncDraft();
    _focus.requestFocus();
  }

  /// Puts `/name ` in the input (a command picked in the list under it).
  void _pickSlash(SlashCommand command) {
    _input.value = TextEditingValue(text: '/${command.name} ', selection: TextSelection.collapsed(offset: command.name.length + 2));
    _syncDraft();
    setState(() {});
    _focus.requestFocus();
  }

  /// Runs the `/` command [text]; false when it names none (it is then sent as a message).
  Future<bool> _runCommand(AppController app, String text) async {
    final parsed = SlashCommands.parse(text);
    if (parsed == null) return false;
    final (name, args) = parsed;
    var known = _slash;
    if (known.where((c) => c.name == name).isEmpty) known = await app.slashCommands();
    final command = known.where((c) => c.name == name).firstOrNull;
    if (command == null) return false;
    final current = app.chat.current;
    final cli = current is CliChatController ? current : null;
    final client = app.cliTurns?.client;
    try {
      switch (command.kind) {
        case SlashKind.app:
          switch (name) {
            case 'new':
              app.newConversation();
            case 'compact':
              app.showToast(await app.chat.compactNow());
            case 'context':
              app.showToast(PromptTokenLine.describe(await app.promptTokens('')));
            case 'export':
              final id = app.conversationId;
              if (id == null) {
                app.showToast('保存する会話がありません');
              } else {
                await saveConversationsMarkdown(app, [id]);
              }
          }
        case SlashKind.commandLine:
          if (cli == null) return false;
          if (name == 'undo') app.showToast(await cli.undoFiles());
          if (name == 'mode') {
            final line = app.setPermissionMode(args);
            if (line != null) app.showToast(line);
            if (line == null && args.isNotEmpty) app.showToast('「$args」という権限はありません（ask・auto-edit・plan・yolo）');
          }
        case SlashKind.builtIn when name == 'memory':
          if (client == null) return false;
          if (args.isEmpty) {
            app.showToast('覚えさせることを /memory のあとに書いてください');
          } else {
            app.showToast('AGENTS.md に足しました: ${await client.addMemory(args, cwd: app.cliWorkingFolder)}');
          }
        case SlashKind.builtIn || SlashKind.custom:
          if (cli == null || client == null) return false;
          final input = await client.expandCommand(name, args, cwd: app.cliWorkingFolder);
          unawaited(cli.sendExpanded(text.trim(), input));
      }
    } catch (e) {
      app.showToast('/$name: ${e is AppServerException ? e.message : e}');
    }
    return true;
  }

  Future<void> _send() async {
    final app = ArceScope.of(context);
    final text = _input.text;
    if (text.trim().isEmpty && _attachments.isEmpty) return;
    if (text.trimLeft().startsWith('/') && _attachments.isEmpty && !app.chat.isRunning) {
      if (await _runCommand(app, text)) {
        _input.clear();
        _slashAsked = false;
        _syncDraft();
        if (mounted) setState(() {});
        return;
      }
    }
    if (app.chat.isRunning) {
      // a reply is going on: the text is read by the model at the next break between two tools
      if (_attachments.isNotEmpty) {
        app.showToast('ファイルの添付は、返信が終わってから送れます');
        return;
      }
      if (app.chat.interject(text)) {
        _input.clear();
        _syncDraft();
        return;
      }
    }
    final shown = text.trim().isEmpty ? 'ファイルを添付しました。' : text;
    final files = List<Attachment>.of(_attachments);
    _input.clear();
    setState(_attachments.clear);
    _syncDraft();
    unawaited(app.chat.send(shown, attachments: files));
  }

  @override
  Widget build(BuildContext context) {
    final app = ArceScope.of(context);
    return Column(children: [
      Expanded(
        child: NotificationListener<ScrollNotification>(
          onNotification: _onScrollNotification,
          child: ListenableBuilder(
            listenable: Listenable.merge([app.chat, app.settings, app.models]),
            builder: (context, _) => _Messages(app: app, scroll: _scroll),
          ),
        ),
      ),
      ListenableBuilder(
        listenable: Listenable.merge([app.chat, app.settings, app.providers, app.models]),
        builder: (context, _) => _composer(context, app),
      ),
    ]);
  }

  /// The tools under the input: text only, no icons and no borders.
  List<Widget> _tools(BuildContext context, AppController app) {
    final settings = app.settings.value;
    final phone = context.isPhone;
    final thinking = ThinkingLevelSlider.summary(app);
    return [
      _ToolText(key: const ValueKey('tool-attach'), label: '+', big: true, tooltip: 'ファイルを添付', onTap: _pickFiles),
      _ToolText(
        key: const ValueKey('tool-model'),
        label: 'モデル',
        // a phone has no room for the name beside the other four: the button is lit green, the name is its hint
        value: phone ? null : app.currentModelName,
        valueOn: true,
        accent: phone,
        maxWidth: phone ? 110 : 220,
        tooltip: 'この会話のモデル: ${app.currentModelName}',
        onTap: () => app.providers.providers.isEmpty ? app.goTo(AppPage.models) : pickChatModel(context, app),
      ),
      _ToolText(
        key: const ValueKey('tool-thinking'),
        label: '思考',
        value: thinking.name,
        valueOn: thinking.on,
        open: _thinkingOpen,
        tooltip: '思考の量（押すと、量を動かすスライダーが開きます）',
        onTap: () => setState(() => _thinkingOpen = !_thinkingOpen),
      ),
      _ToolText(
        key: const ValueKey('tool-search'),
        label: '検索',
        on: settings.searchEnabled,
        onTap: () {
          app.settings.update((s) => s.copyWith(searchEnabled: !s.searchEnabled));
          app.showToast(!settings.searchEnabled ? '検索をオン' : '検索をオフ');
        },
      ),
      _ToolText(
        key: const ValueKey('tool-split'),
        label: '分担',
        on: settings.codingPlanEnabled,
        tooltip: '分担モード：plan が設計と分担数を決め、coding が調べてから実装します',
        onTap: () {
          app.settings.update((s) => s.copyWith(codingPlanEnabled: !s.codingPlanEnabled));
          if (settings.codingPlanEnabled) {
            app.showToast('分担モードをオフ');
          } else if (!app.settings.value.coding.isReady) {
            // on, but it cannot work until both models are chosen: take the user there
            app.showToast('plan と coding のモデルを選んでください');
            app.openSettings(SettingsSection.providers);
          } else {
            app.showToast('分担モードをオン');
          }
        },
      ),
      // the folder of the conversation: a PC whose chats run on the command line (a phone keeps the workspace)
      if (app.canChooseFolder)
        _ToolText(
          key: const ValueKey('tool-folder'),
          label: 'フォルダー',
          value: app.conversationFolder == null ? 'ワークスペース' : folderName(app.conversationFolder!),
          valueOn: app.conversationFolder != null,
          maxWidth: 220,
          tooltip: 'この会話の作業フォルダー: ${app.cliWorkingFolder ?? ''}',
          onTap: () async {
            await showFolderSheet(context, app);
            if (mounted) setState(() {});
          },
        ),
      // only the command line knows these modes: the app's own loop (iOS, the browser) has its own switches
      if (app.cliTurns != null)
        _ToolText(
          key: const ValueKey('tool-permission'),
          label: '権限',
          value: CliPermissionMode.label(app.permissionModeInUse),
          valueOn: app.permissionModeInUse != 'ask',
          tooltip: '確認せずにしてよいこと（押すと 確認する → 編集は自動 → 計画だけ → すべて許可 の順に変わります）',
          onTap: () => setState(app.cyclePermissionMode),
        ),
    ];
  }

  /// The input and tools, with the send button at their right. When the text is larger the send button goes on a
  /// line of its own, at the right: neither pushes the other out of the screen.
  Widget _inputAndSend({required bool large, required List<Widget> input, required Widget send}) {
    if (large) {
      return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        ...input,
        Align(alignment: Alignment.centerRight, child: send),
      ]);
    }
    return Row(crossAxisAlignment: CrossAxisAlignment.end, children: [
      Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: input)),
      const SizedBox(width: 8),
      send,
    ]);
  }

  Widget _composer(BuildContext context, AppController app) {
    final c = context.c;
    final phone = context.isPhone;
    final dark = context.isDark;
    final chat = app.chat.state;
    final canSend = _input.text.trim().isNotEmpty || _attachments.isNotEmpty;
    final ringed = _focused;
    return Padding(
      padding: EdgeInsets.fromLTRB(10, 8, 10, phone ? 20 : 24),
      child: Column(mainAxisSize: MainAxisSize.min, children: [
        // the details (how much of the window the conversation uses, who answers) sit above the input, where the eye
        // already is while typing
        PromptTokenLine(app: app, draft: _draft),
        EngineLine(app: app),
        const SizedBox(height: 6),
        Container(
          key: const ValueKey('composer'),
          padding: const EdgeInsets.fromLTRB(14, 5, 5, 5),
          decoration: BoxDecoration(
            gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [c.composerTop, c.composerBottom]),
            borderRadius: BorderRadius.circular(ArceColors.composerRadius),
            border: Border.all(color: ringed ? c.focus : c.composerBorder),
            boxShadow: [
              BoxShadow(color: dark ? const Color(0x99000000) : const Color(0x141E2537), blurRadius: dark ? 28 : 22, offset: Offset(0, dark ? 10 : 6)),
              if (ringed) BoxShadow(color: c.focus.withValues(alpha: .18), spreadRadius: 3),
            ],
          ),
          child: Stack(clipBehavior: Clip.none, children: [
            if (dark)
              // the lit top edge of the pill (a 1 px line, which the rounded corners cut off)
              const Positioned(top: -4, left: -6, right: -2, height: 1, child: ColoredBox(color: Color(0x0FFFFFFF))),
            _inputAndSend(
              large: context.textScale > 1.25,
              input: [

                  if (_attachments.isNotEmpty)
                    Padding(
                      padding: const EdgeInsets.fromLTRB(2, 6, 2, 4),
                      child: Wrap(spacing: 6, runSpacing: 6, children: [
                        for (var i = 0; i < _attachments.length; i++)
                          FileChip(
                            name: _attachments[i].name,
                            onRemove: () {
                              setState(() => _attachments.removeAt(i));
                              _syncDraft();
                            },
                          ),
                      ]),
                    ),
                  if (chat.queued.isNotEmpty)
                    Padding(
                      padding: const EdgeInsets.fromLTRB(2, 6, 2, 4),
                      child: Wrap(spacing: 6, runSpacing: 6, children: [
                        for (var i = 0; i < chat.queued.length; i++)
                          FileChip(
                            name: '次の区切りで伝える: ${chat.queued[i]}',
                            onRemove: () => app.chat.unqueue(i),
                          ),
                      ]),
                    ),
                  if (SlashCommands.matching(_input.text, _slash) case final matches when matches.isNotEmpty)
                    _SlashList(commands: matches.take(8).toList(), onPick: _pickSlash),
                  if (_mention != null && _files.isNotEmpty) _FileList(files: _files.take(8).toList(), onPick: _pickFile),
                  Focus(
                    onKeyEvent: (node, event) {
                      // Enter sends on desktop; Shift+Enter adds a line
                      if (_desktop &&
                          event is KeyDownEvent &&
                          event.logicalKey == LogicalKeyboardKey.enter &&
                          !HardwareKeyboard.instance.isShiftPressed &&
                          !_input.value.composing.isValid) {
                        unawaited(_send());
                        return KeyEventResult.handled;
                      }
                      return KeyEventResult.ignored;
                    },
                    child: ArceTextField(
                      key: const ValueKey('message-input'),
                      controller: _input,
                      focusNode: _focus,
                      minLines: 1,
                      maxLines: 5,
                      maxLength: 4000,
                      onChanged: (_) {
                        setState(() {});
                        _syncDraft();
                        _askSlash(app);
                        _askFiles(app);
                      },
                      style: ts(context, 15, height: 1.6),
                      decoration: InputDecoration(
                        isCollapsed: true,
                        // the field itself is the target a finger taps on a phone, not only the pill around it
                        constraints: BoxConstraints(minHeight: context.touch(0)),
                        counterText: '',
                        contentPadding: const EdgeInsets.fromLTRB(4, 6, 4, 2),
                        hintText: 'メッセージを入力',
                        hintStyle: ts(context, 15, color: c.faint, height: 1.6),
                        // the theme gives every field an outline; the composer is one pill, so none of them draws here
                        border: InputBorder.none,
                        enabledBorder: InputBorder.none,
                        focusedBorder: InputBorder.none,
                        disabledBorder: InputBorder.none,
                        errorBorder: InputBorder.none,
                        focusedErrorBorder: InputBorder.none,
                      ),
                    ),
                  ),
                  Padding(
                    padding: EdgeInsets.only(bottom: phone ? 2 : 4),
                    child: Wrap(crossAxisAlignment: WrapCrossAlignment.center, spacing: phone ? 0 : 4, children: _tools(context, app)),
                  ),
                  if (_thinkingOpen)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 4),
                      child: Wrap(key: const ValueKey('thinking-panel'), crossAxisAlignment: WrapCrossAlignment.center, spacing: 8, children: [
                        ThinkingLevelSlider(app: app),
                        _ToolText(key: const ValueKey('tool-thinking-detail'), label: '詳細', tooltip: '思考の送り方・表示', onTap: () => showThinkingSheet(context, app)),
                      ]),
                    ),
              ],
              send: Row(mainAxisSize: MainAxisSize.min, children: [
                if (chat.isGenerating) ...[
                  if (canSend) ...[
                    ChromeButton(key: const ValueKey('interject'), label: '割り込む', height: phone ? touchTarget : 40, onTap: _send),
                    const SizedBox(width: 6),
                  ],
                  _SendCircle(key: const ValueKey('stop-button'), label: '停止', svg: ArceSvg.stop, onTap: app.chat.stop),
                ] else
                  _SendCircle(key: const ValueKey('send-button'), label: '送信', svg: ArceSvg.arrowUp, onTap: canSend ? _send : null),
              ]),
            ),
          ]),
        ),
      ]),
    );
  }
}

/// The line above the composer: who answers and, for an online provider, （外部送信）, so that a phone (which has
/// no tooltip) also shows that the conversation leaves the device. The dot is green when the answers leave the
/// device or the device model is loaded, amber while nothing is loaded.
class EngineLine extends StatelessWidget {
  const EngineLine({super.key, required this.app});
  final AppController app;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return ListenableBuilder(
      listenable: Listenable.merge([app, app.providers, app.models]),
      builder: (context, _) {
        final online = app.providers.active != null;
        final ready = online || app.engine.isLoaded;
        return Padding(
          padding: const EdgeInsets.only(top: 2),
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 20),
            child: Row(key: const ValueKey('engine-line'), mainAxisAlignment: MainAxisAlignment.center, children: [
              Container(width: 6, height: 6, decoration: BoxDecoration(color: ready ? c.green : c.amber, shape: BoxShape.circle)),
              const SizedBox(width: 6),
              Flexible(
                child: Text(app.engineLabel, maxLines: 2, overflow: TextOverflow.ellipsis, textAlign: TextAlign.center, style: ts(context, 11, color: c.faint)),
              ),
            ]),
          ),
        );
      },
    );
  }
}

class _Messages extends StatefulWidget {
  const _Messages({required this.app, required this.scroll});

  final AppController app;
  final ScrollController scroll;

  @override
  State<_Messages> createState() => _MessagesState();
}

class _MessagesState extends State<_Messages> {
  /// The rows of the messages that are not being written now, kept as they are. A new piece of the
  /// last reply then rebuilds that one row instead of the whole conversation (reading every Markdown
  /// reply again on each piece was the largest cost of a long chat). A row reads the settings, so a
  /// settings change drops them all.
  final _rows = <int, (UiMessage, Object?, Widget)>{};
  ChatController? _chat;

  @override
  Widget build(BuildContext context) {
    final app = widget.app;
    final state = app.chat.state;
    final settings = app.settings.value;
    if (!identical(_chat, app.chat.current)) {
      _chat = app.chat.current;
      _rows.clear();
    }
    final last = state.messages.isEmpty ? null : state.messages.last;
    final hasPartialProgress = last != null &&
        (last.text.isNotEmpty ||
            last.thinking.isNotEmpty ||
            last.activities.isNotEmpty);
    // the animated card is for the time before anything arrives; the thinking block takes over then
    final showThinkingCard = state.isGenerating &&
        settings.thinking &&
        (last?.text.trim().isEmpty ?? true) &&
        (last?.thinking.trim().isEmpty ?? true);
    final lastIndex = state.messages.length - 1;
    if (_rows.isNotEmpty) {
      final ids = {for (final m in state.messages) m.id};
      _rows.removeWhere((id, _) => !ids.contains(id));
    }
    Widget messageRow(int i) {
      final message = state.messages[i];
      if (i == lastIndex) return MessageView(message: message, isLast: true, state: state);
      final cached = _rows[message.id];
      if (cached != null && identical(cached.$1, message) && identical(cached.$2, settings)) {
        return cached.$3;
      }
      final row = MessageView(message: message, isLast: false, state: state);
      _rows[message.id] = (message, settings, row);
      return row;
    }

    return SelectionArea(
      child: ListView(
        controller: widget.scroll,
        padding: const EdgeInsets.fromLTRB(14, 18, 14, 10),
        children: [
          state.messages.isEmpty
              ? const _Welcome()
              : Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                      for (var i = 0; i <= lastIndex; i++)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 16),
                          child: RepaintBoundary(child: messageRow(i)),
                        ),
                      if (showThinkingCard)
                        ThinkingCard(task: state.task, style: settings.thinkingStyle),
                      if (state.progress != null) RunStatus(progress: state.progress!),
                      if (state.pendingQuestion != null && state.pendingTool != null)
                        ToolApprovalCard(
                          // each request of the command line is a card of its own, even within one message
                          key: ValueKey<Object>(state.approval ?? state.messages.length),
                          call: state.pendingTool!,
                          tile: state.pendingQuestion!,
                          approval: state.approval,
                          onAnswer: (selected, free) => app.chat.answer(selected, free),
                        )
                      else if (state.pendingQuestion != null)
                        QuestionCard(
                          key: ValueKey(state.messages.length),
                          tile: state.pendingQuestion!,
                          onAnswer: (selected, free) => app.chat.answer(selected, free),
                        ),
                      if (state.notice != null) NoticeBanner(text: state.notice!, tone: BannerTone.warning),
                      if (state.error != null)
                        NoticeBanner(
                          text: state.error!,
                          tone: BannerTone.error,
                          action: state.isGenerating
                              ? null
                              : state.canContinue && hasPartialProgress
                                  ? _resumeActions(app)
                                  : SoftButton(
                                      label: '再試行',
                                      onTap: app.chat.regenerate,
                                    ),
                        )
                      // a reply the user stopped can be continued like one the connection cut
                      else if (!state.isGenerating &&
                          state.canContinue &&
                          hasPartialProgress &&
                          last.finish == FinishReason.cancelled)
                        NoticeBanner(
                          text: '返信を止めました',
                          tone: BannerTone.info,
                          action: _resumeActions(app),
                        ),
                    ]),
        ],
      ),
    );
  }
}

/// 途中から続行 and 最初から, for a reply that stopped before it was finished.
Widget _resumeActions(AppController app) => Row(
  mainAxisSize: MainAxisSize.min,
  children: [
    SoftButton(label: '途中から続行', onTap: app.chat.continueReply),
    const SizedBox(width: 6),
    SoftButton(label: '最初から', onTap: app.chat.regenerate),
  ],
);


/// The first screen of an empty conversation: the name, and two lines about what to do. It sits a fifth of the
/// way down, to the left, like the first line of a page.
class _Welcome extends StatefulWidget {
  const _Welcome();

  @override
  State<_Welcome> createState() => _WelcomeState();
}

class _WelcomeState extends State<_Welcome> {
  // chosen once, so the line does not change while the screen is shown
  final String _greeting = greetingFor(greetingClock(), math.Random().nextInt(1 << 16));

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final height = MediaQuery.sizeOf(context).height;
    return Padding(
      key: const ValueKey('welcome'),
      padding: EdgeInsets.fromLTRB(6, (height * .22 - 18).clamp(0.0, 400.0), 6, 0),
      child: Align(
        alignment: Alignment.topLeft,
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 520),
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
            Text('AInum', style: ts(context, 30, weight: FontWeight.w800, letterSpacing: .6, color: context.isDark ? const Color(0xFFC9C9C9) : c.ink.withValues(alpha: .8))),
            const SizedBox(height: 10),
            Text(_greeting, key: const ValueKey('welcome-greeting'), style: ts(context, 18, weight: FontWeight.w600, color: c.ink.withValues(alpha: .75), height: 1.5)),
          ]),
        ),
      ),
    );
  }
}

/// A tool of the composer: its name in text, 13 px bold, grey; lit green when it is on; the lighter text while the
/// pointer is over it. [value] is a second word after the name (the model, the thinking step).
/// The `/` commands that match what is typed, over the input: a tap puts `/name ` in the input.
class _SlashList extends StatelessWidget {
  const _SlashList({required this.commands, required this.onPick});

  final List<SlashCommand> commands;
  final void Function(SlashCommand command) onPick;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Padding(
      key: const ValueKey('slash-list'),
      padding: const EdgeInsets.fromLTRB(0, 6, 4, 4),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        for (final command in commands)
          InkWell(
            key: ValueKey('slash-${command.name}'),
            borderRadius: BorderRadius.circular(ArceColors.radius),
            onTap: () => onPick(command),
            child: ConstrainedBox(
              constraints: BoxConstraints(minHeight: context.touch(32)),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 4),
                child: Row(children: [
                  Text('/${command.name}', style: ts(context, 13, weight: FontWeight.w700, color: c.ink)),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Text(
                      command.description.isEmpty && command.kind == SlashKind.custom ? '自分のコマンド' : command.description,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: ts(context, 12, color: c.muted),
                    ),
                  ),
                ]),
              ),
            ),
          ),
      ]),
    );
  }
}

/// The files of the working folder that match the `@` being typed, over the input: a tap puts `@path` there.
class _FileList extends StatelessWidget {
  const _FileList({required this.files, required this.onPick});

  final List<String> files;
  final void Function(String path) onPick;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Padding(
      key: const ValueKey('at-list'),
      padding: const EdgeInsets.fromLTRB(0, 6, 4, 4),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        for (final path in files)
          InkWell(
            key: ValueKey('at-$path'),
            borderRadius: BorderRadius.circular(ArceColors.radius),
            onTap: () => onPick(path),
            child: ConstrainedBox(
              constraints: BoxConstraints(minHeight: context.touch(32)),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 4),
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: Text('@$path', maxLines: 1, overflow: TextOverflow.ellipsis, style: ts(context, 13, color: c.ink, family: 'monospace')),
                ),
              ),
            ),
          ),
      ]),
    );
  }
}

class _ToolText extends StatefulWidget {
  const _ToolText({
    super.key,
    required this.label,
    required this.onTap,
    this.value,
    this.valueOn = false,
    this.on = false,
    this.accent = false,
    this.open = false,
    this.big = false,
    this.tooltip,
    this.maxWidth,
  });

  final String label;
  final String? value;
  final bool valueOn;
  final bool on;

  /// The name is lit green without the tool being a switch (the model).
  final bool accent;

  /// Its panel is open (the 思考 slider).
  final bool open;

  /// The `+` is drawn larger.
  final bool big;
  final String? tooltip;
  final double? maxWidth;
  final VoidCallback onTap;

  @override
  State<_ToolText> createState() => _ToolTextState();
}

class _ToolTextState extends State<_ToolText> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final phone = context.isPhone;
    final base = widget.on || widget.accent ? c.toggleOn : (_hover || widget.open ? c.ink : c.muted);
    final style = ts(context, widget.big ? 18 : 13, weight: FontWeight.w700, color: base, height: 1.25);
    final value = widget.value;
    final text = Text.rich(
      TextSpan(children: [
        TextSpan(text: widget.label),
        if (value != null) TextSpan(text: ' $value', style: TextStyle(color: widget.valueOn ? c.toggleOn : c.muted)),
      ]),
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      softWrap: false,
      style: style,
    );
    Widget button = Semantics(
      button: true,
      toggled: widget.on || widget.open ? true : null,
      child: InkWell(
        borderRadius: BorderRadius.circular(ArceColors.radius),
        onTap: widget.onTap,
        onHover: (v) => setState(() => _hover = v),
        child: ConstrainedBox(
          constraints: BoxConstraints(minHeight: phone ? touchTarget : 34, minWidth: phone ? touchTarget : 0, maxWidth: widget.maxWidth ?? double.infinity),
          child: Padding(
            padding: EdgeInsets.symmetric(horizontal: widget.big ? 10 : 8, vertical: 7),
            child: Center(widthFactor: 1, child: text),
          ),
        ),
      ),
    );
    if (widget.tooltip != null) button = Tooltip(message: widget.tooltip!, child: button);
    return button;
  }
}

/// The round button at the right of the composer: a black arrow on a light circle to send, a square to stop.
/// Dimmed and dead while there is nothing to send.
class _SendCircle extends StatelessWidget {
  const _SendCircle({super.key, required this.label, required this.svg, required this.onTap});

  final String label;
  final String svg;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final size = context.isPhone ? touchTarget : 40.0;
    final dark = context.isDark;
    return Opacity(
      opacity: onTap == null ? .45 : 1,
      child: Tooltip(
        message: label,
        child: Semantics(
          button: true,
          enabled: onTap != null,
          label: label,
          excludeSemantics: true,
          child: Material(
            color: dark ? c.ink : c.nav,
            shape: const CircleBorder(),
            child: InkWell(
              customBorder: const CircleBorder(),
              onTap: onTap,
              child: SizedBox(width: size, height: size, child: Center(child: ArceIcon(svg, size: 20, color: dark ? Colors.black : Colors.white))),
            ),
          ),
        ),
      ),
    );
  }
}
