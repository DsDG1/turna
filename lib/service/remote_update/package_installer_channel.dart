import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// Platform interface for the Android native APK package installer channel.
abstract interface class PackageInstallerApi {
  /// Whether this build runs on Android (where local APK install applies).
  bool get isAndroidPlatform;

  Future<int?> getSdkInt();

  Future<bool> canRequestInstall();

  Future<bool> openInstallPermissionSettings();

  Future<bool> installApk({
    required String path,
    required String sha256,
    required String expectedPackage,
    required String expectedCertSha256,
  });
}

/// MethodChannel bridge to `PackageInstallerChannel` on the Android side.
class PackageInstallerChannel implements PackageInstallerApi {
  PackageInstallerChannel({
    MethodChannel channel = const MethodChannel('turna/package_installer'),
  }) : _channel = channel;

  final MethodChannel _channel;

  @override
  bool get isAndroidPlatform =>
      !kIsWeb && defaultTargetPlatform == TargetPlatform.android;

  @override
  Future<int?> getSdkInt() async {
    try {
      final res = await _channel.invokeMethod<Object?>('getDeviceInfo');
      if (res is Map) {
        final sdk = res['sdkInt'];
        if (sdk is int) return sdk;
      }
      return null;
    } on MissingPluginException {
      // Non-Android host or engine without the native installer registered.
      return null;
    } on PlatformException {
      // Older or failing native handler: treat SDK as unknown.
      return null;
    }
  }

  @override
  Future<bool> canRequestInstall() async {
    try {
      return await _channel.invokeMethod<bool>('canRequestInstall') ?? false;
    } on MissingPluginException {
      // Channel not implemented on this platform.
      return false;
    } on PlatformException {
      // Conservative default when permission state cannot be read.
      return false;
    }
  }

  @override
  Future<bool> openInstallPermissionSettings() async {
    try {
      return await _channel
              .invokeMethod<bool>('openInstallPermissionSettings') ??
          false;
    } on MissingPluginException {
      // Channel not implemented on this platform.
      return false;
    } on PlatformException {
      // Settings activity could not be launched.
      return false;
    }
  }

  @override
  Future<bool> installApk({
    required String path,
    required String sha256,
    required String expectedPackage,
    required String expectedCertSha256,
  }) async {
    // PlatformException intentionally propagates so callers can read e.code
    // (BAD_ARGS, SHA256_MISMATCH, CERT_MISMATCH, INSTALL_FAILED, ...).
    return await _channel.invokeMethod<bool>(
          'installApk',
          <String, Object?>{
            'path': path,
            'sha256': sha256,
            'expectedPackage': expectedPackage,
            'expectedCertSha256': expectedCertSha256,
          },
        ) ??
        false;
  }
}
