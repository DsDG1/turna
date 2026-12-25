import 'dart:convert';
import 'dart:typed_data';

import 'package:crypto/crypto.dart' as crypto;
import 'package:flutter_test/flutter_test.dart';
import 'package:turna/core/crypto/ed25519.dart';
import 'package:turna/domain/update/signed_command.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/service/remote_update/ed25519_verifier.dart';

import '../../helpers/update_fixtures.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('verifies an RFC 8032 envelope with a pinned key id', () {
    final publicKey = _hex(
      'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a',
    );
    final signature = _hex(
      'e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155'
      '5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b',
    );
    final verifier = ReleaseSignatureVerifier(
      UpdatePublicKeys({'rfc1': publicKey}),
    );
    final envelope = SignedReleaseEnvelope(
      format: kReleaseManifestFormat,
      keyId: 'rfc1',
      algorithm: 'ed25519',
      payloadBytes: Uint8List(0),
      signature: signature,
    );
    expect(verifier.verify(envelope), isTrue);
    expect(
      verifier.verify(
        SignedReleaseEnvelope(
          format: envelope.format,
          keyId: 'other',
          algorithm: envelope.algorithm,
          payloadBytes: envelope.payloadBytes,
          signature: envelope.signature,
        ),
      ),
      isFalse,
    );
  });

  test('fixture envelope verifies and tampering is rejected', () async {
    final verifier = ReleaseSignatureVerifier(testUpdatePublicKeys());
    final envelope = await loadFixtureEnvelope('dev_release_1.json');
    expect(verifier.verify(envelope), isTrue);

    final tamperedPayload = Uint8List.fromList(envelope.payloadBytes);
    tamperedPayload[0] = tamperedPayload[0] ^ 0x01;
    expect(
      verifier.verify(
        SignedReleaseEnvelope(
          format: envelope.format,
          keyId: envelope.keyId,
          algorithm: envelope.algorithm,
          payloadBytes: tamperedPayload,
          signature: envelope.signature,
        ),
      ),
      isFalse,
    );
  });

  test('public key define parsing accepts base64 and rejects junk', () {
    expect(testUpdatePublicKeys().isEmpty, isFalse);
    expect(UpdatePublicKeys.fromDefine(null).isEmpty, isTrue);
    expect(
      () => UpdatePublicKeys.fromDefine('bad-key'),
      throwsA(isA<FormatException>()),
    );
    expect(
      () => UpdatePublicKeys.fromDefine('k:notbase64!'),
      throwsA(isA<FormatException>()),
    );
    final encoded = base64.encode(Uint8List(32));
    expect(UpdatePublicKeys.fromDefine('k:$encoded').keys, hasLength(1));
  });

  group('command signature verification and domain separation', () {
    final keyPair = _TestKeyPair(List<int>.generate(32, (i) => i + 1));
    final keys = UpdatePublicKeys({'cmd-key': keyPair.publicKey});

    test(
        'verifies signed command envelope on release verifier and standalone wrapper',
        () async {
      final json = _signedCommandJson(keyPair,
          keyId: 'cmd-key', payload: _commandPayload());
      final envelope = parseSignedCommandEnvelope(json);
      final verifier = ReleaseSignatureVerifier(keys);
      final cmd = await verifier.verifyCommandEnvelope(envelope);
      expect(cmd.commandId, '0123456789abcdef0123456789abcdef');
      expect(cmd.action, CommandAction.cancelPending);
      expect(cmd.seq, 3);
      expect(cmd.targetCommandId, 'abcdef0123456789abcdef01234567');

      final wrapper = CommandSignatureVerifier(keys);
      final cmd2 = await wrapper.verifyCommandEnvelope(envelope);
      expect(cmd2.scopeKey, 'channel:prod');
    });

    test(
        'rejects unknown keyId, bad alg/format, tampered payload and inner format',
        () async {
      final verifier = ReleaseSignatureVerifier(keys);

      final unknownKey = _signedCommandJson(keyPair,
          keyId: 'unknown', payload: _commandPayload());
      await expectLater(
        verifier.verifyCommandEnvelope(parseSignedCommandEnvelope(unknownKey)),
        throwsA(isA<FormatException>()),
      );

      final badAlg = _signedCommandJson(keyPair,
          keyId: 'cmd-key', payload: _commandPayload())
        ..['alg'] = 'hmac';
      expect(() => parseSignedCommandEnvelope(badAlg),
          throwsA(isA<FormatException>()));
      final rawEnvelope = parseSignedCommandEnvelope(_signedCommandJson(keyPair,
          keyId: 'cmd-key', payload: _commandPayload()));
      final wrongAlgEnvelope = SignedCommandEnvelope(
        format: rawEnvelope.format,
        keyId: rawEnvelope.keyId,
        alg: 'hmac',
        payloadBytes: rawEnvelope.payloadBytes,
        signatureBytes: rawEnvelope.signatureBytes,
        payload: rawEnvelope.payload,
        rawJson: rawEnvelope.rawJson,
      );
      await expectLater(
        verifier.verifyCommandEnvelope(wrongAlgEnvelope),
        throwsA(isA<FormatException>()),
      );

      final json = _signedCommandJson(keyPair,
          keyId: 'cmd-key', payload: _commandPayload());
      final envelope = parseSignedCommandEnvelope(json);
      final tamperedBytes = Uint8List.fromList(envelope.payloadBytes)..[0] ^= 1;
      final tampered = SignedCommandEnvelope(
        format: envelope.format,
        keyId: envelope.keyId,
        alg: envelope.alg,
        payloadBytes: tamperedBytes,
        signatureBytes: envelope.signatureBytes,
        payload: envelope.payload,
        rawJson: envelope.rawJson,
      );
      await expectLater(
        verifier.verifyCommandEnvelope(tampered),
        throwsA(isA<FormatException>()),
      );

      // Tamper inner format after signing -> fails signature verification.
      final tamperedFormatPayload = utf8.encode(
          jsonEncode(_commandPayload()..['format'] = 'turna-release/1'));
      final tamperedInnerFormat = SignedCommandEnvelope(
        format: envelope.format,
        keyId: envelope.keyId,
        alg: envelope.alg,
        payloadBytes: tamperedFormatPayload,
        signatureBytes: envelope.signatureBytes,
        payload: envelope.payload,
        rawJson: envelope.rawJson,
      );
      await expectLater(
        verifier.verifyCommandEnvelope(tamperedInnerFormat),
        throwsA(isA<FormatException>()),
      );
    });

    test(
        'domain separation: validly signed release payload fails command parsing',
        () async {
      final releasePayload = <String, dynamic>{
        'format': 'turna-release/1',
        'channel': 'dev',
        'releaseId': 1,
        'issuedAt': '2026-12-01T00:00:00Z',
        'notes': '',
        'minShell': <String, dynamic>{'runtimeSchema': 0},
        'artifacts': <dynamic>[],
      };
      final outer = _signedCommandJson(keyPair,
          keyId: 'cmd-key', payload: releasePayload);
      final envelope = parseSignedCommandEnvelope(outer);
      // Outer signature itself is cryptographically valid over payloadBytes:
      final publicKey = keys['cmd-key']!;
      expect(
          Ed25519.verify(
              envelope.payloadBytes, envelope.signatureBytes, publicKey),
          isTrue);

      // But domain separation inner format check rejects it as a command...
      final verifier = ReleaseSignatureVerifier(keys);
      await expectLater(
        verifier.verifyCommandEnvelope(envelope),
        throwsA(isA<FormatException>()),
      );
      expect(() => parseCommandPayload(envelope.payloadBytes),
          throwsA(isA<FormatException>()));

      // And a signed command payload is rejected by the release parser.
      final commandOuter = _signedCommandJson(keyPair,
          keyId: 'cmd-key', payload: _commandPayload());
      final commandEnvelope = parseSignedCommandEnvelope(commandOuter);
      expect(
        () => parseReleaseManifest(commandEnvelope.payloadBytes),
        throwsA(isA<ReleaseManifestException>()),
      );
    });
  });
}

