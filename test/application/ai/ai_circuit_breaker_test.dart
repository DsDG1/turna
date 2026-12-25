import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:turna/application/ai/engine/ai_engine_config.dart';
import 'package:turna/application/ai/engine/ai_http_client.dart';
import 'package:turna/application/ai/engine/ai_provider_preset.dart';
import 'package:turna/application/ai/engine/circuit_breaker.dart';

void main() {
  test('circuit opens after failures, allows one half-open probe, recovers',
      () {
    var now = DateTime(2026, 1, 1);
    final breaker = CircuitBreaker(
      failureThreshold: 2,
      cooldown: const Duration(seconds: 30),
      now: () => now,
    );
    expect(breaker.state, CircuitState.closed);
    breaker.beforeRequest();
    breaker.recordFailure();
    breaker.beforeRequest();
    breaker.recordFailure();
    expect(breaker.state, CircuitState.open);
    expect(
      () => breaker.beforeRequest(),
      throwsA(isA<CircuitBreakerOpenException>()),
    );

    now = now.add(const Duration(seconds: 30));
    expect(breaker.state, CircuitState.halfOpen);
    breaker.beforeRequest();
    expect(
      () => breaker.beforeRequest(),
      throwsA(isA<CircuitBreakerOpenException>()),
    );
    breaker.recordSuccess();
    expect(breaker.state, CircuitState.closed);
  });

  test('AiHttpClient opens circuit after retries exhaust on 5xx', () async {
    final seenRequestIds = <String?>[];
    final mock = MockClient((request) async {
      seenRequestIds.add(request.headers['X-Request-ID']);
      return http.Response(
        '{"error":"down"}',
        503,
        headers: {'content-type': 'application/json'},
      );
    });
    final client = AiHttpClient.withClient(
      mock,
      circuitBreaker: CircuitBreaker(
        failureThreshold: 3,
        cooldown: const Duration(minutes: 1),
      ),
    );
    const config = AiEngineConfig(
      preset: kCustomPreset,
      customBaseUrl: 'http://127.0.0.1:9/v1',
      apiKey: 'sk-test',
      modelChat: 'gpt-test',
      modelJson: 'gpt-test',
    );

    await expectLater(
      client.postJson(
        config: config,
        model: 'gpt-test',
        messages: const [
          {'role': 'user', 'content': 'hi'}
        ],
      ),
      throwsA(isA<AiHttpError>()),
    );
    expect(seenRequestIds, isNotEmpty);
    expect(
      seenRequestIds.every((id) => id != null && id.startsWith('ai-')),
      isTrue,
    );

    await expectLater(
      client.postJson(
        config: config,
        model: 'gpt-test',
        messages: const [
          {'role': 'user', 'content': 'hi'}
        ],
      ),
      throwsA(isA<CircuitBreakerOpenException>()),
    );
  });
}
