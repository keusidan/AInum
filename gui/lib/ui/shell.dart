import 'package:flutter/material.dart';

import '../services/app_controller.dart';
import '../services/host.dart';
import 'app_scope.dart';
import 'artifacts_page.dart';
import 'chat_page.dart';
import 'history_drawer.dart';
import 'history_page.dart';
import 'models_page.dart';
import 'provider_widgets.dart' show pickAnyModel, pickChatModel;
import 'settings_page.dart';
import 'settings_sheet.dart';
import 'shell_parts.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'update_widgets.dart';
import 'widgets.dart';

/// The one shell of the app: a single centred column (the header on top, a page in the middle, the menu bar with
/// four icons at the bottom) with the history in a drawer that the menu button at the top left opens; from
/// [sidebarBreakpoint] the history stays open as a sidebar at the left and there is no menu button.
class AppShell extends StatelessWidget {
  const AppShell({super.key});

  @override
  Widget build(BuildContext context) {
    final app = ArceScope.of(context);
    final wide = MediaQuery.sizeOf(context).width >= sidebarBreakpoint;
    return Scaffold(
      resizeToAvoidBottomInset: true,
      drawer: wide ? null : HistoryDrawer(app: app),
      body: Stack(children: [
        ListenableBuilder(
          listenable: app,
          builder: (context, _) => _Frame(app: app),
        ),
        Positioned(left: 0, right: 0, bottom: 118, child: _Toast(app: app)),
      ]),
    );
  }
}

Widget _pageBody(AppController app) => switch (app.page) {
      AppPage.chat => const ChatPage(),
      AppPage.models => const ModelsPage(),
      AppPage.artifacts => const ArtifactsPage(),
      AppPage.settings => const SettingsPage(),
      AppPage.history => const HistoryPage(),
    };

/// The column: 820 wide with a line at each side from 900 dp of width, the whole width below it; from 1200 dp the
/// history sidebar is at the left and the column is centred in the rest.
class _Frame extends StatelessWidget {
  const _Frame({required this.app});
  final AppController app;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final dark = context.isDark;
    final width = MediaQuery.sizeOf(context).width;
    final centred = width >= columnBreakpoint;
    final wide = width >= sidebarBreakpoint;
    final column = DecoratedBox(
      decoration: BoxDecoration(
        gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [dark ? const Color(0xFF060606) : c.surface, c.bg]),
        border: centred ? Border(left: BorderSide(color: c.line), right: BorderSide(color: c.line)) : null,
      ),
      child: SafeArea(
        child: Column(children: [
          _Header(app: app),
          UpdateBanner(onOpen: () => app.openSettings(SettingsSection.update)),
          InterruptedBanner(app: app),
          Expanded(child: _pageBody(app)),
          BottomNavBar(app: app),
        ]),
      ),
    );
    return Stack(children: [
      Positioned.fill(child: DecoratedBox(decoration: BoxDecoration(color: c.bg))),
      if (dark && centred) ...const [
        Positioned.fill(child: DecoratedBox(decoration: BoxDecoration(gradient: RadialGradient(center: Alignment(-.8, -1.25), radius: .9, colors: [Color(0xFF1A1A1A), Color(0x001A1A1A)], stops: [0, .6])))),
        Positioned.fill(child: DecoratedBox(decoration: BoxDecoration(gradient: RadialGradient(center: Alignment(.9, 1.3), radius: .8, colors: [Color(0xFF101010), Color(0x00101010)], stops: [0, .6])))),
      ],
      Row(children: [
        if (wide) HistorySidebar(app: app),
        Expanded(child: Center(child: SizedBox(key: const ValueKey('shell-column'), width: centred ? columnMaxWidth : double.infinity, height: double.infinity, child: column))),
      ]),
    ]);
  }
}

