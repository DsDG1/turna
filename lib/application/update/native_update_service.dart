import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart' show PlatformException;
import 'package:path/path.dart' as p;
import 'package:turna/service/remote_update/native_package_downloader.dart';
import 'package:turna/service/remote_update/package_installer_channel.dart';
import 'package:url_launcher/url_launcher.dart';

/// Application-layer coordinator for native APK / store fallback updates.
///
/// Holds the latest `nativeUpdate` directive and exposes UI/coordinator state
/// via [ChangeNotifier]. Downloads and store launches are user-triggered
/// (`startDownload`, `openStore`) so metered data and external apps are never
/// touched implicitly by a background sync.
class NativeUpdateService extends ChangeNotifier {
  NativeUpdateService({
    required NativePackageDownloader downloader,
    required PackageInstallerApi installer,
    required int Function() currentBuildNumber,
    Future<bool> Function(Uri uri)? urlLauncher,
    Future<Map<String, String>> Function()? authHeadersProvider,
  })  : _downloader = downloader,
        _installer = installer,
        _currentBuildNumber = currentBuildNumber,
        _urlLauncher = urlLauncher ?? _defaultUrlLauncher,
        _authHeadersProvider = authHeadersProvider;

  final NativePackageDownloader _downloader;
  final PackageInstallerApi _installer;
  final int Function() _currentBuildNumber;
  final Future<bool> Function(Uri uri) _urlLauncher;
  final Future<Map<String, String>> Function()? _authHeadersProvider;

  static final RegExp _shaPattern = RegExp(r'^[0-9a-f]{64}$');

  Map<String, dynamic>? _directive;
  String _status = 'idle';
  double _progress = 0.0;
  String? _errorCode;
  File? _readyApk;

  Map<String, dynamic>? _pendingStatus;
  String? _lastEmittedKey;

  bool _cancelRequested = false;
  int _downloadGeneration = 0;

  /// Last non-null directive applied (immutable map), or `null` after a null
  /// directive clears the rollout.
  Map<String, dynamic>? get directive => _directive;

  /// `idle`, `available`, `downloading`, `ready_to_install`, `installing`,
  /// `native_install_intent`, `satisfied`, `failed`, `store_available`,
  /// `native_store_opened`.
  String get status => _status;

  double get progress => _progress;
  String? get errorCode => _errorCode;

  bool get readyToInstall => _status == 'ready_to_install';

  bool get mandatory => _directive?['mandatory'] == true;

  String? get versionName => _stringField('versionName');

  int? get targetBuildNumber => _parseInt(_directive?['buildNumber']);

  File? get downloadedApk => _readyApk;

  /// True when the UI should offer a download (or download-retry) button.
  bool get needsUserDownload {
    if (_directive == null || _stringField('mode') != 'apk') return false;
    if (status == 'satisfied' || status == 'ready_to_install') return false;
    return status == 'available' || status == 'failed' || status == 'idle';
  }

  /// Returns `{rolloutId, state, errorCode?}` once per distinct emitted status
  /// and then `null` until a different status is recorded.
  Map<String, dynamic>? takePendingStatus() {
    final pending = _pendingStatus;
    if (pending == null) return null;
    _pendingStatus = null;
    return Map<String, dynamic>.from(pending);
  }

  static Future<bool> _defaultUrlLauncher(Uri uri) =>
      launchUrl(uri, mode: LaunchMode.externalApplication);

  static int? _parseInt(Object? raw) {
    if (raw is int) return raw;
    if (raw is String) return int.tryParse(raw);
    return null;
  }

  String? _stringField(String key) {
    final v = _directive?[key];
    return v is String ? v : null;
  }

  int? _sizeBytesField() {
    return _parseInt(_directive?['sizeBytes']) ??
        _parseInt(_directive?['apkSizeBytes']);
  }

  String? _normalizedSha() {
    final raw = _directive?['apkSha256'];
    if (raw is! String) return null;
    final lower = raw.toLowerCase();
    return _shaPattern.hasMatch(lower) ? lower : null;
  }

  void _emitPending(String state, [String? errorCode]) {
    final rolloutId = _stringField('rolloutId');
    if (rolloutId == null || rolloutId.isEmpty) return;
    final key = '$rolloutId|$state|${errorCode ?? ''}';
    if (key == _lastEmittedKey) return;
    _lastEmittedKey = key;
    _pendingStatus = <String, dynamic>{
      'rolloutId': rolloutId,
      'state': state,
      if (errorCode != null) 'errorCode': errorCode,
    };
  }

