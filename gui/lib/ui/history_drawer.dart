import 'package:flutter/material.dart';

import '../services/app_controller.dart';
import 'history_panel.dart';
import 'shell_parts.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// The history, which comes in from the left over a dimmed page below [sidebarBreakpoint]: the close button (the
/// menu icon turned upright, where the menu button of the header is) and the title 履歴, 新しい会話, the search
/// field and the conversations, and at the bottom すべて表示, the dark-mode switch (on a desktop; a phone has it in its
/// settings sheet) and the version. The pages of the menu bar are not repeated here. From [sidebarBreakpoint] the
/// same content is [HistorySidebar].
class HistoryDrawer extends StatelessWidget {
  const HistoryDrawer({super.key, required this.app});

  final AppController app;

  /// The width of the drawer (a narrower screen shows it a little narrower than the screen).
  static const width = 340.0;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final screen = MediaQuery.sizeOf(context).width;
    return Drawer(
      key: const ValueKey('history-drawer'),
      width: width < screen ? width : screen * .92,
      child: DecoratedBox(
        decoration: BoxDecoration(border: Border(right: BorderSide(color: c.line))),
        child: SafeArea(child: _HistoryContent(app: app, onClose: () => Scaffold.of(context).closeDrawer())),
      ),
    );
  }
}

/// The history kept open at the left of a wide screen: the drawer's content without the close button.
class HistorySidebar extends StatelessWidget {
  const HistorySidebar({super.key, required this.app});

  final AppController app;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return SizedBox(
      key: const ValueKey('history-sidebar'),
      width: sidebarWidth,
      height: double.infinity,
      child: DecoratedBox(
        decoration: BoxDecoration(color: c.sheet, border: Border(right: BorderSide(color: c.line))),
        child: SafeArea(right: false, child: _HistoryContent(app: app)),
      ),
    );
  }
}

class _HistoryContent extends StatelessWidget {
  const _HistoryContent({required this.app, this.onClose});

  final AppController app;

  /// Closes the drawer; null in the sidebar, which stays.
  final VoidCallback? onClose;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final phone = context.isPhone;
    void close() => onClose?.call();
    void go(AppPage page) {
      close();
      app.goTo(page);
    }

    return Column(children: [
      Container(
        // with the close button, the top lines up with the header below, so the button is where the menu button was
        padding: onClose == null ? const EdgeInsets.fromLTRB(16, 14, 16, 12) : EdgeInsets.fromLTRB(menuButtonLeft(context), 10, 16, 10),
        decoration: BoxDecoration(border: Border(bottom: BorderSide(color: c.divider))),
        child: Row(children: [
          if (onClose != null) ...[
            Semantics(
              button: true,
              label: '閉じる',
              excludeSemantics: true,
              child: RotatedBox(
                quarterTurns: 1,
                child: IconTap(key: const ValueKey('drawer-close'), svg: ArceSvg.menu, size: 22, color: c.ink, tooltip: '閉じる', onTap: close),
              ),
            ),
            SizedBox(width: phone ? 4 : 6),
          ],
          Expanded(child: Text('履歴', style: ts(context, 18, weight: FontWeight.w800, color: c.accent))),
        ]),
      ),
      Padding(
        padding: const EdgeInsets.fromLTRB(16, 14, 16, 10),
        child: SizedBox(
          width: double.infinity,
          child: PrimaryChromeButton(
            label: '新しい会話',
            onTap: () {
              close();
              app.newConversation();
            },
          ),
        ),
      ),
      Expanded(child: HistoryPanel(app: app, withClear: true, onOpen: onClose)),
      ConstrainedBox(
        // a large text must not push the list out: the bottom scrolls when it is taller than this
        constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * .42),
        child: _Footer(app: app, phone: phone, onGo: go),
      ),
    ]);
  }
}

class _Footer extends StatelessWidget {
  const _Footer({required this.app, required this.phone, required this.onGo});

  final AppController app;
  final bool phone;
  final void Function(AppPage page) onGo;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return DecoratedBox(
      decoration: BoxDecoration(border: Border(top: BorderSide(color: c.divider))),
      child: SingleChildScrollView(
        child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          _Link(key: const ValueKey('drawer-all'), label: 'すべて表示', small: true, onTap: () => onGo(AppPage.history)),
          if (!phone) DarkModeRow(app: app),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 6, 16, 14),
            child: VersionLine(app: app),
          ),
        ]),
      ),
    );
  }
}

class _Link extends StatelessWidget {
  const _Link({super.key, required this.label, required this.onTap, this.small = false});

  final String label;
  final VoidCallback onTap;
  final bool small;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return InkWell(
      onTap: onTap,
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 48),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
          child: Row(children: [
            Expanded(child: Text(label, style: ts(context, small ? 13 : 14, color: small ? c.muted : c.ink, weight: small ? FontWeight.w400 : FontWeight.w600))),
            ArceIcon(ArceSvg.chevronRight, size: 15, color: c.muted),
          ]),
        ),
      ),
    );
  }
}

/// 設定 → ダークモード: one switch, in the drawer (desktop) and the settings sheet (phone).
class DarkModeRow extends StatelessWidget {
  const DarkModeRow({super.key, required this.app, this.minHeight = 48, this.padding = const EdgeInsets.symmetric(horizontal: 16)});

  final AppController app;
  final double minHeight;
  final EdgeInsetsGeometry padding;

  @override
  Widget build(BuildContext context) {
    final dark = context.isDark;
    // one node for the screen reader: the row's name on the switch itself (the text beside it is not read twice)
    return MergeSemantics(
      child: ConstrainedBox(
        constraints: BoxConstraints(minHeight: minHeight),
        child: Padding(
          padding: padding,
          child: Row(children: [
            Expanded(child: ExcludeSemantics(child: Text('ダークモード', style: ts(context, 15, weight: FontWeight.w600)))),
            ArceSwitch(
              key: const ValueKey('dark-mode-switch'),
              label: 'ダークモード',
              value: dark,
              onChanged: (v) => app.settings.update((s) => s.copyWith(theme: v ? ThemeMode.dark : ThemeMode.light)),
            ),
          ]),
        ),
      ),
    );
  }
}

/// `AInum v1.2.3`, the version that is running.
class VersionLine extends StatelessWidget {
  const VersionLine({super.key, required this.app});

  final AppController app;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
        listenable: app.updates,
        builder: (context, _) => Text('AInum v${app.updates.currentVersion ?? '—'}', key: const ValueKey('version-line'), style: ts(context, 12, color: context.c.faint)),
      );
}
