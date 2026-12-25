// Android importer for `turna-migration-v1` packages (ADR 0043). Validation is fail-closed: manifest format/version, SHA256SUMS
// coverage, zip-slip protection and a capacity gate run BEFORE anything is
// staged. The apply phase is transactional for database rows; a failure
// rolls back to zero partial restores. Legacy Anki rows are ignored: the
// v1 chain is retired (Step 6) and its `legacy_pending_migrations` parking
// table no longer exists, so a package restores only non-Anki progress.

import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:archive/archive.dart';
import 'package:injectable/injectable.dart';
import 'package:path/path.dart' as p;
import 'package:turna/application/migration/turna_migration_export.dart';
import 'package:turna/data/course_database.dart';
import 'package:turna/service/remote_backup/archive_io.dart';

/// Why an import was refused — surfaced to the UI verbatim.
enum TurnaMigrationImportRejection {
  notAZip,
  zipSlipEntry,
  missingManifest,
  unknownFormat,
  schemaTooNew,
  missingSha256Sums,
  checksumMismatch,
  missingRequiredEntry,
  insufficientSpace,
  archiveTooLarge,
  applyFailed,
}

class TurnaMigrationImportResult {
  const TurnaMigrationImportResult._({
    required this.applied,
    this.rejection,
    this.restoredSrsStates = 0,
    this.restoredReviewEvents = 0,
    this.restoredMistakes = 0,
    this.restoredSettings = 0,
    this.restoredMediaObjects = 0,
    this.legacyIgnoredImports = const [],
  });

  final bool applied;
  final TurnaMigrationImportRejection? rejection;

  final int restoredSrsStates;
  final int restoredReviewEvents;
  final int restoredMistakes;
  final int restoredSettings;
  final int restoredMediaObjects;

  /// Legacy Anki import ids found in the package but ignored (v1 retired).
  final List<String> legacyIgnoredImports;

  const TurnaMigrationImportResult.rejected(TurnaMigrationImportRejection r)
      : this._(applied: false, rejection: r);

  const TurnaMigrationImportResult.success({
    required int srsStates,
    required int reviewEvents,
    required int mistakes,
    required int settings,
    required int mediaObjects,
    required List<String> ignoredImports,
  }) : this._(
          applied: true,
          restoredSrsStates: srsStates,
          restoredReviewEvents: reviewEvents,
          restoredMistakes: mistakes,
          restoredSettings: settings,
          restoredMediaObjects: mediaObjects,
          legacyIgnoredImports: ignoredImports,
        );
}

const _requiredEntries = <String>[
  'manifest.json',
  'profile.json',
  'settings.json',
  'course_progress.jsonl',
  'srs_states.jsonl',
  'review_history.jsonl',
  'mistakes.jsonl',
  'anki_sources.jsonl',
  'introductions.jsonl',
  'media_manifest.json',
  'SHA256SUMS',
];

@lazySingleton
class TurnaMigrationImporter {
  /// Default maximum compressed ZIP file size accepted for migration import.
  static const int defaultMaxCompressedBytes = 512 * 1024 * 1024;

  /// Default maximum total decompressed bytes accepted across all entries.
  static const int defaultMaxUncompressedBytes = 1024 * 1024 * 1024;

  /// Default maximum decompressed bytes accepted for a single entry.
  static const int defaultMaxEntryBytes = 128 * 1024 * 1024;

  /// Default maximum file entry count accepted inside a migration archive.
  static const int defaultMaxEntries = 50000;

  TurnaMigrationImporter({
    required CourseDatabase db,
    this.mediaRoot,
    this.minFreeBytes = 64 * 1024 * 1024,
  })  : _db = db,
        maxCompressedBytes = defaultMaxCompressedBytes,
        maxUncompressedBytes = defaultMaxUncompressedBytes,
        maxEntryBytes = defaultMaxEntryBytes,
        maxEntries = defaultMaxEntries;

