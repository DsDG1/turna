import 'dart:convert';

const String kMediaIndexFormat = 'turna-media-index/1';
const String kRemoteMediaScheme = 'turna-media://';
const int kMaxMediaFileBytes = 25 * 1024 * 1024;
const int kMaxMediaArtifactUncompressedBytes = 200 * 1024 * 1024;
const int kMaxMediaFilesPerArtifact = 2000;
const int kMaxMediaCacheBytes = 500 * 1024 * 1024;
const int kMaxMediaIndexBytes = 256 * 1024;
const int kMaxMediaLogicalPathChars = 256;

const Set<String> kMediaAllowedExtensions = {
  '.jpg',
  '.jpeg',
  '.png',
  '.webp',
  '.gif',
  '.svg',
  '.mp3',
  '.ogg',
  '.wav',
  '.m4a',
  '.aac',
  '.opus',
};

const Map<String, String> kMediaMimeTypes = {
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.png': 'image/png',
  '.webp': 'image/webp',
  '.gif': 'image/gif',
  '.svg': 'image/svg+xml',
  '.mp3': 'audio/mpeg',
  '.ogg': 'audio/ogg',
  '.wav': 'audio/wav',
  '.m4a': 'audio/mp4',
  '.aac': 'audio/aac',
  '.opus': 'audio/opus',
};

const Set<String> kMediaImageExtensions = {
  '.jpg',
  '.jpeg',
  '.png',
  '.webp',
  '.gif',
  '.svg',
};

const Set<String> kMediaAudioExtensions = {
  '.mp3',
  '.ogg',
  '.wav',
  '.m4a',
  '.aac',
  '.opus',
};

final RegExp _sha256Pattern = RegExp(r'^[0-9a-f]{64}$');
final RegExp _remoteRefPattern =
    RegExp(r'^turna-media://([0-9a-f]{64})(\.[a-z0-9]+)$');

class MediaIndexException implements Exception {
  const MediaIndexException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'MediaIndexException: $message'
      : 'MediaIndexException: $message ($cause)';
}

class MediaFileEntry {
  const MediaFileEntry({
    required this.sha256,
    required this.ext,
    required this.size,
    required this.mime,
  });

  final String sha256;
  final String ext;
  final int size;
  final String mime;

  String get blobName => '$sha256$ext';

  Map<String, Object?> toJson() => <String, Object?>{
        'sha256': sha256,
        'ext': ext,
        'mime': mime,
        'size': size,
      };
}

class MediaIndex {
  const MediaIndex({required this.files});

  static const MediaIndex empty = MediaIndex(files: {});

  /// Logical path (normalized, relative, without leading `media/`) to entry.
  final Map<String, MediaFileEntry> files;

  Map<String, Object?> toJson() => <String, Object?>{
        'format': kMediaIndexFormat,
        'files': <String, Object?>{
          for (final entry in files.entries) entry.key: entry.value.toJson(),
        },
      };

  MediaIndex merge(MediaIndex other) {
    if (other.files.isEmpty) return this;
    final merged = Map<String, MediaFileEntry>.from(files);
    for (final entry in other.files.entries) {
      final existing = merged[entry.key];
      if (existing != null && !_sameEntry(existing, entry.value)) {
        throw MediaIndexException('媒体索引路径冲突: ${entry.key}');
      }
      merged[entry.key] = entry.value;
    }
    return MediaIndex(files: Map<String, MediaFileEntry>.unmodifiable(merged));
  }

  Iterable<MediaFileEntry> entriesForSha(String sha256) =>
      files.values.where((entry) => entry.sha256 == sha256);

  MediaFileEntry? logicalEntry(String relative) {
    final normalized = normalizeLogicalMediaPath(relative);
    if (normalized == null) return null;
    return files[normalized];
  }

  static bool _sameEntry(MediaFileEntry a, MediaFileEntry b) =>
      a.sha256 == b.sha256 &&
      a.ext == b.ext &&
      a.size == b.size &&
      a.mime == b.mime;
}

