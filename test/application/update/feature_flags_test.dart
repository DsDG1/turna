import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/application/update/feature_flags.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/domain/update/release_channel.dart';
import 'package:turna/domain/update/remote_config.dart';
import 'package:turna/domain/update/update_status.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_store.dart';

class _FakeRemoteConfigStore extends RemoteConfigStore {
  _FakeRemoteConfigStore({
    required super.updateStore,
    required super.prefs,
  });

  final Map<String, Object?> values = <String, Object?>{};

  @override
  bool flagBool(String id, {bool fallback = false}) {
    final v = values[id];
    return v is bool ? v : fallback;
  }

  @override
  int? flagInt(String id) {
    final v = values[id];
    return v is int ? v : null;
  }

  @override
  double? flagDouble(String id) {
    final v = values[id];
    return v is num ? v.toDouble() : null;
  }

  void emitChange() => notifyListeners();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const ref = UpdateReleaseRef(channel: ReleaseChannel.dev, releaseId: 5);

  late Directory sandbox;
  late AppPrefs prefs;
  late UpdateStore updateStore;

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('feature-flags-test-');
    SharedPreferences.setMockInitialValues(<String, Object>{});
    debugObtainSharedPreferencesInstance = SharedPreferences.getInstance();
    debugResetStreamingSharedPreferencesInstance();
    prefs = AppPrefs(await StreamingSharedPreferences.instance);
    updateStore = UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );
    await updateStore.saveState(const UpdateState(active: ref));
  });

  tearDown(() async {
    if (await sandbox.exists()) {
      await sandbox.delete(recursive: true);
    }
  });

  Directory configDir() =>
      Directory(p.join(updateStore.generationDirectory(ref).path, 'config'));

  Future<void> writeFlags(Map<String, Object?> flags) async {
    final dir = configDir();
    await dir.create(recursive: true);
    await File(p.join(dir.path, 'flags.json')).writeAsString(
      jsonEncode(<String, Object?>{
        'format': kRemoteConfigFormat,
        'flags': flags,
      }),
      flush: true,
    );
  }

  test('defaults preserve current behavior when flags are absent', () async {
    final store = RemoteConfigStore(updateStore: updateStore, prefs: prefs);
    await store.load();
    final flags = FeatureFlags(store: store);
    addTearDown(flags.dispose);

    expect(flags.homeBannerEnabled, isTrue);
    expect(flags.aiPracticeEnabled, isTrue);
    expect(flags.dailyChallengeEnabled, isTrue);
    expect(flags.secondsPerItem, 10);

    final customDefault = FeatureFlags(store: store, defaultSecondsPerItem: 14);
    addTearDown(customDefault.dispose);
    expect(customDefault.secondsPerItem, 14);
  });

  test('reads the four agreed flag ids from real RemoteConfigStore on disk',
      () async {
    await writeFlags(<String, Object?>{
      'home.banner.enabled': false,
      'play.aiPractice.enabled': false,
      'play.dailyChallenge.enabled': false,
      'learning.secondsPerItem': 25,
    });
    final store = RemoteConfigStore(updateStore: updateStore, prefs: prefs);
    await store.load();
    final flags = FeatureFlags(store: store);
    addTearDown(flags.dispose);

    expect(flags.homeBannerEnabled, isFalse);
    expect(flags.aiPracticeEnabled, isFalse);
    expect(flags.dailyChallengeEnabled, isFalse);
    expect(flags.secondsPerItem, 25);

    var notifications = 0;
    flags.addListener(() => notifications++);
    await writeFlags(<String, Object?>{
      'home.banner.enabled': true,
      'play.aiPractice.enabled': true,
      'play.dailyChallenge.enabled': true,
      'learning.secondsPerItem': 40,
    });
    await store.reloadFromDisk();

    expect(notifications, 1);
    expect(flags.homeBannerEnabled, isTrue);
    expect(flags.aiPracticeEnabled, isTrue);
    expect(flags.dailyChallengeEnabled, isTrue);
    expect(flags.secondsPerItem, 40);
  });

  test('secondsPerItem clamps to 5..60 and uses default for non-int values',
      () async {
    final store =
        _FakeRemoteConfigStore(updateStore: updateStore, prefs: prefs);
    final flags = FeatureFlags(store: store, defaultSecondsPerItem: 12);
    addTearDown(flags.dispose);

    store.values['learning.secondsPerItem'] = 1;
    expect(flags.secondsPerItem, 5);
    store.values['learning.secondsPerItem'] = -5;
    expect(flags.secondsPerItem, 5);
    store.values['learning.secondsPerItem'] = 5;
    expect(flags.secondsPerItem, 5);
    store.values['learning.secondsPerItem'] = 60;
    expect(flags.secondsPerItem, 60);
    store.values['learning.secondsPerItem'] = 99;
    expect(flags.secondsPerItem, 60);
    store.values['learning.secondsPerItem'] = 'not-int';
    expect(flags.secondsPerItem, 12);
    store.values.remove('learning.secondsPerItem');
    expect(flags.secondsPerItem, 12);
  });

  test('forwards RemoteConfigStore notifications and stops after dispose',
      () async {
    final store =
        _FakeRemoteConfigStore(updateStore: updateStore, prefs: prefs);
    final flags = FeatureFlags(store: store);
    var calls = 0;
    flags.addListener(() => calls++);

    store.values['play.aiPractice.enabled'] = false;
    store.emitChange();
    expect(calls, 1);
    expect(flags.aiPracticeEnabled, isFalse);

    flags.dispose();
    expect(() => store.emitChange(), returnsNormally);
    expect(calls, 1);
  });

  test('generic flagBool/flagInt conveniences delegate to store', () async {
    final store =
        _FakeRemoteConfigStore(updateStore: updateStore, prefs: prefs);
    store.values['custom.bool'] = true;
    store.values['custom.int'] = 7;
    final flags = FeatureFlags(store: store);
    addTearDown(flags.dispose);

    expect(flags.flagBool('custom.bool'), isTrue);
    expect(flags.flagBool('missing.bool', fallback: true), isTrue);
    expect(flags.flagBool('custom.int'), isFalse);
    expect(flags.flagInt('custom.int'), 7);
    expect(flags.flagInt('missing.int'), isNull);
  });
}