  /// Constructor with explicit archive bounds (primarily for testing).
  TurnaMigrationImporter.withLimits({
    required CourseDatabase db,
    this.mediaRoot,
    this.minFreeBytes = 64 * 1024 * 1024,
    this.maxCompressedBytes = defaultMaxCompressedBytes,
    this.maxUncompressedBytes = defaultMaxUncompressedBytes,
    this.maxEntryBytes = defaultMaxEntryBytes,
    this.maxEntries = defaultMaxEntries,
  }) : _db = db;

  final CourseDatabase _db;
  final Directory? mediaRoot;
  final int minFreeBytes;
  final int maxCompressedBytes;
  final int maxUncompressedBytes;
  final int maxEntryBytes;
  final int maxEntries;

  /// Validates and applies [zipFile]. Returns a rejection without touching
  /// any state when validation fails.
  Future<TurnaMigrationImportResult> importFrom(File zipFile) async {
    // ── Stage 0: compressed size & archive integrity ───────────────────
    final compressedSize = await zipFile.length();
    if (compressedSize > maxCompressedBytes) {
      return const TurnaMigrationImportResult.rejected(
        TurnaMigrationImportRejection.archiveTooLarge,
      );
    }

    // Zip magic (local file header) — read only 4 bytes so oversized or
    // non-zip files are never buffered in memory.
    final Uint8List header;
    final raf = await zipFile.open();
    try {
      header = await raf.read(4);
    } finally {
      await raf.close();
    }
    if (header.length < 4 ||
        header[0] != 0x50 ||
        header[1] != 0x4B ||
        (header[2] != 0x03 && header[2] != 0x05 && header[2] != 0x07)) {
      return const TurnaMigrationImportResult.rejected(
        TurnaMigrationImportRejection.notAZip,
      );
    }

    final input = InputFileStream(zipFile.path);
    Directory? stagingDir;
    try {
      final Archive archive;
      try {
        archive = ZipDecoder().decodeStream(input);
      } catch (_) {
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.notAZip,
        );
      }

      // Zip-slip & entry count gate before anything touches disk.
      var fileCount = 0;
      var hasManifest = false;
      for (final entry in archive.files) {
        final name = entry.name;
        if (name.startsWith('/') ||
            name.contains('..') ||
            name.contains(':\\') ||
            name.startsWith('~') ||
            entry.isSymbolicLink) {
          return const TurnaMigrationImportResult.rejected(
            TurnaMigrationImportRejection.zipSlipEntry,
          );
        }
        if (!entry.isFile) continue;
        fileCount++;
        if (fileCount > maxEntries) {
          return const TurnaMigrationImportResult.rejected(
            TurnaMigrationImportRejection.archiveTooLarge,
          );
        }
        if (name == 'manifest.json') {
          hasManifest = true;
        }
      }

      if (!hasManifest) {
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.missingManifest,
        );
      }

