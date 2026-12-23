// Flutter imports:
import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';

// Package imports:
import 'package:drift/native.dart';
import 'package:flutter_tts/flutter_tts.dart';
import 'package:http/http.dart' as http;
import 'package:package_info_plus/package_info_plus.dart';
import 'package:path/path.dart' as p;
import 'package:path_provider/path_provider.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';

// Project imports:
import 'package:turna/application/anki_official/storage/official_anki_database.dart';
import 'package:turna/application/anki_official/storage/official_anki_sqlite.dart';
import 'package:turna/application/restore_normalization_service.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/update/code_patch_coordinator.dart';
import 'package:turna/application/update/feature_flags.dart';
import 'package:turna/application/update/feature_runtime.dart';
import 'package:turna/application/update/foreground_update_coordinator.dart';
import 'package:turna/application/update/native_update_service.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/domain/repositories/i_credential_store.dart';
import 'package:turna/domain/update/capabilities.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/core/verbose.dart';
import 'package:turna/application/anki_official/introduction/card_introduction_store.dart';
import 'package:turna/application/language_registry.dart';
import 'package:turna/data/anki_unification_dao.dart';
import 'package:turna/data/course_database.dart';
import 'package:turna/data/course_database_seeder.dart';
import 'package:turna/data/course_db_backup.dart';
import 'package:turna/data/mistake_repository.dart';
import 'package:turna/domain/repositories/i_anki_unification_store.dart';
import 'package:turna/domain/repositories/i_mistake_repository.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/auth/local_user.dart';
import 'package:turna/service/remote_backup/backup_snapshot_service.dart';
import 'package:turna/service/remote_backup/remote_backup_busy_gate.dart';
import 'package:turna/service/remote_backup/remote_backup_config.dart';
import 'package:turna/service/remote_backup/remote_backup_service.dart';
import 'package:turna/service/remote_backup/restore_applier.dart';
import 'package:turna/service/remote_backup/webdav_client.dart';
import 'package:turna/service/remote_backup/webdav_remote_backup_store.dart';
import 'package:turna/service/course_db_ready.dart';
import 'package:turna/service/remote_update/code_patch_client.dart';
import 'package:turna/service/remote_update/command_delivery_store.dart';
import 'package:turna/service/remote_update/config_artifact_handler.dart';
import 'package:turna/service/remote_update/course_artifact_handler.dart';
import 'package:turna/service/remote_update/ed25519_verifier.dart';
import 'package:turna/service/remote_update/feature_artifact_handler.dart';
import 'package:turna/service/remote_update/media_artifact_handler.dart';
import 'package:turna/service/remote_update/media_resolver.dart';
import 'package:turna/service/remote_update/native_package_downloader.dart';
import 'package:turna/service/remote_update/package_installer_channel.dart';
import 'package:turna/service/remote_update/release_downloader.dart';
import 'package:turna/service/remote_update/update_channel_config.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/service/remote_update/update_store.dart';
import 'package:turna/service/remote_update/update_sync_client.dart';
import 'package:turna/service/remote_update/update_url_policy.dart';

class AppPrefs {
  final StreamingSharedPreferences preferences;

  AppPrefs(
    this.preferences,
  )   : currentLanguage = preferences.getString(
          PrefsConstants.currentLanguage,
          defaultValue: "tr",
        ),
        authUser = preferences.getCustomValue(
          PrefsConstants.authUser,
          defaultValue: LocalUser.local,
          adapter: const JsonAdapter(
            serializer: _serializeUser,
            deserializer: _deserializeUser,
          ),
        ),
        courseScope = preferences.getString(
          PrefsConstants.courseScope,
          defaultValue: '',
        );

  final Preference<LocalUser> authUser;
  final Preference<String> currentLanguage;

  /// Active course scope: '' = built-in course, `anki:<importId>` = one
  /// imported Anki deck. See [CourseProvider.courseScope].
  final Preference<String> courseScope;

  static const String _explicitPrefix = 'explicit.';

  /// Whether [key] was explicitly written through an [AppPrefs] setter.
  /// Markers are tracked only for `settings.*` keys so bulk state writes do
  /// not double the prefs write volume.
  bool isExplicitlySet(String key) {
    if (!key.startsWith('settings.')) return false;
    return preferences
        .getBool('$_explicitPrefix$key', defaultValue: false)
        .getValue();
  }

  Future<void> _markExplicit(String key) async {
    if (!key.startsWith('settings.')) return;
    await preferences.setBool('$_explicitPrefix$key', true);
  }

  Future<bool> setBool(String key, {required bool value}) async {
    printBefore(value: value, key: key);
    final result = await preferences.setBool(key, value);
    await _markExplicit(key);
    return result;
  }

