import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/signed_command.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_update/command_delivery_store.dart';
import 'package:turna/service/remote_update/ed25519_verifier.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/service/remote_update/update_sync_client.dart';

/// Signature matching [UpdateController.applyStagedWithRefresh].
typedef ApplyStagedFn = Future<UpdateApplyRefreshResult> Function({
  required bool updateChannelMeta,
  required bool background,
});

/// Handles a `codePatch` directive (null when no rollout is offered) and returns
/// an optional `codePatchState` summary to report to the gateway.
typedef CodePatchDirectiveHandler = Future<Map<String, dynamic>?> Function(
  Map<String, dynamic>? directive,
);

/// Supplies Shorebird patch numbers (`currentPatch`, `nextPatch`).
typedef PatchHeartbeatProvider = Future<Map<String, int?>> Function();

/// Handles a `nativeUpdate` directive (null when no directive is offered).
typedef NativeDirectiveHandler = Future<void> Function(
  Map<String, dynamic>? directive,
);

/// Supplies a pending `nativeUpdateState` summary, if one should be reported.
typedef NativeStatusProvider = Map<String, dynamic>? Function();

/// Timer factory abstraction (default wraps `Timer.new`).
typedef UpdateTimerFactory = Timer Function(
  Duration duration,
  void Function() onTick,
);

/// Orchestrates foreground sync of signed `turna-command/1` commands plus
/// `codePatch` / `nativeUpdate` hooks on startup, resume and timer polls.
///
/// Lifecycle wiring (main agent):
/// - Call [onStartupReady] after `UpdateEngine.recoverOnStartup()` and engine /
///   controller startup recovery have completed.
/// - Call [onAppResumed] / [onAppPaused] from app lifecycle callbacks.
/// - [enableLegacyManifestPoll] defaults to `false` on purpose: the existing
///   `UpdateController` startup/resume auto-check and manual `checkNow()` are
///   left untouched so legacy polling never clobbers `engine._pendingManifest`
///   or races manual flows. This coordinator defers command apply whenever
///   `controller.isBusy` is true and applies via `updateChannelMeta: false`.
///
/// Budget semantics:
/// - [roundSoftBudget] bounds the caller's wait in [syncNow] and caps
///   non-transactional steps (`sync`, `codePatch` / `nativeUpdate` hooks).
/// - It NEVER aborts an in-flight `downloadAndStage` or `applyStagedWithRefresh`
///   transaction and NEVER releases the single-flight lock while the underlying
///   round is still executing. Cancellation of a download only happens via an
///   explicit `cancelPending` command targeting that command id (or tombstone).
class ForegroundUpdateCoordinator extends ChangeNotifier {
  ForegroundUpdateCoordinator({
    required this.engine,
    required this.controller,
    required this.verifier,
    required this.store,
    required this.syncClient,
    required this.channelConfig,
    this.applyStagedOverride,
    this.activeReleaseIdOverride,
    this.currentBuildNumber,
    this.runtimeSchemaProvider,
    this.capabilitiesProvider,
    this.sdkIntProvider,
    this.platformProvider,
    this.appVersionProvider,
    this.releaseVersionProvider,
    this.bundledCoursesProvider,
    this.tagsProvider,
    this.codePatchHandler,
    this.patchHeartbeatProvider,
    this.nativeDirectiveHandler,
    this.nativeStatusProvider,
    this.manualPollFallback,
    this.enableLegacyManifestPoll = false,
    this.debounce = const Duration(seconds: 3),
    this.coldStartDebounce = const Duration(milliseconds: 500),
    this.roundSoftBudget = const Duration(seconds: 12),
    DateTime Function()? now,
    UpdateTimerFactory? timerFactory,
    Random? random,
  })  : _now = now ?? DateTime.now,
        _timerFactory = timerFactory ?? Timer.new,
        _random = random ?? Random.secure();

  final UpdateEngine engine;
  final UpdateController controller;
  final ReleaseSignatureVerifier verifier;
  final CommandDeliveryStore store;
  final UpdateSyncClient syncClient;
  final UpdateChannelConfigStore channelConfig;
  final ApplyStagedFn? applyStagedOverride;
  final int? Function()? activeReleaseIdOverride;
  final int Function()? currentBuildNumber;
  final int Function()? runtimeSchemaProvider;
  final Set<String> Function()? capabilitiesProvider;
  final int? Function()? sdkIntProvider;
  final String? Function()? platformProvider;
  final String Function()? appVersionProvider;

  /// Supplies Shorebird `release_version` (typically `PackageInfo.version`,
  /// e.g. `0.9.1` without `+build`, matching `pubspec.yaml` version name).
  final String Function()? releaseVersionProvider;
  final Map<String, String> Function()? bundledCoursesProvider;
  final Map<String, String> Function()? tagsProvider;
  final CodePatchDirectiveHandler? codePatchHandler;
  final PatchHeartbeatProvider? patchHeartbeatProvider;
  final NativeDirectiveHandler? nativeDirectiveHandler;
  final NativeStatusProvider? nativeStatusProvider;
  final Future<bool> Function()? manualPollFallback;
  final bool enableLegacyManifestPoll;
  final Duration debounce;
  final Duration coldStartDebounce;
  final Duration roundSoftBudget;

  static const int _defaultNextPollAfterSec = 300;
  static const Duration _legacyFallbackInterval = Duration(hours: 6);
  static const Duration _legacySkew = Duration(minutes: 2);

  final DateTime Function() _now;
  final UpdateTimerFactory _timerFactory;
  final Random _random;

  bool _disposed = false;
  bool _paused = false;
  bool _running = false;
  bool _dirtyAgain = false;
  Completer<void>? _activeRoundCompleter;
  Timer? _debounceTimer;
  Timer? _pollTimer;

