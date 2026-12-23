import 'dart:convert';
import 'dart:typed_data';

import 'package:turna/core/crypto/ed25519.dart';
import 'package:turna/domain/update/release_manifest.dart';

/// Publishes the pinned Ed25519 verification keys injected at build time.
///
/// The define format is comma-separated `keyId:base64(publicKey)` entries.
/// Key ids are opaque labels; rotation uses a new key id alongside the old.
class UpdatePublicKeys {
  UpdatePublicKeys(Map<String, Uint8List> keys)
      : keys = Map<String, Uint8List>.unmodifiable(keys);

  final Map<String, Uint8List> keys;

  factory UpdatePublicKeys.empty() => UpdatePublicKeys(<String, Uint8List>{});

  factory UpdatePublicKeys.fromDefine(String? raw) {
    final keys = <String, Uint8List>{};
    if (raw == null) return UpdatePublicKeys(keys);
    for (final entry in raw.split(',')) {
      final trimmed = entry.trim();
      if (trimmed.isEmpty) continue;
      final separator = trimmed.indexOf(':');
      if (separator <= 0 || separator == trimmed.length - 1) {
        throw const FormatException('Invalid update public key entry');
      }
      final keyId = trimmed.substring(0, separator).trim();
      if (!RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$').hasMatch(keyId)) {
        throw const FormatException('Invalid update public key id');
      }
      final decoded = _decodeKey(trimmed.substring(separator + 1));
      if (decoded == null) {
        throw const FormatException('Invalid update public key');
      }
      if (keys.containsKey(keyId)) {
        throw const FormatException('Duplicate update public key id');
      }
      keys[keyId] = decoded;
    }
    return UpdatePublicKeys(keys);
  }

  Uint8List? operator [](String keyId) => keys[keyId];

  bool get isEmpty => keys.isEmpty;
}

class ReleaseSignatureVerifier {
  const ReleaseSignatureVerifier(this._keys);

  final UpdatePublicKeys _keys;

  bool verify(SignedReleaseEnvelope envelope) {
    if (envelope.algorithm != 'ed25519') return false;
    final publicKey = _keys[envelope.keyId];
    if (publicKey == null) return false;
    return Ed25519.verify(
      envelope.payloadBytes,
      envelope.signature,
      publicKey,
    );
  }
}

Uint8List? _decodeKey(String raw) {
  var normalized = raw.trim();
  if (normalized.isEmpty) return null;
  normalized =
      normalized.replaceAll('-', '+').replaceAll('_', '/').replaceAll('=', '');
  if (!RegExp(r'^[A-Za-z0-9+/]+$').hasMatch(normalized)) return null;
  final padding = (4 - normalized.length % 4) % 4;
  try {
    final bytes = base64.decode(normalized + ('=' * padding));
    return bytes.length == 32 ? Uint8List.fromList(bytes) : null;
  } on FormatException {
    return null;
  }
}
