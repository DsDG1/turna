import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:crypto/crypto.dart' as crypto;
import 'package:flutter/foundation.dart' show kDebugMode;
import 'package:http/http.dart' as http;
import 'package:turna/domain/repositories/i_credential_store.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

/// Failure raised by enrollment, sync or receipt HTTP calls.
class UpdateSyncException implements Exception {
  const UpdateSyncException(
    this.message, {
    this.statusCode,
    this.code,
    this.cause,
  });

  final String message;
  final int? statusCode;
  final String? code;
  final Object? cause;

  @override
  String toString() {
    final buffer = StringBuffer('UpdateSyncException: $message');
    if (statusCode != null) buffer.write(' (status=$statusCode');
    if (code != null) buffer.write(' code=$code');
    if (statusCode != null) buffer.write(')');
    return buffer.toString();
  }
}

/// Raised when no update endpoint is configured for the selected channel.
class SyncNotConfiguredException extends UpdateSyncException {
  // ignore: use_super_parameters -- code is fixed by this subtype.
  const SyncNotConfiguredException([
    String message = 'Update endpoint is not configured',
  ]) : super(message, code: 'not_configured');
}

/// Authenticated HTTP client for device enrollment, sync and receipt upload.
///
/// Tokens are stored per-endpoint in [ICredentialStore] under
/// `turna.update.syncToken.<sha256(base)[0..16]>` and cached in memory so
/// non-persistent (session-only) credential stores still work within a run.
/// Only per-key `delete` is ever used — never `deleteAll`.
class UpdateSyncClient {
  UpdateSyncClient({
    required http.Client httpClient,
    required UpdateChannelConfigStore channelConfig,
    required ICredentialStore credentialStore,
    required AppPrefs prefs,
    Duration timeout = const Duration(seconds: 8),
    Duration receiptsTimeout = const Duration(seconds: 5),
    String Function()? endpointOverrideForTesting,
  })  : _httpClient = httpClient,
        _channelConfig = channelConfig,
        _credentialStore = credentialStore,
        _prefs = prefs,
        _timeout = timeout,
        _receiptsTimeout = receiptsTimeout,
        _endpointOverrideForTesting = endpointOverrideForTesting;

  final http.Client _httpClient;
  final UpdateChannelConfigStore _channelConfig;
  final ICredentialStore _credentialStore;
  final AppPrefs _prefs;
  final Duration _timeout;
  final Duration _receiptsTimeout;
  final String Function()? _endpointOverrideForTesting;

  final Random _rng = Random.secure();
  String? _memoryToken;
  String? _memoryTokenKey;
  String? _memoryTokenDeviceId;

  static final RegExp _syncDeviceIdPattern = RegExp(r'^[a-f0-9]{32}$');

  String? get cachedTokenForTesting => _memoryToken;

  /// Normalized base endpoint (no trailing slashes) for [channel].
  String normalizedEndpoint({ReleaseChannel? channel}) {
    final override = _endpointOverrideForTesting?.call();
    final raw = (override != null && override.trim().isNotEmpty)
        ? override.trim()
        : _channelConfig.loadEndpoint(channel ?? _channelConfig.loadChannel());
    if (raw == null || raw.trim().isEmpty) {
      throw const SyncNotConfiguredException();
    }
    final base = raw.trim().replaceAll(RegExp(r'/+$'), '');
    // Validate base itself against URL policy early.
    _validateApiUri(base);
    return base;
  }

  /// Enroll endpoint URI: `<base>/api/v1/devices/enroll`.
  Uri enrollUri({ReleaseChannel? channel}) =>
      _apiUri(normalizedEndpoint(channel: channel), '/api/v1/devices/enroll');

  /// Sync endpoint URI: `<base>/api/v1/sync`.
  Uri syncUri({ReleaseChannel? channel}) =>
      _apiUri(normalizedEndpoint(channel: channel), '/api/v1/sync');

  /// Receipts endpoint URI: `<base>/api/v1/receipts`.
  Uri receiptsUri({ReleaseChannel? channel}) =>
      _apiUri(normalizedEndpoint(channel: channel), '/api/v1/receipts');

  /// Resolves `<base>/<relativePath>` through the sync URL policy.
  Uri? endpointApiUri(String relativePath, {ReleaseChannel? channel}) {
    try {
      return _apiUri(
        normalizedEndpoint(channel: channel),
        '/${relativePath.replaceFirst(RegExp('^/+'), '')}',
      );
    } on UpdateSyncException {
      return null;
    }
  }

  /// Returns the persistent or session-scoped sync device id (32 lowercase hex).
  Future<String> syncDeviceId() async {
    final raw = _prefs.preferences
        .getString(LocalStateKeys.updateSyncDeviceId, defaultValue: '')
        .getValue();
    if (_syncDeviceIdPattern.hasMatch(raw)) return raw;
    final fallback = _channelConfig.deviceId();
    final next =
        _syncDeviceIdPattern.hasMatch(fallback) ? fallback : _randomHex(16);
    await _prefs.setString(LocalStateKeys.updateSyncDeviceId, next);
    return next;
  }