String? normalizeLogicalMediaPath(String raw) {
  var value = raw.trim();
  if (value.isEmpty || value.length > kMaxMediaLogicalPathChars) return null;
  if (value.contains('\\') || value.contains(':') || value.startsWith('/')) {
    return null;
  }
  while (value.startsWith('media/')) {
    value = value.substring('media/'.length);
  }
  if (value.isEmpty) return null;
  final segments = value.split('/');
  if (segments.any(
    (segment) =>
        segment.isEmpty ||
        segment == '.' ||
        segment == '..' ||
        segment.codeUnits.any((unit) => unit < 32),
  )) {
    return null;
  }
  return value;
}

String mediaMimeForExtension(String ext) {
  final normalized = ext.toLowerCase();
  return kMediaMimeTypes[normalized] ??
      (throw MediaIndexException('不支持的媒体扩展名: $ext'));
}

bool isAllowedMediaExtension(String ext) =>
    kMediaAllowedExtensions.contains(ext.toLowerCase());

MediaIndex parseMediaIndexBytes(List<int> bytes) {
  if (bytes.isEmpty || bytes.length > kMaxMediaIndexBytes) {
    throw const MediaIndexException('媒体索引大小超出限制');
  }
  final String raw;
  try {
    raw = utf8.decode(bytes);
  } on FormatException catch (error) {
    throw MediaIndexException('媒体索引不是有效 UTF-8', cause: error);
  }
  return parseMediaIndexJson(raw);
}

MediaIndex parseMediaIndexJson(String raw) {
  final Object? decoded;
  try {
    decoded = jsonDecode(raw);
  } on FormatException catch (error) {
    throw MediaIndexException('媒体索引不是有效 JSON', cause: error);
  }
  if (decoded is! Map<String, dynamic>) {
    throw const MediaIndexException('媒体索引必须是 JSON 对象');
  }
  if (decoded['format'] != kMediaIndexFormat) {
    throw const MediaIndexException('不支持的媒体索引格式');
  }
  final filesRaw = decoded['files'];
  if (filesRaw is! Map<String, dynamic> ||
      filesRaw.length > kMaxMediaFilesPerArtifact) {
    throw const MediaIndexException('媒体索引文件数量无效');
  }
  final files = <String, MediaFileEntry>{};
  for (final entry in filesRaw.entries) {
    final logicalPath = normalizeLogicalMediaPath(entry.key);
    if (logicalPath == null || files.containsKey(logicalPath)) {
      throw const MediaIndexException('媒体逻辑路径无效或重复');
    }
    final rawEntry = entry.value;
    if (rawEntry is! Map<String, dynamic>) {
      throw const MediaIndexException('媒体条目必须是 JSON 对象');
    }
    final sha256 = rawEntry['sha256'];
    if (sha256 is! String || !_sha256Pattern.hasMatch(sha256)) {
      throw const MediaIndexException('媒体条目 sha256 无效');
    }
    final pathExt = _extension(logicalPath);
    if (!isAllowedMediaExtension(pathExt)) {
      throw const MediaIndexException('媒体条目扩展名不受支持');
    }
    final extRaw = rawEntry['ext'];
    final ext = extRaw is String ? extRaw.toLowerCase() : pathExt;
    if (extRaw != null && (extRaw is! String || ext != pathExt)) {
      throw const MediaIndexException('媒体条目扩展名不一致');
    }
    final mimeRaw = rawEntry['mime'];
    final mime = mediaMimeForExtension(ext);
    if (mimeRaw != null && (mimeRaw is! String || mimeRaw != mime)) {
      throw const MediaIndexException('媒体条目 MIME 不一致');
    }
    final sizeRaw = rawEntry['size'];
    final int size;
    if (sizeRaw == null) {
      size = -1;
    } else if (sizeRaw is int &&
        sizeRaw >= 0 &&
        sizeRaw <= kMaxMediaFileBytes) {
      size = sizeRaw;
    } else {
      throw const MediaIndexException('媒体条目大小无效');
    }
    files[logicalPath] = MediaFileEntry(
      sha256: sha256,
      ext: ext,
      size: size,
      mime: mime,
    );
  }
  return MediaIndex(files: Map<String, MediaFileEntry>.unmodifiable(files));
}

