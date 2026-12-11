import 'dart:async';

import 'package:arce_ai_base/core.dart';
import 'package:test/test.dart';

import 'core/chat_controller_test.dart' show ScriptedEngine;

void main() {
  test('ChatController pure-Dart listeners and states stream track updates and handle dispose', () async {
    final engine = ScriptedEngine([('こんにちは！', FinishReason.eog)]);
    final chat = ChatController(engine);

    var listenerCount = 0;
    void onUpdate() => listenerCount++;
    chat.addListener(onUpdate);
    expect(chat.hasListeners, isTrue);

    final streamedStates = <ChatState>[];
    final sub = chat.states.listen(streamedStates.add);

    await chat.send('hello');
    await Future<void>.delayed(Duration.zero);

    expect(listenerCount, greaterThan(0));
    expect(streamedStates, isNotEmpty);
    expect(streamedStates.last.task, TaskState.completed);
    expect(streamedStates.last.messages.last.text, 'こんにちは！');

    chat.removeListener(onUpdate);
    expect(chat.hasListeners, isFalse);

    final beforeDispose = listenerCount;
    var streamDone = false;
    await sub.cancel();
    chat.states.listen((_) {}, onDone: () => streamDone = true);
    chat.dispose();
    await Future<void>.delayed(Duration.zero);

    expect(streamDone, isTrue);
    chat.notifyListeners();
    expect(listenerCount, beforeDispose);
  });

  test('removeListener during notifyListeners does not throw or skip subsequent listeners', () {
    final chat = ChatController(ScriptedEngine(const []));
    var secondCalls = 0;
    late void Function() first;
    first = () => chat.removeListener(first);
    chat.addListener(first);
    chat.addListener(() => secondCalls++);

    chat.clear();
    expect(secondCalls, 1);
    chat.clear();
    expect(secondCalls, 2);
    chat.dispose();
  });

  test('re-entrant dispose during notifyListeners does not throw or invoke subsequent listeners', () async {
    final chat = ChatController(ScriptedEngine(const []));
    var secondCalls = 0;
    var streamDone = false;
    chat.states.listen((_) {}, onDone: () => streamDone = true);

    chat.addListener(() => chat.dispose());
    chat.addListener(() => secondCalls++);

    expect(() => chat.clear(), returnsNormally);
    await Future<void>.delayed(Duration.zero);

    expect(secondCalls, 0);
    expect(chat.hasListeners, isFalse);
    expect(streamDone, isTrue);
  });

  test(
    'accessing states for the first time after dispose yields a closed stream',
    () async {
      final chat = ChatController(ScriptedEngine(const []));
      chat.dispose();

      var done = false;
      final sub = chat.states.listen((_) {}, onDone: () => done = true);
      await Future<void>.delayed(Duration.zero);

      expect(done, isTrue);
      await sub.cancel();
    },
  );

  test('public mutators and async actions are no-ops after dispose', () async {
    final engine = ScriptedEngine([
      ('first', FinishReason.eog),
      ('second', FinishReason.eog),
    ]);
    final chat = ChatController(engine);
    await chat.send('hello');
    expect(engine.requests, hasLength(1));
    final snapshotBefore = chat.snapshot();

    chat.dispose();

    chat.setThinking(false);
    chat.restore(
      const ConversationSnapshot(messages: [], history: [], nextId: 99),
    );
    chat.clear();
    expect(chat.interject('queued'), isFalse);
    chat.unqueue(0);
    await chat.send('after dispose');
    await chat.answer(['yes'], null);
    await chat.regenerate();
    await chat.continueReply();
    expect(await chat.compactNow(), isEmpty);

    expect(engine.requests, hasLength(1));
    expect(chat.snapshot().messages.length, snapshotBefore.messages.length);
    expect(chat.snapshot().nextId, snapshotBefore.nextId);
  });

  test('dispose cancels active generation and suppresses post-dispose notifications', () async {
    final controller = StreamController<GenerationEvent>();
    final engine = _CancellableEngine(controller);
    final chat = ChatController(engine);
    var notificationsAfterDispose = 0;
    var disposed = false;
    chat.addListener(() {
      if (disposed) notificationsAfterDispose++;
    });

    final pending = chat.send('stream');
    await Future<void>.delayed(Duration.zero);
    disposed = true;
    chat.dispose();
    await pending;

    expect(engine.cancelled, isTrue);
    expect(notificationsAfterDispose, 0);
  });

  test('dispose during active generate stream keeps snapshot history and messages synced without post-dispose store', () async {
    final controller = StreamController<GenerationEvent>();
    final engine = _CancellableEngine(controller);
    var disposed = false;
    var storeAfterDispose = 0;
    final chat = ChatController(
      engine,
      store: (_, {required generating}) {
        if (disposed) storeAfterDispose++;
      },
    );

    final pending = chat.send('stream test');
    await Future<void>.delayed(Duration.zero);
    controller.add(const Piece('partial output'));
    await Future<void>.delayed(Duration.zero);

    final histBeforeDispose = chat.snapshot().history.length;
    final msgBeforeDispose = chat.snapshot().messages.length;

    disposed = true;
    chat.dispose();
    await pending;

    expect(storeAfterDispose, 0);
    expect(chat.snapshot().history.length, histBeforeDispose);
    expect(chat.snapshot().messages.length, msgBeforeDispose);
    expect(chat.snapshot().history.whereType<AssistantTurn>(), isEmpty);
  });

  test('dispose while _toolRuntime.run is awaiting suppresses post-dispose store, history mutation, and extra generate', () async {
    final engine = _ToolCallingEngine();
    final toolStarted = Completer<void>();
    final toolGate = Completer<ToolOutcome>();
    var disposed = false;
    var storeAfterDispose = 0;
    final chat = ChatController(
      engine,
      toolRuntime: _AsyncToolRuntime((call) async {
        if (!toolStarted.isCompleted) toolStarted.complete();
        return toolGate.future;
      }),
      store: (_, {required generating}) {
        if (disposed) storeAfterDispose++;
      },
    );

    final pending = chat.send('run tool');
    await toolStarted.future;

    final histBeforeDispose = chat.snapshot().history.length;
    final msgBeforeDispose = chat.snapshot().messages.length;

    disposed = true;
    chat.dispose();
    toolGate.complete(ToolOutcome('12:00', ToolActivity('Time', '12:00')));
    await pending;

    expect(storeAfterDispose, 0);
    expect(engine.generateCalls, 1);
    expect(chat.snapshot().history.length, histBeforeDispose);
    expect(chat.snapshot().messages.length, msgBeforeDispose);
    expect(chat.snapshot().history.whereType<ToolResponseTurn>(), isEmpty);
  });

  test('dispose while _makeRoom compaction summary is awaiting suppresses post-dispose store and history replacement', () async {
    final summaryController = StreamController<GenerationEvent>();
    final summaryStarted = Completer<void>();
    final engine = _CompactingEngine(summaryStarted, summaryController);
    var disposed = false;
    var storeAfterDispose = 0;
    final chat = ChatController(
      engine,
      contextTokens: () => 80,
      settings: () => const GenerationSettings(
        compaction: CompactionSettings(
          enabled: true,
          atPercent: 50,
          keepTurns: 1,
        ),
      ),
      store: (_, {required generating}) {
        if (disposed) storeAfterDispose++;
      },
    );

    chat.restore(
      ConversationSnapshot(
        messages: [
          UiMessage(id: 0, role: Role.user, text: 'q1', time: DateTime(2026)),
          UiMessage(
            id: 1,
            role: Role.assistant,
            text: 'a1',
            time: DateTime(2026),
          ),
          UiMessage(id: 2, role: Role.user, text: 'q2', time: DateTime(2026)),
          UiMessage(
            id: 3,
            role: Role.assistant,
            text: 'a2',
            time: DateTime(2026),
          ),
        ],
        history: [
          UserTurn('long question one ${'x' * 200}'),
          const AssistantTurn('long answer one'),
          UserTurn('long question two ${'y' * 200}'),
          const AssistantTurn('long answer two'),
        ],
        nextId: 4,
      ),
    );

    final pending = chat.send('trigger compaction');
    await summaryStarted.future;
    final histBeforeDispose = List.of(chat.snapshot().history);

    disposed = true;
    chat.dispose();
    summaryController.add(const Piece('summary text'));
    summaryController.add(const Finished(FinishReason.eog));
    await summaryController.close();
    await pending;

    expect(engine.cancelled, isTrue);
    expect(storeAfterDispose, 0);
    expect(chat.snapshot().history.length, histBeforeDispose.length);
    expect(
      (chat.snapshot().history.first as UserTurn).text,
      (histBeforeDispose.first as UserTurn).text,
    );
  });
}

