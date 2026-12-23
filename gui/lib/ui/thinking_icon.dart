import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../services/settings.dart';
import 'theme.dart';

/// The icon shown while the model works. Six styles, from the animated brand logo to a spinner.
class ThinkingIcon extends StatefulWidget {
  const ThinkingIcon({super.key, required this.style, this.size = 35, this.animate = true});

  final ThinkingStyle style;
  final double size;
  final bool animate;

  @override
  State<ThinkingIcon> createState() => _ThinkingIconState();
}

class _ThinkingIconState extends State<ThinkingIcon> with SingleTickerProviderStateMixin {
  late final AnimationController _controller = AnimationController(vsync: this, duration: const Duration(milliseconds: 1600));

  @override
  void initState() {
    super.initState();
    if (widget.animate) _controller.repeat();
  }

  @override
  void didUpdateWidget(ThinkingIcon old) {
    super.didUpdateWidget(old);
    if (widget.animate && !_controller.isAnimating) _controller.repeat();
    if (!widget.animate) _controller.stop();
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final size = widget.size;
    final logo = XMark(height: size * .72);
    // The two styles with dots are a group (the logo and its dots) that is as wide as it is, so
    // it can sit in the middle of whatever holds it; the others are a square of [size].
    final grouped = widget.style == ThinkingStyle.basic || widget.style == ThinkingStyle.dots;
    return SizedBox(
      width: grouped ? null : size,
      height: size,
      child: AnimatedBuilder(
        animation: _controller,
        builder: (context, _) {
          final t = _controller.value;
          switch (widget.style) {
            case ThinkingStyle.brand:
              // the nine squares of the X light up one after another along its two strokes, and fade
              return Center(child: XMark(height: size, phase: widget.animate ? t : null));
            case ThinkingStyle.basic:
              // the dots to the right of the logo, level with its lower half
              return Row(mainAxisSize: MainAxisSize.min, mainAxisAlignment: MainAxisAlignment.center, children: [
                logo,
                SizedBox(width: size * .16),
                Padding(
                  padding: EdgeInsets.only(top: size * .3),
                  child: _Dots(t: t, color: c.faint, active: c.accent),
                ),
              ]);
            case ThinkingStyle.dots:
              // the dots under the logo, in the middle
              return Column(mainAxisSize: MainAxisSize.min, mainAxisAlignment: MainAxisAlignment.center, children: [
                logo,
                const SizedBox(height: 3),
                _Dots(t: t, color: c.faint, active: c.accent, size: 4),
              ]);
            case ThinkingStyle.ring:
              return CustomPaint(
                painter: _RingPainter(turns: t, track: c.surface3, arc: c.accent),
                child: Center(child: logo),
              );
            case ThinkingStyle.pulse:
              final scale = .8 + .5 * t;
              return Stack(alignment: Alignment.center, children: [
                Transform.scale(
                  scale: scale,
                  child: Container(
                    width: size,
                    height: size,
                    decoration: BoxDecoration(shape: BoxShape.circle, color: c.accent.withValues(alpha: .19 * (1 - t))),
                  ),
                ),
                logo,
              ]);
            case ThinkingStyle.rotation:
              return CustomPaint(painter: _SpinnerPainter(turns: t, color: c.accent, track: c.faint));
          }
        },
      ),
    );
  }
}

class _Dots extends StatelessWidget {
  const _Dots({required this.t, required this.color, required this.active, this.size = 5});

  final double t;
  final Color color;
  final Color active;
  final double size;

  @override
  Widget build(BuildContext context) {
    final lit = (t * 3).floor() % 3;
    return Row(mainAxisSize: MainAxisSize.min, children: [
      for (var i = 0; i < 3; i++) ...[
        if (i > 0) const SizedBox(width: 3),
        Container(
          width: size,
          height: size,
          decoration: BoxDecoration(shape: BoxShape.circle, color: i == lit ? active : color),
        ),
      ],
    ]);
  }
}

class _RingPainter extends CustomPainter {
  _RingPainter({required this.turns, required this.track, required this.arc});
  final double turns;
  final Color track;
  final Color arc;

  @override
  void paint(Canvas canvas, Size size) {
    final rect = Offset.zero & size;
    final paint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2
      ..strokeCap = StrokeCap.round;
    canvas.drawArc(rect.deflate(1), 0, math.pi * 2, false, paint..color = track);
    canvas.drawArc(rect.deflate(1), turns * math.pi * 2 - math.pi / 2, math.pi / 2, false, paint..color = arc);
  }

