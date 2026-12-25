import 'dart:async';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:crypto/crypto.dart' as crypto;
import 'package:path/path.dart' as p;
import 'package:turna/core/logger.dart';
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/domain/update/remote_config.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_backup/archive_io.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';
import 'package:turna/service/remote_update/ed25519_verifier.dart';
import 'package:turna/service/remote_update/media_store.dart';
import 'package:turna/service/remote_update/release_downloader.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

class UpdateEngineException implements Exception {
  const UpdateEngineException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'UpdateEngineException: $message'
      : 'UpdateEngineException: $message ($cause)';
}

/// Thrown when a cooperative staging cancellation request is honored.
class UpdateCancelledException extends UpdateEngineException {
  const UpdateCancelledException([super.message = '更新下载已取消']);
}

class _StagedEntry {
  const _StagedEntry({required this.staged, required this.handler});

  final StagedArtifact staged;
  final UpdateArtifactHandler handler;
}

class _StagedRelease {
  const _StagedRelease({
    required this.transactionId,
    required this.ref,
    required this.payloadBytes,
    required this.etag,
    required this.entries,
  });

  final String transactionId;
  final UpdateReleaseRef ref;
  final Uint8List payloadBytes;
  final String? etag;
  final List<_StagedEntry> entries;
}

/// Signed-release state machine: check -> stage -> apply -> healthy/rollback.
///
/// The journal is written before any side effect, so a crash during apply is
/// always revertible on the next startup.
class UpdateEngine {
  UpdateEngine({
    required UpdateStore store,
    required UpdateChannelConfigStore channelConfig,
    required ReleaseDownloader downloader,
    required ReleaseSignatureVerifier verifier,
    required List<UpdateArtifactHandler> handlers,
    UpdateCapabilities capabilities = UpdateCapabilities.shell,
    UpdateUrlPolicy urlPolicy = const UpdateUrlPolicy(),
    DateTime Function()? now,
    Random? random,
    int Function()? currentBuildNumber,
  })  : _store = store,
        _channelConfig = channelConfig,
        _downloader = downloader,
        _verifier = verifier,
        _capabilities = capabilities,
        _urlPolicy = urlPolicy,
        _now = now ?? DateTime.now,
        _random = random ?? Random.secure(),
        _currentBuildNumber = currentBuildNumber {
    for (final handler in handlers) {
      for (final kind in handler.kinds) {
        _handlers.putIfAbsent(kind, () => handler);
      }
    }
  }

  final UpdateStore _store;
  final UpdateChannelConfigStore _channelConfig;
  final ReleaseDownloader _downloader;
  final ReleaseSignatureVerifier _verifier;
  final UpdateCapabilities _capabilities;
  final UpdateUrlPolicy _urlPolicy;
  final DateTime Function() _now;
  final Random _random;
  final int Function()? _currentBuildNumber;
  final Map<ReleaseArtifactKind, UpdateArtifactHandler> _handlers = {};

  ReleaseManifest? _pendingManifest;
  Uri? _pendingManifestUri;
  Uint8List? _pendingPayloadBytes;
  String? _pendingEtag;
  _StagedRelease? _stagedRelease;

  ReleaseManifest? get pendingManifest => _pendingManifest;
  UpdateReleaseRef? get stagedRelease => _stagedRelease?.ref;
  bool get hasStaged => _stagedRelease != null;

  Future<UpdateState> readState() => _store.loadState();

  /// Parses staged feature bundles for an in-memory preview without applying.
  Future<Map<String, FeatureBundle>> previewStagedFeatures() async {
    final staged = _stagedRelease;
    if (staged == null) return const {};
    final result = <String, FeatureBundle>{};
    for (final entry in staged.entries) {
      final artifact = entry.staged.artifact;
      if (artifact.kind != ReleaseArtifactKind.feature) continue;
      final file = File(p.join(entry.staged.directory.path, 'feature.json'));
      try {
        final bundle = parseFeatureBundleBytes(await file.readAsBytes());
        if (!bundle.isSupportedBy(_capabilities)) {
          throw UpdateEngineException('当前客户端版本不支持功能包 ${artifact.id}');
        }
        result[artifact.id] = bundle;
      } on FeatureBundleException catch (error) {
        throw UpdateEngineException('功能包预览失败: ${error.message}', cause: error);
      } on FileSystemException catch (error) {
        throw UpdateEngineException('功能包预览失败', cause: error);
      }
    }
    return Map<String, FeatureBundle>.unmodifiable(result);
  }