  Future<bool> setDouble(String key, double value) async {
    printBefore(value: value, key: key);
    final result = await preferences.setDouble(key, value);
    await _markExplicit(key);
    return result;
  }

  Future<bool> setInt(String key, int value) async {
    printBefore(value: value, key: key);
    final result = await preferences.setInt(key, value);
    await _markExplicit(key);
    return result;
  }

  Future<bool> setString(String key, String value) async {
    printBefore(value: value, key: key);
    final result = await preferences.setString(key, value);
    await _markExplicit(key);
    return result;
  }

  Future<bool> setStringList(String key, List<String> value) async {
    printBefore(value: value, key: key);
    final result = await preferences.setStringList(key, value);
    await _markExplicit(key);
    return result;
  }

  Future<bool> setCustomValue(
      String key, value, PreferenceAdapter<dynamic> adapter) async {
    printBefore(value: value, key: key);
    return preferences.setCustomValue(key, value, adapter: adapter);
  }

  Future<bool> setLocalUser(LocalUser user) async {
    return preferences.setCustomValue(
      PrefsConstants.authUser,
      user.toJson(),
      adapter: const JsonAdapter(),
    );
  }

  void printBefore({String? key, value}) {
    if (!kDebugMode) return;
    // Default: log only the key to cut noise and avoid dumping values into
    // debug logs (potential data leakage). The full value is emitted only
    // under the second-level [Very.verbose] debug switch.
    if (veryVerbose) {
      logger.d('Saving Key: $key &  value: $value');
    } else {
      logger.d('Saving Key: $key');
    }
  }
}

abstract final class PrefsConstants {
  static const String authUser = 'authUser';
  static const String currentLanguage = 'currentLanguage';
  static const String courseScope = 'courseScope';

  /// Persisted course order for the course-management page: a list of course
  /// scopes ('' = built-in course, `anki:<importId>` = one deck).
  static const String courseOrder = 'courseOrder';
}

/// Local user state keys — single source of truth for all game progression.
abstract final class LocalStateKeys {
  // Marker: true after [GameProvider.ensureUserGameFields] has seeded defaults.
  static const String initialized = 'game.initialized';

  // Game state
  static const String score = 'game.score';
  static const String streak = 'game.streak';
  static const String lastStreakDate = 'game.lastStreakDate';
  // Legacy aggregate counters — kept for back-compat with any consumer that
  // still reads them, but new code should use [completedLessonIds] and
  // [perfectLessonIds] (which are now the source of truth).
  static const String lessonsCompleted = 'game.lessonsCompleted';
  static const String perfectLessons = 'game.perfectLessons';

  // Per-lesson progress — set of completed / perfect lesson ids. The
  // authoritative record. New code must read from these.
  static const String completedLessonIds = 'progress.completedLessonIds';
  static const String perfectLessonIds = 'progress.perfectLessonIds';

  // Sub-lesson ("小课") completion inside a lesson, stored as
  // `lessonId::subLessonId` pairs. Lets a segmented lesson resume at its
  // first unfinished sub-lesson after an exit; the lesson-level set above
  // still decides when the lesson itself counts as done.
  static const String completedSubLessonIds = 'progress.completedSubLessonIds';

  // Sub-lessons finished with zero mistakes, same `lessonId::subLessonId`
  // keys. The tree marks per-node perfect stars from this; the lesson-level
  // perfect set records "every sub-lesson perfect".
  static const String perfectSubLessonIds = 'progress.perfectSubLessonIds';
  static const String streakWasBroken = 'game.streakWasBroken';
  static const String streakProtectedDays = 'streak.protectedDays';
  static const String streakAutoUseVoucher = 'streak.autoUseVoucher';
  static const String wordsLearned = 'game.wordsLearned';

  // Currency
  static const String gems = 'currency.gems';

  // Cosmetics (gem-spend avatar rings, etc.)
  /// Unlocked cosmetic ids (string list). [ring_mist] is always free.
  static const String cosmeticsUnlocked = 'cosmetics.unlocked';

  /// Currently equipped avatar ring id. Default: [ring_mist].
  static const String cosmeticsEquippedRing = 'cosmetics.equippedRing';

  /// Slot-based equipment keys. The old ring key above remains migration
  /// input only after [cosmetics.equipped.avatarRing] has been written.
  static const String cosmeticsEquippedAvatarRing =
      'cosmetics.equipped.avatarRing';
  static const String cosmeticsEquippedProfileTheme =
      'cosmetics.equipped.profileTheme';
  static const String cosmeticsEquippedCardBack = 'cosmetics.equipped.cardBack';
  static const String cosmeticsEquippedCompletionEffect =
      'cosmetics.equipped.completionEffect';
  static const String cosmeticsEquippedSoundPack =
      'cosmetics.equipped.soundPack';
  static const String cosmeticsEquippedMascotAccessory =
      'cosmetics.equipped.mascotAccessory';

