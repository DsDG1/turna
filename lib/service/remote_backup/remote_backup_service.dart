// Dart imports:
import 'dart:convert';
import 'dart:io';
import 'dart:isolate';

// Package imports:
import 'package:path/path.dart' as p;

// Project imports:
import 'package:turna/service/remote_backup/archive_io.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_backup/backup_manifest.dart';
import 'package:turna/service/remote_backup/backup_snapshot_service.dart';
import 'package:turna/service/remote_backup/remote_backup_busy_gate.dart';
import 'package:turna/service/remote_backup/remote_backup_config.dart';
import 'package:turna/service/remote_backup/remote_backup_store.dart';
import 'package:turna/service/remote_backup/restore_staging.dart';
import 'package:turna/service/remote_backup/webdav_client.dart';
import 'package:turna/service/remote_backup/webdav_remote_backup_store.dart';

export 'package:turna/service/remote_backup/remote_backup_busy_gate.dart'
    show RemoteBackupBusyException, RemoteBackupActiveException;

/// Summary of one completed backup, also persisted locally as the
/// "last backup" record shown in the UI.
class RemoteBackupResult {
  const RemoteBackupResult({
    required this.backupId,
    required this.createdAtUtc,
    required this.coreZipBytes,
    required this.mediaUploaded,
    required this.mediaSkipped,
  });

  final String backupId;
  final DateTime createdAtUtc;
  final int coreZipBytes;
  final int mediaUploaded;
  final int mediaSkipped;

  Map<String, dynamic> toJson() => <String, dynamic>{
        'backupId': backupId,
        'createdAtUtc': createdAtUtc.toUtc().toIso8601String(),
        'coreZipBytes': coreZipBytes,
        'mediaUploaded': mediaUploaded,
        'mediaSkipped': mediaSkipped,
      };

  static RemoteBackupResult? fromJson(Map<String, dynamic>? json) =>
      json == null
          ? null
          : RemoteBackupResult(
              backupId: (json['backupId'] as String?) ?? '',
              createdAtUtc:
                  DateTime.tryParse((json['createdAtUtc'] as String?) ?? '') ??
                      DateTime.fromMillisecondsSinceEpoch(0, isUtc: true),
              coreZipBytes: (json['coreZipBytes'] as int?) ?? 0,
              mediaUploaded: (json['mediaUploaded'] as int?) ?? 0,
              mediaSkipped: (json['mediaSkipped'] as int?) ?? 0,
            );
}

/// Orchestrates manual remote backup / restore against a [RemoteBackupStore].
///
/// Upload ordering is deliberate: media objects first (content-addressed, an
/// interrupted upload only leaves harmless orphans), then the core archive,
/// then the manifest — atomically. Readers fetching the old manifest until
/// the very last moment never observe a half-published backup.
class RemoteBackupService {
  /// Maximum total decompressed bytes accepted when restoring `core.zip`.
  ///
  /// Legitimate snapshots contain `course.db` and official databases that can
  /// reach hundreds of megabytes each; 2 GiB accommodates large decks while
  /// bounding disk exhaustion from malformed or malicious archives.
  static const int maxCoreArchiveTotalBytes = 2 * 1024 * 1024 * 1024;

  /// Maximum decompressed bytes accepted for a single entry inside `core.zip`.
  static const int maxCoreArchiveEntryBytes = 1024 * 1024 * 1024;

  /// Maximum file entry count accepted inside `core.zip`.
  ///
  /// `core.zip` holds a fixed set of database and metadata files (currently
  /// ~8 entries; media travels separately); 64 leaves headroom for future
  /// schema additions while stopping entry-flood attacks.
  static const int maxCoreArchiveEntries = 64;

  RemoteBackupService({
    required AppPrefs prefs,
    required RemoteBackupConfigStore configStore,
    required BackupSnapshotService snapshotService,
    required Directory appSupport,
    required RemoteBackupStore Function(RemoteBackupResolvedConfig config)
        storeFactory,
    StudyActivityGate? activityGate,
    int maxRestoreTotalBytes = maxCoreArchiveTotalBytes,
    int maxRestoreEntryBytes = maxCoreArchiveEntryBytes,
    int maxRestoreEntries = maxCoreArchiveEntries,
  })  : _prefs = prefs,
        _configStore = configStore,
        _snapshotService = snapshotService,
        _appSupport = appSupport,
        _storeFactory = storeFactory,
        _activityGate = activityGate,
        _maxRestoreTotalBytes = maxRestoreTotalBytes,
        _maxRestoreEntryBytes = maxRestoreEntryBytes,
        _maxRestoreEntries = maxRestoreEntries;

