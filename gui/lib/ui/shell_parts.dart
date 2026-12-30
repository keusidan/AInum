import 'package:flutter/material.dart';

import 'theme.dart';

/// The product's wordmark as the header shows it: the X mark and "AInum" from `brand/ainum-logo.png`. The black
/// theme uses a copy whose dark letters are made light (`ainum-logo-dark.png`), so they stay readable on black.
/// [size] is the height of the letters' line; the picture is a little taller than that.
class AinumLogo extends StatelessWidget {
  const AinumLogo({super.key, this.size = 20});

  final double size;

  /// Width / height of the pictures (553 x 144).
  static const aspect = 553 / 144;

  static const lightAsset = 'assets/brand/ainum-logo.png';
  static const darkAsset = 'assets/brand/ainum-logo-dark.png';

  @override
  Widget build(BuildContext context) {
    final height = size * 1.3;
    return Semantics(
      label: 'AInum',
      excludeSemantics: true,
      child: Image.asset(
        context.isDark ? darkAsset : lightAsset,
        key: const ValueKey('ainum-logo'),
        height: height,
        width: height * aspect,
        fit: BoxFit.contain,
        filterQuality: FilterQuality.medium,
      ),
    );
  }
}

/// A text button with a 1 px border: 履歴, 消去, 設定, 閉じる. [height] is its least height (38 on a desktop,
/// [touchTarget] on a phone); it grows with the text.
class ChromeButton extends StatelessWidget {
  const ChromeButton({super.key, required this.label, required this.onTap, this.height, this.color});

  final String label;
  final VoidCallback? onTap;
  final double? height;
  final Color? color;

  /// The least height of a button of the header and the sheets on this screen.
  static double heightFor(BuildContext context) => context.isPhone ? touchTarget : 38;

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
            constraints: BoxConstraints(minHeight: height ?? heightFor(context), minWidth: context.isPhone ? touchTarget : 44),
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
          constraints: BoxConstraints(minHeight: context.touch(44)),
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

/// How far the header's menu button is from the left of the page column.
double menuButtonInset(BuildContext context) => context.isPhone ? 6 : 10;

/// How far the header's menu button is from the left of the screen, for the history drawer's close button to sit
/// on it: the column is centred from [columnBreakpoint] (its border is drawn over it, not around it).
double menuButtonLeft(BuildContext context) {
  final width = MediaQuery.sizeOf(context).width;
  final column = width >= columnBreakpoint ? (width - columnMaxWidth) / 2 : 0.0;
  return column + menuButtonInset(context);
}
