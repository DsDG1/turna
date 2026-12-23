import 'dart:convert';
import 'dart:typed_data';

import 'package:turna/domain/update/release_channel.dart';

/// Wire format of a signed release manifest.
const String kReleaseManifestFormat = 'turna-release/1';

/// Hard caps applied before any signature verification or parsing work.
const int kMaxReleaseManifestBytes = 512 * 1024;
const int kMaxReleasePayloadBytes = 256 * 1024;
const int kMaxReleaseArtifacts = 32;
const int kMaxArtifactBytes = 80 * 1024 * 1024;
const int kMaxReleaseNotesChars = 4096;
const int kMaxArtifactUrlChars = 2048;
const int kMaxArtifactRequires = 32;

class ReleaseManifestException implements Exception {
  const ReleaseManifestException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'ReleaseManifestException: $message'
      : 'ReleaseManifestException: $message ($cause)';
}

enum ReleaseArtifactKind {
  course('course'),
  config('config'),
  feature('feature'),
  media('media');

  const ReleaseArtifactKind(this.id);

  final String id;

  static ReleaseArtifactKind? tryParse(String value) {
    for (final kind in values) {
      if (kind.id == value) return kind;
    }
    return null;
  }
}

/// Outer envelope carrying the exact bytes that [sig] signs.
class SignedReleaseEnvelope {
  const SignedReleaseEnvelope({
    required this.format,
    required this.keyId,
    required this.algorithm,
    required this.payloadBytes,
    required this.signature,
  });

  final String format;
  final String keyId;
  final String algorithm;
  final Uint8List payloadBytes;
  final Uint8List signature;
}

class ReleaseArtifact {
  const ReleaseArtifact({
    required this.kind,
    required this.id,
    required this.version,
    required this.url,
    required this.sha256,
    required this.sizeBytes,
    required this.requires,
    this.runtimeSchema,
  });

  final ReleaseArtifactKind kind;
  final String id;
  final int version;
  final String url;
  final String sha256;
  final int sizeBytes;
  final List<String> requires;
  final int? runtimeSchema;
}

class ReleaseManifest {
  const ReleaseManifest({
    required this.channel,
    required this.releaseId,
    required this.issuedAt,
    required this.notes,
    required this.minRuntimeSchema,
    required this.artifacts,
    this.minBuild,
  });

  final ReleaseChannel channel;
  final int releaseId;
  final String issuedAt;
  final String notes;
  final int minRuntimeSchema;
  final int? minBuild;
  final List<ReleaseArtifact> artifacts;

  ReleaseArtifact? findArtifact(ReleaseArtifactKind kind, String id) {
    for (final artifact in artifacts) {
      if (artifact.kind == kind && artifact.id == id) return artifact;
    }
    return null;
  }
}

/// Parses and validates the signed envelope. Signature verification is the
/// caller's job and must use [SignedReleaseEnvelope.payloadBytes] verbatim.
SignedReleaseEnvelope parseSignedReleaseEnvelope(List<int> rawBytes) {
  if (rawBytes.isEmpty || rawBytes.length > kMaxReleaseManifestBytes) {
    throw const ReleaseManifestException('更新清单大小超出限制');
  }
  final String raw;
  try {
    raw = utf8.decode(rawBytes);
  } on FormatException catch (error) {
    throw ReleaseManifestException('更新清单不是有效 UTF-8', cause: error);
  }
  final Object? decoded;
  try {
    decoded = jsonDecode(raw);
  } on FormatException catch (error) {
    throw ReleaseManifestException('更新清单不是有效 JSON', cause: error);
  }
  if (decoded is! Map<String, dynamic>) {
    throw const ReleaseManifestException('更新清单必须是 JSON 对象');
  }
  final format = decoded['format'];
  if (format != kReleaseManifestFormat) {
    throw const ReleaseManifestException('不支持的更新清单格式');
  }
  final keyId = decoded['keyId'];
  if (keyId is! String ||
      !RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$').hasMatch(keyId)) {
    throw const ReleaseManifestException('更新清单的 keyId 无效');
  }
  final algorithm = decoded['alg'];
  if (algorithm != 'ed25519') {
    throw const ReleaseManifestException('不支持的更新清单签名算法');
  }
  final payload = decoded['payload'];
  if (payload is! String ||
      payload.isEmpty ||
      payload.length > (kMaxReleasePayloadBytes * 4 ~/ 3) + 8) {
    throw const ReleaseManifestException('更新清单缺少有效 payload');
  }
  final signature = decoded['sig'];
  if (signature is! String || signature.isEmpty || signature.length > 128) {
    throw const ReleaseManifestException('更新清单缺少有效签名');
  }
  final payloadBytes = _decodeBase64Url(payload, 'payload');
  final signatureBytes = _decodeBase64Url(signature, 'sig');
  if (payloadBytes.isEmpty || payloadBytes.length > kMaxReleasePayloadBytes) {
    throw const ReleaseManifestException('更新清单 payload 大小超出限制');
  }
  if (signatureBytes.length != 64) {
    throw const ReleaseManifestException('更新清单签名长度无效');
  }
  return SignedReleaseEnvelope(
    format: format as String,
    keyId: keyId,
    algorithm: algorithm as String,
    payloadBytes: payloadBytes,
    signature: signatureBytes,
  );
}