String mediaRefForSha(String sha256, String ext) {
  if (!_sha256Pattern.hasMatch(sha256) || !isAllowedMediaExtension(ext)) {
    throw const MediaIndexException('媒体引用参数无效');
  }
  return '$kRemoteMediaScheme$sha256${ext.toLowerCase()}';
}

bool isRemoteMediaRef(String? value) =>
    value != null && value.startsWith(kRemoteMediaScheme);

({String sha256, String ext})? parseRemoteMediaRef(String? value) {
  if (value == null) return null;
  final match = _remoteRefPattern.firstMatch(value);
  if (match == null) return null;
  final ext = match.group(2)!;
  if (!isAllowedMediaExtension(ext)) return null;
  return (sha256: match.group(1)!, ext: ext);
}

bool matchesMediaMagic(String ext, List<int> bytes) {
  final normalized = ext.toLowerCase();
  if (bytes.isEmpty) return false;
  switch (normalized) {
    case '.png':
      return bytes.length >= 8 &&
          _startsWithBytes(
              bytes, const [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
    case '.jpg':
    case '.jpeg':
      return bytes.length >= 3 &&
          bytes[0] == 0xFF &&
          bytes[1] == 0xD8 &&
          bytes[2] == 0xFF;
    case '.gif':
      return bytes.length >= 6 &&
          (_ascii(bytes, 0, 6) == 'GIF87a' || _ascii(bytes, 0, 6) == 'GIF89a');
    case '.webp':
      return bytes.length >= 12 &&
          _ascii(bytes, 0, 4) == 'RIFF' &&
          _ascii(bytes, 8, 4) == 'WEBP';
    case '.svg':
      final text = utf8.decode(bytes, allowMalformed: true).toLowerCase();
      final trimmed = text.replaceFirst('\uFEFF', '').trimLeft();
      return trimmed.contains('<svg') &&
          (trimmed.startsWith('<svg') ||
              trimmed.startsWith('<?xml') ||
              trimmed.startsWith('<!--') ||
              trimmed.startsWith('<!doctype svg'));
    case '.mp3':
      return _ascii(bytes, 0, 3) == 'ID3' ||
          (bytes.length >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0);
    case '.ogg':
    case '.opus':
      return bytes.length >= 4 && _ascii(bytes, 0, 4) == 'OggS';
    case '.wav':
      return bytes.length >= 12 &&
          _ascii(bytes, 0, 4) == 'RIFF' &&
          _ascii(bytes, 8, 4) == 'WAVE';
    case '.m4a':
      return bytes.length >= 8 && _ascii(bytes, 4, 4) == 'ftyp';
    case '.aac':
      return _ascii(bytes, 0, 4) == 'ADIF' ||
          (bytes.length >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xF6) == 0xF0);
  }
  return false;
}

String _extension(String path) {
  final slash = path.lastIndexOf('/');
  final name = slash < 0 ? path : path.substring(slash + 1);
  final dot = name.lastIndexOf('.');
  if (dot <= 0 || dot == name.length - 1) return '';
  return name.substring(dot).toLowerCase();
}

bool _startsWithBytes(List<int> bytes, List<int> prefix) {
  if (bytes.length < prefix.length) return false;
  for (var i = 0; i < prefix.length; i++) {
    if (bytes[i] != prefix[i]) return false;
  }
  return true;
}

String _ascii(List<int> bytes, int start, int length) {
  if (start < 0 || start + length > bytes.length) return '';
  return String.fromCharCodes(bytes.sublist(start, start + length));
}