  DateTime? _lastSyncAt;
  String? _lastErrorMessage;
  Map<String, dynamic>? _lastCodePatchDirective;
  Map<String, dynamic>? _lastNativeDirective;
  int? _nextPollAfterSec;

  int? _lastCurrentPatch;
  int? _lastNextPatch;
  int? _lastReportedCurrentPatch;
  int? _lastReportedNextPatch;
  Map<String, dynamic>? _unsentCodePatchState;
  Map<String, dynamic>? _unsentNativeUpdateState;

  final Set<String> _locallyCanceledTargetIds = <String>{};
  final Map<String, int> _targetReleaseByCommand = <String, int>{};
  final Map<String, int> _attemptByCommand = <String, int>{};
  final Map<String, int> _stateSeqByCommand = <String, int>{};
  DateTime? _lastLegacyManifestCheckAt;

  bool get isRunning => _running;
  DateTime? get lastSyncAt => _lastSyncAt;
  String? get lastErrorMessage => _lastErrorMessage;
  Map<String, dynamic>? get lastCodePatchDirective => _lastCodePatchDirective;
  Map<String, dynamic>? get lastNativeDirective => _lastNativeDirective;
  int? get nextPollAfterSec => _nextPollAfterSec;

  bool _isEndpointConfigured() {
    final endpoint = channelConfig.loadEndpoint(channelConfig.loadChannel());
    return endpoint != null && endpoint.trim().isNotEmpty;
  }

  /// Schedules a round after [coldStartDebounce] and marks app foregrounded.
  void onStartupReady() {
    if (_disposed) return;
    _paused = false;
    if (!_isEndpointConfigured()) return;
    _scheduleRound(coldStartDebounce);
  }

  /// Schedules a round after [debounce] and marks app foregrounded.
  void onAppResumed() {
    if (_disposed) return;
    _paused = false;
    if (!_isEndpointConfigured()) return;
    _scheduleRound(debounce);
  }

  /// Cancels pending debounce/periodic timers and stops new rounds while paused.
  ///
  /// An already-running atomic apply transaction is allowed to finish so the
  /// on-disk journal remains consistent.
  void onAppPaused() {
    _paused = true;
    _cancelScheduledTimers();
  }

  /// Triggers a round immediately (bypassing any pending debounce timer).
  ///
  /// Single-flight: if a round is running, marks `_dirtyAgain` so one follow-up
  /// round runs after the current one (never two concurrent rounds). Caller
  /// wait is bounded by [roundSoftBudget]; the underlying journal transaction
  /// keeps running safely to completion in the background if budget elapses.
  /// When paused, queues work for next resume unless [force] is true.
  Future<void> syncNow({bool force = false}) async {
    if (_disposed) return;
    _debounceTimer?.cancel();
    _debounceTimer = null;
    _pollTimer?.cancel();
    _pollTimer = null;
    if (_paused && !force) {
      _dirtyAgain = true;
      return;
    }
    if (!_isEndpointConfigured()) {
      _lastErrorMessage = null;
      _safeNotify();
      return;
    }
    _triggerRound(force: true);
    final pending = _activeRoundCompleter?.future;
    if (pending == null) return;
    await pending.timeout(roundSoftBudget, onTimeout: () {
      logger.i(
        'Foreground update round exceeded caller soft budget; '
        'letting in-flight journal work finish safely',
      );
    });
  }

  @override
  void dispose() {
    _disposed = true;
    _cancelScheduledTimers();
    super.dispose();
  }

  void _cancelScheduledTimers() {
    _debounceTimer?.cancel();
    _debounceTimer = null;
    _pollTimer?.cancel();
    _pollTimer = null;
  }

  void _safeNotify() {
    if (!_disposed) notifyListeners();
  }

  void _scheduleRound(Duration delay) {
    if (_disposed || _paused || !_isEndpointConfigured()) return;
    _debounceTimer?.cancel();
    _pollTimer?.cancel();
    _pollTimer = null;
    _debounceTimer = _timerFactory(delay, () {
      _debounceTimer = null;
      _triggerRound();
    });
  }

  void _schedulePeriodicPoll() {
    if (_disposed || _paused || !_isEndpointConfigured()) return;
    _pollTimer?.cancel();
    final seconds =
        (_nextPollAfterSec ?? _defaultNextPollAfterSec).clamp(30, 86400);
    _pollTimer = _timerFactory(Duration(seconds: seconds), () {
      _pollTimer = null;
      _triggerRound();
    });
  }

  void _triggerRound({bool force = false}) {
    if (_disposed) return;
    if (_paused && !force) {
      _dirtyAgain = true;
      return;
    }
    if (_running) {
      _dirtyAgain = true;
      return;
    }
    // Starting a fresh round now consumes dirty requests accumulated so far;
    // only triggers arriving *during* this round re-mark _dirtyAgain.
    _dirtyAgain = false;
    _running = true;
    final completer = Completer<void>();
    _activeRoundCompleter = completer;
    _safeNotify();
    unawaited(_runRoundProtected(completer));
  }

  Future<void> _runRoundProtected(Completer<void> completer) async {
    final stopwatch = Stopwatch()..start();
    try {
      await _runRound(stopwatch);
    } catch (error, stackTrace) {
      _lastErrorMessage = 'round_failed';
      logger.w('Foreground update round failed',
          error: error, stackTrace: stackTrace);
    } finally {
      _running = false;
      _activeRoundCompleter = null;
      if (!completer.isCompleted) completer.complete();
      if (!_disposed) {
        _safeNotify();
        if (!_paused) {
          if (_dirtyAgain) {
            _dirtyAgain = false;
            _scheduleRound(debounce);
          } else {
            _schedulePeriodicPoll();
          }
        }
      }
    }
  }

