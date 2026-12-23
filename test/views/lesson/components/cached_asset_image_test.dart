import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/domain/update/media_index.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_update/media_resolver.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/views/lesson/components/cached_asset_image.dart';

const _pngBase64 =
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==';
const _svgText =
    '<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4"/></svg>';
const _pngSha =
    '4ff6ab670a58c14270e034e2090d9a432caa263a14e0a25785386b0c12f880b5';
const _svgSha =
    '03f0f9b1d7d1cb56156996e0b5a7f6d091304cc22a6eb062812d4599ec1af0df';

void main() {
  late Directory sandbox;
  late UpdateStore store;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('cached-image-test-');
    store = UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );
    await store.mediaRoot.create(recursive: true);
    final pngBytes = base64Decode(_pngBase64);
    final svgBytes = utf8.encode(_svgText);
    await File(p.join(store.mediaRoot.path, '$_pngSha.png'))
        .writeAsBytes(pngBytes, flush: true);
    await File(p.join(store.mediaRoot.path, '$_svgSha.svg'))
        .writeAsBytes(svgBytes, flush: true);
    const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 1);
    final mediaDir = Directory(
      p.join(store.generationDirectory(ref).path, 'media'),
    );
    await mediaDir.create(recursive: true);
    await File(p.join(mediaDir.path, 'sample.json')).writeAsString(
      jsonEncode(
        MediaIndex(
          files: {
            'images/logo.png': MediaFileEntry(
              sha256: _pngSha,
              ext: '.png',
              size: pngBytes.length,
              mime: 'image/png',
            ),
            'images/icon.svg': MediaFileEntry(
              sha256: _svgSha,
              ext: '.svg',
              size: svgBytes.length,
              mime: 'image/svg+xml',
            ),
          },
        ).toJson(),
      ),
      flush: true,
    );
    await store.saveState(const UpdateState(active: ref));
    MediaResolver.configure(store);
  });

  tearDown(() async {
    MediaResolver.configure(null);
    if (await sandbox.exists()) await sandbox.delete(recursive: true);
  });

  testWidgets('renders remote turna-media PNG through Image.file',
      (tester) async {
    await tester.runAsync(() async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: CachedAssetImage(asset: 'turna-media://$_pngSha.png'),
          ),
        ),
      );
      await Future<void>.delayed(const Duration(milliseconds: 50));
      await tester.pump();
    });
    await tester.pump();
    expect(find.byType(Image), findsOneWidget);
    final image = tester.widget<Image>(find.byType(Image));
    final provider = image.image;
    expect(provider, isA<ResizeImage>());
    expect((provider as ResizeImage).imageProvider, isA<FileImage>());
    expect(tester.takeException(), isNull);
  });

  testWidgets('renders remote turna-media SVG through SvgPicture.file',
      (tester) async {
    await tester.runAsync(() async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: CachedAssetImage(asset: 'turna-media://$_svgSha.svg'),
          ),
        ),
      );
      await Future<void>.delayed(const Duration(milliseconds: 50));
      await tester.pump();
    });
    await tester.pump();
    expect(find.byType(SvgPicture), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('renders the bundled course SVG through the shared image widget',
      (
    tester,
  ) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: CachedAssetImage(asset: 'assets/images/course/nt/cay.svg'),
        ),
      ),
    );
    await tester.pump();
    expect(find.byType(SvgPicture), findsOneWidget);
    expect(tester.takeException(), isNull);
  });
}
