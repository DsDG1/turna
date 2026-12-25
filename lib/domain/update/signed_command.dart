import 'dart:convert';
import 'dart:typed_data';

import 'package:turna/domain/update/release_channel.dart';

/// Outer signed envelope format for remote device commands.
const String kSignedCommandEnvelopeFormat = 'turna-signed-command/1';

/// Inner signed payload format. Distinct from `turna-release/1` so signed
/// releases and signed commands can never be cross-interpreted.
const String kTurnaCommandFormat = 'turna-command/1';

/// Maximum serialized outer envelope size (64 KiB), checked before decoding.
const int kMaxSignedCommandEnvelopeBytes = 64 * 1024;

/// Maximum decoded inner command payload size.
const int kMaxCommandPayloadBytes = 48 * 1024;

const int kMaxCommandRequires = 32;

final RegExp _commandIdPattern = RegExp(r'^[A-Za-z0-9-]{16,64}$');
final RegExp _scopeKeyPattern = RegExp(r'^[A-Za-z0-9_.:-]{1,128}$');
final RegExp _keyIdPattern = RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$');
final RegExp _sha256Pattern = RegExp(r'^[0-9a-f]{64}$');
final RegExp _requirementPattern =
    RegExp(r'^[A-Za-z0-9_.-]+:[A-Za-z0-9_.@-]+$');
final RegExp _timezoneSuffixPattern = RegExp(r'(Z|[+-]\d{2}:\d{2})$');

/// Thrown on any command envelope/payload schema violation.
///
/// Implements [FormatException] so callers checking for standard format
/// failures catch it uniformly.
class SignedCommandFormatException implements FormatException {
  const SignedCommandFormatException(this.message, [this.offset, this.source]);

  @override
  final String message;

  @override
  final int? offset;

  @override
  final Object? source;

  @override
  String toString() => 'SignedCommandFormatException: $message';
}

enum CommandAction {
  applyRelease('applyRelease'),
  cancelPending('cancelPending');

  const CommandAction(this.id);

  final String id;

  static CommandAction? tryParse(String value) {
    for (final action in values) {
      if (action.id == value) return action;
    }
    return null;
  }
}

/// Outer envelope carrying the exact [payloadBytes] covered by the signature.
class SignedCommandEnvelope {
  const SignedCommandEnvelope({
    required this.format,
    required this.keyId,
    required this.alg,
    required this.payloadBytes,
    required this.signatureBytes,
    required this.payload,
    required this.rawJson,
  });

  final String format;
  final String keyId;
  final String alg;
  final Uint8List payloadBytes;
  final Uint8List signatureBytes;

  /// Original base64url-encoded payload string from the JSON envelope.
  final String payload;
  final Map<String, dynamic> rawJson;

  /// Alias matching `SignedReleaseEnvelope.algorithm`.
  String get algorithm => alg;

  /// Alias matching `SignedReleaseEnvelope.signature`.
  Uint8List get signature => signatureBytes;

  Map<String, dynamic> toJson() => Map<String, dynamic>.unmodifiable(rawJson);

  String toJsonString() => jsonEncode(toJson());
}

/// Parsed and schema-validated inner `turna-command/1` command.
class TurnaCommand {
  const TurnaCommand({
    required this.commandId,
    required this.rolloutId,
    required this.scopeKey,
    required this.seq,
    required this.channel,
    required this.action,
    required this.issuedAt,
    required this.notBefore,
    required this.expiresAt,
    required this.minRuntimeSchema,
    required this.requires,
    this.minBuild,
    this.releaseId,
    this.manifestSha256,
    this.targetCommandId,
    this.raw = const <String, dynamic>{},
  });

  final String commandId;
  final String rolloutId;
  final String scopeKey;
  final int seq;
  final ReleaseChannel channel;
  final CommandAction action;
  final DateTime issuedAt;
  final DateTime notBefore;
  final DateTime expiresAt;
  final int minRuntimeSchema;
  final int? minBuild;
  final List<String> requires;

