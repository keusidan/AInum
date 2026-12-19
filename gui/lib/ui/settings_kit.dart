import 'dart:convert';

import 'package:flutter/material.dart';

import '../ai/model_tree.dart';
import '../core/coding_plan.dart';
import '../services/app_controller.dart';
import '../services/cli_permissions.dart';
import '../services/host.dart';
import '../services/settings.dart';
import 'arce_text_field.dart';
import 'model_tree_view.dart';
import 'provider_visibility.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// Edits one setting.
typedef SettingsEdit = void Function(AppSettings Function(AppSettings) change);

/// Builds the rows of the settings screen from one [AppSettings]: each row knows its key, so that it can say
/// whether it differs from the default (the dot) and put it back (the reset). The row copy rules are held here
/// too: a title of at most 12 characters, a note of one short line, and the rest in the (i).
class SettingsRows {
  /// [commandLine]: the app's chats run on the command line, so the settings it keeps itself
  /// ([CliPermissions]) have its defaults.
  SettingsRows(this.s, this.set, {bool commandLine = false})
      : _json = s.toJson(),
        _defaults = commandLine ? _cliDefaults : _appDefaults;

  final AppSettings s;
  final SettingsEdit set;
  final Map<String, Object?> _json;
  final Map<String, Object?> _defaults;
  static final Map<String, Object?> _appDefaults = const AppSettings().toJson();
  static final Map<String, Object?> _cliDefaults = AppSettings(
    shellConfirm: CliPermissions.defaults.shellConfirm,
    shellConfirmAfterExternal: CliPermissions.defaults.afterExternal,
    titleMaxChars: CliPermissions.defaults.titleMaxChars,
  ).toJson();

  /// Whether [key] differs from the default.
  bool modified(String key) => jsonEncode(_json[key]) != jsonEncode(_defaults[key]);

  /// Puts [key] back to its default.
  void reset(String key) => set((x) {
        final json = x.toJson();
        json[key] = _defaults[key];
        return AppSettings.fromJson(json);
      });

  /// A switch.
  Widget toggle(
    String key,
    String title,
    bool value,
    AppSettings Function(AppSettings, bool) apply, {
    String subtitle = '',
    String? info,
    bool last = false,
    void Function(bool)? onTurned,
  }) =>
      SettingRow(
        title: title,
        subtitle: subtitle,
        info: info,
        last: last,
        modified: modified(key),
        onReset: () => reset(key),
        trailing: ArceSwitch(
          value: value,
          onChanged: (v) {
            set((x) => apply(x, v));
            onTurned?.call(v);
          },
        ),
      );

  /// A value that steps to the next one when tapped.
  Widget cycle<T>(
    String key,
    String title,
    T value,
    List<T> values,
    AppSettings Function(AppSettings, T) apply, {
    String Function(T)? label,
    String subtitle = '',
    String? info,
    bool last = false,
    String unit = '',
  }) =>
      SettingRow(
        title: title,
        subtitle: subtitle,
        info: info,
        last: last,
        modified: modified(key),
        onReset: () => reset(key),
        trailing: SettingsCycle<T>(
          value: value,
          values: values,
          label: label ?? (v) => '$v$unit',
          onChanged: (v) => set((x) => apply(x, v)),
        ),
      );

  /// A whole number typed freely, with the values that suit most people under it as chips (a tap puts one in)
  /// and a line that names their range. [values] are those guide values. Only a value that would break something is
  /// corrected: below [min] (by default 0 when 0 is one of the guide values, which then means "none" or "auto", and 1
  /// otherwise) or above [max]. Any other value is kept, and the line says that it is outside the guide.
  Widget number(
    String key,
    String title,
    int value,
    List<int> values,
    AppSettings Function(AppSettings, int) apply, {
    String Function(int)? label,
    String subtitle = '',
    String? info,
    bool last = false,
    String unit = '',
    int? min,
    int max = 1 << 31,
  }) {
    final floor = min ?? (values.contains(0) ? 0 : 1);
    final name = label ?? (v) => '$v';
    return SettingRow(
      title: title,
      subtitle: subtitle,
      info: info,
      last: last,
      modified: modified(key),
      onReset: () => reset(key),
      trailing: Row(mainAxisSize: MainAxisSize.min, children: [
        InlineField(
          fieldKey: ValueKey('field-$key'),
          value: '$value',
          hint: name(_defaults[key] is int ? _defaults[key]! as int : values.first),
          width: 96,
          keyboardType: TextInputType.number,
          onChanged: (v) {
            final parsed = int.tryParse(v.trim());
            if (parsed == null) return;
            set((x) => apply(x, parsed.clamp(floor, max)));
          },
        ),
        if (unit.trim().isNotEmpty) Builder(builder: (context) => Padding(padding: const EdgeInsets.only(left: 4), child: Text(unit.trim(), style: ts(context, 12, color: context.c.muted)))),
      ]),
      below: NumberGuide(key: ValueKey('guide-$key'), value: value, values: values, label: name, unit: unit, onPick: (v) => set((x) => apply(x, v))),
    );
  }

