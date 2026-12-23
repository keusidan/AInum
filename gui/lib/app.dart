import 'dart:async';

import 'package:flutter/material.dart';

import 'services/app_controller.dart';
import 'services/app_server.dart';
import 'services/error_hooks.dart';
import 'services/host.dart';
import 'services/sharing_service.dart';
import 'ui/app_scope.dart';
import 'ui/shell.dart';
import 'ui/theme.dart';
import 'ui/widgets.dart';

/// Starts the app: loads settings, conversations and models, then shows the interface.
class Bootstrap extends StatefulWidget {
  const Bootstrap({super.key});

  @override
  State<Bootstrap> createState() => _BootstrapState();
}

class _BootstrapState extends State<Bootstrap> {
  late Future<AppController> _app = _start();

  Future<AppController> _start() => AppController.create().then((app) {
    // errors nobody caught are reported (only in the app itself: tests have their own handlers)
    installErrorHooks((error, stack) => app.reportProblem('crash', '$error', error: error, stack: stack));
    // the sharing page's backend (guest and owner side); a failure here must not stop the app
    unawaited(SharingService.install(app).then<void>((_) {}, onError: (Object e, StackTrace s) => app.reportProblem('sharing', '$e', error: e, stack: s)));
    // the browser version says in the console that it started (its CI check reads this line)
    if (Host.web) debugPrint('AInum: ready');
    return app;
  }, onError: (Object e, StackTrace s) {
    if (Host.web) debugPrint('AInum: could not start: $e\n$s');
    Error.throwWithStackTrace(e, s);
  });

  /// The command line did not start: what happened, what to do, and a way to try again.
  Widget _cliTrouble(AppServerStartError error) => Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          const Text('コマンドラインを起動できませんでした', style: TextStyle(fontSize: 18, fontWeight: FontWeight.w600)),
          const SizedBox(height: 16),
          SelectableText(error.cause, textAlign: TextAlign.center),
          if (error.path != null) ...[
            const SizedBox(height: 8),
            SelectableText(error.path!, textAlign: TextAlign.center, style: const TextStyle(fontSize: 12)),
          ],
          const SizedBox(height: 16),
          SelectableText(error.fix, textAlign: TextAlign.center),
          const SizedBox(height: 24),
          FilledButton(
            onPressed: () => setState(() => _app = _start()),
            child: const Text('もう一度試す'),
          ),
        ],
      );

  @override
  Widget build(BuildContext context) => FutureBuilder<AppController>(
        future: _app,
        builder: (context, snapshot) {
          final app = snapshot.data;
          if (app != null) return ArceApp(app: app);
          return MaterialApp(
            debugShowCheckedModeBanner: false,
            title: 'AInum',
            theme: buildTheme(Brightness.light),
            darkTheme: buildTheme(Brightness.dark),
            home: Scaffold(
              body: Center(
                child: snapshot.hasError
                    ? Padding(
                        padding: const EdgeInsets.all(24),
                        child: snapshot.error is AppServerStartError
                            ? _cliTrouble(snapshot.error! as AppServerStartError)
                            : Text('起動できませんでした\n\n${snapshot.error}', textAlign: TextAlign.center),
                      )
                    : const BrandMark(size: 64),
              ),
            ),
          );
        },
      );
}

class ArceApp extends StatefulWidget {
  const ArceApp({super.key, required this.app});
  final AppController app;

  @override
  State<ArceApp> createState() => _ArceAppState();
}

class _ArceAppState extends State<ArceApp> with WidgetsBindingObserver {
  AppController get app => widget.app;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  // a notification is for the user who is not looking: the app is in front only while it is resumed
  @override
  void didChangeAppLifecycleState(AppLifecycleState state) => app.inForeground = state == AppLifecycleState.resumed;

  @override
  Widget build(BuildContext context) => ArceScope(
        app: app,
        child: ListenableBuilder(
          listenable: app.settings,
          builder: (context, _) => MaterialApp(
            debugShowCheckedModeBanner: false,
            title: 'AInum',
            themeMode: app.settings.value.theme,
            theme: buildTheme(Brightness.light, theme: app.settings.value.themeName),
            darkTheme: buildTheme(Brightness.dark, theme: app.settings.value.themeName),
            // the text size of the settings comes on top of the system's own
            builder: (context, child) {
              final media = MediaQuery.of(context);
              final system = media.textScaler.scale(14) / 14;
              return MediaQuery(
                data: media.copyWith(textScaler: TextScaler.linear(system * app.settings.value.fontScale)),
                child: child!,
              );
            },
            home: const AppShell(),
          ),
        ),
      );
}