  /// Required for [CommandAction.applyRelease]; positive release manifest id.
  final int? releaseId;

  /// Required for [CommandAction.applyRelease]; lowercase hex SHA-256 of the
  /// exact persisted release.json envelope bytes.
  final String? manifestSha256;

  /// Required for [CommandAction.cancelPending].
  final String? targetCommandId;
  final Map<String, dynamic> raw;

  String get channelId => channel.id;
}

/// Parses and validates the outer `turna-signed-command/1` JSON envelope.
///
/// Accepts either a [Map] or a JSON-encoded [String]. Size is capped at
/// [maxBytes] UTF-8 bytes before JSON decoding. Signature verification and
/// inner payload validation are intentionally separate steps.
SignedCommandEnvelope parseSignedCommandEnvelope(
  Object? jsonOrMap, {
  int maxBytes = kMaxSignedCommandEnvelopeBytes,
}) {
  final String rawString;
  final Map<String, dynamic> map;
  try {
    if (jsonOrMap is String) {
      rawString = jsonOrMap;
      final decoded = jsonDecode(rawString);
      map = _stringKeyedMap(decoded, 'envelope');
    } else if (jsonOrMap is Map) {
      map = _stringKeyedMap(jsonOrMap, 'envelope');
      rawString = jsonEncode(map);
    } else {
      throw const SignedCommandFormatException(
          'Command envelope must be a map');
    }
  } on SignedCommandFormatException {
    rethrow;
  } catch (error) {
    throw SignedCommandFormatException('Invalid command envelope JSON: $error');
  }

  if (rawString.isEmpty || utf8.encode(rawString).length > maxBytes) {
    throw const SignedCommandFormatException(
        'Command envelope exceeds size cap');
  }

  final format = map['format'];
  if (format != kSignedCommandEnvelopeFormat) {
    throw const SignedCommandFormatException(
        'Unsupported command envelope format');
  }
  final keyId = map['keyId'];
  if (keyId is! String || !_keyIdPattern.hasMatch(keyId)) {
    throw const SignedCommandFormatException('Invalid command keyId');
  }
  final alg = map['alg'];
  if (alg != 'ed25519') {
    throw const SignedCommandFormatException('Unsupported command algorithm');
  }
  final payload = map['payload'];
  if (payload is! String || payload.isEmpty || payload.length > maxBytes * 2) {
    throw const SignedCommandFormatException(
        'Invalid command payload encoding');
  }
  final sig = map['sig'];
  if (sig is! String || sig.isEmpty || sig.length > 128) {
    throw const SignedCommandFormatException(
        'Invalid command signature encoding');
  }
  final payloadBytes = _decodeBase64Url(payload, 'payload');
  if (payloadBytes.isEmpty || payloadBytes.length > kMaxCommandPayloadBytes) {
    throw const SignedCommandFormatException('Command payload size invalid');
  }
  final signatureBytes = _decodeBase64Url(sig, 'sig');
  if (signatureBytes.length != 64) {
    throw const SignedCommandFormatException(
        'Command signature must be 64 bytes');
  }

  return SignedCommandEnvelope(
    format: format as String,
    keyId: keyId,
    alg: alg as String,
    payloadBytes: payloadBytes,
    signatureBytes: signatureBytes,
    payload: payload,
    rawJson: Map<String, dynamic>.unmodifiable(map),
  );
}

/// Convenience UTF-8 string variant of [parseSignedCommandEnvelope].
SignedCommandEnvelope parseSignedCommandEnvelopeString(
  String rawJson, {
  int maxBytes = kMaxSignedCommandEnvelopeBytes,
}) {
  if (utf8.encode(rawJson).length > maxBytes) {
    throw const SignedCommandFormatException(
        'Command envelope exceeds size cap');
  }
  return parseSignedCommandEnvelope(rawJson, maxBytes: maxBytes);
}

