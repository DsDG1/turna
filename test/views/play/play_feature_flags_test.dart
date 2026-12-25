import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';
import 'package:turna/application/accessibility_provider.dart';
import 'package:turna/application/ai/engine/ai_engine_config_holder.dart';
import 'package:turna/application/anki_official/engine/official_anki_home_due_sync.dart';
import 'package:turna/application/anki_official/engine/official_formal_due_repository.dart';
import 'package:turna/application/course_provider.dart';
import 'package:turna/application/game_provider.dart';
import 'package:turna/application/grammar_review_provider.dart';
import 'package:turna/application/lesson_link_store.dart';
import 'package:turna/application/mistake_provider.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/srs_provider.dart';
import 'package:turna/application/update/feature_flags.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/views/play/play_hub_page.dart';

import '../../helpers/in_memory_course_db.dart';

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

class _FixedDueSrsProvider extends SrsProvider {
  _FixedDueSrsProvider(super.appPrefs, super.linkStore, super.srsDao, this.due);

  final int due;

  @override
  int get dueCount => due;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory sandbox;
  late AppPrefs prefs;
  late UpdateStore updateStore;
  final createdFlags = <FeatureFlags>[];

  setUp(() async {
    sandbox = await Directory.systemTemp.createTemp('play-feature-flags-');
    SharedPreferences.setMockInitialValues(<String, Object>{});
    debugObtainSharedPreferencesInstance = SharedPreferences.getInstance();
    debugResetStreamingSharedPreferencesInstance();
    prefs = AppPrefs(await StreamingSharedPreferences.instance);
    updateStore = UpdateStore(
      root: Directory(p.join(sandbox.path, 'turna_updates')),
      contentUpdatesRoot: Directory(p.join(sandbox.path, 'content_updates')),
    );
    OfficialFormalDueRepository.instance.resetForTest();
    OfficialAnkiHomeDueSync.debugRefreshOverride = () async {};
    PlayHubPage.resetDueRefreshTtlForTest();
  });

  tearDown(() async {
    OfficialAnkiHomeDueSync.debugRefreshOverride = null;
    OfficialFormalDueRepository.instance.resetForTest();
    for (final f in createdFlags) {
      f.dispose();
    }
    createdFlags.clear();
    if (await sandbox.exists()) await sandbox.delete(recursive: true);
  });

  FeatureFlags makeFlags(_FakeRemoteConfigStore store) {
    final flags = FeatureFlags(store: store);
    createdFlags.add(flags);
    return flags;
  }

  Future<void> pumpHub(
    WidgetTester tester, {
    FeatureFlags? flags,
    int srsDue = 0,
  }) async {
    await tester.binding.setSurfaceSize(const Size(400, 1600));
    addTearDown(() => tester.binding.setSurfaceSize(null));

    final hub = MultiProvider(
      providers: [
        ChangeNotifierProvider<CourseProvider>(
          create: (_) => CourseProvider(prefs),
        ),
        ChangeNotifierProvider<MistakeProvider>(
          create: (_) => MistakeProvider(prefs),
        ),
        ChangeNotifierProvider<SrsProvider>(
          create: (_) => _FixedDueSrsProvider(
            prefs,
            LessonLinkStore(prefs),
            emptySrsStateDao(),
            srsDue,
          ),
        ),
        ChangeNotifierProvider<GrammarReviewProvider>(
          create: (_) => GrammarReviewProvider(
            prefs,
            LessonLinkStore(prefs),
            emptySrsStateDao(),
          ),
        ),
        ChangeNotifierProvider<GameProvider>(
          create: (_) => GameProvider.forTesting(prefs),
        ),
        ChangeNotifierProvider<AiEngineConfigHolder>(
          create: (_) => AiEngineConfigHolder(),
        ),
        ChangeNotifierProvider<AccessibilityProvider>(
          create: (_) => AccessibilityProvider(prefs),
        ),
        ChangeNotifierProvider<SettingsProvider>(
          create: (_) => SettingsProvider(prefs),
        ),
        if (flags != null)
          ChangeNotifierProvider<FeatureFlags>.value(value: flags),
      ],
      child: const Scaffold(body: PlayHubPage()),
    );

    await tester.pumpWidget(MaterialApp(home: hub));
    await tester.pumpAndSettle();
  }

  testWidgets(
      'PlayHubPage preserves all current entries and 10s estimate when '
      'FeatureFlags provider is absent', (tester) async {
    await pumpHub(tester, srsDue: 60);

    expect(find.text(AppStrings.playSmartPracticeTitle), findsOneWidget);
    expect(find.text(AppStrings.playDailyTitle), findsOneWidget);
    expect(find.text('·'), findsNWidgets(3));
    expect(
      find.text(AppStrings.playTodayEstimateMinutes(10)),
      findsOneWidget,
    );
  });

