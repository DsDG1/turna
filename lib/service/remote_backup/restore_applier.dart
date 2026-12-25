// Dart imports:
import 'dart:convert';
import 'dart:io';

// Package imports:
import 'package:path/path.dart' as p;
import 'package:sqlite3/sqlite3.dart' as sql;

// Project imports:
import 'package:turna/application/backup/backup_manifest_policy.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/service/remote_backup/archive_io.dart';
import 'package:turna/application/anki_official/storage/official_anki_sqlite.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_backup/backup_manifest.dart';
import 'package:turna/service/remote_backup/restore_staging.dart';

enum RestoreApplyOutcome {
  /// No staged restore pending — normal boot.
  noPending,

  /// Restore applied and staging cleaned.
  applied,

  /// Restore refused (backup from a newer app / failed verification);
  /// staging kept for a retry after an app upgrade.
  blocked,

  /// Apply started but failed midway; marker kept so the next boot retries
  /// (every apply step is idempotent).
  retryScheduled,
}

/// Applies a staged remote restore at boot, before any database is opened.
///
/// Mounted inside `setupLocator()` right after prefs are ready and before
/// `_openAndMigrateCourseDatabase()` — at that point neither the drift database
/// nor the official Anki engine has touched the files, so plain
/// `.restore-partial` → rename replacement is safe.
///
/// Crash safety: the marker file is the commit point (written last by the
/// downloader). Every apply step is idempotent, so a crash mid-apply simply
/// re-runs on the next boot.
class RestoreApplier {
  RestoreApplier({
    required AppPrefs prefs,
    required Directory appSupport,
    required Directory appDocuments,
    required Directory officialProfileRoot,
    required int currentDriftSchema,
    required int currentCatalogSchema,
  })  : _prefs = prefs,
        _appSupport = appSupport,
        _appDocuments = appDocuments,
        _officialProfileRoot = officialProfileRoot,
        _currentDriftSchema = currentDriftSchema,
        _currentCatalogSchema = currentCatalogSchema;

  final AppPrefs _prefs;
  final Directory _appSupport;
  final Directory _appDocuments;
  final Directory _officialProfileRoot;
  final int _currentDriftSchema;
  final int _currentCatalogSchema;

  Directory get _staging => RestoreStagingLayout.root(_appSupport);

  Future<RestoreApplyOutcome> applyIfPending() async {
    final marker = RestoreStagingLayout.marker(_appSupport);
    if (!await marker.exists()) return RestoreApplyOutcome.noPending;
    final markerPayload =
        RestoreStagingLayout.decodeMarker(await marker.readAsString());
    if (markerPayload == null) {
      await _discardStaging();
      return RestoreApplyOutcome.noPending;
    }

    BackupArchiveMeta meta;
    try {
      // Read once and thread it through verify + apply — the applier used to
      // decode meta.json twice (once in each phase).
      meta = _readMeta();
      await _verify(meta);
    } on Object catch (e) {
      await _setBlockedReason('远程恢复未执行：$e');
      await _discardStaging();
      return RestoreApplyOutcome.blocked;
    }

    try {
      await _applyPrefs();
      await _applyDatabases(meta);
      await _applyMedia();
      await _prefs.preferences.setString(
          LocalStateKeys.remoteBackupLastRestoredAt,
          DateTime.now().toUtc().toIso8601String());
      await _prefs.preferences.setBool(
        LocalStateKeys.remoteBackupNormalizationPending,
        true,
      );
      await _prefs.preferences
          .remove(LocalStateKeys.remoteBackupRestoreBlockedReason);
      await _discardStaging();
      return RestoreApplyOutcome.applied;
    } on Object {
      // Keep the marker: next boot re-applies from scratch (idempotent).
      return RestoreApplyOutcome.retryScheduled;
    }
  }

  /// Refuses backups this app cannot safely open.
  Future<void> _verify(BackupArchiveMeta meta) async {
    if (meta.driftSchema > _currentDriftSchema ||
        meta.catalogSchema > _currentCatalogSchema) {
      throw '备份来自更新的应用版本（需 schema ≤ $_currentDriftSchema/$_currentCatalogSchema，备份为 ${meta.driftSchema}/${meta.catalogSchema}），请先升级应用';
    }

    final stagedCourse = _stagedFile(RestoreStagingLayout.courseDbEntry);
    ensureOfficialAnkiSqlite();
    final db = sql.sqlite3.open(stagedCourse.path, mode: sql.OpenMode.readOnly);
    try {
      final version =
          db.select('PRAGMA user_version').first['user_version'] as int?;
      if (version == null || version > _currentDriftSchema) {
        throw '备份内数据库 schema ($version) 高于当前应用支持版本';
      }
    } finally {
      db.dispose();
    }

    // SHA256SUMS re-verification: the archive was checked at download time,
    // but the staging area sat on disk across at least one reboot.
    //
    // Deliberately synchronous, unlike the download-time check: this runs on
    // the main isolate before the first frame — nothing can jank yet — and
    // it is awaited either way, so an isolate would not shorten startup.
    verifySha256SumsFile(
      _stagedFile(RestoreStagingLayout.sumsEntry).path,
      _staging.path,
    );
  }

  BackupArchiveMeta _readMeta() {
    final raw = _stagedFile(RestoreStagingLayout.metaEntry).readAsStringSync();
    final decoded = jsonDecode(raw);
    if (decoded is! Map<String, dynamic>) {
      throw const FormatException('meta.json 格式错误');
    }
    return BackupArchiveMeta.fromJson(decoded);
  }