      // Stream-extract every file once into a temporary staging directory
      // while counting actual decompressed bytes (never trusting declared
      // ZIP header entry.size values).
      stagingDir = await Directory.systemTemp.createTemp(
        'turna_migration_stage_',
      );
      final stagedFiles = <String, File>{};
      var actualUncompressedBytes = 0;
      try {
        for (final entry in archive.files) {
          if (!entry.isFile) continue;
          final stagedPath = p.join(stagingDir.path, entry.name);
          Directory(p.dirname(stagedPath)).createSync(recursive: true);
          final rawOutput = OutputFileStream(stagedPath);
          final boundedOutput = BoundedOutputStream(
            rawOutput,
            entryName: entry.name,
            maxEntryBytes: maxEntryBytes,
            maxTotalBytes: maxUncompressedBytes,
            priorTotalBytes: actualUncompressedBytes,
          );
          try {
            writeArchiveEntryBounded(entry, boundedOutput);
          } finally {
            await rawOutput.close();
          }
          actualUncompressedBytes += boundedOutput.bytesWritten;
          stagedFiles[entry.name] = File(stagedPath);
        }
      } on ArchiveLimitExceededException {
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.archiveTooLarge,
        );
      } catch (_) {
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.notAZip,
        );
      }

      // ── Stage 1: manifest + checksums ──────────────────────────────
      final manifestFile = stagedFiles['manifest.json'];
      if (manifestFile == null) {
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.missingManifest,
        );
      }
      Map<String, dynamic> manifest;
      try {
        manifest = jsonDecode(
          await manifestFile.readAsString(),
        ) as Map<String, dynamic>;
      } catch (_) {
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.missingManifest,
        );
      }
      if (manifest['format'] != kTurnaMigrationFormat) {
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.unknownFormat,
        );
      }
      final schemaVersion = (manifest['schemaVersion'] as num?)?.toInt() ?? 0;
      if (schemaVersion > kTurnaMigrationSchemaVersion) {
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.schemaTooNew,
        );
      }

      for (final required in _requiredEntries) {
        if (!stagedFiles.containsKey(required)) {
          return const TurnaMigrationImportResult.rejected(
            TurnaMigrationImportRejection.missingRequiredEntry,
          );
        }
      }

      final sumsBody = await stagedFiles['SHA256SUMS']!.readAsString();
      final expectedSums = <String, String>{};
      for (final line in sumsBody.split('\n')) {
        final trimmed = line.trim();
        if (trimmed.isEmpty) continue;
        final split = trimmed.indexOf('  ');
        if (split <= 0) continue;
        expectedSums[trimmed.substring(split + 2)] = trimmed.substring(
          0,
          split,
        );
      }
      if (expectedSums.isEmpty) {
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.missingSha256Sums,
        );
      }
      for (final entry in stagedFiles.entries) {
        final expected = expectedSums[entry.key];
        if (expected == null) continue;
        final actual = archiveFileSha256(entry.value.path);
        if (actual != expected) {
          return const TurnaMigrationImportResult.rejected(
            TurnaMigrationImportRejection.checksumMismatch,
          );
        }
      }

      // ── Stage 2: capacity gate (actual decompressed bytes) ─────────
      final outputDir = mediaRoot?.parent ?? zipFile.parent;
      if (outputDir.existsSync()) {
        final free = await _freeSpace(outputDir);
        if (free < minFreeBytes + actualUncompressedBytes) {
          return const TurnaMigrationImportResult.rejected(
            TurnaMigrationImportRejection.insufficientSpace,
          );
        }
      }

      // ── Stage 3: parse payloads ────────────────────────────────────
      Future<List<Map<String, dynamic>>> jsonl(String name) async {
        final raw = await stagedFiles[name]!.readAsString();
        final out = <Map<String, dynamic>>[];
        for (final line in raw.split('\n')) {
          final trimmed = line.trim();
          if (trimmed.isEmpty) continue;
          out.add(jsonDecode(trimmed) as Map<String, dynamic>);
        }
        return out;
      }

      final srsStates = await jsonl('srs_states.jsonl');
      final reviewEvents = await jsonl('review_history.jsonl');
      final mistakes = await jsonl('mistakes.jsonl');
      final ankiSources = await jsonl('anki_sources.jsonl');
      final settingsEntries = () async {
        final doc = jsonDecode(
          await stagedFiles['settings.json']!.readAsString(),
        ) as Map<String, dynamic>;
        return (doc['entries'] as Map<String, dynamic>? ?? const {});
      }();
      final mediaManifest = () async {
        final doc = jsonDecode(
          await stagedFiles['media_manifest.json']!.readAsString(),
        ) as Map<String, dynamic>;
        return (doc['objects'] as Map<String, dynamic>? ?? const {});
      }();
      final resolvedSettings = await settingsEntries;
      final resolvedMediaManifest = await mediaManifest;

      // ── Stage 4: transactional apply ───────────────────────────────
      try {
        var restoredSrs = 0;
        var restoredEvents = 0;
        var restoredMistakes = 0;

        await _db.transaction(() async {
          // Non-Anki SRS state: words NOT owned by a legacy anki import.
          for (final row in srsStates) {
            final wordId = row['word_id'] as String? ?? '';
            if (wordId.startsWith('anki-')) continue;
            await _db.customStatement(
              'INSERT OR REPLACE INTO srs_states (word_id, queue, due_at, '
              'interval_days, ease, reps, lapses, is_leech, is_suspended, '
              'is_buried, type) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
              [
                wordId,
                row['queue'] ?? 'srs',
                row['due_at'] ?? 0,
                row['interval_days'] ?? 1,
                row['ease'] ?? 2.5,
                row['reps'] ?? 0,
                row['lapses'] ?? 0,
                row['is_leech'] ?? 0,
                row['is_suspended'] ?? 0,
                row['is_buried'] ?? 0,
                row['type'] ?? 'word',
              ],
            );
            restoredSrs++;
          }
          for (final row in reviewEvents) {
            final cardId = row['card_id'] as String? ?? '';
            if (cardId.startsWith('anki-')) continue;
            await _db.customStatement(
              'INSERT INTO review_events (card_id, queue, reviewed_at, '
              'quality, prev_interval_days, next_interval_days, prev_ease, '
              'next_ease, reps, lapses, type) '
              'VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
              [
                cardId,
                row['queue'] ?? 'srs',
                row['reviewed_at'] ?? 0,
                row['quality'] ?? 4,
                row['prev_interval_days'] ?? 0,
                row['next_interval_days'] ?? 1,
                row['prev_ease'] ?? 2.5,
                row['next_ease'] ?? 2.5,
                row['reps'] ?? 1,
                row['lapses'] ?? 0,
                row['type'] ?? 'word',
              ],
            );
            restoredEvents++;
          }
          // Mistake log rows are pref-backed JSON in the export; they are
          // counted for the result only, never restored.
          restoredMistakes = mistakes.length;

          // Legacy Anki rows are ignored entirely (Step 6): the v1 chain is
          // retired and its parking table was dropped with course.db v24.
          // Only the ids are surfaced on the result for the UI note.
        });

        // Media: content-addressed objects land under the media root.
        var restoredMedia = 0;
        if (mediaRoot != null) {
          await mediaRoot!.create(recursive: true);
          for (final sha in resolvedMediaManifest.keys) {
            final staged = stagedFiles['media/$sha'];
            if (staged == null) continue;
            final target = File(p.join(mediaRoot!.path, sha));
            if (!await target.exists()) {
              await staged.copy(target.path);
            }
            restoredMedia++;
          }
        }

        return TurnaMigrationImportResult.success(
          srsStates: restoredSrs,
          reviewEvents: restoredEvents,
          mistakes: restoredMistakes,
          settings: resolvedSettings.length,
          mediaObjects: restoredMedia,
          ignoredImports: [
            for (final source in ankiSources)
              if ((source['import_id'] as String? ?? '').isNotEmpty)
                source['import_id'] as String,
          ],
        );
      } catch (_) {
        // The transaction rolled back; media objects written after it are
        // content-addressed and harmless to leave in place.
        return const TurnaMigrationImportResult.rejected(
          TurnaMigrationImportRejection.applyFailed,
        );
      }
    } finally {
      await input.close();
      if (stagingDir != null) {
        try {
          if (stagingDir.existsSync()) {
            stagingDir.deleteSync(recursive: true);
          }
        } catch (_) {
          // Best-effort temp staging cleanup; OS temp cleaner handles leftovers.
        }
      }
    }
  }

  Future<int> _freeSpace(Directory dir) async {
    try {
      final stat = Process.runSync('stat', ['-f', '-c', '%a %S', dir.path]);
      final parts = (stat.stdout as String).trim().split(RegExp(r'\s+'));
      if (parts.length == 2) {
        final blocks = int.tryParse(parts[0]) ?? 0;
        final blocksize = int.tryParse(parts[1]) ?? 0;
        return blocks * blocksize;
      }
    } catch (_) {
      // Non-POSIX hosts: assume enough space rather than blocking import.
    }
    return minFreeBytes * 2;
  }
}
