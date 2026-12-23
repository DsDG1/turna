import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:turna/application/course_provider.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/update/feature_runtime.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_backup/remote_backup_busy_gate.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';
import 'package:turna/service/remote_update/media_resolver.dart';
import 'package:turna/service/remote_update/media_store.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

typedef UpdateCourseRefresh = Future<bool> Function(String languageCode);
typedef UpdateContentAcknowledge = Future<void> Function();
typedef UpdateRemoteConfigRefresh = Future<void> Function();
typedef UpdateFeaturePreviewInstaller = void Function(
  Map<String, FeatureBundle>? bundles,
);

class FeaturePreviewTarget {
  const FeaturePreviewTarget({
    required this.bundleId,
    required this.pageId,
    required this.title,
  });

  final String bundleId;
  final String pageId;
  final String title;
}

class StagedUpdatePreview {
  const StagedUpdatePreview({
    required this.configSettingCount,
    required this.featureBundles,
    required this.featureTargets,
  });

  final int configSettingCount;
  final Map<String, FeatureBundle> featureBundles;
  final List<FeaturePreviewTarget> featureTargets;
}

/// Result of [UpdateController.applyStagedWithRefresh].
class UpdateApplyRefreshResult {
  const UpdateApplyRefreshResult({
    required this.applied,
    this.deferred = false,
    this.release,
    this.message,
  });

  final bool applied;
  final bool deferred;
  final UpdateReleaseRef? release;
  final String? message;
}

/// Thrown when apply-time refresh fails and rollback has been attempted.
class UpdateApplyRefreshException extends UpdateEngineException {
  const UpdateApplyRefreshException(
    super.message, {
    required this.rolledBack,
    super.cause,
  });

  final bool rolledBack;
}

/// UI-facing state machine around [UpdateEngine].
class UpdateController extends ChangeNotifier {
  UpdateController({
    required UpdateEngine engine,
    required UpdateStore store,
    required UpdateChannelConfigStore configStore,
    required StudyActivityGate activityGate,
    UpdateCourseRefresh? refreshContent,
    UpdateContentAcknowledge? acknowledgeContent,
    UpdateRemoteConfigRefresh? refreshRemoteConfig,
    UpdateFeaturePreviewInstaller? installFeaturePreview,
  })  : _engine = engine,
        _store = store,
        _configStore = configStore,
        _activityGate = activityGate,
        _refreshContent = refreshContent ?? _defaultRefreshContent,
        _acknowledgeContent = acknowledgeContent ?? _defaultAcknowledgeContent,
        _refreshRemoteConfig =
            refreshRemoteConfig ?? _defaultRefreshRemoteConfig,
        _installFeaturePreview =
            installFeaturePreview ?? _defaultInstallFeaturePreview {
    _channelSettings = _configStore.loadSettings();
  }

  static const Duration _prodCheckInterval = Duration(hours: 6);
  static const Duration _devPollInterval = Duration(seconds: 15);

  final UpdateEngine _engine;
  final UpdateStore _store;
  final UpdateChannelConfigStore _configStore;
  final StudyActivityGate _activityGate;
  final UpdateCourseRefresh _refreshContent;
  final UpdateContentAcknowledge _acknowledgeContent;
  final UpdateRemoteConfigRefresh _refreshRemoteConfig;
  final UpdateFeaturePreviewInstaller _installFeaturePreview;

  late UpdateChannelSettings _channelSettings;
  UpdateJobPhase _phase = UpdateJobPhase.idle;
  String? _lastError;
  String? _statusMessage;
  UpdateReleaseRef? _activeRelease;
  UpdateReleaseRef? _pendingRelease;
  ReleaseManifest? _availableManifest;
  DateTime? _lastCheckAt;
  bool _hasRollback = false;
  int _mediaCacheBytes = 0;
  StagedUpdatePreview? _stagedPreview;
  bool _initialized = false;
  bool _busy = false;
  bool _foreground = true;
  int _receivedBytes = 0;
  int _totalBytes = 0;
  Timer? _devTimer;

  UpdateChannelSettings get settings => _channelSettings;
  ReleaseChannel get channel => _channelSettings.channel;
  String get channelId => _channelSettings.channel.id;
  String? get endpoint => _channelSettings.endpoint;
  String get deviceId => _channelSettings.deviceId;
  bool get autoApply => _channelSettings.autoApply;
  bool get devEditingAllowed => _configStore.endpoints.devEditingAllowed;
  String? get storedDevEndpoint => _configStore.storedDevEndpoint();

