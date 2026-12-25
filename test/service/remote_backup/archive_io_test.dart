// Dart imports:
import 'dart:io';
import 'dart:typed_data';

// Package imports:
import 'package:archive/archive.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;

// Project imports:
import 'package:turna/service/remote_backup/archive_io.dart';

/// Rewrites the declared uncompressed size in both Local File Headers
/// (PK\x03\x04, offset +22) and Central Directory Headers (PK\x01\x02,
/// offset +24) to [spoofedSize] for any entry matching [targetUncompressedSize].
Uint8List _spoofZipUncompressedSize(
  List<int> zipBytes, {
  required int targetUncompressedSize,
  required int spoofedSize,
}) {
  final out = Uint8List.fromList(zipBytes);
  final data = ByteData.sublistView(out);
  for (var i = 0; i + 30 <= out.length; i++) {
    // Local file header signature: 0x04034b50
    if (out[i] == 0x50 &&
        out[i + 1] == 0x4B &&
        out[i + 2] == 0x03 &&
        out[i + 3] == 0x04) {
      if (data.getUint32(i + 22, Endian.little) == targetUncompressedSize) {
        data.setUint32(i + 22, spoofedSize, Endian.little);
      }
    }
    // Central directory header signature: 0x02014b50
    if (i + 46 <= out.length &&
        out[i] == 0x50 &&
        out[i + 1] == 0x4B &&
        out[i + 2] == 0x01 &&
        out[i + 3] == 0x02) {
      if (data.getUint32(i + 24, Endian.little) == targetUncompressedSize) {
        data.setUint32(i + 24, spoofedSize, Endian.little);
      }
    }
  }
  return out;
}

void main() {
  late Directory tmp;

  setUp(() async {
    tmp = await Directory.systemTemp.createTemp('turna_archive_io_test_');
  });

  tearDown(() async {
    if (tmp.existsSync()) {
      tmp.deleteSync(recursive: true);
    }
  });

  File writeZip(String name, Archive archive) {
    final file = File(p.join(tmp.path, name));
    file.writeAsBytesSync(ZipEncoder().encode(archive));
    return file;
  }

  test('extracts valid archive within configured limits', () async {
    final archive = Archive()
      ..add(ArchiveFile.bytes('a.txt', 'hello'.codeUnits))
      ..add(ArchiveFile.bytes('sub/b.txt', 'world'.codeUnits));
    final zip = writeZip('valid.zip', archive);
    final dest = Directory(p.join(tmp.path, 'out'))..createSync();

    final seen = <String>[];
    await extractArchiveToDisk(
      zip.path,
      dest.path,
      resolveEntryPath: (name) => name,
      maxTotalBytes: 1024,
      maxEntryBytes: 512,
      maxEntries: 4,
      onEntry: (name, _) => seen.add(name),
    );

    expect(seen, ['a.txt', 'sub/b.txt']);
    expect(File(p.join(dest.path, 'a.txt')).readAsStringSync(), 'hello');
    expect(File(p.join(dest.path, 'sub', 'b.txt')).readAsStringSync(), 'world');
  });

  test(
      'aborts and cleans up partial output when a single entry exceeds maxEntryBytes',
      () async {
    final payload = Uint8List(4096)..fillRange(0, 4096, 0x41);
    final archive = Archive()
      ..add(ArchiveFile.bytes('small.txt', 'ok'.codeUnits))
      ..add(ArchiveFile.bytes('big.bin', payload));
    final zip = writeZip('oversized_entry.zip', archive);
    final dest = Directory(p.join(tmp.path, 'out'))..createSync();

    await expectLater(
      extractArchiveToDisk(
        zip.path,
        dest.path,
        resolveEntryPath: (name) => name,
        maxTotalBytes: 1024 * 1024,
        maxEntryBytes: 1024,
        maxEntries: 10,
      ),
      throwsA(isA<ArchiveLimitExceededException>()),
    );

    expect(File(p.join(dest.path, 'small.txt')).existsSync(), isFalse);
    expect(File(p.join(dest.path, 'big.bin')).existsSync(), isFalse);
  });

  test(
    'aborts and cleans up all files when cumulative bytes exceed maxTotalBytes',
    () async {
      final chunk = Uint8List(600)..fillRange(0, 600, 0x42);
      final archive = Archive()
        ..add(ArchiveFile.bytes('one.bin', chunk))
        ..add(ArchiveFile.bytes('two.bin', chunk));
      final zip = writeZip('oversized_total.zip', archive);
      final dest = Directory(p.join(tmp.path, 'out'))..createSync();

      await expectLater(
        extractArchiveToDisk(
          zip.path,
          dest.path,
          resolveEntryPath: (name) => name,
          maxTotalBytes: 1000,
          maxEntryBytes: 800,
          maxEntries: 10,
        ),
        throwsA(isA<FormatException>()),
      );

      expect(File(p.join(dest.path, 'one.bin')).existsSync(), isFalse);
      expect(File(p.join(dest.path, 'two.bin')).existsSync(), isFalse);
    },
  );

  test(
    'aborts and cleans up extracted files when entry count exceeds maxEntries',
    () async {
      final archive = Archive()
        ..add(ArchiveFile.bytes('1.txt', [1]))
        ..add(ArchiveFile.bytes('2.txt', [2]))
        ..add(ArchiveFile.bytes('3.txt', [3]));
      final zip = writeZip('too_many.zip', archive);
      final dest = Directory(p.join(tmp.path, 'out'))..createSync();

      await expectLater(
        extractArchiveToDisk(
          zip.path,
          dest.path,
          resolveEntryPath: (name) => name,
          maxTotalBytes: 1024,
          maxEntryBytes: 1024,
          maxEntries: 2,
        ),
        throwsA(isA<ArchiveLimitExceededException>()),
      );

      expect(File(p.join(dest.path, '1.txt')).existsSync(), isFalse);
      expect(File(p.join(dest.path, '2.txt')).existsSync(), isFalse);
      expect(File(p.join(dest.path, '3.txt')).existsSync(), isFalse);
    },
  );

  test(
    'rejects deflate zip bomb even when ZIP headers spoof a tiny entry.size',
    () async {
      // 64 KiB of zeros compresses to ~100 bytes with deflate.
      const actualSize = 64 * 1024;
      final bombPayload = Uint8List(actualSize);
      final archive = Archive()
        ..add(ArchiveFile.bytes('bomb.bin', bombPayload));
      final rawZip = ZipEncoder().encode(archive);
      final spoofedZip = _spoofZipUncompressedSize(
        rawZip,
        targetUncompressedSize: actualSize,
        spoofedSize: 1,
      );
      final zipFile = File(p.join(tmp.path, 'spoofed_bomb.zip'))
        ..writeAsBytesSync(spoofedZip);
      final dest = Directory(p.join(tmp.path, 'out'))..createSync();

      // Confirm the ZIP header really claims 1 byte.
      final probe = InputFileStream(zipFile.path);
      try {
        final decoded = ZipDecoder().decodeStream(probe);
        expect(decoded.files.single.size, 1);
      } finally {
        await probe.close();
      }

      await expectLater(
        extractArchiveToDisk(
          zipFile.path,
          dest.path,
          resolveEntryPath: (name) => name,
          maxTotalBytes: 4096,
          maxEntryBytes: 4096,
          maxEntries: 10,
        ),
        throwsA(isA<ArchiveLimitExceededException>()),
      );

      expect(File(p.join(dest.path, 'bomb.bin')).existsSync(), isFalse);
    },
  );
}