  bool _roundBudgetExceeded(Stopwatch stopwatch) =>
      stopwatch.elapsed >= roundSoftBudget;

  Duration _remainingRoundBudget(Stopwatch stopwatch) {
    final remaining = roundSoftBudget - stopwatch.elapsed;
    return remaining.isNegative ? Duration.zero : remaining;
  }

  Duration _stepTimeout(Stopwatch stopwatch, Duration cap) {
    final remaining = _remainingRoundBudget(stopwatch);
    final effective = remaining < cap ? remaining : cap;
    return effective.inMicroseconds > 0
        ? effective
        : const Duration(milliseconds: 1);
  }

  Future<void> _runRound(Stopwatch stopwatch) async {
    final channel = channelConfig.loadChannel();
    final heartbeat = await _readHeartbeat();
    final snapBefore = await store.read();
    final body = _buildSyncBody(snapBefore, channel, heartbeat);

    Map<String, dynamic> response;
    try {
      response = await syncClient.sync(body, channel: channel).timeout(
            _stepTimeout(stopwatch, const Duration(seconds: 8)),
          );
    } on SyncNotConfiguredException {
      _lastErrorMessage = null;
      _safeNotify();
      return;
    } catch (error) {
      _lastErrorMessage =
          error is UpdateSyncException && error.statusCode != null
              ? 'sync_failed_${error.statusCode}'
              : 'sync_failed';
      logger.w('Foreground update sync failed', error: error);
      _safeNotify();
      return;
    }

    _lastSyncAt = _now();
    _lastErrorMessage = null;

    final rawAcks = response['serverAckReceiptIds'];
    if (rawAcks is List) {
      final acked = rawAcks.whereType<String>().toList(growable: false);
      if (acked.isNotEmpty) await store.removeAckedReceipts(acked);
    }

    final rawPoll = response['nextPollAfterSec'];
    if (rawPoll is int) {
      _nextPollAfterSec = rawPoll.clamp(30, 86400);
    }

    // Any unsent patch/native states included in this successful sync body have
    // now been delivered to the server.
    _unsentCodePatchState = null;
    _unsentNativeUpdateState = null;
    _safeNotify();

    if (_disposed || _paused) return;

    // 1. Code patch hook (never blocks content apply beyond soft budget).
    final codePatchDirective = _asStringMap(response['codePatch']);
    _lastCodePatchDirective = codePatchDirective == null
        ? null
        : Map<String, dynamic>.from(codePatchDirective);
    final codePatchHandlerFn = codePatchHandler;
    if (codePatchHandlerFn != null && !_disposed) {
      try {
        final out = await codePatchHandlerFn(codePatchDirective).timeout(
          _stepTimeout(stopwatch, roundSoftBudget),
        );
        if (out != null) {
          _unsentCodePatchState = Map<String, dynamic>.from(out);
        }
      } on TimeoutException {
        logger.i('Code patch handler exceeded soft budget; continuing round');
      } catch (error) {
        logger.w('Code patch handler failed', error: error);
        final rolloutId = codePatchDirective?['rolloutId'];
        if (rolloutId is String && rolloutId.isNotEmpty) {
          _unsentCodePatchState = <String, dynamic>{
            'rolloutId': rolloutId,
            'state': 'failed',
            'errorCode': 'handlerError',
          };
        }
      }
    }

    if (_disposed || _paused) return;

    // 2. Native update hook.
    final nativeDirective = _asStringMap(response['nativeUpdate']);
    _lastNativeDirective = nativeDirective == null
        ? null
        : Map<String, dynamic>.from(nativeDirective);
    final nativeHandlerFn = nativeDirectiveHandler;
    if (nativeHandlerFn != null && !_disposed) {
      try {
        await nativeHandlerFn(nativeDirective).timeout(
          _stepTimeout(stopwatch, roundSoftBudget),
        );
      } on TimeoutException {
        logger.i('Native directive handler exceeded soft budget; continuing');
      } catch (error) {
        logger.w('Native directive handler failed', error: error);
      }
    }

    Map<String, dynamic>? nativeStatus;
    final nativeStatusFn = nativeStatusProvider;
    if (nativeStatusFn != null && !_disposed) {
      try {
        final rawStatus = nativeStatusFn();
        if (rawStatus != null) {
          nativeStatus = Map<String, dynamic>.from(rawStatus);
        }
      } catch (error) {
        logger.w('Native status provider failed', error: error);
      }
    }
    if (nativeStatus != null) {
      _unsentNativeUpdateState = nativeStatus;
    }
    _safeNotify();

    // 3. Single best-effort postReceipts for codePatch/native state if changed.
    final hbAfter = await _readHeartbeat();
    final currentPatchNow = hbAfter['currentPatch'];
    final nextPatchNow = hbAfter['nextPatch'];
    final heartbeatChanged = currentPatchNow != _lastReportedCurrentPatch ||
        nextPatchNow != _lastReportedNextPatch;
    if (!_disposed &&
        (_unsentCodePatchState != null ||
            _unsentNativeUpdateState != null ||
            heartbeatChanged)) {
      try {
        final accepted = await syncClient.postReceipts(
          reports: const <Map<String, dynamic>>[],
          codePatchState: _unsentCodePatchState,
          nativeUpdateState: _unsentNativeUpdateState,
          currentPatch: currentPatchNow,
          nextPatch: nextPatchNow,
          channel: channel,
        ).timeout(_stepTimeout(stopwatch, const Duration(seconds: 5)));
        _unsentCodePatchState = null;
        _unsentNativeUpdateState = null;
        _lastReportedCurrentPatch = currentPatchNow;
        _lastReportedNextPatch = nextPatchNow;
        if (accepted.isNotEmpty) {
          await store.removeAckedReceipts(accepted);
        }
      } catch (error) {
        // Keep _unsent* cached so the next sync/postReceipts retries them.
        logger.w('Failed to post patch/native state; will retry', error: error);
      }
    }

    if (_disposed || _paused) return;

    // 4. Content commands (serial; one executed command per round).
    final rawCommands = response['commands'];
    final items = rawCommands is List ? rawCommands : const <Object?>[];
    final handledIds = <String>{};
    var remainingUnprocessed = false;
    for (var i = 0; i < items.length; i++) {
      if (_disposed || _paused || _roundBudgetExceeded(stopwatch)) {
        remainingUnprocessed = i < items.length;
        break;
      }
      final executed = await _processCommandItem(items[i], channel, handledIds);
      await _flushOutbox(channel);
      if (executed) {
        remainingUnprocessed = i + 1 < items.length;
        break;
      }
    }
    if (remainingUnprocessed && !_paused && !_disposed) {
      _dirtyAgain = true;
    }

    // 5. Stale in-flight marker recovery when server did not offer it.
    if (!_disposed) {
      await _recoverUnofferedInFlight(channel, handledIds);
      await _flushOutbox(channel);
    }

    // 6. Optional legacy manifest fallback (off by default; see doc comment).
    if (enableLegacyManifestPoll &&
        items.isEmpty &&
        !_paused &&
        !_disposed &&
        !controller.isBusy &&
        channel != ReleaseChannel.dev) {
      await _maybeLegacyManifestPoll();
    }
  }