  UpdateJobPhase get phase => _phase;
  String? get lastError => _lastError;
  String? get statusMessage => _statusMessage;
  UpdateReleaseRef? get activeRelease => _activeRelease;
  UpdateReleaseRef? get pendingRelease => _pendingRelease;
  ReleaseManifest? get availableManifest => _availableManifest;
  DateTime? get lastCheckAt => _lastCheckAt;
  bool get hasRollback => _hasRollback;
  int get mediaCacheBytes => _mediaCacheBytes;
  StagedUpdatePreview? get stagedPreview => _stagedPreview;
  bool get hasStaged => _engine.hasStaged;
  bool get isBusy => _busy;
  bool get isChecking => _phase == UpdateJobPhase.checking;
  int get receivedBytes => _receivedBytes;
  int get totalBytes => _totalBytes;

  Future<void> init() async {
    if (_initialized) return;
    _initialized = true;
    _channelSettings = _configStore.loadSettings();
    await _refreshFromDisk();
    notifyListeners();
  }

  /// Called once after startup is healthy: promotes pending work and kicks off
  /// a background check without blocking the caller.
  Future<void> onStartupReady() async {
    await init();
    try {
      await _engine.markHealthy();
    } catch (error, stackTrace) {
      logger.w(
        'Failed to mark update healthy',
        error: error,
        stackTrace: stackTrace,
      );
    }
    _foreground = true;
    await _refreshFromDisk();
    await _refreshRemoteConfigSafely();
    notifyListeners();
    _syncDevPolling();
    unawaited(_autoCycle());
  }

  Future<void> onAppResumed() async {
    await init();
    _foreground = true;
    _syncDevPolling();
    unawaited(_autoCycle());
  }

  void onAppPaused() {
    _foreground = false;
    _devTimer?.cancel();
    _devTimer = null;
  }

  Future<void> checkNow() async {
    await init();
    await _runCycle(
      force: true,
      minimumInterval: null,
      downloadWhenAvailable: true,
      applyWhenStaged: _channelSettings.autoApply,
    );
  }

  void clearStagedPreview() {
    if (_stagedPreview == null) return;
    _stagedPreview = null;
    _installFeaturePreview(null);
    notifyListeners();
  }

  Future<StagedUpdatePreview?> previewStaged() async {
    await init();
    if (_busy) return null;
    if (!_engine.hasStaged) {
      _lastError = '没有可预览的更新';
      notifyListeners();
      return null;
    }
    try {
      final features = await _engine.previewStagedFeatures();
      final configCount = await _engine.previewStagedConfigSettingCount();
      final targets = <FeaturePreviewTarget>[];
      final ids = features.keys.toList()..sort();
      for (final id in ids) {
        final bundle = features[id]!;
        if (bundle.pages.isEmpty) continue;
        final page = bundle.pages.first;
        targets.add(
          FeaturePreviewTarget(
            bundleId: id,
            pageId: page.id,
            title: page.title,
          ),
        );
      }
      final preview = StagedUpdatePreview(
        configSettingCount: configCount,
        featureBundles: features,
        featureTargets: List<FeaturePreviewTarget>.unmodifiable(targets),
      );
      _stagedPreview = preview;
      _installFeaturePreview(features);
      _lastError = null;
      if (targets.isNotEmpty) {
        _statusMessage = '预览：${targets.first.title}（未激活）';
      } else if (configCount > 0) {
        _statusMessage = '已校验配置 $configCount 项（预览，未激活）';
      } else {
        _statusMessage = '暂存的更新没有可预览内容';
      }
      notifyListeners();
      return preview;
    } catch (error) {
      _lastError = _errorText(error);
      notifyListeners();
      return null;
    }
  }

  Future<void> applyPending() async {
    await init();
    if (_busy) return;
    _busy = true;
    try {
      if (!_engine.hasStaged) {
        _statusMessage = '没有待应用的更新';
        notifyListeners();
        return;
      }
      _lastError = null;
      await _applyStagedInternal();
      await _refreshFromDisk();
      _phase = UpdateJobPhase.idle;
      notifyListeners();
    } catch (error) {
      _lastError = _errorText(error);
      _phase = UpdateJobPhase.idle;
      notifyListeners();
    } finally {
      _busy = false;
    }
  }

  Future<void> rollbackToPrevious() async {
    await init();
    if (_busy) return;
    _busy = true;
    try {
      _lastError = null;
      _phase = UpdateJobPhase.rollingBack;
      notifyListeners();
      final outcome = await _engine.rollbackToPrevious();
      if (outcome.rolledBack) {
        for (final language in outcome.courseLanguages) {
          await _refreshContent(language);
        }
        await _refreshRemoteConfigSafely();
        _statusMessage =
            outcome.release == null ? '已回滚' : '已回滚到 ${outcome.release}';
      } else {
        _statusMessage = outcome.message;
      }
      await _refreshFromDisk();
      _phase = UpdateJobPhase.idle;
      notifyListeners();
    } catch (error) {
      _lastError = _errorText(error);
      _phase = UpdateJobPhase.idle;
      notifyListeners();
    } finally {
      _busy = false;
    }
  }

