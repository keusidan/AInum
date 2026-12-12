import 'package:flutter/material.dart';

import '../services/app_controller.dart';
import 'theme.dart';

/// The serif faces the product name is written in (the system's own serif when none of them is installed).
const _serifFamily = 'Noto Serif JP';
const _serifFallback = ['Noto Serif JP', 'Noto Serif CJK JP', 'Hiragino Mincho ProN', 'Yu Mincho', 'serif'];

/// The name of the product as the header writes it: `AI` in the text colour, `num` in the accent colour.
class AinumLogo extends StatelessWidget {
  const AinumLogo({super.key, this.size = 20});

  final double size;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final base = TextStyle(
      fontFamily: _serifFamily,
      fontFamilyFallback: _serifFallback,
      fontSize: size,
      fontWeight: FontWeight.w800,
      letterSpacing: size * .01,
      height: 1.2,
    );
    return Semantics(
      label: 'AInum',
      excludeSemantics: true,
      child: Text.rich(
        TextSpan(children: [
          TextSpan(text: 'AI', style: base.copyWith(color: c.ink)),
          TextSpan(text: 'num', style: base.copyWith(color: c.accent)),
        ]),
        maxLines: 1,
        softWrap: false,
      ),
    );
  }
}

/// A text button with a 1 px border: 履歴, 消去, 設定, 閉じる. [height] is its least height (38 on a desktop,
/// 44 on a phone); it grows with the text.
class ChromeButton extends StatelessWidget {
  const ChromeButton({super.key, required this.label, required this.onTap, this.height, this.color});

  final String label;
  final VoidCallback? onTap;
  final double? height;
  final Color? color;

  /// The least height of a button of the header and the sheets on this screen.
  static double heightFor(BuildContext context) => context.isPhone ? 44 : 38;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final enabled = onTap != null;
    return Opacity(
      opacity: enabled ? 1 : .45,
      child: Material(
        color: c.control,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(ArceColors.radius), side: BorderSide(color: c.controlBorder)),
        child: InkWell(
          borderRadius: BorderRadius.circular(ArceColors.radius),
          onTap: onTap,
          child: ConstrainedBox(
            constraints: BoxConstraints(minHeight: height ?? heightFor(context), minWidth: 44),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
              child: Center(
                widthFactor: 1,
                child: Text(label, maxLines: 1, softWrap: false, style: ts(context, 13, weight: FontWeight.w700, color: color ?? c.ink)),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The main button of a sheet: the light fill with black text (新しい会話).
class PrimaryChromeButton extends StatelessWidget {
  const PrimaryChromeButton({super.key, required this.label, required this.onTap});

  final String label;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Material(
      color: context.isDark ? c.ink : c.nav,
      borderRadius: BorderRadius.circular(ArceColors.radius),
      child: InkWell(
        borderRadius: BorderRadius.circular(ArceColors.radius),
        onTap: onTap,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Center(
            child: Text(label, style: ts(context, 14, weight: FontWeight.w800, color: context.isDark ? Colors.black : Colors.white)),
          ),
        ),
      ),
    );
  }
}

/// Asks before a conversation is deleted: the one on the screen (消去 of the header) or one of the history list.
/// True when the user said yes (the caller deletes it). [title] is shown so it is clear which one it is.
Future<bool> confirmClearConversation(BuildContext context, {required String title}) async {
  final ok = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('この会話を消去しますか？'),
      content: Text('「${title.length > 40 ? '${title.substring(0, 40)}…' : title}」を、保存した内容ごと消去します。元に戻せません。'),
      actions: [
        TextButton(onPressed: () => Navigator.of(context).pop(false), child: const Text('やめる')),
        TextButton(key: const ValueKey('confirm-clear'), onPressed: () => Navigator.of(context).pop(true), child: const Text('消去')),
      ],
    ),
  );
  return ok == true;
}

/// 消去 of the header: after the user agrees, the conversation on the screen is deleted.
Future<void> clearCurrentConversation(BuildContext context, AppController app) async {
  if (!app.hasConversationToClear) return;
  final title = app.currentTitle;
  if (!await confirmClearConversation(context, title: title)) return;
  await app.clearCurrentConversation();
}
