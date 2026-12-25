import 'dart:io';

import 'package:http/http.dart' as http;
import 'package:path/path.dart' as p;
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';
import 'package:turna/service/remote_update/config_artifact_handler.dart';
import 'package:turna/service/remote_update/course_artifact_handler.dart';
import 'package:turna/service/remote_update/ed25519_verifier.dart';
import 'package:turna/service/remote_update/feature_artifact_handler.dart';
import 'package:turna/service/remote_update/media_artifact_handler.dart';
import 'package:turna/service/remote_update/release_downloader.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

const String testUpdateKeyId = 'test-dev';
const String testUpdatePublicKeyBase64 =
    'A6EHv/POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg=';
const String testUpdateDeviceId = 'testdevice01';

String get testUpdateManifestPath =>
    '/${ReleaseChannel.dev.id}/$testUpdateDeviceId/release.json';

UpdatePublicKeys testUpdatePublicKeys() => UpdatePublicKeys.fromDefine(
      '$testUpdateKeyId:$testUpdatePublicKeyBase64',
    );

Future<List<int>> loadUpdateFixture(String name) =>
    File(p.join('test', 'fixtures', 'update', name)).readAsBytes();

Future<String> loadUpdateFixtureText(String name) =>
    File(p.join('test', 'fixtures', 'update', name)).readAsString();

Future<SignedReleaseEnvelope> loadFixtureEnvelope(String name) async =>
    parseSignedReleaseEnvelope(await loadUpdateFixture(name));

Future<ReleaseManifest> loadFixtureManifest(String name) async {
  final envelope = await loadFixtureEnvelope(name);
  return parseReleaseManifest(envelope.payloadBytes);
}

Future<AppPrefs> createUpdateTestPrefs({required int port}) async {
  SharedPreferences.setMockInitialValues(<String, Object>{
    LocalStateKeys.updateChannel: ReleaseChannel.dev.id,
    LocalStateKeys.updateDeviceId: testUpdateDeviceId,
    LocalStateKeys.updateAutoApply: true,
    LocalStateKeys.updateEndpoint: 'http://127.0.0.1:$port',
  });
  debugObtainSharedPreferencesInstance = SharedPreferences.getInstance();
  debugResetStreamingSharedPreferencesInstance();
  final streaming = await StreamingSharedPreferences.instance;
  return AppPrefs(streaming);
}

UpdateChannelConfigStore createUpdateConfigStore(AppPrefs prefs) =>
    UpdateChannelConfigStore(
      prefs,
      endpoints: const UpdateEndpoints(devEditingEnabled: true),
    );

UpdateStore createUpdateStore(Directory sandbox) => UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );

UpdateEngine createUpdateEngine({
  required UpdateStore store,
  required UpdateChannelConfigStore configStore,
  http.Client? client,
  UpdateCapabilities capabilities = UpdateCapabilities.shell,
  List<UpdateArtifactHandler>? handlers,
}) {
  const policy = UpdateUrlPolicy(allowInsecureHttp: true);
  return UpdateEngine(
    store: store,
    channelConfig: configStore,
    downloader: ReleaseDownloader(
      client: client ?? http.Client(),
      urlPolicy: policy,
    ),
    verifier: ReleaseSignatureVerifier(testUpdatePublicKeys()),
    handlers: handlers ??
        [
          CourseArtifactHandler(store: store),
          ConfigArtifactHandler(),
          FeatureArtifactHandler(),
          MediaArtifactHandler(store: store),
        ],
    capabilities: capabilities,
    urlPolicy: policy,
  );
}
