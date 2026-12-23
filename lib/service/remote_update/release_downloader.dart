import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:http/http.dart' as http;
import 'package:turna/service/remote_update/update_url_policy.dart';

typedef UpdateDownloadProgress = void Function(
    int receivedBytes, int totalBytes);

class UpdateDownloadException implements Exception {
  const UpdateDownloadException(this.message, {this.cause});

  final String message;
  final Object? cause;

  @override
  String toString() => cause == null
      ? 'UpdateDownloadException: $message'
      : 'UpdateDownloadException: $message ($cause)';
}

class DownloadedBytes {
  const DownloadedBytes({
    required this.uri,
    required this.bytes,
    this.etag,
    this.notModified = false,
  });

  final Uri uri;
  final List<int> bytes;
  final String? etag;
  final bool notModified;
}

/// Bounded HTTP downloader shared by course OTA and the release engine.
///
/// It owns manual redirect handling (because every hop must pass the same URL
/// policy), per-request timeouts, byte caps and streamed progress. The caller
/// owns the [http.Client].
class ReleaseDownloader {
  ReleaseDownloader({
    required http.Client client,
    UpdateUrlPolicy urlPolicy = const UpdateUrlPolicy(),
    Duration requestTimeout = const Duration(seconds: 30),
  })  : _client = client,
        _urlPolicy = urlPolicy,
        _requestTimeout = requestTimeout;

  final http.Client _client;
  final UpdateUrlPolicy _urlPolicy;
  final Duration _requestTimeout;

  Future<DownloadedBytes> getBytes(
    Uri uri, {
    required int limit,
    Map<String, String>? headers,
  }) async {
    final fetched = await _send(
      uri,
      headers: headers,
      acceptNotModified: true,
    );
    final response = fetched.response;
    if (response.statusCode == HttpStatus.notModified) {
      await response.stream.drain<void>();
      return DownloadedBytes(
        uri: fetched.uri,
        bytes: const [],
        etag: response.headers[HttpHeaders.etagHeader],
        notModified: true,
      );
    }
    return _readBounded(response, fetched.uri, limit);
  }

  /// Fetches exact raw response bytes for [uri] without `If-None-Match` or
  /// conditional 304 handling. Redirect and URL-policy checks still apply.
  Future<DownloadedBytes> getRawBytes(
    Uri uri, {
    required int limit,
    Map<String, String>? headers,
  }) async {
    final fetched = await _send(
      uri,
      headers: headers,
      acceptNotModified: false,
    );
    return _readBounded(fetched.response, fetched.uri, limit);
  }

  Future<DownloadedBytes> _readBounded(
    http.StreamedResponse response,
    Uri uri,
    int limit,
  ) async {
    if (response.contentLength != null && response.contentLength! > limit) {
      await response.stream.drain<void>();
      throw const UpdateDownloadException('更新清单过大');
    }
    final bytes = BytesBuilder(copy: false);
    await for (final chunk in response.stream) {
      bytes.add(chunk);
      if (bytes.length > limit) {
        throw const UpdateDownloadException('更新清单过大');
      }
    }
    return DownloadedBytes(
      uri: uri,
      bytes: bytes.takeBytes(),
      etag: response.headers[HttpHeaders.etagHeader],
    );
  }

  Future<Uri> downloadToFile(
    Uri uri,
    File destination, {
    required int expectedTotal,
    required int maxBytes,
    UpdateDownloadProgress? onProgress,
  }) async {
    final fetched = await _send(uri);
    final response = fetched.response;
    final contentLength = response.contentLength;
    final total = expectedTotal > 0
        ? expectedTotal
        : (contentLength != null && contentLength > 0 ? contentLength : 0);
    if (total > maxBytes ||
        (expectedTotal > 0 &&
            contentLength != null &&
            contentLength >= 0 &&
            contentLength != expectedTotal)) {
      await response.stream.drain<void>();
      throw const UpdateDownloadException('更新包大小与清单或下载限制不一致');
    }
    final sink = destination.openWrite();
    var received = 0;
    try {
      await for (final chunk in response.stream) {
        received += chunk.length;
        if (received > maxBytes ||
            (expectedTotal > 0 && received > expectedTotal)) {
          throw const UpdateDownloadException('更新包超过清单声明的大小');
        }
        sink.add(chunk);
        onProgress?.call(received, total);
      }
      await sink.flush();
      await sink.close();
    } catch (_) {
      try {
        await sink.close();
      } catch (_) {
        // Best-effort cleanup after the original transport failure.
      }
      rethrow;
    }
    if (expectedTotal > 0 && received != expectedTotal) {
      throw const UpdateDownloadException('更新包下载不完整');
    }
    if (contentLength != null &&
        contentLength >= 0 &&
        received != contentLength) {
      throw const UpdateDownloadException('更新包下载不完整');
    }
    return fetched.uri;
  }

  Future<({http.StreamedResponse response, Uri uri})> _send(
    Uri initial, {
    Map<String, String>? headers,
    bool acceptNotModified = false,
  }) async {
    var uri = initial;
    for (var redirects = 0; redirects <= 5; redirects++) {
      uri = _urlPolicy.resolve(uri.toString());
      final request = http.Request('GET', uri)..followRedirects = false;
      if (headers != null) request.headers.addAll(headers);
      final response = await _client.send(request).timeout(_requestTimeout);
      if (UpdateUrlPolicy.isRedirect(response.statusCode)) {
        if (redirects == 5) {
          await response.stream.drain<void>();
          throw const UpdateDownloadException('更新下载重定向次数过多');
        }
        final location = response.headers[HttpHeaders.locationHeader];
        if (location == null) {
          await response.stream.drain<void>();
          throw const UpdateDownloadException('更新下载重定向缺少目标地址');
        }
        await response.stream.drain<void>();
        uri = _urlPolicy.resolve(location, base: uri);
        continue;
      }
      if (acceptNotModified && response.statusCode == HttpStatus.notModified) {
        return (response: response, uri: uri);
      }
      if (response.statusCode < 200 || response.statusCode >= 300) {
        await response.stream.drain<void>();
        throw UpdateDownloadException(
          '更新下载失败（HTTP ${response.statusCode}）',
        );
      }
      return (response: response, uri: uri);
    }
    throw StateError('unreachable');
  }
}