/// The top of every page: the menu button (the history drawer), the name and who answers. 消去 is on the rows of
/// the history in the drawer. The pages themselves are in the menu bar at the bottom.
class _Header extends StatelessWidget {
  const _Header({required this.app});
  final AppController app;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final phone = context.isPhone;
    final wide = MediaQuery.sizeOf(context).width >= sidebarBreakpoint;
    return ListenableBuilder(
      listenable: Listenable.merge([app, app.chat]),
      builder: (context, _) {
        final menu = Builder(
          builder: (context) => Semantics(
            button: true,
            label: 'メニュー（会話履歴）',
            excludeSemantics: true,
            child: IconTap(
              key: const ValueKey('header-menu'),
              svg: ArceSvg.menu,
              size: 22,
              color: c.ink,
              tooltip: 'メニュー（会話履歴）',
              onTap: () => Scaffold.of(context).openDrawer(),
            ),
          ),
        );
        // a phone with a large text: the status goes to a line of its own
        final stacked = phone && context.textScale > 1.15;
        final padding = EdgeInsets.fromLTRB(menuButtonInset(context), 10, phone ? 12 : 16, 10);
        final Widget content;
        if (stacked) {
          content = Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            Row(crossAxisAlignment: CrossAxisAlignment.center, children: [
              menu,
              const SizedBox(width: 4),
              const AinumLogo(),
            ]),
            Padding(padding: const EdgeInsets.only(left: 10), child: EnginePill(app: app)),
          ]);
        } else {
          content = Row(crossAxisAlignment: CrossAxisAlignment.center, children: [
            if (!wide) ...[menu, SizedBox(width: phone ? 4 : 6)],
            const AinumLogo(),
            SizedBox(width: phone ? 10 : 12),
            Expanded(child: EnginePill(app: app)),
          ]);
        }
        return Container(
          padding: padding,
          decoration: BoxDecoration(color: c.sheet.withValues(alpha: .88), border: Border(bottom: BorderSide(color: c.divider))),
          child: content,
        );
      },
    );
  }
}

/// The menu bar at the bottom of every page: チャット, モデル, 生成物 and 設定, each an icon over its name. The
/// page on the screen is marked by a lit icon on a soft pill. On a phone 設定 opens the settings sheet.
class BottomNavBar extends StatelessWidget {
  const BottomNavBar({super.key, required this.app});
  final AppController app;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final phone = context.isPhone;
    Widget item(String key, AppPage page, String label, String svg, VoidCallback onTap) {
      final active = app.page == page;
      return Expanded(
        child: Semantics(
          button: true,
          selected: active,
          label: label,
          excludeSemantics: true,
          child: InkWell(
            key: ValueKey(key),
            onTap: onTap,
            borderRadius: BorderRadius.circular(ArceColors.radius),
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 54),
              child: Column(mainAxisSize: MainAxisSize.min, mainAxisAlignment: MainAxisAlignment.center, children: [
                AnimatedContainer(
                  duration: const Duration(milliseconds: 160),
                  width: 46,
                  height: 26,
                  decoration: BoxDecoration(
                    color: active ? c.selected : Colors.transparent,
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(color: active ? c.controlBorder : Colors.transparent),
                  ),
                  alignment: Alignment.center,
                  child: ArceIcon(svg, size: 19, color: active ? c.ink : c.faint),
                ),
                const SizedBox(height: 3),
                Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: ts(context, 11, weight: active ? FontWeight.w800 : FontWeight.w600, color: active ? c.ink : c.muted),
                ),
              ]),
            ),
          ),
        ),
      );
    }

    return Container(
      key: const ValueKey('bottom-nav'),
      decoration: BoxDecoration(color: c.sheet.withValues(alpha: .94), border: Border(top: BorderSide(color: c.divider))),
      padding: const EdgeInsets.fromLTRB(6, 4, 6, 4),
      child: Row(children: [
        item('nav-chat', AppPage.chat, 'チャット', ArceSvg.chat, () => app.goTo(AppPage.chat)),
        if (!Host.web) item('nav-models', AppPage.models, 'モデル', ArceSvg.cube, () => app.goTo(AppPage.models)),
        item('nav-artifacts', AppPage.artifacts, '生成物', ArceSvg.gridNav, () => app.goTo(AppPage.artifacts)),
        item('nav-settings', AppPage.settings, '設定', ArceSvg.settings,
            () => phone ? showSettingsSheet(context, app) : app.goTo(AppPage.settings)),
      ]),
    );
  }
}