  /// Counts settings in staged config sections for preview without applying.
  Future<int> previewStagedConfigSettingCount() async {
    final staged = _stagedRelease;
    if (staged == null) return 0;
    var merged = RemoteConfigSnapshot.empty;
    for (final entry in staged.entries) {
      final artifact = entry.staged.artifact;
      if (artifact.kind != ReleaseArtifactKind.config) continue;
      final file = File(p.join(entry.staged.directory.path, 'config.json'));
      try {
        merged = merged.merge(
          parseRemoteConfigBytes(await file.readAsBytes()),
        );
      } on RemoteConfigException catch (error) {
        throw UpdateEngineException('配置预览失败: ${error.message}', cause: error);
      } on FileSystemException catch (error) {
        throw UpdateEngineException('配置预览失败', cause: error);
      }
    }
    return merged.settings.length;
  }

  Future<void> discardStagedOffer() async {
    final staged = _stagedRelease;
    _stagedRelease = null;
    _pendingManifest = null;
    _pendingManifestUri = null;
    _pendingPayloadBytes = null;
    _pendingEtag = null;
    if (staged != null) {
      await _store.deleteDirectoryQuietly(
        Directory(p.join(_store.stagingRoot.path, staged.transactionId)),
      );
    }
  }

  Future<UpdateCheckResult> check({
    bool force = false,
    Duration? minimumInterval,
  }) async {
    final channel = _channelConfig.loadChannel();
    final state = await _store.loadState();
    final checkNow = _now();
    if (!force && minimumInterval != null && state.lastCheckAt != null) {
      final elapsed = checkNow.difference(state.lastCheckAt!);
      if (!elapsed.isNegative && elapsed < minimumInterval) {
        return const UpdateCheckResult(
          outcome: UpdateCheckOutcome.deferred,
          blockedReason: '距离上次检查时间过短',
        );
      }
    }
    final manifestUri = _channelConfig.manifestUri(channel);
    if (manifestUri == null) {
      return const UpdateCheckResult(
        outcome: UpdateCheckOutcome.notConfigured,
        message: '未配置更新通道地址',
      );
    }

    final conditionalEtag = state.etagFor(channel);
    final DownloadedBytes response;
    try {
      response = await _downloader.getBytes(
        manifestUri,
        limit: kMaxReleaseManifestBytes,
        headers: conditionalEtag == null
            ? null
            : {HttpHeaders.ifNoneMatchHeader: conditionalEtag},
      );
    } on UpdateUrlException catch (error) {
      throw UpdateEngineException(error.message, cause: error.cause);
    } on UpdateDownloadException catch (error) {
      throw UpdateEngineException(error.message, cause: error.cause);
    } on TimeoutException catch (error) {
      throw UpdateEngineException('检查更新超时', cause: error);
    } catch (error) {
      throw UpdateEngineException('检查更新失败', cause: error);
    }

    if (response.notModified) {
      if (conditionalEtag == null) {
        throw const UpdateEngineException('更新清单响应无效');
      }
      final etags = Map<String, String>.from(state.etagByChannel);
      etags[channel.id] = response.etag ?? conditionalEtag;
      await _store.saveState(
        UpdateState(
          active: state.active,
          lastKnownGood: state.lastKnownGood,
          lastSeenReleaseIdByChannel: state.lastSeenReleaseIdByChannel,
          etagByChannel: Map<String, String>.unmodifiable(etags),
          lastCheckAt: checkNow,
        ),
      );
      return const UpdateCheckResult(
        outcome: UpdateCheckOutcome.upToDate,
      );
    }

    final SignedReleaseEnvelope envelope;
    final ReleaseManifest manifest;
    try {
      envelope = parseSignedReleaseEnvelope(response.bytes);
    } on ReleaseManifestException catch (error) {
      throw UpdateEngineException(error.message, cause: error.cause);
    }
    if (!_verifier.verify(envelope)) {
      throw const UpdateEngineException('更新清单签名校验失败');
    }
    try {
      manifest = parseReleaseManifest(envelope.payloadBytes);
    } on ReleaseManifestException catch (error) {
      throw UpdateEngineException(error.message, cause: error.cause);
    }
    if (manifest.channel != channel) {
      throw const UpdateEngineException('更新清单通道不一致');
    }

    final ref = UpdateReleaseRef(
      channel: manifest.channel,
      releaseId: manifest.releaseId,
    );
    final nextState = UpdateState(
      active: state.active,
      lastKnownGood: state.lastKnownGood,
      lastSeenReleaseIdByChannel: state.lastSeenReleaseIdByChannel,
      etagByChannel: state.etagByChannel,
      lastCheckAt: checkNow,
    );
    await _store.saveState(nextState);

    final incompatibility = _incompatibilityMessage(manifest);
    if (incompatibility != null) {
      return UpdateCheckResult(
        outcome: UpdateCheckOutcome.incompatible,
        release: ref,
        manifest: manifest,
        message: incompatibility,
      );
    }
    if (manifest.releaseId <= state.lastSeenFor(channel)) {
      return UpdateCheckResult(
        outcome: UpdateCheckOutcome.upToDate,
        release: ref,
        manifest: manifest,
      );
    }

    _pendingManifest = manifest;
    _pendingManifestUri = response.uri;
    _pendingPayloadBytes = Uint8List.fromList(envelope.payloadBytes);
    _pendingEtag = response.etag;
    return UpdateCheckResult(
      outcome: UpdateCheckOutcome.available,
      release: ref,
      manifest: manifest,
    );
  }