  // Achievements
  /// v1 unlocked-id list. Read-only migration input for the v2 achievement
  /// system — no production code may write to it anymore.
  static const String achievements = 'achievements.unlocked';

  // Achievements v2 (成就系统焕新) — single versioned state document,
  // persistent metric projection, and one-shot migration marker. Contract in
  // docs/project-guide.md §15; the original plan lives in Git history.
  static const String achievementsStateV2 = 'achievements.state.v2';
  static const String achievementsProjectionV1 =
      'achievements.metric_projection.v1';
  static const String achievementsMigrationVersion =
      'achievements.migration.version';

  // SRS — JSON-serialized Map<String, SrsWord> keyed by wordId.
  static const String srsState = 'srs.state';

  /// Target retention for FSRS (0.80–0.95). Binary scoring only; no grade UI.
  static const String srsDesiredRetention = 'srs.desiredRetention';

  /// JSON list of 21 FSRS weights; empty = package defaults.
  static const String srsFsrsParameters = 'srs.fsrsParameters';

  /// ISO timestamp of last successful local weight fit (empty if never).
  static const String srsFsrsOptimizedAt = 'srs.fsrsOptimizedAt';

  /// Review sample count used in last successful optimization.
  static const String srsFsrsOptimizedReviews = 'srs.fsrsOptimizedReviews';

  // Lesson word links — JSON-serialized Map<String, LessonWordLink> keyed by
  // wordId / grammarPointId (disambiguated by LinkType).
  static const String lessonWordLinks = 'srs.lessonWordLinks';

  // Grammar review SRS — JSON-serialized Map<String, SrsWord> keyed by
  // grammarPointId. Separate queue from [srsState].
  static const String grammarReviewState = 'grammarReview.state';

  // Mistake log — JSON-serialized List<MistakeEntry>.
  static const String mistakeLog = 'mistake.log';

  // Mistake dashboard aggregates (错题仪表盘) — daily new-mistake counts
  // (JSON map 'yyyy-MM-dd' -> int, pruned to the last 30 days) and the
  // cumulative count of mistakes mastered out of the log.
  static const String mistakeDailyCounts = 'mistake.dailyCounts';
  static const String mistakeMasteredTotal = 'mistake.masteredTotal';

  // Settings
  static const String themeMode =
      'settings.themeMode'; // 'light' | 'dark' | 'system'
  static const String soundEffects = 'settings.soundEffects';
  static const String haptic = 'settings.haptic';
  static const String ttsSpeed = 'settings.ttsSpeed';
  // Master gate for the read-aloud feature (auto-read + per-course TTS entry
  // in course management). Opt-in: false until the user enables it.
  static const String ttsFeatureEnabled = 'settings.ttsFeatureEnabled';
  // Master gate for 跟读 (mic read-aloud recognition) exercises, ADR 0061.
  // Distinct from [ttsFeatureEnabled] (智能朗读, the app speaking): this one
  // lets the app *listen*. Opt-in and default off because recognition runs
  // through the platform speech service, which may process audio over the
  // network. While off, read-aloud exercises degrade to listen-only cards
  // that offer an in-lesson toggle.
  static const String readAloudExercisesEnabled =
      'settings.readAloudExercisesEnabled';
  static const String reviewBatchSize = 'settings.reviewBatchSize';
  // Legacy: 'settings.ttsEngine' selected the bundled Piper offline model in
  // the Swahili build. Turkish uses system/Google TTS only, so the engine
  // toggle was removed; the key is retained for back-compat reads.
  static const String ttsEngine = 'settings.ttsEngine';
  static const String ttsAvailabilityPromptShown =
      'settings.ttsAvailabilityPromptShown';

  // Daily local reminder (Phase 22)
  static const String dailyReminderEnabled = 'settings.dailyReminderEnabled';
  static const String dailyReminderHour = 'settings.dailyReminderHour';
  static const String dailyReminderMinute = 'settings.dailyReminderMinute';

  // AI engine config (JSON): preset, API key, models, strictSchema, cache.
  // Persisted so the user's AI setup (including the key) survives an app
  // restart. Written through the raw StreamingSharedPreferences to avoid
  // logging the secret (see AiEngineConfigHolder._persist).
  static const String aiEngineConfig = 'ai.engineConfig';

  /// Completion marker for the AI key plaintext->secure-store migration
  /// (Plan 2 S2-M03/M04). Written only after the secure copy is verified.
  static const String aiCredentialMigrated = 'ai.credentialMigrated';

  // Screen auto-rotation: false (default) = lock portrait, true = follow device.
  static const String autoRotate = 'settings.autoRotate';

