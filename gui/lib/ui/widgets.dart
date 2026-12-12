import 'package:flutter/material.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../core/safe_url.dart';
import 'svg_icons.dart';
import 'theme.dart';

/// An SVG icon recolored to [color] (defaults to the surrounding text color).
class ArceIcon extends StatelessWidget {
  const ArceIcon(this.svg, {super.key, this.size = 20, this.color});

  final String svg;
  final double size;
  final Color? color;

  @override
  Widget build(BuildContext context) {
    final tint = color ?? DefaultTextStyle.of(context).style.color ?? context.c.ink;
    return SvgPicture.string(
      svg,
      width: size,
      height: size,
      colorFilter: ColorFilter.mode(tint, BlendMode.srcIn),
    );
  }
}

/// The AInum mark (assets/brand/ainum-mark.png), [size] tall; it keeps its own proportions (narrow and tall).
class AinumMark extends StatelessWidget {
  const AinumMark({super.key, this.size = 32});
  final double size;

  static const asset = 'assets/brand/ainum-mark.png';

  @override
  Widget build(BuildContext context) => Image.asset(
        asset,
        height: size,
        fit: BoxFit.contain,
        filterQuality: FilterQuality.medium,
        semanticLabel: 'AInum',
        // the mark is only decoration: without the file the name next to it still says what this is
        errorBuilder: (_, _, _) => SizedBox(height: size),
      );
}

class BrandMark extends StatelessWidget {
  const BrandMark({super.key, this.size = 34});
  final double size;

  @override
  Widget build(BuildContext context) => Container(
        width: size,
        height: size,
        decoration: BoxDecoration(color: context.c.nav, borderRadius: BorderRadius.circular(ArceColors.cardRadius), border: Border.all(color: context.c.line)),
        alignment: Alignment.center,
        child: AinumMark(size: size * .7),
      );
}

class IconTap extends StatelessWidget {
  const IconTap({super.key, required this.svg, required this.onTap, this.tooltip, this.size = 20, this.color});

  final String svg;
  final VoidCallback? onTap;
  final String? tooltip;
  final double size;
  final Color? color;

  @override
  Widget build(BuildContext context) {
    final button = InkResponse(
      onTap: onTap,
      radius: 20,
      borderRadius: BorderRadius.circular(ArceColors.radius),
      child: SizedBox(
        width: context.touch(40),
        height: context.touch(40),
        child: Center(child: ArceIcon(svg, size: size, color: color ?? context.c.muted)),
      ),
    );
    return tooltip == null ? button : Tooltip(message: tooltip!, child: button);
  }
}

class ArceCard extends StatelessWidget {
  const ArceCard({
    super.key,
    required this.child,
    this.padding = const EdgeInsets.all(14),
    this.margin = const EdgeInsets.only(bottom: 11),
    this.color,
    this.borderColor,
    this.radius = ArceColors.cardRadius,
  });

  final Widget child;
  final EdgeInsetsGeometry padding;
  final EdgeInsetsGeometry margin;
  final Color? color;
  final Color? borderColor;
  final double radius;

  @override
  Widget build(BuildContext context) => Container(
        margin: margin,
        padding: padding,
        decoration: BoxDecoration(
          color: color ?? context.c.surface,
          borderRadius: BorderRadius.circular(radius),
          border: Border.all(color: borderColor ?? context.c.line),
        ),
        child: child,
      );
}

class StatusLabel extends StatelessWidget {
  const StatusLabel(this.text, {super.key, this.color, this.background});
  final String text;
  final Color? color;
  final Color? background;

  @override
  Widget build(BuildContext context) => Container(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
        decoration: BoxDecoration(color: background ?? context.c.surface2, borderRadius: BorderRadius.circular(ArceColors.radius)),
        child: Text(text, style: ts(context, 9, weight: FontWeight.w700, color: color ?? context.c.muted)),
      );
}

class SoftButton extends StatelessWidget {
  const SoftButton({super.key, required this.label, this.svg, required this.onTap, this.height = 36});
  final String label;
  final String? svg;
  final VoidCallback? onTap;
  final double height;

  @override
  Widget build(BuildContext context) => _ButtonShell(
        onTap: onTap,
        height: height,
        background: context.c.surface,
        border: context.c.line,
        foreground: context.c.ink,
        label: label,
        svg: svg,
      );
}