/// Who answers: a dot (green when the model is ready, grey when it is not, red after an error) and
/// `provider · model`. A tap chooses the model: of this conversation on the chat page, the app's elsewhere.
class EnginePill extends StatelessWidget {
  const EnginePill({super.key, required this.app});
  final AppController app;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final phone = context.isPhone;
    return ListenableBuilder(
      listenable: Listenable.merge([app, app.chat, app.models, app.providers]),
      builder: (context, _) {
        final onChat = app.page == AppPage.chat;
        final chatRef = onChat ? app.currentModelRef : null;
        final bool loaded;
        final String label;
        if (chatRef != null) {
          loaded = app.currentChatModelLoaded;
          label = app.modelLabelFor(chatRef);
        } else {
          // an online model answering means the device model is not what the user is waiting for
          final online = app.providers.active != null;
          loaded = online || app.models.isLoaded;
          label = online ? app.modelLabelFor(null) : (app.models.isLoaded ? app.localModelLabel : (Host.web ? 'モデル未設定' : 'ローカルモデル未接続'));
        }
        final failed = onChat && app.chat.state.error != null;
        final dot = failed ? c.red : (loaded ? c.green : c.faint);
        return Semantics(
          button: true,
          label: 'モデル: $label',
          excludeSemantics: true,
          child: Tooltip(
            message: app.engineLabel,
            child: InkWell(
              borderRadius: BorderRadius.circular(ArceColors.radius),
              // on the chat page this picks the conversation's own model; elsewhere it picks the app's default
              onTap: () => app.providers.providers.isEmpty
                  ? app.goTo(AppPage.models)
                  : (onChat ? pickChatModel(context, app) : pickAnyModel(context, app)),
              child: ConstrainedBox(
                constraints: BoxConstraints(minHeight: phone ? touchTarget : 38),
                child: Row(children: [
                  Container(key: const ValueKey('status-dot'), width: 8, height: 8, decoration: BoxDecoration(color: dot, shape: BoxShape.circle)),
                  SizedBox(width: phone ? 6 : 8),
                  Flexible(child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: ts(context, 12, color: c.muted))),
                ]),
              ),
            ),
          ),
        );
      },
    );
  }
}

/// Offered when the last session ended in the middle of a reply (spec §25.1).
class InterruptedBanner extends StatelessWidget {
  const InterruptedBanner({super.key, required this.app});
  final AppController app;

  @override
  Widget build(BuildContext context) {
    final item = app.interrupted;
    if (item == null) return const SizedBox.shrink();
    final c = context.c;
    return Container(
      width: double.infinity,
      decoration: BoxDecoration(color: c.sheet, border: Border(bottom: BorderSide(color: c.divider))),
      padding: const EdgeInsets.fromLTRB(14, 10, 14, 10),
      child: Wrap(spacing: 8, runSpacing: 8, crossAxisAlignment: WrapCrossAlignment.center, children: [
        Text('前回の返信が途中で止まりました：「${item.title}」', style: ts(context, 13, weight: FontWeight.w700, color: c.amber)),
        SoftButton(label: '続きから', onTap: () => app.resolveInterrupted('resume')),
        SoftButton(label: '最初から', onTap: () => app.resolveInterrupted('regenerate')),
        SoftButton(label: '破棄', onTap: () => app.resolveInterrupted('discard')),
      ]),
    );
  }
}

class _Toast extends StatelessWidget {
  const _Toast({required this.app});
  final AppController app;

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<String?>(
        valueListenable: app.toast,
        builder: (context, text, _) => IgnorePointer(
          child: AnimatedSlide(
            duration: const Duration(milliseconds: 200),
            offset: text == null ? const Offset(0, .4) : Offset.zero,
            child: AnimatedOpacity(
              duration: const Duration(milliseconds: 200),
              opacity: text == null ? 0 : 1,
              child: Center(
                child: Container(
                  padding: const EdgeInsets.symmetric(horizontal: 13, vertical: 9),
                  decoration: BoxDecoration(
                    color: const Color(0xFF20222A),
                    borderRadius: BorderRadius.circular(ArceColors.cardRadius),
                    boxShadow: const [BoxShadow(color: Color(0x42000000), blurRadius: 30, offset: Offset(0, 10))],
                  ),
                  child: Text(text ?? '', style: ts(context, 12, color: Colors.white)),
                ),
              ),
            ),
          ),
        ),
      );
}