  Future<void> _recoverUnofferedInFlight(
    ReleaseChannel channel,
    Set<String> handledIds,
  ) async {
    try {
      final snap = await store.read();
      final inId = snap.inFlightCommandId;
      if (inId == null || handledIds.contains(inId)) return;
      final entry = snap.processed[inId];
      if (entry == null) {
        await store.clearInFlightCommand();
        return;
      }
      if (entry.state != 'inFlight') return;
      final rawRollout = entry.receipt?['rolloutId'];
      final rolloutId = rawRollout is String ? rawRollout : null;
      final receipt = _buildReceipt(
        commandId: inId,
        rolloutId: rolloutId,
        state: 'canceled',
        terminal: true,
        attempt: _nextAttempt(inId, snap),
        stateSeq: _nextStateSeq(inId, snap),
        errorCode: 'interrupted_superseded',
      );
      await store.completeCommand(
        commandId: inId,
        channel: channel.id,
        seq: snap.lastSeqByChannel[channel.id] ?? 0,
        state: 'canceled',
        terminalReceipt: receipt,
      );
    } catch (error) {
      logger.w('Failed to recover stale in-flight command', error: error);
    }
  }

  Future<void> _maybeLegacyManifestPoll() async {
    final nowValue = _now();
    final last = _lastLegacyManifestCheckAt;
    final minSeconds =
        max(_legacyFallbackInterval.inSeconds, _nextPollAfterSec ?? 0);
    final minInterval = Duration(seconds: minSeconds);
    if (last != null && nowValue.difference(last) < minInterval) return;
    _lastLegacyManifestCheckAt = nowValue;
    try {
      final fallback = manualPollFallback;
      if (fallback != null) {
        await fallback();
      } else if (!engine.hasStaged) {
        await engine.check(force: false);
      }
    } catch (error) {
      logger.w('Legacy manifest fallback poll failed', error: error);
    }
  }

  /// Returns `true` if the commands loop should stop after this item.
  Future<bool> _processCommandItem(
    Object? item,
    ReleaseChannel channel,
    Set<String> handledIds,
  ) async {
    try {
      final SignedCommandEnvelope? envelope;
      if (item is! Map && item is! String) {
        logger.w('Skipping non-envelope command entry from sync');
        return false;
      }
      try {
        envelope = parseSignedCommandEnvelope(item);
      } catch (error) {
        logger.w('Skipping malformed command envelope from sync', error: error);
        return false;
      }

      final TurnaCommand cmd;
      try {
        cmd = await verifier.verifyCommandEnvelope(envelope);
      } catch (error) {
        // Unverified commandId cannot be trusted for attributed receipts.
        logger.w('Command signature/payload verification failed', error: error);
        return false;
      }

      handledIds.add(cmd.commandId);
      final snap = await store.read();
      final existing = snap.processed[cmd.commandId];
      if (existing != null && existing.isTerminal) {
        final cachedReceipt = existing.receipt;
        if (cachedReceipt != null) {
          await store.enqueueReceipt(Map<String, dynamic>.from(cachedReceipt));
        }
        return false;
      }

      final expectedChannelId = channelConfig.loadChannel().id;
      final reasons = validateCommandForDevice(
        cmd,
        expectedChannelId: expectedChannelId,
        currentRuntimeSchema: _runtimeSchema(),
        currentBuildNumber: _safeCurrentBuildNumber(),
        deviceCapabilities: _capabilities(),
        now: _now(),
        clockSkew: _legacySkew,
      );
      if (reasons.isNotEmpty) {
        final state = _precheckFailureState(reasons);
        await store.completeCommand(
          commandId: cmd.commandId,
          channel: cmd.channelId,
          seq: cmd.seq,
          state: state,
          terminalReceipt: _buildReceipt(
            commandId: cmd.commandId,
            rolloutId: cmd.rolloutId,
            state: state,
            terminal: true,
            attempt: _nextAttempt(cmd.commandId, snap),
            stateSeq: _nextStateSeq(cmd.commandId, snap),
            errorCode: reasons.first,
          ),
        );
        return false;
      }

      final lastSeq = snap.lastSeqByChannel[cmd.channelId] ?? 0;
      if (cmd.seq < lastSeq && cmd.commandId != snap.inFlightCommandId) {
        await store.completeCommand(
          commandId: cmd.commandId,
          channel: cmd.channelId,
          seq: cmd.seq,
          state: 'rejected',
          terminalReceipt: _buildReceipt(
            commandId: cmd.commandId,
            rolloutId: cmd.rolloutId,
            state: 'rejected',
            terminal: true,
            attempt: _nextAttempt(cmd.commandId, snap),
            stateSeq: _nextStateSeq(cmd.commandId, snap),
            errorCode: 'rejected_replay',
          ),
        );
        return false;
      }

      if (_locallyCanceledTargetIds.contains(cmd.commandId)) {
        await store.completeCommand(
          commandId: cmd.commandId,
          channel: cmd.channelId,
          seq: cmd.seq,
          state: 'canceled',
          terminalReceipt: _buildReceipt(
            commandId: cmd.commandId,
            rolloutId: cmd.rolloutId,
            state: 'canceled',
            terminal: true,
            attempt: _nextAttempt(cmd.commandId, snap),
            stateSeq: _nextStateSeq(cmd.commandId, snap),
            errorCode: 'canceled',
          ),
        );
        return false;
      }

      if (cmd.action == CommandAction.cancelPending) {
        await _executeCancel(cmd, snap);
        return true;
      }
      await _executeApply(cmd, snap);
      return true;
    } catch (error, stackTrace) {
      logger.w(
        'Unexpected error processing signed command',
        error: error,
        stackTrace: stackTrace,
      );
      return false;
    }
  }

