import 'dart:async';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart' show kDebugMode;
import 'package:http/http.dart' as http;
import 'package:path/path.dart' as p;
import 'package:path_provider/path_provider.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

/// Download/verification failure with a short, log-safe [code].
class NativePackageDownloadException implements Exception {
  const NativePackageDownloadException(this.code, [this.message]);

  final String code;
  final String? message;

  @override
  String toString() => message == null
      ? 'NativePackageDownloadException: $code'
      : 'NativePackageDownloadException($code): $message';
}

/// Thrown when the caller's `shouldCancel` callback requests cancellation.
class NativePackageCancelledException implements Exception {
  const NativePackageCancelledException([this.message = 'cancelled']);

  final String message;
  final String code = 'cancelled';

  @override
  String toString() => 'NativePackageCancelledException: $message';
}

class _DigestSink implements Sink<Digest> {
  Digest? digest;

  @override
  void add(Digest data) {
    digest = data;
  }

  @override
  void close() {}
}

/// Streams native APK packages to `<support>/update_packages/<sha256>.apk`.
///
/// Supports HTTP `Range` + `If-Range` resumption from `.apk.part` files, full
/// SHA-256 verification before atomic rename, and best-effort cleanup of stale
/// APK files in the update_packages directory.
class NativePackageDownloader {
  NativePackageDownloader({
    http.Client? httpClient,
    Future<Directory> Function()? directoryProvider,
    Duration timeout = const Duration(seconds: 15),
    int maxBytes = 2 * 1024 * 1024 * 1024,
    bool? allowInsecureHttp,
  })  : _httpClient = httpClient ?? http.Client(),
        _ownsHttpClient = httpClient == null,
        _directoryProvider = directoryProvider ?? _defaultDirectoryProvider,
        _timeout = timeout,
        _maxBytes = maxBytes,
        _allowInsecureHttp = allowInsecureHttp ?? kDebugMode;

  final http.Client _httpClient;
  final bool _ownsHttpClient;
  final Future<Directory> Function() _directoryProvider;
  final Duration _timeout;
  final int _maxBytes;
  final bool _allowInsecureHttp;

  static final RegExp _shaPattern = RegExp(r'^[0-9a-f]{64}$');
  static final RegExp _contentRangePattern =
      RegExp(r'^bytes (\d+)-(\d+)/(\d+|\*)$');

  static Future<Directory> _defaultDirectoryProvider() async {
    final support = await getApplicationSupportDirectory();
    return Directory(p.join(support.path, 'update_packages'));
  }

  /// Directory holding downloaded APKs (matches native FileProvider root).
  Future<Directory> directory() => _directoryProvider();

  /// Alias for [directory].
  Future<Directory> updateDirectory() => directory();

  String localApkFileName(String sha256Hex) => '${sha256Hex.toLowerCase()}.apk';

  void close() {
    if (_ownsHttpClient) _httpClient.close();
  }