  /// Ensures this device holds a Bearer token for the current endpoint.
  Future<void> ensureEnrolled({ReleaseChannel? channel}) =>
      _ensureEnrolled(channel: channel);

  Future<String> _ensureEnrolled({ReleaseChannel? channel}) async {
    final base = normalizedEndpoint(channel: channel);
    final tokenKey = _tokenStorageKey(base);
    var deviceId = await syncDeviceId();
    if (_memoryToken != null &&
        _memoryTokenKey == tokenKey &&
        _memoryTokenDeviceId == deviceId) {
      return _memoryToken!;
    }
    String? existing;
    try {
      existing = await _credentialStore.read(tokenKey);
    } catch (_) {
      existing = null;
    }
    if (existing != null && existing.length >= 32 && existing.length <= 128) {
      _memoryToken = existing;
      _memoryTokenKey = tokenKey;
      _memoryTokenDeviceId = deviceId;
      return existing;
    }

    var token = _randomToken();
    var response = await _postEnroll(
      base: base,
      deviceId: deviceId,
      token: token,
      channel: channel,
    );

    if (response.statusCode == 409 &&
        response.body.contains('device_id_conflict')) {
      deviceId = _randomHex(16);
      await _prefs.setString(LocalStateKeys.updateSyncDeviceId, deviceId);
      token = _randomToken();
      response = await _postEnroll(
        base: base,
        deviceId: deviceId,
        token: token,
        channel: channel,
      );
    }

    if (response.statusCode != 200 && response.statusCode != 201) {
      throw UpdateSyncException(
        'Device enrollment failed',
        statusCode: response.statusCode,
        code: _extractErrorCode(response.body),
      );
    }
    await _storeToken(tokenKey, token, deviceId);
    return token;
  }

  /// POSTs `<base>/api/v1/sync` with Bearer auth and single-401 re-enrollment.
  Future<Map<String, dynamic>> sync(
    Map<String, dynamic> body, {
    ReleaseChannel? channel,
  }) async {
    final base = normalizedEndpoint(channel: channel);
    final tokenKey = _tokenStorageKey(base);
    var token = await _ensureEnrolled(channel: channel);
    final payload = Map<String, dynamic>.from(body);
    payload['deviceId'] = await syncDeviceId();
    final encoded = jsonEncode(payload);
    final uri = syncUri(channel: channel);

    Future<http.Response> send(String bearerToken) => _guardNetwork(
          () => _httpClient
              .post(
                uri,
                headers: <String, String>{
                  'Authorization': 'Bearer $bearerToken',
                  'Content-Type': 'application/json',
                },
                body: encoded,
              )
              .timeout(_timeout),
        );

    var response = await send(token);
    if (response.statusCode == 401) {
      await _invalidateToken(tokenKey, base);
      token = await _ensureEnrolled(channel: channel);
      response = await send(token);
    }

    if (response.statusCode < 200 || response.statusCode >= 300) {
      throw UpdateSyncException(
        'Sync request failed',
        statusCode: response.statusCode,
        code: _extractErrorCode(response.body),
      );
    }
    final Object? decoded;
    try {
      decoded = jsonDecode(utf8.decode(response.bodyBytes));
    } on FormatException catch (error) {
      throw FormatException(
          'Sync response is not valid JSON: ${error.message}');
    }
    if (decoded is! Map) {
      throw const FormatException('Sync response must be a JSON object');
    }
    final result = <String, dynamic>{};
    for (final entry in decoded.entries) {
      if (entry.key is! String) {
        throw const FormatException(
            'Sync response object keys must be strings');
      }
      result[entry.key as String] = entry.value;
    }
    return result;
  }

  /// Uploads progress/terminal receipts to `<base>/api/v1/receipts`.
  ///
  /// Returns the server's `acceptedIds`. Non-2xx responses throw
  /// [UpdateSyncException] so callers retain their local outbox.
  Future<List<String>> postReceipts({
    List<Map<String, dynamic>> reports = const <Map<String, dynamic>>[],
    Map<String, dynamic>? codePatchState,
    Map<String, dynamic>? nativeUpdateState,
    int? currentPatch,
    int? nextPatch,
    ReleaseChannel? channel,
  }) async {
    final base = normalizedEndpoint(channel: channel);
    final tokenKey = _tokenStorageKey(base);
    var token = await _ensureEnrolled(channel: channel);
    final payload = <String, dynamic>{
      'deviceId': await syncDeviceId(),
      'reports': reports,
      if (codePatchState != null) 'codePatchState': codePatchState,
      if (nativeUpdateState != null) 'nativeUpdateState': nativeUpdateState,
      if (currentPatch != null) 'currentPatch': currentPatch,
      if (nextPatch != null) 'nextPatch': nextPatch,
    };
    final encoded = jsonEncode(payload);
    final uri = receiptsUri(channel: channel);

    Future<http.Response> send(String bearerToken) => _guardNetwork(
          () => _httpClient
              .post(
                uri,
                headers: <String, String>{
                  'Authorization': 'Bearer $bearerToken',
                  'Content-Type': 'application/json',
                },
                body: encoded,
              )
              .timeout(_receiptsTimeout),
        );

    var response = await send(token);
    if (response.statusCode == 401) {
      await _invalidateToken(tokenKey, base);
      token = await _ensureEnrolled(channel: channel);
      response = await send(token);
    }
    if (response.statusCode < 200 || response.statusCode >= 300) {
      throw UpdateSyncException(
        'Receipt upload failed',
        statusCode: response.statusCode,
        code: _extractErrorCode(response.body),
      );
    }
    final Object? decoded;
    try {
      decoded = jsonDecode(utf8.decode(response.bodyBytes));
    } on FormatException catch (error) {
      throw FormatException(
          'Receipt response is not valid JSON: ${error.message}');
    }
    if (decoded is! Map) {
      throw const FormatException('Receipt response must be a JSON object');
    }
    final accepted = decoded['acceptedIds'];
    if (accepted is! List) return const <String>[];
    return List<String>.unmodifiable(accepted.whereType<String>());
  }

