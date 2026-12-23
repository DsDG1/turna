import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:package_info_plus/package_info_plus.dart';
import 'package:path/path.dart' as p;
import 'package:provider/provider.dart';
import 'package:turna/application/language_provider.dart';
import 'package:turna/application/update/code_patch_coordinator.dart';
import 'package:turna/application/update/foreground_update_coordinator.dart';
import 'package:turna/application/update/native_update_service.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/course_provider.dart';
import 'package:turna/domain/repositories/i_credential_store.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/service/content_ota/course_ota_service.dart';
import 'package:turna/service/remote_backup/remote_backup_busy_gate.dart';
import 'package:turna/service/remote_update/code_patch_client.dart';
import 'package:turna/service/remote_update/command_delivery_store.dart';
import 'package:turna/service/remote_update/ed25519_verifier.dart';
import 'package:turna/service/remote_update/native_package_downloader.dart';
import 'package:turna/service/remote_update/package_installer_channel.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/service/remote_update/update_sync_client.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/views/settings/components/primitives/settings_section.dart';
import 'package:turna/views/settings/components/settings_app_updates_tile.dart';
import 'package:turna/views/settings/components/settings_course_restore_tile.dart';
import 'package:turna/views/settings/components/settings_course_update_tile.dart';
import 'package:turna/views/settings/pages/learning_settings_page.dart';

import '../../helpers/update_fixtures.dart';

class _FakeCredentialStore implements ICredentialStore {
  @override
  bool get isPersistent => true;

  @override
  Future<void> delete(String id) async {}

  @override
  Future<void> deleteAll() async {}

  @override
  Future<String?> read(String id) async => null;

  @override
  Future<void> write(String id, String value) async {}
}

class _FakeCodePatchClient implements CodePatchClient {
  _FakeCodePatchClient({
    this.isAvailable = true,
    this.currentPatch,
    this.nextPatch,
  });

  @override
  bool isAvailable;

  int? currentPatch;
  int? nextPatch;

  @override
  Future<int?> readCurrentPatch() async => currentPatch;

  @override
  Future<int?> readNextPatch() async => nextPatch;

  @override
  Future<CodePatchCheckResult> checkForUpdate(String track) async =>
      CodePatchCheckResult.upToDate;

  @override
  Future<void> update(String track) async {}
}

class _FakeDownloader extends NativePackageDownloader {
  _FakeDownloader({required this.dir})
      : super(
          httpClient: MockClient((_) async => http.Response('', 500)),
          directoryProvider: () async => dir,
        );

  final Directory dir;

  Future<File> Function({
    required String downloadUrl,
    required String expectedSha256,
    required int expectedSizeBytes,
    void Function(double progress)? onProgress,
    bool Function()? shouldCancel,
  })? onDownload;

  final List<String> calls = <String>[];

  @override
  Future<File> download({
    required String downloadUrl,
    required String expectedSha256,
    required int expectedSizeBytes,
    Future<Map<String, String>> Function()? authHeadersProvider,
    void Function(double progress)? onProgress,
    bool Function()? shouldCancel,
  }) {
    calls.add(downloadUrl);
    final impl = onDownload;
    if (impl != null) {
      return impl(
        downloadUrl: downloadUrl,
        expectedSha256: expectedSha256,
        expectedSizeBytes: expectedSizeBytes,
        onProgress: onProgress,
        shouldCancel: shouldCancel,
      );
    }
    onProgress?.call(1.0);
    final file = File(p.join(dir.path, localApkFileName(expectedSha256)));
    return file
        .writeAsBytes(List<int>.filled(expectedSizeBytes, 1), flush: true)
        .then((_) => file);
  }
}

class _FakeInstaller implements PackageInstallerApi {
  bool canInstall = true;
  final List<String> installCalls = <String>[];
  int openSettingsCalls = 0;

  @override
  bool get isAndroidPlatform => true;

  @override
  Future<int?> getSdkInt() async => 34;

  @override
  Future<bool> canRequestInstall() async => canInstall;

  @override
  Future<bool> openInstallPermissionSettings() async {
    openSettingsCalls++;
    return true;
  }