  // Per-course smart-TTS settings, keyed by course scope ('' = built-in
  // course, 'anki:<importId>' = imported deck). See SettingsProvider.
  // autoReadOnTap: whether tapping an option / revealing a card auto-reads it.
  // nativeLang: BCP-47 base code of the translation/native language, used as
  // the TTS fallback voice for plain-Latin text.
  static String autoReadOnTapKey(String scope) =>
      'settings.autoReadOnTap.${scope.isEmpty ? 'builtin' : scope}';
  static String nativeLanguageKey(String scope) =>
      'settings.nativeLang.${scope.isEmpty ? 'builtin' : scope}';

  static const String ankiForceDisableJs = 'anki.forceDisableJs';
  static const String systemHealthEvent = 'system.healthEvent';

  // Accessibility / neurodiversity settings — see AccessibilityProvider.
  // textScale and cardTextScale are int percents (100 = 1.0, 200 = 2.0);
  // the rest are bool flags.
  static const String textScale = 'settings.textScale';
  static const String cardTextScale = 'settings.cardTextScale';
  static const String reducedMotion = 'settings.reducedMotion';
  static const String highContrast = 'settings.highContrast';
  static const String sensoryReduce = 'settings.sensoryReduce';
  static const String focusMode = 'settings.focusMode';

  /// Last content version the user acknowledged via the content-update dialog
  /// (ADR 0002). When the bundled course content version changes and the user
  /// has existing progress, the dialog is shown; on dismissal (keep or reset)
  /// this is set to the current content version so it does not reappear.
  static const String contentVersionAcknowledged = 'contentUpdate.acknowledged';

  // UI display locale (app interface language): 'en' | 'zh' | 'system'.
  static const String uiLocale = 'settings.uiLocale';

  // Remote backup (WebDAV) — config contains the password, so it is written
  // through the raw StreamingSharedPreferences to bypass printBefore (same
  // approach as [aiEngineConfig]). These keys are device-local and never
  // included in backup payloads.
  static const String remoteBackupConfig = 'remoteBackup.config';
  static const String remoteBackupDeviceId = 'remoteBackup.deviceId';
  static const String remoteBackupLastInfo = 'remoteBackup.lastBackupInfo';
  static const String remoteBackupLastRestoredAt =
      'remoteBackup.lastRestoredAt';
  static const String remoteBackupRestoreBlockedReason =
      'remoteBackup.restoreBlockedReason';
  static const String remoteBackupNormalizationPending =
      'remoteBackup.normalizationPending';

  /// Last SQLite schema version successfully opened on this device. Used only
  /// to let [backupCourseDbBeforeMigration] skip spawning a raw sqlite3 isolate
  /// when `-wal` is non-empty on a same-version restart (never skips on app
  /// upgrade, downgrade, or after a remote restore).
  static const String courseDbSchemaVersion = 'courseDb.lastSchemaVersion';

  // Signed remote update channel config. Device-local, never backed up.
  static const String updateChannel = 'update.channel';
  static const String updateEndpoint = 'update.endpoint';
  static const String updateDeviceId = 'update.deviceId';
  static const String updateSyncDeviceId = 'update.syncDeviceId';
  static const String updateAutoApply = 'update.autoApply';
  static const String updateLastCheckAt = 'update.lastCheckAt';

  /// Explicit user values for remote-defined settings, as a versioned JSON
  /// document. Generation-derived definitions/defaults never live in prefs.
  static const String remoteConfigValues = 'remoteConfig.values.v1';
}

/// Manual track of the two-track DI bootstrap.
///
/// `configureDependencies()` (generated track) runs first and synchronously
/// registers everything Injectable can express — including the plain
/// synchronous factories that moved into `di/service_module.dart` in batch 7.
/// This function keeps only what Injectable cannot express:
///  * async construction: `AppPrefs` (StreamingSharedPreferences),
///    `PackageInfo`, `FlutterTts` (platform-gated),
///    `Directory`/`int` for `TurnaMigrationImporter` (documents dir is async);
///  * the [CourseDatabase] open → probe → restore-from-backup → reopen chain
///    ([_openAndMigrateCourseDatabase]) plus the DAO/store registrations that
///    must only exist when the database actually opened;
///  * `RemoteBackupService`, whose factory closes over an async-resolved
///    `appSupport` directory and a WebDAV client builder.
/// Cached application directories resolved during [setupLocator] so other
/// startup consumers (e.g. `LogCapture.install`, `CourseContentSource`,
/// `OfficialAnkiCompositionRoot`) avoid redundant platform-channel round-trips.
Directory? cachedAppDocumentsDir;
Directory? cachedAppSupportDir;