  Future<File?> _findCachedApk(String sha) async {
    try {
      final dir = await _downloader.directory();
      final file = File(p.join(dir.path, _downloader.localApkFileName(sha)));
      if (await file.exists()) return file;
    } on FileSystemException {
      // Cache lookup failure is treated as not cached.
    }
    return null;
  }

  /// Finds an already-downloaded APK for the current directive, if present.
  Future<File?> findDownloadedApk() async {
    if (_readyApk != null && await _readyApk!.exists()) return _readyApk;
    final sha = _normalizedSha();
    if (sha == null) return null;
    return _findCachedApk(sha);
  }

  Future<void> _cleanupApksExcept(String? keepSha) async {
    try {
      final dir = await _downloader.directory();
      if (!await dir.exists()) return;
      final keepName =
          keepSha == null ? null : _downloader.localApkFileName(keepSha);
      await for (final entity in dir.list(followLinks: false)) {
        if (entity is! File) continue;
        final name = p.basename(entity.path);
        if (name.endsWith('.apk') && name != keepName) {
          try {
            await entity.delete();
          } catch (_) {
            // Stale APK may already be removed or momentarily locked.
          }
        }
      }
    } on FileSystemException {
      // Cache cleanup is best-effort only.
    }
  }

  Future<void> _persistState() async {
    try {
      final dir = await _downloader.directory();
      if (!await dir.exists()) await dir.create(recursive: true);
      final file = File(p.join(dir.path, 'native_update_state.json'));
      final tmp = File('${file.path}.tmp');
      final data = <String, dynamic>{
        'rolloutId': _stringField('rolloutId'),
        'buildNumber': targetBuildNumber,
        'apkSha256': _normalizedSha(),
        'status': _status,
        'updatedAt': DateTime.now().toUtc().toIso8601String(),
      };
      await tmp.writeAsString(jsonEncode(data), flush: true);
      await tmp.rename(file.path);
    } on FileSystemException {
      // State persistence failure must never break UI update flows.
    }
  }

