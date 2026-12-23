import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:turna/application/update/feature_runtime.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/views/feature/components/remote_block_renderer.dart';
import 'package:turna/views/feature/components/remote_feature_entries.dart';
import 'package:turna/service/remote_update/update_store.dart';

Widget _harness(Widget child) => MaterialApp(
      home: Scaffold(
        body: SingleChildScrollView(child: child),
      ),
    );

void main() {
  late Directory sandbox;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('feature-entries-');
  });

  tearDown(() async {
    if (await sandbox.exists()) await sandbox.delete(recursive: true);
  });

  testWidgets('renders supported blocks', (tester) async {
    await tester.binding.setSurfaceSize(const Size(800, 2000));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    const blocks = <FeatureBlock>[
      FeatureMarkdownBlock(
        text: '# 标题\n- **粗体** `code` *斜体*',
      ),
      FeatureCardBlock(title: '卡片', body: '正文'),
      FeatureListBlock(items: ['一', '二'], ordered: true),
      FeatureDividerBlock(),
      FeatureLinkBlock(
        label: '练习',
        action: FeatureStartPracticeAction(FeaturePracticeMode.srs),
      ),
    ];
    await tester.pumpWidget(
      _harness(
        Column(
          children: [
            for (final block in blocks)
              RemoteBlockRenderer(bundleId: 'demo', block: block),
          ],
        ),
      ),
    );

    expect(find.textContaining('标题', findRichText: true), findsOneWidget);
    expect(find.textContaining('粗体', findRichText: true), findsWidgets);
    expect(find.text('卡片'), findsOneWidget);
    expect(find.text('正文'), findsOneWidget);
    expect(find.text('1.'), findsOneWidget);
    expect(find.text('一'), findsOneWidget);
    expect(find.text('二'), findsOneWidget);
    expect(find.byType(Divider), findsOneWidget);
    expect(find.text('练习'), findsOneWidget);
  });

  testWidgets('unknown and malformed blocks render isolated warnings',
      (tester) async {
    await tester.pumpWidget(
      _harness(
        Column(
          children: const [
            RemoteBlockRenderer(
              bundleId: 'demo',
              block: FeatureUnknownBlock(
                id: 'future',
                kind: 'futureBlock',
                reason: '不支持的区块类型',
              ),
            ),
          ],
        ),
      ),
    );

    expect(find.textContaining('futureBlock'), findsOneWidget);
  });

  testWidgets('selfCheck gives local feedback without persistence',
      (tester) async {
    await tester.pumpWidget(
      _harness(
        const RemoteBlockRenderer(
          bundleId: 'demo',
          block: FeatureSelfCheckBlock(
            question: '选一个',
            options: ['A', 'B'],
            answerIndex: 1,
            explanation: '因为 B',
          ),
        ),
      ),
    );

    expect(find.text('选一个'), findsOneWidget);
    await tester.tap(find.text('A'));
    await tester.pumpAndSettle();
    expect(find.text('回答不正确'), findsOneWidget);
    expect(find.text('因为 B'), findsOneWidget);

    await tester.pumpWidget(
      _harness(
        const RemoteBlockRenderer(
          key: ValueKey('second'),
          bundleId: 'demo',
          block: FeatureSelfCheckBlock(
            question: '选一个',
            options: ['A', 'B'],
            answerIndex: 1,
            explanation: '因为 B',
          ),
        ),
      ),
    );
    await tester.tap(find.text('B'));
    await tester.pumpAndSettle();
    expect(find.text('回答正确'), findsOneWidget);
  });

  testWidgets('entries render on their surface and hide elsewhere',
      (tester) async {
    final store = UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );
    const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 5);
    final runtime = FeatureRuntime(updateStore: store);
    await tester.runAsync(() async {
      await store.saveState(const UpdateState(active: ref));
      final dir = Directory(
        p.join(store.generationDirectory(ref).path, 'features'),
      );
      await dir.create(recursive: true);
      await File(p.join(dir.path, 'demo.json')).writeAsString(
        jsonEncode({
          'format': kFeatureBundleFormat,
          'runtimeSchema': 1,
          'pages': [
            {
              'id': 'main',
              'title': '页面',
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
              'subtitle': '说明',
              'pageId': 'main',
            },
          ],
        }),
        flush: true,
      );
      await runtime.load();
    });

    await tester.pumpWidget(
      _harness(
        RemoteFeatureEntries(
          surface: FeatureSurface.settings,
          runtime: runtime,
        ),
      ),
    );
    expect(find.text('云端功能'), findsOneWidget);
    expect(find.text('设置入口'), findsOneWidget);

    await tester.pumpWidget(
      _harness(
        RemoteFeatureEntries(
          surface: FeatureSurface.home,
          runtime: runtime,
        ),
      ),
    );
    expect(find.text('云端功能'), findsNothing);
    expect(find.text('设置入口'), findsNothing);
  });
}
