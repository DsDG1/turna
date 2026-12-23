import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;
import 'package:path/path.dart' as p;
import 'package:path_provider/path_provider.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/courses/course_content_source.dart';
import 'package:turna/domain/course/language_codes.dart';
import 'package:turna/service/content_ota/course_ota_models.dart';
import 'package:turna/service/remote_backup/archive_io.dart';
import 'package:turna/service/remote_update/archive_extract.dart';
import 'package:turna/service/remote_update/atomic_directory_install.dart';
import 'package:turna/service/remote_update/release_downloader.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

export 'course_ota_models.dart';

typedef CourseOtaProgress = void Function(int receivedBytes, int totalBytes);
typedef CourseOtaPhaseCallback = void Function(CourseOtaPhase phase);
typedef CourseOtaRename = Future<void> Function(
  Directory from,
  Directory to,
);

/// Downloads and installs a complete builtin-course content package.
///
/// The service stops before the application-layer reseed: after a successful
/// install it invalidates the content-source snapshot, and the caller invokes
/// `CourseProvider.refreshBuiltinContent` so the existing progress policy and
/// study/backup gates remain authoritative.
class CourseOtaService {
  factory CourseOtaService({
    http.Client? client,
    Future<Directory> Function()? updatesDirectory,
    Future<CourseContentVersion> Function(String languageCode)? currentVersion,
    void Function(String languageCode)? invalidateSource,
    CourseOtaRename? renameDirectory,
    bool allowInsecureHttp = false,
    bool? legacyOtaEnabled,
  }) {
    final resolvedClient = client ?? http.Client();
    final urlPolicy = UpdateUrlPolicy(allowInsecureHttp: allowInsecureHttp);
    return CourseOtaService._(
      client: resolvedClient,
      ownsClient: client == null,
      updatesDirectory: updatesDirectory ?? _defaultUpdatesDirectory,
      currentVersion: currentVersion ?? CourseContentSource.instance.versionFor,
      invalidateSource: invalidateSource ??
          ((code) => CourseContentSource.instance.invalidate(code)),
      renameDirectory: renameDirectory,
      allowInsecureHttp: allowInsecureHttp,
      legacyOtaEnabled: legacyOtaEnabled,
      urlPolicy: urlPolicy,
    );
  }

  CourseOtaService._({
    required http.Client client,
    required bool ownsClient,
    required Future<Directory> Function() updatesDirectory,
    required Future<CourseContentVersion> Function(String) currentVersion,
    required void Function(String) invalidateSource,
    required CourseOtaRename? renameDirectory,
    required this.allowInsecureHttp,
    required bool? legacyOtaEnabled,
    required UpdateUrlPolicy urlPolicy,
  })  : _client = client,
        _ownsClient = ownsClient,
        _updatesDirectory = updatesDirectory,
        _currentVersion = currentVersion,
        _invalidateSource = invalidateSource,
        _legacyOtaEnabled = legacyOtaEnabled,
        _urlPolicy = urlPolicy,
        _downloader = ReleaseDownloader(
          client: client,
          urlPolicy: urlPolicy,
        ),
        _installer = AtomicDirectoryInstaller(
          rename: renameDirectory ?? _defaultRename,
        );

  static const int maxFeedBytes = 1024 * 1024;
  static const int maxPackageBytes = 80 * 1024 * 1024;
  static const int maxUncompressedBytes = 200 * 1024 * 1024;

  /// Test-only override for simulating release builds in widget/unit tests.
  @visibleForTesting
  static bool? debugIsLegacyOtaEnabledOverride;

  /// Unsigned legacy course OTA is limited to debug builds or explicit opt-in.
  static bool get isLegacyOtaEnabled =>
      debugIsLegacyOtaEnabledOverride ??
      (kDebugMode ||
          const bool.fromEnvironment('TURNA_ENABLE_LEGACY_COURSE_OTA'));

  static const CourseOtaException legacyOtaDisabledException =
      CourseOtaException(
    '旧版未签名课程更新已在正式版中禁用，请使用官方签名更新',
  );

  bool get _otaAllowed => _legacyOtaEnabled ?? isLegacyOtaEnabled;

  /// Explicit opt-in for debug/LAN use. HTTPS is always required otherwise.
  final bool allowInsecureHttp;

  final http.Client _client;
  final bool _ownsClient;
  final Future<Directory> Function() _updatesDirectory;
  final Future<CourseContentVersion> Function(String) _currentVersion;
  final void Function(String) _invalidateSource;
  final bool? _legacyOtaEnabled;
  final UpdateUrlPolicy _urlPolicy;
  final ReleaseDownloader _downloader;
  final AtomicDirectoryInstaller _installer;
  final Map<String, Future<void>> _operations = {};