  /// A choice among a few named values.
  Widget choice<T>(
    String key,
    String title,
    T value,
    Map<T, String> items,
    AppSettings Function(AppSettings, T) apply, {
    String subtitle = '',
    String? info,
    bool last = false,
  }) =>
      SettingRow(
        title: title,
        subtitle: subtitle,
        info: info,
        last: last,
        modified: modified(key),
        onReset: () => reset(key),
        trailing: SettingsDropdown<T>(value: value, items: items, onChanged: (v) => set((x) => apply(x, v))),
      );

  /// A decimal that reads "not set" as -1, so that an empty box means "the app's own value".
  Widget decimal(
    String key,
    String title,
    double value,
    String hint,
    double max,
    AppSettings Function(AppSettings, double) apply, {
    String subtitle = '',
    String? info,
    bool last = false,
  }) =>
      SettingRow(
        title: title,
        subtitle: subtitle,
        info: info,
        last: last,
        modified: modified(key),
        onReset: () => reset(key),
        trailing: InlineField(
          fieldKey: ValueKey('field-$key'),
          value: value < 0 ? '' : '$value',
          hint: hint,
          keyboardType: const TextInputType.numberWithOptions(decimal: true),
          onChanged: (v) {
            final parsed = double.tryParse(v.trim());
            set((x) => apply(x, parsed == null ? -1 : parsed.clamp(0, max).toDouble()));
          },
        ),
      );

  /// A whole number that reads "not set" as 0.
  Widget whole(
    String key,
    String title,
    int value,
    String hint,
    int max,
    AppSettings Function(AppSettings, int) apply, {
    String subtitle = '',
    String? info,
    bool last = false,
    int min = 0,
  }) =>
      SettingRow(
        title: title,
        subtitle: subtitle,
        info: info,
        last: last,
        modified: modified(key),
        onReset: () => reset(key),
        trailing: InlineField(
          fieldKey: ValueKey('field-$key'),
          value: value <= 0 ? '' : '$value',
          hint: hint,
          keyboardType: TextInputType.number,
          onChanged: (v) {
            final parsed = int.tryParse(v.trim());
            set((x) => apply(x, parsed == null ? 0 : parsed.clamp(min, max)));
          },
        ),
      );

  /// A line of text under its title (a prompt, an address).
  Widget text(
    String key,
    String title,
    String value,
    String hint,
    AppSettings Function(AppSettings, String) apply, {
    String subtitle = '',
    String? info,
    bool last = false,
    int maxLines = 1,
    bool obscure = false,
    ValueKey<String>? fieldKey,
  }) =>
      SettingsTextRow(
        title: title,
        subtitle: subtitle,
        info: info,
        value: value,
        hint: hint,
        last: last,
        maxLines: maxLines,
        obscure: obscure,
        fieldKey: fieldKey ?? ValueKey('field-$key'),
        modified: modified(key),
        onReset: () => reset(key),
        onChanged: (v) => set((x) => apply(x, v)),
      );

  /// A choice of a model for a job.
  Widget modelRef(
    AppController app,
    String key,
    String title,
    String value,
    AppSettings Function(AppSettings, String) apply, {
    String subtitle = '',
    String? info,
    bool last = false,
  }) =>
      SettingRow(
        title: title,
        subtitle: subtitle,
        info: info,
        last: last,
        modified: modified(key),
        onReset: () => reset(key),
        trailing: ModelRefField(app: app, value: value, title: title, width: 168, onChanged: (v) => set((x) => apply(x, v))),
      );
}

