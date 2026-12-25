import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/application/update/feature_runtime.dart';
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_update/update_store.dart';

String _bundle({
  String title = '页面',
  List<String> requires = const ['block:card@1'],
}) =>
    jsonEncode(<String, Object?>{
      'format': kFeatureBundleFormat,
      'runtimeSchema': 1,
      'requires': requires,
      'pages': [
        {
          'id': 'main',
          'title': title,
          'blocks': [
            {'id': 'card', 'type': 'card', 'body': '正文'},
          ],
        },
      ],
      'entries': [
        {
          'id': 'entry.settings',
          'surface': 'settings',
          'title': '设置入口',
          'pageId': 'main',
        },
        {
          'id': 'entry.play',
          'surface': 'play',
          'title': '练习入口',
          'pageId': 'main',
        },
      ],
    });

void main() {
  late Directory sandbox;
  late UpdateStore store;
  const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 5);

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('feature-runtime-test-');
    store = UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );
    await store.saveState(const UpdateState(active: ref));
  });

  tearDown(() async {
    if (await sandbox.exists()) {
      await sandbox.delete(recursive: true);
    }
  });

  Future<void> writeFeature(String name, String content) async {
    final dir = Directory(
      p.join(store.generationDirectory(ref).path, 'features'),
    );
    await dir.create(recursive: true);
    await File(p.join(dir.path, name)).writeAsString(content, flush: true);
  }

  test('loads valid bundles and resolves entries by surface', () async {
    await writeFeature('alpha.json', _bundle(title: 'Alpha'));
    await writeFeature('beta.json', _bundle(title: 'Beta'));
    final runtime = FeatureRuntime(updateStore: store);

    await runtime.load();

    expect(runtime.isLoaded, isTrue);
    expect(runtime.rejectedBundles, 0);
    expect(runtime.bundles.map((active) => active.bundleId), ['alpha', 'beta']);
    expect(runtime.page('alpha', 'main')?.title, 'Alpha');
    expect(runtime.page('missing', 'main'), isNull);
    expect(runtime.entriesForSurface(FeatureSurface.settings), hasLength(2));
    expect(runtime.entriesForSurface(FeatureSurface.play), hasLength(2));
    expect(runtime.entriesForSurface(FeatureSurface.home), isEmpty);
  });

  test('rejects invalid and unsupported bundles while keeping others',
      () async {
    await writeFeature('good.json', _bundle(title: 'Good'));
    await writeFeature(
      'action.json',
      _bundle(title: 'Action', requires: const []),
    );
    await writeFeature(
      'future.json',
      _bundle(title: 'Future', requires: const ['block:future@1']),
    );
    await writeFeature('broken.json', '{not json');
    await writeFeature('bad name!.json', _bundle());

    final runtime = FeatureRuntime(updateStore: store);
    await runtime.load();
    expect(runtime.rejectedBundles, 3);
    expect(
        runtime.bundles.map((active) => active.bundleId), ['action', 'good']);

    const limited = UpdateCapabilities(
      runtimeSchema: 1,
      capabilities: {'action:startPractice@1'},
    );
    final limitedRuntime = FeatureRuntime(
      updateStore: store,
      capabilities: limited,
    );
    await limitedRuntime.load();
    expect(limitedRuntime.rejectedBundles, 4);
    expect(limitedRuntime.bundles.map((active) => active.bundleId), ['action']);
    expect(limitedRuntime.featureBundle('good'), isNull);
  });

  test('preview bundles override page lookup without active entries', () async {
    await writeFeature('alpha.json', _bundle(title: 'Alpha'));
    final runtime = FeatureRuntime(updateStore: store);
    await runtime.load();

    final staged = parseFeatureBundleJson(_bundle(title: 'Staged'));
    runtime.beginPreview({'alpha': staged});
    expect(runtime.isPreviewing, isTrue);
    expect(runtime.page('alpha', 'main')?.title, 'Staged');
    expect(runtime.entriesForSurface(FeatureSurface.settings), hasLength(1));
    expect(runtime.entriesForSurface(FeatureSurface.play).single.bundleId,
        'alpha');

    runtime.clearPreview();
    expect(runtime.isPreviewing, isFalse);
    expect(runtime.page('alpha', 'main')?.title, 'Alpha');

    runtime.beginPreview({'alpha': staged});
    await runtime.reloadFromDisk();
    expect(runtime.isPreviewing, isFalse);
    expect(runtime.page('alpha', 'main')?.title, 'Alpha');
  });

  test('reload reflects the active generation', () async {
    await writeFeature('alpha.json', _bundle(title: 'Alpha'));
    final runtime = FeatureRuntime(updateStore: store);
    await runtime.load();
    expect(runtime.page('alpha', 'main')?.title, 'Alpha');

    await store.saveState(const UpdateState());
    await runtime.reloadFromDisk();
    expect(runtime.bundles, isEmpty);
    expect(runtime.rejectedBundles, 0);

    await store.saveState(const UpdateState(active: ref));
    await writeFeature('alpha.json', _bundle(title: 'Reloaded'));
    await runtime.reloadFromDisk();
    expect(runtime.page('alpha', 'main')?.title, 'Reloaded');
  });
}