class PrimaryButton extends StatelessWidget {
  const PrimaryButton({super.key, required this.label, this.svg, required this.onTap, this.height = 36});
  final String label;
  final String? svg;
  final VoidCallback? onTap;
  final double height;

  @override
  Widget build(BuildContext context) => _ButtonShell(
        onTap: onTap,
        height: height,
        background: context.c.accent,
        foreground: context.c.onAccent,
        label: label,
        svg: svg,
      );
}

class _ButtonShell extends StatelessWidget {
  const _ButtonShell({
    required this.onTap,
    required this.height,
    required this.background,
    required this.foreground,
    required this.label,
    this.border,
    this.svg,
  });

  final VoidCallback? onTap;
  final double height;
  final Color background;
  final Color foreground;
  final Color? border;
  final String label;
  final String? svg;

  @override
  Widget build(BuildContext context) {
    final enabled = onTap != null;
    return Opacity(
      opacity: enabled ? 1 : .45,
      child: Material(
        color: background,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(ArceColors.radius),
          side: border == null ? BorderSide.none : BorderSide(color: border!),
        ),
        child: InkWell(
          borderRadius: BorderRadius.circular(ArceColors.radius),
          onTap: onTap,
          child: Container(
            height: context.touch(height),
            padding: const EdgeInsets.symmetric(horizontal: 12),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                if (svg != null) ...[ArceIcon(svg!, size: 15, color: foreground), const SizedBox(width: 6)],
                Flexible(
                  child: Text(label, style: ts(context, 10.5, weight: FontWeight.w700, color: foreground), maxLines: 1, overflow: TextOverflow.ellipsis),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// The compact on/off switch of the interface (38x22). On is a green gradient; the knob is square-ish.
class ArceSwitch extends StatelessWidget {
  const ArceSwitch({super.key, required this.value, required this.onChanged});
  final bool value;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final enabled = onChanged != null;
    return Semantics(
      toggled: value,
      child: Opacity(
        opacity: enabled ? 1 : .5,
        // a 48 dp tap area around the 38x22 track (the touch target of a phone)
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: enabled ? () => onChanged!(!value) : null,
          child: SizedBox(
            height: context.touch(40),
            width: 48,
            child: Center(
              child: AnimatedContainer(
                duration: const Duration(milliseconds: 180),
                width: 38,
                height: 22,
                padding: const EdgeInsets.all(3),
                alignment: value ? Alignment.centerRight : Alignment.centerLeft,
                decoration: BoxDecoration(
                  gradient: value ? LinearGradient(colors: [c.green, Color.lerp(c.green, Colors.black, .22)!]) : null,
                  color: value ? null : c.surface3,
                  borderRadius: BorderRadius.circular(ArceColors.radius * 3),
                  border: Border.all(color: value ? c.green : c.line),
                ),
                child: Container(
                  width: 14,
                  height: 14,
                  decoration: BoxDecoration(
                    color: value ? Colors.black : c.muted,
                    borderRadius: BorderRadius.circular(ArceColors.radius * 2),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The (i) next to a title: a tap (or the pointer resting on it) opens the long explanation. The text of a
/// row that does not fit the one short line goes here, with what the default is.
class InfoButton extends StatelessWidget {
  const InfoButton(this.text, {super.key, this.label = '説明'});

  final String text;

  /// What a screen reader says for the button.
  final String label;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Tooltip(
      richMessage: TextSpan(text: text),
      triggerMode: TooltipTriggerMode.tap,
      showDuration: const Duration(seconds: 12),
      waitDuration: const Duration(milliseconds: 400),
      constraints: const BoxConstraints(maxWidth: 320),
      padding: const EdgeInsets.all(12),
      margin: const EdgeInsets.all(12),
      textStyle: ts(context, 11, height: 1.6),
      decoration: BoxDecoration(
        color: c.surface3,
        borderRadius: BorderRadius.circular(ArceColors.cardRadius),
        border: Border.all(color: c.line),
      ),
      child: Semantics(
        button: true,
        label: label,
        child: SizedBox(
          width: 40,
          height: context.touch(40),
          child: Center(child: ArceIcon(ArceSvg.info, size: 15, color: c.muted)),
        ),
      ),
    );
  }
}

/// One row of the settings: the title (at most 12 Japanese characters), an optional one-line note, the value
/// or switch on the right. What does not fit goes in [info] (the (i)). A row that differs from its default shows
/// a dot, and [onReset] puts it back.
class SettingRow extends StatelessWidget {
  const SettingRow({
    super.key,
    required this.title,
    this.subtitle = '',
    required this.trailing,
    this.last = false,
    this.info,
    this.modified = false,
    this.onReset,
    this.dynamicNote = false,
  });

  final String title;

  /// One line, at most 28 characters, no period. Empty for most rows.
  final String subtitle;
  final Widget trailing;
  final bool last;

  /// The long explanation (the (i) popover). A "default: x" line belongs at its end.
  final String? info;

  /// Whether the value is not the default: a dot before the title and, with [onReset], a reset button.
  final bool modified;
  final VoidCallback? onReset;

  /// The note shows a state the app writes (a size, a progress, a reason), so it is not held to the 28 characters.
  final bool dynamicNote;

  /// Above this text size the control is put under the text, not beside it: a switch, a button or a value
  /// does not shrink with the text, and beside a title that is two or three lines long it left no room.
  static const stackAbove = 1.15;

  /// The shortest a title is allowed to be when it is long: the lint of `settings_copy_test.dart` reads these.
  static const maxTitleChars = 12;
  static const maxNoteChars = 28;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final stacked = MediaQuery.textScalerOf(context).scale(10) / 10 > stackAbove;
    final text = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            if (modified) ...[
              Semantics(label: '既定から変更済み', child: Container(key: const ValueKey('modified-dot'), width: 6, height: 6, decoration: BoxDecoration(color: c.accent, shape: BoxShape.circle))),
              const SizedBox(width: 6),
            ],
            Flexible(child: Text(title, style: ts(context, 12, weight: FontWeight.w600, height: 1.35))),
            if (info != null) InfoButton(info!, label: '$titleの説明'),
          ],
        ),
        if (subtitle.isNotEmpty) ...[
          const SizedBox(height: 2),
          Text(subtitle, style: ts(context, 10.5, color: c.muted, height: 1.4)),
        ],
      ],
    );
    final reset = modified && onReset != null
        ? IconTap(key: const ValueKey('row-reset'), svg: ArceSvg.retry, size: 15, tooltip: '既定に戻す', onTap: onReset)
        : null;
    final control = Row(mainAxisSize: MainAxisSize.min, children: [?reset, trailing]);
    return SettingsRowFrame(
      title: title,
      last: last,
      child: stacked
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                text,
                const SizedBox(height: 4),
                // a control that is wider than the row (a long value at a large text size) shrinks to fit
                Align(alignment: Alignment.centerRight, child: FittedBox(fit: BoxFit.scaleDown, alignment: Alignment.centerRight, child: control)),
              ],
            )
          : Row(
              children: [
                Expanded(child: text),
                const SizedBox(width: 8),
                control,
              ],
            ),
    );
  }
}

/// What a row sits in: the 1 dp line under it, the minimum height of a touch target, and the flash that shows
/// a row the search led to.
class SettingsRowFrame extends StatefulWidget {
  const SettingsRowFrame({super.key, required this.title, required this.child, this.last = false});

  final String title;
  final Widget child;
  final bool last;

  @override
  State<SettingsRowFrame> createState() => _SettingsRowFrameState();
}

class _SettingsRowFrameState extends State<SettingsRowFrame> with SingleTickerProviderStateMixin {
  late final AnimationController _flash = AnimationController(vsync: this, duration: const Duration(seconds: 1));
  SettingsFocus? _focus;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final focus = SettingsFocus.maybeOf(context);
    if (focus != _focus) {
      _focus?.removeListener(_check);
      _focus = focus?..addListener(_check);
    }
    WidgetsBinding.instance.addPostFrameCallback((_) => _check());
  }

  @override
  void dispose() {
    _focus?.removeListener(_check);
    _flash.dispose();
    super.dispose();
  }

  void _check() {
    final focus = _focus;
    if (!mounted || focus == null || !focus.matches(context, widget.title)) return;
    focus.consume();
    Scrollable.ensureVisible(context, alignment: .3, duration: const Duration(milliseconds: 250));
    _flash.forward(from: 0);
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return AnimatedBuilder(
      animation: _flash,
      builder: (context, child) {
        // a pulse that fades out within the second: bright at once, then gone
        final glow = _flash.isAnimating ? (1 - _flash.value) : 0.0;
        return Container(
          constraints: const BoxConstraints(minHeight: 48),
          padding: const EdgeInsets.symmetric(vertical: 4, horizontal: 2),
          decoration: BoxDecoration(
            color: Color.lerp(Colors.transparent, c.accentSoft, glow),
            border: Border(
              bottom: widget.last ? BorderSide.none : BorderSide(color: c.line),
              left: glow > 0 ? BorderSide(color: c.accent.withValues(alpha: glow), width: 2) : BorderSide.none,
            ),
          ),
          child: child,
        );
      },
      child: widget.child,
    );
  }
}

/// Where the search sent the person: the group (and the title of the row), so that the row can scroll itself
/// into view and flash. A row that is not built yet (it is in a closed 詳細) is built once its 詳細 opens.
class SettingsFocus extends ChangeNotifier {
  String? section;
  String? title;
  String? disclosure;

  /// A group the screen is asked to scroll to (a link into the settings, not a search for one row).
  String? anchor;

  bool get active => title != null || anchor != null;

  /// Asks for the group [section] to be scrolled into view.
  void scrollTo(String section) {
    anchor = section;
    notifyListeners();
  }

  /// The group took the request (it scrolled to itself).
  void consumeAnchor() => anchor = null;

  void focus({required String section, required String title, String? disclosure}) {
    this.section = section;
    this.title = title;
    this.disclosure = disclosure;
    notifyListeners();
  }

  /// A row that took the focus (it flashed) or a screen that is left.
  void consume() {
    if (title == null) return;
    section = null;
    title = null;
    disclosure = null;
  }

  /// Forgets everything that was asked for (a screen is left).
  void clear() {
    section = null;
    title = null;
    disclosure = null;
    anchor = null;
  }

  bool matches(BuildContext context, String rowTitle) {
    if (title != rowTitle) return false;
    final scope = SettingsSectionScope.maybeOf(context);
    return section == null || scope == null || scope == section;
  }

  static SettingsFocus? maybeOf(BuildContext context) => context.getInheritedWidgetOfExactType<_FocusScope>()?.focus;
}

/// Gives [SettingsFocus] to the rows below it.
class SettingsFocusScope extends StatelessWidget {
  const SettingsFocusScope({super.key, required this.focus, required this.child});

  final SettingsFocus focus;
  final Widget child;

  @override
  Widget build(BuildContext context) => _FocusScope(focus: focus, child: child);
}

class _FocusScope extends InheritedWidget {
  const _FocusScope({required this.focus, required super.child});
  final SettingsFocus focus;

  @override
  bool updateShouldNotify(_FocusScope oldWidget) => focus != oldWidget.focus;
}

/// A group of rows with a name: the rows below tell two rows of one title apart by it, and the group scrolls itself
/// into view when the screen is asked for it ([SettingsFocus.scrollTo]).
class SettingsAnchor extends StatefulWidget {
  const SettingsAnchor({super.key, required this.section, required this.child});

  final String section;
  final Widget child;

  @override
  State<SettingsAnchor> createState() => _SettingsAnchorState();
}

class _SettingsAnchorState extends State<SettingsAnchor> {
  SettingsFocus? _focus;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final focus = SettingsFocus.maybeOf(context);
    if (focus != _focus) {
      _focus?.removeListener(_check);
      _focus = focus?..addListener(_check);
    }
    WidgetsBinding.instance.addPostFrameCallback((_) => _check());
  }

  @override
  void dispose() {
    _focus?.removeListener(_check);
    super.dispose();
  }

  void _check() {
    final focus = _focus;
    if (!mounted || focus == null || focus.anchor != widget.section) return;
    focus.consumeAnchor();
    Scrollable.ensureVisible(context, alignment: 0, duration: const Duration(milliseconds: 250));
  }

  @override
  Widget build(BuildContext context) => SettingsSectionScope(section: widget.section, child: widget.child);
}

/// The anchor (`SettingsSection` name) of the rows below: two rows with the same title in two groups
/// (temperature of the online and of the local model) are told apart by it.
class SettingsSectionScope extends InheritedWidget {
  const SettingsSectionScope({super.key, required this.section, required super.child});
  final String section;

  static String? maybeOf(BuildContext context) => context.getInheritedWidgetOfExactType<SettingsSectionScope>()?.section;

  @override
  bool updateShouldNotify(SettingsSectionScope oldWidget) => section != oldWidget.section;
}

class ValuePill extends StatelessWidget {
  const ValuePill(this.text, {super.key, this.onTap});
  final String text;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Material(
      color: c.surface2,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(ArceColors.radius), side: BorderSide(color: c.line)),
      child: InkWell(
        borderRadius: BorderRadius.circular(ArceColors.radius),
        onTap: onTap,
        child: ConstrainedBox(
          constraints: BoxConstraints(minHeight: context.touch(36), minWidth: 48),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
            child: Center(widthFactor: 1, child: Text(text, style: ts(context, 11, weight: FontWeight.w600))),
          ),
        ),
      ),
    );
  }
}

/// A heading above a group of rows: at most 8 characters, and an (i) for what the group is about.
class SectionTitle extends StatelessWidget {
  const SectionTitle(this.text, {super.key, this.info});
  final String text;
  final String? info;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.fromLTRB(3, 14, 0, 4),
        child: Row(children: [
          Flexible(child: Text(text, style: ts(context, 11, weight: FontWeight.w700, color: context.c.muted, letterSpacing: .6))),
          if (info != null) InfoButton(info!, label: '$textの説明'),
        ]),
      );
}

