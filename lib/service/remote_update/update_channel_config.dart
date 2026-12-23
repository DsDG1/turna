import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart' show kDebugMode;
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

/// Public keys compiled into the shell, format `keyId:base64,keyId:base64`.
const String kUpdatePublicKeysDefine =
    String.fromEnvironment('TURNA_UPDATE_PUBLIC_KEYS');

/// Compile-time endpoints for fixed release channels. Dev channel endpoints
/// are also editable at runtime (when dev editing is allowed) and persisted
/// under [LocalStateKeys.updateEndpoint].
class UpdateEndpoints {
  const UpdateEndpoints({
    this.prod,
    this.staging,
    this.dev,
    this.devEditingEnabled = false,
  });

  final String? prod;
  final String? staging;
  final String? dev;
  final bool devEditingEnabled;

  factory UpdateEndpoints.fromEnvironment() {
    const prod = String.fromEnvironment('TURNA_UPDATE_ENDPOINT_PROD');
    const staging = String.fromEnvironment('TURNA_UPDATE_ENDPOINT_STAGING');
    const dev = String.fromEnvironment('TURNA_UPDATE_ENDPOINT_DEV');
    const enableDevEdits = bool.fromEnvironment('TURNA_UPDATE_ENABLE_DEV');
    return UpdateEndpoints(
      prod: _nonEmpty(prod),
      staging: _nonEmpty(staging),
      dev: _nonEmpty(dev),
      devEditingEnabled: enableDevEdits,
    );
  }

  bool get devEditingAllowed => devEditingEnabled || kDebugMode;

  String? forChannel(ReleaseChannel channel) => switch (channel) {
        ReleaseChannel.prod => prod,
        ReleaseChannel.staging => staging,
        ReleaseChannel.dev => dev,
      };

  static String? _nonEmpty(String value) =>
      value.trim().isEmpty ? null : value.trim();
}

class UpdateChannelSettings {
  const UpdateChannelSettings({
    required this.channel,
    required this.endpoint,
    required this.deviceId,
    required this.autoApply,
  });

  final ReleaseChannel channel;
  final String? endpoint;
  final String deviceId;
  final bool autoApply;
}

/// Reads and persists device-local update channel settings.
class UpdateChannelConfigStore {
  UpdateChannelConfigStore(this._prefs, {UpdateEndpoints? endpoints})
      : _endpoints = endpoints ?? UpdateEndpoints.fromEnvironment();

  final AppPrefs _prefs;
  final UpdateEndpoints _endpoints;
  String? _cachedDeviceId;

  UpdateEndpoints get endpoints => _endpoints;

  ReleaseChannel loadChannel() {
    final raw = _prefs.preferences
        .getString(
          LocalStateKeys.updateChannel,
          defaultValue: ReleaseChannel.prod.id,
        )
        .getValue();
    return ReleaseChannel.tryParse(raw) ?? ReleaseChannel.prod;
  }

  Future<void> saveChannel(ReleaseChannel channel) async {
    await _prefs.setString(LocalStateKeys.updateChannel, channel.id);
  }

  /// Effective base endpoint for [channel], or `null` when unavailable.
  String? loadEndpoint(ReleaseChannel channel) {
    if (channel == ReleaseChannel.dev && _endpoints.devEditingAllowed) {
      final stored = storedDevEndpoint();
      if (stored != null) return stored;
    }
    return _endpoints.forChannel(channel);
  }

  String? storedDevEndpoint() {
    final stored = _prefs.preferences
        .getString(LocalStateKeys.updateEndpoint, defaultValue: '')
        .getValue()
        .trim();
    return stored.isEmpty ? null : stored;
  }

  /// Validates and persists the dev endpoint. Empty input clears it.
  Future<void> saveDevEndpoint(String raw) async {
    if (!_endpoints.devEditingAllowed) {
      throw StateError('Dev update endpoint editing is disabled');
    }
    final trimmed = raw.trim().replaceAll(RegExp(r'/+$'), '');
    if (trimmed.isEmpty) {
      await _prefs.setString(LocalStateKeys.updateEndpoint, '');
      return;
    }
    UpdateUrlPolicy(allowInsecureHttp: _endpoints.devEditingAllowed)
        .resolve(trimmed);
    await _prefs.setString(LocalStateKeys.updateEndpoint, trimmed);
  }

  bool loadAutoApply() => _prefs.preferences
      .getBool(LocalStateKeys.updateAutoApply, defaultValue: true)
      .getValue();

  Future<void> saveAutoApply(bool value) async {
    await _prefs.setBool(LocalStateKeys.updateAutoApply, value: value);
  }

  String deviceId() {
    final stored = _prefs.preferences
        .getString(LocalStateKeys.updateDeviceId, defaultValue: '')
        .getValue();
    if (RegExp(r'^[A-Za-z0-9_-]{8,64}$').hasMatch(stored)) return stored;
    final cached = _cachedDeviceId;
    if (cached != null) return cached;
    final rng = Random.secure();
    final generated = List<String>.generate(
      16,
      (_) => rng.nextInt(256).toRadixString(16).padLeft(2, '0'),
    ).join();
    _cachedDeviceId = generated;
    unawaited(_prefs.setString(LocalStateKeys.updateDeviceId, generated));
    return generated;
  }

  DateTime? loadLastCheckAt() {
    final raw = _prefs.preferences
        .getString(LocalStateKeys.updateLastCheckAt, defaultValue: '')
        .getValue();
    return raw.isEmpty ? null : DateTime.tryParse(raw);
  }

  Future<void> saveLastCheckAt(DateTime time) async {
    await _prefs.setString(
      LocalStateKeys.updateLastCheckAt,
      time.toUtc().toIso8601String(),
    );
  }

  UpdateChannelSettings loadSettings() {
    final channel = loadChannel();
    return UpdateChannelSettings(
      channel: channel,
      endpoint: loadEndpoint(channel),
      deviceId: deviceId(),
      autoApply: loadAutoApply(),
    );
  }

  /// Manifest URL for [channel], or `null` when no endpoint is configured.
  Uri? manifestUri(ReleaseChannel channel, {String? endpointOverride}) {
    final base = endpointOverride?.trim().isNotEmpty == true
        ? endpointOverride!.trim()
        : loadEndpoint(channel);
    if (base == null || base.isEmpty) return null;
    final normalized = base.replaceAll(RegExp(r'/+$'), '');
    final path = channel == ReleaseChannel.dev
        ? '$normalized/${channel.id}/${deviceId()}/release.json'
        : '$normalized/${channel.id}/release.json';
    return Uri.tryParse(path);
  }
}
