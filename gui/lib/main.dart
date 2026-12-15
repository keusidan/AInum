import 'package:flutter/material.dart';
import 'package:http/http.dart' as http;

import 'app.dart';
import 'services/local_server.dart';

Future<void> main() async {
  void start() {
    WidgetsFlutterBinding.ensureInitialized();
    runApp(const Bootstrap());
  }

  // the browser version served by `ainum web` sends its requests through that command line
  final server = await LocalServer.detect();
  if (server == null) {
    start();
  } else {
    http.runWithClient(start, server.client);
  }
}