/// Tapping steps to the next value, like the pill buttons of the original interface.
class SettingsCycle<T> extends StatelessWidget {
  const SettingsCycle({
    super.key,
    required this.value,
    required this.values,
    required this.label,
    required this.onChanged,
  });
  final T value;
  final List<T> values;
  final String Function(T) label;
  final ValueChanged<T> onChanged;

  @override
  Widget build(BuildContext context) {
    final i = values.indexOf(value);
    return ValuePill(
      label(value),
      onTap: () => onChanged(values[(i + 1) % values.length]),
    );
  }
}

/// The guide under a number: "目安 300〜3000 文字・0 は制限なし" and the guide values as chips, the one in use lit.
/// A value outside the guide is kept; the line then says so.
class NumberGuide extends StatelessWidget {
  const NumberGuide({super.key, required this.value, required this.values, required this.label, required this.onPick, this.unit = ''});

  final int value;
  final List<int> values;
  final String Function(int) label;
  final String unit;
  final ValueChanged<int> onPick;

  /// "目安 300〜3000 文字・0 は制限なし".
  static String line(List<int> values, String Function(int) label, String unit) {
    final plain = [for (final v in values) if (v != 0 || label(0) == '0') v]..sort();
    final parts = <String>[];
    if (plain.isNotEmpty) {
      parts.add(plain.length == 1 ? '目安 ${plain.first}$unit' : '目安 ${plain.first}〜${plain.last}$unit');
    }
    if (values.contains(0) && label(0) != '0') parts.add('0 は${label(0)}');
    return parts.join('・');
  }

  /// Whether [value] is outside the guide (0 with a meaning of its own is inside).
  static bool outside(int value, List<int> values) {
    if (values.contains(value)) return false;
    final plain = [for (final v in values) if (v != 0) v];
    if (plain.isEmpty) return false;
    final lo = plain.reduce((a, b) => a < b ? a : b);
    final hi = plain.reduce((a, b) => a > b ? a : b);
    return value < lo || value > hi;
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final away = outside(value, values);
    return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
      Text(
        away ? '${line(values, label, unit)}（いまは目安の外）' : line(values, label, unit),
        style: ts(context, 11, color: away ? c.amber : c.faint, height: 1.4),
      ),
      const SizedBox(height: 4),
      Wrap(spacing: 6, runSpacing: 6, children: [
        for (final v in values)
          GuideChip(
            key: ValueKey('chip-$v'),
            text: label(v) == '$v' ? '$v${unit.trim().isEmpty ? '' : unit}' : label(v),
            on: v == value,
            onTap: () => onPick(v),
          ),
      ]),
    ]);
  }
}

/// A small choice: a guide value of a number, a size of the model list, a file of a model.
class GuideChip extends StatelessWidget {
  const GuideChip({super.key, required this.text, required this.on, required this.onTap});

  final String text;
  final bool on;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Semantics(
      button: true,
      selected: on,
      child: Material(
        color: on ? c.accent.withValues(alpha: .16) : c.surface2,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(ArceColors.radius), side: BorderSide(color: on ? c.accent : c.line)),
        child: InkWell(
          borderRadius: BorderRadius.circular(ArceColors.radius),
          onTap: onTap,
          child: ConstrainedBox(
            constraints: BoxConstraints(minHeight: context.touch(28)),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
              child: Center(widthFactor: 1, heightFactor: 1, child: Text(text, style: ts(context, 11, weight: on ? FontWeight.w700 : FontWeight.w500, color: on ? c.accent : c.muted))),
            ),
          ),
        ),
      ),
    );
  }
}

class SettingsDropdown<T> extends StatelessWidget {
  const SettingsDropdown({
    super.key,
    required this.value,
    required this.items,
    required this.onChanged,
  });
  final T value;
  final Map<T, String> items;
  final ValueChanged<T> onChanged;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Container(
      constraints: BoxConstraints(minHeight: context.touch(36)),
      padding: const EdgeInsets.symmetric(horizontal: 8),
      decoration: BoxDecoration(
        color: c.surface2,
        borderRadius: BorderRadius.circular(ArceColors.radius),
        border: Border.all(color: c.line),
      ),
      child: DropdownButtonHideUnderline(
        child: DropdownButton<T>(
          value: items.containsKey(value) ? value : items.keys.first,
          isDense: true,
          dropdownColor: c.surface,
          icon: ArceIcon(ArceSvg.chevronDown, size: 14, color: c.muted),
          style: ts(context, 11, weight: FontWeight.w600),
          items: [
            for (final e in items.entries) DropdownMenuItem(value: e.key, child: Text(e.value)),
          ],
          onChanged: (v) {
            if (v != null) onChanged(v);
          },
        ),
      ),
    );
  }
}

