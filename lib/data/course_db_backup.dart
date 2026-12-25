// Dart imports:
import 'dart:io';
import 'dart:isolate';
import 'dart:typed_data';

// Package imports:
import 'package:path/path.dart' as p;
import 'package:sqlite3/sqlite3.dart' as sqlite3;

// Project imports:
import 'package:turna/core/logger.dart';
import 'package:turna/data/course_database.dart';

/// Best-effort pre-migration safety copy of the course DB (plan §9 R1).
///
/// Must run BEFORE the drift [CourseDatabase] is constructed — drift opens
/// lazily, so at that point nothing else holds the file. When the on-disk
/// `user_version` differs from [CourseDatabase.kSchemaVersion] in either
/// direction, the file is snapshotted next to itself as
/// `course.db.v<version>.bak` via `VACUUM INTO`: an online, internally
/// consistent copy that also folds in committed WAL frames (a plain
/// `File.copy` can miss those).
///
/// The downgrade direction matters as much as the upgrade one: the
/// downgrade branch of the migration strategy wipes the learning tables
/// (`srs_states`, `review_events`, `mistakes`, …) to avoid crashing an
/// already-downgraded app, so this snapshot is the only copy of that
/// history. A same-version file is left alone (nothing will change it).
///
/// Failures never block startup — the migration already ran unbacked before
/// this existed, so logging and continuing is strictly no worse.
/// Fast-path check of the SQLite header's big-endian `user_version` (bytes
/// 60..63). Returns `null` when the file is too small, lacks the SQLite magic
/// header, or has a non-empty `-wal` sidecar (which might hold an uncheckpointed
/// `user_version` update) so the caller falls back to opening SQLite.
Future<int?> _tryReadHeaderUserVersion(
  File dbFile, {
  bool allowNonEmptyWal = false,
}) async {
  if (!allowNonEmptyWal) {
    final wal = File('${dbFile.path}-wal');
    if (await wal.exists() && await wal.length() > 0) return null;
  }
  final raf = await dbFile.open();
  try {
    final header = await raf.read(64);
    if (header.length < 64) return null;
    // Verify "SQLite format 3\0" magic prefix (first 16 bytes).
    const magic = 'SQLite format 3\x00';
    for (var i = 0; i < 16; i++) {
      if (header[i] != magic.codeUnitAt(i)) return null;
    }
    final data = ByteData.sublistView(header);
    return data.getInt32(60, Endian.big);
  } finally {
    await raf.close();
  }
}

Future<File?> backupCourseDbBeforeMigration(
  File dbFile, {
  void Function()? isolateSetup,
  bool allowNonEmptyWalHeaderFastPath = false,
}) async {
  try {
    if (!await dbFile.exists()) return null;
    // Fast path: read the 4-byte user_version directly from the SQLite header
    // instead of spawning an isolate and opening sqlite3 on startup. When
    // [allowNonEmptyWalHeaderFastPath] is true (the caller verified the last
    // opened app schema version already equals [CourseDatabase.kSchemaVersion]
    // and no remote restore was applied), a non-empty `-wal` from a normal
    // unclean shutdown cannot indicate a pending schema migration, so we avoid
    // a redundant isolate + WAL replay before Drift opens the DB.
    final headerVersion = await _tryReadHeaderUserVersion(
      dbFile,
      allowNonEmptyWal: allowNonEmptyWalHeaderFastPath,
    );
    if (headerVersion != null &&
        (headerVersion <= 0 ||
            headerVersion == CourseDatabase.kSchemaVersion)) {
      return null;
    }

    final dbPath = dbFile.path;
    const expectedSchema = CourseDatabase.kSchemaVersion;
    // Offload raw sqlite3 open + optional VACUUM INTO off the UI isolate so
    // neither WAL header reads nor full DB snapshots stall the first frame.
    final result = await Isolate.run(() {
      isolateSetup?.call();
      final raw = sqlite3.sqlite3.open(dbPath);
      try {
        final version =
            raw.select('PRAGMA user_version').first['user_version'] as int;
        if (version <= 0 || version == expectedSchema) {
          return null;
        }
        final targetPath = '$dbPath.v$version.bak';
        final target = File(targetPath);
        if (target.existsSync()) {
          target.deleteSync();
        }
        final literal = targetPath.replaceAll("'", "''");
        raw.execute("VACUUM INTO '$literal'");
        return (path: targetPath, version: version);
      } finally {
        raw.dispose();
      }
    });
    if (result == null) return null;
    logger.i(
      'Course DB pre-migration backup written: ${result.path} (v${result.version})',
    );
    return File(result.path);
  } catch (error) {
    logger.w('Course DB pre-migration backup failed (continuing): $error');
    return null;
  }
}

/// Last-resort recovery when opening/migrating the course DB fails: copy the
/// NEWEST `course.db.v<version>.bak` snapshot over the broken file and let
/// the caller retry the open (the restored file carries an older
/// `user_version`, so the migration chain reruns on it).
///
/// Trade-off, accepted deliberately: when no same-version snapshot exists
/// this rolls the DB back to an older one — losing recent derived data beats
/// a permanent startup crash loop, and the course DB is a reseedable cache
/// while `srs_states` / `review_events` snapshots at least predate the
/// failure. Returns the restored backup file, or null when no backup exists
/// (the caller then rethrows the original error).
Future<File?> restoreCourseDbFromBackup(File dbFile) async {
  try {
    final dir = dbFile.parent;
    final prefix = p.basenameWithoutExtension(dbFile.path); // "course"
    final candidates = <int, File>{};
    await for (final entity in dir.list()) {
      if (entity is! File) continue;
      final name = p.basename(entity.path);
      // course.db.v24.bak / course.db.v25.bak
      final match = RegExp('^${RegExp.escape(prefix)}\\.db\\.v(\\d+)\\.bak\$')
          .firstMatch(name);
      if (match == null) continue;
      final version = int.parse(match.group(1)!);
      final existing = candidates[version];
      if (existing == null || entity.path != existing.path) {
        candidates[version] = entity;
      }
    }
    if (candidates.isEmpty) return null;
    final newestVersion = candidates.keys.reduce((a, b) => a > b ? a : b);
    final backup = candidates[newestVersion]!;

    // Drop the broken database together with any WAL/SHM sidecars so the
    // restored file opens clean.
    for (final suffix in const ['', '-wal', '-shm']) {
      final sidecar = File('${dbFile.path}$suffix');
      if (await sidecar.exists()) {
        await sidecar.delete();
      }
    }
    await backup.copy(dbFile.path);
    logger.w(
      'Course DB restored from pre-migration backup '
      '${backup.path} (v$newestVersion) after open/migrate failure',
    );
    return backup;
  } catch (error) {
    logger.w('Course DB restore-from-backup failed: $error');
    return null;
  }
}