  final AppPrefs _prefs;
  final RemoteBackupConfigStore _configStore;
  final BackupSnapshotService _snapshotService;
  final Directory _appSupport;
  final RemoteBackupStore Function(RemoteBackupResolvedConfig config)
      _storeFactory;

  /// Study/import mutual exclusion for the snapshot period (plan P0). Null
  /// in tests that do not exercise the busy semantics.
  final StudyActivityGate? _activityGate;
  final int _maxRestoreTotalBytes;
  final int _maxRestoreEntryBytes;
  final int _maxRestoreEntries;

  /// True while one backupNow/restoreToStaging is running — a second
  /// concurrent call would collide on the same staging directory.
  var _inFlight = false;

  Directory get _snapshotStaging =>
      Directory(p.join(_appSupport.path, 'backup_staging'));

  /// Endpoint + credential for one operation. The password comes from the
  /// platform secure store (see [RemoteBackupConfigStore.loadResolved]).
  Future<RemoteBackupResolvedConfig> _requireConfig() async {
    final config = await _configStore.loadResolved();
    if (config == null || !config.normalized().isConfigured) {
      throw const WebDavException('请先配置远程备份服务器');
    }
    return config.normalized();
  }

  /// Connectivity + credentials + write access probe. Also creates the
  /// remote layout so the first backup does not race folder creation.
  Future<WebDavProbeResult> testConnection() async {
    final config = await _requireConfig();
    final client = WebDavClient.fromConfig(config);
    try {
      final probe = await client.probe();
      await WebDavRemoteBackupStore(client, remoteRoot: config.remoteRoot)
          .ensureLayout();
      return probe;
    } finally {
      client.close();
    }
  }

  Future<RemoteBackupManifest?> fetchRemoteStatus() async {
    final config = await _requireConfig();
    final client = WebDavClient.fromConfig(config);
    try {
      return await WebDavRemoteBackupStore(client,
              remoteRoot: config.remoteRoot)
          .fetchManifest();
    } finally {
      client.close();
    }
  }

  /// The last successful backup recorded on this device (independent of the
  /// remote manifest, so it also survives offline).
  RemoteBackupResult? lastLocalBackup() {
    final raw = _prefs.preferences
        .getString(LocalStateKeys.remoteBackupLastInfo, defaultValue: '')
        .getValue();
    if (raw.isEmpty) return null;
    try {
      final decoded = jsonDecode(raw);
      if (decoded is Map<String, dynamic>) {
        return RemoteBackupResult.fromJson(decoded);
      }
    } catch (_) {
      // Corrupt record - ignore.
    }
    return null;
  }