  String _precheckFailureState(List<String> reasons) {
    final hasIncompatible = reasons.any(
      (r) => r == 'min_build' || r == 'min_runtime_schema' || r == 'requires',
    );
    if (hasIncompatible) return 'incompatible';
    final hasExpired = reasons.any(
      (r) => r.contains('expired') || r.contains('not_yet_valid'),
    );
    if (hasExpired) return 'expired';
    return 'rejected';
  }

  Future<void> _executeCancel(
      TurnaCommand cmd, CommandDeliverySnapshot snap) async {
    final targetId = cmd.targetCommandId;
    if (targetId == null) {
      await store.completeCommand(
        commandId: cmd.commandId,
        channel: cmd.channelId,
        seq: cmd.seq,
        state: 'rejected',
        terminalReceipt: _buildReceipt(
          commandId: cmd.commandId,
          rolloutId: cmd.rolloutId,
          state: 'rejected',
          terminal: true,
          attempt: _nextAttempt(cmd.commandId, snap),
          stateSeq: _nextStateSeq(cmd.commandId, snap),
          errorCode: 'invalid_target',
        ),
      );
      return;
    }

    final targetEntry = snap.processed[targetId];
    if (targetEntry != null && targetEntry.state == 'applied') {
      await store.completeCommand(
        commandId: cmd.commandId,
        channel: cmd.channelId,
        seq: cmd.seq,
        state: 'applied',
        terminalReceipt: _buildReceipt(
          commandId: cmd.commandId,
          rolloutId: cmd.rolloutId,
          state: 'applied',
          terminal: true,
          progress: 100,
          attempt: _nextAttempt(cmd.commandId, snap),
          stateSeq: _nextStateSeq(cmd.commandId, snap),
          errorCode: 'already_applied',
          errorMessage: 'already_applied',
        ),
      );
      return;
    }

    _locallyCanceledTargetIds.add(targetId);
    final targetRolloutRaw = targetEntry?.receipt?['rolloutId'];
    final targetRollout = targetRolloutRaw is String ? targetRolloutRaw : null;
    await store.completeCommand(
      commandId: targetId,
      channel: cmd.channelId,
      seq: cmd.seq,
      state: 'canceled',
      terminalReceipt: _buildReceipt(
        commandId: targetId,
        rolloutId: targetRollout,
        state: 'canceled',
        terminal: true,
        attempt: _nextAttempt(targetId, snap),
        stateSeq: _nextStateSeq(targetId, snap),
        errorCode: 'canceledByCommand',
      ),
    );
    _targetReleaseByCommand.remove(targetId);

    await store.completeCommand(
      commandId: cmd.commandId,
      channel: cmd.channelId,
      seq: cmd.seq,
      state: 'applied',
      terminalReceipt: _buildReceipt(
        commandId: cmd.commandId,
        rolloutId: cmd.rolloutId,
        state: 'applied',
        terminal: true,
        progress: 100,
        attempt: _nextAttempt(cmd.commandId, snap),
        stateSeq: _nextStateSeq(cmd.commandId, snap),
      ),
    );
  }

