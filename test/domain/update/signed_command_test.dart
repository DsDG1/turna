import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/domain/update/signed_command.dart';

void main() {
  Map<String, dynamic> validPayload() => <String, dynamic>{
        'format': 'turna-command/1',
        'commandId': '0123456789abcdef0123456789abcdef',
        'rolloutId': 'rollout-42',
        'scopeKey': 'group:alpha.v1',
        'seq': 7,
        'channel': 'prod',
        'action': 'applyRelease',
        'issuedAt': '2026-12-01T10:00:00+02:00',
        'notBefore': '2026-12-01T10:00:00Z',
        'expiresAt': '2026-12-02T10:00:00Z',
        'minRuntimeSchema': 1,
        'releaseId': 123,
        'manifestSha256':
            '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef',
      };

  List<int> bytesOf(Map<String, dynamic> map) => utf8.encode(jsonEncode(map));

  Map<String, dynamic> envelopeJson({Object? payloadOverride}) {
    final raw = payloadOverride is List<int>
        ? payloadOverride
        : bytesOf(validPayload());
    return <String, dynamic>{
      'format': 'turna-signed-command/1',
      'keyId': 'key-1',
      'alg': 'ed25519',
      'payload': base64Url.encode(raw).replaceAll('=', ''),
      'sig': base64Url.encode(Uint8List(64)).replaceAll('=', ''),
    };
  }

  test('parses valid applyRelease envelope and payload with typed fields', () {
    final env = parseSignedCommandEnvelope(envelopeJson());
    expect(env.format, 'turna-signed-command/1');
    expect(env.keyId, 'key-1');
    expect(env.alg, 'ed25519');
    expect(env.algorithm, 'ed25519');
    expect(env.signatureBytes.length, 64);
    expect(env.signature, env.signatureBytes);
    expect(utf8.decode(env.payloadBytes), jsonEncode(validPayload()));
    expect(env.toJson()['format'], 'turna-signed-command/1');
    expect(parseSignedCommandEnvelopeString(env.toJsonString()).keyId, 'key-1');

    final cmd = parseCommandPayload(env.payloadBytes);
    expect(cmd.commandId, '0123456789abcdef0123456789abcdef');
    expect(cmd.rolloutId, 'rollout-42');
    expect(cmd.scopeKey, 'group:alpha.v1');
    expect(cmd.seq, 7);
    expect(cmd.channel, ReleaseChannel.prod);
    expect(cmd.channelId, 'prod');
    expect(cmd.action, CommandAction.applyRelease);
    expect(cmd.issuedAt.isUtc, isTrue);
    expect(cmd.issuedAt.toIso8601String(), '2026-12-01T08:00:00.000Z');
    expect(cmd.releaseId, 123);
    expect(cmd.minBuild, isNull);
    expect(cmd.requires, isEmpty);
  });

  test('parses valid cancelPending command and optional defaults', () {
    final payload = validPayload()
      ..['action'] = 'cancelPending'
      ..['targetCommandId'] = 'uuid-0123456789-abcdef'
      ..['channel'] = 'dev'
      ..remove('releaseId')
      ..remove('manifestSha256')
      ..remove('minRuntimeSchema')
      ..['requires'] = <dynamic>['surface:homeInline@1', 'flag:foo-bar@2'];
    final cmd = parseCommandPayload(bytesOf(payload));
    expect(cmd.action, CommandAction.cancelPending);
    expect(cmd.targetCommandId, 'uuid-0123456789-abcdef');
    expect(cmd.channel, ReleaseChannel.dev);
    expect(cmd.minRuntimeSchema, 0);
    expect(cmd.requires, hasLength(2));
  });

  test('rejects malformed envelope fields and size cap', () {
    final badFormat = envelopeJson()..['format'] = 'turna-release/1';
    expect(
      () => parseSignedCommandEnvelope(badFormat),
      throwsA(isA<FormatException>()),
    );
    final badAlg = envelopeJson()..['alg'] = 'rsa';
    expect(
      () => parseSignedCommandEnvelope(badAlg),
      throwsA(isA<FormatException>()),
    );
    final badSig = envelopeJson()..['sig'] = base64Url.encode(Uint8List(63));
    expect(
      () => parseSignedCommandEnvelope(badSig),
      throwsA(isA<FormatException>()),
    );
    final badKeyId = envelopeJson()..['keyId'] = 'bad key id!';
    expect(
      () => parseSignedCommandEnvelope(badKeyId),
      throwsA(isA<FormatException>()),
    );
    expect(
      () => parseSignedCommandEnvelope('[]'),
      throwsA(isA<FormatException>()),
    );
    expect(
      () => parseSignedCommandEnvelope('not json'),
      throwsA(isA<FormatException>()),
    );
    expect(
      () => parseSignedCommandEnvelope(<dynamic, dynamic>{1: 'x'}),
      throwsA(isA<FormatException>()),
    );

    final oversizedOuter = envelopeJson()..['padding'] = 'x' * 70000;
    final bigJson = jsonEncode(oversizedOuter);
    expect(utf8.encode(bigJson).length, greaterThan(65536));
    expect(
      () => parseSignedCommandEnvelopeString(bigJson),
      throwsA(isA<SignedCommandFormatException>()),
    );
    expect(
      () => parseSignedCommandEnvelope(bigJson),
      throwsA(isA<FormatException>()),
    );
    expect(
      () => parseSignedCommandEnvelope(
        envelopeJson(),
        maxBytes: 50,
      ),
      throwsA(isA<FormatException>()),
    );
  });

  test('strict field validation rejects schema violations', () {
    void expectRejected(
        Map<String, dynamic> Function(Map<String, dynamic>) mutate) {
      final map = validPayload();
      final mutated = mutate(map);
      expect(
        () => parseCommandPayload(bytesOf(mutated)),
        throwsA(isA<FormatException>()),
      );
    }

    expectRejected((m) => m..['format'] = 'turna-release/1');
    expectRejected((m) => m..['issuedAt'] = '2026-12-01T10:00:00');
    expectRejected((m) => m..['notBefore'] = '2026-12-01T10:00:00.000');
    expectRejected((m) => m..['expiresAt'] = 'not-a-date');
    expectRejected((m) => m..['seq'] = 0);
    expectRejected((m) => m..['seq'] = -3);
    expectRejected((m) => m..['seq'] = '7');
    // 7.0 written via JSON text decodes as double in Dart; must reject.
    final doubleSeqJson =
        jsonEncode(validPayload()).replaceFirst('"seq":7', '"seq":7.5');
    expect(
      () => parseCommandPayload(utf8.encode(doubleSeqJson)),
      throwsA(isA<FormatException>()),
    );
    final wholeDoubleSeqJson =
        jsonEncode(validPayload()).replaceFirst('"seq":7', '"seq":7.0');
    expect(
      () => parseCommandPayload(utf8.encode(wholeDoubleSeqJson)),
      throwsA(isA<FormatException>()),
    );

    expectRejected((m) => m..['commandId'] = 'short');
    expectRejected((m) => m..['commandId'] = 'has spaces or \$symbols 12345');
    expectRejected((m) => m..['rolloutId'] = '');
    expectRejected((m) => m..['scopeKey'] = 'bad scope key with spaces');
    expectRejected((m) => m..['scopeKey'] = 'x' * 129);
    expectRejected((m) => m..['channel'] = 'beta');
    expectRejected((m) => m..['action'] = 'reboot');
    expectRejected((m) => m..['minRuntimeSchema'] = -1);
    expectRejected((m) => m..['minRuntimeSchema'] = '1');
    expectRejected((m) => m..['minBuild'] = -1);
    expectRejected((m) => m..['minBuild'] = '100');
    expectRejected((m) => m..['releaseId'] = '123');
    expectRejected((m) => m..['releaseId'] = 0);
    expectRejected((m) => m..['manifestSha256'] = 'ABC123');
    expectRejected(
      (m) => m
        ..['manifestSha256'] =
            '0123456789abcdef0123456789abcdef0123456789abcdef0123456789ABCDEF',
    );
    expectRejected((m) => m..['requires'] = <dynamic>['no-colon-separator']);
    expectRejected(
      (m) => m..['requires'] = List<dynamic>.filled(33, 'a:b'),
    );
    expectRejected((m) => m..['requires'] = 'surface:x@1');

    final cancelWithoutTarget = validPayload()..['action'] = 'cancelPending';
    expect(
      () => parseCommandPayload(bytesOf(cancelWithoutTarget)),
      throwsA(isA<FormatException>()),
    );
    final badTarget = validPayload()
      ..['action'] = 'cancelPending'
      ..['targetCommandId'] = 'abc';
    expect(
      () => parseCommandPayload(bytesOf(badTarget)),
      throwsA(isA<FormatException>()),
    );
  });

  test(
      'domain separation: release payload and command payload never cross-parse',
      () {
    final releaseLike = <String, dynamic>{
      'format': 'turna-release/1',
      'channel': 'prod',
      'releaseId': 5,
    };
    expect(
      () => parseCommandPayload(bytesOf(releaseLike)),
      throwsA(isA<FormatException>()),
    );
    expect(
      () => parseReleaseManifest(Uint8List.fromList(bytesOf(validPayload()))),
      throwsA(isA<ReleaseManifestException>()),
    );
  });

  test(
      'validateCommandForDevice checks window, channel, schema, build and caps',
      () {
    final base = validPayload()
      ..['notBefore'] = '2026-12-01T10:00:00Z'
      ..['expiresAt'] = '2026-12-01T11:00:00Z'
      ..['minRuntimeSchema'] = 3
      ..['minBuild'] = 100
      ..['requires'] = <dynamic>['surface:homeInline@1'];
    final cmd = parseCommandPayload(bytesOf(base));
    final now = DateTime.parse('2026-12-01T10:30:00Z');

    expect(
      validateCommandForDevice(
        cmd,
        expectedChannelId: 'prod',
        currentRuntimeSchema: 3,
        currentBuildNumber: 101,
        deviceCapabilities: {'surface:homeInline@1'},
        now: now,
      ),
      isEmpty,
    );

    expect(
      validateCommandForDevice(
        cmd,
        expectedChannelId: 'dev',
        currentRuntimeSchema: 2,
        currentBuildNumber: 99,
        deviceCapabilities: const {},
        now: now,
      ),
      containsAll(
        <String>[
          'wrong_channel',
          'min_runtime_schema',
          'min_build',
          'requires'
        ],
      ),
    );
    expect(
      validateCommandForDevice(
        cmd,
        expectedChannelId: 'prod',
        currentRuntimeSchema: 5,
        currentBuildNumber: 99,
        deviceCapabilities: const {},
        now: now,
      ),
      contains('min_build'),
    );

    final early =
        DateTime.parse('2026-12-01T09:57:00Z'); // 3 min before nb, skew 2m
    expect(
      validateCommandForDevice(
        cmd,
        expectedChannelId: 'prod',
        currentRuntimeSchema: 3,
        currentBuildNumber: 100,
        deviceCapabilities: {'surface:homeInline@1'},
        now: early,
      ),
      contains('not_yet_valid'),
    );
    final withinSkewEarly = DateTime.parse('2026-12-01T09:59:00Z');
    expect(
      validateCommandForDevice(
        cmd,
        expectedChannelId: 'prod',
        currentRuntimeSchema: 3,
        currentBuildNumber: 100,
        deviceCapabilities: {'surface:homeInline@1'},
        now: withinSkewEarly,
      ),
      isEmpty,
    );
    final late = DateTime.parse('2026-12-01T11:02:01Z');
    expect(
      validateCommandForDevice(
        cmd,
        expectedChannelId: 'prod',
        currentRuntimeSchema: 3,
        currentBuildNumber: 100,
        deviceCapabilities: {'surface:homeInline@1'},
        now: late,
      ),
      contains('expired'),
    );
  });
}