  testWidgets('FeatureFlags defaults keep every entry enabled and 10s per item',
      (tester) async {
    final store = _FakeRemoteConfigStore(
      updateStore: updateStore,
      prefs: prefs,
    );
    final flags = makeFlags(store);
    expect(flags.homeBannerEnabled, isTrue);
    expect(flags.aiPracticeEnabled, isTrue);
    expect(flags.dailyChallengeEnabled, isTrue);
    expect(flags.secondsPerItem, 10);

    await pumpHub(tester, flags: flags, srsDue: 60);

    expect(find.text(AppStrings.playSmartPracticeTitle), findsOneWidget);
    expect(find.text(AppStrings.playDailyTitle), findsOneWidget);
    expect(find.text('·'), findsNWidgets(3));
    expect(
      find.text(AppStrings.playTodayEstimateMinutes(10)),
      findsOneWidget,
    );

    // Flipping home.banner.enabled must not affect play entries.
    store.values[FeatureFlags.homeBannerFlagId] = false;
    store.emitChange();
    await tester.pump();
    expect(find.text(AppStrings.playSmartPracticeTitle), findsOneWidget);
    expect(find.text(AppStrings.playDailyTitle), findsOneWidget);
  });

  testWidgets(
      'play.aiPractice.enabled and play.dailyChallenge.enabled hide entries '
      'without orphan separators and re-enable reactively', (tester) async {
    final store = _FakeRemoteConfigStore(
      updateStore: updateStore,
      prefs: prefs,
    );
    final flags = makeFlags(store);
    await pumpHub(tester, flags: flags);

    expect(find.text(AppStrings.playSmartPracticeTitle), findsOneWidget);
    expect(find.text(AppStrings.playDailyTitle), findsOneWidget);
    expect(find.text('·'), findsNWidgets(3));

    store.values[FeatureFlags.aiPracticeFlagId] = false;
    store.emitChange();
    await tester.pump();
    expect(find.text(AppStrings.playSmartPracticeTitle), findsNothing);
    // Daily challenge and other queues remain intact.
    expect(find.text(AppStrings.playDailyTitle), findsOneWidget);
    expect(find.text(AppStrings.playMistakeReviewTitle), findsOneWidget);

    store.values[FeatureFlags.dailyChallengeFlagId] = false;
    store.emitChange();
    await tester.pump();
    expect(find.text(AppStrings.playDailyTitle), findsNothing);
    // Remaining 3 tool links -> 2 separator dots, no leading/orphan dot.
    expect(find.text('·'), findsNWidgets(2));
    expect(find.text(AppStrings.playWeakWordsTitle), findsOneWidget);
    expect(find.text(AppStrings.playDictionaryTitle), findsOneWidget);
    expect(find.text(AppStrings.playReviewProgressTitle), findsOneWidget);
    expect(tester.takeException(), isNull);

    store.values[FeatureFlags.aiPracticeFlagId] = true;
    store.values[FeatureFlags.dailyChallengeFlagId] = true;
    store.emitChange();
    await tester.pump();
    expect(find.text(AppStrings.playSmartPracticeTitle), findsOneWidget);
    expect(find.text(AppStrings.playDailyTitle), findsOneWidget);
    expect(find.text('·'), findsNWidgets(3));
  });

  testWidgets(
      'learning.secondsPerItem drives today review time estimate via provider '
      'watch', (tester) async {
    final store = _FakeRemoteConfigStore(
      updateStore: updateStore,
      prefs: prefs,
    );
    final flags = makeFlags(store);
    await pumpHub(tester, flags: flags, srsDue: 60);

    // 60 items * 10s = 10 minutes by default.
    expect(
      find.text(AppStrings.playTodayEstimateMinutes(10)),
      findsOneWidget,
    );

    store.values[FeatureFlags.secondsPerItemFlagId] = 30;
    store.emitChange();
    await tester.pump();
    expect(
      find.text(AppStrings.playTodayEstimateMinutes(30)),
      findsOneWidget,
    );
    expect(
      find.text(AppStrings.playTodayEstimateMinutes(10)),
      findsNothing,
    );

    // Clamped upper bound (99 -> 60s) still flows through the view hook.
    store.values[FeatureFlags.secondsPerItemFlagId] = 99;
    store.emitChange();
    await tester.pump();
    expect(flags.secondsPerItem, 60);
    expect(
      find.text(AppStrings.playTodayEstimateMinutes(60)),
      findsOneWidget,
    );
    expect(tester.takeException(), isNull);
  });
}
