// Dart imports:
import 'dart:io';
import 'dart:isolate';
import 'dart:typed_data';

// Package imports:
import 'package:archive/archive.dart';
import 'package:crypto/crypto.dart';
import 'package:path/path.dart' as p;

/// Archive / hashing IO helpers shared by the remote backup pipeline.
///
/// Doc 35 L1: moved from the retired `application/anki/anki_import_platform_io.dart`
/// (Dart `.apkg` parser support) — these two primitives have no parser
/// dependency and stay the backbone of snapshot hashing and restore
/// extraction.

/// Computes the SHA-256 of [path] in fixed-size chunks so hashing a large
/// archive never holds the whole file in memory.
String archiveFileSha256(String path) {
  const chunkSize = 1024 * 1024;
  final digestSink = _DigestSink();
  final sink = sha256.startChunkedConversion(digestSink);
  final file = File(path).openSync();
  try {
    final buffer = Uint8List(chunkSize);
    while (true) {
      final read = file.readIntoSync(buffer, 0, chunkSize);
      if (read <= 0) break;
      sink.add(Uint8List.sublistView(buffer, 0, read));
    }
  } finally {
    file.closeSync();
  }
  sink.close();
  return digestSink.digest.toString();
}

/// Exception thrown when an archive exceeds configured byte or entry-count
/// extraction limits.
///
/// Extends [FormatException] so callers that already catch [FormatException]
/// treat limit violations as invalid archives, while callers such as
/// `TurnaMigrationImporter` can map limit violations to a dedicated rejection.
class ArchiveLimitExceededException extends FormatException {
  const ArchiveLimitExceededException(super.message);
}

/// An [OutputStream] wrapper that counts actual bytes written for a single
/// archive entry and across the entire archive, throwing
/// [ArchiveLimitExceededException] before writing past [maxEntryBytes] or
/// [maxTotalBytes].
class BoundedOutputStream extends OutputStream {
  BoundedOutputStream(
    this._inner, {
    required this.entryName,
    required this.maxEntryBytes,
    required this.maxTotalBytes,
    int priorTotalBytes = 0,
  })  : _priorTotalBytes = priorTotalBytes,
        super(byteOrder: _inner.byteOrder);

  final OutputStream _inner;
  final String entryName;
  final int maxEntryBytes;
  final int maxTotalBytes;
  final int _priorTotalBytes;
  int _bytesWritten = 0;
  ArchiveLimitExceededException? _limitExceeded;

  /// Actual number of decompressed bytes written to this stream so far.
  int get bytesWritten => _bytesWritten;

  /// Non-null once a write attempt has exceeded [maxEntryBytes] or
  /// [maxTotalBytes]. Callers can inspect this after decompression in case the
  /// underlying codec swallows `FormatException` subclasses.
  ArchiveLimitExceededException? get limitExceeded => _limitExceeded;

  void _consume(int count) {
    final existing = _limitExceeded;
    if (existing != null) {
      throw existing;
    }
    if (count <= 0) return;
    final nextEntryBytes = _bytesWritten + count;
    if (nextEntryBytes > maxEntryBytes) {
      final error = ArchiveLimitExceededException(
        '归档条目 "$entryName" 解压后超过单文件上限 ($maxEntryBytes 字节)',
      );
      _limitExceeded = error;
      throw error;
    }
    final nextTotalBytes = _priorTotalBytes + nextEntryBytes;
    if (nextTotalBytes > maxTotalBytes) {
      final error = ArchiveLimitExceededException(
        '归档解压总大小超过上限 ($maxTotalBytes 字节)',
      );
      _limitExceeded = error;
      throw error;
    }
    _bytesWritten = nextEntryBytes;
  }

  @override
  ByteOrder get byteOrder => _inner.byteOrder;

  @override
  set byteOrder(ByteOrder value) => _inner.byteOrder = value;

  @override
  int get length => _inner.length;

  @override
  bool get isOpen => _inner.isOpen;