Uint8List _hex(String value) {
  final normalized = value.trim();
  return Uint8List.fromList([
    for (var i = 0; i < normalized.length; i += 2)
      int.parse(normalized.substring(i, i + 2), radix: 16),
  ]);
}

// Minimal pure-Dart RFC 8032 signer used only by tests to produce fresh
// command envelopes over arbitrary payloads.
final BigInt _edP = BigInt.parse(
  '7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffed',
  radix: 16,
);
final BigInt _edL = BigInt.parse(
  '1000000000000000000000000000000014def9dea2f79cd65812631a5cf5d3ed',
  radix: 16,
);
final BigInt _edD = ((-BigInt.from(121665)) *
        BigInt.from(121666).modPow(_edP - BigInt.two, _edP)) %
    _edP;
final _pointB = (
  x: BigInt.parse(
      '15112221349535400772501151409588531511454012693041857206046113283949847762202'),
  y: BigInt.parse(
      '46316835694926478169428394003475163141307993866256225615783033603165251855960')
);

BigInt _mod(BigInt v) {
  final r = v % _edP;
  return r.isNegative ? r + _edP : r;
}

({BigInt x, BigInt y}) _add(
    ({BigInt x, BigInt y}) p1, ({BigInt x, BigInt y}) p2) {
  final prod = p1.x * p2.x * p1.y * p2.y;
  final x = _mod((p1.x * p2.y + p2.x * p1.y) *
      _mod(BigInt.one + _edD * prod).modPow(_edP - BigInt.two, _edP));
  final y = _mod((p1.y * p2.y + p1.x * p2.x) *
      _mod(BigInt.one - _edD * prod).modPow(_edP - BigInt.two, _edP));
  return (x: x, y: y);
}