  Future<File> download({
    required String downloadUrl,
    required String expectedSha256,
    required int expectedSizeBytes,
    Future<Map<String, String>> Function()? authHeadersProvider,
    void Function(double progress)? onProgress,
    bool Function()? shouldCancel,
  }) async {
    final sha = expectedSha256.toLowerCase();
    if (!_shaPattern.hasMatch(sha)) {
      throw const NativePackageDownloadException('invalidSha256');
    }
    if (expectedSizeBytes <= 0 || expectedSizeBytes > _maxBytes) {
      throw const NativePackageDownloadException('invalidSize');
    }
    final uri = _resolveUri(downloadUrl);

    void checkCancelled() {
      if (shouldCancel?.call() ?? false) {
        throw const NativePackageCancelledException();
      }
    }

    void reportProgress(double value) {
      final clamped = value.clamp(0.0, 1.0);
      try {
        onProgress?.call(clamped);
      } catch (_) {
        // Progress observers must never abort a package download.
      }
    }

    final dir = await directory();
    if (!await dir.exists()) {
      await dir.create(recursive: true);
    }
    final finalName = localApkFileName(sha);
    final finalFile = File(p.join(dir.path, finalName));
    final partName = '$sha.apk.part';
    final partFile = File(p.join(dir.path, partName));

    try {
      checkCancelled();
      // Already completed for this exact content hash: verify and reuse.
      if (await finalFile.exists() &&
          await finalFile.length() == expectedSizeBytes) {
        final existingDigest = await _hashFile(finalFile);
        if (existingDigest == sha) {
          await _cleanupStalePackages(dir, finalName, partName);
          reportProgress(1.0);
          return finalFile;
        }
        await _deleteQuietly(finalFile);
      }

      var retriedAfter416 = false;
      while (true) {
        checkCancelled();
        var offset = partFile.existsSync() ? partFile.lengthSync() : 0;
        if (offset > expectedSizeBytes) {
          await _deleteQuietly(partFile);
          offset = 0;
        }

        final headers = <String, String>{
          ...?await authHeadersProvider?.call(),
          'Accept-Encoding': 'identity',
        };
        if (offset > 0) {
          headers['Range'] = 'bytes=$offset-';
          headers['If-Range'] = '"$sha"';
        }

        final response = await _sendWithRedirects(uri, headers);

        if (response.statusCode == HttpStatus.requestedRangeNotSatisfiable) {
          await _drainQuietly(response.stream);
          if (offset > 0 && !retriedAfter416) {
            retriedAfter416 = true;
            await _deleteQuietly(partFile);
            continue;
          }
          throw const NativePackageDownloadException('http_416');
        }

        var append = false;
        if (offset > 0 && response.statusCode == HttpStatus.partialContent) {
          final contentRange = response.headers['content-range'];
          final match = contentRange == null
              ? null
              : _contentRangePattern.firstMatch(contentRange.trim());
          final start = match == null ? null : int.tryParse(match.group(1)!);
          final end = match == null ? null : int.tryParse(match.group(2)!);
          final totalRaw = match?.group(3);
          final total = totalRaw == null || totalRaw == '*'
              ? null
              : int.tryParse(totalRaw);
          final validRange = match != null &&
              start != null &&
              start == offset &&
              end != null &&
              end >= start &&
              (totalRaw == '*' || total == expectedSizeBytes);
          if (!validRange) {
            await _drainQuietly(response.stream);
            await _deleteQuietly(partFile);
            throw const NativePackageDownloadException('badContentRange');
          }
          append = true;
        } else if (response.statusCode == HttpStatus.ok) {
          offset = 0;
          append = false;
          final contentLength = _parseContentLength(response);
          if (contentLength != null && contentLength != expectedSizeBytes) {
            await _drainQuietly(response.stream);
            throw const NativePackageDownloadException('sizeMismatch');
          }
        } else {
          final status = response.statusCode;
          await _drainQuietly(response.stream);
          if (status == HttpStatus.unauthorized) {
            throw const NativePackageDownloadException(
                'unauthorized', 'http_401');
          }
          throw NativePackageDownloadException('http_$status');
        }

        await _writeStreamToPart(
          response.stream,
          partFile,
          append: append,
          offset: offset,
          expectedSizeBytes: expectedSizeBytes,
          checkCancelled: checkCancelled,
          onProgress: reportProgress,
        );
        break;
      }

      checkCancelled();
      final digest = await _hashFile(partFile);
      if (digest != sha) {
        await _deleteQuietly(partFile);
        throw const NativePackageDownloadException('sha256Mismatch');
      }

      checkCancelled();
      if (await finalFile.exists()) {
        await finalFile.delete();
      }
      try {
        await partFile.rename(finalFile.path);
      } on FileSystemException {
        // Fallback when atomic rename across filesystems is unavailable.
        await partFile.copy(finalFile.path);
        await _deleteQuietly(partFile);
      }
      await _cleanupStalePackages(dir, finalName, partName);
      reportProgress(1.0);
      return finalFile;
    } on NativePackageCancelledException {
      await _deleteQuietly(partFile);
      rethrow;
    } on TimeoutException {
      throw const NativePackageDownloadException('timeout');
    }
  }

  Future<void> _writeStreamToPart(
    Stream<List<int>> stream,
    File partFile, {
    required bool append,
    required int offset,
    required int expectedSizeBytes,
    required void Function() checkCancelled,
    required void Function(double progress) onProgress,
  }) async {
    final sink = partFile.openWrite(
      mode: append ? FileMode.append : FileMode.write,
    );
    var received = offset;
    var sinceProgress = 0;
    var sinceFlush = 0;
    var lastProgress = offset / expectedSizeBytes;
    try {
      await for (final chunk in stream.timeout(_timeout)) {
        checkCancelled();
        sink.add(chunk);
        received += chunk.length;
        sinceProgress += chunk.length;
        sinceFlush += chunk.length;
        if (received > expectedSizeBytes) {
          throw const NativePackageDownloadException('sizeMismatch');
        }
        final fraction = received / expectedSizeBytes;
        if (fraction >= 1.0 ||
            sinceProgress >= 64 * 1024 ||
            fraction - lastProgress >= 0.01) {
          onProgress(fraction);
          sinceProgress = 0;
          lastProgress = fraction;
        }
        if (sinceFlush >= 512 * 1024) {
          await sink.flush();
          sinceFlush = 0;
        }
      }
      await sink.flush();
      await sink.close();
    } catch (_) {
      try {
        await sink.close();
      } catch (_) {
        // Sink may already be closed after flush failure.
      }
      if (received > expectedSizeBytes) {
        await _deleteQuietly(partFile);
      }
      rethrow;
    }
    if (received != expectedSizeBytes) {
      // Truncated prefix remains usable for a future Range resume.
      throw const NativePackageDownloadException('sizeMismatch');
    }
  }