ReleaseManifest parseReleaseManifest(Uint8List payloadBytes) {
  if (payloadBytes.isEmpty || payloadBytes.length > kMaxReleasePayloadBytes) {
    throw const ReleaseManifestException('更新清单 payload 大小超出限制');
  }
  final String raw;
  try {
    raw = utf8.decode(payloadBytes);
  } on FormatException catch (error) {
    throw ReleaseManifestException('更新清单 payload 不是有效 UTF-8', cause: error);
  }
  final Object? decoded;
  try {
    decoded = jsonDecode(raw);
  } on FormatException catch (error) {
    throw ReleaseManifestException('更新清单 payload 不是有效 JSON', cause: error);
  }
  if (decoded is! Map<String, dynamic>) {
    throw const ReleaseManifestException('更新清单 payload 必须是 JSON 对象');
  }
  if (decoded['format'] != kReleaseManifestFormat) {
    throw const ReleaseManifestException('不支持的更新清单格式');
  }
  final channelValue = decoded['channel'];
  if (channelValue is! String) {
    throw const ReleaseManifestException('更新清单通道无效');
  }
  final channel = ReleaseChannel.tryParse(channelValue);
  if (channel == null) {
    throw const ReleaseManifestException('更新清单通道无效');
  }
  final releaseId = decoded['releaseId'];
  if (releaseId is! int || releaseId <= 0) {
    throw const ReleaseManifestException('更新清单 releaseId 无效');
  }
  final issuedAt = decoded['issuedAt'];
  if (issuedAt is! String ||
      !_hasTimezone(issuedAt) ||
      DateTime.tryParse(issuedAt) == null) {
    throw const ReleaseManifestException('更新清单发布时间必须包含时区');
  }
  final notes = decoded['notes'];
  if (notes is! String || notes.length > kMaxReleaseNotesChars) {
    throw const ReleaseManifestException('更新清单说明无效');
  }
  final minShell = decoded['minShell'];
  if (minShell is! Map<String, dynamic>) {
    throw const ReleaseManifestException('更新清单缺少 minShell');
  }
  final minRuntimeSchema = minShell['runtimeSchema'];
  if (minRuntimeSchema is! int || minRuntimeSchema < 0) {
    throw const ReleaseManifestException('更新清单 runtimeSchema 无效');
  }
  final minBuild = minShell['minBuild'];
  if (minBuild != null && (minBuild is! int || minBuild < 0)) {
    throw const ReleaseManifestException('更新清单 minBuild 无效');
  }
  final artifactsRaw = decoded['artifacts'];
  if (artifactsRaw is! List ||
      artifactsRaw.isEmpty ||
      artifactsRaw.length > kMaxReleaseArtifacts) {
    throw const ReleaseManifestException('更新清单 artifacts 数量无效');
  }
  final seen = <String>{};
  final artifacts = <ReleaseArtifact>[];
  for (final entry in artifactsRaw) {
    if (entry is! Map<String, dynamic>) {
      throw const ReleaseManifestException('更新清单 artifact 必须是对象');
    }
    final artifact = _parseArtifact(entry);
    final key = '${artifact.kind.id}:${artifact.id}';
    if (!seen.add(key)) {
      throw ReleaseManifestException('更新清单包含重复 artifact: $key');
    }
    artifacts.add(artifact);
  }
  return ReleaseManifest(
    channel: channel,
    releaseId: releaseId,
    issuedAt: issuedAt,
    notes: notes,
    minRuntimeSchema: minRuntimeSchema,
    minBuild: minBuild as int?,
    artifacts: List<ReleaseArtifact>.unmodifiable(artifacts),
  );
}

