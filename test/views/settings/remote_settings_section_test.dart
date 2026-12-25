import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/remote_config.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/views/settings/components/remote_settings_section.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory sandbox;
  late AppPrefs prefs;
  late UpdateStore store;

  const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 5);

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('remote-settings-view-');
    SharedPreferences.setMockInitialValues({});
    debugObtainSharedPreferencesInstance = SharedPreferences.getInstance();
    debugResetStreamingSharedPreferencesInstance();
    prefs = AppPrefs(await StreamingSharedPreferences.instance);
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

  Map<String, Object?> config({int sliderMax = 50}) => {
        'format': kRemoteConfigFormat,
        'settings': [
          {
            'id': 'remote.switch',
            'schemaVersion': 1,
            'type': 'bool',
            'default': false,
            'scope': 'user',
            'control': 'switch',
            'copy': {'title': '远端开关', 'description': '开关说明'},
            'destination': 'appearanceAndSound',
            'order': 1,
          },
          {
            'id': 'remote.choice',
            'schemaVersion': 1,
            'type': 'choice',
            'default': 'normal',
            'scope': 'user',
            'control': 'choice',
            'constraints': {
              'choices': ['normal', 'compact'],
            },
            'copy': {'title': '远端密度'},
            'destination': 'appearanceAndSound',
            'order': 2,
          },
          {
            'id': 'remote.slider',
            'schemaVersion': 1,
            'type': 'int',
            'default': 10,
            'scope': 'user',
            'control': 'slider',
            'constraints': {'min': 0, 'max': sliderMax, 'step': 5},
            'copy': {'title': '远端数值'},
            'destination': 'appearanceAndSound',
            'order': 3,
          },
          {
            'id': 'remote.stepper',
            'schemaVersion': 1,
            'type': 'int',
            'default': 2,
            'scope': 'user',
            'control': 'stepper',
            'constraints': {'min': 0, 'max': 6, 'step': 1},
            'copy': {'title': '远端步进'},
            'destination': 'appearanceAndSound',
            'order': 4,
          },
          {
            'id': 'remote.info',
            'schemaVersion': 1,
            'type': 'bool',
            'default': true,
            'control': 'info',
            'copy': {'title': '远端信息', 'description': '只读信息'},
            'destination': 'appearanceAndSound',
            'order': 5,
          },
          {
            'id': 'remote.hidden',
            'schemaVersion': 1,
            'type': 'bool',
            'default': true,
            'scope': 'user',
            'control': 'switch',
            'copy': {'title': '隐藏项'},
            'destination': 'appearanceAndSound',
            'order': 6,
            'visibility': {'flag': 'remote.flag', 'equals': false},
          },
        ],
        'flags': {'remote.flag': true},
      };

  Future<void> writeConfig(int sliderMax) async {
    final dir = Directory(
      p.join(store.generationDirectory(ref).path, 'config'),
    );
    await dir.create(recursive: true);
    await File(p.join(dir.path, 'sample.json')).writeAsString(
      jsonEncode(config(sliderMax: sliderMax)),
      flush: true,
    );
  }

  RemoteConfigStore newStore() => RemoteConfigStore(
        updateStore: store,
        prefs: prefs,
      );

  Widget section(RemoteConfigStore remote) => MaterialApp(
        home: Scaffold(
          body: SingleChildScrollView(
            child: RemoteSettingsSection(
              destinationId: 'appearanceAndSound',
              store: remote,
            ),
          ),
        ),
      );

  testWidgets('renders controls, commits switch and slider, hides invisible',
      (tester) async {
    await tester.binding.setSurfaceSize(const Size(800, 1400));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    final remote = newStore();
    await tester.runAsync(() async {
      await writeConfig(50);
      await remote.load();
    });

    await tester.pumpWidget(section(remote));

    expect(find.text(AppStrings.settingsRemoteSectionTitle), findsOneWidget);
    expect(find.text('远端开关'), findsOneWidget);
    expect(find.text('远端密度'), findsOneWidget);
    expect(find.text('远端数值'), findsOneWidget);
    expect(find.text('远端步进'), findsOneWidget);
    expect(find.text('远端信息'), findsOneWidget);
    expect(find.text('隐藏项'), findsNothing);

    await tester.tap(find.byKey(const Key('turna-switch')).first);
    await tester.pumpAndSettle();
    expect(remote.effectiveValue('remote.switch'), isTrue);
    expect(remote.hasExplicitValue('remote.switch'), isTrue);

    await tester.ensureVisible(find.byType(DropdownButton<String>));
    await tester.tap(find.byType(DropdownButton<String>));
    await tester.pumpAndSettle();
    await tester.tap(find.text('compact').last);
    await tester.pumpAndSettle();
    expect(remote.effectiveValue('remote.choice'), 'compact');

    final slider = find.byKey(const Key('turna-slider'));
    expect(slider, findsOneWidget);
    await tester.ensureVisible(slider);
    final center = tester.getCenter(slider);
    final gesture = await tester.startGesture(center);
    await gesture.moveBy(const Offset(60, 0));
    await tester.pump();
    expect(remote.hasExplicitValue('remote.slider'), isFalse);
    await gesture.up();
    await tester.pumpAndSettle();
    expect(remote.hasExplicitValue('remote.slider'), isTrue);
    final sliderValue = remote.effectiveValue('remote.slider');
    expect(sliderValue, isA<int>());
    expect(sliderValue as int, inInclusiveRange(0, 50));
  });

  testWidgets('out-of-range value shows a notice and reset clears it',
      (tester) async {
    final remote = newStore();
    await tester.runAsync(() async {
      await writeConfig(100);
      await remote.load();
      await remote.setUserValue('remote.slider', 80);
      await writeConfig(50);
      await remote.reloadFromDisk();
    });

    await tester.pumpWidget(section(remote));
    expect(find.text(AppStrings.settingsRemoteOutOfRangeNote), findsOneWidget);
    expect(find.text(AppStrings.settingsRemoteReset), findsOneWidget);

    await tester.ensureVisible(find.text(AppStrings.settingsRemoteReset));
    await tester.tap(find.text(AppStrings.settingsRemoteReset));
    await tester.pumpAndSettle();
    expect(remote.hasExplicitValue('remote.slider'), isFalse);
    expect(remote.effectiveValue('remote.slider'), 10);
    expect(find.text(AppStrings.settingsRemoteOutOfRangeNote), findsNothing);
  });

  testWidgets('renders nothing when the destination has no settings',
      (tester) async {
    final remote = newStore();
    await tester.runAsync(() async {
      await writeConfig(50);
      await remote.load();
    });
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: RemoteSettingsSection(
            destinationId: 'about',
            store: remote,
          ),
        ),
      ),
    );
    expect(find.text(AppStrings.settingsRemoteSectionTitle), findsNothing);
  });
}