  Future<void> setChannel(ReleaseChannel channel) async {
    await init();
    await _configStore.saveChannel(channel);
    await _engine.discardStagedOffer();
    _channelSettings = _configStore.loadSettings();
    _availableManifest = null;
    _pendingRelease = null;
    _statusMessage = null;
    _lastError = null;
    await _refreshFromDisk();
    _syncDevPolling();
    notifyListeners();
  }

  Future<void> saveDevEndpoint(String endpoint) async {
    await _configStore.saveDevEndpoint(endpoint);
    _channelSettings = _configStore.loadSettings();
    _syncDevPolling();
    notifyListeners();
  }

  Future<void> setAutoApply(bool value) async {
    await _configStore.saveAutoApply(value);
    _channelSettings = _configStore.loadSettings();
    notifyListeners();
  }

  @override
  void dispose() {
    _devTimer?.cancel();
    super.dispose();
  }

  Future<void> _autoCycle() async {
    final settings = _configStore.loadSettings();
    final minimumInterval =
        settings.channel == ReleaseChannel.dev ? null : _prodCheckInterval;
    await _runCycle(
      force: false,
      minimumInterval: minimumInterval,
      downloadWhenAvailable: _configStore.loadAutoApply(),
      applyWhenStaged: true,
    );
  }

  void _syncDevPolling() {
    _devTimer?.cancel();
    _devTimer = null;
    if (!_foreground) return;
    final settings = _configStore.loadSettings();
    if (settings.channel != ReleaseChannel.dev ||
        !_configStore.endpoints.devEditingAllowed) {
      return;
    }
    _devTimer = Timer.periodic(_devPollInterval, (_) {
      unawaited(_autoCycle());
    });
  }

  Future<void> _runCycle({
    required bool force,
    required Duration? minimumInterval,
    required bool downloadWhenAvailable,
    required bool applyWhenStaged,
  }) async {
    if (_busy) return;
    _busy = true;
    try {
      _lastError = null;
      _phase = UpdateJobPhase.checking;
      notifyListeners();
      final result = await _engine.check(
        force: force,
        minimumInterval: minimumInterval,
      );
      switch (result.outcome) {
        case UpdateCheckOutcome.available:
          _availableManifest = result.manifest;
          _pendingRelease = result.release;
          if (downloadWhenAvailable) {
            _phase = UpdateJobPhase.downloading;
            _receivedBytes = 0;
            _totalBytes = 0;
            notifyListeners();
            await _engine.downloadAndStage(
              onProgress: (received, total) {
                _receivedBytes = received;
                _totalBytes = total;
                notifyListeners();
              },
            );
            _phase = UpdateJobPhase.validating;
            notifyListeners();
            if (applyWhenStaged) {
              await _applyStagedInternal();
            } else {
              _statusMessage = '更新包已下载，等待应用';
            }
          } else {
            _statusMessage = '有可用更新';
          }
          break;
        case UpdateCheckOutcome.incompatible:
        case UpdateCheckOutcome.notConfigured:
          _statusMessage = result.message;
          break;
        case UpdateCheckOutcome.upToDate:
          _statusMessage = '已是最新版本';
          break;
        case UpdateCheckOutcome.deferred:
          break;
      }
      await _refreshFromDisk();
      _phase = UpdateJobPhase.idle;
      notifyListeners();
    } catch (error, stackTrace) {
      _lastError = _errorText(error);
      _phase = UpdateJobPhase.idle;
      logger.w('Update check failed', error: error, stackTrace: stackTrace);
      notifyListeners();
    } finally {
      _busy = false;
    }
  }

  /// Shared staged-apply path used by manual apply and the foreground command
  /// coordinator.
  ///
  /// Throws [StateError] with `'update_busy'` when manual or another apply is
  /// already running (`isBusy` can also be polled). When [background] is true,
  /// user-facing `_phase` / `_statusMessage` / `_receivedBytes` are left alone and
  /// only disk-derived state is refreshed (with a single `notifyListeners`).
  ///
  /// Returns [UpdateApplyRefreshResult] (`applied: false, deferred: true` when
  /// deferred by study activity). On refresh failure rolls back and throws
  /// [UpdateApplyRefreshException] carrying `rolledBack`.
  Future<UpdateApplyRefreshResult> applyStagedWithRefresh({
    bool updateChannelMeta = true,
    bool background = false,
  }) async {
    if (!_initialized) await init();
    if (_busy) {
      throw StateError('update_busy');
    }
    _busy = true;
    try {
      return await _applyStagedCore(
        updateChannelMeta: updateChannelMeta,
        background: background,
      );
    } finally {
      _busy = false;
    }
  }

