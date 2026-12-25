import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/application/providers.dart';
import 'package:turna/application/update/feature_flags.dart';
import 'package:turna/application/update/foreground_update_coordinator.dart';
import 'package:turna/application/update/native_update_service.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/repositories/i_credential_store.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_backup/remote_backup_busy_gate.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';
import 'package:turna/service/remote_update/command_delivery_store.dart';
import 'package:turna/service/remote_update/ed25519_verifier.dart';
import 'package:turna/service/remote_update/native_package_downloader.dart';
import 'package:turna/service/remote_update/package_installer_channel.dart';
import 'package:turna/service/remote_update/release_downloader.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/service/remote_update/update_sync_client.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

class _FakeCredentialStore implements ICredentialStore {
  final Map<String, String> values = <String, String>{};

  @override
  bool get isPersistent => true;

  @override
  Future<void> delete(String id) async => values.remove(id);

  @override
  Future<void> deleteAll() async => values.clear();

  @override
  Future<String?> read(String id) async => values[id];

  @override
  Future<void> write(String id, String value) async => values[id] = value;
}

class _FakeInstaller implements PackageInstallerApi {
  @override
  bool get isAndroidPlatform => false;

  @override
  Future<int?> getSdkInt() async => null;

  @override
  Future<bool> canRequestInstall() async => false;

  @override
  Future<bool> openInstallPermissionSettings() async => false;

  @override
  Future<bool> installApk({
    required String path,
    required String sha256,
    required String expectedPackage,
    required String expectedCertSha256,
  }) async =>
      false;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory tempDir;
  late AppPrefs prefs;
  late UpdateChannelConfigStore channelConfig;
  late UpdateStore updateStore;

  setUp(() async {
    await getIt.reset();
    SharedPreferences.setMockInitialValues(<String, Object>{});
    debugObtainSharedPreferencesInstance = SharedPreferences.getInstance();
    debugResetStreamingSharedPreferencesInstance();
    prefs = AppPrefs(await StreamingSharedPreferences.instance);
    tempDir = await Directory.systemTemp.createTemp('update-wiring-test-');
    channelConfig = UpdateChannelConfigStore(
      prefs,
      endpoints: const UpdateEndpoints(), // no endpoints configured
    );
    updateStore = UpdateStore(
      root: Directory('${tempDir.path}/turna_updates'),
      contentUpdatesRoot: Directory('${tempDir.path}/content_updates'),
    );
  });

  tearDown(() async {
    await getIt.reset();
    if (tempDir.existsSync()) {
      tempDir.deleteSync(recursive: true);
    }
  });

  testWidgets(
      'providers exposes getIt-owned FeatureFlags, ForegroundUpdateCoordinator '
      'and NativeUpdateService via .value without disposing them on unmount',
      (tester) async {
    getIt.registerSingleton<AppPrefs>(prefs);
    final remoteConfig = RemoteConfigStore(
      updateStore: updateStore,
      prefs: prefs,
    );
    getIt.registerSingleton<RemoteConfigStore>(remoteConfig);

    const urlPolicy = UpdateUrlPolicy(allowInsecureHttp: true);
    final engine = UpdateEngine(
      store: updateStore,
      channelConfig: channelConfig,
      downloader: ReleaseDownloader(
        client: http.Client(),
        urlPolicy: urlPolicy,
      ),
      verifier: ReleaseSignatureVerifier(UpdatePublicKeys.empty()),
      handlers: const <UpdateArtifactHandler>[],
      urlPolicy: urlPolicy,
    );
    final controller = UpdateController(
      engine: engine,
      store: updateStore,
      configStore: channelConfig,
      activityGate: StudyActivityGate(),
    );
    final nativeService = NativeUpdateService(
      downloader: NativePackageDownloader(),
      installer: _FakeInstaller(),
      currentBuildNumber: () => 1,
    );
    final coordinator = ForegroundUpdateCoordinator(
      engine: engine,
      controller: controller,
      verifier: ReleaseSignatureVerifier(UpdatePublicKeys.empty()),
      store: CommandDeliveryStore(
        directoryProvider: () async => updateStore.root,
      ),
      syncClient: UpdateSyncClient(
        httpClient: http.Client(),
        channelConfig: channelConfig,
        credentialStore: _FakeCredentialStore(),
        prefs: prefs,
      ),
      channelConfig: channelConfig,
    );
    final featureFlags = FeatureFlags(store: remoteConfig);

    getIt.registerSingleton<FeatureFlags>(featureFlags);
    getIt.registerSingleton<NativeUpdateService>(nativeService);
    getIt.registerSingleton<ForegroundUpdateCoordinator>(coordinator);

    late FeatureFlags readFlags;
    late ForegroundUpdateCoordinator readCoordinator;
    late NativeUpdateService readNative;

    await tester.pumpWidget(
      MultiProvider(
        providers: providers,
        child: Builder(
          builder: (context) {
            readFlags = context.read<FeatureFlags>();
            readCoordinator = context.read<ForegroundUpdateCoordinator>();
            readNative = context.read<NativeUpdateService>();
            return const SizedBox.shrink();
          },
        ),
      ),
    );

    expect(identical(readFlags, featureFlags), isTrue);
    expect(identical(readCoordinator, coordinator), isTrue);
    expect(identical(readNative, nativeService), isTrue);

    // Unmount: .value providers must not dispose getIt-owned singletons.
    await tester.pumpWidget(const SizedBox.shrink());

    var notified = 0;
    featureFlags.addListener(() => notified++);
    featureFlags.notifyListeners();
    expect(notified, 1);

    // Not-configured endpoint: startup/resume hooks stay quiet without timers.
    coordinator.onStartupReady();
    coordinator.onAppResumed();
    await coordinator.syncNow(force: true);
    expect(coordinator.lastErrorMessage, isNull);
    expect(coordinator.isRunning, isFalse);
    coordinator.onAppPaused();

    featureFlags.dispose();
    nativeService.dispose();
    coordinator.dispose();
    controller.dispose();
  });
}
