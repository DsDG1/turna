// Dart imports:
import 'dart:convert';

// Package imports:
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

// Project imports:
import 'package:turna/application/ai/engine/ai_engine_config.dart';
import 'package:turna/application/ai/engine/ai_http_client.dart';
import 'package:turna/application/ai/engine/ai_provider_preset.dart';
import 'package:turna/core/endpoint_url_policy.dart';

EndpointUrlCheck _releasePolicy(String raw) =>
    EndpointUrlPolicy.normalizeForBuild(raw, debugBuild: false);

EndpointUrlCheck _debugPolicy(String raw) =>
    EndpointUrlPolicy.normalizeForBuild(raw, debugBuild: true);

AiEngineConfig _customConfig(String baseUrl) => AiEngineConfig(
      preset: kCustomPreset,
      customBaseUrl: baseUrl,
      apiKey: 'sk-super-secret-bearer-token',
      modelChat: 'gpt-test',
      modelJson: 'gpt-test',
    );

http.Response _okChatResponse() {
  final body = jsonEncode({
    'model': 'gpt-test',
    'choices': [
      {
        'message': {'role': 'assistant', 'content': 'ok'},
      },
    ],
  });
  return http.Response.bytes(
    utf8.encode(body),
    200,
    headers: {'content-type': 'application/json; charset=utf-8'},
  );
}

void main() {
  group('AiHttpClient endpoint policy enforcement (release mode)', () {
    test('postJson rejects remote http:// before invoking client.send',
        () async {
      var sendCount = 0;
      final client = AiHttpClient.withClient(
        MockClient((_) async {
          sendCount++;
          return _okChatResponse();
        }),
        normalizeEndpoint: _releasePolicy,
      );

      await expectLater(
        client.postJson(
          config: _customConfig('http://example.invalid/v1'),
          model: 'gpt-test',
          messages: const [
            {'role': 'user', 'content': 'hi'},
          ],
        ),
        throwsA(
          isA<AiInsecureEndpointException>().having(
            (e) => e.problem,
            'problem',
            EndpointUrlProblem.httpsRequired,
          ),
        ),
      );
      expect(sendCount, 0,
          reason: 'client.send must never be called for an insecure endpoint');
    });

    test('postStream rejects remote http:// before invoking client.send',
        () async {
      var sendCount = 0;
      final client = AiHttpClient.withClient(
        MockClient((_) async {
          sendCount++;
          return _okChatResponse();
        }),
        normalizeEndpoint: _releasePolicy,
      );

      await expectLater(
        client.postStream(
          config: _customConfig('http://example.invalid/v1'),
          model: 'gpt-test',
          messages: const [
            {'role': 'user', 'content': 'hi'},
          ],
        ).drain<void>(),
        throwsA(
          isA<AiInsecureEndpointException>().having(
            (e) => e.problem,
            'problem',
            EndpointUrlProblem.httpsRequired,
          ),
        ),
      );
      expect(sendCount, 0);
    });

    test('probeConnection rejects remote http:// before invoking client.send',
        () async {
      var sendCount = 0;
      final client = AiHttpClient.withClient(
        MockClient((_) async {
          sendCount++;
          return _okChatResponse();
        }),
        normalizeEndpoint: _releasePolicy,
      );

      await expectLater(
        client.probeConnection(_customConfig('http://example.invalid/v1')),
        throwsA(
          isA<AiInsecureEndpointException>().having(
            (e) => e.problem,
            'problem',
            EndpointUrlProblem.httpsRequired,
          ),
        ),
      );
      expect(sendCount, 0);
    });

    test(
        'rejects non-HTTP schemes across postJson, postStream, probeConnection',
        () async {
      var sendCount = 0;
      final client = AiHttpClient.withClient(
        MockClient((_) async {
          sendCount++;
          return _okChatResponse();
        }),
        normalizeEndpoint: _releasePolicy,
      );

      for (final badUrl in const [
        'ftp://example.invalid/v1',
        'file:///etc/passwd',
        'javascript:alert(1)',
      ]) {
        final cfg = _customConfig(badUrl);
        await expectLater(
          client.postJson(
            config: cfg,
            model: 'gpt-test',
            messages: const [
              {'role': 'user', 'content': 'hi'},
            ],
          ),
          throwsA(
            isA<AiInsecureEndpointException>().having(
              (e) => e.problem,
              'problem',
              EndpointUrlProblem.unsupportedScheme,
            ),
          ),
        );
        await expectLater(
          client.postStream(
            config: cfg,
            model: 'gpt-test',
            messages: const [
              {'role': 'user', 'content': 'hi'},
            ],
          ).drain<void>(),
          throwsA(isA<AiInsecureEndpointException>()),
        );
        await expectLater(
          client.probeConnection(cfg),
          throwsA(isA<AiInsecureEndpointException>()),
        );
      }
      expect(sendCount, 0);
    });

    test('preserves loopback http:// endpoints in release mode', () async {
      for (final loopbackUrl in const [
        'http://localhost:11434/v1',
        'http://127.0.0.1:11434/v1',
        'http://[::1]:11434/v1',
        'http://0.0.0.0:11434/v1',
      ]) {
        var sendCount = 0;
        final client = AiHttpClient.withClient(
          MockClient((request) async {
            sendCount++;
            expect(
              request.headers['Authorization'],
              'Bearer sk-super-secret-bearer-token',
            );
            return _okChatResponse();
          }),
          normalizeEndpoint: _releasePolicy,
        );

        final body = await client.postJson(
          config: _customConfig(loopbackUrl),
          model: 'gpt-test',
          messages: const [
            {'role': 'user', 'content': 'hi'},
          ],
        );
        expect(body['model'], 'gpt-test');
        expect(sendCount, 1, reason: '$loopbackUrl must remain reachable');
      }
    });

    test('allows https:// custom endpoints in release mode', () async {
      var sendCount = 0;
      final client = AiHttpClient.withClient(
        MockClient((_) async {
          sendCount++;
          return _okChatResponse();
        }),
        normalizeEndpoint: _releasePolicy,
      );

      final probe = await client.probeConnection(
        _customConfig('https://api.example.com/v1'),
      );
      expect(probe.ok, isTrue);
      expect(sendCount, 1);
    });

    test('debug mode still permits remote http:// endpoints', () async {
      var sendCount = 0;
      final client = AiHttpClient.withClient(
        MockClient((_) async {
          sendCount++;
          return _okChatResponse();
        }),
        normalizeEndpoint: _debugPolicy,
      );

      final body = await client.postJson(
        config: _customConfig('http://example.invalid/v1'),
        model: 'gpt-test',
        messages: const [
          {'role': 'user', 'content': 'hi'},
        ],
      );
      expect(body['model'], 'gpt-test');
      expect(sendCount, 1);
    });

    test('AiInsecureEndpointException.toString never echoes URLs or keys', () {
      const error =
          AiInsecureEndpointException(EndpointUrlProblem.httpsRequired);
      final text = error.toString();
      expect(text, isNot(contains('http://')));
      expect(text, isNot(contains('Bearer')));
      expect(text, isNot(contains('sk-')));
    });
  });
}
