// Flutter imports:
import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

// Package imports:
import 'package:flutter_svg/flutter_svg.dart';

// Project imports:
import 'package:turna/application/ai/ai_explain_prefs.dart';
import 'package:turna/application/ai/ai_prompt_overrides.dart';
import 'package:turna/application/ai/engine/ai_engine.dart';
import 'package:turna/core/log_capture.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/system_health_monitor.dart';
import 'package:turna/application/update/feature_runtime.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/service/app_startup.dart';
import 'package:turna/service/locator.dart';
import 'package:turna/service/remote_update/update_engine.dart';
import 'package:turna/views/app.dart';

/// Install global error handlers so uncaught framework and platform errors
/// are observable in the app log instead of disappearing. This is an offline
/// app, so errors are logged locally only — never sent to a remote backend.
void _installGlobalErrorHandlers() {
  // Framework errors that the Flutter framework would otherwise print to
  // the console in debug and swallow in release.
  FlutterError.onError = (FlutterErrorDetails details) {
    logger.e('Uncaught framework error',
        error: details.exception, stackTrace: details.stack);
    FlutterError.presentError(details);
  };

  // Errors thrown outside the Flutter framework (isolates, async gaps).
  PlatformDispatcher.instance.onError = (Object error, StackTrace stack) {
    logger.e('Uncaught platform error', error: error, stackTrace: stack);
    return true; // handled: suppress the default crash print.
  };
}

Future<void> main() async {
  // Capture errors as early as possible, before any binding work runs.
  _installGlobalErrorHandlers();

  WidgetsFlutterBinding.ensureInitialized();
  // Hold all 109 bundled SVGs (icons + illustrations) in memory without LRU
  // eviction and re-parsing on tab switches (default cap is 100).
  svg.cache.maximumSize = 256;
  configureDependencies();

  // AppPrefs (and other async-native services) must be registered before the
  // first frame because MultiProvider creates ThemeProvider immediately.
  await setupLocator();

  // Recover a crashed/pending update before fast boot reads course content.
  if (getIt.isRegistered<UpdateEngine>()) {
    try {
      await getIt<UpdateEngine>().recoverOnStartup();
    } catch (e, st) {
      logger.w('Update recovery failed', error: e, stackTrace: st);
    }
  }

  // Load the active generation's config sections before the first frame so
  // overlays on compiled settings are in effect from the first read.
  if (getIt.isRegistered<RemoteConfigStore>()) {
    try {
      await getIt<RemoteConfigStore>().load();
      if (getIt.isRegistered<SettingsProvider>()) {
        getIt<SettingsProvider>().reload();
      }
    } catch (e, st) {
      logger.w('Remote config load failed', error: e, stackTrace: st);
    }
  }
  if (getIt.isRegistered<FeatureRuntime>()) {
    try {
      await getIt<FeatureRuntime>().load();
    } catch (e, st) {
      logger.w('Feature runtime load failed', error: e, stackTrace: st);
    }
  }

  // When companion explain prefs change (language/depth), drop engine cache so
  // stale replies in the wrong language are not replayed.
  AiExplainPrefsStore.onCacheInvalidate = () {
    try {
      getIt<AiEngine>().clearCache();
    } catch (_) {/* AiEngine may be unregistered — best-effort cache clear */}
  };

  // Run independent pre-first-frame tasks concurrently:
  // 1) Local transparency log capture (reuses cached appDocuments dir);
  // 2) User AI prompt overrides (read synchronously on first request);
  // 3) Portrait orientation lock before first frame paints;
  // 4) Fast-path DB read of section shells + Section 1 L1 tree so already-
  //    seeded installs open directly onto HomeRoute without showing SplashPage
  //    or a course-validation spinner. Fresh/empty DBs fall back to SplashRoute.
  await Future.wait([
    LogCapture.instance.install(documentsDir: cachedAppDocumentsDir),
    AiPromptOverridesStore.resolve().load(),
    SystemChrome.setPreferredOrientations(
      getIt<SettingsProvider>().autoRotateEnabled
          ? []
          : [DeviceOrientation.portraitUp],
    ),
    tryFastBootCourse(),
  ]);

  runApp(const TurnaApp());

  WidgetsBinding.instance.addPostFrameCallback((_) {
    // SystemHealthMonitor's only consumer is the settings diagnostics page, so
    // it does not need to be live before the first frame. Installing it here
    // moves `PackageInfo.fromPlatform()` (a platform channel round-trip) and a
    // prefs read off the startup critical path. It replays the whole log buffer
    // on install, so entries written during the gap are still processed.
    unawaited(
        getIt<SystemHealthMonitor>().install(LogCapture.instance.entries));
    unawaited(continueTurnaStartup());
  });
}