  Future<CourseOtaResult> updateFromUrl(
    String rawUrl, {
    String languageCode = 'tr',
    CourseOtaPhaseCallback? onPhase,
    CourseOtaProgress? onProgress,
  }) {
    if (!_otaAllowed) {
      throw legacyOtaDisabledException;
    }
    final code = LanguageCodes.canonicalize(languageCode);
    if (!RegExp(r'^[a-zA-Z0-9_-]+$').hasMatch(code)) {
      throw const CourseOtaException('课程语言代码无效');
    }
    return _serialize(
      code,
      () => _update(
        rawUrl,
        code,
        onPhase ?? (_) {},
        onProgress ?? (received, total) {},
      ),
    );
  }

  /// Deletes the installed package for [languageCode] so the content source
  /// falls back to bundled assets. Returns whether anything was removed.
  ///
  /// Serialized with installs of the same language; the settings entry is
  /// modal, so two instances never run at once. The backup directory goes
  /// first: [_recoverInterruptedInstall] would restore a backup when the
  /// target is missing, resurrecting a package the user just removed.
  Future<bool> clearInstalledContent([String languageCode = 'tr']) {
    final code = LanguageCodes.canonicalize(languageCode);
    if (!RegExp(r'^[a-zA-Z0-9_-]+$').hasMatch(code)) {
      throw const CourseOtaException('课程语言代码无效');
    }
    return _serialize(code, () => _clearInstalled(code));
  }

  Future<bool> _clearInstalled(String code) async {
    final root = await _updatesDirectory();
    if (!await root.exists()) return false;
    var removed = false;
    final backup = Directory(p.join(root.path, '$code.backup'));
    if (await backup.exists()) {
      await backup.delete(recursive: true);
      removed = true;
    }
    final target = Directory(p.join(root.path, code));
    if (await target.exists()) {
      await target.delete(recursive: true);
      removed = true;
    }
    await for (final entity in root.list(followLinks: false)) {
      if (!p.basename(entity.path).startsWith('$code.tmp-')) continue;
      try {
        await entity.delete(recursive: true);
      } catch (error) {
        // Staging leftovers never shadow installed content; recovery wipes them.
        logger.w('Failed to remove stale course OTA temp directory',
            error: error);
      }
    }
    if (removed) _invalidateSource(code);
    return removed;
  }

  void close() {
    if (_ownsClient) _client.close();
  }

  Future<T> _serialize<T>(String code, Future<T> Function() action) async {
    final previous = _operations[code] ?? Future<void>.value();
    final current = Completer<void>();
    _operations[code] = current.future;
    await previous;
    try {
      return await action();
    } finally {
      current.complete();
      if (identical(_operations[code], current.future)) {
        final _ = _operations.remove(code);
      }
    }
  }

  Future<CourseOtaResult> _update(
    String rawUrl,
    String code,
    CourseOtaPhaseCallback onPhase,
    CourseOtaProgress onProgress,
  ) async {
    Directory? work;
    try {
      onPhase(CourseOtaPhase.checking);
      final inputUri = _resolveUrl(rawUrl);
      final root = await _updatesDirectory();
      await root.create(recursive: true);
      await _recoverInterruptedInstall(root, code);
      final currentVersion = await _currentVersion(code);

      CourseFeedRelease? release;
      var packageUri = inputUri;
      if (inputUri.path.toLowerCase().endsWith('.zip')) {
        onPhase(CourseOtaPhase.downloadingPackage);
      } else {
        onPhase(CourseOtaPhase.downloadingFeed);
        final feedResponse = await _getBytes(inputUri, maxFeedBytes);
        final String rawFeed;
        try {
          rawFeed = utf8.decode(feedResponse.bytes);
        } on FormatException catch (error) {
          throw CourseOtaException('课程清单不是有效 UTF-8', cause: error);
        }
        release = parseCourseFeed(rawFeed, code);
        if (CourseContentSource.compareVersions(
                release.version, currentVersion) <=
            0) {
          throw const CourseOtaException('课程包版本不高于当前版本，未安装');
        }
        if (release.sizeBytes > maxPackageBytes) {
          throw const CourseOtaException('课程包超过 80 MB 限制');
        }
        packageUri = _resolveUrl(release.url, base: feedResponse.uri);
        onPhase(CourseOtaPhase.downloadingPackage);
      }

      work = await root.createTemp('$code.tmp-');
      final package = File(p.join(work.path, 'course.zip'));
      final expectedTotal = release?.sizeBytes ?? 0;
      await _downloadToFile(
        packageUri,
        package,
        expectedTotal: expectedTotal,
        onProgress: onProgress,
      );
      final actualSize = await package.length();
      if (release != null && actualSize != release.sizeBytes) {
        throw const CourseOtaException('课程包大小与清单不一致');
      }
      final actualSha256 = await archiveFileSha256OffMainThread(package.path);
      if (release != null && actualSha256 != release.sha256) {
        throw const CourseOtaException('课程包 SHA-256 校验失败');
      }

      onPhase(CourseOtaPhase.validating);
      final content = Directory(p.join(work.path, 'content'));
      await content.create();
      await _extractJsonPackage(package, content);
      final packageVersion =
          await CourseContentSource.validateDownloadedDirectory(content, code);
      if (release != null &&
          CourseContentSource.compareVersions(
                  packageVersion, release.version) !=
              0) {
        throw const CourseOtaException('包内版本与课程清单不一致');
      }
      if (CourseContentSource.compareVersions(packageVersion, currentVersion) <=
          0) {
        throw const CourseOtaException('课程包版本不高于当前版本，未安装');
      }

      onPhase(CourseOtaPhase.installing);
      final target = Directory(p.join(root.path, code));
      await _installAtomically(content, target, root, code);
      _invalidateSource(code);
      return CourseOtaResult(
        languageCode: code,
        version: packageVersion,
        packageSha256: actualSha256,
        directory: target,
        notes: release?.notes ?? '',
      );
    } on CourseOtaException {
      rethrow;
    } catch (error) {
      throw CourseOtaException('课程下载或安装失败', cause: error);
    } finally {
      if (work != null && await work.exists()) {
        try {
          await work.delete(recursive: true);
        } catch (error) {
          // A stale temp directory is recovered on the next update attempt.
          logger.w('Failed to clean course OTA temp directory', error: error);
        }
      }
    }
  }

