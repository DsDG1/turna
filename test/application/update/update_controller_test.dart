import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:path/path.dart' as p;
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/courses/course_content_source.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_backup/remote_backup_busy_gate.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/service/remote_update/update_store.dart';

import '../../helpers/update_fixtures.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  HttpOverrides.global = null;

  late Directory sandbox;
  late HttpServer server;
  late Map<String, List<int>> served;
  late UpdateStore store;
  late UpdateChannelConfigStore configStore;
  late http.Client client;
  late UpdateEngine engine;
  late StudyActivityGate gate;
  late UpdateController controller;
  late List<String> refreshed;
  late List<List<String>?> previewInstalls;
  late int acknowledged;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('update-controller-test-');
    served = <String, List<int>>{};
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((request) async {
      final body = served[request.uri.path];
      if (body == null) {
        request.response.statusCode = HttpStatus.notFound;
      } else {
        request.response.contentLength = body.length;
        request.response.add(body);
      }
      await request.response.close();
    });
    final prefs = await createUpdateTestPrefs(port: server.port);
    configStore = createUpdateConfigStore(prefs);
    store = createUpdateStore(sandbox);
    client = http.Client();
    engine = createUpdateEngine(
      store: store,
      configStore: configStore,
      client: client,
    );
    gate = StudyActivityGate();
    refreshed = <String>[];
    previewInstalls = <List<String>?>[];
    acknowledged = 0;
    controller = UpdateController(
      engine: engine,
      store: store,
      configStore: configStore,
      activityGate: gate,
      refreshContent: (language) async {
        refreshed.add(language);
        return true;
      },
      acknowledgeContent: () async {
        acknowledged++;
      },
      installFeaturePreview: (bundles) {
        previewInstalls.add(bundles?.keys.toList());
      },
    );
    await controller.init();
    CourseContentSource.instance.invalidate();
  });

  tearDown(() async {
    controller.dispose();
    client.close();
    CourseContentSource.instance.invalidate();
    await server.close(force: true);
    if (await sandbox.exists()) {
      await sandbox.delete(recursive: true);
    }
  });

  Future<void> serveRelease(String fixture) async {
    served[testUpdateManifestPath] = await loadUpdateFixture(fixture);
    served['/course-v1.zip'] = await loadUpdateFixture('course-v1.zip');
    served['/course-v2.zip'] = await loadUpdateFixture('course-v2.zip');
    served['/config-sample.json'] =
        await loadUpdateFixture('config-sample.json');
    served['/feature-sample.json'] =
        await loadUpdateFixture('feature-sample.json');
  }

  Future<int> installedIndexVersion() async {
    final file = File(
      p.join(store.contentUpdatesRoot.path, 'tr', 'index.json'),
    );
    final decoded =
        jsonDecode(await file.readAsString()) as Map<String, dynamic>;
    return decoded['version'] as int;
  }

  test('checkNow applies, refreshes the course and acknowledges it', () async {
    await serveRelease('dev_release_1.json');
    await controller.checkNow();

    expect(controller.lastError, isNull);
    expect(controller.phase, UpdateJobPhase.idle);
    expect(
      controller.activeRelease,
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );
    expect(controller.hasStaged, isFalse);
    expect(controller.hasRollback, isFalse);
    expect(await installedIndexVersion(), 4);
    expect(refreshed, ['tr']);
    expect(acknowledged, 1);
  });

  test('study activity defers apply until applyPending runs when idle',
      () async {
    await serveRelease('dev_release_1.json');
    gate.begin('lesson');
    await controller.checkNow();

    expect(controller.activeRelease, isNull);
    expect(controller.hasStaged, isTrue);
    expect(controller.pendingRelease?.releaseId, 1);
    expect(controller.statusMessage, contains('稍后'));
    expect(
      await Directory(p.join(store.contentUpdatesRoot.path, 'tr')).exists(),
      isFalse,
    );
    expect(refreshed, isEmpty);

    gate.end('lesson');
    await controller.applyPending();
    expect(
      controller.activeRelease,
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );
    expect(controller.hasStaged, isFalse);
    expect(await installedIndexVersion(), 4);
    expect(refreshed, ['tr']);
    expect(acknowledged, 1);
  });

  test('rollbackToPrevious restores release 1 and refreshes the course',
      () async {
    await serveRelease('dev_release_1.json');
    await controller.checkNow();
    await serveRelease('dev_release_2.json');
    await controller.checkNow();

    expect(controller.activeRelease?.releaseId, 2);
    expect(controller.hasRollback, isTrue);
    expect(await installedIndexVersion(), 5);

    await controller.rollbackToPrevious();
    expect(controller.lastError, isNull);
    expect(
      controller.activeRelease,
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );
    expect(controller.hasRollback, isFalse);
    expect(await installedIndexVersion(), 4);
    expect(refreshed, ['tr', 'tr', 'tr']);
    expect(acknowledged, 2);
  });

  test('preview validates staged config/feature without activating', () async {
    await controller.setAutoApply(false);
    await serveRelease('dev_release_config_feature.json');
    await controller.checkNow();

    expect(controller.lastError, isNull);
    expect(controller.activeRelease, isNull);
    expect(controller.hasStaged, isTrue);
    expect(controller.pendingRelease?.releaseId, 7);
    expect(controller.stagedPreview, isNull);
    expect(previewInstalls, isEmpty);

    final preview = await controller.previewStaged();
    expect(preview, isNotNull);
    expect(preview!.configSettingCount, 3);
    expect(preview.featureBundles.keys, ['sample']);
    expect(preview.featureTargets, hasLength(1));
    expect(preview.featureTargets.first.bundleId, 'sample');
    expect(preview.featureTargets.first.pageId, 'welcome');
    expect(controller.activeRelease, isNull);
    expect(controller.stagedPreview, isNotNull);
    expect(previewInstalls.last, ['sample']);
    const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 7);
    expect(await store.generationDirectory(ref).exists(), isFalse);

    await controller.applyPending();
    expect(controller.activeRelease, ref);
    expect(controller.hasStaged, isFalse);
    expect(controller.stagedPreview, isNull);
    expect(previewInstalls.last, isNull);
    expect(refreshed, isEmpty);
    expect(
      await File(
        p.join(store.generationDirectory(ref).path, 'config', 'sample.json'),
      ).exists(),
      isTrue,
    );
    expect(
      await File(
        p.join(store.generationDirectory(ref).path, 'features', 'sample.json'),
      ).exists(),
      isTrue,
    );
  });

  test('switching channel discards a staged offer', () async {
    await serveRelease('dev_release_1.json');
    gate.begin('lesson');
    await controller.checkNow();
    expect(controller.hasStaged, isTrue);
    gate.end('lesson');

    await controller.setChannel(ReleaseChannel.prod);
    expect(controller.channel, ReleaseChannel.prod);
    expect(controller.hasStaged, isFalse);
    expect(controller.pendingRelease, isNull);
  });
}