  /// Checks a specific immutable release manifest for a signed command.
  ///
  /// Verifies the raw envelope SHA-256 against [manifestSha256] before signature
  /// verification or JSON parsing. Unlike [check], this never writes channel
  /// `lastCheckAt` or `etagByChannel` state, and sets `_pendingEtag` to null so
  /// applying a targeted release never overwrites the channel pointer ETag.
  ///
  /// Incompatibility is reported as `UpdateCheckOutcome.incompatible` (same as
  /// [check]); already-seen releases return `UpdateCheckOutcome.upToDate`.
  Future<UpdateCheckResult> checkTarget({
    required int releaseId,
    required String manifestSha256,
    required ReleaseChannel channel,
  }) async {
    final endpoint = _channelConfig.loadEndpoint(channel);
    final normalized = endpoint?.replaceAll(RegExp(r'/+$'), '');
    if (normalized == null || normalized.isEmpty) {
      return const UpdateCheckResult(
        outcome: UpdateCheckOutcome.notConfigured,
        message: '未配置更新通道地址',
      );
    }
    final rawUrl = '$normalized/${channel.id}/releases/$releaseId/release.json';
    final Uri manifestUri;
    try {
      manifestUri = _urlPolicy.resolve(rawUrl);
    } on UpdateUrlException catch (error) {
      throw UpdateEngineException(error.message, cause: error.cause);
    }

    final DownloadedBytes response;
    try {
      response = await _downloader.getRawBytes(
        manifestUri,
        limit: kMaxReleaseManifestBytes,
      );
    } on UpdateUrlException catch (error) {
      throw UpdateEngineException(error.message, cause: error.cause);
    } on UpdateDownloadException catch (error) {
      throw UpdateEngineException(error.message, cause: error.cause);
    } on TimeoutException catch (error) {
      throw UpdateEngineException('检查目标更新超时', cause: error);
    } catch (error) {
      throw UpdateEngineException('检查目标更新失败', cause: error);
    }

    final expectedSha = manifestSha256.toLowerCase();
    final actualSha = crypto.sha256.convert(response.bytes).toString();
    if (!_sha256Equals(actualSha, expectedSha)) {
      throw const UpdateEngineException('目标更新清单 SHA-256 校验失败');
    }

    final SignedReleaseEnvelope envelope;
    final ReleaseManifest manifest;
    try {
      envelope = parseSignedReleaseEnvelope(response.bytes);
    } on ReleaseManifestException catch (error) {
      throw UpdateEngineException(error.message, cause: error.cause);
    }
    if (!_verifier.verify(envelope)) {
      throw const UpdateEngineException('更新清单签名校验失败');
    }
    try {
      manifest = parseReleaseManifest(envelope.payloadBytes);
    } on ReleaseManifestException catch (error) {
      throw UpdateEngineException(error.message, cause: error.cause);
    }
    if (manifest.channel != channel) {
      throw const UpdateEngineException('更新清单通道不一致');
    }
    if (manifest.releaseId != releaseId) {
      throw const UpdateEngineException('更新清单版本号与目标不一致');
    }

    final ref = UpdateReleaseRef(
      channel: manifest.channel,
      releaseId: manifest.releaseId,
    );
    final incompatibility = _incompatibilityMessage(manifest);
    if (incompatibility != null) {
      return UpdateCheckResult(
        outcome: UpdateCheckOutcome.incompatible,
        release: ref,
        manifest: manifest,
        message: incompatibility,
      );
    }
    final state = await _store.loadState();
    if (manifest.releaseId <= state.lastSeenFor(channel)) {
      return UpdateCheckResult(
        outcome: UpdateCheckOutcome.upToDate,
        release: ref,
        manifest: manifest,
      );
    }

    _pendingManifest = manifest;
    _pendingManifestUri = response.uri;
    _pendingPayloadBytes = Uint8List.fromList(envelope.payloadBytes);
    _pendingEtag = null;
    return UpdateCheckResult(
      outcome: UpdateCheckOutcome.available,
      release: ref,
      manifest: manifest,
    );
  }