class PageHeading extends StatelessWidget {
  const PageHeading(this.title, this.subtitle, {super.key});
  final String title;
  final String subtitle;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.fromLTRB(0, 1, 0, 14),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(title, style: ts(context, 20, weight: FontWeight.w700)),
            if (subtitle.isNotEmpty) ...[
              const SizedBox(height: 5),
              Text(subtitle, style: ts(context, 11, color: context.c.muted, height: 1.65)),
            ],
          ],
        ),
      );
}

class InfoBox extends StatelessWidget {
  const InfoBox(this.text, {super.key});
  final String text;

  @override
  Widget build(BuildContext context) => Container(
        width: double.infinity,
        padding: const EdgeInsets.all(11),
        decoration: BoxDecoration(
          color: context.c.surface2,
          borderRadius: BorderRadius.circular(ArceColors.cardRadius),
          border: Border.all(color: context.c.line),
        ),
        child: Text(text, style: ts(context, 10, color: context.c.muted, height: 1.65)),
      );
}

class StatusDot extends StatelessWidget {
  const StatusDot({super.key, required this.color});
  final Color color;

  @override
  Widget build(BuildContext context) => Container(
        width: 7,
        height: 7,
        decoration: BoxDecoration(
          color: color,
          shape: BoxShape.circle,
          boxShadow: [BoxShadow(color: color.withValues(alpha: .18), spreadRadius: 3)],
        ),
      );
}

