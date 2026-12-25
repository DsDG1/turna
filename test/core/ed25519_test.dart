import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:turna/core/crypto/ed25519.dart';

void main() {
  group('Ed25519.verify', () {
    test('accepts RFC 8032 test vector 1 (empty message)', () {
      final signature = _hex(
        'e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155'
        '5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b',
      );
      final publicKey = _hex(
        'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a',
      );
      expect(
        Ed25519.verify(Uint8List(0), signature, publicKey),
        isTrue,
      );
    });

    test('accepts RFC 8032 test vector 2 (one-byte message)', () {
      final signature = _hex(
        '92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da'
        '085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00',
      );
      final publicKey = _hex(
        '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c',
      );
      expect(Ed25519.verify(_hex('72'), signature, publicKey), isTrue);
    });

    test('accepts RFC 8032 test vector 3 (two-byte message)', () {
      final signature = _hex(
        '6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac'
        '18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a',
      );
      final publicKey = _hex(
        'fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025',
      );
      expect(Ed25519.verify(_hex('af82'), signature, publicKey), isTrue);
    });

    test('rejects a tampered message, signature or public key', () {
      final signature = _hex(
        'e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155'
        '5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b',
      );
      final publicKey = _hex(
        'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a',
      );
      final tamperedSignature = Uint8List.fromList(signature)
        ..[10] = signature[10] ^ 0x01;
      final tamperedKey = Uint8List.fromList(publicKey)
        ..[0] = publicKey[0] ^ 0x01;
      expect(
        Ed25519.verify(_hex('00'), signature, publicKey),
        isFalse,
      );
      expect(
        Ed25519.verify(Uint8List(0), tamperedSignature, publicKey),
        isFalse,
      );
      expect(
        Ed25519.verify(Uint8List(0), signature, tamperedKey),
        isFalse,
      );
    });

    test('rejects malformed lengths', () {
      expect(
        Ed25519.verify(
          Uint8List(0),
          Uint8List(63),
          Uint8List(32),
        ),
        isFalse,
      );
      expect(
        Ed25519.verify(
          Uint8List(0),
          Uint8List(64),
          Uint8List(31),
        ),
        isFalse,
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