  Future<RemoteBackupResult> backupNow({
    void Function(BackupSnapshotPhase phase)? onPhase,
    void Function(int hashed, int total)? onMediaProgress,
    void Function(int uploaded, int skipped)? onMediaUploadProgress,
  }) async {
    if (_inFlight) throw RemoteBackupActiveException();
    _inFlight = true;
    try {
      final config = await _requireConfig();
      final store = _storeFactory(config);

      await store.ensureLayout();
      // Consistency boundary for the whole snapshot period (plan P0): the
      // hold blocks new study/import scopes, and the snapshot build itself
      // re-checks between phases. Media uploads below read immutable
      // staging copies, so the hold ends once the archive is packed.
      final gate = _activityGate;
      final BackupSnapshot snapshot;
      gate?.backupEnter();
      try {
        snapshot = await _snapshotService.build(
          stagingDir: _snapshotStaging,
          includeMedia: config.includeMedia,
          onPhase: onPhase,
          onMediaProgress: onMediaProgress,
          busyCheck: gate?.backupCheck,
        );
        gate?.backupCheck();
      } finally {
        gate?.backupExit();
      }

      var uploaded = 0;
      var skipped = 0;
      for (final object in snapshot.mediaObjects.entries) {
        if (await store.hasMediaObject(object.key)) {
          skipped++;
        } else {
          await store.uploadMediaObject(object.key, File(object.value));
          uploaded++;
        }
        onMediaUploadProgress?.call(uploaded, skipped);
      }

      await store.uploadCoreZip(snapshot.backupId, snapshot.coreZip);

      final previous = await store.fetchManifest();
      final head = RemoteBackupManifestEntry(
        backupId: snapshot.backupId,
        createdAtUtc: snapshot.meta.createdAtUtc,
        coreZipObject:
            WebDavRemoteBackupStore.coreZipObjectFor(snapshot.backupId),
        coreZipSha256: snapshot.coreZipSha256,
        coreZipBytes: snapshot.coreZipBytes,
        mediaCount: snapshot.mediaManifest.length,
        mediaBytes: snapshot.mediaManifest.values
            .fold<int>(0, (sum, e) => sum + e.bytes),
      );
      final manifest = RemoteBackupManifest(
        backupId: snapshot.backupId,
        createdAtUtc: snapshot.meta.createdAtUtc,
        deviceId: ensureRemoteBackupDeviceId(_prefs),
        deviceLabel: snapshot.meta.deviceLabel,
        appVersion: snapshot.meta.appVersion,
        buildNumber: snapshot.meta.buildNumber,
        platform: snapshot.meta.platform,
        driftSchema: snapshot.meta.driftSchema,
        catalogSchema: snapshot.meta.catalogSchema,
        coreZipObject: head.coreZipObject,
        coreZipSha256: head.coreZipSha256,
        coreZipBytes: head.coreZipBytes,
        mediaCount: head.mediaCount,
        mediaBytes: head.mediaBytes,
        history: RemoteBackupManifest.mergeHistory(previous),
      );
      await store.publishManifest(manifest);

      // Retention: drop previous generations that fell out of the window.
      final keep = <String>{
        manifest.backupId,
        ...manifest.history.map((e) => e.backupId),
      };
      final candidates = <String>{
        if (previous != null) previous.backupId,
        if (previous != null) ...previous.history.map((e) => e.backupId),
      }.difference(keep);
      for (final backupId in candidates) {
        await store.deleteBackup(backupId);
      }

      final result = RemoteBackupResult(
        backupId: snapshot.backupId,
        createdAtUtc: snapshot.meta.createdAtUtc,
        coreZipBytes: snapshot.coreZipBytes,
        mediaUploaded: uploaded,
        mediaSkipped: skipped,
      );
      await _prefs.preferences.setString(
          LocalStateKeys.remoteBackupLastInfo, jsonEncode(result.toJson()));
      return result;
    } finally {
      _inFlight = false;
      await _tryCleanStaging();
    }
  }

  /// Best-effort directory cleanup; never masks the original error.
  Future<void> _tryCleanDir(Directory dir) async {
    try {
      if (await dir.exists()) {
        await dir.delete(recursive: true);
      }
    } catch (_) {
      // Best-effort cleanup; left for the next run to wipe.
    }
  }

  /// Best-effort staging cleanup; the next build wipes it anyway, so a
  /// failed delete must never mask the original error.
  Future<void> _tryCleanStaging() => _tryCleanDir(_snapshotStaging);

  /// Downloads and verifies a remote backup into the local staging area and
  /// arms the boot-time restore marker. The actual apply happens on next app
  /// start (all databases are closed then).
  Future<void> restoreToStaging(
    RemoteBackupManifest manifest, {
    void Function(int done, int total)? onMediaProgress,
  }) async {
    if (_inFlight) throw RemoteBackupActiveException();
    // A restore arms a boot-time apply that replaces every database; work
    // written by a review/import running now would be silently discarded on
    // the next start, so restoring stays mutually exclusive with studying.
    _activityGate?.backupCheck();
    _inFlight = true;
    try {
      await _restoreToStaging(manifest, onMediaProgress: onMediaProgress);
    } finally {
      _inFlight = false;
    }
  }

