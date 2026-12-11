import 'dart:convert';

import 'package:arce_ai_base/src/ai/openai_compatible.dart';
import 'package:arce_ai_base/src/ai/provider.dart';
import 'package:arce_ai_base/src/ai/provider_config.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:test/test.dart';

void main() {
  test('a model\'s service_tier is kept, read from either spelling, and only a plain word is taken', () {
    const flex = ModelConfig(
      id: 'openai/gpt-5-mini',
      name: 'flex',
      serviceTier: 'flex',
    );
    expect(ModelConfig.fromJson(flex.toJson()).serviceTier, 'flex');
    expect(
      ModelConfig.fromJson({'id': 'm', 'service_tier': 'Priority'}).serviceTier,
      'priority',
    );
    expect(
      ModelConfig.fromJson({'id': 'm', 'serviceTier': 'flex"; drop'})
          .serviceTier,
      '',
    );
    expect(
      const ModelConfig(id: 'm', name: 'm').toJson(),
      isNot(contains('serviceTier')),
    );
    expect(flex.copyWith(name: 'x').serviceTier, 'flex');
  });

  test('the request carries service_tier for that model, and the provider\'s own body still wins', () async {
    Map<String, Object?>? sent;
    final client = MockClient.streaming((request, body) async {
      sent = jsonDecode(
        utf8.decode(await body.expand((b) => b).toList()),
      ) as Map<String, Object?>;
      return http.StreamedResponse(
        Stream.value(utf8.encode('data: [DONE]\n\n')),
        200,
        headers: const {'content-type': 'text/event-stream'},
        request: request,
      );
    });
    OpenAiCompatibleProvider make(
      String tier, {
      Map<String, Object?> body = const {},
    }) => OpenAiCompatibleProvider(
      id: 'p',
      label: 'p',
      baseUrl: 'https://api.example/v1',
      model: 'gpt-5-mini',
      modelConfig: ModelConfig(id: 'gpt-5-mini', name: 'g', serviceTier: tier),
      body: body,
      client: client,
    );
    const request = AiRequest(messages: [AiMessage(AiRole.user, text: 'hi')]);
    await make('flex').stream(request).toList();
    expect(sent!['service_tier'], 'flex');
    await make('').stream(request).toList();
    expect(sent!.containsKey('service_tier'), isFalse);
    await make(
      'flex',
      body: {'service_tier': 'default'},
    ).stream(request).toList();
    expect(
      sent!['service_tier'],
      'default',
      reason: 'the provider\'s extra fields come last',
    );
  });
}
