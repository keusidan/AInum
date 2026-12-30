import 'package:arce_ai/services/app_server.dart';
import 'package:arce_ai/services/at_mention.dart';
import 'package:flutter_test/flutter_test.dart';

import 'cli_chat_test.dart' show TurnServer;

void main() {
  test('COMP-054 the @ being typed: at the start or after a space, up to the caret, with no space in it', () {
    expect(AtMention.at('@src', 4)?.query, 'src');
    expect(AtMention.at('look at @src/ma', 15)?.start, 8);
    expect(AtMention.at('look at @src/ma', 15)?.query, 'src/ma');
    expect(AtMention.at('look at @', 9)?.query, '');
    expect(AtMention.at('mail me@example.com', 19), isNull, reason: 'an @ inside a word is no file');
    expect(AtMention.at('@src done', 9), isNull, reason: 'a space ended it');
    expect(AtMention.at('', 0), isNull);
    // the caret is in the middle: what is after it stays
    final m = AtMention.at('see @sr and more', 7)!;
    expect(m.replace('see @sr and more', 7, 'src/main.rs'), ('see @src/main.rs and more', 17));
    expect(AtMention.at('@READ', 5)!.replace('@READ', 5, 'README.md'), ('@README.md ', 11));
  });

  test('COMP-054 the files are asked of the command line in the working folder', () async {
    final server = TurnServer();
    final client = await AppServerClient.open(server);
    addTearDown(client.close);
    server.methods['files/list'] = (p) => {
          'files': ['src/main.rs', 'src/lib.rs'],
          'truncated': false,
        };
    expect(await client.listFiles(cwd: '/w', query: 'src'), ['src/main.rs', 'src/lib.rs']);
    expect(server.callsOf('files/list').single['params'], {'cwd': '/w', 'query': 'src', 'limit': 20});
  });
}
