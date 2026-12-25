import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/domain/update/feature_bundle.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/remote_config.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/views/feature/components/remote_block_renderer.dart';

Widget _harness(Widget child, {RemoteConfigStore? store}) {
  final app = MaterialApp(
    home: Scaffold(
      body: SingleChildScrollView(child: child),
    ),
  );
  if (store == null) return app;
  return ChangeNotifierProvider<RemoteConfigStore>.value(
    value: store,
    child: app,
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory sandbox;
  late RemoteConfigStore remote;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('feature-action-test-');
    SharedPreferences.setMockInitialValues({});
    debugObtainSharedPreferencesInstance = SharedPreferences.getInstance();
    debugResetStreamingSharedPreferencesInstance();
    final prefs = AppPrefs(await StreamingSharedPreferences.instance);
    final store = UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );
    const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 5);
    await store.saveState(const UpdateState(active: ref));
    final dir = Directory(
      p.join(store.generationDirectory(ref).path, 'config'),
    );
    await dir.create(recursive: true);
    await File(p.join(dir.path, 'sample.json')).writeAsString(
      jsonEncode({
        'format': kRemoteConfigFormat,
        'settings': [
          {
            'id': 'remote.toggle',
            'schemaVersion': 1,
            'type': 'bool',
            'default': false,
            'scope': 'user',
            'control': 'switch',
            'copy': {'title': '远端开关'},
            'destination': 'advanced',
            'order': 1,
          },
        ],
      }),
      flush: true,
    );
    remote = RemoteConfigStore(updateStore: store, prefs: prefs);
    await remote.load();
  });

  tearDown(() async {
    remote.dispose();
    if (await sandbox.exists()) await sandbox.delete(recursive: true);
  });

  testWidgets('setSetting applies a declared remote setting', (tester) async {
    await tester.pumpWidget(
      _harness(
        const RemoteBlockRenderer(
          bundleId: 'demo',
          block: FeatureLinkBlock(
            label: '开启开关',
            action: FeatureSetSettingAction(
              settingId: 'remote.toggle',
              value: true,
            ),
          ),
        ),
        store: remote,
      ),
    );
    await tester.tap(find.text('开启开关'));
    await tester.pumpAndSettle();
    expect(remote.effectiveValue('remote.toggle'), isTrue);
    expect(find.text(AppStrings.featureSettingApplied), findsOneWidget);
  });

  testWidgets('setSetting rejects without a config store', (tester) async {
    await tester.pumpWidget(
      _harness(
        const RemoteBlockRenderer(
          bundleId: 'demo',
          block: FeatureLinkBlock(
            label: '开启开关',
            action: FeatureSetSettingAction(
              settingId: 'remote.toggle',
              value: true,
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('开启开关'));
    await tester.pumpAndSettle();
    expect(find.text(AppStrings.featureSettingRejected), findsOneWidget);
  });

  testWidgets('openUrl asks for confirmation before leaving the app',
      (tester) async {
    await tester.pumpWidget(
      _harness(
        const RemoteBlockRenderer(
          bundleId: 'demo',
          block: FeatureLinkBlock(
            label: '打开外链',
            action: FeatureOpenUrlAction('https://example.com/a'),
          ),
        ),
      ),
    );
    await tester.tap(find.text('打开外链'));
    await tester.pumpAndSettle();
    expect(find.text(AppStrings.featureOpenUrlConfirmTitle), findsOneWidget);
    expect(
      find.text(AppStrings.featureOpenUrlConfirmMessage('https://example.com/a')),
      findsOneWidget,
    );
  });
}
