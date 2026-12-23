import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/testing.dart';
import 'package:turna/application/update/native_update_service.dart';
import 'package:turna/service/remote_update/native_package_downloader.dart';
import 'package:turna/service/remote_update/package_installer_channel.dart';

class FakeDownloader extends NativePackageDownloader {
  FakeDownloader({required this.dir})
      : super(
          httpClient:
              MockClient((_) async => throw StateError('no http in fake')),
          directoryProvider: () async => dir,
        );

  final Directory dir;

  Future<File> Function({
    required String downloadUrl,
    required String expectedSha256,
    required int expectedSizeBytes,
    Future<Map<String, String>> Function()? authHeadersProvider,
    void Function(double progress)? onProgress,
    bool Function()? shouldCancel,
  })? onDownload;

  final List<Map<String, Object?>> calls = <Map<String, Object?>>[];

  @override
  Future<File> download({
    required String downloadUrl,
    required String expectedSha256,
    required int expectedSizeBytes,
    Future<Map<String, String>> Function()? authHeadersProvider,
    void Function(double progress)? onProgress,
    bool Function()? shouldCancel,
  }) async {
    calls.add(<String, Object?>{
      'downloadUrl': downloadUrl,
      'expectedSha256': expectedSha256,
      'expectedSizeBytes': expectedSizeBytes,
    });
    final impl = onDownload;
    if (impl != null) {
      return impl(
        downloadUrl: downloadUrl,
        expectedSha256: expectedSha256,
        expectedSizeBytes: expectedSizeBytes,
        authHeadersProvider: authHeadersProvider,
        onProgress: onProgress,
        shouldCancel: shouldCancel,
      );
    }
    onProgress?.call(1.0);
    final f = File('${dir.path}/${localApkFileName(expectedSha256)}');
    await f.writeAsBytes(List<int>.filled(expectedSizeBytes, 1));
    return f;
  }
}

class FakeInstaller implements PackageInstallerApi {
  bool canInstall = true;
  bool openSettingsResult = true;
  bool installResult = true;
  Object? installError;

  int canInstallCalls = 0;
  int openSettingsCalls = 0;
  final List<Map<String, String>> installCalls = <Map<String, String>>[];

  @override
  bool get isAndroidPlatform => true;

  @override
  Future<int?> getSdkInt() async => 34;

  @override
  Future<bool> canRequestInstall() async {
    canInstallCalls++;
    return canInstall;
  }

  @override
  Future<bool> openInstallPermissionSettings() async {
    openSettingsCalls++;
    return openSettingsResult;
  }

