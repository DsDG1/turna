import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:path/path.dart' as p;
import 'package:turna/courses/course_content_source.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/domain/update/media_index.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_update/config_artifact_handler.dart';
import 'package:turna/service/remote_update/course_artifact_handler.dart';
import 'package:turna/service/remote_update/media_resolver.dart';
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
  late Map<String, String> servedEtags;
  late Map<String, List<String?>> ifNoneMatches;
  late List<String> requested;
  late UpdateStore store;
  late UpdateChannelConfigStore configStore;
  late http.Client client;
  late UpdateEngine engine;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('update-engine-test-');
    served = <String, List<int>>{};
    servedEtags = <String, String>{};
    ifNoneMatches = <String, List<String?>>{};
    requested = <String>[];
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((request) async {
      final path = request.uri.path;
      requested.add(path);
      ifNoneMatches
          .putIfAbsent(path, () => <String?>[])
          .add(request.headers.value(HttpHeaders.ifNoneMatchHeader));
      final body = served[path];
      if (body == null) {
        request.response.statusCode = HttpStatus.notFound;
      } else {
        final etag = '"${body.length}-${body.hashCode}"';
        servedEtags[path] = etag;
        request.response.headers.set(HttpHeaders.etagHeader, etag);
        if (request.headers.value(HttpHeaders.ifNoneMatchHeader) == etag) {
          request.response.statusCode = HttpStatus.notModified;
        } else {
          request.response.contentLength = body.length;
          request.response.add(body);
        }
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
    CourseContentSource.instance.invalidate();
  });

  tearDown(() async {
    client.close();
    MediaResolver.configure(null);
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
    served['/media-v1.zip'] = await loadUpdateFixture('media-v1.zip');
  }

  Future<int> installedIndexVersion() async {
    final index = File(
      p.join(store.contentUpdatesRoot.path, 'tr', 'index.json'),
    );
    final decoded =
        jsonDecode(await index.readAsString()) as Map<String, dynamic>;
    return decoded['version'] as int;
  }

  test('check, stage, apply and markHealthy install release 1', () async {
    await serveRelease('dev_release_1.json');
    final check = await engine.check(force: true);
    expect(check.outcome, UpdateCheckOutcome.available);
    expect(
      check.release,
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );
    expect(check.manifest?.notes, '测试更新');

    var maxReceived = 0;
    final ref = await engine.downloadAndStage(
      onProgress: (received, total) {
        expect(total, greaterThan(0));
        if (received > maxReceived) maxReceived = received;
      },
    );
    expect(ref.releaseId, 1);
    expect(maxReceived, greaterThan(0));

    final outcome = await engine.applyStaged();
    expect(outcome.applied, isTrue);
    expect(outcome.courseLanguages, {'tr'});
    expect(await installedIndexVersion(), 4);
    expect(await store.loadPending(), isNotNull);

    await engine.markHealthy();
    expect(await store.loadPending(), isNull);
    expect(await store.loadRollback(), isNull);
    final state = await store.loadState();
    expect(
      state.active,
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );
    expect(state.lastSeenFor(ReleaseChannel.dev), 1);
    expect(requested, contains(testUpdateManifestPath));
    expect(requested, contains('/course-v1.zip'));

    final replay = await engine.check(force: true);
    expect(replay.outcome, UpdateCheckOutcome.upToDate);
  });

  test('release 2 promotes release 1 to LKG and manual rollback restores it',
      () async {
    await serveRelease('dev_release_1.json');
    await engine.check(force: true);
    await engine.downloadAndStage();
    expect((await engine.applyStaged()).applied, isTrue);
    await engine.markHealthy();

    await serveRelease('dev_release_2.json');
    final check2 = await engine.check(force: true);
    expect(check2.outcome, UpdateCheckOutcome.available);
    expect(check2.release?.releaseId, 2);
    await engine.downloadAndStage();
    expect((await engine.applyStaged()).applied, isTrue);
    await engine.markHealthy();
    expect(await installedIndexVersion(), 5);
    final rollback = await store.loadRollback();
    expect(
      rollback?.target,
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );

    final outcome = await engine.rollbackToPrevious();
    expect(outcome.rolledBack, isTrue);
    expect(
      outcome.release,
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );
    expect(outcome.courseLanguages, {'tr'});
    expect(await installedIndexVersion(), 4);
    final state = await store.loadState();
    expect(
      state.active,
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );
    expect(state.lastKnownGood, isNull);
    expect(await store.loadRollback(), isNull);
    expect(
      await store
          .generationDirectory(
            const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 2),
          )
          .exists(),
      isFalse,
    );
    expect(
      await store
          .generationDirectory(
            const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
          )
          .exists(),
      isTrue,
    );
  });

  test('pending apply is rolled back on next startup recovery', () async {
    final oldCourse = Directory(p.join(store.contentUpdatesRoot.path, 'tr'));
    await oldCourse.create(recursive: true);
    await File(p.join(oldCourse.path, 'marker.txt')).writeAsString('old');

    await serveRelease('dev_release_1.json');
    await engine.check(force: true);
    await engine.downloadAndStage();
    expect((await engine.applyStaged()).applied, isTrue);
    expect(await File(p.join(oldCourse.path, 'marker.txt')).exists(), isFalse);
    expect(await store.loadPending(), isNotNull);

    final restarted = createUpdateEngine(
      store: store,
      configStore: configStore,
      client: client,
    );
    await restarted.recoverOnStartup();
    expect(
      await File(p.join(oldCourse.path, 'marker.txt')).readAsString(),
      'old',
    );
    expect(await store.loadPending(), isNull);
    expect((await store.loadState()).active, isNull);
    final stagingDirs =
        await store.stagingRoot.list(followLinks: false).toList();
    expect(stagingDirs, isEmpty);
  });

  test('busy gate defers apply and keeps the staged release', () async {
    await serveRelease('dev_release_1.json');
    await engine.check(force: true);
    await engine.downloadAndStage();

    final deferred = await engine.applyStaged(isBusy: () => true);
    expect(deferred.applied, isFalse);
    expect(deferred.deferred, isTrue);
    expect(deferred.release?.releaseId, 1);
    expect(await store.loadPending(), isNull);
    expect(
      await Directory(p.join(store.contentUpdatesRoot.path, 'tr')).exists(),
      isFalse,
    );

    final applied = await engine.applyStaged(isBusy: () => false);
    expect(applied.applied, isTrue);
    expect(await installedIndexVersion(), 4);
  });

  test('incompatible requirements and unsupported kinds are rejected',
      () async {
    await serveRelease('dev_release_incompatible_requires.json');
    final requires = await engine.check(force: true);
    expect(requires.outcome, UpdateCheckOutcome.incompatible);
    expect(requires.message, contains('不支持'));

    await serveRelease('dev_release_incompatible_kind.json');
    final withoutFeature = createUpdateEngine(
      store: store,
      configStore: configStore,
      client: client,
      handlers: [
        CourseArtifactHandler(store: store),
        ConfigArtifactHandler(),
      ],
    );
    final kind = await withoutFeature.check(force: true);
    expect(kind.outcome, UpdateCheckOutcome.incompatible);
    expect(kind.message, contains('feature'));
    expect(withoutFeature.hasStaged, isFalse);
  });

  test('config-only release installs its section into the generation',
      () async {
    await serveRelease('dev_release_config.json');
    final check = await engine.check(force: true);
    expect(check.outcome, UpdateCheckOutcome.available);
    expect(check.release?.releaseId, 5);
    await engine.downloadAndStage();
    final outcome = await engine.applyStaged();
    expect(outcome.applied, isTrue);
    expect(outcome.courseLanguages, isEmpty);
    const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 5);
    final section = File(
      p.join(
        store.generationDirectory(ref).path,
        'config',
        'sample.json',
      ),
    );
    expect(await section.exists(), isTrue);
    final decoded =
        jsonDecode(await section.readAsString()) as Map<String, dynamic>;
    expect(decoded['format'], 'turna-config/1');
    await engine.markHealthy();
    expect(await store.loadPending(), isNull);
    expect((await store.loadState()).active, ref);
  });

  test('feature-only release installs bundle into the generation', () async {
    await serveRelease('dev_release_feature.json');
    final check = await engine.check(force: true);
    expect(check.outcome, UpdateCheckOutcome.available);
    expect(check.release?.releaseId, 6);
    await engine.downloadAndStage();
    final outcome = await engine.applyStaged();
    expect(outcome.applied, isTrue);
    expect(outcome.courseLanguages, isEmpty);
    const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 6);
    final file = File(
      p.join(
        store.generationDirectory(ref).path,
        'features',
        'sample.json',
      ),
    );
    expect(await file.exists(), isTrue);
    final bundle = parseFeatureBundleBytes(await file.readAsBytes());
    expect(bundle.page('welcome')?.title, '云端功能示例');
    expect(bundle.entriesFor(FeatureSurface.settings), hasLength(1));
    await engine.markHealthy();
    expect((await store.loadState()).active, ref);
  });

  test('media-only release installs content-addressed blobs and index',
      () async {
    await serveRelease('dev_release_media.json');
    final check = await engine.check(force: true);
    expect(check.outcome, UpdateCheckOutcome.available);
    expect(check.release?.releaseId, 8);
    await engine.downloadAndStage();
    final outcome = await engine.applyStaged();
    expect(outcome.applied, isTrue);
    expect(outcome.courseLanguages, isEmpty);
    const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 8);
    final indexFile = File(
      p.join(store.generationDirectory(ref).path, 'media', 'sample.json'),
    );
    expect(await indexFile.exists(), isTrue);
    final index = parseMediaIndexBytes(await indexFile.readAsBytes());
    expect(
        index.files.keys,
        containsAll([
          'images/logo.png',
          'audio/hello.mp3',
          'images/icon.svg',
        ]));
    final blobs = await store.mediaRoot.list(followLinks: false).toList();
    final blobNames =
        blobs.whereType<File>().map((file) => p.basename(file.path)).toSet();
    for (final entry in index.files.values) {
      expect(blobNames, contains(entry.blobName));
      expect(
        await File(p.join(store.mediaRoot.path, entry.blobName)).length(),
        entry.size,
      );
    }
    await engine.markHealthy();
    expect((await store.loadState()).active, ref);
  });

  test('combined release applies all artifacts and rollback restores old media',
      () async {
    await serveRelease('dev_release_1.json');
    await engine.check(force: true);
    await engine.downloadAndStage();
    expect((await engine.applyStaged()).applied, isTrue);
    await engine.markHealthy();
    expect(await installedIndexVersion(), 4);

    await serveRelease('dev_release_all.json');
    final check = await engine.check(force: true);
    expect(check.outcome, UpdateCheckOutcome.available);
    expect(check.release?.releaseId, 9);
    await engine.downloadAndStage();
    final outcome = await engine.applyStaged();
    expect(outcome.applied, isTrue);
    expect(outcome.courseLanguages, {'tr'});
    expect(await installedIndexVersion(), 5);
    const ref9 = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 9);
    final generation = store.generationDirectory(ref9);
    expect(
      await File(p.join(generation.path, 'config', 'sample.json')).exists(),
      isTrue,
    );
    expect(
      await File(p.join(generation.path, 'features', 'sample.json')).exists(),
      isTrue,
    );
    final mediaIndex = parseMediaIndexBytes(
      await File(
        p.join(generation.path, 'media', 'sample.json'),
      ).readAsBytes(),
    );
    expect(mediaIndex.files, hasLength(3));
    MediaResolver.configure(store);
    final logo = mediaIndex.files['images/logo.png']!;
    final logoRef = mediaRefForSha(logo.sha256, logo.ext);
    expect(await MediaResolver.resolveFile(logoRef), isNotNull);

    await engine.markHealthy();
    expect((await store.loadState()).active, ref9);
    final rollback = await engine.rollbackToPrevious();
    expect(rollback.rolledBack, isTrue);
    expect(
      rollback.release,
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );
    expect(await installedIndexVersion(), 4);
    expect(await generation.exists(), isFalse);
    expect(await MediaResolver.resolveFile(logoRef), isNull);
  });

  test('conditional manifest requests use ETag only after apply', () async {
    await serveRelease('dev_release_1.json');
    final first = await engine.check(force: true);
    expect(first.outcome, UpdateCheckOutcome.available);
    expect(ifNoneMatches[testUpdateManifestPath]!.last, isNull);

    await engine.downloadAndStage();
    expect((await engine.applyStaged()).applied, isTrue);
    await engine.markHealthy();

    final etag1 = servedEtags[testUpdateManifestPath]!;
    final replay = await engine.check(force: true);
    expect(replay.outcome, UpdateCheckOutcome.upToDate);
    expect(ifNoneMatches[testUpdateManifestPath]!.last, etag1);

    await serveRelease('dev_release_2.json');
    final next = await engine.check(force: true);
    expect(next.outcome, UpdateCheckOutcome.available);
    expect(ifNoneMatches[testUpdateManifestPath]!.last, etag1);

    // An available but unapplied release must not persist its ETag.
    final repeated = await engine.check(force: true);
    expect(repeated.outcome, UpdateCheckOutcome.available);
    expect(ifNoneMatches[testUpdateManifestPath]!.last, etag1);

    await engine.downloadAndStage();
    expect((await engine.applyStaged()).applied, isTrue);
    await engine.markHealthy();

    final etag2 = servedEtags[testUpdateManifestPath]!;
    expect(etag2, isNot(etag1));
    final replay2 = await engine.check(force: true);
    expect(replay2.outcome, UpdateCheckOutcome.upToDate);
    expect(ifNoneMatches[testUpdateManifestPath]!.last, etag2);
  });

  test('channel mismatch and tampered signatures are rejected', () async {
    served[testUpdateManifestPath] =
        await loadUpdateFixture('prod_release_1.json');
    await expectLater(
      engine.check(force: true),
      throwsA(
        isA<UpdateEngineException>().having(
          (error) => error.message,
          'message',
          contains('通道'),
        ),
      ),
    );

    final raw = await loadUpdateFixtureText('dev_release_1.json');
    const marker = '"payload":"';
    final start = raw.indexOf(marker) + marker.length;
    final replaced = raw.replaceRange(
      start,
      start + 1,
      raw[start] == 'A' ? 'B' : 'A',
    );
    served[testUpdateManifestPath] = utf8.encode(replaced);
    await expectLater(
      engine.check(force: true),
      throwsA(
        isA<UpdateEngineException>().having(
          (error) => error.message,
          'message',
          contains('签名'),
        ),
      ),
    );
  });

  test('artifact SHA-256 mismatch aborts staging without mutating content',
      () async {
    await serveRelease('dev_release_1.json');
    final zip = List<int>.from(served['/course-v1.zip']!);
    zip[0] = zip[0] ^ 0xff;
    served['/course-v1.zip'] = zip;
    final check = await engine.check(force: true);
    expect(check.outcome, UpdateCheckOutcome.available);

    await expectLater(
      engine.downloadAndStage(),
      throwsA(
        isA<UpdateEngineException>().having(
          (error) => error.message,
          'message',
          contains('SHA-256'),
        ),
      ),
    );
    expect(
      await Directory(p.join(store.contentUpdatesRoot.path, 'tr')).exists(),
      isFalse,
    );
    expect(
      await store.stagingRoot.list(followLinks: false).toList(),
      isEmpty,
    );
  });
}
