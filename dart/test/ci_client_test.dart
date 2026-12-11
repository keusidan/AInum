import 'dart:convert';

import 'package:arce_ai_base/services.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:test/test.dart';

void main() {
  test('CiClient requires an explicit or configured owner/repo', () async {
    final client = CiClient(token: '');
    await expectLater(client.runs(), throwsA(isA<CiException>()));
    await expectLater(
      client.runs(repository: 'invalid-without-slash'),
      throwsA(isA<CiException>()),
    );
    await expectLater(
      client.runs(repository: 'a/b/c'),
      throwsA(isA<CiException>()),
    );
  });

  test(
    'CiClient queries runs and jobs for configured or overridden repository',
    () async {
      final urls = <Uri>[];
      final mock = MockClient((request) async {
        urls.add(request.url);
        if (request.url.path.endsWith('/runs')) {
          return http.Response(
            jsonEncode({
              'workflow_runs': [
                {
                  'id': 123,
                  'name': 'CI',
                  'head_branch': 'main',
                  'head_sha': 'abcdef1234567890',
                  'event': 'push',
                  'status': 'completed',
                  'conclusion': 'success',
                  'created_at': '2026-11-22T00:00:00Z',
                  'html_url':
                      'https://github.com/example/repo/actions/runs/123',
                },
              ],
            }),
            200,
          );
        }
        return http.Response(
          jsonEncode({
            'jobs': [
              {
                'name': 'test',
                'status': 'completed',
                'conclusion': 'failure',
                'steps': [
                  {'name': 'Run tests', 'conclusion': 'failure'},
                ],
              },
            ],
          }),
          200,
        );
      });

      final client = CiClient(
        token: 'tok',
        owner: 'example',
        repo: 'base',
        client: mock,
      );
      final runs = await client.runs(branch: 'main', limit: 5);
      expect(urls.single.path, '/repos/example/base/actions/runs');
      expect(urls.single.queryParameters['branch'], 'main');
      expect(runs.single.shortSha, 'abcdef1');
      expect(runs.single.describe(), contains('success'));

      final jobs = await client.jobs(123, repository: 'other/proj');
      expect(urls.last.path, '/repos/other/proj/actions/runs/123/jobs');
      expect(jobs.single.failed, isTrue);
      expect(jobs.single.describe(), contains('Run tests'));
    },
  );
}
