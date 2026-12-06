// Dart imports:
import 'dart:async';

// Flutter imports:
import 'package:flutter/foundation.dart';

// Package imports:
import 'package:firebase_core/firebase_core.dart';

// Project imports:
import 'package:turna/application/achievements/achievement_service.dart';
import 'package:turna/application/ai/engine/ai_engine_config_holder.dart';
import 'package:turna/application/ai/practice/ai_practice_job_queue.dart';
import 'package:turna/application/anki_official/lifecycle/official_anki_startup_recovery.dart';
import 'package:turna/application/anki_official/official_anki_composition.dart';
import 'package:turna/application/course_provider.dart';
import 'package:turna/application/game_provider.dart';
import 'package:turna/application/grammar_review_provider.dart';
import 'package:turna/application/language_registry.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/srs_provider.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/core/ohos_target.dart';
import 'package:turna/courses/languages/language_content_store.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/course/course_scope.dart';
import 'package:turna/firebase_options.dart';
import 'package:turna/service/local_reminder_service.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/tts_availability_checker.dart';

bool _startupRunning = false;

/// Splash copy for the post-frame seed. Database open/migrate stays before
/// [runApp] so a failed migrate can swap the handle before anything reads it.
enum TurnaStartupPhase { pending, seeding, validating, ready, failed }

class TurnaStartupProgress extends ChangeNotifier {
  TurnaStartupPhase phase = TurnaStartupPhase.pending;

  void update(TurnaStartupPhase next) {
    if (phase == next) return;
    phase = next;
    notifyListeners();
  }
}

final TurnaStartupProgress turnaStartupProgress = TurnaStartupProgress();

/// Finishes seeding and the first course load after the splash can paint.
///
/// [retrySeed] replaces a failed seed gate so a splash retry is not stuck
/// on the same future. Later steps ([CourseProvider.load]) stay idempotent.
Future<void> continueTurnaStartup({bool retrySeed = false}) async {
  if (_startupRunning) return;
  _startupRunning = true;
  turnaStartupProgress.update(TurnaStartupPhase.seeding);
  try {
    if (retrySeed) {
      if (getIt.isRegistered<CourseProvider>()) {
        getIt<CourseProvider>().clearBootFailure();
      }
      retryCourseDatabaseReady();
    }
    await ensureCourseDatabaseReady();
    turnaStartupProgress.update(TurnaStartupPhase.validating);
    await _hydrateAfterSeed();
    if (getIt.isRegistered<CourseProvider>()) {
      getIt<CourseProvider>().clearBootFailure();
    }
    turnaStartupProgress.update(TurnaStartupPhase.ready);
    // Firebase is registered for Android (turna-d0d5e) only and deferred past
    // the first frame so splash painting never blocks on native Firebase init.
    if (!isHarmonyOsTarget &&
        !kIsWeb &&
        defaultTargetPlatform == TargetPlatform.android) {
      try {
        await Firebase.initializeApp(
          options: DefaultFirebaseOptions.currentPlatform,
        );
      } catch (e, st) {
        logger.w(
          'Firebase initialization failed; continuing startup',
          error: e,
          stackTrace: st,
        );
      }
    }
  } catch (e, st) {
    logger.e(
      'Startup continuation failed; splash stays until retry',
      error: e,
      stackTrace: st,
    );
    turnaStartupProgress.update(TurnaStartupPhase.failed);
    if (getIt.isRegistered<CourseProvider>()) {
      getIt<CourseProvider>().reportBootFailure();
    }
  } finally {
    _startupRunning = false;
  }
}

Future<void> _hydrateAfterSeed() async {
  final persistedScope = CourseScopeCodec.decode(
    getIt<AppPrefs>().courseScope.getValue(),
  );
  final preheatLanguage =
      persistedScope is BuiltinCourseScope ? persistedScope.languageCode : null;
  final srsLanguage = preheatLanguage ?? LanguageRegistry.instance.defaultCode;

  // Run all independent hydration work concurrently instead of a 9-step serial
  // waterfall on the splash screen critical path:
  // - AI config (secure storage read)
  // - GameProvider prefs initialization (splash gate)
  // - Single LanguageContentStore.activate (replaces 3× vocab/grammar/expr
  //   loads that each repopulated the global maps)
  // - SRS & grammar queue language hydration
  // - Official Anki read-only catalog locator
  await Future.wait([
    getIt<AiEngineConfigHolder>().loadPersisted(),
    getIt<GameProvider>().ensureUserGameFields(),
    LanguageContentStore.activate(srsLanguage),
    getIt<SrsProvider>().setLanguageFilter(srsLanguage),
    getIt<GrammarReviewProvider>().setLanguageFilter(srsLanguage),
    OfficialAnkiCompositionRoot.initializeReadOnlyLocator(),
  ]);

  await getIt<CourseProvider>().load();

  // AI practice library: rewrite jobs whose process died as interrupted, apply
  // the retention policy, and hydrate the in-memory list. Deferred off the
  // startup critical path — the hub also retries `ensureLoaded()` on open.
  // Builds without the AI module (ADR 0056) skip the restore entirely: the
  // engine refuses to dispatch, so a resumed job would only surface as failed.
  if (!isDegraded(OhosDegradation.aiGeneration)) {
    unawaited(() async {
      try {
        await getIt<AiPracticeJobQueue>().restoreOnStartup();
      } catch (e) {
        logger.d('[AiPractice] startup restore skipped: $e');
      }
    }());
  }

  unawaited(() async {
    try {
      await getIt<AchievementService>().initialize();
    } catch (e) {
      logger.d('[Achievements] startup initialize skipped: $e');
    }
  }());

  unawaited(() async {
    try {
      await const OfficialAnkiStartupRecovery().run();
    } catch (e) {
      logger.d('[OfficialAnki] startup recovery skipped: $e');
    }
  }());

  if (!kIsWeb) {
    // Both of these cross a platform channel (TTS engine selection, local
    // notification rescheduling) and neither can change what the first frame
    // shows. They used to be awaited here, so `ready` — and therefore the
    // splash gate — waited on two channel round-trips that the user can never
    // observe. configureSystemEngine is documented as safe under concurrent
    // callers and swallows its own failures; applyFromSettings is best-effort
    // by contract. Deferring them keeps startup failure semantics unchanged
    // (neither can fail startup now, and neither could meaningfully before).
    unawaited(() async {
      try {
        await getIt<TtsAvailabilityChecker>().configureSystemEngine();
      } catch (e) {
        logger.d('[TTS] system engine configure skipped on startup: $e');
      }
      try {
        final settings = getIt<SettingsProvider>();
        await getIt<LocalReminderService>().applyFromSettings(
          enabled: settings.dailyReminderEnabled,
          time: settings.dailyReminderTime,
        );
      } catch (e) {
        logger.d('[Reminder] applyFromSettings skipped on startup: $e');
      }
    }());
  }
}