/// A small field at the right of a row: a number, with the app's own value as the hint while it is empty.
class InlineField extends StatefulWidget {
  const InlineField({
    super.key,
    this.fieldKey,
    required this.value,
    required this.hint,
    required this.onChanged,
    this.keyboardType,
    this.width = 104,
  });

  final Key? fieldKey;
  final String value;
  final String hint;
  final ValueChanged<String> onChanged;
  final TextInputType? keyboardType;
  final double width;

  @override
  State<InlineField> createState() => _InlineFieldState();
}

class _InlineFieldState extends State<InlineField> {
  late final TextEditingController _controller = TextEditingController(text: widget.value);
  final _focus = FocusNode();

  @override
  void didUpdateWidget(InlineField old) {
    super.didUpdateWidget(old);
    // a reset (or another screen) changed the value: show it, unless the person is typing in the box
    if (widget.value != old.value && widget.value != _controller.text && !_focus.hasFocus) {
      _controller.text = widget.value;
    }
  }

  @override
  void dispose() {
    _controller.dispose();
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return SizedBox(
      width: widget.width,
      child: ArceTextField(
        key: widget.fieldKey,
        controller: _controller,
        focusNode: _focus,
        keyboardType: widget.keyboardType,
        onChanged: widget.onChanged,
        style: ts(context, 12),
        textAlign: TextAlign.end,
        decoration: InputDecoration(
          isDense: true,
          hintText: widget.hint,
          hintStyle: ts(context, 11, color: c.faint),
          filled: true,
          fillColor: c.surface2,
          contentPadding: EdgeInsets.symmetric(horizontal: 10, vertical: context.touch(36) > 36 ? 15 : 11),
        ),
      ),
    );
  }
}

/// A title with a field under it, for a text that does not fit at the right of the row.
class SettingsTextRow extends StatefulWidget {
  const SettingsTextRow({
    super.key,
    required this.title,
    this.subtitle = '',
    this.info,
    required this.value,
    required this.hint,
    required this.onChanged,
    this.fieldKey,
    this.obscure = false,
    this.last = false,
    this.keyboardType,
    this.maxLines = 1,
    this.modified = false,
    this.onReset,
  });

  final String title;
  final String subtitle;
  final String? info;
  final String value;
  final String hint;
  final ValueChanged<String> onChanged;
  final Key? fieldKey;
  final bool obscure;
  final bool last;
  final TextInputType? keyboardType;
  final int maxLines;
  final bool modified;
  final VoidCallback? onReset;

  @override
  State<SettingsTextRow> createState() => _SettingsTextRowState();
}

class _SettingsTextRowState extends State<SettingsTextRow> {
  late final TextEditingController _controller = TextEditingController(text: widget.value);
  final _focus = FocusNode();

  @override
  void didUpdateWidget(SettingsTextRow old) {
    super.didUpdateWidget(old);
    if (widget.value != old.value && widget.value != _controller.text && !_focus.hasFocus) {
      _controller.text = widget.value;
    }
  }

  @override
  void dispose() {
    _controller.dispose();
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return SettingsRowFrame(
      title: widget.title,
      last: widget.last,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Expanded(
                child: Row(
                  children: [
                    if (widget.modified) ...[
                      Container(key: const ValueKey('modified-dot'), width: 6, height: 6, decoration: BoxDecoration(color: c.accent, shape: BoxShape.circle)),
                      const SizedBox(width: 6),
                    ],
                    Flexible(child: Text(widget.title, style: ts(context, 12, weight: FontWeight.w600, height: 1.35))),
                    if (widget.info != null) InfoButton(widget.info!, label: '${widget.title}の説明'),
                  ],
                ),
              ),
              if (widget.modified && widget.onReset != null) IconTap(key: const ValueKey('row-reset'), svg: ArceSvg.retry, size: 15, tooltip: '既定に戻す', onTap: widget.onReset),
            ],
          ),
          if (widget.subtitle.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(top: 2),
              child: Text(widget.subtitle, style: ts(context, 12, color: c.muted, height: 1.4)),
            ),
          const SizedBox(height: 6),
          ArceTextField(
            key: widget.fieldKey,
            controller: _controller,
            focusNode: _focus,
            obscure: widget.obscure,
            keyboardType: widget.keyboardType,
            maxLines: widget.maxLines,
            style: ts(context, 12),
            onChanged: widget.onChanged,
            decoration: InputDecoration(
              isDense: true,
              hintText: widget.hint,
              hintStyle: ts(context, 12, color: c.faint),
              filled: true,
              fillColor: c.surface2,
              contentPadding: EdgeInsets.symmetric(horizontal: 10, vertical: context.touch(36) > 36 ? 15 : 11),
            ),
          ),
          const SizedBox(height: 4),
        ],
      ),
    );
  }
}