  /// Bearer headers for authenticated artifact downloads (e.g. APKs).
  Future<Map<String, String>> authHeaders({ReleaseChannel? channel}) async {
    final token = await _ensureEnrolled(channel: channel);
    return <String, String>{'Authorization': 'Bearer $token'};
  }

  Future<http.Response> _postEnroll({
    required String base,
    required String deviceId,
    required String token,
    ReleaseChannel? channel,
  }) {
    final uri = enrollUri(channel: channel);
    return _guardNetwork(
      () => _httpClient
          .post(
            uri,
            headers: const <String, String>{
              'Content-Type': 'application/json',
            },
            body: jsonEncode(<String, dynamic>{
              'deviceId': deviceId,
              'token': token,
              'platform': Platform.operatingSystem,
            }),
          )
          .timeout(_timeout),
    );
  }

  Future<http.Response> _guardNetwork(
    Future<http.Response> Function() run,
  ) async {
    try {
      return await run();
    } on UpdateSyncException {
      rethrow;
    } catch (error) {
      throw UpdateSyncException('Update network request failed', cause: error);
    }
  }

  Future<void> _storeToken(
    String tokenKey,
    String token,
    String deviceId,
  ) async {
    _memoryToken = token;
    _memoryTokenKey = tokenKey;
    _memoryTokenDeviceId = deviceId;
    try {
      await _credentialStore.write(tokenKey, token);
    } catch (_) {
      // Session-only fallback stores may reject persistence; memory copy works.
    }
  }

  Future<void> _invalidateToken(String tokenKey, String base) async {
    _memoryToken = null;
    _memoryTokenKey = null;
    _memoryTokenDeviceId = null;
    try {
      await _credentialStore.delete(tokenKey);
    } catch (_) {
      // Best-effort token removal.
    }
  }

  String _tokenStorageKey(String base) {
    final digest = crypto.sha256.convert(utf8.encode(base)).toString();
    return 'turna.update.syncToken.${digest.substring(0, 16)}';
  }

  String _randomHex(int byteCount) {
    return List<String>.generate(
      byteCount,
      (_) => _rng.nextInt(256).toRadixString(16).padLeft(2, '0'),
    ).join();
  }

  String _randomToken() {
    final bytes = List<int>.generate(32, (_) => _rng.nextInt(256));
    return base64Url.encode(bytes).replaceAll('=', '');
  }

  String? _extractErrorCode(String body) {
    try {
      final decoded = jsonDecode(body);
      if (decoded is Map) {
        final code = decoded['error'] ?? decoded['code'];
        if (code is String && code.length <= 80) return code;
      }
    } catch (_) {
      // Non-JSON error body.
    }
    return null;
  }

  Uri _apiUri(String base, String suffix) {
    final raw = '$base$suffix';
    return _validateApiUri(raw);
  }

  Uri _validateApiUri(String raw) {
    if (raw.contains('\\') ||
        raw.codeUnits.any((unit) => unit <= 32 || unit == 127)) {
      throw const UpdateSyncException('Invalid sync endpoint URL');
    }
    final Uri uri;
    try {
      uri = const UpdateUrlPolicy(allowInsecureHttp: true).resolve(raw);
    } on UpdateUrlException catch (error) {
      throw UpdateSyncException('Sync endpoint rejected by URL policy',
          cause: error);
    }
    // Stricter transport rule than UpdateUrlPolicy (which also allows private
    // LAN HTTP): cleartext HTTP is only permitted for debug loopback testing.
    final host = uri.host.replaceAll('[', '').replaceAll(']', '').toLowerCase();
    final isLoopback =
        host == '127.0.0.1' || host == 'localhost' || host == '::1';
    if (uri.scheme != 'https' &&
        !(kDebugMode && uri.scheme == 'http' && isLoopback)) {
      throw const UpdateSyncException('Sync endpoint must use HTTPS');
    }
    return uri;
  }
}
