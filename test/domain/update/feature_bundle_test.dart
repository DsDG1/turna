import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/domain/update/feature_bundle.dart';

String _bundle({
  int runtimeSchema = 1,
  List<Object?> requires = const [],
  required List<Object?> pages,
  List<Object?> entries = const [],
}) =>
    jsonEncode(<String, Object?>{
      'format': kFeatureBundleFormat,
      'runtimeSchema': runtimeSchema,
      'requires': requires,
      'pages': pages,
      'entries': entries,
    });

Map<String, Object?> _page(
  String id,
  List<Object?> blocks, {
  String title = '页面',
}) =>
    <String, Object?>{
      'id': id,
      'title': title,
      'blocks': blocks,
    };

String _sha() => 'a' * 64;

void main() {
  test('parses all supported blocks, actions and entries', () {
    final bundle = parseFeatureBundleJson(
      _bundle(
        requires: ['block:markdown@1'],
        pages: [
          _page('intro', [
            {
              'id': 'md',
              'type': 'markdown',
              'text': '# 标题\n- **粗体**',
            },
            {
              'id': 'card',
              'type': 'card',
              'title': '卡片',
              'body': '正文',
            },
            {
              'id': 'img',
              'type': 'image',
              'src': 'turna-media://${_sha()}.png',
              'caption': '图注',
            },
            {
              'id': 'img2',
              'type': 'image',
              'src': 'assets/icons/test.svg',
            },
            {
              'id': 'list',
              'type': 'list',
              'ordered': true,
              'items': ['一', '二'],
            },
            {
              'id': 'openPage',
              'type': 'link',
              'label': '内页',
              'action': {'type': 'openPage', 'pageId': 'second'},
            },
            {
              'id': 'openRoute',
              'type': 'link',
              'label': '设置',
              'action': {
                'type': 'openRoute',
                'route': 'settings',
                'destination': 'advanced',
              },
            },
            {
              'id': 'openUrl',
              'type': 'link',
              'label': '外链',
              'action': {'type': 'openUrl', 'url': 'https://example.com/a'},
            },
            {
              'id': 'setSetting',
              'type': 'link',
              'label': '设置项',
              'action': {
                'type': 'setSetting',
                'settingId': 'remote.demo',
                'value': true,
              },
            },
            {
              'id': 'practice',
              'type': 'link',
              'label': '练习',
              'action': {'type': 'startPractice', 'mode': 'srs'},
            },
            {'id': 'divider', 'type': 'divider'},
            {
              'id': 'check',
              'type': 'selfCheck',
              'question': '选一个',
              'options': ['A', 'B'],
              'answerIndex': 1,
              'explanation': '因为 B',
            },
          ]),
          _page('second', []),
        ],
        entries: [
          {
            'id': 'entry.settings',
            'surface': 'settings',
            'title': '云端功能',
            'subtitle': '说明',
            'icon': 'spark',
            'pageId': 'intro',
            'requires': ['action:setSetting@1'],
          },
          {
            'id': 'entry.play',
            'surface': 'play',
            'title': '练习入口',
            'pageId': 'second',
          },
        ],
      ),
    );

    expect(bundle.runtimeSchema, 1);
    expect(bundle.requires, ['block:markdown@1']);
    expect(bundle.pages, hasLength(2));
    expect(bundle.entries, hasLength(2));
    final blocks = bundle.page('intro')!.blocks;
    expect(blocks, hasLength(12));
    expect(blocks[0], isA<FeatureMarkdownBlock>());
    expect(blocks[1], isA<FeatureCardBlock>());
    final image = blocks[2] as FeatureImageBlock;
    expect(image.src, startsWith('turna-media://'));
    expect(blocks[3], isA<FeatureImageBlock>());
    expect((blocks[4] as FeatureListBlock).ordered, isTrue);
    expect(
      (blocks[5] as FeatureLinkBlock).action,
      isA<FeatureOpenPageAction>(),
    );
    final routeAction = (blocks[6] as FeatureLinkBlock).action;
    expect(routeAction, isA<FeatureOpenRouteAction>());
    expect((routeAction as FeatureOpenRouteAction).settingsDestination,
        'advanced');
    expect(
      (blocks[7] as FeatureLinkBlock).action,
      isA<FeatureOpenUrlAction>(),
    );
    expect(
      (blocks[8] as FeatureLinkBlock).action,
      isA<FeatureSetSettingAction>(),
    );
    expect(
      (blocks[9] as FeatureLinkBlock).action,
      isA<FeatureStartPracticeAction>(),
    );
    expect(blocks[10], isA<FeatureDividerBlock>());
    final check = blocks[11] as FeatureSelfCheckBlock;
    expect(check.answerIndex, 1);
    expect(check.explanation, '因为 B');
    expect(bundle.entriesFor(FeatureSurface.settings), hasLength(1));
    expect(bundle.entriesFor(FeatureSurface.play), hasLength(1));
    expect(bundle.allRequirements, contains('action:setSetting@1'));
  });

  test('unknown or malformed blocks are kept as isolated unknown blocks', () {
    final bundle = parseFeatureBundleJson(
      _bundle(
        pages: [
          _page('p', [
            {'type': 'card', 'body': 'ok'},
            {'id': 'future', 'type': 'futureBlock', 'foo': 1},
            {'id': 'badMd', 'type': 'markdown'},
            {
              'id': 'badImg',
              'type': 'image',
              'src': 'https://example.com/a.png'
            },
            {
              'id': 'badCheck',
              'type': 'selfCheck',
              'question': 'Q',
              'options': ['A', 'B'],
              'answerIndex': 5,
            },
            {
              'id': 'bad-link',
              'type': 'link',
              'label': 'x',
              'action': {'type': 'openUrl', 'url': 'http://x'}
            },
            {'id': 'bad-id!', 'type': 'card', 'body': 'no'},
            {
              'id': 'badRoute',
              'type': 'link',
              'label': 'x',
              'action': {'type': 'openRoute', 'route': 'unknown'},
            },
          ]),
        ],
      ),
    );
    final blocks = bundle.pages.single.blocks;
    expect(blocks, hasLength(8));
    expect(blocks[0], isA<FeatureCardBlock>());
    for (var i = 1; i < blocks.length; i++) {
      expect(blocks[i], isA<FeatureUnknownBlock>());
    }
    expect((blocks[1] as FeatureUnknownBlock).kind, 'futureBlock');
    expect((blocks[2] as FeatureUnknownBlock).kind, 'markdown');
    expect((blocks[3] as FeatureUnknownBlock).kind, 'image');
    expect((blocks[4] as FeatureUnknownBlock).kind, 'selfCheck');
    expect((blocks[5] as FeatureUnknownBlock).kind, 'link');
    expect((blocks[6] as FeatureUnknownBlock).id, isNull);
    expect((blocks[7] as FeatureUnknownBlock).kind, 'link');
  });
  test('structural limits reject malformed bundles', () {
    expect(
      () => parseFeatureBundleJson(_bundle(pages: [])),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(
        _bundle(pages: [
          for (var i = 0; i <= kMaxFeaturePages; i++) _page('p$i', []),
        ]),
      ),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(
        _bundle(pages: [
          _page('p', [
            for (var i = 0; i <= kMaxFeatureBlocksPerPage; i++)
              {'type': 'divider'},
          ]),
        ]),
      ),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(
        _bundle(
          pages: [
            for (var p = 0; p < 4; p++)
              _page('p$p', [
                for (var b = 0; b <= kMaxFeatureBlocksPerPage; b++)
                  {'type': 'divider'},
              ]),
          ],
        ),
      ),
      // Per-page limit is already exceeded above; use a wider bundle that
      // only breaches the total limit by keeping pages under 60 blocks.
      throwsA(isA<FeatureBundleException>()),
    );
    final totalLimitPages = <Object?>[
      for (var p = 0; p < 4; p++)
        _page('p$p', [
          for (var b = 0; b < kMaxFeatureBlocksPerPage; b++)
            {'type': 'divider'},
        ]),
    ];
    expect(
      () => parseFeatureBundleJson(_bundle(pages: totalLimitPages)),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(_bundle(
        pages: [_page('p', [])],
        entries: [
          for (var i = 0; i <= kMaxFeatureEntries; i++)
            {
              'id': 'entry.e$i',
              'surface': 'settings',
              'title': '入口',
              'pageId': 'p',
            },
        ],
      )),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(
        _bundle(pages: [_page('p', []), _page('p', [])]),
      ),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(
        _bundle(pages: [
          _page('p', [
            {'id': 'dup', 'type': 'divider'},
            {'id': 'dup', 'type': 'divider'},
          ]),
        ]),
      ),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(
        _bundle(
          pages: [_page('p', [])],
          entries: [
            {
              'id': 'entry.same',
              'surface': 'settings',
              'title': 'A',
              'pageId': 'p',
            },
            {
              'id': 'entry.same',
              'surface': 'settings',
              'title': 'B',
              'pageId': 'p',
            },
          ],
        ),
      ),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(
        _bundle(
          pages: [_page('p', [])],
          entries: [
            {
              'id': 'entry.missing',
              'surface': 'play',
              'title': 'A',
              'pageId': 'missing',
            },
          ],
        ),
      ),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(_bundle(
        runtimeSchema: -1,
        pages: [_page('p', [])],
      )),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(_bundle(
        requires: ['not-a-capability'],
        pages: [_page('p', [])],
      )),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(_bundle(
        requires: ['block:card@1', 'block:card@1'],
        pages: [_page('p', [])],
      )),
      throwsA(isA<FeatureBundleException>()),
    );
    expect(
      () => parseFeatureBundleJson(_bundle(
        requires: [
          for (var i = 0; i <= kMaxFeatureRequires; i++)
            'block:card@1'.replaceFirst('card', 'c$i'),
        ],
        pages: [_page('p', [])],
      )),
      throwsA(isA<FeatureBundleException>()),
    );
    final oversized = Uint8List(kMaxFeatureBundleBytes + 1);
    expect(
      () => parseFeatureBundleBytes(oversized),
      throwsA(isA<FeatureBundleException>()),
    );
  });

  test('capability negotiation checks runtime schema and requirements', () {
    final bundle = parseFeatureBundleJson(
      _bundle(
        requires: const ['block:markdown@1'],
        pages: [_page('p', [])],
        entries: [
          {
            'id': 'entry.settings',
            'surface': 'settings',
            'title': '设置入口',
            'pageId': 'p',
            'requires': const ['action:setSetting@1'],
          },
        ],
      ),
    );
    expect(bundle.allRequirements, {'block:markdown@1', 'action:setSetting@1'});
    expect(bundle.isSupportedBy(UpdateCapabilities.shell), isTrue);
    const missingAction = UpdateCapabilities(
      runtimeSchema: 1,
      capabilities: {'block:markdown@1'},
    );
    expect(bundle.isSupportedBy(missingAction), isFalse);
    const futureRuntime = UpdateCapabilities(
      runtimeSchema: 1,
      capabilities: {
        'block:markdown@1',
        'action:setSetting@1',
      },
    );
    final futureBundle = parseFeatureBundleJson(
      _bundle(
        runtimeSchema: 2,
        pages: [_page('p', [])],
      ),
    );
    expect(futureBundle.isSupportedBy(futureRuntime), isFalse);
  });
}
