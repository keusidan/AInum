import 'package:flutter/material.dart';

import '../services/app_controller.dart';
import 'history_drawer.dart' show DarkModeRow, VersionLine;
import 'settings_pages.dart' show SettingsPageDef, settingsPages;
import 'shell_parts.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// 設定 on a phone: a sheet from below with the dark-mode switch and the seven pages as rows (the name, a line
/// about what is in it, a chevron). A row goes to that page of the settings screen, which is the same screen a
/// wide window opens straight from 設定.
Future<void> showSettingsSheet(BuildContext context, AppController app) {
  return showModalBottomSheet<void>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    builder: (sheetContext) => SettingsSheet(
      app: app,
      onClose: () => Navigator.of(sheetContext).pop(),
      onOpen: (page) {
        Navigator.of(sheetContext).pop();
        app.openSettings(page.section);
      },
    ),
  );
}

class SettingsSheet extends StatelessWidget {
  const SettingsSheet({super.key, required this.app, required this.onClose, required this.onOpen});

  final AppController app;
  final VoidCallback onClose;
  final void Function(SettingsPageDef page) onOpen;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return SingleChildScrollView(
      key: const ValueKey('settings-sheet'),
      padding: EdgeInsets.fromLTRB(18, 18, 18, sheetBottomPadding(context) + 12),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, mainAxisSize: MainAxisSize.min, children: [
        Padding(
          padding: const EdgeInsets.only(bottom: 6),
          child: Row(children: [
            Expanded(child: Text('設定', style: ts(context, 18, weight: FontWeight.w800, color: c.accent))),
            ChromeButton(label: '閉じる', onTap: onClose),
          ]),
        ),
        Container(
          decoration: BoxDecoration(border: Border(bottom: BorderSide(color: c.divider))),
          child: DarkModeRow(app: app, minHeight: 56, padding: EdgeInsets.zero),
        ),
        for (final page in settingsPages)
          Container(
            decoration: BoxDecoration(border: Border(bottom: BorderSide(color: c.divider))),
            child: InkWell(
              key: ValueKey('settings-sheet-${page.id}'),
              onTap: () => onOpen(page),
              child: ConstrainedBox(
                constraints: const BoxConstraints(minHeight: 60),
                child: Padding(
                  padding: const EdgeInsets.symmetric(vertical: 8),
                  child: Row(children: [
                    Expanded(
                      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                        Text(page.title, style: ts(context, 15, weight: FontWeight.w600)),
                        const SizedBox(height: 2),
                        Text(page.hint, style: ts(context, 12, color: c.faint, height: 1.4)),
                      ]),
                    ),
                    const SizedBox(width: 12),
                    ArceIcon(ArceSvg.chevronRight, size: 16, color: c.muted),
                  ]),
                ),
              ),
            ),
          ),
        Padding(padding: const EdgeInsets.only(top: 14), child: VersionLine(app: app)),
      ]),
    );
  }
}
