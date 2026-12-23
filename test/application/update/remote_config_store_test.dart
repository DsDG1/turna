import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:get_it/get_it.dart';
import 'package:path/path.dart' as p;
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/remote_config.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_store.dart';

import '../../helpers/update_fixtures.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory sandbox;
  late AppPrefs prefs;
  late UpdateStore store;

  const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 5);

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('remote-config-store-');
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

  Directory configDir() => Directory(
        p.join(store.generationDirectory(ref).path, 'config'),
      );

  Future<void> writeRaw(String name, String content) async {
    final dir = configDir();
    await dir.create(recursive: true);
    await File(p.join(dir.path, name)).writeAsString(content, flush: true);
  }

  Future<void> writeJson(String name, Object value) =>
      writeRaw(name, jsonEncode(value));

  RemoteConfigStore newStore({Object? Function(String id)? compiled}) =>
      RemoteConfigStore(
        updateStore: store,
        prefs: prefs,
        compiledValueLookup: compiled,
      );

  Map<String, Object?> limitConfig(int max) => {
        'format': kRemoteConfigFormat,
        'settings': [
          {
            'id': 'remote.limit',
            'schemaVersion': 1,
            'type': 'int',
            'default': 10,
            'scope': 'user',
            'control': 'slider',
            'constraints': {'min': 0, 'max': max, 'step': 5},
            'copy': {'title': '示例数值'},
            'destination': 'advanced',
            'order': 1,
          },
        ],
      };

  Map<String, Object?> modeConfig({
    required String type,
    required Object defaultValue,
    required String control,
    Map<String, Object?>? constraints,
  }) =>
      {
        'format': kRemoteConfigFormat,
        'settings': [
          {
            'id': 'remote.mode',
            'schemaVersion': 1,
            'type': type,
            'default': defaultValue,
            'scope': 'user',
            'control': control,
            'copy': {'title': '模式'},
            'destination': 'advanced',
            'order': 1,
            if (constraints != null) 'constraints': constraints,
          },
        ],
      };

  String storedValuesRaw() => prefs.preferences
      .getString(LocalStateKeys.remoteConfigValues, defaultValue: '')
      .getValue();

  test('loads active config and uses explicit -> remote default precedence',
      () async {
    await writeRaw(
        'sample.json', await loadUpdateFixtureText('config-sample.json'));
    final remote = newStore();
    await remote.load();

    expect(
      remote
          .settingsForDestination('appearanceAndSound')
          .map((setting) => setting.id),
      ['remote.demoGreeting', 'remote.demoChoice'],
    );
    expect(remote.effectiveValue('remote.demoGreeting'), isTrue);
    expect(remote.effectiveValue('remote.demoLimit'), 10);
    expect(remote.flagBool('remote.demoFlag'), isTrue);
    expect(remote.flagInt('remote.demoCount'), 3);

    await remote.setUserValue('remote.demoGreeting', false);
    expect(remote.effectiveValue('remote.demoGreeting'), isFalse);
    expect(remote.hasExplicitValue('remote.demoGreeting'), isTrue);
    expect(storedValuesRaw(), contains('turna-remote-config-values/1'));

    await expectLater(
      remote.setUserValue('remote.demoGreeting', 'nope'),
      throwsA(isA<RemoteConfigException>()),
    );
    await expectLater(
      remote.setUserValue('remote.unknown', true),
      throwsA(isA<RemoteConfigException>()),
    );
    expect(remote.effectiveValue('remote.demoGreeting'), isFalse);

    await remote.clearUserValue('remote.demoGreeting');
    expect(remote.effectiveValue('remote.demoGreeting'), isTrue);
    expect(remote.hasExplicitValue('remote.demoGreeting'), isFalse);
    expect(storedValuesRaw(), isEmpty);
  });

  test('visibility follows flags and invalid sections are skipped', () async {
    await writeRaw(
        '10.json', await loadUpdateFixtureText('config-sample.json'));
    await writeRaw(
      '15.json',
      '{"format":"turna-config/1","settings":"bad"}',
    );
    await writeJson('20.json', {
      'format': kRemoteConfigFormat,
      'flags': {'remote.demoFlag': false},
    });

    final remote = newStore();
    await remote.load();
    expect(
      remote
          .visibleSettingsForDestination('appearanceAndSound')
          .map((setting) => setting.id),
      ['remote.demoGreeting'],
    );
    expect(remote.effectiveValue('remote.demoChoice'), 'normal');

    await writeJson('20.json', {
      'format': kRemoteConfigFormat,
      'flags': {'remote.demoFlag': true},
    });
    await remote.reloadFromDisk();
    expect(
      remote
          .visibleSettingsForDestination('appearanceAndSound')
          .map((setting) => setting.id),
      contains('remote.demoChoice'),
    );
  });

  test('explicit values falling outside tightened constraints are retained',
      () async {
    await writeJson('sample.json', limitConfig(100));
    final remote = newStore();
    await remote.load();
    await remote.setUserValue('remote.limit', 80);
    expect(remote.effectiveValue('remote.limit'), 80);

    await writeJson('sample.json', limitConfig(50));
    await remote.reloadFromDisk();
    expect(remote.effectiveValue('remote.limit'), 80);
    expect(remote.isOutOfConstraints('remote.limit'), isTrue);
    await expectLater(
      remote.setUserValue('remote.limit', 80),
      throwsA(isA<RemoteConfigException>()),
    );

    await remote.clearUserValue('remote.limit');
    expect(remote.effectiveValue('remote.limit'), 10);
    expect(remote.isOutOfConstraints('remote.limit'), isFalse);
  });

  test('dormant values survive removal and type changes are ignored', () async {
    await writeJson(
      'sample.json',
      modeConfig(
        type: 'int',
        defaultValue: 1,
        control: 'stepper',
        constraints: {'min': 0, 'max': 10},
      ),
    );
    final remote = newStore();
    await remote.load();
    await remote.setUserValue('remote.mode', 3);
    expect(remote.effectiveValue('remote.mode'), 3);

    await writeJson(
      'sample.json',
      modeConfig(type: 'bool', defaultValue: false, control: 'switch'),
    );
    await remote.reloadFromDisk();
    expect(remote.snapshot.definition('remote.mode'), isNull);
    expect(remote.rejectedDefinitions, greaterThanOrEqualTo(1));
    expect(storedValuesRaw(), contains('remote.mode'));

    await writeJson('sample.json', {
      'format': kRemoteConfigFormat,
      'settings': [],
    });
    await remote.reloadFromDisk();
    expect(remote.snapshot.definition('remote.mode'), isNull);
    expect(storedValuesRaw(), contains('remote.mode'));

    await writeJson(
      'sample.json',
      modeConfig(
        type: 'int',
        defaultValue: 1,
        control: 'stepper',
        constraints: {'min': 0, 'max': 10},
      ),
    );
    await remote.reloadFromDisk();
    expect(remote.snapshot.definition('remote.mode'), isNotNull);
    expect(remote.explicitValue('remote.mode'), 3);
    expect(remote.effectiveValue('remote.mode'), 3);
  });

  test('corrupt or mismatched stored values are ignored safely', () async {
    await writeRaw(
        'sample.json', await loadUpdateFixtureText('config-sample.json'));
    await prefs.setString(LocalStateKeys.remoteConfigValues, 'not-json');
    final remote = newStore();
    await remote.load();
    expect(remote.effectiveValue('remote.demoGreeting'), isTrue);
    expect(remote.hasExplicitValue('remote.demoGreeting'), isFalse);

    await prefs.setString(
      LocalStateKeys.remoteConfigValues,
      jsonEncode({
        'format': kRemoteConfigValuesFormat,
        'values': {
          'remote.demoGreeting': {'type': 'choice', 'value': 'wrong-schema'},
        },
      }),
    );
    await remote.reloadFromDisk();
    expect(remote.hasExplicitValue('remote.demoGreeting'), isFalse);
    expect(remote.effectiveValue('remote.demoGreeting'), isTrue);
    expect(storedValuesRaw(), contains('wrong-schema'));

    await remote.setUserValue('remote.demoGreeting', false);
    expect(remote.effectiveValue('remote.demoGreeting'), isFalse);
  });

  test('compiled values take precedence and drive visibility conditions',
      () async {
    await writeJson('sample.json', {
      'format': kRemoteConfigFormat,
      'settings': [
        {
          'id': LocalStateKeys.soundEffects,
          'schemaVersion': 1,
          'type': 'bool',
          'default': true,
          'scope': 'user',
          'control': 'switch',
          'copy': {'title': '声音'},
          'destination': 'appearanceAndSound',
          'order': 1,
        },
        {
          'id': 'remote.child',
          'schemaVersion': 1,
          'type': 'bool',
          'default': false,
          'scope': 'user',
          'control': 'switch',
          'copy': {'title': '子项'},
          'destination': 'appearanceAndSound',
          'order': 2,
          'visibility': {
            'setting': LocalStateKeys.soundEffects,
            'equals': false,
          },
        },
      ],
    });

    final remote = newStore(
      compiled: (id) => id == LocalStateKeys.soundEffects ? false : null,
    );
    await remote.load();
    expect(remote.isCompiledSetting(LocalStateKeys.soundEffects), isTrue);
    expect(remote.isCompiledSetting('remote.child'), isFalse);
    expect(remote.remoteDefault(LocalStateKeys.soundEffects), isTrue);
    expect(remote.effectiveValue(LocalStateKeys.soundEffects), isFalse);
    expect(
      remote.isVisible(remote.snapshot.definition('remote.child')!),
      isTrue,
    );
    expect(remote.effectiveValue('remote.child'), isFalse);
  });

  test('compiled setting defaults yield to remote defaults until set locally',
      () async {
    await writeJson('sample.json', {
      'format': kRemoteConfigFormat,
      'settings': [
        {
          'id': LocalStateKeys.soundEffects,
          'schemaVersion': 1,
          'type': 'bool',
          'default': false,
          'scope': 'user',
          'control': 'switch',
          'copy': {'title': '声音'},
          'destination': 'appearanceAndSound',
          'order': 1,
        },
        {
          'id': LocalStateKeys.dailyReminderHour,
          'schemaVersion': 1,
          'type': 'int',
          'default': 8,
          'scope': 'user',
          'control': 'stepper',
          'constraints': {'min': 0, 'max': 23, 'step': 1},
          'copy': {'title': '提醒'},
          'destination': 'learning',
          'order': 1,
        },
      ],
    });
    final remote = newStore();
    await remote.load();
    await GetIt.I.reset();
    GetIt.I.registerSingleton<RemoteConfigStore>(remote);
    addTearDown(GetIt.I.reset);

    final settings = SettingsProvider(prefs);
    expect(settings.soundEffectsEnabled, isFalse);
    expect(settings.dailyReminderHour, 8);

    await settings.setSoundEffects(true);
    expect(settings.soundEffectsEnabled, isTrue);

    final reloaded = SettingsProvider(prefs);
    expect(reloaded.soundEffectsEnabled, isTrue);
    expect(reloaded.dailyReminderHour, 8);
  });
}