ReleaseArtifact _parseArtifact(Map<String, dynamic> json) {
  final kindValue = json['kind'];
  if (kindValue is! String) {
    throw const ReleaseManifestException('artifact 缺少 kind');
  }
  final kind = ReleaseArtifactKind.tryParse(kindValue);
  if (kind == null) {
    throw ReleaseManifestException('不支持的 artifact 类型: $kindValue');
  }
  final id = json['id'];
  if (id is! String ||
      !RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$').hasMatch(id)) {
    throw ReleaseManifestException('${kind.id} artifact 的 id 无效');
  }
  final version = json['version'];
  if (version is! int || version < 0) {
    throw ReleaseManifestException('${kind.id} artifact 的 version 无效');
  }
  final url = json['url'];
  if (url is! String ||
      url.isEmpty ||
      url.length > kMaxArtifactUrlChars ||
      url.contains('\\') ||
      url.codeUnits.any((unit) => unit <= 32 || unit == 127)) {
    throw ReleaseManifestException('${kind.id} artifact 的 url 无效');
  }
  final parsedUrl = Uri.tryParse(url);
  if (parsedUrl == null ||
      parsedUrl.hasQuery ||
      parsedUrl.hasFragment ||
      parsedUrl.userInfo.isNotEmpty ||
      (parsedUrl.hasScheme &&
          parsedUrl.scheme != 'http' &&
          parsedUrl.scheme != 'https')) {
    throw ReleaseManifestException('${kind.id} artifact 的 url 无效');
  }
  final sha256 = json['sha256'];
  if (sha256 is! String || !RegExp(r'^[0-9a-f]{64}$').hasMatch(sha256)) {
    throw ReleaseManifestException('${kind.id} artifact 的 SHA-256 无效');
  }
  final sizeBytes = json['sizeBytes'];
  if (sizeBytes is! int || sizeBytes <= 0 || sizeBytes > kMaxArtifactBytes) {
    throw ReleaseManifestException('${kind.id} artifact 的包大小无效');
  }
  final requiresRaw = json['requires'];
  final requires = <String>[];
  if (requiresRaw != null) {
    if (requiresRaw is! List || requiresRaw.length > kMaxArtifactRequires) {
      throw ReleaseManifestException('${kind.id} artifact 的 requires 无效');
    }
    final seen = <String>{};
    for (final item in requiresRaw) {
      if (item is! String ||
          item.isEmpty ||
          item.length > 64 ||
          !RegExp(r'^[A-Za-z0-9_.-]+:[A-Za-z0-9_.@-]+$').hasMatch(item)) {
        throw ReleaseManifestException('${kind.id} artifact 的 requires 无效');
      }
      if (!seen.add(item)) {
        throw ReleaseManifestException('${kind.id} artifact 的 requires 重复');
      }
      requires.add(item);
    }
  }
  final runtimeSchema = json['runtimeSchema'];
  if (runtimeSchema != null && (runtimeSchema is! int || runtimeSchema < 0)) {
    throw ReleaseManifestException('${kind.id} artifact 的 runtimeSchema 无效');
  }
  return ReleaseArtifact(
    kind: kind,
    id: id,
    version: version,
    url: url,
    sha256: sha256,
    sizeBytes: sizeBytes,
    requires: List<String>.unmodifiable(requires),
    runtimeSchema: runtimeSchema as int?,
  );
}

bool _hasTimezone(String value) {
  if (value.endsWith('Z')) return true;
  return RegExp(r'[+-]\d\d:\d\d$').hasMatch(value);
}

Uint8List _decodeBase64Url(String value, String field) {
  if (!RegExp(r'^[A-Za-z0-9_-]+={0,2}$').hasMatch(value)) {
    throw ReleaseManifestException('更新清单的 $field 不是有效 Base64URL');
  }
  final normalized =
      value.replaceAll('=', '').replaceAll('-', '+').replaceAll('_', '/');
  final padding = (4 - normalized.length % 4) % 4;
  try {
    return base64.decode(normalized + ('=' * padding));
  } on FormatException catch (error) {
    throw ReleaseManifestException('更新清单的 $field 不是有效 Base64URL', cause: error);
  }
}
