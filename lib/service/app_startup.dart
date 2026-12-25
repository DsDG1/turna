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
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/update/foreground_update_coordinator.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/core/ohos_target.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/course/course_scope.dart';
import 'package:turna/firebase_options.dart';
import 'package:turna/service/local_reminder_service.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/tts_availability_checker.dart';

bool _startupRunning = false;
bool _updateStartupNotified = false;

Future<void> _notifyUpdateStartupReady() async {
  if (_updateStartupNotified) return;
  _updateStartupNotified = true;
  if (getIt.isRegistered<UpdateController>()) {
    try {
      await getIt<UpdateController>().onStartupReady();
    } catch (error, stackTrace) {
      logger.w(
        'Update startup hook failed',
        error: error,
        stackTrace: stackTrace,
      );
    }
  }
  if (getIt.isRegistered<ForegroundUpdateCoordinator>()) {
    try {
      getIt<ForegroundUpdateCoordinator>().onStartupReady();
    } catch (error, stackTrace) {
      logger.w(
        'Foreground update startup hook failed',
        error: error,
        stackTrace: stackTrace,
      );
    }
  }
}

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

/// Pre-first-frame fast boot for already-seeded installs.
///
/// Reads only the active course's section shells and first section's L1 tree
/// directly from the already-open SQLite DB so [HomeRoute] passes
/// [CourseReadyGuard] on frame 1 with no [SplashPage] and no course-validation
/// spinner. Returns `false` on a fresh/empty DB (or any error), letting the
/// router redirect to [SplashRoute] for first-time seeding.
Future<bool> tryFastBootCourse() async {
  try {
    if (!getIt.isRegistered<CourseProvider>() ||
        !getIt.isRegistered<GameProvider>() ||
        !getIt.isRegistered<AppPrefs>()) {
      return false;
    }
    final persistedScope = CourseScopeCodec.decode(
      getIt<AppPrefs>().courseScope.getValue(),
    );
    await Future.wait([
      getIt<GameProvider>().ensureUserGameFields(),
      if (persistedScope is OfficialAnkiCourseScope)
        OfficialAnkiCompositionRoot.initializeReadOnlyLocator(
          supportDir: cachedAppSupportDir,
        ),
    ]);
    final loaded = await getIt<CourseProvider>().tryFastLoadFromDb();
    if (loaded) {
      turnaStartupProgress.update(TurnaStartupPhase.ready);
    }
    return loaded;
  } catch (e, st) {
    logger.w(
      'Fast pre-frame course boot skipped; falling back to splash startup',
      error: e,
      stackTrace: st,
    );
    return false;
  }
}

/// Finishes seeding and hydration after the first frame paints.
///
/// On a normal already-seeded launch where [tryFastBootCourse] already
/// populated [CourseProvider], [HomePage] is already visible: this method runs
/// all secondary hydration (vocabulary, SRS, AI credentials, full catalog,
/// background seed/version check) off the UI critical path without ever
/// flashing a loading spinner.
///
/// On a fresh install (or [retrySeed]), it runs initial DB seeding, loads the
/// course tree immediately without waiting on Keystore/vocab/SRS, and then
/// kicks off secondary hydration in the background.
Future<void> continueTurnaStartup({bool retrySeed = false}) async {
  if (_startupRunning) return;
  _startupRunning = true;
  final alreadyLoaded = !retrySeed &&
      getIt.isRegistered<CourseProvider>() &&
      getIt<CourseProvider>().isLoaded;

  if (alreadyLoaded) {
    try {
      await _hydrateInBackgroundAfterFastBoot();
    } catch (e, st) {
      logger.w(
        'Background startup hydration encountered an error',
        error: e,
        stackTrace: st,
      );
    } finally {
      _startupRunning = false;
    }
    unawaited(_notifyUpdateStartupReady());
    return;
  }

  turnaStartupProgress.update(TurnaStartupPhase.seeding);
  try {
    if (retrySeed) {
      if (getIt.isRegistered<CourseProvider>()) {
        getIt<CourseProvider>().clearBootFailure();
      }
      retryCourseDatabaseReady();
    }
    await ensureCourseDatabaseReady();
    await _hydrateCriticalForFirstLaunch();
    if (getIt.isRegistered<CourseProvider>()) {
      getIt<CourseProvider>().clearBootFailure();
    }
    turnaStartupProgress.update(TurnaStartupPhase.ready);
    _scheduleBackgroundHydration();
    await _runDeferredStartupTasks();
    unawaited(_notifyUpdateStartupReady());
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

/// Minimal critical path after first-time seeding so [SplashPage] exits to
/// [HomePage] immediately without waiting on Keystore probes or full
/// vocabulary/SRS hydration.
Future<void> _hydrateCriticalForFirstLaunch() async {
  await Future.wait([
    getIt<GameProvider>().ensureUserGameFields(),
    OfficialAnkiCompositionRoot.initializeReadOnlyLocator(
      supportDir: cachedAppSupportDir,
    ),
  ]);
  await getIt<CourseProvider>().load(deferPracticeSync: true);
}

/// Post-frame background work after [tryFastBootCourse] already opened
/// [HomePage]. Runs catalog/practice hydration, AI credential load, and the
/// read-only asset version check concurrently without blocking the UI.
Future<void> _hydrateInBackgroundAfterFastBoot() async {
  // Kick off practice/catalog hydration, AI config, and deferred tasks right
  // away so the user never waits on them.
  unawaited(() async {
    try {
      await OfficialAnkiCompositionRoot.initializeReadOnlyLocator(
        supportDir: cachedAppSupportDir,
      );
    } catch (e) {
      logger.d('[OfficialAnki] read-only locator init skipped: $e');
    }
    try {
      await getIt<CourseProvider>().completeBackgroundHydration();
    } catch (e, st) {
      logger.w(
        'CourseProvider background hydration failed',
        error: e,
        stackTrace: st,
      );
    }
  }());

  unawaited(() async {
    try {
      await getIt<AiEngineConfigHolder>().loadPersisted();
    } catch (e) {
      logger.d('[AI] credential load skipped on startup: $e');
    }
  }());

  unawaited(() async {
    try {
      await ensureCourseDatabaseReady();
      if (lastCourseSeedWrote && getIt.isRegistered<CourseProvider>()) {
        await getIt<CourseProvider>().handleBackgroundReseed();
      }
    } catch (e, st) {
      logger.w(
        'Background course version check/reseed failed',
        error: e,
        stackTrace: st,
      );
    }
  }());

  await _runDeferredStartupTasks();
}

void _scheduleBackgroundHydration() {
  unawaited(() async {
    try {
      await getIt<CourseProvider>().completeBackgroundHydration();
    } catch (e, st) {
      logger.w(
        'CourseProvider post-seed hydration failed',
        error: e,
        stackTrace: st,
      );
    }
  }());

  unawaited(() async {
    try {
      await getIt<AiEngineConfigHolder>().loadPersisted();
    } catch (e) {
      logger.d('[AI] credential load skipped on startup: $e');
    }
  }());
}

Future<void> _runDeferredStartupTasks() async {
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
    // shows. configureSystemEngine is documented as safe under concurrent
    // callers and swallows its own failures; applyFromSettings is best-effort
    // by contract.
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

  // Firebase is registered for Android (turna-d0d5e) only and deferred past
  // the first frame so startup painting never blocks on native Firebase init.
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
}