  @override
  bool shouldRepaint(_RingPainter old) => old.turns != turns || old.track != track || old.arc != arc;
}

/// Eight dots around a circle whose brightness chases around, like a loading wheel.
class _SpinnerPainter extends CustomPainter {
  _SpinnerPainter({required this.turns, required this.color, required this.track});
  final double turns;
  final Color color;
  final Color track;

  @override
  void paint(Canvas canvas, Size size) {
    final center = size.center(Offset.zero);
    final radius = size.shortestSide / 2 - 4;
    for (var i = 0; i < 8; i++) {
      final angle = i / 8 * math.pi * 2 - math.pi / 2;
      final phase = ((turns * 8) - i) % 8; // 0 = just lit
      final strength = (1 - (phase / 8)).clamp(0.15, 1.0);
      final dotRadius = 1.6 + 1.6 * strength;
      canvas.drawCircle(
        center + Offset(math.cos(angle), math.sin(angle)) * radius,
        dotRadius,
        Paint()..color = Color.lerp(track, color, strength)!,
      );
    }
  }

  @override
  bool shouldRepaint(_SpinnerPainter old) => old.turns != turns;
}

/// The X mark of the app icon: nine squares on a 5 x 5 grid (each about twice as tall as wide, as on the icon),
/// in the icon's gradient, violet at the four tips and blue across the middle. With [phase] (0 to 1, repeating)
/// the squares light up one after another, down one stroke and then the other, each fading behind the next;
/// without it the mark stands still, every square lit.
class XMark extends StatelessWidget {
  const XMark({super.key, required this.height, this.phase});

  final double height;
  final double? phase;

  /// The mark's width for its height (the icon is 511 x 885).
  static const aspect = 511 / 885;

  @override
  Widget build(BuildContext context) => SizedBox(
        key: const ValueKey('x-mark'),
        width: height * aspect,
        height: height,
        child: CustomPaint(painter: XMarkPainter(phase: phase)),
      );
}

class XMarkPainter extends CustomPainter {
  XMarkPainter({this.phase});

  final double? phase;

  /// The colours of the icon: violet at the tips, blue in the middle.
  static const violet = Color(0xFFC995EA);
  static const blue = Color(0xFF1090FF);

  /// The order the squares light in: one stroke from the top left, then the other from the top right (the middle
  /// square is in both). Each is (row, column).
  static const order = [(0, 0), (1, 1), (2, 2), (3, 3), (4, 4), (0, 4), (1, 3), (2, 2), (3, 1), (4, 0)];

  /// The nine squares.
  static const cells = [(0, 0), (0, 4), (1, 1), (1, 3), (2, 2), (3, 1), (3, 3), (4, 0), (4, 4)];

  /// How lit the square at ([row], [col]) is at [phase]: 1 just after its turn, fading over the next three, and a
  /// dim floor otherwise. Without a phase every square is lit.
  static double light(int row, int col, double? phase) {
    if (phase == null) return 1;
    final head = phase * order.length;
    var best = 0.0;
    for (var i = 0; i < order.length; i++) {
      if (order[i] != (row, col)) continue;
      final since = (head - i) % order.length; // steps since this square's turn
      const tail = 3.0;
      if (since < tail) best = math.max(best, 1 - since / tail);
    }
    return .35 + .65 * best;
  }

  /// The gradient's colour at height [y] of the mark (0 at the top, 1 at the bottom).
  static Color colorAt(double y) => Color.lerp(blue, violet, ((y - .5).abs() * 2).clamp(0.0, 1.0))!;

  @override
  void paint(Canvas canvas, Size size) {
    final w = size.width / 5;
    final h = size.height / 5;
    for (final (row, col) in cells) {
      final rect = Rect.fromLTWH(col * w, row * h, w, h);
      final top = colorAt(row / 5), bottom = colorAt((row + 1) / 5);
      final alpha = light(row, col, phase);
      final paint = Paint()
        ..shader = LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [top.withValues(alpha: alpha), bottom.withValues(alpha: alpha)],
        ).createShader(rect);
      // a hair wider, so two squares that touch at a corner show no seam
      canvas.drawRect(rect.inflate(.25), paint);
    }
  }

  @override
  bool shouldRepaint(XMarkPainter old) => old.phase != phase;
}