  Future<void> _restoreToStaging(
    RemoteBackupManifest manifest, {
    void Function(int done, int total)? onMediaProgress,
  }) async {
    final config = await _requireConfig();
    final store = _storeFactory(config);

    final staging = RestoreStagingLayout.root(_appSupport);
    if (await staging.exists()) {
      await staging.delete(recursive: true);
    }
    await staging.create(recursive: true);

    final coreZip = File(p.join(staging.path, 'core.zip'));
    await store.downloadCoreZip(manifest, coreZip);
    final coreZipPath = coreZip.path;
    final coreSha = await archiveFileSha256OffMainThread(coreZipPath);
    if (coreSha != manifest.coreZipSha256) {
      throw WebDavException('核心包校验失败（下载数据损坏）');
    }

    // Extraction is pure file-in/file-out (its internals are synchronous
    // IO), so the whole call runs on a background isolate; the closure
    // captures only primitive paths/limits and the static entry-name guard.
    final stagingPath = staging.path;
    final maxTotalBytes = _maxRestoreTotalBytes;
    final maxEntryBytes = _maxRestoreEntryBytes;
    final maxEntries = _maxRestoreEntries;
    try {
      await Isolate.run(
        () => extractArchiveToDisk(
          coreZipPath,
          stagingPath,
          resolveEntryPath: _safeEntryPath,
          maxTotalBytes: maxTotalBytes,
          maxEntryBytes: maxEntryBytes,
          maxEntries: maxEntries,
        ),
      );
    } catch (_) {
      await _tryCleanDir(staging);
      rethrow;
    }
    await verifySha256SumsFileOffMainThread(
      p.join(stagingPath, RestoreStagingLayout.sumsEntry),
      stagingPath,
    );
    final meta = await _readMeta(staging);

    final mediaManifestText = await File(
      p.join(staging.path, RestoreStagingLayout.mediaManifestEntry),
    ).readAsString();
    // The media manifest grows linearly with the media library (thousands of
    // entries on big decks), so decode large manifests off the main isolate.
    // Below the threshold the spawn costs more than the decode — same
    // trade-off as course_repository's 16 KB lesson-content rule.
    final mediaManifest = mediaManifestText.length >= 16 * 1024
        ? await Isolate.run(() => parseMediaManifest(mediaManifestText))
        : parseMediaManifest(mediaManifestText);
    final objects = mediaManifest.values.map((e) => e.sha256).toSet().toList()
      ..sort();
    final mediaDir = RestoreStagingLayout.media(_appSupport);
    await mediaDir.create(recursive: true);
    var done = 0;
    for (final sha in objects) {
      final dest = File(p.join(mediaDir.path, sha));
      final alreadyStaged = await dest.exists() &&
          await archiveFileSha256OffMainThread(dest.path) == sha;
      if (!alreadyStaged) {
        await store.downloadMediaObject(sha, dest);
        if (await archiveFileSha256OffMainThread(dest.path) != sha) {
          throw WebDavException('媒体对象校验失败: ${sha.substring(0, 8)}…');
        }
      }
      onMediaProgress?.call(++done, objects.length);
    }

    // Marker last: its presence is the commit point for the boot applier.
    await File(
      RestoreStagingLayout.marker(_appSupport).path,
    ).writeAsString(
      RestoreStagingLayout.encodeMarker(
        backupId: manifest.backupId,
        createdAtUtc: manifest.createdAtUtc,
        sourceAppVersion: meta.appVersion,
      ),
      flush: true,
    );
  }

  /// Entry names inside core.zip are produced by our own packer; still,
  /// reject anything unexpected before it touches disk.
  ///
  /// Static + pure so the extraction isolate closure can reference it
  /// without capturing `this` (the service holds prefs/config state).
  static String _safeEntryPath(String entryName) {
    if (entryName.contains('..') ||
        p.isAbsolute(entryName) ||
        entryName.startsWith('/')) {
      throw FormatException('不安全的备份包条目: $entryName');
    }
    return entryName;
  }

  Future<BackupArchiveMeta> _readMeta(Directory staging) async {
    final file = File(p.join(staging.path, RestoreStagingLayout.metaEntry));
    if (!await file.exists()) {
      throw const FormatException('备份包缺少 meta.json');
    }
    final raw = await file.readAsString();
    // meta.json is a fixed handful of fields — an isolate spawn would cost
    // more than the decode (same trade-off as course_repository's 16 KB
    // lesson-content rule), so it stays inline.
    final decoded = jsonDecode(raw);
    if (decoded is! Map<String, dynamic>) {
      throw const FormatException('meta.json 格式错误');
    }
    return BackupArchiveMeta.fromJson(decoded);
  }
}