  static bool _sha256Equals(String a, String b) {
    if (a.length != b.length) return false;
    var diff = 0;
    for (var i = 0; i < a.length; i++) {
      diff |= a.codeUnitAt(i) ^ b.codeUnitAt(i);
    }
    return diff == 0;
  }

  Future<UpdateReleaseRef> downloadAndStage({
    UpdateDownloadProgress? onProgress,
    bool Function()? shouldCancel,
  }) async {
    final manifest = _pendingManifest;
    final manifestUri = _pendingManifestUri;
    final payloadBytes = _pendingPayloadBytes;
    if (manifest == null || manifestUri == null || payloadBytes == null) {
      throw const UpdateEngineException('没有待下载的更新');
    }
    final ref = UpdateReleaseRef(
      channel: manifest.channel,
      releaseId: manifest.releaseId,
    );
    final existing = _stagedRelease;
    if (existing != null && existing.ref == ref) return ref;

    final transactionId = _newTransactionId(ref);
    final work = await _store.createStagingDirectory(transactionId);
    final entries = <_StagedEntry>[];
    try {
      for (final artifact in _orderedArtifacts(manifest.artifacts)) {
        if (shouldCancel?.call() == true) {
          throw const UpdateCancelledException();
        }
        final handler = _handlers[artifact.kind];
        if (handler == null) {
          throw UpdateEngineException(
            '当前客户端版本不支持 ${artifact.kind.id} 类型的更新',
          );
        }
        final Uri artifactUri;
        try {
          artifactUri = _urlPolicy.resolve(artifact.url, base: manifestUri);
        } on UpdateUrlException catch (error) {
          throw UpdateEngineException(error.message, cause: error.cause);
        }
        final prefix = '${artifact.kind.id}-${artifact.id}';
        final package = File(p.join(work.path, '$prefix.package'));
        try {
          await _downloader.downloadToFile(
            artifactUri,
            package,
            expectedTotal: artifact.sizeBytes,
            maxBytes: kMaxArtifactBytes,
            onProgress: onProgress,
          );
        } on UpdateDownloadException catch (error) {
          throw UpdateEngineException(error.message, cause: error.cause);
        } on UpdateUrlException catch (error) {
          throw UpdateEngineException(error.message, cause: error.cause);
        }
        final actualSize = await package.length();
        if (actualSize != artifact.sizeBytes) {
          throw UpdateEngineException('${artifact.kind.id} 更新包大小与清单不一致');
        }
        final actualSha = await archiveFileSha256OffMainThread(package.path);
        if (actualSha != artifact.sha256) {
          throw UpdateEngineException(
            '${artifact.kind.id} 更新包 SHA-256 校验失败',
          );
        }
        final artifactDirectory = Directory(p.join(work.path, prefix));
        await artifactDirectory.create(recursive: true);
        try {
          await handler.stage(package, artifactDirectory);
        } on UpdateArtifactException catch (error) {
          throw UpdateEngineException(error.message, cause: error.cause);
        }
        final staged = StagedArtifact(
          artifact: artifact,
          directory: artifactDirectory,
        );
        try {
          await handler.validate(staged);
        } on UpdateArtifactException catch (error) {
          throw UpdateEngineException(error.message, cause: error.cause);
        } catch (error) {
          throw UpdateEngineException(
            '${artifact.kind.id} 更新包校验失败',
            cause: error,
          );
        }
        entries.add(_StagedEntry(staged: staged, handler: handler));
      }
      if (shouldCancel?.call() == true) {
        throw const UpdateCancelledException();
      }
    } catch (_) {
      await _store.deleteDirectoryQuietly(work);
      rethrow;
    }
    _stagedRelease = _StagedRelease(
      transactionId: transactionId,
      ref: ref,
      payloadBytes: payloadBytes,
      etag: _pendingEtag,
      entries: entries,
    );
    return ref;
  }