  @override
  Future<bool> installApk({
    required String path,
    required String sha256,
    required String expectedPackage,
    required String expectedCertSha256,
  }) async {
    installCalls.add(path);
    return true;
  }
}

class _FakeForegroundCoordinator extends ForegroundUpdateCoordinator {
  _FakeForegroundCoordinator({
    required super.engine,
    required super.controller,
    required super.verifier,
    required super.store,
    required super.syncClient,
    required super.channelConfig,
  });

  int syncCalls = 0;
  bool lastForce = false;
  bool _runningOverride = false;

  @override
  bool get isRunning => _runningOverride;

  void setRunning(bool value) {
    _runningOverride = value;
    notifyListeners();
  }

  @override
  Future<void> syncNow({bool force = false}) async {
    syncCalls++;
    lastForce = force;
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory sandbox;
  late AppPrefs prefs;
  late UpdateChannelConfigStore configStore;
  late UpdateEngine engine;
  late UpdateController controller;
  final nativeServices = <NativeUpdateService>[];
  final foregroundCoordinators = <ForegroundUpdateCoordinator>[];

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('app-updates-composite-');
    prefs = await createUpdateTestPrefs(port: 1);
    PackageInfo.setMockInitialValues(
      appName: 'Turna',
      packageName: 'me.dsdogs.turna',
      version: '1.2.3',
      buildNumber: '45',
      buildSignature: '',
    );
    configStore = createUpdateConfigStore(prefs);
    engine = createUpdateEngine(
      store: createUpdateStore(sandbox),
      configStore: configStore,
    );
    controller = UpdateController(
      engine: engine,
      store: createUpdateStore(sandbox),
      configStore: configStore,
      activityGate: StudyActivityGate(),
    );
  });

  tearDown(() async {
    CourseOtaService.debugIsLegacyOtaEnabledOverride = null;
    controller.dispose();
    for (final service in nativeServices) {
      service.dispose();
    }
    nativeServices.clear();
    for (final coordinator in foregroundCoordinators) {
      coordinator.dispose();
    }
    foregroundCoordinators.clear();
    if (getIt.isRegistered<UpdateController>()) {
      await getIt.unregister<UpdateController>(disposingFunction: (_) {});
    }
    if (await sandbox.exists()) await sandbox.delete(recursive: true);
  });

  void registerGetIt<T extends Object>(T instance) {
    getIt.registerSingleton<T>(instance, dispose: (_) {});
    addTearDown(() async {
      if (getIt.isRegistered<T>()) {
        await getIt.unregister<T>(disposingFunction: (_) {});
      }
    });
  }

  NativeUpdateService makeNativeService({
    int currentBuild = 5,
    _FakeDownloader? downloader,
    _FakeInstaller? installer,
    bool launcherResult = true,
    List<Uri>? launchedUrls,
  }) {
    final service = NativeUpdateService(
      downloader: downloader ??
          _FakeDownloader(
            dir: Directory(p.join(sandbox.path, 'apk_${nativeServices.length}'))
              ..createSync(recursive: true),
          ),
      installer: installer ?? _FakeInstaller(),
      currentBuildNumber: () => currentBuild,
      urlLauncher: (uri) async {
        launchedUrls?.add(uri);
        return launcherResult;
      },
    );
    nativeServices.add(service);
    return service;
  }

  Map<String, dynamic> apkDirective({
    bool mandatory = false,
    int buildNumber = 10,
    String versionName = '2.0.0',
    String sha = 'a',
  }) =>
      <String, dynamic>{
        'rolloutId': 'native-rollout-1',
        'mode': 'apk',
        'buildNumber': buildNumber,
        'versionName': versionName,
        'apkSha256': sha * 64,
        'sizeBytes': 1024,
        'downloadUrl': 'https://updates.example.com/pkg/${sha * 64}.apk',
        'packageName': 'me.dsdogs.turna',
        'signingCertSha256': 'b' * 64,
        'mandatory': mandatory,
      };

  Future<void> pumpSheet(
    WidgetTester tester, {
    NativeUpdateService? nativeService,
    ForegroundUpdateCoordinator? foreground,
    Size size = const Size(420, 2000),
  }) async {
    await tester.binding.setSurfaceSize(size);
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<UpdateController>.value(value: controller),
          if (nativeService != null)
            ChangeNotifierProvider<NativeUpdateService>.value(
              value: nativeService,
            ),
          if (foreground != null)
            ChangeNotifierProvider<ForegroundUpdateCoordinator>.value(
              value: foreground,
            ),
        ],
        child: const MaterialApp(
          home: Scaffold(body: AppUpdatesSheetBody()),
        ),
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
  }

  Future<void> flushSnackBar(WidgetTester tester) async {
    await tester.pump(const Duration(seconds: 4));
    await tester.pumpAndSettle();
  }

  Future<void> tapAndRunServiceIo(
    WidgetTester tester,
    Finder finder, {
    int settleMs = 80,
  }) async {
    await tester.runAsync(() async {
      await tester.tap(finder);
      await Future<void>.delayed(Duration(milliseconds: settleMs));
    });
    await tester.pumpAndSettle();
  }

  test('buildAppUpdatesCompositeVersion composes base, patch, and content', () {
    expect(
      buildAppUpdatesCompositeVersion(
        baseVersion: '1.2.3+45',
        patchAvailable: true,
        currentPatch: 3,
        activeReleaseId: 7,
      ),
      '1.2.3+45 · 代码补丁 #3 · 内容 r7',
    );
    expect(
      buildAppUpdatesCompositeVersion(
        baseVersion: '1.2.3+45',
        patchAvailable: true,
        currentPatch: null,
        activeReleaseId: null,
      ),
      '1.2.3+45 · 代码补丁 #0 · 内置内容',
    );
    // Non-Shorebird builds omit the code-patch segment cleanly.
    expect(
      buildAppUpdatesCompositeVersion(
        baseVersion: '1.2.3+45',
        patchAvailable: false,
        currentPatch: 3,
        activeReleaseId: 7,
      ),
      '1.2.3+45 · 内容 r7',
    );
  });

  testWidgets(
      'sheet renders composite version with active release and Shorebird '
      'next-patch restart hint, omitting patch segment when unavailable',
      (tester) async {
    await tester.runAsync(() async {
      final updateStore = createUpdateStore(sandbox);
      await updateStore.saveState(
        const UpdateState(
          active: UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 7),
        ),
      );
      await controller.init();
    });
    expect(controller.activeRelease?.releaseId, 7);

    registerGetIt<PackageInfo>(
      PackageInfo(
        appName: 'Turna',
        packageName: 'me.dsdogs.turna',
        version: '1.2.3',
        buildNumber: '45',
      ),
    );
    final patchClient = _FakeCodePatchClient(
      isAvailable: true,
      currentPatch: 3,
      nextPatch: 4,
    );
    registerGetIt<CodePatchClient>(patchClient);
    registerGetIt<CodePatchCoordinator>(
      CodePatchCoordinator(
        client: patchClient,
        directoryProvider: () async => sandbox,
      ),
    );

    await pumpSheet(tester);
    await tester.pumpAndSettle();

    expect(
      find.text('1.2.3+45 · 代码补丁 #3 · 内容 r7'),
      findsOneWidget,
    );
    expect(
      find.byKey(const Key('app-updates-patch-restart-hint')),
      findsOneWidget,
    );
    expect(find.text(AppStrings.appUpdatesCodePatchRestartHint), findsWidgets);
    expect(tester.takeException(), isNull);

    // Non-Shorebird build: patch segment omitted in composite line.
    patchClient.isAvailable = false;
    await pumpSheet(tester);
    await tester.pumpAndSettle();
    final compositeText = tester.widget<Text>(
      find.byKey(const Key('app-updates-composite-version')),
    );
    expect(compositeText.data, '1.2.3+45 · 内容 r7');
    expect(tester.takeException(), isNull);
  });

  testWidgets('composite version falls back to built-in content label',
      (tester) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: AppUpdatesCompositeVersion(
            activeRelease: null,
            baseVersionOverride: '1.2.3+45',
            patchAvailableOverride: false,
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('1.2.3+45 · 内置内容'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
      'code patch block shows current/next and sync button calls syncNow '
      'with force: true and respects isRunning', (tester) async {
    final patchClient = _FakeCodePatchClient(
      isAvailable: true,
      currentPatch: 2,
      nextPatch: 3,
    );
    registerGetIt<CodePatchClient>(patchClient);
    registerGetIt<CodePatchCoordinator>(
      CodePatchCoordinator(
        client: patchClient,
        directoryProvider: () async => sandbox,
      ),
    );
    final foreground = _FakeForegroundCoordinator(
      engine: engine,
      controller: controller,
      verifier: ReleaseSignatureVerifier(testUpdatePublicKeys()),
      store: CommandDeliveryStore(rootDir: sandbox),
      syncClient: UpdateSyncClient(
        httpClient: MockClient((_) async => http.Response('{}', 200)),
        channelConfig: configStore,
        credentialStore: _FakeCredentialStore(),
        prefs: prefs,
      ),
      channelConfig: configStore,
    );
    foregroundCoordinators.add(foreground);

    await pumpSheet(tester, foreground: foreground);
    await tester.pumpAndSettle();

    expect(find.text('#2'), findsOneWidget);
    expect(find.text('#3'), findsOneWidget);
    expect(
      find.text(AppStrings.appUpdatesRestartEffectiveNote),
      findsOneWidget,
    );

    final syncButton = find.byKey(const Key('app-updates-sync-now'));
    await tester.ensureVisible(syncButton);
    await tester.pumpAndSettle();
    await tester.tap(syncButton);
    await tester.pump(const Duration(milliseconds: 100));

    expect(foreground.syncCalls, 1);
    expect(foreground.lastForce, isTrue);
    expect(find.text(AppStrings.appUpdatesSyncDone), findsOneWidget);
    await flushSnackBar(tester);

    foreground.setRunning(true);
    await tester.pump();
    expect(tester.widget<OutlinedButton>(syncButton).onPressed, isNull);
    expect(find.text(AppStrings.appUpdatesSyncing), findsOneWidget);
    foreground.setRunning(false);
    await tester.pumpAndSettle();
    expect(tester.widget<OutlinedButton>(syncButton).onPressed, isNotNull);
  });

  testWidgets(
      'native section hides on idle/satisfied, shows available APK download, '
      'mandatory banner and tile subtitle badge', (tester) async {
    final service = makeNativeService(currentBuild: 5);
    await pumpSheet(tester, nativeService: service);
    await tester.pumpAndSettle();
    expect(
      find.byKey(const Key('app-updates-native-section')),
      findsNothing,
    );

    await tester.runAsync(
      () => service.handleDirective(apkDirective(mandatory: true)),
    );
    await pumpSheet(
      tester,
      nativeService: service,
      size: const Size(360, 2000),
    );
    await tester.pumpAndSettle();

    expect(
      find.byKey(const Key('app-updates-native-mandatory-banner')),
      findsOneWidget,
    );
    expect(
        find.text(AppStrings.appUpdatesNativeMandatoryBanner), findsOneWidget);
    expect(
      find.byKey(const Key('app-updates-native-download')),
      findsOneWidget,
    );
    expect(find.text(AppStrings.appUpdatesNativeDownload), findsOneWidget);
    expect(find.text('2.0.0 (10)'), findsOneWidget);
    expect(tester.takeException(), isNull);

    // Tile subtitle carries the mandatory badge (and reverts when satisfied).
    registerGetIt<UpdateController>(controller);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ChangeNotifierProvider<NativeUpdateService>.value(
            value: service,
            child: const SettingsAppUpdatesTile(),
          ),
        ),
      ),
    );
    await tester.pump();
    expect(find.text(AppStrings.appUpdatesNativeMandatoryTileBadge),
        findsOneWidget);

    await tester.runAsync(
      () => service.handleDirective(apkDirective(buildNumber: 5)),
    );
    await tester.pump();
    expect(service.status, 'satisfied');
    expect(
        find.text(AppStrings.appUpdatesNativeMandatoryTileBadge), findsNothing);
    expect(
      find.text(AppStrings.settingsAdvancedAppUpdatesSubtitle),
      findsOneWidget,
    );
  });

  testWidgets(
      'user download triggers startDownload, progress renders, ready state '
      'offers install and permission settings fallback', (tester) async {
    final dir = Directory(p.join(sandbox.path, 'dl_apk'))
      ..createSync(recursive: true);
    final downloader = _FakeDownloader(dir: dir);
    final installer = _FakeInstaller()..canInstall = false;
    downloader.onDownload = ({
      required downloadUrl,
      required expectedSha256,
      required expectedSizeBytes,
      onProgress,
      shouldCancel,
    }) async {
      onProgress?.call(0.4);
      await Future<void>.delayed(const Duration(milliseconds: 150));
      final file = File(
        p.join(dir.path, downloader.localApkFileName(expectedSha256)),
      );
      await file.writeAsBytes(List<int>.filled(expectedSizeBytes, 7));
      return file;
    };
    final service = makeNativeService(
      currentBuild: 5,
      downloader: downloader,
      installer: installer,
    );
    await tester.runAsync(() => service.handleDirective(apkDirective()));

    await pumpSheet(tester, nativeService: service);
    await tester.pumpAndSettle();

    final downloadButton = find.byKey(const Key('app-updates-native-download'));
    final midDownload = await tester.runAsync(() async {
      await tester.ensureVisible(downloadButton);
      await tester.pump();
      await tester.tap(downloadButton);
      await Future<void>.delayed(const Duration(milliseconds: 40));
      await tester.pump();
      return (
        hasProgressBar:
            find.byType(LinearProgressIndicator).evaluate().isNotEmpty,
        progressLabel: find
            .text(AppStrings.appUpdatesNativeProgressPercent(40))
            .evaluate()
            .isNotEmpty,
        buttonDisabled:
            tester.widget<FilledButton>(downloadButton).onPressed == null,
        status: service.status,
      );
    });
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 300)),
    );
    await tester.pumpAndSettle();

    expect(downloader.calls, hasLength(1));
    expect(midDownload?.status, 'downloading');
    expect(midDownload?.hasProgressBar, isTrue);
    expect(midDownload?.progressLabel, isTrue);
    expect(midDownload?.buttonDisabled, isTrue);

    expect(service.status, 'ready_to_install');
    final installButton = find.byKey(const Key('app-updates-native-install'));
    expect(installButton, findsOneWidget);
    expect(find.text(AppStrings.appUpdatesNativeInstallNow), findsOneWidget);
    expect(find.text(AppStrings.appUpdatesNativeInstallNote), findsOneWidget);
    expect(find.text(AppStrings.appUpdatesPermissionNote), findsOneWidget);

    // Permission path: opens system install-permission settings, no installApk.
    await tester.ensureVisible(installButton);
    await tester.pumpAndSettle();
    await tapAndRunServiceIo(tester, installButton);

    expect(installer.openSettingsCalls, 1);
    expect(installer.installCalls, isEmpty);
    expect(service.status, 'ready_to_install');

    // With permission granted: installApk runs and intent state is shown.
    installer.canInstall = true;
    await tapAndRunServiceIo(tester, installButton);
    expect(installer.installCalls, hasLength(1));
    expect(service.status, 'native_install_intent');
    expect(
      find.text(AppStrings.appUpdatesNativeStatusInstallIntent),
      findsOneWidget,
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets(
      'failed download shows retry and error code; store mode opens HTTPS '
      'store and surfaces failure feedback', (tester) async {
    final downloader = _FakeDownloader(
      dir: Directory(p.join(sandbox.path, 'fail_apk'))
        ..createSync(recursive: true),
    )..onDownload = ({
        required downloadUrl,
        required expectedSha256,
        required expectedSizeBytes,
        onProgress,
        shouldCancel,
      }) async {
        throw const NativePackageDownloadException('networkTimeout');
      };
    final launchedUrls = <Uri>[];
    var launcherOk = false;
    final service = NativeUpdateService(
      downloader: downloader,
      installer: _FakeInstaller(),
      currentBuildNumber: () => 5,
      urlLauncher: (uri) async {
        launchedUrls.add(uri);
        return launcherOk;
      },
    );
    nativeServices.add(service);

    await tester.runAsync(() => service.handleDirective(apkDirective()));
    await pumpSheet(tester, nativeService: service);

    final downloadButton = find.byKey(const Key('app-updates-native-download'));
    await tester.ensureVisible(downloadButton);
    await tester.pumpAndSettle();
    await tapAndRunServiceIo(tester, downloadButton);

    expect(service.status, 'failed');
    expect(service.errorCode, 'networkTimeout');
    expect(find.text(AppStrings.appUpdatesNativeRetryDownload), findsOneWidget);
    expect(
      find.text(AppStrings.appUpdatesNativeErrorCode('networkTimeout')),
      findsOneWidget,
    );

    // Switch to store-mode directive.
    await tester.runAsync(
      () => service.handleDirective(<String, dynamic>{
        'rolloutId': 'store-rollout-1',
        'mode': 'store',
        'buildNumber': 20,
        'versionName': '3.0.0',
        'storeUrl': 'https://store.example.com/turna',
      }),
    );
    await tester.pumpAndSettle();

    final storeButton = find.byKey(const Key('app-updates-native-open-store'));
    expect(storeButton, findsOneWidget);
    expect(find.text(AppStrings.appUpdatesNativeOpenStore), findsOneWidget);
    expect(find.text('3.0.0 (20)'), findsOneWidget);

    await tester.ensureVisible(storeButton);
    await tester.pumpAndSettle();
    await tester.tap(storeButton);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));

    expect(
        launchedUrls, contains(Uri.parse('https://store.example.com/turna')));
    expect(
        find.text(AppStrings.appUpdatesNativeStoreOpenFailed), findsOneWidget);
    await flushSnackBar(tester);

    launcherOk = true;
    await tapAndRunServiceIo(tester, storeButton);
    expect(service.status, 'native_store_opened');
    expect(
      find.text(AppStrings.appUpdatesNativeStatusStoreOpened),
      findsOneWidget,
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets(
      'LearningSettingsPage hides legacy course OTA tile and its divider '
      'when legacy OTA disabled, keeping restore tile and single divider',
      (tester) async {
    await tester.binding.setSurfaceSize(const Size(420, 2400));
    addTearDown(() => tester.binding.setSurfaceSize(null));

    Future<int> pumpPageAndCountCardDividers() async {
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<CourseProvider>(
              create: (_) => CourseProvider(prefs),
            ),
            ChangeNotifierProvider<SettingsProvider>(
              create: (_) => SettingsProvider(prefs),
            ),
            ChangeNotifierProvider<LanguageProvider>(
              create: (_) => LanguageProvider(prefs),
            ),
          ],
          child: const MaterialApp(home: LearningSettingsPage()),
        ),
      );
      await tester.pumpAndSettle();
      final card = find.ancestor(
        of: find.byType(SettingsCourseRestoreTile),
        matching: find.byType(SettingsCard),
      );
      expect(card, findsOneWidget);
      return find
          .descendant(of: card.first, matching: find.byType(Divider))
          .evaluate()
          .length;
    }

    CourseOtaService.debugIsLegacyOtaEnabledOverride = true;
    final enabledDividers = await pumpPageAndCountCardDividers();
    expect(find.byType(SettingsCourseUpdateTile), findsOneWidget);
    expect(find.text(AppStrings.settingsCourseUpdateTitle), findsOneWidget);
    expect(find.byType(SettingsCourseRestoreTile), findsOneWidget);

    CourseOtaService.debugIsLegacyOtaEnabledOverride = false;
    final disabledDividers = await pumpPageAndCountCardDividers();
    expect(find.byType(SettingsCourseUpdateTile), findsNothing);
    expect(find.text(AppStrings.settingsCourseUpdateTitle), findsNothing);
    expect(find.byType(SettingsCourseRestoreTile), findsOneWidget);
    expect(disabledDividers, enabledDividers - 1);
    expect(tester.takeException(), isNull);
  });
}
