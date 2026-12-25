import 'dart:convert';
import 'dart:io';

import 'package:archive/archive.dart';
import 'package:flutter/foundation.dart' show FlutterError;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/application/language_registry.dart';
import 'package:turna/courses/course_content_source.dart';
import 'package:turna/courses/language_manifest.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';
import 'package:turna/service/remote_update/course_artifact_handler.dart';
import 'package:turna/service/remote_update/update_store.dart';

import '../../helpers/update_fixtures.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory sandbox;
  late UpdateStore store;
  late List<LanguageDescriptor> previousLanguages;
  late bool registryWasLoaded;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('course-handler-test-');
    store = createUpdateStore(sandbox);
    previousLanguages = List.of(LanguageRegistry.instance.languages);
    registryWasLoaded = LanguageRegistry.instance.isLoaded;
  });

  tearDown(() async {
    if (registryWasLoaded) {
      LanguageRegistry.instance.replaceForTest(previousLanguages);
    } else {
      LanguageRegistry.instance.resetForTest();
    }
    if (await sandbox.exists()) {
      await sandbox.delete(recursive: true);
    }
  });

  Future<Directory> extractCourse(String fixture, String label) async {
    final bytes = await loadUpdateFixture(fixture);
    final archive = ZipDecoder().decodeBytes(bytes);
    final dir = Directory(p.join(sandbox.path, label))
      ..createSync(recursive: true);
    for (final file in archive) {
      if (!file.isFile) continue;
      final out = File(p.join(dir.path, file.name));
      await out.parent.create(recursive: true);
      await out.writeAsBytes(file.content as List<int>);
    }
    return dir;
  }

  ReleaseArtifact artifactWithVersion(int version) => ReleaseArtifact(
        kind: ReleaseArtifactKind.course,
        id: 'tr',
        version: version,
        url: '/course.zip',
        sha256: 'a' * 64,
        sizeBytes: 100,
        requires: const [],
      );

  CourseArtifactHandler handlerWith(
    CourseContentVersion? bundled,
  ) =>
      CourseArtifactHandler(
        store: store,
        bundledVersion: (_) async => bundled,
      );

  test(
      'accepts course versions strictly above bundled asset version even when '
      'below previously downloaded active version', () async {
    final dir4 = await extractCourse('course-v1.zip', 'v4');
    final dir5 = await extractCourse('course-v2.zip', 'v5');

    // Simulate active downloaded content currently at v5.
    final active = Directory(p.join(store.contentUpdatesRoot.path, 'tr'));
    await active.create(recursive: true);
    await File(p.join(active.path, 'index.json')).writeAsString(
      jsonEncode({'version': 5, 'sections': <Object>[]}),
    );

    const bundled = (index: 3, expressions: 1);
    await handlerWith(bundled).validate(
      StagedArtifact(artifact: artifactWithVersion(4), directory: dir4),
    );
    await handlerWith(bundled).validate(
      StagedArtifact(artifact: artifactWithVersion(5), directory: dir5),
    );
  });

  test(
      'rejects equal-or-lower version than bundled asset and outer/index '
      'version mismatch', () async {
    final dir4 = await extractCourse('course-v1.zip', 'v4');

    // Equal to bundled index.
    await expectLater(
      handlerWith(const (index: 4, expressions: 1)).validate(
        StagedArtifact(artifact: artifactWithVersion(4), directory: dir4),
      ),
      throwsA(
        isA<UpdateArtifactException>().having(
          (e) => e.message,
          'message',
          contains('内置'),
        ),
      ),
    );

    // Lower than bundled index.
    await expectLater(
      handlerWith(const (index: 6, expressions: 1)).validate(
        StagedArtifact(artifact: artifactWithVersion(4), directory: dir4),
      ),
      throwsA(isA<UpdateArtifactException>()),
    );

    // Outer artifact.version != downloaded.index (4).
    await expectLater(
      handlerWith(const (index: 3, expressions: 1)).validate(
        StagedArtifact(artifact: artifactWithVersion(5), directory: dir4),
      ),
      throwsA(
        isA<UpdateArtifactException>().having(
          (e) => e.message,
          'message',
          contains('不一致'),
        ),
      ),
    );

    // Null bundled version fails closed.
    await expectLater(
      handlerWith(null).validate(
        StagedArtifact(artifact: artifactWithVersion(4), directory: dir4),
      ),
      throwsA(isA<UpdateArtifactException>()),
    );
  });

  test(
      'index tie is allowed only when expressions version is strictly higher '
      'than bundled', () async {
    final dir = await extractCourse('course-v1.zip', 'v4-expr2');
    final exprFile = File(p.join(dir.path, 'expressions.json'));
    final expr =
        jsonDecode(await exprFile.readAsString()) as Map<String, dynamic>;
    expr['version'] = 2;
    await exprFile.writeAsString(jsonEncode(expr));

    // downloaded = (index: 4, expressions: 2) vs bundled (4, 1) -> pass.
    await handlerWith(const (index: 4, expressions: 1)).validate(
      StagedArtifact(artifact: artifactWithVersion(4), directory: dir),
    );

    // Equal expressions version -> reject.
    await expectLater(
      handlerWith(const (index: 4, expressions: 2)).validate(
        StagedArtifact(artifact: artifactWithVersion(4), directory: dir),
      ),
      throwsA(isA<UpdateArtifactException>()),
    );
  });

  test(
      'CourseContentSource.bundledVersionFor reads only bundled assets and '
      'ignores downloaded active directory', () async {
    LanguageRegistry.instance.replaceForTest(const [
      LanguageDescriptor(
        code: 'tr',
        displayName: 'Turkish',
        ttsLocale: 'tr-TR',
        dir: 'nouveau-turkish',
      ),
    ]);
    final downloads = Directory(p.join(sandbox.path, 'downloads'));
    final downloadedDir = Directory(p.join(downloads.path, 'tr'))
      ..createSync(recursive: true);
    final archive =
        ZipDecoder().decodeBytes(await loadUpdateFixture('course-v2.zip'));
    for (final file in archive) {
      if (!file.isFile) continue;
      final out = File(p.join(downloadedDir.path, file.name));
      await out.parent.create(recursive: true);
      await out.writeAsBytes(file.content as List<int>);
    }
    final bundle = _FakeAssetBundle({
      'assets/courses/nouveau-turkish/index.json': jsonEncode({
        'version': 2,
        'language': 'tr',
        'sections': const [],
      }),
      'assets/courses/nouveau-turkish/expressions.json': jsonEncode({
        'version': 4,
        'items': const [],
      }),
    });
    final source = CourseContentSource(
      bundle: bundle,
      updatesDirectory: () async => downloads,
    );

    final bundled = await source.bundledVersionFor('tr');
    expect(bundled, (index: 2, expressions: 4));
    // Selected content is the higher downloaded v5, but bundled stays 2.
    expect(await source.versionFor('tr'), (index: 5, expressions: 1));
    // Cached and still bundled after invalidate.
    source.invalidate('tr');
    expect(await source.bundledVersionFor('tr'), (index: 2, expressions: 4));
    expect(await source.bundledVersionFor('unknown-lang'), isNull);
  });
}

class _FakeAssetBundle extends CachingAssetBundle {
  _FakeAssetBundle(this.files);

  final Map<String, String> files;

  @override
  Future<ByteData> load(String key) async {
    final value = files[key];
    if (value == null) {
      throw FlutterError('Asset not found: $key');
    }
    return ByteData.sublistView(utf8.encode(value));
  }
}