/// Centered content column: pages stay readable on wide windows.
class PageColumn extends StatelessWidget {
  const PageColumn({super.key, required this.child, this.maxWidth = 760});
  final Widget child;
  final double maxWidth;

  @override
  Widget build(BuildContext context) => Align(
        alignment: Alignment.topCenter,
        child: ConstrainedBox(constraints: BoxConstraints(maxWidth: maxWidth), child: child),
      );
}

String two(int n) => n.toString().padLeft(2, '0');

String formatTime(DateTime t) => '${two(t.hour)}:${two(t.minute)}';

String formatDate(DateTime t) => '${two(t.month)}/${two(t.day)} ${two(t.hour)}:${two(t.minute)}';

/// Bottom padding for the content of a bottom sheet: above the keyboard, or, with no keyboard, above
/// the system navigation bar (the three buttons or the gesture bar), so the last buttons stay reachable.
double sheetBottomPadding(BuildContext context) {
  final media = MediaQuery.of(context);
  final inset = media.viewInsets.bottom > media.viewPadding.bottom ? media.viewInsets.bottom : media.viewPadding.bottom;
  return inset + 16;
}

/// Under an address field: a warning when a key or token sent there would travel unencrypted (`http://`
/// to a host outside the house). Nothing when the address is fine or empty.
class ClearTextWarning extends StatelessWidget {
  const ClearTextWarning({super.key, required this.url, required this.what});

  final String url;

  /// What would be sent ("APIキー", "トークン").
  final String what;

  @override
  Widget build(BuildContext context) {
    if (!sendsSecretsInTheClear(url)) return const SizedBox.shrink();
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Text(
        'このアドレスは暗号化されません（http）。$whatが、途中の通信（カフェの Wi-Fi など）から読まれるおそれがあります。自宅の中のサーバー以外は https にしてください。',
        key: const ValueKey('clear-text-warning'),
        style: ts(context, 10, color: context.c.amber, height: 1.5),
      ),
    );
  }
}