  @override
  void open() => _inner.open();

  @override
  Future<void> close() => _inner.close();

  @override
  void closeSync() => _inner.closeSync();

  @override
  void clear() => _inner.clear();

  @override
  void flush() => _inner.flush();

  @override
  void writeByte(int value) {
    _consume(1);
    _inner.writeByte(value);
  }

  @override
  void writeBytes(List<int> bytes, {int? length}) {
    final count = length ?? bytes.length;
    _consume(count);
    _inner.writeBytes(bytes, length: count);
  }

  @override
  void writeStream(InputStream stream) {
    const chunkSize = 64 * 1024;
    while (!stream.isEOS) {
      final chunk = stream.readBytes(chunkSize).toUint8List();
      if (chunk.isEmpty) break;
      writeBytes(chunk);
    }
  }

  @override
  void writeBackReference(int distance, int count) {
    _consume(count);
    _inner.writeBackReference(distance, count);
  }

  @override
  Uint8List subset(int start, [int? end]) => _inner.subset(start, end);
}

/// Writes [entry] into [output] while guaranteeing that limit violations are
/// always surfaced as [ArchiveLimitExceededException].
///
/// Newer `package:archive` releases (4.4+) wrap ZIP decompression in
/// `guardDecode`, which swallows `FormatException` subclasses when
/// `throwOnError` is false and throws `ArchiveLimitException` when decoded
/// output exceeds a spoofed header size. Checking
/// [BoundedOutputStream.limitExceeded] and translating `ArchiveLimitException`
/// keeps limit enforcement consistent across `archive` 4.3+ releases.
void writeArchiveEntryBounded(ArchiveFile entry, BoundedOutputStream output) {
  try {
    entry.writeContent(output);
  } on ArchiveLimitExceededException {
    rethrow;
  } on ArchiveException catch (e) {
    final exceeded = output.limitExceeded;
    if (exceeded != null) {
      throw exceeded;
    }
    if (e.runtimeType.toString() == 'ArchiveLimitException') {
      throw ArchiveLimitExceededException(
        '归档条目 "${output.entryName}" 实际解压大小超过声明上限: ${e.message}',
      );
    }
    rethrow;
  }
  final exceeded = output.limitExceeded;
  if (exceeded != null) {
    throw exceeded;
  }
}

/// Extracts a ZIP archive into [destDir] by streaming each entry straight to
/// disk, the same pattern `package:archive`'s own `extractFileToDisk` uses.
/// Neither the archive bytes nor any entry's content is fully held in memory,
/// so multi-hundred-megabyte snapshots restore with flat memory use.
///
/// [resolveEntryPath] maps an archive entry name to a path relative to
/// [destDir]; it may throw to abort extraction (unsafe-name rejection).
/// [maxTotalBytes], [maxEntryBytes], and [maxEntries] bound actual
/// decompressed bytes written and extracted file count regardless of declared
/// ZIP header sizes; exceeding any cap throws [ArchiveLimitExceededException]
/// (a [FormatException]) immediately and removes any files already extracted.
/// Optional [onEntry] runs just before an entry is written, receiving the
/// entry's declared uncompressed size for progress reporting.
Future<void> extractArchiveToDisk(
  String archivePath,
  String destDir, {
  required String Function(String entryName) resolveEntryPath,
  required int maxTotalBytes,
  required int maxEntryBytes,
  required int maxEntries,
  void Function(String entryName, int uncompressedSize)? onEntry,
}) async {
  RangeError.checkNotNegative(maxTotalBytes, 'maxTotalBytes');
  RangeError.checkNotNegative(maxEntryBytes, 'maxEntryBytes');
  RangeError.checkNotNegative(maxEntries, 'maxEntries');

  final input = InputFileStream(archivePath);
  final extractedFiles = <String>[];
  var entryCount = 0;
  var totalBytesWritten = 0;
  try {
    final archive = ZipDecoder().decodeStream(input);
    for (final entry in archive) {
      if (entry.isSymbolicLink) {
        throw FormatException('不安全的归档符号链接: ${entry.name}');
      }
      if (!entry.isFile) continue;
      entryCount++;
      if (entryCount > maxEntries) {
        throw ArchiveLimitExceededException('归档文件数量超过上限 ($maxEntries)');
      }
      onEntry?.call(entry.name, entry.size);
      final outputPath = p.join(destDir, resolveEntryPath(entry.name));
      Directory(p.dirname(outputPath)).createSync(recursive: true);
      extractedFiles.add(outputPath);
      final rawOutput = OutputFileStream(outputPath);
      final boundedOutput = BoundedOutputStream(
        rawOutput,
        entryName: entry.name,
        maxEntryBytes: maxEntryBytes,
        maxTotalBytes: maxTotalBytes,
        priorTotalBytes: totalBytesWritten,
      );
      try {
        writeArchiveEntryBounded(entry, boundedOutput);
      } finally {
        await rawOutput.close();
      }
      totalBytesWritten += boundedOutput.bytesWritten;
    }
  } catch (_) {
    _cleanupExtractedFiles(extractedFiles);
    rethrow;
  } finally {
    await input.close();
  }
}