/// A slider with its title and value (0 to 1, in 5 % steps).
class SettingsSliderRow extends StatelessWidget {
  const SettingsSliderRow({
    super.key,
    required this.title,
    this.subtitle = '',
    this.info,
    required this.value,
    required this.onChanged,
    this.modified = false,
    this.onReset,
    this.last = false,
  });

  final String title;
  final String subtitle;
  final String? info;
  final double value;
  final ValueChanged<double> onChanged;
  final bool modified;
  final VoidCallback? onReset;
  final bool last;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return SettingsRowFrame(
      title: title,
      last: last,
      child: Column(
        children: [
          Row(
            children: [
              if (modified) ...[
                Container(key: const ValueKey('modified-dot'), width: 6, height: 6, decoration: BoxDecoration(color: c.accent, shape: BoxShape.circle)),
                const SizedBox(width: 6),
              ],
              Flexible(child: Text(title, style: ts(context, 12, weight: FontWeight.w600, height: 1.35))),
              if (info != null) InfoButton(info!, label: '$titleの説明'),
              const Spacer(),
              Text('${(value * 100).round()}%', style: ts(context, 11, weight: FontWeight.w600)),
              if (modified && onReset != null) IconTap(key: const ValueKey('row-reset'), svg: ArceSvg.retry, size: 15, tooltip: '既定に戻す', onTap: onReset),
            ],
          ),
          if (subtitle.isNotEmpty)
            Align(
              alignment: Alignment.centerLeft,
              child: Text(subtitle, style: ts(context, 12, color: c.muted, height: 1.4)),
            ),
          SliderTheme(
            data: SliderTheme.of(context).copyWith(trackHeight: 3, overlayShape: SliderComponentShape.noOverlay),
            child: Slider(value: value, onChanged: onChanged, divisions: 20),
          ),
        ],
      ),
    );
  }
}

/// The choice of a model for a job (a provider's model, the device model, or none): the field shows the
/// choice, and a tap opens a full-height tree with a search field. The models used last are at the top.
class ModelRefField extends StatelessWidget {
  const ModelRefField({
    super.key,
    required this.app,
    required this.value,
    required this.onChanged,
    required this.title,
    required this.width,
  });
  final AppController app;
  final String value;
  final ValueChanged<String> onChanged;
  final String title;
  final double width;

  static List<TreeLeaf> get _roots => [
    const TreeLeaf('', '未選択'),
    if (!Host.web) const TreeLeaf('${CodingSettings.localProvider}|', 'ローカルモデル'),
  ];

  String _label() {
    if (value.isEmpty) return '未選択';
    final parsed = CodingSettings.parseRef(value);
    if (parsed == null) return value;
    final (providerId, model) = parsed;
    if (providerId == CodingSettings.localProvider) return app.localModelLabel;
    final provider = app.providers.byId(providerId);
    return '${provider == null ? providerId : (provider.label.isEmpty ? provider.id : provider.label)} · ${app.providers.modelNameOf(providerId, model)}';
  }