  Future<void> _applyPrefs() async {
    final raw = _stagedFile(RestoreStagingLayout.prefsEntry).readAsStringSync();
    final decoded = jsonDecode(raw);
    if (decoded is! Map<String, dynamic>) {
      throw const FormatException('prefs.json 格式错误');
    }
    final preferences = _prefs.preferences;
    // `prefs.json` is untrusted input: a hostile or stale WebDAV server can
    // plant arbitrary keys, including an old `ai.engineConfig` blob carrying
    // a plaintext `apiKey` that `AiEngineConfigHolder.loadPersisted` would
    // accept and migrate into secure storage. Writing every key meant the
    // restore path had no allowlist at all, while the local import path
    // already went through `BackupManifestPolicy` — one gate for both, so the
    // two cannot disagree about what a key is worth.
    final dropped = <String>[];
    for (final entry in decoded.entries) {
      // null means either "not backup-eligible, drop it" or "a null value,
      // which the packer never writes"; both mean the same thing here.
      final value =
          BackupManifestPolicy.sanitizeForSerialization(entry.key, entry.value);
      if (value == null) {
        dropped.add(entry.key);
        continue;
      }
      switch (value) {
        case bool v:
          await preferences.setBool(entry.key, v);
        case int v:
          await preferences.setInt(entry.key, v);
        case double v:
          await preferences.setDouble(entry.key, v);
        case String v:
          await preferences.setString(entry.key, v);
        case List v:
          await preferences.setStringList(
              entry.key, v.map((e) => e.toString()).toList());
      }
    }
    if (dropped.isNotEmpty) {
      // A normal archive has no non-eligible keys (export applies the same
      // policy), so anything dropped here came from outside the app.
      final shown = dropped.take(10).join(', ');
      logger.w(
        'Restore dropped ${dropped.length} non-backup-eligible pref key(s): '
        '$shown${dropped.length > 10 ? ' …' : ''}',
      );
    }
  }

  Future<void> _applyDatabases(BackupArchiveMeta meta) async {
    await _replaceDatabase(
      staged: _stagedFile(RestoreStagingLayout.courseDbEntry),
      target: File(p.join(_appDocuments.path, 'course.db')),
      mustExist: true,
    );
    if (meta.hasCollection) {
      await _replaceDatabase(
        staged: _stagedFile(RestoreStagingLayout.collectionEntry),
        target: File(p.join(_officialProfileRoot.path, 'collection.anki2')),
        mustExist: true,
      );
    }
    if (meta.hasCatalog) {
      await _replaceDatabase(
        staged: _stagedFile(RestoreStagingLayout.catalogEntry),
        target:
            File(p.join(_officialProfileRoot.path, 'official_catalog.sqlite')),
        mustExist: true,
      );
    }
    if (meta.hasMediaDb) {
      await _replaceDatabase(
        staged: _stagedFile(RestoreStagingLayout.mediaDbEntry),
        target: File(p.join(_officialProfileRoot.path, 'collection.media.db2')),
        mustExist: true,
      );
    }
  }

  /// Copy + atomic rename, dropping stale WAL/SHM sidecars so the fresh
  /// database never replays the previous instance's journal.
  Future<void> _replaceDatabase({
    required File staged,
    required File target,
    required bool mustExist,
  }) async {
    if (!await staged.exists()) {
      if (mustExist) {
        throw StateError('staged file missing: ${p.basename(staged.path)}');
      }
      return;
    }
    await target.parent.create(recursive: true);
    for (final sidecar in [
      File('${target.path}-wal'),
      File('${target.path}-shm'),
      File('${target.path}-journal'),
    ]) {
      if (await sidecar.exists()) await sidecar.delete();
    }
    final partial = File('${target.path}.restore-partial');
    if (await partial.exists()) await partial.delete();
    await staged.copy(partial.path);
    await partial.rename(target.path);
  }

  Future<void> _applyMedia() async {
    final mediaManifest = parseMediaManifest(
        _stagedFile(RestoreStagingLayout.mediaManifestEntry)
            .readAsStringSync());
    final mediaDir = RestoreStagingLayout.media(_appSupport);
    final canonicalMediaDir = p.canonicalize(mediaDir.path);
    for (final entry in mediaManifest.entries) {
      final logical = entry.key;
      if (logical.contains('..') || p.isAbsolute(logical)) {
        throw FormatException('不安全的媒体路径: $logical');
      }
      final String targetPath;
      if (logical.startsWith('anki_media/')) {
        targetPath = p.join(_appDocuments.path, logical);
      } else if (logical.startsWith('official/collection.media/')) {
        targetPath = p.join(
            _officialProfileRoot.path, logical.substring('official/'.length));
      } else {
        throw FormatException('未知媒体前缀: $logical');
      }
      final sha = entry.value.sha256;
      if (!isValidSha256Hex(sha)) {
        throw FormatException('非法的媒体对象摘要: ${formatSha256Prefix(sha)}');
      }
      final source = File(p.join(mediaDir.path, sha));
      if (!p.isWithin(canonicalMediaDir, p.canonicalize(source.path))) {
        throw FormatException('非法的媒体对象路径: ${formatSha256Prefix(sha)}');
      }
      if (!await source.exists()) {
        throw StateError('媒体对象缺失: ${formatSha256Prefix(sha)}');
      }
      final target = File(targetPath);
      await target.parent.create(recursive: true);
      await source.copy(target.path);
    }
  }

  File _stagedFile(String name) => File(p.join(_staging.path, name));

  Future<void> _setBlockedReason(String reason) => _prefs.preferences
      .setString(LocalStateKeys.remoteBackupRestoreBlockedReason, reason);

  Future<void> _discardStaging() async {
    if (await _staging.exists()) {
      await _staging.delete(recursive: true);
    }
  }
}
