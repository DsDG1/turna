import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:path/path.dart' as p;
import 'package:turna/service/remote_update/code_patch_client.dart';

/// Result of evaluating a `codePatch` directive against the local Shorebird
/// patch state.
class CodePatchSyncOutcome {
  const CodePatchSyncOutcome({
    required this.state,
    required this.currentPatch,
    required this.nextPatch,
    this.rolloutId,
    this.errorCode,
  });

  /// One of `applied`, `failed`, `restart_required`, `rolled_back`,
  /// `up_to_date`, `downloading`, or `null` when there is nothing to report.
  final String? state;

  final int? currentPatch;
  final int? nextPatch;
  final String? rolloutId;
  final String? errorCode;

  /// Payload for `codePatchState` in sync/receipt bodies, or `null` when no
  /// directive rollout state should be attached.
  Map<String, dynamic>? toPatchState() {
    final r = rolloutId;
    final s = state;
    if (r == null || s == null) return null;
    return <String, dynamic>{
      'rolloutId': r,
      'state': s,
      if (errorCode != null) 'errorCode': errorCode,
    };
  }
}

class _CodePatchState {
  _CodePatchState({
    List<String>? knownTracks,
    this.activeRolloutId,
    this.assignedTrack,
    this.targetPatchNumber,
    this.lastReportedState,
    this.lastAttemptAt,
    Map<String, int>? patchByTrack,
  })  : knownTracks = _normalizeTracks(knownTracks ?? const <String>['stable']),
        patchByTrack = patchByTrack ?? <String, int>{};

  List<String> knownTracks;
  String? activeRolloutId;
  String? assignedTrack;
  int? targetPatchNumber;
  String? lastReportedState;
  String? lastAttemptAt;

  /// Last non-null patch number observed for a track (used to recognize a
  /// track that had a patch which later got rolled back to base).
  Map<String, int> patchByTrack;

  static List<String> _normalizeTracks(List<String> raw) {
    final out = <String>['stable'];
    for (final t in raw) {
      if (t.isNotEmpty && t != 'stable' && !out.contains(t)) {
        out.add(t);
      }
    }
    return out;
  }

  Map<String, dynamic> toJson() => <String, dynamic>{
        'knownTracks': List<String>.from(knownTracks),
        'activeRolloutId': activeRolloutId,
        'assignedTrack': assignedTrack,
        'targetPatchNumber': targetPatchNumber,
        'lastReportedState': lastReportedState,
        'lastAttemptAt': lastAttemptAt,
        'patchByTrack': patchByTrack,
      };

  static _CodePatchState fromJson(Object? raw) {
    if (raw is! Map) return _CodePatchState();
    final map = <String, dynamic>{};
    for (final entry in raw.entries) {
      if (entry.key is String) map[entry.key as String] = entry.value;
    }
    final tracksRaw = map['knownTracks'];
    final tracks = <String>[];
    if (tracksRaw is List) {
      for (final item in tracksRaw) {
        if (item is String) tracks.add(item);
      }
    }
    final patchMapRaw = map['patchByTrack'];
    final patchMap = <String, int>{};
    if (patchMapRaw is Map) {
      for (final entry in patchMapRaw.entries) {
        final key = entry.key;
        final value = entry.value;
        if (key is String && value is int) patchMap[key] = value;
      }
    }
    String? str(Object? v) => v is String && v.isNotEmpty ? v : null;
    final targetRaw = map['targetPatchNumber'];
    return _CodePatchState(
      knownTracks: tracks,
      activeRolloutId: str(map['activeRolloutId']),
      assignedTrack: str(map['assignedTrack']),
      targetPatchNumber: targetRaw is int ? targetRaw : null,
      lastReportedState: str(map['lastReportedState']),
      lastAttemptAt: str(map['lastAttemptAt']),
      patchByTrack: patchMap,
    );
  }
}