  Future<void> handleDirective(Map<String, dynamic>? nativeUpdate) async {
    if (nativeUpdate == null) {
      _cancelRequested = true;
      _downloadGeneration++;
      final changed = _directive != null ||
          _status != 'idle' ||
          _progress != 0.0 ||
          _errorCode != null;
      _directive = null;
      _status = 'idle';
      _progress = 0.0;
      _errorCode = null;
      _readyApk = null;
      _pendingStatus = null;
      _lastEmittedKey = null;
      await _cleanupApksExcept(null);
      await _persistState();
      if (changed) notifyListeners();
      return;
    }

    final copy = <String, dynamic>{...nativeUpdate};
    final rolloutRaw = copy['rolloutId'];
    final rolloutId =
        rolloutRaw is String && rolloutRaw.isNotEmpty ? rolloutRaw : null;
    final build = _parseInt(copy['buildNumber']);
    final rawSha = copy['apkSha256'];
    String? sha;
    if (rawSha is String && rawSha.isNotEmpty) {
      final lower = rawSha.toLowerCase();
      if (!_shaPattern.hasMatch(lower)) return; // Reject malformed hash.
      sha = lower;
      copy['apkSha256'] = lower;
    } else if (copy['mode'] == 'apk') {
      return; // APK mode requires a verifiable sha256.
    }
    if (rolloutId == null || build == null || build < 0) {
      return; // Invalid directive: ignore safely.
    }
    copy['rolloutId'] = rolloutId;
    copy['buildNumber'] = build;
    final mode = copy['mode'] is String ? copy['mode'] as String : 'apk';
    copy['mode'] = mode;

    final prev = _directive;
    final sameTarget = prev != null &&
        prev['rolloutId'] == rolloutId &&
        prev['mode'] == mode &&
        prev['apkSha256'] == sha &&
        prev['buildNumber'] == build;
    final targetChanged = prev != null &&
        (prev['apkSha256'] != sha || prev['rolloutId'] != rolloutId);

    _directive = Map<String, dynamic>.unmodifiable(copy);

    if (targetChanged) {
      // Cancel any in-flight download for a previous target; keep downloading
      // the new target only when explicitly requested again.
      _downloadGeneration++;
      _cancelRequested = true;
      _readyApk = null;
      _progress = 0.0;
      _errorCode = null;
    } else {
      _cancelRequested = false;
    }

    await _cleanupApksExcept(sha);

    // Already running a build >= target build: nothing to download/install
    // (unless this is an explicit storeAlways directive).
    if (_currentBuildNumber() >= build && copy['storeAlways'] != true) {
      final changed =
          _status != 'satisfied' || _errorCode != null || _progress != 1.0;
      _status = 'satisfied';
      _progress = 1.0;
      _errorCode = null;
      _readyApk = null;
      _emitPending('satisfied');
      await _persistState();
      if (changed) notifyListeners();
      return;
    }

    // Keep active download / install progress untouched on repeated syncs.
    if (sameTarget && (_status == 'downloading' || _status == 'installing')) {
      return;
    }

    if (mode == 'store') {
      final changed = _status != 'store_available' || _errorCode != null;
      _status = 'store_available';
      _errorCode = null;
      await _persistState();
      if (changed) notifyListeners();
      return;
    }

    // mode == 'apk': surface cached verified APK if present, else 'available'.
    final cached = sha == null ? null : await _findCachedApk(sha);
    if (cached != null) {
      final changed = _status != 'ready_to_install' ||
          _errorCode != null ||
          _readyApk?.path != cached.path;
      _status = 'ready_to_install';
      _readyApk = cached;
      _progress = 1.0;
      _errorCode = null;
      _emitPending('ready_to_install');
      await _persistState();
      if (changed) notifyListeners();
      return;
    }

    final keepFailed = sameTarget && _status == 'failed';
    final nextStatus = keepFailed ? 'failed' : 'available';
    final changed = _status != nextStatus ||
        _readyApk != null ||
        (!keepFailed && _errorCode != null) ||
        (_status != 'available' && _progress != 0.0);
    _status = nextStatus;
    if (!keepFailed) _errorCode = null;
    _readyApk = null;
    if (_status == 'available' || _status == 'failed') {
      // Keep last progress only when continuing failed download state.
      if (_progress > 1.0) _progress = 0.0;
    }
    await _persistState();
    if (changed) notifyListeners();
  }

  /// Starts (or resumes) downloading the current `'apk'` directive.
  ///
  /// Must be invoked explicitly by the user (button) or by a foreground policy
  /// layer that has checked network metering; `handleDirective` never calls it.
  Future<void> startDownload() async {
    final dirDirective = _directive;
    if (dirDirective == null || _stringField('mode') != 'apk') return;
    if (_status == 'downloading') return;
    final downloadUrl = _stringField('downloadUrl');
    final sha = _normalizedSha();
    final sizeBytes = _sizeBytesField();
    if (downloadUrl == null || downloadUrl.isEmpty || sha == null) return;
    if (sizeBytes == null || sizeBytes <= 0) return;

    final rolloutIdAtStart = _stringField('rolloutId');

    // Reuse cached file if already complete on disk.
    final cached = await _findCachedApk(sha);
    if (cached != null && _status != 'failed') {
      _readyApk = cached;
      _status = 'ready_to_install';
      _progress = 1.0;
      _errorCode = null;
      _emitPending('ready_to_install');
      await _persistState();
      notifyListeners();
      return;
    }

    _cancelRequested = false;
    final myGen = ++_downloadGeneration;
    _status = 'downloading';
    _progress = 0.0;
    _errorCode = null;
    notifyListeners();

    Future<File> runOnce() {
      return _downloader.download(
        downloadUrl: downloadUrl,
        expectedSha256: sha,
        expectedSizeBytes: sizeBytes,
        authHeadersProvider: _authHeadersProvider,
        onProgress: (value) {
          if (_downloadGeneration != myGen) return;
          final next = value.clamp(0.0, 1.0);
          if ((next - _progress).abs() >= 0.05 || next >= 1.0) {
            _progress = next;
            notifyListeners();
          }
        },
        shouldCancel: () {
          final currentSha = _directive?['apkSha256'];
          return _cancelRequested ||
              _downloadGeneration != myGen ||
              currentSha is! String ||
              currentSha.toLowerCase() != sha;
        },
      );
    }

    try {
      File file;
      try {
        file = await runOnce();
      } on NativePackageDownloadException catch (e) {
        // Token may have expired (401): refresh via authHeadersProvider once.
        if (e.code != 'unauthorized' ||
            _authHeadersProvider == null ||
            _cancelRequested ||
            _downloadGeneration != myGen) {
          rethrow;
        }
        await _authHeadersProvider.call();
        file = await runOnce();
      }

      if (_downloadGeneration != myGen) return;
      if (_directive?['rolloutId'] != rolloutIdAtStart) return;
      _readyApk = file;
      _status = 'ready_to_install';
      _progress = 1.0;
      _errorCode = null;
      _emitPending('ready_to_install');
      await _persistState();
      notifyListeners();
    } on NativePackageCancelledException {
      if (_downloadGeneration != myGen) return;
      if (_directive == null) {
        _status = 'idle';
        _progress = 0.0;
      } else if (_status == 'downloading') {
        _status = 'available';
        _progress = 0.0;
      }
      await _persistState();
      notifyListeners();
    } on NativePackageDownloadException catch (e) {
      if (_downloadGeneration != myGen) return;
      if (_directive == null) {
        _status = 'idle';
        _errorCode = null;
      } else {
        _status = 'failed';
        _errorCode = e.code;
        _emitPending('failed', e.code);
      }
      await _persistState();
      notifyListeners();
    } on Object {
      if (_downloadGeneration != myGen) return;
      if (_directive != null && _status == 'downloading') {
        _status = 'failed';
        _errorCode = 'downloadFailed';
        _emitPending('failed', 'downloadFailed');
        await _persistState();
        notifyListeners();
      }
    }
  }