  Future<void> _executeApply(
    TurnaCommand cmd,
    CommandDeliverySnapshot snap,
  ) async {
    final releaseId = cmd.releaseId;
    final manifestSha = cmd.manifestSha256;
    if (releaseId == null || manifestSha == null) {
      await _complete(cmd, snap,
          state: 'rejected', errorCode: 'invalid_target');
      return;
    }

    _targetReleaseByCommand[cmd.commandId] = releaseId;
    final attempt = _nextAttempt(cmd.commandId, snap);
    final activeBefore = _currentActiveReleaseId();

    await store.beginCommand(
      commandId: cmd.commandId,
      channel: cmd.channelId,
      seq: cmd.seq,
      payloadSha256: manifestSha,
      initialReceipt: _buildReceipt(
        commandId: cmd.commandId,
        rolloutId: cmd.rolloutId,
        state: 'downloading',
        terminal: false,
        progress: 0,
        attempt: attempt,
        stateSeq: _nextStateSeq(cmd.commandId, snap),
        manifestSha256: manifestSha,
        fromReleaseId: activeBefore,
        toReleaseId: releaseId,
      ),
    );

    if (_currentActiveReleaseId() == releaseId) {
      await _complete(
        cmd,
        snap,
        attempt: attempt,
        state: 'applied',
        progress: 100,
        fromReleaseId: activeBefore ?? _currentActiveReleaseId(),
        toReleaseId: releaseId,
      );
      return;
    }

    if (_locallyCanceledTargetIds.contains(cmd.commandId)) {
      await _complete(
        cmd,
        snap,
        attempt: attempt,
        state: 'canceled',
        errorCode: 'canceled',
      );
      return;
    }

    if (controller.isBusy) {
      await _emitDeferredBusy(cmd, snap, attempt);
      return;
    }

    final UpdateCheckResult check;
    try {
      check = await engine.checkTarget(
        releaseId: releaseId,
        manifestSha256: manifestSha,
        channel: cmd.channel,
      );
    } catch (error) {
      final message = error is UpdateEngineException
          ? error.message
          : 'manifest check failed';
      await _complete(
        cmd,
        snap,
        attempt: attempt,
        state: 'failed',
        errorCode: 'manifest_rejected',
        errorMessage: message,
      );
      return;
    }

    switch (check.outcome) {
      case UpdateCheckOutcome.upToDate:
        final activeNow = _currentActiveReleaseId();
        if (activeNow == releaseId) {
          await _complete(
            cmd,
            snap,
            attempt: attempt,
            state: 'applied',
            progress: 100,
            fromReleaseId: activeNow,
            toReleaseId: releaseId,
          );
        } else {
          await _complete(
            cmd,
            snap,
            attempt: attempt,
            state: 'rejected',
            errorCode: 'release_not_newer',
          );
        }
        return;
      case UpdateCheckOutcome.incompatible:
        await _complete(
          cmd,
          snap,
          attempt: attempt,
          state: 'incompatible',
          errorCode: 'incompatible_release',
          errorMessage: check.message,
        );
        return;
      case UpdateCheckOutcome.notConfigured:
        await _complete(
          cmd,
          snap,
          attempt: attempt,
          state: 'rejected',
          errorCode: 'not_configured',
          errorMessage: check.message,
        );
        return;
      case UpdateCheckOutcome.deferred:
        await _emitDeferredBusy(cmd, snap, attempt);
        return;
      case UpdateCheckOutcome.available:
        break;
    }

    if (controller.isBusy) {
      await _emitDeferredBusy(cmd, snap, attempt);
      return;
    }

    final progressWatch = Stopwatch()..start();
    var lastProgressMs = -2000;
    var lastSentPercent = -5;
    try {
      await engine.downloadAndStage(
        shouldCancel: () => _locallyCanceledTargetIds.contains(cmd.commandId),
        onProgress: (received, total) {
          final percent =
              total > 0 ? ((received * 100) ~/ total).clamp(0, 100) : 0;
          final nowMs = progressWatch.elapsedMilliseconds;
          if (nowMs - lastProgressMs >= 2000 &&
              percent >= lastSentPercent + 5) {
            lastProgressMs = nowMs;
            lastSentPercent = percent;
            final progressReceipt = _buildReceipt(
              commandId: cmd.commandId,
              rolloutId: cmd.rolloutId,
              state: 'downloading',
              terminal: false,
              progress: percent,
              attempt: attempt,
              stateSeq: _nextStateSeq(cmd.commandId, snap),
              manifestSha256: manifestSha,
              fromReleaseId: activeBefore,
              toReleaseId: releaseId,
            );
            unawaited(
              store.enqueueReceipt(progressReceipt).then<void>(
                (_) {},
                onError: (Object _) {
                  // Progress receipts are best-effort; terminal state persists.
                },
              ),
            );
          }
        },
      );
    } on UpdateCancelledException {
      await _complete(
        cmd,
        snap,
        attempt: attempt,
        state: 'canceled',
        errorCode: 'canceled',
      );
      return;
    } catch (error) {
      final message = error is UpdateEngineException
          ? error.message
          : 'download or stage failed';
      await _complete(
        cmd,
        snap,
        attempt: attempt,
        state: 'failed',
        errorCode: 'download_or_stage_failed',
        errorMessage: message,
      );
      return;
    }

    try {
      await store.enqueueReceipt(
        _buildReceipt(
          commandId: cmd.commandId,
          rolloutId: cmd.rolloutId,
          state: 'staged',
          terminal: false,
          progress: 100,
          attempt: attempt,
          stateSeq: _nextStateSeq(cmd.commandId, snap),
          manifestSha256: manifestSha,
          fromReleaseId: activeBefore,
          toReleaseId: releaseId,
        ),
      );
    } catch (error) {
      logger.w('Failed to enqueue staged progress receipt', error: error);
    }

    if (_locallyCanceledTargetIds.contains(cmd.commandId)) {
      await _complete(
        cmd,
        snap,
        attempt: attempt,
        state: 'canceled',
        errorCode: 'canceled',
      );
      return;
    }

    if (controller.isBusy) {
      await _emitDeferredBusy(cmd, snap, attempt);
      return;
    }

    final fromReleaseId = _currentActiveReleaseId();
    final ApplyStagedFn applyFn =
        applyStagedOverride ?? controller.applyStagedWithRefresh;
    final UpdateApplyRefreshResult result;
    try {
      result = await applyFn(updateChannelMeta: false, background: true);
    } on UpdateApplyRefreshException catch (error) {
      await _complete(
        cmd,
        snap,
        attempt: attempt,
        state: error.rolledBack ? 'rolled_back' : 'failed',
        errorCode:
            error.rolledBack ? 'rolled_back_after_error' : 'apply_failed',
        errorMessage: error.message,
      );
      return;
    } on StateError {
      await _emitDeferredBusy(cmd, snap, attempt);
      return;
    } catch (error) {
      final message =
          error is UpdateEngineException ? error.message : 'apply failed';
      await _complete(
        cmd,
        snap,
        attempt: attempt,
        state: 'failed',
        errorCode: 'apply_failed',
        errorMessage: message,
      );
      return;
    }

    if (result.applied) {
      await _complete(
        cmd,
        snap,
        attempt: attempt,
        state: 'applied',
        progress: 100,
        fromReleaseId: fromReleaseId,
        toReleaseId: result.release?.releaseId ?? releaseId,
      );
      return;
    }
    if (result.deferred) {
      await _emitDeferredBusy(cmd, snap, attempt);
      return;
    }
    await _complete(
      cmd,
      snap,
      attempt: attempt,
      state: 'failed',
      errorCode: 'nothing_staged',
      errorMessage: result.message,
    );
  }

