import 'dart:convert';
import 'dart:io';

import 'package:archive/archive.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/domain/update/media_index.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/release_manifest.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_update/artifact_handler.dart';
import 'package:turna/service/remote_update/media_artifact_handler.dart';
import 'package:turna/service/remote_update/media_store.dart';
import 'package:turna/service/remote_update/update_store.dart';

List<int> _pngBytes() => [
      0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, //
      0, 0, 0, 0,
    ];

List<int> _mp3Bytes() => [
      0x49, 0x44, 0x33, 0x03, 0, 0, 0, 0, 0, 0, //
      0, 0, 0, 0,
    ];

List<int> _zip(Map<String, List<int>> files) {
  final archive = Archive();
  for (final entry in files.entries) {
    archive.addFile(ArchiveFile(entry.key, entry.value.length, entry.value));
  }
  return ZipEncoder().encode(archive);
}

ReleaseArtifact _artifact(String id) => ReleaseArtifact(
      kind: ReleaseArtifactKind.media,
      id: id,
      version: 1,
      url: '/media.zip',
      sha256: 'a' * 64,
      sizeBytes: 1,
      requires: const [],
    );

void main() {
  late Directory sandbox;
  late UpdateStore store;
  late MediaArtifactHandler handler;
  late Directory generation;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('media-store-test-');
    store = UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );
    handler = MediaArtifactHandler(store: store);
    generation = await store.createGenerationDirectory(
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
    );
  });

  tearDown(() async {
    if (await sandbox.exists()) await sandbox.delete(recursive: true);
  });

  Future<StagedArtifact> stageZip(
    List<int> zipBytes, {
    String id = 'sample',
    String tag = 'pkg',
  }) async {
    final package = File(p.join(sandbox.path, '$tag.zip'));
    await package.writeAsBytes(zipBytes, flush: true);
    final dir = Directory(p.join(sandbox.path, 'staging-$tag-$id'));
    await dir.create(recursive: true);
    await handler.stage(package, dir);
    final staged = StagedArtifact(artifact: _artifact(id), directory: dir);
    await handler.validate(staged);
    return staged;
  }

  test('stagest fixture package and applies content-addressed blobs', () async {
    final package = File(
      p.join('test', 'fixtures', 'update', 'media-v1.zip'),
    );
    final dir = Directory(p.join(sandbox.path, 'staging-fixture'));
    await dir.create(recursive: true);
    await handler.stage(package, dir);
    final staged =
        StagedArtifact(artifact: _artifact('sample'), directory: dir);
    await handler.validate(staged);
    final undo = await handler.prepareUndo(
      staged,
      transactionId: 'tx-1',
      generationDirectory: generation,
    );
    await handler.apply(
      staged,
      transactionId: 'tx-1',
      generationDirectory: generation,
      undo: undo,
    );

    final index = parseMediaIndexBytes(
      await File(
        p.join(generation.path, 'media', 'sample.json'),
      ).readAsBytes(),
    );
    expect(index.files, hasLength(3));
    final png = index.files['images/logo.png']!;
    final mp3 = index.files['audio/hello.mp3']!;
    final svg = index.files['images/icon.svg']!;
    for (final entry in [png, mp3, svg]) {
      final blob = File(p.join(store.mediaRoot.path, entry.blobName));
      expect(await blob.exists(), isTrue);
      expect(await blob.length(), entry.size);
    }
    expect(png.mime, 'image/png');
    expect(mp3.mime, 'audio/mpeg');
    expect(svg.mime, 'image/svg+xml');
  });

  test('indexless package derives hashes and deduplicates identical bytes',
      () async {
    final png = _pngBytes();
    final mp3 = _mp3Bytes();
    final staged = await stageZip(
      _zip({
        'images/a.png': png,
        'images/b.png': png,
        'audio/a.mp3': mp3,
      }),
      tag: 'indexless',
    );
    final undo = await handler.prepareUndo(
      staged,
      transactionId: 'tx-2',
      generationDirectory: generation,
    );
    await handler.apply(
      staged,
      transactionId: 'tx-2',
      generationDirectory: generation,
      undo: undo,
    );

    final index = parseMediaIndexBytes(
      await File(
        p.join(generation.path, 'media', 'sample.json'),
      ).readAsBytes(),
    );
    expect(index.files, hasLength(3));
    expect(
      index.files['images/a.png']!.sha256,
      index.files['images/b.png']!.sha256,
    );
    final blobs = await store.mediaRoot.list(followLinks: false).toList();
    expect(blobs.whereType<File>(), hasLength(2));
    expect(
      await MediaStore(updateStore: store).cacheSizeBytes(),
      png.length + mp3.length,
    );

    // Re-applying over a fresh generation skips existing blobs idempotently.
    final generation2 = await store.createGenerationDirectory(
      const UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 2),
    );
    await handler.apply(
      staged,
      transactionId: 'tx-3',
      generationDirectory: generation2,
      undo: undo,
    );
    expect(
      await MediaStore(updateStore: store).cacheSizeBytes(),
      png.length + mp3.length,
    );
  });

  test('stage and validate reject invalid packages', () async {
    var counter = 0;
    Future<void> expectStageFails(Map<String, List<int>> files) async {
      await expectLater(
        stageZip(_zip(files), tag: 'bad-${counter++}'),
        throwsA(isA<UpdateArtifactException>()),
      );
    }

    await expectStageFails({
      'images/bad.png': utf8.encode('not a png'),
    });
    await expectStageFails({
      'clip.txt': utf8.encode('unknown extension'),
    });
    final wrongHash = jsonEncode({
      'format': kMediaIndexFormat,
      'files': {
        'images/logo.png': {
          'sha256': 'b' * 64,
          'ext': '.png',
          'mime': 'image/png',
          'size': _pngBytes().length,
        },
      },
    });
    await expectStageFails({
      'index.json': utf8.encode(wrongHash),
      'images/logo.png': _pngBytes(),
    });
    final missingBlob = jsonEncode({
      'format': kMediaIndexFormat,
      'files': {
        'images/logo.png': {
          'sha256': 'b' * 64,
          'ext': '.png',
          'mime': 'image/png',
          'size': _pngBytes().length,
        },
      },
    });
    await expectStageFails({'index.json': utf8.encode(missingBlob)});
    final extra = jsonEncode({
      'format': kMediaIndexFormat,
      'files': {
        'images/logo.png': {
          'sha256': 'b' * 64,
          'ext': '.png',
          'mime': 'image/png',
          'size': _pngBytes().length,
        },
      },
    });
    await expectStageFails({
      'index.json': utf8.encode(extra),
      'images/logo.png': _pngBytes(),
      'images/sneaky.png': _pngBytes(),
    });
    await expectStageFails({
      '../evil.png': _pngBytes(),
    });
    await expectStageFails({
      'index.json': utf8.encode('{"format":"other"}'),
    });
    await expectStageFails({
      'images/empty.png': <int>[],
    });
  });

  test('validate detects tampering after staging', () async {
    final staged = await stageZip(
      _zip({'images/a.png': _pngBytes()}),
      tag: 'tamper',
    );
    await File(
      p.joinAll([staged.directory.path, 'images', 'a.png']),
    ).writeAsBytes(_mp3Bytes(), flush: true);
    await expectLater(
      handler.validate(staged),
      throwsA(isA<UpdateArtifactException>()),
    );
  });

  test('garbage collection protects references and honors grace', () async {
    final now = DateTime.utc(2026, 6, 1, 12);
    final old = DateTime.utc(2020, 1, 1);
    final mediaStore = MediaStore(
      updateStore: store,
      now: () => now,
      grace: const Duration(hours: 24),
    );
    await mediaStore.ensureLayout();

    Future<String> writeBlob(String sha, String ext, DateTime modified) async {
      final file = File(p.join(store.mediaRoot.path, '$sha$ext'));
      await file.writeAsBytes([1, 2, 3], flush: true);
      await file.setLastModified(modified);
      return file.path;
    }

    Future<void> writeIndex(
      UpdateReleaseRef ref,
      String sha,
    ) async {
      final dir = Directory(
        p.join(store.generationDirectory(ref).path, 'media'),
      );
      await dir.create(recursive: true);
      final index = MediaIndex(
        files: {
          'images/a.png': MediaFileEntry(
            sha256: sha,
            ext: '.png',
            size: 3,
            mime: 'image/png',
          ),
        },
      );
      await File(p.join(dir.path, 'sample.json'))
          .writeAsString(jsonEncode(index.toJson()), flush: true);
    }

    final active = '1' * 64;
    final lkg = '2' * 64;
    final pending = '3' * 64;
    final rollback = '4' * 64;
    final retired = '5' * 64;
    final fresh = '6' * 64;
    const refActive =
        UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1);
    const refLkg = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 2);
    const refPending =
        UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 3);
    const refRollback =
        UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 4);
    await writeIndex(refActive, active);
    await writeIndex(refLkg, lkg);
    await writeIndex(refPending, pending);
    await writeIndex(refRollback, rollback);
    await store.saveState(
      const UpdateState(active: refActive, lastKnownGood: refLkg),
    );
    await store.savePending(
      const PendingUpdate(
        transactionId: 'tx',
        channel: ReleaseChannel.dev,
        releaseId: 3,
        previousChannel: ReleaseChannel.dev,
        previousReleaseId: 1,
      ),
    );
    await store.saveRollback(
      const RollbackRecord(target: refRollback, undo: []),
    );
    for (final sha in [active, lkg, pending, rollback, retired]) {
      await writeBlob(sha, '.png', old);
    }
    await writeBlob(fresh, '.png', now.subtract(const Duration(hours: 1)));

    final result = await mediaStore.collectGarbage();
    expect(result.deletedFiles, 1);
    expect(result.deletedBytes, 3);
    for (final sha in [active, lkg, pending, rollback, fresh]) {
      expect(
        await File(p.join(store.mediaRoot.path, '$sha.png')).exists(),
        isTrue,
        reason: 'blob $sha should be kept',
      );
    }
    expect(
      await File(p.join(store.mediaRoot.path, '$retired.png')).exists(),
      isFalse,
    );

    await mediaStore.collectGarbage();
    final noGrace = MediaStore(
      updateStore: store,
      now: () => now,
      grace: Duration.zero,
    );
    await noGrace.collectGarbage();
    expect(
      await File(p.join(store.mediaRoot.path, '$fresh.png')).exists(),
      isFalse,
    );
  });
}
