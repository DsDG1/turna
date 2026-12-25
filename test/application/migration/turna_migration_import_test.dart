// turna-migration-v1 import tests (ADR 0043): export → import
// round-trip, checksum tampering, zip-slip, schema-too-new and the
// legacy-ignore disposition — imported Anki rows are ignored entirely
// (v1 retired, Step 6).

import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:archive/archive.dart';
import 'package:crypto/crypto.dart' as crypto;
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:turna/application/migration/turna_migration_export.dart';
import 'package:turna/application/migration/turna_migration_import.dart';
import 'package:turna/data/course_database.dart';
import 'package:turna/di/injection.dart';

import '../../helpers/in_memory_course_db.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  ensureSqliteLibForTestHost();

  late Directory tmp;
  late CourseDatabase source;
  late CourseDatabase target;

  setUp(() async {
    tmp = await Directory.systemTemp.createTemp('turna_migration_import');
    source = await seedInMemoryCourseDb();
    target = await seedInMemoryCourseDb();
  });

  tearDown(() async {
    await source.close();
    await target.close();
    if (tmp.existsSync()) tmp.deleteSync(recursive: true);
  });

  Future<File> buildPackage() async {
    SharedPreferences.setMockInitialValues({
      'game.score': 42,
      'courseScope': '',
    });
    final prefs = await SharedPreferences.getInstance();
    final exporter = TurnaMigrationExporter(
      db: source,
      prefs: prefs,
      appVersion: '0.7.1-test',
    );
    final result = await exporter.exportTo(tmp);
    return result.zipFile;
  }

  test('export → import round-trip restores non-Anki data', () async {
    // Seed one non-Anki SRS row in the source DB.
    await source.customStatement(
      "INSERT INTO srs_states (word_id, queue, due_at, interval_days, ease, "
      "reps, lapses, is_leech, is_suspended, is_buried, type) VALUES "
      "('w-1', 'srs', 10, 3, 2.5, 4, 0, 0, 0, 0, 'word')",
    );
    final zip = await buildPackage();

    final importer = TurnaMigrationImporter(db: target);
    final result = await importer.importFrom(zip);

    expect(result.applied, isTrue, reason: 'a valid package must apply');
    expect(result.restoredSrsStates, 1);
    final restored = await target
        .customSelect(
          "SELECT interval_days FROM srs_states WHERE word_id = 'w-1'",
        )
        .get();
    expect(restored.single.read<int>('interval_days'), 3);
  });

  test('legacy Anki rows are ignored; the rest of the package still applies',
      () async {
    await source.customStatement(
      "INSERT INTO srs_states (word_id, queue, due_at, interval_days, ease, "
      "reps, lapses, is_leech, is_suspended, is_buried, type) VALUES "
      "('w-non-anki', 'srs', 10, 3, 2.5, 4, 0, 0, 0, 0, 'word')",
    );
    final baseZip = await buildPackage();
    final archive = ZipDecoder().decodeBytes(await baseZip.readAsBytes());
    final historicalZip = await replaceEntryWithChecksum(
      archive,
      'anki_sources.jsonl',
      utf8.encode(
        '${jsonEncode({'schemaVersion': 1, 'import_id': 'legacy-imp-1'})}\n',
      ),
      tmp.path,
      'legacy',
    );

    final importer = TurnaMigrationImporter(db: target);
    final result = await importer.importFrom(historicalZip);

    expect(result.applied, isTrue);
    expect(result.restoredSrsStates, 1);
    expect(result.legacyIgnoredImports, ['legacy-imp-1']);
    // The retired `anki_imports` table must neither exist nor be queried or
    // recreated on import (ADR 0043 / schema v35).
    final legacyTable = await target
        .customSelect(
          "SELECT name FROM sqlite_master WHERE type = 'table' "
          "AND name = 'anki_imports'",
        )
        .get();
    expect(legacyTable, isEmpty,
        reason: 'retired anki_imports table must never be created');
  });

  test('checksum tampering is rejected with zero writes', () async {
    final zip = await buildPackage();
    final archive = ZipDecoder().decodeBytes(await zip.readAsBytes());
    final tampered = rebuildZip(
      archive,
      'settings.json',
      utf8.encode(
        jsonEncode({
          'schemaVersion': 1,
          'entries': {'tampered': true}
        }),
      ),
      '${tmp.path}/tampered.zip',
    );

    final importer = TurnaMigrationImporter(db: target);
    final result = await importer.importFrom(tampered);

    expect(result.applied, isFalse);
    expect(result.rejection, TurnaMigrationImportRejection.checksumMismatch);
    // Zero partial restore: the round-trip test proves srs rows are written
    // on success, so a zero count here proves nothing was applied.
    final rows = await target
        .customSelect(
          'SELECT COUNT(*) AS n FROM srs_states',
        )
        .get();
    expect(rows.single.read<int>('n'), 0);
  });

  test('zip-slip entries are rejected outright', () async {
    final zip = await buildPackage();
    final archive = ZipDecoder().decodeBytes(await zip.readAsBytes());
    final withEvil = addEntry(
      archive,
      ArchiveFile('../evil.txt', 1, [0]),
      '${tmp.path}/evil.zip',
    );
    final evil = File('${tmp.path}/evil.zip')
      ..writeAsBytesSync(ZipEncoder().encode(withEvil));

    final result = await TurnaMigrationImporter(db: target).importFrom(evil);

    expect(result.applied, isFalse);
    expect(result.rejection, TurnaMigrationImportRejection.zipSlipEntry);
  });

  test('a newer schema version is refused fail-closed', () async {
    final zip = await buildPackage();
    final archive = ZipDecoder().decodeBytes(await zip.readAsBytes());
    final manifest =
        jsonDecode(utf8.decode(entryBytes(archive, 'manifest.json')))
            as Map<String, dynamic>;
    manifest['schemaVersion'] = kTurnaMigrationSchemaVersion + 1;
    final manifestBytes = utf8.encode(jsonEncode(manifest));

    // Rewrite SHA256SUMS to stay internally consistent — the version gate
    // must fire regardless of checksums.
    final future = await replaceEntryWithChecksum(
      archive,
      'manifest.json',
      manifestBytes,
      tmp.path,
      'future',
    );

    final result = await TurnaMigrationImporter(db: target).importFrom(future);

    expect(result.applied, isFalse);
    expect(result.rejection, TurnaMigrationImportRejection.schemaTooNew);
  });

  test('a non-zip file is rejected', () async {
    final junk = File('${tmp.path}/junk.zip')
      ..writeAsStringSync('this is not a zip');
    final result = await TurnaMigrationImporter(db: target).importFrom(junk);
    expect(result.applied, isFalse);
    expect(result.rejection, TurnaMigrationImportRejection.notAZip);
  });

  test('the generated GetIt factory resolves the importer', () async {
    // Regression: the generated lazySingleton resolves gh<Directory>() +
    // gh<int>() (mediaRoot + minFreeBytes). setupLocator() registers both in
    // the manual track; replicate that wiring so the factory can build —
    // without it the first getIt<TurnaMigrationImporter>() threw.
    await getIt.reset();
    getIt.registerSingleton<CourseDatabase>(target);
    getIt.registerSingleton<Directory>(Directory.systemTemp);
    getIt.registerSingleton<int>(64 * 1024 * 1024);
    configureDependencies();

    expect(getIt<TurnaMigrationImporter>(), isA<TurnaMigrationImporter>());
  });

  test('rejects compressed archive exceeding maxCompressedBytes before decode',
      () async {
    final zip = await buildPackage();
    final zipBytes = await zip.length();

    final importer = TurnaMigrationImporter.withLimits(
      db: target,
      maxCompressedBytes: zipBytes - 1,
    );
    final result = await importer.importFrom(zip);

    expect(result.applied, isFalse);
    expect(result.rejection, TurnaMigrationImportRejection.archiveTooLarge);
  });

  test('rejects archive when a single entry exceeds maxEntryBytes', () async {
    final baseZip = await buildPackage();
    final archive = ZipDecoder().decodeBytes(await baseZip.readAsBytes());
    final oversizedPayload = Uint8List(8192)..fillRange(0, 8192, 0x78);
    final withBig = addEntry(
      archive,
      ArchiveFile.bytes('media/oversized.bin', oversizedPayload),
      '${tmp.path}/big_entry.zip',
    );
    final bigFile = File('${tmp.path}/big_entry.zip')
      ..writeAsBytesSync(ZipEncoder().encode(withBig));

    final importer = TurnaMigrationImporter.withLimits(
      db: target,
      maxEntryBytes: 2048,
    );
    final result = await importer.importFrom(bigFile);

    expect(result.applied, isFalse);
    expect(result.rejection, TurnaMigrationImportRejection.archiveTooLarge);
    final rows =
        await target.customSelect('SELECT COUNT(*) AS n FROM srs_states').get();
    expect(rows.single.read<int>('n'), 0);
  });

  test(
      'rejects archive when cumulative decompressed bytes exceed maxUncompressedBytes',
      () async {
    final baseZip = await buildPackage();
    final archive = ZipDecoder().decodeBytes(await baseZip.readAsBytes());
    final chunk = Uint8List(2048)..fillRange(0, 2048, 0x61);
    final withTwo = Archive()
      ..add(ArchiveFile.bytes('media/a.bin', chunk))
      ..add(ArchiveFile.bytes('media/b.bin', chunk));
    for (final entry in archive.files) {
      withTwo.add(ArchiveFile(entry.name, entry.size, entry.content));
    }
    final cumulativeFile = File('${tmp.path}/cumulative.zip')
      ..writeAsBytesSync(ZipEncoder().encode(withTwo));

    final importer = TurnaMigrationImporter.withLimits(
      db: target,
      maxEntryBytes: 4096,
      maxUncompressedBytes: 3000,
    );
    final result = await importer.importFrom(cumulativeFile);

    expect(result.applied, isFalse);
    expect(result.rejection, TurnaMigrationImportRejection.archiveTooLarge);
  });

  test(
      'rejects archive with spoofed smaller ZIP header size based on actual bytes',
      () async {
    final baseZip = await buildPackage();
    final archive = ZipDecoder().decodeBytes(await baseZip.readAsBytes());
    const actualBombSize = 64 * 1024;
    final bombPayload = Uint8List(actualBombSize);
    final withBomb = addEntry(
      archive,
      ArchiveFile.bytes('media/bomb.bin', bombPayload),
      '${tmp.path}/spoofed.zip',
    );
    final rawZip = ZipEncoder().encode(withBomb);
    final spoofedBytes = _spoofZipUncompressedSize(
      rawZip,
      targetUncompressedSize: actualBombSize,
      spoofedSize: 1,
    );
    final spoofedFile = File('${tmp.path}/spoofed.zip')
      ..writeAsBytesSync(spoofedBytes);

    final importer = TurnaMigrationImporter.withLimits(
      db: target,
      maxEntryBytes: 8192,
      maxUncompressedBytes: 16384,
    );
    final result = await importer.importFrom(spoofedFile);

    expect(result.applied, isFalse);
    expect(result.rejection, TurnaMigrationImportRejection.archiveTooLarge);
  });

  test('rejects archive when file entry count exceeds maxEntries', () async {
    final zip = await buildPackage();
    final importer = TurnaMigrationImporter.withLimits(
      db: target,
      maxEntries: 5,
    );
    final result = await importer.importFrom(zip);

    expect(result.applied, isFalse);
    expect(result.rejection, TurnaMigrationImportRejection.archiveTooLarge);
  });
}