  Future<void> _emitDeferredBusy(
    TurnaCommand cmd,
    CommandDeliverySnapshot snap,
    int attempt,
  ) async {
    final receipt = _buildReceipt(
      commandId: cmd.commandId,
      rolloutId: cmd.rolloutId,
      state: 'deferred_busy',
      terminal: false,
      attempt: attempt,
      stateSeq: _nextStateSeq(cmd.commandId, snap),
      manifestSha256: cmd.manifestSha256,
      toReleaseId: cmd.releaseId,
    );
    await store.enqueueReceipt(receipt);
  }

  Future<void> _complete(
    TurnaCommand cmd,
    CommandDeliverySnapshot snap, {
    required String state,
    int? attempt,
    int? progress,
    String? errorCode,
    String? errorMessage,
    int? fromReleaseId,
    int? toReleaseId,
  }) async {
    final receipt = _buildReceipt(
      commandId: cmd.commandId,
      rolloutId: cmd.rolloutId,
      state: state,
      terminal: true,
      attempt: attempt ?? _nextAttempt(cmd.commandId, snap),
      stateSeq: _nextStateSeq(cmd.commandId, snap),
      progress: progress,
      errorCode: errorCode,
      errorMessage: errorMessage,
      fromReleaseId: fromReleaseId,
      toReleaseId: toReleaseId ?? (state == 'applied' ? cmd.releaseId : null),
      manifestSha256: cmd.manifestSha256,
    );
    await store.completeCommand(
      commandId: cmd.commandId,
      channel: cmd.channelId,
      seq: cmd.seq,
      state: state,
      terminalReceipt: receipt,
    );
  }

  Future<void> _flushOutbox(ReleaseChannel channel) async {
    try {
      final snap = await store.read();
      if (snap.outboxReceipts.isEmpty) return;
      final batch = snap.outboxReceipts.take(50).toList(growable: false);
      final accepted = await syncClient.postReceipts(
        reports: batch,
        channel: channel,
      );
      if (accepted.isNotEmpty) {
        await store.removeAckedReceipts(accepted);
      }
    } catch (error) {
      // Leave outbox persisted for the next sync or receipt retry.
      logger.w('Receipt flush deferred; keeping local outbox', error: error);
    }
  }

  Map<String, dynamic> _buildSyncBody(
    CommandDeliverySnapshot snap,
    ReleaseChannel channel,
    Map<String, int?> heartbeat,
  ) {
    final capabilities = _capabilities().toList()..sort();
    final buildNumber = _safeCurrentBuildNumber();
    final sdkInt = _safeInt(() => sdkIntProvider?.call());
    final platform = platformProvider?.call() ?? _defaultPlatform();
    final releaseVersion = releaseVersionProvider?.call() ?? '';
    final appVersion = appVersionProvider?.call() ?? '';
    final activeReleaseId = _currentActiveReleaseId();
    final currentPatch = heartbeat['currentPatch'] ?? _lastCurrentPatch;
    final nextPatch = heartbeat['nextPatch'] ?? _lastNextPatch;
    final tags = tagsProvider?.call() ?? const <String, String>{};
    final bundled = bundledCoursesProvider?.call() ?? const <String, String>{};

    return <String, dynamic>{
      'appVersion': appVersion,
      if (buildNumber != null) 'buildNumber': buildNumber.toString(),
      if (platform.isNotEmpty) 'platform': platform,
      'releaseVersion': releaseVersion,
      'runtimeSchema': _runtimeSchema(),
      'capabilities': capabilities,
      if (sdkInt != null) 'sdkInt': sdkInt,
      'channel': channel.id,
      if (activeReleaseId != null) 'activeReleaseId': activeReleaseId,
      'bundledCourses': Map<String, String>.from(bundled),
      if (tags.isNotEmpty) 'tags': Map<String, String>.from(tags),
      'commandStates': <String, String>{
        for (final entry in snap.processed.entries)
          entry.key: entry.value.state,
      },
      'receipts': snap.outboxReceipts.take(50).toList(growable: false),
      if (currentPatch != null) 'currentPatch': currentPatch,
      if (nextPatch != null) 'nextPatch': nextPatch,
      if (_unsentCodePatchState != null)
        'codePatchState': _unsentCodePatchState,
      if (_unsentNativeUpdateState != null)
        'nativeUpdateState': _unsentNativeUpdateState,
    };
  }