  @override
  Future<bool> installApk({
    required String path,
    required String sha256,
    required String expectedPackage,
    required String expectedCertSha256,
  }) async {
    installCalls.add(<String, String>{
      'path': path,
      'sha256': sha256,
      'expectedPackage': expectedPackage,
      'expectedCertSha256': expectedCertSha256,
    });
    if (installError != null) throw installError!;
    return installResult;
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory tempDir;
  late FakeDownloader downloader;
  late FakeInstaller installer;
  late int currentBuild;
  late List<Uri> launchedUrls;

  setUp(() async {
    tempDir = await Directory.systemTemp.createTemp('native_update_test_');
    downloader = FakeDownloader(dir: tempDir);
    installer = FakeInstaller();
    currentBuild = 5;
    launchedUrls = <Uri>[];
  });

  tearDown(() async {
    if (await tempDir.exists()) await tempDir.delete(recursive: true);
  });

  NativeUpdateService makeService({
    bool launcherResult = true,
    Future<Map<String, String>> Function()? authHeadersProvider,
  }) {
    return NativeUpdateService(
      downloader: downloader,
      installer: installer,
      currentBuildNumber: () => currentBuild,
      urlLauncher: (uri) async {
        launchedUrls.add(uri);
        return launcherResult;
      },
      authHeadersProvider: authHeadersProvider,
    );
  }

  Map<String, dynamic> apkDirective({String? sha}) {
    final effectiveSha = sha ?? ('a' * 64);
    return <String, dynamic>{
      'rolloutId': 'native-r1',
      'mode': 'apk',
      'buildNumber': 10,
      'versionName': '2.0.0',
      'apkSha256': effectiveSha,
      'sizeBytes': 2048,
      'downloadUrl': 'https://updates.example.com/native/$effectiveSha.apk',
      'packageName': 'me.dsdogs.turna',
      'signingCertSha256': 'b' * 64,
      'mandatory': true,
    };
  }

  test('satisfied when current build >= target build, emitted once', () async {
    currentBuild = 12;
    final service = makeService();
    var notifyCount = 0;
    service.addListener(() => notifyCount++);

    final directive = <String, dynamic>{
      'rolloutId': 'r-sat',
      'mode': 'apk',
      'buildNumber': 10,
      'apkSha256': 'a' * 64,
    };
    await service.handleDirective(directive);
    expect(service.status, 'satisfied');
    expect(service.targetBuildNumber, 10);
    expect(downloader.calls, isEmpty);
    expect(service.takePendingStatus(), <String, dynamic>{
      'rolloutId': 'r-sat',
      'state': 'satisfied',
    });
    expect(service.takePendingStatus(), isNull);

    final countAfterFirst = notifyCount;
    await service.handleDirective(directive);
    expect(service.takePendingStatus(), isNull);
    expect(notifyCount, countAfterFirst);
  });

  test('store directive stays idle until user opens store; https only',
      () async {
    final service = makeService();
    await service.handleDirective(<String, dynamic>{
      'rolloutId': 'r-store',
      'mode': 'store',
      'buildNumber': 20,
      'storeUrl': 'https://apps.example.com/detail?id=turna',
    });
    expect(service.status, 'store_available');
    expect(launchedUrls, isEmpty);

    // Non-HTTPS storeUrl is rejected without launching.
    await service.handleDirective(<String, dynamic>{
      'rolloutId': 'r-store',
      'mode': 'store',
      'buildNumber': 20,
      'storeUrl': 'http://apps.example.com/detail',
    });
    expect(await service.openStore(), isFalse);
    expect(launchedUrls, isEmpty);

    await service.handleDirective(<String, dynamic>{
      'rolloutId': 'r-store',
      'mode': 'store',
      'buildNumber': 20,
      'storeUrl': 'https://apps.example.com/detail',
    });
    expect(await service.openStore(), isTrue);
    expect(service.status, 'native_store_opened');
    expect(launchedUrls.single.scheme, 'https');
    expect(service.takePendingStatus(), <String, dynamic>{
      'rolloutId': 'r-store',
      'state': 'native_store_opened',
    });
  });

  test(
      'apk download is manual and success exposes ready_to_install + pending once',
      () async {
    final service = makeService();
    final sha = 'c' * 64;
    downloader.onDownload = ({
      required String downloadUrl,
      required String expectedSha256,
      required int expectedSizeBytes,
      authHeadersProvider,
      onProgress,
      shouldCancel,
    }) async {
      onProgress?.call(0.4);
      onProgress?.call(1.0);
      final f = File(
          '${downloader.dir.path}/${downloader.localApkFileName(expectedSha256)}');
      await f.writeAsBytes(List<int>.filled(expectedSizeBytes, 7));
      return f;
    };

    await service.handleDirective(apkDirective(sha: sha));
    expect(service.status, 'available');
    expect(service.needsUserDownload, isTrue);
    expect(service.mandatory, isTrue);
    expect(service.versionName, '2.0.0');
    expect(service.readyToInstall, isFalse);
    expect(downloader.calls, isEmpty,
        reason: 'handleDirective must not auto-download');

    await service.startDownload();
    expect(service.status, 'ready_to_install');
    expect(service.readyToInstall, isTrue);
    expect(service.needsUserDownload, isFalse);
    expect(service.progress, 1.0);
    expect(service.downloadedApk, isNotNull);
    expect(await service.findDownloadedApk(), isNotNull);
    expect(service.takePendingStatus(), <String, dynamic>{
      'rolloutId': 'native-r1',
      'state': 'ready_to_install',
    });
    expect(service.takePendingStatus(), isNull);
  });

  test('download failure reports failed with errorCode', () async {
    final service = makeService();
    downloader.onDownload = ({
      required String downloadUrl,
      required String expectedSha256,
      required int expectedSizeBytes,
      authHeadersProvider,
      onProgress,
      shouldCancel,
    }) async {
      throw const NativePackageDownloadException('sha256Mismatch');
    };

    await service.handleDirective(apkDirective());
    await service.startDownload();
    expect(service.status, 'failed');
    expect(service.errorCode, 'sha256Mismatch');
    expect(service.takePendingStatus(), <String, dynamic>{
      'rolloutId': 'native-r1',
      'state': 'failed',
      'errorCode': 'sha256Mismatch',
    });
  });

  test('install permission denied opens settings without calling installApk',
      () async {
    final service = makeService();
    installer.canInstall = false;
    await service.handleDirective(apkDirective());
    await service.startDownload();
    expect(service.status, 'ready_to_install');
    service.takePendingStatus();

    await service.installNow();
    expect(installer.openSettingsCalls, 1);
    expect(installer.installCalls, isEmpty);
    expect(service.status, 'ready_to_install');
    expect(service.takePendingStatus(), isNull);
  });

  test('install success reports native_install_intent with verified args',
      () async {
    final service = makeService();
    await service.handleDirective(apkDirective());
    await service.startDownload();
    service.takePendingStatus();

    await service.installNow();
    expect(service.status, 'native_install_intent');
    expect(installer.installCalls.single['sha256'], 'a' * 64);
    expect(installer.installCalls.single['expectedPackage'], 'me.dsdogs.turna');
    expect(installer.installCalls.single['expectedCertSha256'], 'b' * 64);
    expect(service.takePendingStatus(), <String, dynamic>{
      'rolloutId': 'native-r1',
      'state': 'native_install_intent',
    });
  });

  test('PlatformException SHA256_MISMATCH marks failed with native code',
      () async {
    final service = makeService();
    installer.installError =
        PlatformException(code: 'SHA256_MISMATCH', message: 'hash');
    await service.handleDirective(apkDirective());
    await service.startDownload();
    service.takePendingStatus();

    await service.installNow();
    expect(service.status, 'failed');
    expect(service.errorCode, 'SHA256_MISMATCH');
    expect(service.takePendingStatus(), <String, dynamic>{
      'rolloutId': 'native-r1',
      'state': 'failed',
      'errorCode': 'SHA256_MISMATCH',
    });
  });

  test('null directive cancels and deletes cached .apk files', () async {
    final service = makeService();
    await service.handleDirective(apkDirective());
    await service.startDownload();
    final otherApk = File('${tempDir.path}/${'f' * 64}.apk')
      ..writeAsBytesSync(<int>[1, 2, 3]);
    final shaFile = File('${tempDir.path}/${'a' * 64}.apk');
    expect(await shaFile.exists(), isTrue);
    expect(await otherApk.exists(), isTrue);
    service.takePendingStatus();

    await service.handleDirective(null);
    expect(service.status, 'idle');
    expect(service.directive, isNull);
    expect(service.downloadedApk, isNull);
    expect(await shaFile.exists(), isFalse);
    expect(await otherApk.exists(), isFalse);
    expect(service.takePendingStatus(), isNull);
  });

  test('PackageInstallerChannel invokes exact channel methods', () async {
    const channel = MethodChannel('turna/package_installer');
    final calls = <MethodCall>[];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
      calls.add(call);
      switch (call.method) {
        case 'getDeviceInfo':
          return <String, Object?>{'sdkInt': 34};
        case 'canRequestInstall':
          return true;
        case 'openInstallPermissionSettings':
          return true;
        case 'installApk':
          throw PlatformException(code: 'CERT_MISMATCH', message: 'cert');
        default:
          return null;
      }
    });
    addTearDown(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null);
    });

    final api = PackageInstallerChannel(channel: channel);
    expect(await api.getSdkInt(), 34);
    expect(await api.canRequestInstall(), isTrue);
    expect(await api.openInstallPermissionSettings(), isTrue);
    expect(
      () => api.installApk(
        path: '/data/user/0/me.dsdogs.turna/files/update_packages/a.apk',
        sha256: 'a' * 64,
        expectedPackage: 'me.dsdogs.turna',
        expectedCertSha256: 'b' * 64,
      ),
      throwsA(isA<PlatformException>()
          .having((e) => e.code, 'code', 'CERT_MISMATCH')),
    );
    expect(calls.map((c) => c.method).toList(), <String>[
      'getDeviceInfo',
      'canRequestInstall',
      'openInstallPermissionSettings',
      'installApk',
    ]);
    expect(calls.last.arguments, isA<Map<Object?, Object?>>());
  });
}