  Future<void> _applyStagedInternal() async {
    await _applyStagedCore(updateChannelMeta: true, background: false);
  }

  Future<UpdateApplyRefreshResult> _applyStagedCore({
    required bool updateChannelMeta,
    required bool background,
  }) async {
    if (!_engine.hasStaged) {
      if (!background) _statusMessage = '没有待应用的更新';
      return const UpdateApplyRefreshResult(
        applied: false,
        message: '没有待应用的更新',
      );
    }
    if (!background) {
      _phase = UpdateJobPhase.applying;
      notifyListeners();
    }
    final outcome = await _engine.applyStaged(
      isBusy: () => _activityGate.isBusy,
      updateChannelPointerMeta: updateChannelMeta,
    );
    if (!outcome.applied) {
      if (!background) {
        _pendingRelease = outcome.release;
        _statusMessage = outcome.message;
      }
      return UpdateApplyRefreshResult(
        applied: false,
        deferred: true,
        release: outcome.release,
        message: outcome.message,
      );
    }
    try {
      for (final language in outcome.courseLanguages) {
        final changed = await _refreshContent(language);
        if (!changed) {
          throw StateError('课程刷新失败');
        }
      }
      try {
        await _acknowledgeContent();
      } catch (error) {
        // Acknowledgement is best-effort; content is already applied.
        logger.w('Failed to acknowledge applied course content', error: error);
      }
      await _engine.markHealthy();
      await _refreshRemoteConfigSafely();
    } catch (error) {
      final rollback = await _engine.rollbackToPrevious();
      for (final language in rollback.courseLanguages) {
        try {
          await _refreshContent(language);
        } catch (_) {
          // Best-effort refresh after rollback.
        }
      }
      await _refreshRemoteConfigSafely();
      await _refreshFromDisk();
      if (!background) {
        _phase = UpdateJobPhase.idle;
      }
      notifyListeners();
      throw UpdateApplyRefreshException(
        '应用更新后刷新课程失败，已回滚',
        rolledBack: rollback.rolledBack,
        cause: error,
      );
    }
    _availableManifest = null;
    _pendingRelease = null;
    if (!background) {
      _statusMessage = '更新已应用';
    }
    await _refreshFromDisk();
    if (!background) {
      _phase = UpdateJobPhase.idle;
    }
    notifyListeners();
    return UpdateApplyRefreshResult(
      applied: true,
      release: outcome.release,
    );
  }

  Future<void> _refreshFromDisk() async {
    if (_stagedPreview != null) {
      _stagedPreview = null;
      _installFeaturePreview(null);
    }
    final state = await _engine.readState();
    final rollback = await _store.loadRollback();
    _activeRelease = state.active;
    _lastCheckAt = state.lastCheckAt ?? _configStore.loadLastCheckAt();
    _pendingRelease = _engine.stagedRelease;
    _hasRollback = rollback != null;
    try {
      _mediaCacheBytes = await MediaStore(updateStore: _store).cacheSizeBytes();
    } catch (error) {
      logger.w('Failed to measure media cache', error: error);
    }
  }

  static Future<bool> _defaultRefreshContent(String languageCode) async {
    if (!getIt.isRegistered<CourseProvider>()) return false;
    return getIt<CourseProvider>().refreshBuiltinContent(languageCode);
  }

  static Future<void> _defaultAcknowledgeContent() async {
    if (!getIt.isRegistered<CourseProvider>()) return;
    await getIt<CourseProvider>().acknowledgeContentVersion();
  }

  Future<void> _refreshRemoteConfigSafely() async {
    try {
      await _refreshRemoteConfig();
    } catch (error, stackTrace) {
      logger.w(
        'Failed to refresh remote config',
        error: error,
        stackTrace: stackTrace,
      );
    }
  }

  static Future<void> _defaultRefreshRemoteConfig() async {
    MediaResolver.invalidate();
    if (getIt.isRegistered<RemoteConfigStore>()) {
      await getIt<RemoteConfigStore>().reloadFromDisk();
    }
    if (getIt.isRegistered<FeatureRuntime>()) {
      await getIt<FeatureRuntime>().reloadFromDisk();
    }
    if (getIt.isRegistered<SettingsProvider>()) {
      getIt<SettingsProvider>().reload();
    }
  }

  static void _defaultInstallFeaturePreview(
    Map<String, FeatureBundle>? bundles,
  ) {
    if (!getIt.isRegistered<FeatureRuntime>()) return;
    final runtime = getIt<FeatureRuntime>();
    if (bundles == null) {
      runtime.clearPreview();
    } else {
      runtime.beginPreview(bundles);
    }
  }

  static String _errorText(Object error) {
    if (error is UpdateEngineException) return error.message;
    if (error is UpdateArtifactException) return error.message;
    if (error is UpdateUrlException) return error.message;
    return error.toString();
  }
}