/// Coordinates Shorebird code patch checks/downloads for rollout directives.
///
/// Pure Dart (depends only on `CodePatchClient`) and serialized through an
/// in-process future-chain mutex so overlapping sync calls cannot race on
/// Shorebird FFI calls or `code_patch_state.json`.
class CodePatchCoordinator {
  CodePatchCoordinator({
    required CodePatchClient client,
    required Future<Directory> Function() directoryProvider,
    DateTime Function()? now,
    Duration minCheckInterval = const Duration(minutes: 5),
    int maxKnownTracks = 16,
  })  : _client = client,
        _directoryProvider = directoryProvider,
        _now = now ?? DateTime.now,
        _minCheckInterval = minCheckInterval,
        _maxKnownTracks = maxKnownTracks < 1 ? 1 : maxKnownTracks;

  final CodePatchClient _client;
  final Future<Directory> Function() _directoryProvider;
  final DateTime Function() _now;
  final Duration _minCheckInterval;
  final int _maxKnownTracks;

  static final RegExp _trackPattern = RegExp(r'^[A-Za-z0-9_.-]{1,128}$');
  static final RegExp _unsafeErrorChars = RegExp(r'[^A-Za-z0-9_.-]');

  Future<void> _mutex = Future<void>.value();
  bool _firstRunInProcess = true;

  Future<T> _serialized<T>(Future<T> Function() action) {
    final completer = Completer<T>();
    _mutex = _mutex.then((_) async {
      try {
        completer.complete(await action());
      } on Object catch (e, st) {
        completer.completeError(e, st);
      }
    });
    return completer.future;
  }

  Future<File> _stateFile() async {
    final dir = await _directoryProvider();
    return File(p.join(dir.path, 'code_patch_state.json'));
  }

  Future<_CodePatchState> _loadState() async {
    try {
      final file = await _stateFile();
      if (!await file.exists()) return _CodePatchState();
      final raw = jsonDecode(await file.readAsString());
      return _CodePatchState.fromJson(raw);
    } on FileSystemException {
      // Missing/unreadable state resets to defaults; tracks are re-learned.
      return _CodePatchState();
    } on FormatException {
      // Corrupt JSON is tolerated by starting from defaults.
      return _CodePatchState();
    }
  }

  Future<void> _saveState(_CodePatchState state) async {
    final file = await _stateFile();
    final parent = file.parent;
    if (!await parent.exists()) {
      await parent.create(recursive: true);
    }
    final tmp = File('${file.path}.tmp');
    await tmp.writeAsString(jsonEncode(state.toJson()), flush: true);
    try {
      await tmp.rename(file.path);
    } on FileSystemException {
      await file.writeAsString(jsonEncode(state.toJson()), flush: true);
      if (await tmp.exists()) await tmp.delete();
    }
  }

  static String _sanitizeErrorCode(String? raw, String fallback) {
    if (raw == null || raw.isEmpty) return fallback;
    final cleaned = raw.replaceAll(_unsafeErrorChars, '_');
    if (cleaned.isEmpty) return fallback;
    return cleaned.length <= 64 ? cleaned : cleaned.substring(0, 64);
  }

  Future<({int? current, int? next, bool readFailed})> _readPatches() async {
    int? current;
    int? next;
    var failed = false;
    try {
      current = await _client.readCurrentPatch();
    } on CodePatchException {
      failed = true;
    } on Object {
      failed = true;
    }
    try {
      next = await _client.readNextPatch();
    } on CodePatchException {
      failed = true;
    } on Object {
      failed = true;
    }
    return (current: current, next: next, readFailed: failed);
  }

  void _recordObservedPatches(
    _CodePatchState state,
    int? current,
    int? next,
  ) {
    if (state.assignedTrack != null) {
      final t = state.assignedTrack!;
      if (next != null) {
        state.patchByTrack[t] = next;
      } else if (current != null) {
        state.patchByTrack[t] = current;
      }
    }
  }