String _shaOfBytes(List<int> bytes) => crypto.sha256.convert(bytes).toString();

/// archive 4.x entries are immutable — rebuild the zip replacing [name].
File rebuildZip(Archive archive, String name, List<int> bytes, String outPath) {
  final rebuilt = Archive();
  for (final entry in archive.files) {
    if (entry.name == name) {
      rebuilt.add(ArchiveFile(name, bytes.length, bytes));
    } else {
      rebuilt.add(ArchiveFile(entry.name, entry.size, entry.content));
    }
  }
  final out = File(outPath);
  out.writeAsBytesSync(ZipEncoder().encode(rebuilt));
  return out;
}

/// Replaces [name] in [archive] and updates its digest in `SHA256SUMS`.
Future<File> replaceEntryWithChecksum(
  Archive archive,
  String name,
  List<int> bytes,
  String workDir,
  String tag,
) async {
  final entrySha = _shaOfBytes(bytes);
  final newBody = StringBuffer();
  for (final line
      in utf8.decode(entryBytes(archive, 'SHA256SUMS')).split('\n')) {
    final trimmed = line.trim();
    if (trimmed.isEmpty) continue;
    final split = trimmed.indexOf('  ');
    if (split > 0 && trimmed.substring(split + 2) == name) {
      newBody.writeln('$entrySha  $name');
    } else {
      newBody.writeln(trimmed);
    }
  }
  final step1 = rebuildZip(
    archive,
    name,
    bytes,
    '$workDir/$tag-step1.zip',
  );
  return rebuildZip(
    ZipDecoder().decodeBytes(await step1.readAsBytes()),
    'SHA256SUMS',
    utf8.encode(newBody.toString()),
    '$workDir/$tag.zip',
  );
}

List<int> entryBytes(Archive archive, String name) =>
    archive.files.firstWhere((e) => e.name == name).content as List<int>;

Archive addEntry(Archive archive, ArchiveFile extra, String outPath) {
  final rebuilt = Archive()..add(extra);
  for (final entry in archive.files) {
    rebuilt.add(ArchiveFile(entry.name, entry.size, entry.content));
  }
  return rebuilt;
}

Uint8List _spoofZipUncompressedSize(
  List<int> zipBytes, {
  required int targetUncompressedSize,
  required int spoofedSize,
}) {
  final out = Uint8List.fromList(zipBytes);
  final data = ByteData.sublistView(out);
  for (var i = 0; i + 30 <= out.length; i++) {
    if (out[i] == 0x50 &&
        out[i + 1] == 0x4B &&
        out[i + 2] == 0x03 &&
        out[i + 3] == 0x04) {
      if (data.getUint32(i + 22, Endian.little) == targetUncompressedSize) {
        data.setUint32(i + 22, spoofedSize, Endian.little);
      }
    }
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
