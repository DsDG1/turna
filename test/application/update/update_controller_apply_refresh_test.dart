import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:path/path.dart' as p;
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_backup/remote_backup_busy_gate.dart';
import 'package:turna/service/remote_update/course_artifact_handler.dart';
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
  final controllers = <UpdateController>[];

  setUp(() async {
    sandbox =
        await Directory.systemTemp.createTemp('update-apply-refresh-test-');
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
      handlers: [
        CourseArtifactHandler(
          store: store,
          bundledVersion: (_) async => (index: 3, expressions: 1),
        ),
      ],
    );
    gate = StudyActivityGate();
    controllers.clear();
  });

  tearDown(() async {
    for (final c in controllers) {
      c.dispose();
    }
    client.close();
    await server.close(force: true);
    if (await sandbox.exists()) {
      await sandbox.delete(recursive: true);
    }
  });

  Future<void> serveRelease(String fixture) async {
    served[testUpdateManifestPath] = await loadUpdateFixture(fixture);
    served['/course-v1.zip'] = await loadUpdateFixture('course-v1.zip');
    served['/course-v2.zip'] = await loadUpdateFixture('course-v2.zip');
  }

  UpdateController makeController({
    Future<bool> Function(String language)? onRefresh,
    Future<void> Function()? onAcknowledge,
  }) {
    final controller = UpdateController(
      engine: engine,
      store: store,
      configStore: configStore,
      activityGate: gate,
      refreshContent: onRefresh ?? (_) async => true,
      acknowledgeContent: onAcknowledge ?? () async {},
      installFeaturePreview: (_) {},
    );
    controllers.add(controller);
    return controller;
  }

  Future<int?> installedIndexVersion() async {
    final file = File(
      p.join(store.contentUpdatesRoot.path, 'tr', 'index.json'),
    );
    if (!await file.exists()) return null;
    final decoded =
        jsonDecode(await file.readAsString()) as Map<String, dynamic>;
    return decoded['version'] as int;
  }

  test(
      'background applyStagedWithRefresh applies without touching UI progress '
      'fields or channel pointer meta', () async {
    await serveRelease('dev_release_1.json');
    final controller = makeController();
    await controller.init();
    await controller.setAutoApply(false);
    await controller.checkNow();
    expect(controller.hasStaged, isTrue);
    expect(controller.statusMessage, '更新包已下载，等待应用');

    final before = await store.loadState();
    final phaseBefore = controller.phase;
    final messageBefore = controller.statusMessage;
    final receivedBefore = controller.receivedBytes;
    var notifications = 0;
    controller.addListener(() => notifications++);

    final result = await controller.applyStagedWithRefresh(
      updateChannelMeta: false,
      background: true,
    );
    expect(result.applied, isTrue);
    expect(result.release?.releaseId, 1);
    expect(controller.activeRelease?.releaseId, 1);
    expect(controller.phase, phaseBefore);
    expect(controller.statusMessage, messageBefore);
    expect(controller.receivedBytes, receivedBefore);
    expect(notifications, greaterThan(0));
    expect(controller.isBusy, isFalse);

    final after = await store.loadState();
    expect(after.etagByChannel, before.etagByChannel);
    expect(after.lastCheckAt, before.lastCheckAt);
    expect(after.lastSeenFor(ReleaseChannel.dev), 1);
    expect(await installedIndexVersion(), 4);
  });

  test('manual applyPending delegates to shared core and updates UI fields',
      () async {
    await serveRelease('dev_release_1.json');
    final controller = makeController();
    await controller.setAutoApply(false);
    await controller.checkNow();
    await controller.applyPending();

    expect(controller.lastError, isNull);
    expect(controller.phase, UpdateJobPhase.idle);
    expect(controller.statusMessage, '更新已应用');
    expect(controller.activeRelease?.releaseId, 1);
  });

  test(
      'background refresh failure rolls back and throws '
      'UpdateApplyRefreshException without clobbering statusMessage', () async {
    await serveRelease('dev_release_1.json');
    final okController = makeController();
    await okController.checkNow();
    expect(okController.activeRelease?.releaseId, 1);
    expect(await installedIndexVersion(), 4);

    await serveRelease('dev_release_2.json');
    await engine.check(force: true);
    await engine.downloadAndStage();

    final statusBefore = okController.statusMessage;
    final phaseBefore = okController.phase;
    final failing = makeController(onRefresh: (_) async => false);
    await failing.init();
    // Keep failing controller's initial UI message distinct and verify untouched.
    final failingMessageBefore = failing.statusMessage;
    final failingPhaseBefore = failing.phase;

    await expectLater(
      failing.applyStagedWithRefresh(
        updateChannelMeta: false,
        background: true,
      ),
      throwsA(
        isA<UpdateApplyRefreshException>()
            .having((e) => e.rolledBack, 'rolledBack', isTrue)
            .having((e) => e.message, 'message', contains('已回滚')),
      ),
    );

    expect(failing.statusMessage, failingMessageBefore);
    expect(failing.phase, failingPhaseBefore);
    expect(okController.statusMessage, statusBefore);
    expect(okController.phase, phaseBefore);
    final state = await store.loadState();
    expect(state.active?.releaseId, 1);
    expect(await installedIndexVersion(), 4);
  });

  test(
      'applyStagedWithRefresh throws StateError(update_busy) while manual '
      'applyPending is running', () async {
    await serveRelease('dev_release_1.json');
    final refreshStarted = Completer<void>();
    final releaseRefresh = Completer<bool>();
    final manualController = makeController(
      onRefresh: (_) {
        if (!refreshStarted.isCompleted) refreshStarted.complete();
        return releaseRefresh.future;
      },
    );
    await manualController.setAutoApply(false);
    await manualController.checkNow();

    final pending = manualController.applyPending();
    await refreshStarted.future;
    expect(manualController.isBusy, isTrue);

    // Same singleton controller instance used by both manual UI and coordinator.
    await expectLater(
      manualController.applyStagedWithRefresh(
        updateChannelMeta: false,
        background: true,
      ),
      throwsA(
        isA<StateError>().having((e) => e.message, 'message', 'update_busy'),
      ),
    );
    // Manual applyPending also respects busy and does not run twice.
    await manualController.applyPending();

    releaseRefresh.complete(true);
    await pending;
    expect(manualController.activeRelease?.releaseId, 1);
  });
}