/// Decodes and strictly validates inner `turna-command/1` payload bytes.
///
/// MUST be called only after signature verification over the exact bytes.
TurnaCommand parseCommandPayload(List<int> payloadBytes) {
  if (payloadBytes.isEmpty || payloadBytes.length > kMaxCommandPayloadBytes) {
    throw const SignedCommandFormatException('Command payload size invalid');
  }
  final String raw;
  try {
    raw = utf8.decode(payloadBytes);
  } on FormatException catch (error) {
    throw SignedCommandFormatException(
        'Command payload is not valid UTF-8: ${error.message}');
  }
  final Object? decoded;
  try {
    decoded = jsonDecode(raw);
  } on FormatException catch (error) {
    throw SignedCommandFormatException(
        'Command payload is not valid JSON: ${error.message}');
  }
  final map = _stringKeyedMap(decoded, 'payload');

  if (map['format'] != kTurnaCommandFormat) {
    throw const SignedCommandFormatException(
        'Unsupported command payload format');
  }

  final commandId = _requireCommandId(map['commandId'], 'commandId');
  final rolloutId = map['rolloutId'];
  if (rolloutId is! String || rolloutId.isEmpty || rolloutId.length > 128) {
    throw const SignedCommandFormatException('Invalid rolloutId');
  }
  final scopeKey = map['scopeKey'];
  if (scopeKey is! String || !_scopeKeyPattern.hasMatch(scopeKey)) {
    throw const SignedCommandFormatException('Invalid scopeKey');
  }
  final seq = map['seq'];
  if (seq is! int || seq < 1) {
    throw const SignedCommandFormatException('seq must be a positive integer');
  }
  final channelValue = map['channel'];
  final channel =
      channelValue is String ? ReleaseChannel.tryParse(channelValue) : null;
  if (channel == null) {
    throw const SignedCommandFormatException('Invalid command channel');
  }
  final actionValue = map['action'];
  final action =
      actionValue is String ? CommandAction.tryParse(actionValue) : null;
  if (action == null) {
    throw const SignedCommandFormatException('Unsupported command action');
  }
  final issuedAt = _requireDateTime(map['issuedAt'], 'issuedAt');
  final notBefore = _requireDateTime(map['notBefore'], 'notBefore');
  final expiresAt = _requireDateTime(map['expiresAt'], 'expiresAt');

  final minRuntimeSchemaRaw = map['minRuntimeSchema'];
  final int minRuntimeSchema;
  if (minRuntimeSchemaRaw == null) {
    minRuntimeSchema = 0;
  } else if (minRuntimeSchemaRaw is int && minRuntimeSchemaRaw >= 0) {
    minRuntimeSchema = minRuntimeSchemaRaw;
  } else {
    throw const SignedCommandFormatException('Invalid minRuntimeSchema');
  }

  final minBuildRaw = map['minBuild'];
  if (minBuildRaw != null && (minBuildRaw is! int || minBuildRaw < 0)) {
    throw const SignedCommandFormatException('Invalid minBuild');
  }

  final requiresRaw = map['requires'];
  final requires = <String>[];
  if (requiresRaw != null) {
    if (requiresRaw is! List || requiresRaw.length > kMaxCommandRequires) {
      throw const SignedCommandFormatException('Invalid requires list');
    }
    for (final item in requiresRaw) {
      if (item is! String ||
          item.length > 64 ||
          !_requirementPattern.hasMatch(item)) {
        throw const SignedCommandFormatException('Invalid requirement entry');
      }
      if (!requires.contains(item)) requires.add(item);
    }
  }

  int? releaseId;
  String? manifestSha256;
  String? targetCommandId;
  switch (action) {
    case CommandAction.applyRelease:
      final releaseIdRaw = map['releaseId'];
      if (releaseIdRaw is! int || releaseIdRaw <= 0) {
        throw const SignedCommandFormatException('Invalid releaseId');
      }
      releaseId = releaseIdRaw;
      final shaRaw = map['manifestSha256'];
      if (shaRaw is! String || !_sha256Pattern.hasMatch(shaRaw)) {
        throw const SignedCommandFormatException('Invalid manifestSha256');
      }
      manifestSha256 = shaRaw;
    case CommandAction.cancelPending:
      targetCommandId =
          _requireCommandId(map['targetCommandId'], 'targetCommandId');
  }

  return TurnaCommand(
    commandId: commandId,
    rolloutId: rolloutId,
    scopeKey: scopeKey,
    seq: seq,
    channel: channel,
    action: action,
    issuedAt: issuedAt.toUtc(),
    notBefore: notBefore.toUtc(),
    expiresAt: expiresAt.toUtc(),
    minRuntimeSchema: minRuntimeSchema,
    minBuild: minBuildRaw as int?,
    requires: List<String>.unmodifiable(requires),
    releaseId: releaseId,
    manifestSha256: manifestSha256,
    targetCommandId: targetCommandId,
    raw: Map<String, dynamic>.unmodifiable(map),
  );
}