class _ToolCallingEngine implements InferenceEngine {
  int generateCalls = 0;

  @override
  bool get isLoaded => true;

  @override
  Future<void> load(LoadParams params) async {}

  @override
  Future<void> unload() async {}

  @override
  void cancel() {}

  @override
  Stream<GenerationEvent> generate(GenerateRequest request) async* {
    generateCalls++;
    yield const Piece(
      '<tool_call>\n{"name":"get_time","arguments":{}}\n</tool_call>',
    );
    yield const Finished(FinishReason.eog);
  }
}

class _AsyncToolRuntime implements ToolRuntime {
  _AsyncToolRuntime(this._run);

  final Future<ToolOutcome> Function(ToolCall call) _run;

  @override
  Future<ToolOutcome> run(ToolCall call) => _run(call);
}

class _CompactingEngine implements InferenceEngine {
  _CompactingEngine(this._summaryStarted, this._summaryController);

  final Completer<void> _summaryStarted;
  final StreamController<GenerationEvent> _summaryController;
  bool cancelled = false;

  @override
  bool get isLoaded => true;

  @override
  Future<void> load(LoadParams params) async {}

  @override
  Future<void> unload() async {}

  @override
  void cancel() {
    cancelled = true;
  }

  @override
  Stream<GenerationEvent> generate(GenerateRequest request) {
    if (!_summaryStarted.isCompleted) _summaryStarted.complete();
    return _summaryController.stream;
  }
}

class _CancellableEngine implements InferenceEngine {
  _CancellableEngine(this._events);

  final StreamController<GenerationEvent> _events;
  bool cancelled = false;

  @override
  bool get isLoaded => true;

  @override
  Future<void> load(LoadParams params) async {}

  @override
  Future<void> unload() async {}

  @override
  Stream<GenerationEvent> generate(GenerateRequest request) => _events.stream;

  @override
  void cancel() {
    cancelled = true;
    if (!_events.isClosed) {
      _events.add(const Finished(FinishReason.cancelled));
      _events.close();
    }
  }
}