  Future<UpdateApplyOutcome> applyStaged({
    bool Function()? isBusy,
    bool updateChannelPointerMeta = true,
  }) async {
    final staged = _stagedRelease;
    if (staged == null) {
      throw const UpdateEngineException('没有已下载待应用的更新');
    }
    if (isBusy?.call() == true) {
      return UpdateApplyOutcome(
        applied: false,
        deferred: true,
        release: staged.ref,
        message: '学习或备份进行中，稍后再应用更新',
      );
    }

    final state = await _store.loadState();
    final generationDir = await _store.createGenerationDirectory(staged.ref);
    final undoList = <PendingUndo>[];
    final applied = <PendingUndo>[];
    try {
      await File(p.join(generationDir.path, 'manifest.json'))
          .writeAsBytes(staged.payloadBytes, flush: true);
      for (final entry in staged.entries) {
        final undo = await entry.handler.prepareUndo(
          entry.staged,
          transactionId: staged.transactionId,
          generationDirectory: generationDir,
        );
        undoList.add(
          PendingUndo(kind: entry.staged.artifact.kind, undo: undo),
        );
      }
      await _store.savePending(
        PendingUpdate(
          transactionId: staged.transactionId,
          channel: staged.ref.channel,
          releaseId: staged.ref.releaseId,
          previousChannel: state.active?.channel,
          previousReleaseId: state.active?.releaseId,
          undo: List<PendingUndo>.unmodifiable(undoList),
        ),
      );
      for (var i = 0; i < staged.entries.length; i++) {
        final entry = staged.entries[i];
        final undoEntry = undoList[i];
        applied.add(undoEntry);
        await entry.handler.apply(
          entry.staged,
          transactionId: staged.transactionId,
          generationDirectory: generationDir,
          undo: undoEntry.undo,
        );
      }
      final lastSeen = Map<String, int>.from(
        state.lastSeenReleaseIdByChannel,
      );
      if (staged.ref.releaseId > (lastSeen[staged.ref.channel.id] ?? 0)) {
        lastSeen[staged.ref.channel.id] = staged.ref.releaseId;
      }
      final etags = Map<String, String>.from(state.etagByChannel);
      if (updateChannelPointerMeta) {
        if (staged.etag != null) {
          etags[staged.ref.channel.id] = staged.etag!;
        } else {
          etags.remove(staged.ref.channel.id);
        }
      }
      await _store.saveState(
        UpdateState(
          active: staged.ref,
          lastKnownGood: state.lastKnownGood,
          lastSeenReleaseIdByChannel: Map<String, int>.unmodifiable(lastSeen),
          etagByChannel: updateChannelPointerMeta
              ? Map<String, String>.unmodifiable(etags)
              : state.etagByChannel,
          lastCheckAt: updateChannelPointerMeta ? _now() : state.lastCheckAt,
        ),
      );
    } catch (error) {
      for (final undo in applied.reversed) {
        await _rollbackUndoQuietly(undo);
      }
      await _store.clearPending();
      await _store.deleteDirectoryQuietly(generationDir);
      await _store.deleteDirectoryQuietly(
        Directory(p.join(_store.stagingRoot.path, staged.transactionId)),
      );
      if (error is UpdateEngineException) rethrow;
      if (error is UpdateArtifactException) {
        throw UpdateEngineException(error.message, cause: error.cause);
      }
      throw UpdateEngineException('应用更新失败', cause: error);
    }

    await _store.deleteDirectoryQuietly(
      Directory(p.join(_store.stagingRoot.path, staged.transactionId)),
    );
    _stagedRelease = null;
    _pendingManifest = null;
    _pendingManifestUri = null;
    _pendingPayloadBytes = null;
    _pendingEtag = null;
    return UpdateApplyOutcome(
      applied: true,
      release: staged.ref,
      courseLanguages: _courseLanguages(undoList),
    );
  }

