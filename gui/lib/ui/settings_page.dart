
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../core/settings_search.dart';
import '../services/app_controller.dart';
import 'app_scope.dart';
import 'arce_text_field.dart';
import 'settings_index.dart';
import 'settings_models.dart';
import 'settings_pages.dart';
import 'svg_icons.dart';
import 'theme.dart';
import 'widgets.dart';

/// The settings: a list of six pages (with one search field above it), and a page of its own for the one that was
/// pressed. Nothing scrolls by itself when a page is opened: it starts at its top. Back (the button in its header, or
/// the system's back) returns to the list.
///
/// The search is over every row of every page. A hit opens its page, opens the 詳細 the row is in, scrolls to the row
/// and flashes it. Ctrl/Cmd+K, and "/" while no text box has the focus, put the cursor in the search field.
class SettingsPage extends StatefulWidget {
  const SettingsPage({super.key});

  @override
  State<SettingsPage> createState() => _SettingsPageState();
}

class _SettingsPageState extends State<SettingsPage> {
  /// The page on the screen (`models`, `chat`, …); null for the list.
  String? _page;
  AppController? _app;

  final _query = TextEditingController();
  final _searchFocus = FocusNode(debugLabel: 'settings-search');
  final _focus = SettingsFocus();

  @override
  void initState() {
    super.initState();
    HardwareKeyboard.instance.addHandler(_onKey);
  }