  Future<void> _open(BuildContext context) async {
    final picked = await showModelPicker(
      context,
      title: title,
      selectedKey: value,
      note: '提供元ごとに分かれています。検索は提供元の名前でも絞れます',
      build: (query) => ModelTrees.forPicker(
        pickableProviders(app),
        query: query,
        recent: app.providers.recentRefs,
        rootLeaves: _roots,
        marks: app.modelMarks,
        keepKey: value,
      ),
    );
    if (picked != null) onChanged(picked);
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return SizedBox(
      width: width,
      child: InkWell(
        borderRadius: BorderRadius.circular(ArceColors.radius),
        onTap: () => _open(context),
        child: Container(
          constraints: BoxConstraints(minHeight: context.touch(40)),
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
          decoration: BoxDecoration(
            color: c.surface2,
            borderRadius: BorderRadius.circular(ArceColors.radius),
            border: Border.all(color: c.line),
          ),
          child: Row(
            children: [
              Expanded(
                child: Text(_label(), maxLines: 2, overflow: TextOverflow.ellipsis, style: ts(context, 11, weight: FontWeight.w600)),
              ),
              const SizedBox(width: 4),
              ArceIcon(ArceSvg.chevronDown, size: 14, color: c.muted),
            ],
          ),
        ),
      ),
    );
  }
}

/// The 詳細 of a card: its rows are hidden until it is opened (at most this one level), and it stays open or
/// closed the way the person left it (for as long as the app runs). The search opens it when a row inside is
/// what was looked for.
class ArceDisclosure extends StatefulWidget {
  const ArceDisclosure({
    super.key,
    required this.id,
    required this.children,
    this.label = '詳細',
    this.hint = '',
    this.alias,
  });

  /// Names the card and the disclosure (`providers.local`): its open state is kept under it.
  final String id;

  /// A second name the search may ask for (the disclosures of the providers are `models.provider.<id>`, and the
  /// index says `models.provider` for all of them).
  final String? alias;
  final String label;

  /// What is inside, in a few words, at the right of the label.
  final String hint;
  final List<Widget> children;

  /// The state of the disclosures, kept while the app runs.
  static final Map<String, bool> memory = {};

  @override
  State<ArceDisclosure> createState() => _ArceDisclosureState();
}

class _ArceDisclosureState extends State<ArceDisclosure> {
  late bool _open = ArceDisclosure.memory[widget.id] ?? false;
  SettingsFocus? _focus;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final focus = SettingsFocus.maybeOf(context);
    if (focus != _focus) {
      _focus?.removeListener(_check);
      _focus = focus?..addListener(_check);
    }
    _check();
  }

  @override
  void dispose() {
    _focus?.removeListener(_check);
    super.dispose();
  }

  void _check() {
    if (!_open && _focus?.disclosure != null && (_focus?.disclosure == widget.id || _focus?.disclosure == widget.alias)) {
      ArceDisclosure.memory[widget.id] = true;
      if (mounted) setState(() => _open = true);
    }
  }

  void _toggle() {
    setState(() => _open = !_open);
    ArceDisclosure.memory[widget.id] = _open;
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        InkWell(
          key: ValueKey('disclosure-${widget.id}'),
          onTap: _toggle,
          borderRadius: BorderRadius.circular(ArceColors.radius),
          child: Semantics(
            expanded: _open,
            button: true,
            label: widget.label,
            child: Container(
              constraints: const BoxConstraints(minHeight: 48),
              padding: const EdgeInsets.symmetric(horizontal: 2),
              decoration: BoxDecoration(border: Border(top: BorderSide(color: c.line))),
              child: Row(
                children: [
                  ArceIcon(_open ? ArceSvg.chevronUp : ArceSvg.chevronDown, size: 15, color: c.muted),
                  const SizedBox(width: 8),
                  Text(widget.label, style: ts(context, 12, weight: FontWeight.w600, color: c.muted)),
                  if (widget.hint.isNotEmpty) ...[
                    const SizedBox(width: 8),
                    Flexible(child: Text(widget.hint, maxLines: 1, overflow: TextOverflow.ellipsis, style: ts(context, 12, color: c.faint))),
                  ],
                ],
              ),
            ),
          ),
        ),
        if (_open) ...widget.children,
      ],
    );
  }
}

/// The card the rows of one group sit in.
class SettingsCard extends StatelessWidget {
  const SettingsCard({super.key, required this.children});

  final List<Widget> children;

  @override
  Widget build(BuildContext context) => ArceCard(
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 4),
        child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: children),
      );
}

/// A line that says a state or a problem under the rows (amber for a warning); it is not a subtitle.
class SettingsNote extends StatelessWidget {
  const SettingsNote(this.text, {super.key, this.warning = false});

  final String text;
  final bool warning;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 8),
        child: Text(text, style: ts(context, 11, color: warning ? context.c.amber : context.c.muted, height: 1.5)),
      );
}