  /// Promotes a pending update to last-known-good once startup proves healthy.
  Future<void> markHealthy() async {
    final pending = await _store.loadPending();
    if (pending == null) return;
    final state = await _store.loadState();
    final active = state.active ?? pending.target;
    final previous = pending.previous;
    if (previous != null) {
      await _store.saveRollback(
        RollbackRecord(target: previous, undo: pending.undo),
      );
    } else {
      for (final entry in pending.undo) {
        final handler = _handlers[entry.kind];
        if (handler == null) continue;
        try {
          await handler.commit(entry.undo);
        } catch (error) {
          logger.w('Failed to commit ${entry.kind.id} undo', error: error);
        }
      }
      await _store.clearRollback();
    }
    await _store.saveState(
      UpdateState(
        active: active,
        lastKnownGood: previous,
        lastSeenReleaseIdByChannel: state.lastSeenReleaseIdByChannel,
        etagByChannel: state.etagByChannel,
        lastCheckAt: state.lastCheckAt,
      ),
    );
    await _store.clearPending();
    await collectGarbage();
  }

  /// Runs before any content read on startup.
  Future<void> recoverOnStartup() async {
    await _store.ensureLayout();
    final pending = await _store.loadPending();
    if (pending != null) {
      final state = await _store.loadState();
      await _rollbackUndoList(pending.undo);
      await _store.saveState(
        UpdateState(
          active: pending.previous,
          lastKnownGood: state.lastKnownGood,
          lastSeenReleaseIdByChannel: state.lastSeenReleaseIdByChannel,
          etagByChannel: state.etagByChannel,
          lastCheckAt: state.lastCheckAt,
        ),
      );
      await _store.clearPending();
      logger.w(
        'Rolled back unverified update ${pending.target} to ${pending.previous}',
      );
    }
    final staging = _store.stagingRoot;
    if (await staging.exists()) {
      await for (final entity in staging.list(followLinks: false)) {
        try {
          await entity.delete(recursive: true);
        } catch (error) {
          logger.w('Failed to clear stale update staging', error: error);
        }
      }
    }
    await collectGarbage();
  }

  Future<UpdateRollbackOutcome> rollbackToPrevious() async {
    final pending = await _store.loadPending();
    if (pending != null) {
      final state = await _store.loadState();
      final languages = await _rollbackUndoList(pending.undo);
      await _store.saveState(
        UpdateState(
          active: pending.previous,
          lastKnownGood: state.lastKnownGood,
          lastSeenReleaseIdByChannel: state.lastSeenReleaseIdByChannel,
          etagByChannel: state.etagByChannel,
          lastCheckAt: state.lastCheckAt,
        ),
      );
      await _store.clearPending();
      await collectGarbage();
      return UpdateRollbackOutcome(
        rolledBack: true,
        release: pending.previous,
        courseLanguages: languages,
      );
    }
    final state = await _store.loadState();
    final record = await _store.loadRollback();
    if (record == null || state.lastKnownGood == null) {
      return const UpdateRollbackOutcome(
        rolledBack: false,
        message: '没有可回滚的版本',
      );
    }
    final languages = await _rollbackUndoList(record.undo);
    await _store.saveState(
      UpdateState(
        active: record.target,
        lastKnownGood: null,
        lastSeenReleaseIdByChannel: state.lastSeenReleaseIdByChannel,
        etagByChannel: state.etagByChannel,
        lastCheckAt: state.lastCheckAt,
      ),
    );
    await _store.clearRollback();
    await collectGarbage();
    return UpdateRollbackOutcome(
      rolledBack: true,
      release: record.target,
      courseLanguages: languages,
    );
  }