  /// What the models page is asked to show (a pane, or the list); see [ModelsSettings.request].
  final _modelsRequest = ValueNotifier<String?>(null);

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final app = ArceScope.of(context);
    if (_app != app) {
      _app?.settingsSection.removeListener(_consume);
      _app = app..settingsSection.addListener(_consume);
      // a page may have been asked for before this screen existed (the sidebar does that)
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _consume();
        _report();
      });
    }
  }

  @override
  void dispose() {
    HardwareKeyboard.instance.removeHandler(_onKey);
    _app?.settingsSection.removeListener(_consume);
    // the tree is locked while this is unmounted: tell the sidebar right after
    final app = _app;
    if (app != null) Future.microtask(() => app.shownSettingsGroup.value = null);
    _query.dispose();
    _searchFocus.dispose();
    _focus.dispose();
    _modelsRequest.dispose();
    super.dispose();
  }

  /// Shows the page another part of the app asked for.
  void _consume() {
    final app = _app;
    final section = app?.settingsSection.value;
    if (app == null || section == null || !mounted) return;
    app.settingsSection.value = null;
    final anchor = settingsAnchorOf(section);
    // the representative section of a page opens it at its top
    final top = settingsPages.any((p) => p.section == section);
    _openAnchor(anchor, toTop: top);
  }

  /// Tells the rest of the app which page is on the screen (the sidebar marks it).
  void _report() {
    if (!mounted) return;
    final page = _page;
    _app?.shownSettingsGroup.value = page == null ? null : settingsPage(page).section;
  }

  void _openPage(String id) => _openAnchor(id, toTop: true);

  void _back() {
    _focus.clear();
    setState(() => _page = null);
    _report();
  }

  /// Which pane of the models page shows [anchor]: '' is the list.
  String _modelsPane(String anchor) {
    switch (anchor) {
      case 'models.local':
        return 'local';
      case 'models.common':
        return 'common';
      case 'models.provider':
        final store = _app?.providers;
        if (store == null) return '';
        final active = store.isCloud ? store.activeId : null;
        final id = active ?? (store.providers.isEmpty ? null : store.providers.first.id);
        return id == null ? '' : 'p:$id';
      default:
        return '';
    }
  }

  /// Opens [anchor] (a group of a page, or a page id): its page, and then a row ([title]) with the 詳細 around it, or
  /// the group's top.
  void _openAnchor(String anchor, {String? title, String? disclosure, bool toTop = false}) {
    final page = settingsPageIdOf(anchor);
    _focus.clear();
    setState(() {
      _page = page;
      _query.clear();
    });
    _report();
    if (page == 'models') _modelsRequest.value = toTop ? '' : _modelsPane(anchor);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      if (title != null) {
        _focus.focus(section: anchor, title: title, disclosure: disclosure);
      } else if (!toTop && anchor.contains('.')) {
        _focus.scrollTo(anchor);
      }
    });
  }

  void _openHit(SettingsSearchEntry entry) => _openAnchor(
        entry.sectionId,
        title: entry.isGroup ? null : entry.title,
        disclosure: settingsDisclosureOf(entry),
        toTop: entry.isGroup,
      );

  void _focusSearch() {
    _searchFocus.requestFocus();
    _query.selection = TextSelection(baseOffset: 0, extentOffset: _query.text.length);
  }

  /// Heard on the keyboard itself, not through a focused widget: the shortcuts work wherever the focus is (or none),
  /// unless a dialog or sheet is in front.
  bool _onKey(KeyEvent event) {
    if (!mounted || event is! KeyDownEvent || ModalRoute.of(context)?.isCurrent == false) return false;
    final keys = HardwareKeyboard.instance;
    final key = event.logicalKey;
    if (key == LogicalKeyboardKey.keyK && (keys.isControlPressed || keys.isMetaPressed)) {
      _focusSearch();
      return true;
    }
    if (key == LogicalKeyboardKey.slash && !keys.isControlPressed && !keys.isMetaPressed && !keys.isAltPressed) {
      // "/" is a letter in a text box: only when nothing is being typed does it mean "search"
      final typing = FocusManager.instance.primaryFocus?.context?.findAncestorWidgetOfExactType<EditableText>() != null;
      if (typing) return false;
      _focusSearch();
      return true;
    }
    return false;
  }

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final page = _page;
    final text = _query.text;
    final searching = text.trim().isNotEmpty;
    return Focus(
      autofocus: true,
      skipTraversal: true,
      child: PopScope(
        // inside a page, back goes to the list; on the list it is the app's own
        canPop: page == null,
        onPopInvokedWithResult: (didPop, _) {
          if (!didPop) _back();
        },
        child: SettingsFocusScope(
          focus: _focus,
          child: SingleChildScrollView(
            // a new scroll position for each page: a page starts at its top, the list at its
            key: ValueKey(page),
            padding: const EdgeInsets.fromLTRB(14, 16, 14, 24),
            child: PageColumn(
              maxWidth: page == 'models' && !searching ? 1120 : 760,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  if (page == null) const PageHeading('設定', ''),
                  if (page != null) _PageHeader(page: settingsPage(page), onBack: _back),
                  _SearchField(controller: _query, focus: _searchFocus, onChanged: () => setState(() {})),
                  if (searching)
                    _Results(hits: SettingsSearch.search(settingsIndex, text, limit: 40), onOpen: _openHit)
                  else if (page == null)
                    _PageList(onOpen: _openPage)
                  else if (page == 'models')
                    ModelsSettings(request: _modelsRequest)
                  else
                    SettingsPageBody(page: page),
                  Padding(
                    padding: const EdgeInsets.only(top: 14),
                    child: Text('ARCE.AI', style: ts(context, 10, color: c.faint)),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The search field at the top of the settings.
class _SearchField extends StatelessWidget {
  const _SearchField({required this.controller, required this.focus, required this.onChanged});

  final TextEditingController controller;
  final FocusNode focus;
  final VoidCallback onChanged;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    final text = controller.text;
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: ArceTextField(
        key: const ValueKey('settings-search'),
        controller: controller,
        focusNode: focus,
        textInputAction: TextInputAction.search,
        onChanged: (_) => onChanged(),
        style: ts(context, 13),
        decoration: InputDecoration(
          isDense: true,
          hintText: '設定を検索（例：トークン、通知、タイムアウト）',
          hintStyle: ts(context, 12, color: c.faint),
          prefixIcon: Padding(padding: const EdgeInsets.all(13), child: ArceIcon(ArceSvg.search, size: 16, color: c.muted)),
          prefixIconConstraints: const BoxConstraints(minWidth: 44, minHeight: 44),
          suffixIcon: text.isEmpty
              ? null
              : IconTap(
                  svg: ArceSvg.close,
                  tooltip: '検索をやめる',
                  onTap: () {
                    controller.clear();
                    onChanged();
                  },
                ),
        ),
      ),
    );
  }
}

/// The hits of the search: the breadcrumb of each, and its title.
class _Results extends StatelessWidget {
  const _Results({required this.hits, required this.onOpen});

  final List<SettingsHit> hits;
  final ValueChanged<SettingsSearchEntry> onOpen;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    if (hits.isEmpty) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 18),
        child: Text('見つかりませんでした。別のことばで試してください（「トークン」「通知」「上限」など）。', style: ts(context, 11, color: c.muted, height: 1.6)),
      );
    }
    return ArceCard(
      padding: EdgeInsets.zero,
      child: Column(
        children: [
          for (var i = 0; i < hits.length; i++)
            InkWell(
              key: ValueKey('settings-hit-$i'),
              onTap: () => onOpen(hits[i].entry),
              child: Container(
                width: double.infinity,
                constraints: const BoxConstraints(minHeight: 48),
                padding: const EdgeInsets.fromLTRB(14, 9, 14, 9),
                decoration: BoxDecoration(border: i == hits.length - 1 ? null : Border(bottom: BorderSide(color: c.line))),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(settingsBreadcrumb(hits[i].entry.sectionId), style: ts(context, 10, color: c.accent, weight: FontWeight.w700)),
                    const SizedBox(height: 2),
                    Text(hits[i].entry.title, style: ts(context, 12, weight: FontWeight.w600, height: 1.4)),
                  ],
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// The six pages as a list of rows (an icon, the name, what is in it).
class _PageList extends StatelessWidget {
  const _PageList({required this.onOpen});

  final ValueChanged<String> onOpen;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return ArceCard(
      padding: EdgeInsets.zero,
      child: Column(
        children: [
          for (var i = 0; i < settingsPages.length; i++)
            InkWell(
              key: ValueKey('settings-page-${settingsPages[i].id}'),
              onTap: () => onOpen(settingsPages[i].id),
              child: Container(
                constraints: const BoxConstraints(minHeight: 64),
                padding: const EdgeInsets.fromLTRB(14, 10, 10, 10),
                decoration: BoxDecoration(border: i == settingsPages.length - 1 ? null : Border(bottom: BorderSide(color: c.line))),
                child: Row(
                  children: [
                    Container(
                      width: 36,
                      height: 36,
                      decoration: BoxDecoration(color: c.surface2, border: Border.all(color: c.line), borderRadius: BorderRadius.circular(ArceColors.radius)),
                      alignment: Alignment.center,
                      child: ArceIcon(settingsPages[i].icon, size: 18, color: c.accent),
                    ),
                    const SizedBox(width: 12),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(settingsPages[i].title, style: ts(context, 13, weight: FontWeight.w700, height: 1.35)),
                          const SizedBox(height: 2),
                          Text(settingsPages[i].hint, style: ts(context, 10.5, color: c.muted, height: 1.4)),
                        ],
                      ),
                    ),
                    ArceIcon(ArceSvg.chevronRight, size: 16, color: c.muted),
                  ],
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// The top of a page: the way back, and which page it is.
class _PageHeader extends StatelessWidget {
  const _PageHeader({required this.page, required this.onBack});

  final SettingsPageDef page;
  final VoidCallback onBack;

  @override
  Widget build(BuildContext context) {
    final c = context.c;
    return Padding(
      padding: const EdgeInsets.only(bottom: 10),
      child: Row(
        children: [
          IconTap(key: const ValueKey('settings-back'), svg: ArceSvg.chevronLeft, tooltip: '設定の一覧へ戻る', onTap: onBack),
          const SizedBox(width: 6),
          Container(
            width: 32,
            height: 32,
            decoration: BoxDecoration(color: c.surface2, border: Border.all(color: c.line), borderRadius: BorderRadius.circular(ArceColors.radius)),
            alignment: Alignment.center,
            child: ArceIcon(page.icon, size: 16, color: c.accent),
          ),
          const SizedBox(width: 10),
          Expanded(child: Text(page.title, style: ts(context, 16, weight: FontWeight.w700))),
        ],
      ),
    );
  }
}