Future<void> setupLocator() async {
  // Kick off independent platform-channel calls in parallel instead of
  // awaiting them serially across 5+ separate round-trips.
  final prefsFuture = StreamingSharedPreferences.instance;
  final appSupportFuture = kIsWeb ? null : getApplicationSupportDirectory();
  final appDocumentsFuture = kIsWeb ? null : getApplicationDocumentsDirectory();
  final packageInfoFuture = (!kIsWeb && !getIt.isRegistered<PackageInfo>())
      ? PackageInfo.fromPlatform()
      : null;

  final preferences = await prefsFuture;
  getIt.registerLazySingleton<AppPrefs>(() => AppPrefs(preferences));

  // Study/backup mutual-exclusion boundary (plan P0). Entered by the
  // import wizard's parse/commit work and the review/lesson pages; held by
  // RemoteBackupService for the whole snapshot period.
  if (!getIt.isRegistered<StudyActivityGate>()) {
    getIt.registerLazySingleton<StudyActivityGate>(() => StudyActivityGate());
  }

  // Move a legacy plaintext WebDAV password (old releases stored it inside
  // the prefs JSON) into the secure store. Idempotent; on any failure the
  // plaintext is kept and the migration retries on the next boot.
  if (!kIsWeb) {
    final migrationStatus = await RemoteBackupConfigStore(getIt<AppPrefs>())
        .migrateLegacyPlaintext();
    if (migrationStatus != RemoteBackupCredentialMigrationStatus.notNeeded &&
        migrationStatus != RemoteBackupCredentialMigrationStatus.migrated) {
      logger.w('WebDAV credential migration deferred: $migrationStatus');
    }
  }

  if (!kIsWeb) {
    getIt.registerLazySingleton<FlutterTts>(() => FlutterTts());
  }

  // Open + migrate the course database before any course read. Seeding is
  // deferred to [ensureCourseDatabaseReady] (after the first frame). Registered
  // as a singleton so [CourseLoader] can resolve it synchronously.
  //
  // Non-web platforms use sqlite3 FFI (NativeDatabase). Apply a staged
  // remote restore (armed from the remote-backup settings page) before any
  // database or the official Anki engine opens — this is the only point in
  // the boot sequence where every data file is closed. Web has no local DBs.
  var remoteRestoreApplied = false;
  Directory? appSupport;
  Directory? appDocuments;
  if (!kIsWeb) {
    appSupport = await appSupportFuture!;
    appDocuments = await appDocumentsFuture!;
    cachedAppSupportDir = appSupport;
    cachedAppDocumentsDir = appDocuments;
    final outcome = await RestoreApplier(
      prefs: getIt<AppPrefs>(),
      appSupport: appSupport,
      appDocuments: appDocuments,
      officialProfileRoot:
          Directory(p.join(appSupport.path, 'official_anki', 'default')),
      currentDriftSchema: CourseDatabase.kSchemaVersion,
      currentCatalogSchema: kOfficialAnkiCatalogSchemaVersion,
    ).applyIfPending();
    if (outcome != RestoreApplyOutcome.noPending) {
      logger.i('Remote restore boot outcome: $outcome');
    }
    remoteRestoreApplied = outcome == RestoreApplyOutcome.applied;

    // TurnaMigrationImporter's generated factory resolves a Directory media
    // root and an int free-space floor (gh<Directory>() / gh<int>()). A sync
    // @module cannot provide them — getApplicationDocumentsDirectory() is
    // async, and @preResolve would make init() async for every synchronous
    // configureDependencies() call site (main.dart, DI tests). The manual
    // track bridges them until the DI-track merge. The media root mirrors
    // the exporter's legacyMediaRoot convention: <documents>/anki_media.
    getIt.registerSingleton<Directory>(
        Directory(p.join(appDocuments.path, 'anki_media')));
    getIt.registerSingleton<int>(64 * 1024 * 1024);
  }

  // Open + migrate before the first frame so the registered handle is the
  // post-restore instance (a failed migrate swaps the database). Seeding and
  // scope repair wait for [ensureCourseDatabaseReady] so the splash can paint.
  final lastOpenedSchema = getIt<AppPrefs>()
      .preferences
      .getInt(LocalStateKeys.courseDbSchemaVersion, defaultValue: 0)
      .getValue();
  final allowWalHeaderFastPath = !remoteRestoreApplied &&
      lastOpenedSchema == CourseDatabase.kSchemaVersion;
  final db = await _openAndMigrateCourseDatabase(
    appDocuments: appDocuments,
    allowNonEmptyWalHeaderFastPath: allowWalHeaderFastPath,
  );
  if (lastOpenedSchema != CourseDatabase.kSchemaVersion) {
    await getIt<AppPrefs>().preferences.setInt(
          LocalStateKeys.courseDbSchemaVersion,
          CourseDatabase.kSchemaVersion,
        );
  }
  getIt.registerSingleton<CourseDatabase>(db);
  getIt.registerSingleton<IAnkiUnificationStore>(AnkiUnificationDao(db));
  getIt.registerSingleton<IMistakeRepository>(MistakeRepository(db));
  getIt.registerSingleton(
      CardIntroductionStore(dao: getIt<IAnkiUnificationStore>()));
  _readyCourseDb = db;
  _courseDbReadyGate = CourseDbReadyGate(() => _seedCourseDatabase(db));

  final normalizationPending = remoteRestoreApplied ||
      getIt<AppPrefs>()
          .preferences
          .getBool(
            LocalStateKeys.remoteBackupNormalizationPending,
            defaultValue: false,
          )
          .getValue();
  if (normalizationPending) {
    await getIt<RestoreNormalizationService>().normalize();
    await getIt<AppPrefs>()
        .preferences
        .remove(LocalStateKeys.remoteBackupNormalizationPending);
  }

  // Remote backup (manual WebDAV backup / restore) — needs file-backed DBs.
  if (!kIsWeb) {
    final supportDir = appSupport!;
    if (packageInfoFuture != null && !getIt.isRegistered<PackageInfo>()) {
      getIt.registerSingleton<PackageInfo>(await packageInfoFuture);
    }
    if (!getIt.isRegistered<RemoteBackupService>()) {
      getIt.registerLazySingleton<RemoteBackupService>(() {
        final configStore = getIt<RemoteBackupConfigStore>();
        return RemoteBackupService(
          prefs: getIt<AppPrefs>(),
          configStore: configStore,
          snapshotService: getIt<BackupSnapshotService>(),
          appSupport: supportDir,
          activityGate: getIt<StudyActivityGate>(),
          storeFactory: (config) => WebDavRemoteBackupStore(
            WebDavClient.fromConfig(config),
            remoteRoot: config.normalized().remoteRoot,
          ),
        );
      });
    }

    if (!getIt.isRegistered<UpdateStore>()) {
      final documents = appDocuments!;
      final store = UpdateStore(
        root: Directory(p.join(documents.path, 'turna_updates')),
        contentUpdatesRoot:
            Directory(p.join(documents.path, 'content_updates')),
      );
      getIt.registerSingleton<UpdateStore>(store);
      MediaResolver.configure(store);
      final channelConfig = UpdateChannelConfigStore(getIt<AppPrefs>());
      getIt.registerSingleton<UpdateChannelConfigStore>(channelConfig);
      final remoteConfig = RemoteConfigStore(
        updateStore: store,
        prefs: getIt<AppPrefs>(),
        compiledValueLookup: (id) {
          if (!getIt.isRegistered<SettingsProvider>()) return null;
          return getIt<SettingsProvider>().compiledValueFor(id);
        },
      );
      getIt.registerSingleton<RemoteConfigStore>(remoteConfig);
      getIt.registerSingleton<FeatureRuntime>(
        FeatureRuntime(updateStore: store),
      );
      UpdatePublicKeys publicKeys;
      try {
        publicKeys = UpdatePublicKeys.fromDefine(kUpdatePublicKeysDefine);
      } catch (error) {
        logger.w('Invalid TURNA_UPDATE_PUBLIC_KEYS define', error: error);
        publicKeys = UpdatePublicKeys.empty();
      }
      final urlPolicy = UpdateUrlPolicy(allowInsecureHttp: kDebugMode);
      final verifier = ReleaseSignatureVerifier(publicKeys);
      int? currentBuild() {
        if (!getIt.isRegistered<PackageInfo>()) return null;
        return int.tryParse(getIt<PackageInfo>().buildNumber);
      }

      final engine = UpdateEngine(
        store: store,
        channelConfig: channelConfig,
        downloader: ReleaseDownloader(
          client: http.Client(),
          urlPolicy: urlPolicy,
        ),
        verifier: verifier,
        handlers: [
          CourseArtifactHandler(store: store),
          ConfigArtifactHandler(),
          FeatureArtifactHandler(),
          MediaArtifactHandler(store: store),
        ],
        capabilities: UpdateCapabilities.shell,
        urlPolicy: urlPolicy,
        currentBuildNumber: () => currentBuild() ?? 0,
      );
      getIt.registerSingleton<UpdateEngine>(engine);
      getIt.registerSingleton<UpdateController>(
        UpdateController(
          engine: engine,
          store: store,
          configStore: channelConfig,
          activityGate: getIt<StudyActivityGate>(),
        ),
      );

      Future<Directory> updateRootDir() async => store.root;
      String packageVersion() =>
          getIt.isRegistered<PackageInfo>() ? getIt<PackageInfo>().version : '';

      if (!getIt.isRegistered<CommandDeliveryStore>()) {
        getIt.registerLazySingleton<CommandDeliveryStore>(
          () => CommandDeliveryStore(directoryProvider: updateRootDir),
        );
      }
      if (!getIt.isRegistered<UpdateSyncClient>()) {
        getIt.registerLazySingleton<UpdateSyncClient>(
          () => UpdateSyncClient(
            httpClient: http.Client(),
            channelConfig: channelConfig,
            credentialStore: getIt<ICredentialStore>(),
            prefs: getIt<AppPrefs>(),
          ),
        );
      }
      if (!getIt.isRegistered<CodePatchClient>()) {
        getIt.registerLazySingleton<CodePatchClient>(
          () => ShorebirdCodePatchClient(),
        );
      }
      if (!getIt.isRegistered<CodePatchCoordinator>()) {
        getIt.registerLazySingleton<CodePatchCoordinator>(
          () => CodePatchCoordinator(
            client: getIt<CodePatchClient>(),
            directoryProvider: updateRootDir,
          ),
        );
      }
      if (!getIt.isRegistered<PackageInstallerApi>()) {
        getIt.registerLazySingleton<PackageInstallerApi>(
          () => PackageInstallerChannel(),
        );
      }
      if (!getIt.isRegistered<NativePackageDownloader>()) {
        getIt.registerLazySingleton<NativePackageDownloader>(
          () => NativePackageDownloader(),
        );
      }
      if (!getIt.isRegistered<NativeUpdateService>()) {
        getIt.registerLazySingleton<NativeUpdateService>(
          () => NativeUpdateService(
            downloader: getIt<NativePackageDownloader>(),
            installer: getIt<PackageInstallerApi>(),
            currentBuildNumber: () => currentBuild() ?? 0,
            authHeadersProvider: () => getIt<UpdateSyncClient>().authHeaders(),
          ),
        );
      }

      int? cachedSdkInt;
      final installerApi = getIt<PackageInstallerApi>();
      if (installerApi.isAndroidPlatform) {
        unawaited(() async {
          try {
            cachedSdkInt = await installerApi.getSdkInt();
          } catch (_) {/* SDK int stays unknown */}
        }());
      }

      if (!getIt.isRegistered<FeatureFlags>()) {
        getIt.registerLazySingleton<FeatureFlags>(
          () => FeatureFlags(store: getIt<RemoteConfigStore>()),
        );
      }
      if (!getIt.isRegistered<ForegroundUpdateCoordinator>()) {
        getIt.registerLazySingleton<ForegroundUpdateCoordinator>(
          () => ForegroundUpdateCoordinator(
            engine: getIt<UpdateEngine>(),
            controller: getIt<UpdateController>(),
            verifier: verifier,
            store: getIt<CommandDeliveryStore>(),
            syncClient: getIt<UpdateSyncClient>(),
            channelConfig: channelConfig,
            currentBuildNumber: () => currentBuild() ?? 0,
            sdkIntProvider: () => cachedSdkInt,
            appVersionProvider: packageVersion,
            releaseVersionProvider: packageVersion,
            codePatchHandler: (directive) async {
              final outcome =
                  await getIt<CodePatchCoordinator>().syncDirective(directive);
              return outcome.toPatchState();
            },
            patchHeartbeatProvider: () async {
              final hb = await getIt<CodePatchCoordinator>().heartbeatInfo();
              int? asInt(Object? v) => v is int ? v : int.tryParse('$v');
              return <String, int?>{
                'currentPatch': asInt(hb['currentPatch']),
                'nextPatch': asInt(hb['nextPatch']),
              };
            },
            nativeDirectiveHandler: (directive) =>
                getIt<NativeUpdateService>().handleDirective(directive),
            nativeStatusProvider: () =>
                getIt<NativeUpdateService>().takePendingStatus(),
          ),
        );
      }
    }
  }

  // NOTE: the vocabulary / grammar / expression pre-loads
  // (loadVocabulary / loadGrammarPoints / loadExpressions)
  // are deferred to a post-frame callback in main.dart so runApp can paint the
  // splash immediately instead of blocking on the full table read. They are
  // idempotent one-shot loads and finish before the course tree shows lessons.
}