  Future<void> collectGarbage() async {
    final state = await _store.loadState();
    final pending = await _store.loadPending();
    final rollback = await _store.loadRollback();
    final keepGenerations = <String>{};
    void keepRef(UpdateReleaseRef? ref) {
      if (ref != null) keepGenerations.add(ref.directoryName);
    }

    keepRef(state.active);
    keepRef(state.lastKnownGood);
    keepRef(pending?.previous);
    keepRef(pending?.target);
    keepRef(rollback?.target);
    for (final directory in await _store.listGenerationDirectories()) {
      if (!keepGenerations.contains(p.basename(directory.path))) {
        await _store.deleteDirectoryQuietly(directory);
      }
    }

    final keepBackups = <String>{};
    void keepUndoBackups(List<PendingUndo>? undos) {
      if (undos == null) return;
      for (final entry in undos) {
        final backup = entry.undo['backup'];
        if (backup is! String) continue;
        final segments = p.split(backup);
        if (segments.length >= 3 &&
            segments[0] == 'backup' &&
            segments[1] == 'course') {
          keepBackups.add(segments[2]);
        }
      }
    }

    keepUndoBackups(pending?.undo);
    keepUndoBackups(rollback?.undo);
    final courseBackups = Directory(
      p.joinAll([_store.backupRoot.path, 'course']),
    );
    if (await courseBackups.exists()) {
      await for (final entity in courseBackups.list(followLinks: false)) {
        final name = p.basename(entity.path);
        if (!keepBackups.contains(name)) {
          await _store.deleteDirectoryQuietly(Directory(entity.path));
        }
      }
    }
    await MediaStore(updateStore: _store).collectGarbage();
  }

  String? _incompatibilityMessage(ReleaseManifest manifest) {
    final minBuild = manifest.minBuild;
    if (minBuild != null) {
      final build = _currentBuildNumber?.call();
      if (build == null) {
        return '当前版本号未知，无法验证最低版本要求（需 build >= $minBuild）';
      }
      if (build < minBuild) {
        return '当前版本号 $build 低于最低要求 build $minBuild';
      }
    }
    if (!_capabilities.supports(manifest)) {
      return '当前客户端版本不支持该更新';
    }
    for (final artifact in manifest.artifacts) {
      if (!_handlers.containsKey(artifact.kind)) {
        return '当前客户端版本不支持 ${artifact.kind.id} 类型的更新';
      }
    }
    return null;
  }

  List<ReleaseArtifact> _orderedArtifacts(List<ReleaseArtifact> artifacts) {
    final ordered = <ReleaseArtifact>[];
    for (final kind in const [
      ReleaseArtifactKind.media,
      ReleaseArtifactKind.config,
      ReleaseArtifactKind.feature,
      ReleaseArtifactKind.course,
    ]) {
      for (final artifact in artifacts) {
        if (artifact.kind == kind) ordered.add(artifact);
      }
    }
    return ordered;
  }

  String _newTransactionId(UpdateReleaseRef ref) {
    final stamp = _now().microsecondsSinceEpoch.toRadixString(36);
    final suffix = _random.nextInt(0x7fffffff).toRadixString(36);
    return '${ref.channel.id}-${ref.releaseId}-$stamp-$suffix';
  }

  Future<void> _rollbackUndoQuietly(PendingUndo entry) async {
    final handler = _handlers[entry.kind];
    if (handler == null) {
      logger.w('No handler to roll back ${entry.kind.id} artifact');
      return;
    }
    try {
      await handler.rollback(entry.undo);
    } catch (error, stackTrace) {
      logger.w(
        'Failed to roll back ${entry.kind.id} artifact',
        error: error,
        stackTrace: stackTrace,
      );
    }
  }

  Future<Set<String>> _rollbackUndoList(List<PendingUndo> undos) async {
    for (final entry in undos.reversed) {
      await _rollbackUndoQuietly(entry);
    }
    return _courseLanguages(undos);
  }

  Set<String> _courseLanguages(List<PendingUndo> undos) {
    final languages = <String>{};
    for (final entry in undos) {
      if (entry.kind != ReleaseArtifactKind.course) continue;
      final language = entry.undo['language'];
      if (language is String) languages.add(language);
    }
    return Set<String>.unmodifiable(languages);
  }
}