  Future<http.StreamedResponse> _sendWithRedirects(
    Uri initial,
    Map<String, String> baseHeaders,
  ) async {
    var current = initial;
    var headers = Map<String, String>.from(baseHeaders);
    for (var hop = 0; hop <= 5; hop++) {
      final request = http.Request('GET', current)
        ..followRedirects = false
        ..headers.addAll(headers);
      final response = await _httpClient.send(request).timeout(_timeout);
      if (!UpdateUrlPolicy.isRedirect(response.statusCode)) {
        return response;
      }
      await _drainQuietly(response.stream);
      final location = response.headers[HttpHeaders.locationHeader];
      if (location == null || hop == 5) {
        throw const NativePackageDownloadException('badRedirect');
      }
      final policy = UpdateUrlPolicy(allowInsecureHttp: _allowInsecureHttp);
      final Uri next;
      try {
        next = policy.resolve(location, base: current);
      } on UpdateUrlException {
        throw const NativePackageDownloadException('invalidUrl');
      }
      if (next.scheme == 'http' &&
          (!_allowInsecureHttp || !_isLoopbackHost(next.host))) {
        throw const NativePackageDownloadException('invalidUrl');
      }
      if (next.host != current.host || next.scheme != current.scheme) {
        headers = Map<String, String>.from(headers)
          ..remove('Authorization')
          ..remove('authorization');
      }
      current = next;
    }
    throw const NativePackageDownloadException('badRedirect');
  }

  Uri _resolveUri(String raw) {
    final policy = UpdateUrlPolicy(allowInsecureHttp: _allowInsecureHttp);
    final Uri uri;
    try {
      uri = policy.resolve(raw);
    } on UpdateUrlException {
      throw const NativePackageDownloadException('invalidUrl');
    }
    if (uri.scheme == 'http' &&
        (!_allowInsecureHttp || !_isLoopbackHost(uri.host))) {
      throw const NativePackageDownloadException('invalidUrl');
    }
    return uri;
  }

  static bool _isLoopbackHost(String host) {
    final normalized =
        host.toLowerCase().replaceAll('[', '').replaceAll(']', '');
    if (normalized == 'localhost') return true;
    final address = InternetAddress.tryParse(normalized);
    return address != null && address.isLoopback;
  }

  static int? _parseContentLength(http.StreamedResponse response) {
    final header = response.headers['content-length'];
    if (header != null) return int.tryParse(header.trim());
    return response.contentLength;
  }

  Future<String> _hashFile(File file) async {
    final digestSink = _DigestSink();
    final hashSink = sha256.startChunkedConversion(digestSink);
    final raf = await file.open(mode: FileMode.read);
    try {
      while (true) {
        final bytes = await raf.read(1024 * 1024);
        if (bytes.isEmpty) break;
        hashSink.add(bytes);
      }
    } finally {
      await raf.close();
    }
    hashSink.close();
    final digest = digestSink.digest;
    if (digest == null) {
      throw const NativePackageDownloadException('hashFailed');
    }
    return digest.toString();
  }

  Future<void> _drainQuietly(Stream<List<int>> stream) async {
    try {
      await stream.drain<void>().timeout(_timeout);
    } catch (_) {
      // Drain is best-effort before releasing/throwing on a response.
    }
  }

  static Future<void> _deleteQuietly(File file) async {
    try {
      if (await file.exists()) await file.delete();
    } catch (_) {
      // File may already be removed by another cleanup pass.
    }
  }

  static Future<void> _cleanupStalePackages(
    Directory dir,
    String keepApkName,
    String keepPartName,
  ) async {
    try {
      if (!await dir.exists()) return;
      await for (final entity in dir.list(followLinks: false)) {
        if (entity is! File) continue;
        final name = p.basename(entity.path);
        final isApk = name.endsWith('.apk') && name != keepApkName;
        final isStalePart = name.endsWith('.apk.part') && name != keepPartName;
        if (isApk || isStalePart) {
          try {
            await entity.delete();
          } catch (_) {
            // Another process may hold or have deleted the stale file.
          }
        }
      }
    } catch (_) {
      // Directory listing cleanup is strictly best-effort.
    }
  }
}