/// Pure pre-flight compatibility/window checks for a verified command.
///
/// Returns reason codes; an empty list means the command is currently
/// executable on this device. Signature, `seq` replay and dedupe checks are
/// handled separately by the delivery coordinator/store.
List<String> validateCommandForDevice(
  TurnaCommand cmd, {
  required String expectedChannelId,
  required int currentRuntimeSchema,
  int? currentBuildNumber,
  required Set<String> deviceCapabilities,
  DateTime? now,
  Duration clockSkew = const Duration(minutes: 2),
}) {
  final reasons = <String>[];
  if (cmd.channel.id != expectedChannelId) {
    reasons.add('wrong_channel');
  }
  final effectiveNow = (now ?? DateTime.now()).toUtc();
  if (effectiveNow.isBefore(cmd.notBefore.subtract(clockSkew))) {
    reasons.add('not_yet_valid');
  }
  if (effectiveNow.isAfter(cmd.expiresAt.add(clockSkew))) {
    reasons.add('expired');
  }
  if (cmd.minRuntimeSchema > currentRuntimeSchema) {
    reasons.add('min_runtime_schema');
  }
  final minBuild = cmd.minBuild;
  if (minBuild != null &&
      (currentBuildNumber == null || currentBuildNumber < minBuild)) {
    reasons.add('min_build');
  }
  if (!cmd.requires.every(deviceCapabilities.contains)) {
    reasons.add('requires');
  }
  return reasons;
}

Map<String, dynamic> _stringKeyedMap(Object? value, String label) {
  if (value is! Map) {
    throw SignedCommandFormatException('$label must be a JSON object');
  }
  final result = <String, dynamic>{};
  for (final entry in value.entries) {
    final key = entry.key;
    if (key is! String) {
      throw SignedCommandFormatException('$label keys must be strings');
    }
    result[key] = entry.value;
  }
  return result;
}

String _requireCommandId(Object? value, String field) {
  if (value is! String || !_commandIdPattern.hasMatch(value)) {
    throw SignedCommandFormatException('Invalid $field');
  }
  return value;
}

DateTime _requireDateTime(Object? value, String field) {
  if (value is! String ||
      value.length > 64 ||
      !_timezoneSuffixPattern.hasMatch(value)) {
    throw SignedCommandFormatException('$field must include a timezone offset');
  }
  final parsed = DateTime.tryParse(value);
  if (parsed == null) {
    throw SignedCommandFormatException(
        '$field is not a valid ISO8601 timestamp');
  }
  return parsed;
}

Uint8List _decodeBase64Url(String value, String field) {
  if (!RegExp(r'^[A-Za-z0-9_-]+={0,2}$').hasMatch(value)) {
    throw SignedCommandFormatException('$field is not valid base64url');
  }
  final normalized =
      value.replaceAll('=', '').replaceAll('-', '+').replaceAll('_', '/');
  if (normalized.length % 4 == 1) {
    throw SignedCommandFormatException('$field is not valid base64url');
  }
  final padding = (4 - normalized.length % 4) % 4;
  try {
    return Uint8List.fromList(
      base64.decode(normalized + ('=' * padding)),
    );
  } on FormatException catch (error) {
    throw SignedCommandFormatException(
        '$field base64 decode failed: ${error.message}');
  }
}