  Future<void> _extractJsonPackage(File package, Directory destination) async {
    final extractor = SafeArchiveExtractor(
      label: '课程包',
      allowedExtensions: const {'.json'},
      maxUncompressedBytes: maxUncompressedBytes,
    );
    try {
      await extractor.extractZip(package, destination);
    } on UpdateArchiveException catch (error) {
      throw CourseOtaException(error.message, cause: error.cause);
    }
  }

  Future<void> _installAtomically(
    Directory content,
    Directory target,
    Directory root,
    String code,
  ) async {
    final backup = Directory(p.join(root.path, '$code.backup'));
    try {
      await _installer.install(
        content: content,
        target: target,
        backup: backup,
        backupPendingMessage: '存在未恢复的课程备份，请先重试更新',
        switchFailedMessage: '课程目录切换失败，旧版本已保留',
      );
    } on AtomicDirectoryException catch (error) {
      throw CourseOtaException(error.message, cause: error.cause);
    }
  }

  Future<void> _recoverInterruptedInstall(Directory root, String code) async {
    final target = Directory(p.join(root.path, code));
    final backup = Directory(p.join(root.path, '$code.backup'));
    await _installer.recover(target: target, backup: backup);
    await for (final entity in root.list(followLinks: false)) {
      if (p.basename(entity.path).startsWith('$code.tmp-')) {
        await entity.delete(recursive: true);
      }
    }
  }

  Future<DownloadedBytes> _getBytes(Uri uri, int limit) async {
    try {
      return await _downloader.getBytes(uri, limit: limit);
    } on UpdateDownloadException catch (error) {
      throw CourseOtaException(error.message, cause: error.cause);
    } on UpdateUrlException catch (error) {
      throw CourseOtaException(error.message, cause: error.cause);
    }
  }

  Future<void> _downloadToFile(
    Uri uri,
    File destination, {
    required int expectedTotal,
    required CourseOtaProgress onProgress,
  }) async {
    try {
      await _downloader.downloadToFile(
        uri,
        destination,
        expectedTotal: expectedTotal,
        maxBytes: maxPackageBytes,
        onProgress: (received, total) => onProgress(received, total),
      );
    } on UpdateDownloadException catch (error) {
      throw CourseOtaException(error.message, cause: error.cause);
    } on UpdateUrlException catch (error) {
      throw CourseOtaException(error.message, cause: error.cause);
    }
  }

  Uri _resolveUrl(String raw, {Uri? base}) {
    try {
      return _urlPolicy.resolve(raw, base: base);
    } on UpdateUrlException catch (error) {
      throw CourseOtaException(error.message, cause: error.cause);
    }
  }

  static Future<Directory> _defaultUpdatesDirectory() async {
    final documents = await getApplicationDocumentsDirectory();
    return Directory(p.join(documents.path, 'content_updates'));
  }

  static Future<void> _defaultRename(Directory from, Directory to) async {
    await from.rename(to.path);
  }
}
