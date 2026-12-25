import 'package:flutter/foundation.dart';
import 'package:shorebird_code_push/shorebird_code_push.dart';
import 'package:turna/core/ohos_target.dart';

/// Result of checking a Shorebird track for Dart code patches.
enum CodePatchCheckResult {
  upToDate,
  outdated,
  restartRequired,
  unavailable,
}

/// Domain-level failure raised by a [CodePatchClient].
///
/// [reason] carries the Shorebird `UpdateFailureReason.name` (e.g.
/// `downloadFailed`, `noUpdate`) or `readFailed` / `unknown`.
class CodePatchException implements Exception {
  const CodePatchException({required this.message, this.reason});

  final String message;
  final String? reason;

  @override
  String toString() => reason == null
      ? 'CodePatchException: $message'
      : 'CodePatchException($reason): $message';
}

/// Abstraction over Shorebird's code patch updater so coordinators can be
/// unit-tested without touching native FFI bindings.
abstract interface class CodePatchClient {
  bool get isAvailable;

  Future<int?> readCurrentPatch();

  Future<int?> readNextPatch();

  Future<CodePatchCheckResult> checkForUpdate(String track);

  Future<void> update(String track);
}

/// Production [CodePatchClient] backed by `shorebird_code_push`.
///
/// The [ShorebirdUpdater] is constructed lazily on first use because its
/// constructor probes native Shorebird FFI bindings (and may throw or print a
/// banner on non-Shorebird builds). Track names are validated before crossing
/// into Shorebird.
class ShorebirdCodePatchClient implements CodePatchClient {
  ShorebirdCodePatchClient({
    ShorebirdUpdater Function()? updaterFactory,
    bool Function()? platformSupported,
  })  : _updaterFactory = updaterFactory ?? _defaultUpdaterFactory,
        _platformSupported = platformSupported ?? _defaultPlatformSupported;

  final ShorebirdUpdater Function() _updaterFactory;
  final bool Function() _platformSupported;

  static final RegExp _trackPattern = RegExp(r'^[A-Za-z0-9_.-]{1,128}$');

  ShorebirdUpdater? _updater;
  bool _updaterInitFailed = false;

  static ShorebirdUpdater _defaultUpdaterFactory() => ShorebirdUpdater();

  static bool _defaultPlatformSupported() {
    // TargetPlatform.ohos only exists in the OHOS Flutter fork; on a host SDK
    // its name is 'ohos' and defaultTargetPlatform never equals android/iOS.
    // Check both the standard enum values and `isHarmonyOsTarget` so OHOS is
    // excluded on either toolchain without referencing TargetPlatform.ohos.
    if (kIsWeb || isHarmonyOsTarget) return false;
    return defaultTargetPlatform == TargetPlatform.android ||
        defaultTargetPlatform == TargetPlatform.iOS;
  }

  static void _validateTrack(String track) {
    if (!_trackPattern.hasMatch(track)) {
      throw ArgumentError.value(track, 'track', 'Invalid Shorebird track');
    }
  }

  static String _safeMessage(String raw) {
    final flat = raw.replaceAll(RegExp(r'\s+'), ' ').trim();
    return flat.length <= 200 ? flat : flat.substring(0, 200);
  }

  ShorebirdUpdater? _safeUpdater() {
    if (_updaterInitFailed) return null;
    final existing = _updater;
    if (existing != null) return existing;
    try {
      final created = _updaterFactory();
      _updater = created;
      return created;
    } catch (_) {
      // Shorebird engine or FFI symbols absent in this build.
      _updaterInitFailed = true;
      return null;
    }
  }

  @override
  bool get isAvailable {
    if (!_platformSupported()) return false;
    final updater = _safeUpdater();
    if (updater == null) return false;
    try {
      return updater.isAvailable;
    } catch (_) {
      // Native binding threw while reading availability.
      return false;
    }
  }

  @override
  Future<int?> readCurrentPatch() async {
    if (!isAvailable) return null;
    final updater = _safeUpdater();
    if (updater == null) return null;
    try {
      final patch = await updater.readCurrentPatch();
      return patch?.number;
    } on ReadPatchException catch (e) {
      throw CodePatchException(
          message: _safeMessage(e.message), reason: 'readFailed');
    } on UpdateException catch (e) {
      throw CodePatchException(
          message: _safeMessage(e.message), reason: e.reason.name);
    } on CodePatchException {
      rethrow;
    } on Object catch (e) {
      throw CodePatchException(
          message: _safeMessage('$e'), reason: 'readFailed');
    }
  }

  @override
  Future<int?> readNextPatch() async {
    if (!isAvailable) return null;
    final updater = _safeUpdater();
    if (updater == null) return null;
    try {
      final patch = await updater.readNextPatch();
      return patch?.number;
    } on ReadPatchException catch (e) {
      throw CodePatchException(
          message: _safeMessage(e.message), reason: 'readFailed');
    } on UpdateException catch (e) {
      throw CodePatchException(
          message: _safeMessage(e.message), reason: e.reason.name);
    } on CodePatchException {
      rethrow;
    } on Object catch (e) {
      throw CodePatchException(
          message: _safeMessage('$e'), reason: 'readFailed');
    }
  }

  @override
  Future<CodePatchCheckResult> checkForUpdate(String track) async {
    _validateTrack(track);
    if (!isAvailable) return CodePatchCheckResult.unavailable;
    final updater = _safeUpdater();
    if (updater == null) return CodePatchCheckResult.unavailable;
    try {
      final status = await updater.checkForUpdate(track: UpdateTrack(track));
      return switch (status) {
        UpdateStatus.upToDate => CodePatchCheckResult.upToDate,
        UpdateStatus.outdated => CodePatchCheckResult.outdated,
        UpdateStatus.restartRequired => CodePatchCheckResult.restartRequired,
        UpdateStatus.unavailable => CodePatchCheckResult.unavailable,
      };
    } on ReadPatchException catch (e) {
      throw CodePatchException(
          message: _safeMessage(e.message), reason: 'readFailed');
    } on UpdateException catch (e) {
      throw CodePatchException(
          message: _safeMessage(e.message), reason: e.reason.name);
    } on CodePatchException {
      rethrow;
    } on Object catch (e) {
      throw CodePatchException(message: _safeMessage('$e'), reason: 'unknown');
    }
  }

  @override
  Future<void> update(String track) async {
    _validateTrack(track);
    if (!isAvailable) return;
    final updater = _safeUpdater();
    if (updater == null) return;
    try {
      await updater.update(track: UpdateTrack(track));
    } on UpdateException catch (e) {
      throw CodePatchException(
          message: _safeMessage(e.message), reason: e.reason.name);
    } on CodePatchException {
      rethrow;
    } on Object catch (e) {
      throw CodePatchException(message: _safeMessage('$e'), reason: 'unknown');
    }
  }
}

/// Fallback client for web, OHOS and any build where Shorebird is unsupported.
class UnavailableCodePatchClient implements CodePatchClient {
  const UnavailableCodePatchClient();

  @override
  bool get isAvailable => false;

  @override
  Future<int?> readCurrentPatch() async => null;

  @override
  Future<int?> readNextPatch() async => null;

  @override
  Future<CodePatchCheckResult> checkForUpdate(String track) async =>
      CodePatchCheckResult.unavailable;

  @override
  Future<void> update(String track) async {}
}