  Future<Map<String, int?>> _readHeartbeat() async {
    final provider = patchHeartbeatProvider;
    if (provider == null) {
      return <String, int?>{
        if (_lastCurrentPatch != null) 'currentPatch': _lastCurrentPatch,
        if (_lastNextPatch != null) 'nextPatch': _lastNextPatch,
      };
    }
    try {
      final result = await provider().timeout(const Duration(seconds: 3));
      final rawCurrent = result['currentPatch'];
      final rawNext = result['nextPatch'];
      if (rawCurrent != null) _lastCurrentPatch = rawCurrent;
      if (rawNext != null) _lastNextPatch = rawNext;
    } catch (error) {
      logger.w('Failed to read patch heartbeat', error: error);
    }
    return <String, int?>{
      'currentPatch': _lastCurrentPatch,
      'nextPatch': _lastNextPatch,
    };
  }

  int _nextAttempt(String commandId, CommandDeliverySnapshot snap) {
    var base = _attemptByCommand[commandId] ?? 0;
    if (!_attemptByCommand.containsKey(commandId)) {
      for (final r in snap.outboxReceipts) {
        if (r['commandId'] == commandId && r['attempt'] is int) {
          final a = r['attempt'] as int;
          if (a > base) base = a;
        }
      }
      final cachedAttempt = snap.processed[commandId]?.receipt?['attempt'];
      if (cachedAttempt is int && cachedAttempt > base) base = cachedAttempt;
    }
    final next = base + 1;
    _attemptByCommand[commandId] = next;
    return next;
  }

  int _nextStateSeq(String commandId, CommandDeliverySnapshot snap) {
    final existing = _stateSeqByCommand[commandId];
    var base = existing ?? 0;
    if (existing == null) {
      for (final r in snap.outboxReceipts) {
        if (r['commandId'] == commandId && r['stateSeq'] is int) {
          final s = r['stateSeq'] as int;
          if (s > base) base = s;
        }
      }
      final cachedSeq = snap.processed[commandId]?.receipt?['stateSeq'];
      if (cachedSeq is int && cachedSeq > base) base = cachedSeq;
    }
    final next = base + 1;
    _stateSeqByCommand[commandId] = next;
    return next;
  }

  Map<String, dynamic> _buildReceipt({
    required String commandId,
    required String? rolloutId,
    required String state,
    required bool terminal,
    required int attempt,
    required int stateSeq,
    int? progress,
    String? errorCode,
    String? errorMessage,
    int? fromReleaseId,
    int? toReleaseId,
    String? manifestSha256,
  }) {
    return <String, dynamic>{
      'receiptId': _newReceiptId(),
      'commandId': commandId,
      if (rolloutId != null) 'rolloutId': rolloutId,
      'state': state,
      'terminal': terminal,
      'attempt': attempt,
      'stateSeq': stateSeq,
      if (progress != null) 'progress': progress.clamp(0, 100),
      if (errorCode != null) 'errorCode': _sanitizeErrorCode(errorCode),
      if (errorMessage != null) 'errorMessage': _sanitizeMessage(errorMessage),
      if (fromReleaseId != null) 'fromReleaseId': fromReleaseId,
      if (toReleaseId != null) 'toReleaseId': toReleaseId,
      if (manifestSha256 != null) 'manifestSha256': manifestSha256,
      'reportedAt': _now().toUtc().toIso8601String(),
    };
  }

  String _newReceiptId() {
    final bytes = List<int>.generate(16, (_) => _random.nextInt(256));
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    final hex = bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();
    return '${hex.substring(0, 8)}-${hex.substring(8, 12)}-'
        '${hex.substring(12, 16)}-${hex.substring(16, 20)}-'
        '${hex.substring(20, 32)}';
  }

  String _sanitizeErrorCode(String raw) {
    final cleaned = raw.replaceAll(RegExp(r'[^A-Za-z0-9_.-]'), '_');
    final nonEmpty = cleaned.isEmpty ? 'error' : cleaned;
    return nonEmpty.length <= 64 ? nonEmpty : nonEmpty.substring(0, 64);
  }

  String _sanitizeMessage(String raw) {
    final withoutControl = raw.replaceAll(RegExp(r'[\x00-\x1F\x7F]'), ' ');
    final tokens = withoutControl
        .split(RegExp(r'\s+'))
        .map((token) {
          if (token.isEmpty) return '';
          final isPath = token.startsWith('/') ||
              token.startsWith('file:') ||
              token.contains(':\\') ||
              RegExp(r'^[A-Za-z]:/').hasMatch(token) ||
              token.contains('/storage/') ||
              token.contains('/data/') ||
              token.contains('/var/');
          return isPath ? '[path]' : token;
        })
        .where((t) => t.isNotEmpty)
        .join(' ');
    return tokens.length <= 300 ? tokens : tokens.substring(0, 300);
  }

  int? _currentActiveReleaseId() =>
      activeReleaseIdOverride?.call() ?? controller.activeRelease?.releaseId;

  int _runtimeSchema() =>
      runtimeSchemaProvider?.call() ?? UpdateCapabilities.shell.runtimeSchema;

  Set<String> _capabilities() =>
      capabilitiesProvider?.call() ?? UpdateCapabilities.shell.capabilities;

  int? _safeCurrentBuildNumber() => _safeInt(currentBuildNumber);

  int? _safeInt(int? Function()? fn) {
    if (fn == null) return null;
    try {
      return fn();
    } catch (error) {
      logger.w('Device integer provider failed', error: error);
      return null;
    }
  }

  static String _defaultPlatform() => defaultTargetPlatform.name.toLowerCase();

  static Map<String, dynamic>? _asStringMap(Object? value) {
    if (value is! Map) return null;
    final result = <String, dynamic>{};
    for (final entry in value.entries) {
      final key = entry.key;
      if (key is! String) return null;
      result[key] = entry.value;
    }
    return result;
  }
}
