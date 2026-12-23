import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/application/update/feature_runtime.dart';
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/views/feature/components/remote_feature_entries.dart';
import 'package:turna/views/feature/components/remote_inline_slots.dart';

String _inlineBundle({
  required String homeSurface,
  String extraRequire = 'block:card@1',
}) =>
    jsonEncode(<String, Object?>{
      'format': kFeatureBundleFormat,
      'runtimeSchema': 1,
      'requires': <String>[extraRequire],
      'pages': [
        {
          'id': 'home_page',
          'title': '首页内联页',
          'blocks': [
            {'id': 'm1', 'type': 'markdown', 'text': '首页内联公告'},
            {'id': 'c1', 'type': 'card', 'title': '首页卡片标题', 'body': '首页卡片正文'},
          ],
        },
        {
          'id': 'play_page',
          'title': '练习内联页',
          'blocks': [
            {'id': 'c2', 'type': 'card', 'title': '练习提示卡', 'body': '练习内联正文'},
          ],
        },
      ],
      'entries': [
        {
          'id': 'entry.inline.home',
          'surface': homeSurface,
          'title': '首页内联入口',
          'pageId': 'home_page',
          'requires': <String>[],
        },
        {
          'id': 'entry.inline.play',
          'surface': 'play_inline',
          'title': '练习内联入口',
          'pageId': 'play_page',
          'requires': <String>[],
        },
      ],
    });

void main() {
  group('FeatureSurface inline capabilities', () {
    test(
        'allRequirements includes surface capabilities and shell supports them',
        () {
      final bundle = parseFeatureBundleBytes(
        utf8.encode(_inlineBundle(homeSurface: 'home_inline')),
      );
      expect(bundle.allRequirements, contains('surface:homeInline@1'));
      expect(bundle.allRequirements, contains('surface:playInline@1'));
      expect(bundle.isSupportedBy(UpdateCapabilities.shell), isTrue);
      expect(
          UpdateCapabilities.shell.capabilities,
          containsAll(
              <String>['surface:homeInline@1', 'surface:playInline@1']));

      const oldShell = UpdateCapabilities(
        runtimeSchema: 1,
        capabilities: <String>{'block:card@1', 'block:markdown@1'},
      );
      expect(bundle.isSupportedBy(oldShell), isFalse);
      expect(bundle.entriesFor(FeatureSurface.home), isEmpty);
      expect(bundle.entriesFor(FeatureSurface.play), isEmpty);
      expect(bundle.entriesFor(FeatureSurface.homeInline), hasLength(1));
      expect(bundle.entriesFor(FeatureSurface.playInline), hasLength(1));
    });

    test('explicit surface capability string accepted by requires parser', () {
      final bundle = parseFeatureBundleBytes(
        utf8.encode(_inlineBundle(
          homeSurface: 'home_inline',
          extraRequire: 'surface:homeInline@1',
        )),
      );
      expect(bundle.requires, contains('surface:homeInline@1'));
    });
  });

  group('RemoteInlineSlot', () {
    late Directory sandbox;
    late UpdateStore store;
    late FeatureRuntime runtime;
    const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 3);

    setUp(() async {
      sandbox = await Directory.systemTemp.createTemp('remote-inline-slot-');
      store = UpdateStore(
        root: Directory(p.join(sandbox.path, 'turna_updates')),
        contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
      );
      await store.saveState(const UpdateState(active: ref));
      final dir = Directory(
        p.join(store.generationDirectory(ref).path, 'features'),
      );
      await dir.create(recursive: true);
      await File(p.join(dir.path, 'inline.json'))
          .writeAsString(_inlineBundle(homeSurface: 'home_inline'));
      runtime = FeatureRuntime(updateStore: store);
      await runtime.load();
    });

    tearDown(() async {
      runtime.dispose();
      if (await sandbox.exists()) {
        await sandbox.delete(recursive: true);
      }
    });

    Widget harness(Widget child) => MaterialApp(
          home: Scaffold(body: SingleChildScrollView(child: child)),
        );

    testWidgets('renders inline blocks without leaking into entry lists',
        (tester) async {
      await tester.binding.setSurfaceSize(const Size(800, 2000));
      addTearDown(() => tester.binding.setSurfaceSize(null));

      await tester.pumpWidget(
        harness(
          Column(
            children: [
              const RemoteInlineSlot(surface: FeatureSurface.homeInline),
              const RemoteFeatureEntries(surface: FeatureSurface.home),
            ],
          ),
        ),
      );
      // runtime omitted -> readOptionalProvider returns null -> shrink
      expect(find.text('首页卡片标题'), findsNothing);

      await tester.pumpWidget(
        harness(
          Column(
            children: [
              RemoteInlineSlot(
                surface: FeatureSurface.homeInline,
                runtime: runtime,
              ),
              RemoteFeatureEntries(
                surface: FeatureSurface.home,
                runtime: runtime,
              ),
            ],
          ),
        ),
      );
      await tester.pump();
      expect(find.text('首页卡片标题'), findsOneWidget);
      expect(find.text('首页内联公告', findRichText: true), findsWidgets);
      expect(find.text('练习提示卡'), findsNothing);
      expect(find.text('首页内联入口'), findsNothing);

      await tester.pumpWidget(
        harness(
          RemoteInlineSlot(
            surface: FeatureSurface.playInline,
            runtime: runtime,
          ),
        ),
      );
      await tester.pump();
      expect(find.text('练习提示卡'), findsOneWidget);
      expect(find.text('首页卡片标题'), findsNothing);
    });

    testWidgets('returns shrink when surface has no entries', (tester) async {
      await tester.pumpWidget(
        harness(
          RemoteInlineSlot(
            surface: FeatureSurface.settings,
            runtime: runtime,
          ),
        ),
      );
      expect(find.byType(SizedBox), findsWidgets);
      expect(find.text('首页卡片标题'), findsNothing);
    });
  });
}
