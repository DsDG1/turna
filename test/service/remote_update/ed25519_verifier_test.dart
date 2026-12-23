import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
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
}

Uint8List _hex(String value) {
  final normalized = value.trim();
  return Uint8List.fromList([
    for (var i = 0; i < normalized.length; i += 2)
      int.parse(normalized.substring(i, i + 2), radix: 16),
  ]);
}