/// Best-effort cleanup of files written during an aborted extraction.
void _cleanupExtractedFiles(List<String> paths) {
  for (final filePath in paths.reversed) {
    try {
      final file = File(filePath);
      if (file.existsSync()) {
        file.deleteSync();
      }
    } catch (_) {
      // Best-effort cleanup; never mask the original extraction error.
    }
  }
}

/// Collects the single digest emitted by [Hash.startChunkedConversion].
class _DigestSink implements Sink<Digest> {
  Digest? _digest;

  Digest get digest => _digest ?? (throw StateError('no digest collected'));

  @override
  void add(Digest data) => _digest = data;

  @override
  void close() {}
}

/// Runs [archiveFileSha256] on a background isolate.
///
/// Hashing is pure path-in/digest-out, and the archives this guards reach
/// hundreds of megabytes — hashing them on the main isolate froze the UI for
/// the whole read. Static + pure so the [Isolate.run] closure captures nothing
/// but the path string (same pattern as the "crash-hunt PR1" isolate moves in
/// `course_repository.dart`).
Future<String> archiveFileSha256OffMainThread(String path) {
  return Isolate.run(() => archiveFileSha256(path));
}

/// Parses a `SHA256SUMS` manifest at [sumsPath] and re-hashes every listed
/// entry (resolved under [baseDir]), throwing [FormatException] on a missing
/// manifest, a malformed line, or a digest mismatch.
///
/// Single source of truth for the two historical copies of this loop — the
/// download-time check in `RemoteBackupService` and the boot-time re-check in
/// `RestoreApplier` — so their verification can never drift apart.
void verifySha256SumsFile(String sumsPath, String baseDir) {
  final sumsFile = File(sumsPath);
  if (!sumsFile.existsSync()) {
    throw const FormatException('备份包缺少 SHA256SUMS');
  }
  for (final line in sumsFile.readAsLinesSync()) {
    if (line.trim().isEmpty) continue;
    final match = RegExp(r'^([0-9a-f]{64})  (.+)$').firstMatch(line.trim());
    if (match == null) {
      throw FormatException('SHA256SUMS 行格式错误: $line');
    }
    final digest = archiveFileSha256(p.join(baseDir, match.group(2)!));
    if (digest != match.group(1)!) {
      throw FormatException('备份包文件校验失败: ${match.group(2)}');
    }
  }
}

/// Runs [verifySha256SumsFile] on a background isolate. The entries it
/// re-hashes include `course.db`, which can reach hundreds of megabytes —
/// see [archiveFileSha256OffMainThread] for why that must leave the main
/// isolate.
Future<void> verifySha256SumsFileOffMainThread(
  String sumsPath,
  String baseDir,
) {
  return Isolate.run(() => verifySha256SumsFile(sumsPath, baseDir));
}