  void _trimKnownTracks(_CodePatchState state, String? protectTrack) {
    while (state.knownTracks.length > _maxKnownTracks) {
      final idx = state.knownTracks.indexWhere(
        (t) => t != 'stable' && t != protectTrack,
      );
      if (idx < 0) break;
      state.knownTracks.removeAt(idx);
    }
  }

  /// Evaluates [codePatchDirective] and returns the local patch outcome.
  Future<CodePatchSyncOutcome> syncDirective(
    Map<String, dynamic>? codePatchDirective, {
    bool force = false,
  }) =>
      _serialized(() => _syncDirective(codePatchDirective, force: force));

  Future<CodePatchSyncOutcome> _syncDirective(
    Map<String, dynamic>? directive, {
    required bool force,
  }) async {
    // 1. Unavailable updater (non-Shorebird build, web, OHOS): local info only.
    if (!_client.isAvailable) {
      final r = await _readPatches();
      return CodePatchSyncOutcome(
        state: null,
        currentPatch: r.current,
        nextPatch: r.next,
      );
    }

    // 2. Persisted state (missing/corrupt tolerated by _loadState).
    final state = await _loadState();
    final nowUtc = _now().toUtc();

    // Parse directive fields without invoking Shorebird on unsafe tracks.
    final rolloutRaw = directive?['rolloutId'];
    final directiveRolloutId =
        rolloutRaw is String && rolloutRaw.isNotEmpty ? rolloutRaw : null;
    final rawTrack = directive?['track'];
    String? track = directive == null ? null : 'stable';
    var invalidTrack = false;
    if (rawTrack != null) {
      if (rawTrack is String && _trackPattern.hasMatch(rawTrack)) {
        track = rawTrack;
      } else {
        track = null;
        invalidTrack = true;
      }
    }
    final targetRaw = directive?['targetPatchNumber'];
    final directiveTarget = targetRaw is int ? targetRaw : null;
    final outcomeRolloutId = directive == null
        ? null
        : (directiveRolloutId ?? state.activeRolloutId);

    // Initial local patch read (also covers read failures gracefully).
    var r = await _readPatches();
    var current = r.current;
    var next = r.next;

    if (directive != null && invalidTrack) {
      if (directiveRolloutId != null) {
        state.lastReportedState = 'failed';
      }
      try {
        await _saveState(state);
      } on FileSystemException {
        // Persistence failure must not crash the sync cycle.
      }
      return CodePatchSyncOutcome(
        state: directiveRolloutId != null ? 'failed' : null,
        currentPatch: current,
        nextPatch: next,
        rolloutId: directiveRolloutId != null ? outcomeRolloutId : null,
        errorCode: directiveRolloutId != null ? 'invalidTrack' : null,
      );
    }

    // 5. Track bookkeeping (LRU, always keeps 'stable').
    final previouslyKnown = List<String>.from(state.knownTracks);
    var tracksDirty = false;
    if (track != null && !state.knownTracks.contains(track)) {
      state.knownTracks.add(track);
      tracksDirty = true;
    }
    _trimKnownTracks(state, track);
    final trackChanged = directive != null && state.assignedTrack != track;
    final rolloutChanged = directiveRolloutId != null &&
        state.activeRolloutId != directiveRolloutId;
    final trackWasNew = track != null && !previouslyKnown.contains(track);

    if (trackChanged) {
      state.assignedTrack = track;
      state.targetPatchNumber = directiveTarget;
      state.lastReportedState = null;
      tracksDirty = true;
    } else if (directiveTarget != null &&
        directiveTarget != state.targetPatchNumber) {
      state.targetPatchNumber = directiveTarget;
      tracksDirty = true;
    }
    if (directiveRolloutId != null) {
      state.activeRolloutId = directiveRolloutId;
    }
    if (rolloutChanged) {
      tracksDirty = true;
    }
    if (tracksDirty) {
      try {
        await _saveState(state);
      } on FileSystemException {
        // Continue with in-memory state if disk write fails.
      }
    }

    // 6. Network check cadence.
    final lastAttemptRaw = state.lastAttemptAt;
    final lastAttempt =
        lastAttemptRaw != null ? DateTime.tryParse(lastAttemptRaw) : null;
    final intervalElapsed = lastAttempt == null ||
        nowUtc.difference(lastAttempt.toUtc()) >= _minCheckInterval;
    final doCheck = force ||
        _firstRunInProcess ||
        trackChanged ||
        trackWasNew ||
        intervalElapsed;

    if (r.readFailed) {
      if (directive != null) {
        state.lastReportedState = 'failed';
        state.lastAttemptAt = nowUtc.toIso8601String();
        try {
          await _saveState(state);
        } on FileSystemException {
          // Ignore persistence errors on failure reporting.
        }
        return CodePatchSyncOutcome(
          state: 'failed',
          currentPatch: current,
          nextPatch: next,
          rolloutId: outcomeRolloutId,
          errorCode: 'readFailed',
        );
      }
    }

    if (!doCheck) {
      final local = _deriveLocalState(state, current, next, track);
      if (local != null && local != state.lastReportedState) {
        state.lastReportedState = local;
        try {
          await _saveState(state);
        } on FileSystemException {
          // Non-fatal state persistence error.
        }
      }
      return CodePatchSyncOutcome(
        state: local,
        currentPatch: current,
        nextPatch: next,
        rolloutId: outcomeRolloutId,
      );
    }

    _firstRunInProcess = false;
    final previousLastState = state.lastReportedState;
    var otherRestartRequired = false;
    var otherRolledBack = false;

    // 7a. Check non-assigned known tracks so Shorebird uninstalls any
    // rolled-back patches on tracks no longer targeted by a directive.
    // NEVER download/update on non-assigned tracks.
    final otherTracks = <String>[
      for (final t in state.knownTracks)
        if (t != track) t,
    ];
    for (final other in otherTracks) {
      try {
        await _client.checkForUpdate(other);
      } on CodePatchException {
        // Non-assigned tracks are best-effort rollback receivers.
        continue;
      } on Object {
        // Same as above: ignore network/FFI failures on other tracks.
        continue;
      }
      r = await _readPatches();
      current = r.current;
      next = r.next;
      if (next != null && next != current) {
        otherRestartRequired = true;
      } else if (next == null && current != null) {
        otherRolledBack = true;
      }
    }

    if (directive == null || track == null) {
      String? outcomeState;
      if (next != null && next != current) {
        outcomeState = 'restart_required';
      } else if (otherRolledBack || (next == null && current != null)) {
        outcomeState = 'rolled_back';
      } else if (otherRestartRequired) {
        outcomeState = 'restart_required';
      }
      state.lastReportedState = outcomeState;
      state.lastAttemptAt = nowUtc.toIso8601String();
      await _saveQuietly(state);
      return CodePatchSyncOutcome(
        state: outcomeState,
        currentPatch: current,
        nextPatch: next,
      );
    }

    // 7b. Check the directive's assigned track.
    CodePatchCheckResult status;
    try {
      status = await _client.checkForUpdate(track);
    } on CodePatchException {
      state.lastReportedState = 'failed';
      state.lastAttemptAt = nowUtc.toIso8601String();
      await _saveQuietly(state);
      return CodePatchSyncOutcome(
        state: 'failed',
        currentPatch: current,
        nextPatch: next,
        rolloutId: outcomeRolloutId,
        errorCode: 'checkFailed',
      );
    } on Object {
      state.lastReportedState = 'failed';
      state.lastAttemptAt = nowUtc.toIso8601String();
      await _saveQuietly(state);
      return CodePatchSyncOutcome(
        state: 'failed',
        currentPatch: current,
        nextPatch: next,
        rolloutId: outcomeRolloutId,
        errorCode: 'checkFailed',
      );
    }

    // checkForUpdate may have uninstalled a rolled-back current patch.
    r = await _readPatches();
    current = r.current;
    next = r.next;

    String? outcomeState;
    String? errorCode;
    final target = directiveTarget ?? state.targetPatchNumber;

    switch (status) {
      case CodePatchCheckResult.outdated:
        try {
          await _client.update(track);
          r = await _readPatches();
          current = r.current;
          next = r.next;
          if (next != null) state.patchByTrack[track] = next;
          if (next != null && next != current) {
            outcomeState = 'restart_required';
            state.targetPatchNumber ??= next;
          } else if (target != null && current == target) {
            outcomeState = 'applied';
          } else {
            outcomeState = 'up_to_date';
          }
        } on CodePatchException catch (e) {
          if (e.reason == 'noUpdate') {
            r = await _readPatches();
            current = r.current;
            next = r.next;
            if (next != null && next != current) {
              outcomeState = 'restart_required';
            } else if (target != null && current == target) {
              outcomeState = 'applied';
            } else {
              outcomeState = 'up_to_date';
            }
          } else {
            outcomeState = 'failed';
            errorCode = _sanitizeErrorCode(e.reason, 'updateFailed');
          }
        } on Object {
          outcomeState = 'failed';
          errorCode = 'updateFailed';
        }
      case CodePatchCheckResult.restartRequired:
        // NEVER call update() on restartRequired.
        if (next != null) {
          outcomeState = 'restart_required';
          state.patchByTrack[track] = next;
          state.targetPatchNumber ??= next;
        } else {
          outcomeState = 'rolled_back';
        }
      case CodePatchCheckResult.upToDate:
        final priorTrackPatch = state.patchByTrack[track];
        if (target != null && current == target) {
          outcomeState = 'applied';
        } else if (next != null && next != current) {
          outcomeState = 'restart_required';
        } else if (next == null &&
            current == null &&
            target != null &&
            (previousLastState == 'restart_required' ||
                previousLastState == 'rolled_back' ||
                priorTrackPatch == target)) {
          // Previously staged/installed target for this track is gone from
          // disk (rolled back and uninstalled back to the base release).
          outcomeState = 'rolled_back';
        } else if (next == null &&
            current != null &&
            (otherRolledBack || previousLastState == 'rolled_back')) {
          outcomeState = 'rolled_back';
        } else {
          outcomeState = 'up_to_date';
        }
      case CodePatchCheckResult.unavailable:
        state.lastAttemptAt = nowUtc.toIso8601String();
        await _saveQuietly(state);
        return CodePatchSyncOutcome(
          state: null,
          currentPatch: current,
          nextPatch: next,
          rolloutId: outcomeRolloutId,
        );
    }

    state.lastReportedState = outcomeState;
    state.lastAttemptAt = nowUtc.toIso8601String();
    _recordObservedPatches(state, current, next);
    await _saveQuietly(state);

    return CodePatchSyncOutcome(
      state: outcomeState,
      currentPatch: current,
      nextPatch: next,
      rolloutId: outcomeRolloutId,
      errorCode: errorCode,
    );
  }

  String? _deriveLocalState(
    _CodePatchState state,
    int? current,
    int? next,
    String? track,
  ) {
    if (state.targetPatchNumber != null && current == state.targetPatchNumber) {
      return 'applied';
    }
    if (next != null && next != current) return 'restart_required';
    if (next == null &&
        current != null &&
        state.lastReportedState == 'restart_required') {
      return 'restart_required';
    }
    if (track != null && state.assignedTrack == track) {
      return state.lastReportedState;
    }
    return null;
  }

  Future<void> _saveQuietly(_CodePatchState state) async {
    try {
      await _saveState(state);
    } on FileSystemException {
      // Disk write failure should not break update coordination.
    }
  }

  /// Best-effort local patch numbers for heartbeat bodies (never throws).
  Future<Map<String, dynamic>> heartbeatInfo() async {
    final r = await _readPatches();
    return <String, dynamic>{
      'currentPatch': r.current,
      'nextPatch': r.next,
    };
  }
}
