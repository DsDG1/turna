import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/application/course_pack/course_pack_media.dart';
import 'package:turna/domain/update/media_index.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_update/media_resolver.dart';
import 'package:turna/service/remote_update/update_store.dart';

void main() {
  late Directory sandbox;
  late UpdateStore store;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('media-resolver-test-');
    store = UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );
    await store.mediaRoot.create(recursive: true);
    MediaResolver.configure(store);
  });

  tearDown(() async {
    MediaResolver.configure(null);
    CoursePackMedia.debugPersistRoot = null;
    CoursePackMedia.invalidateResolveCache();
    if (await sandbox.exists()) await sandbox.delete(recursive: true);
  });

  Future<String> writeBlob(String sha, String ext) async {
    final file = File(p.join(store.mediaRoot.path, '$sha$ext'));
    await file.writeAsBytes([1, 2, 3], flush: true);
    return file.path;
  }

  Future<void> writeGenerationIndex({
    required int releaseId,
    required Map<String, MediaFileEntry> files,
  }) async {
    final ref =
        UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: releaseId);
    final dir = Directory(p.join(store.generationDirectory(ref).path, 'media'));
    await dir.create(recursive: true);
    await File(p.join(dir.path, 'sample.json')).writeAsString(
      jsonEncode(MediaIndex(files: files).toJson()),
      flush: true,
    );
  }

  test('resolves active and LKG references only', () async {
    final activeSha = 'a' * 64;
    final lkgSha = 'b' * 64;
    final orphanSha = 'c' * 64;
    final activePath = await writeBlob(activeSha, '.png');
    final lkgPath = await writeBlob(lkgSha, '.png');
    await writeBlob(orphanSha, '.png');
    await writeGenerationIndex(
      releaseId: 1,
      files: {
        'images/a.png': MediaFileEntry(
          sha256: activeSha,
          ext: '.png',
          size: 3,
          mime: 'image/png',
        ),
      },
    );
    await writeGenerationIndex(
      releaseId: 2,
      files: {
        'images/b.png': MediaFileEntry(
          sha256: lkgSha,
          ext: '.png',
          size: 3,
          mime: 'image/png',
        ),
      },
    );
    await store.saveState(
      const UpdateState(
        active: UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
        lastKnownGood: UpdateReleaseRef(
          channel: ReleaseChannel.dev,
          releaseId: 2,
        ),
      ),
    );

    expect(
      await MediaResolver.resolveFile(mediaRefForSha(activeSha, '.png')),
      activePath,
    );
    expect(
      await MediaResolver.resolveFile(mediaRefForSha(lkgSha, '.png')),
      lkgPath,
    );
    expect(
      await MediaResolver.resolveFile(mediaRefForSha(orphanSha, '.png')),
      isNull,
    );
  });

  test('rejects malformed refs, missing blobs and invalid schemes', () async {
    final sha = 'd' * 64;
    await writeGenerationIndex(
      releaseId: 1,
      files: {
        'images/d.png': MediaFileEntry(
          sha256: sha,
          ext: '.png',
          size: 3,
          mime: 'image/png',
        ),
      },
    );
    await store.saveState(
      const UpdateState(
        active: UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
      ),
    );

    expect(parseRemoteMediaRef('turna-media://$sha.png'), isNotNull);
    expect(parseRemoteMediaRef('turna-media://../$sha.png'), isNull);
    expect(parseRemoteMediaRef('turna-media://$sha.exe'), isNull);
    expect(await MediaResolver.resolveFile('turna-media://$sha.png'), isNull);
    expect(
      await MediaResolver.resolveFile('turna-media://../$sha.png'),
      isNull,
    );
    expect(
        await MediaResolver.resolveFile('https://example.com/a.png'), isNull);
    expect(await MediaResolver.resolveFile('assets/images/a.png'), isNull);
    expect(MediaResolver.isBundledAssetRef('assets/images/a.png'), isTrue);
    expect(MediaResolver.isRemoteMedia('turna-media://$sha.png'), isTrue);
    expect(MediaResolver.isRemoteMedia('turnapack://es/a.png'), isFalse);
  });

  test('delegates turnapack refs to CoursePackMedia', () async {
    final persist = Directory(p.join(sandbox.path, 'imported_courses'));
    final mediaDir = Directory(p.join(persist.path, 'es', 'media'));
    await mediaDir.create(recursive: true);
    final file = File(p.join(mediaDir.path, 'dog.png'));
    await file.writeAsBytes([1, 2, 3], flush: true);
    CoursePackMedia.debugPersistRoot = persist;
    CoursePackMedia.invalidateResolveCache();

    expect(
      await MediaResolver.resolveFile('turnapack://es/dog.png'),
      file.path,
    );
    expect(
        await MediaResolver.resolveFile('turnapack://es/missing.png'), isNull);
  });

  test('prepares active logical index for course seeding', () async {
    final globalSha = 'e' * 64;
    final scopedSha = 'f' * 64;
    await writeGenerationIndex(
      releaseId: 1,
      files: {
        'images/logo.png': MediaFileEntry(
          sha256: globalSha,
          ext: '.png',
          size: 3,
          mime: 'image/png',
        ),
        'tr/audio/hello.mp3': MediaFileEntry(
          sha256: scopedSha,
          ext: '.mp3',
          size: 3,
          mime: 'audio/mpeg',
        ),
      },
    );
    await store.saveState(
      const UpdateState(
        active: UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1),
      ),
    );
    await MediaResolver.prepareLogicalIndex();

    expect(
      MediaResolver.resolveLogicalMediaRef('media/images/logo.png'),
      mediaRefForSha(globalSha, '.png'),
    );
    expect(
      MediaResolver.resolveLogicalMediaRef(
        'audio/hello.mp3',
        languageCode: 'tr',
      ),
      mediaRefForSha(scopedSha, '.mp3'),
    );
    expect(MediaResolver.resolveLogicalMediaRef('../logo.png'), isNull);
    expect(MediaResolver.resolveLogicalMediaRef('images/missing.png'), isNull);
  });
}
