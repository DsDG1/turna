import 'dart:convert';
import 'dart:typed_data';

import 'package:turna/core/crypto/ed25519.dart';
import 'package:turna/domain/update/signed_command.dart';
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

  /// Verifies a `turna-signed-command/1` envelope and parses its payload.
  ///
  /// Verifies Ed25519 over the exact [SignedCommandEnvelope.payloadBytes]
  /// before parsing inner JSON; rejects unknown keys, bad signatures and
  /// cross-domain payloads (e.g. a signed `turna-release/1` manifest).
  Future<TurnaCommand> verifyCommandEnvelope(
    SignedCommandEnvelope envelope,
  ) async {
    if (envelope.format != kSignedCommandEnvelopeFormat ||
        envelope.alg != 'ed25519') {
      throw const FormatException('Unsupported command envelope format or alg');
    }
    final publicKey = _keys[envelope.keyId];
    if (publicKey == null || publicKey.length != 32) {
      throw FormatException('Unknown command signing key: ${envelope.keyId}');
    }
    if (envelope.signatureBytes.length != 64) {
      throw const FormatException('Invalid command signature length');
    }
    final valid = Ed25519.verify(
      envelope.payloadBytes,
      envelope.signatureBytes,
      publicKey,
    );
    if (!valid) {
      throw const FormatException('Command signature verification failed');
    }
    return parseCommandPayload(envelope.payloadBytes);
  }
}

/// Dedicated command verifier for dependency injection into coordinators.
class CommandSignatureVerifier {
  CommandSignatureVerifier(UpdatePublicKeys keys)
      : _delegate = ReleaseSignatureVerifier(keys);

  final ReleaseSignatureVerifier _delegate;

  Future<TurnaCommand> verifyCommandEnvelope(
    SignedCommandEnvelope envelope,
  ) =>
      _delegate.verifyCommandEnvelope(envelope);

  bool verify(SignedReleaseEnvelope envelope) => _delegate.verify(envelope);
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