({BigInt x, BigInt y}) _mul(BigInt k) {
  var result = (x: BigInt.zero, y: BigInt.one);
  var addend = _pointB;
  var scalar = k;
  while (scalar > BigInt.zero) {
    if (scalar.isOdd) result = _add(result, addend);
    addend = _add(addend, addend);
    scalar = scalar >> 1;
  }
  return result;
}

Uint8List _encodePoint(({BigInt x, BigInt y}) point) {
  final out = Uint8List(32);
  var y = point.y;
  for (var i = 0; i < 32; i++) {
    out[i] = (y & BigInt.from(0xff)).toInt();
    y = y >> 8;
  }
  if (point.x.isOdd) out[31] |= 0x80;
  return out;
}

BigInt _leBytesToBigInt(List<int> bytes) {
  var value = BigInt.zero;
  for (var i = bytes.length - 1; i >= 0; i--) {
    value = (value << 8) | BigInt.from(bytes[i]);
  }
  return value;
}

Uint8List _bigIntToLe32(BigInt value) {
  final out = Uint8List(32);
  var v = value;
  for (var i = 0; i < 32; i++) {
    out[i] = (v & BigInt.from(0xff)).toInt();
    v = v >> 8;
  }
  return out;
}

class _TestKeyPair {
  _TestKeyPair(List<int> seed) {
    final digest = crypto.sha512.convert(seed).bytes;
    final scalarBytes = Uint8List.fromList(digest.sublist(0, 32));
    scalarBytes[0] &= 248;
    scalarBytes[31] &= 127;
    scalarBytes[31] |= 64;
    scalar = _leBytesToBigInt(scalarBytes);
    prefix = digest.sublist(32, 64);
    publicKey = _encodePoint(_mul(scalar));
  }

  late final BigInt scalar;
  late final List<int> prefix;
  late final Uint8List publicKey;

  Uint8List sign(List<int> message) {
    final rDigest = crypto.sha512.convert(<int>[...prefix, ...message]).bytes;
    final r = _leBytesToBigInt(rDigest) % _edL;
    final rEncoded = _encodePoint(_mul(r));
    final kDigest = crypto.sha512
        .convert(<int>[...rEncoded, ...publicKey, ...message]).bytes;
    final k = _leBytesToBigInt(kDigest) % _edL;
    final s = (r + k * scalar) % _edL;
    return Uint8List.fromList(<int>[...rEncoded, ..._bigIntToLe32(s)]);
  }
}

Map<String, dynamic> _signedCommandJson(
  _TestKeyPair keyPair, {
  required String keyId,
  required Map<String, dynamic> payload,
}) {
  final canonical = jsonEncode(payload);
  final payloadBytes = utf8.encode(canonical);
  return <String, dynamic>{
    'format': 'turna-signed-command/1',
    'keyId': keyId,
    'alg': 'ed25519',
    'payload': base64Url.encode(payloadBytes).replaceAll('=', ''),
    'sig': base64Url.encode(keyPair.sign(payloadBytes)).replaceAll('=', ''),
  };
}

Map<String, dynamic> _commandPayload() => <String, dynamic>{
      'format': 'turna-command/1',
      'commandId': '0123456789abcdef0123456789abcdef',
      'rolloutId': 'rollout-1',
      'scopeKey': 'channel:prod',
      'seq': 3,
      'channel': 'prod',
      'action': 'cancelPending',
      'issuedAt': '2026-12-01T00:00:00Z',
      'notBefore': '2026-12-01T00:00:00Z',
      'expiresAt': '2026-12-03T00:00:00Z',
      'minRuntimeSchema': 0,
      'targetCommandId': 'abcdef0123456789abcdef01234567',
    };