CourseDbReadyGate? _courseDbReadyGate;
CourseDatabase? _readyCourseDb;
bool _lastCourseSeedWrote = false;

/// Whether the most recent [ensureCourseDatabaseReady] run actually wrote new
/// course content (first seed or version upgrade) rather than short-circuiting.
bool get lastCourseSeedWrote => _lastCourseSeedWrote;

/// Replaces a failed seed gate so the next [ensureCourseDatabaseReady] runs
/// again. [seedIfNeeded] stays idempotent when the previous attempt wrote
/// part of the tree.
void retryCourseDatabaseReady() {
  final db = _readyCourseDb;
  if (db == null) return;
  _lastCourseSeedWrote = false;
  _courseDbReadyGate = CourseDbReadyGate(() => _seedCourseDatabase(db));
}

/// Finishes course seeding and scope repair. Safe to call more than once;
/// the work runs once. Must be awaited before [CourseProvider.load].
Future<void> ensureCourseDatabaseReady() {
  final gate = _courseDbReadyGate;
  if (gate == null) {
    throw StateError(
      'Course database is not open. Call setupLocator() before '
      'ensureCourseDatabaseReady().',
    );
  }
  return gate.ensure();
}

/// Opens the on-device course database and forces the migration chain.
///
/// Seeding is deferred to [ensureCourseDatabaseReady]. Every non-web platform,
/// HarmonyOS included, uses [NativeDatabase] (sqlite3 FFI); Web is unsupported.
/// On HarmonyOS the loader override points at the hap's bundled
/// `libsqlite3.so`, the same library Official Anki uses — the ArkData RDB
/// bridge that used to cover this platform is retired.
Future<CourseDatabase> _openAndMigrateCourseDatabase({
  Directory? appDocuments,
  bool allowNonEmptyWalHeaderFastPath = false,
}) async {
  // Non-final: the backup-restore path replaces a broken database handle.
  CourseDatabase db;

  if (kIsWeb) {
    throw UnsupportedError(
      'CourseDatabase is not supported on web yet (NativeDatabase requires '
      'native sqlite3).',
    );
  }

  final dir = appDocuments ?? await getApplicationDocumentsDirectory();
  final file = File(p.join(dir.path, 'course.db'));
  // Pre-migration safety net: snapshot the file while nothing holds it.
  // Fast-path reads the 4-byte SQLite header user_version without opening
  // sqlite3 on the UI isolate; only spawns an isolate on WAL/upgrade paths.
  ensureOfficialAnkiSqlite();
  await backupCourseDbBeforeMigration(
    file,
    isolateSetup: ensureOfficialAnkiSqlite,
    allowNonEmptyWalHeaderFastPath: allowNonEmptyWalHeaderFastPath,
  );
  // SQL runs on a dedicated background isolate so large imports (Anki deck
  // assembly, SRS migration) never occupy the UI thread — every awaited
  // statement becomes a real suspension point and progress UI keeps
  // rendering. [ensureOfficialAnkiSqlite] resolves the native sqlite3
  // library inside that isolate (open.overrideFor is per-isolate state).
  CourseDatabase openCourseDb() => CourseDatabase(
        NativeDatabase.createInBackground(
          file,
          isolateSetup: ensureOfficialAnkiSqlite,
          setup: (rawDb) {
            rawDb.execute('PRAGMA journal_mode = WAL');
            rawDb.execute('PRAGMA synchronous = NORMAL');
            rawDb.execute('PRAGMA busy_timeout = 5000');
            rawDb.execute('PRAGMA temp_store = MEMORY');
            rawDb.execute('PRAGMA cache_size = -16000');
            rawDb.execute('PRAGMA mmap_size = 67108864');
          },
        ),
      );

  db = openCourseDb();
  try {
    // Drift opens lazily: this trivial read forces the open + the migration
    // chain to run here (inside try) rather than at the first caller query.
    await db.customSelect('SELECT COUNT(*) AS n FROM sqlite_master').get();
  } catch (e, st) {
    // Open/migrate failed. Without a recovery this is a permanent startup
    // crash loop; the pre-migration snapshots exist for exactly this case.
    logger.e('Course DB open/migrate failed', error: e, stackTrace: st);
    await db.close();
    final restored = await restoreCourseDbFromBackup(file);
    if (restored == null) rethrow;
    db = openCourseDb();
    // Let a second failure propagate — retrying beyond one restore would
    // just loop on a deterministically broken backup.
    await db.customSelect('SELECT COUNT(*) AS n FROM sqlite_master').get();
  }

  return db;
}

/// Asset seed. Runs after the first frame and before any course-tree read.
Future<void> _seedCourseDatabase(CourseDatabase db) async {
  try {
    await LanguageRegistry.instance.load();
    _lastCourseSeedWrote = await DatabaseSeeder(db).seedIfNeeded();
  } catch (e, st) {
    logger.e('Course database seed failed', error: e, stackTrace: st);
    rethrow;
  }
}

Map<String, dynamic> _serializeUser(LocalUser user) => user.toJson();

LocalUser _deserializeUser(dynamic value) =>
    LocalUser.fromJson(value as Map<String, dynamic>);