  /// Triggers Android install permission check and the native package installer.
  Future<void> installNow() async {
    if (_directive == null || _status == 'installing') return;
    var file = _readyApk ?? await findDownloadedApk();
    if (file == null || !await file.exists()) {
      file = await findDownloadedApk();
    }
    if (file == null || !await file.exists()) {
      if (_status == 'ready_to_install') {
        _status = 'available';
        notifyListeners();
      }
      return;
    }
    final sha = _normalizedSha();
    if (sha == null) return;
    final expectedPackage = _stringField('packageName') ?? '';
    final expectedCertSha256 = _stringField('signingCertSha256') ?? '';

    _status = 'installing';
    _errorCode = null;
    notifyListeners();

    var canInstall = false;
    try {
      canInstall = await _installer.canRequestInstall();
    } on PlatformException {
      canInstall = false;
    }
    if (!canInstall) {
      try {
        await _installer.openInstallPermissionSettings();
      } on PlatformException {
        // Permission settings launch failed; user can retry manually.
      }
      _status = 'ready_to_install';
      _readyApk = file;
      await _persistState();
      notifyListeners();
      return;
    }

    try {
      final ok = await _installer.installApk(
        path: file.path,
        sha256: sha,
        expectedPackage: expectedPackage,
        expectedCertSha256: expectedCertSha256,
      );
      if (ok) {
        _status = 'native_install_intent';
        _emitPending('native_install_intent');
      } else {
        _status = 'ready_to_install';
      }
    } on PlatformException catch (e) {
      _status = 'failed';
      _errorCode = e.code;
      _emitPending('failed', e.code);
    } on Object {
      _status = 'failed';
      _errorCode = 'INSTALL_FAILED';
      _emitPending('failed', 'INSTALL_FAILED');
    }
    await _persistState();
    notifyListeners();
  }

  /// Opens `storeUrl` in an external store/browser (HTTPS only).
  Future<bool> openStore() async {
    final storeUrl = _stringField('storeUrl');
    if (storeUrl == null || storeUrl.isEmpty) return false;
    final uri = Uri.tryParse(storeUrl);
    if (uri == null ||
        uri.scheme != 'https' ||
        uri.host.isEmpty ||
        uri.userInfo.isNotEmpty) {
      return false;
    }
    final bool ok;
    try {
      ok = await _urlLauncher(uri);
    } on Object {
      return false;
    }
    if (ok) {
      _status = 'native_store_opened';
      _emitPending('native_store_opened');
      await _persistState();
      notifyListeners();
    }
    return ok;
  }
}
