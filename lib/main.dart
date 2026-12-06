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
import 'package:turna/service/app_startup.dart';
import 'package:turna/service/locator.dart';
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
  // 3) Portrait orientation lock before splash paints.
  await Future.wait([
    LogCapture.instance.install(documentsDir: cachedAppDocumentsDir),
    AiPromptOverridesStore.resolve().load(),
    SystemChrome.setPreferredOrientations(
      getIt<SettingsProvider>().autoRotateEnabled
          ? []
          : [DeviceOrientation.portraitUp],
    ),
  ]);

  // Kick off the course load on the first frame instead of blocking before
  // runApp. CourseTree renders its own loading indicator until the shells
  // arrive, so the app paints immediately rather than showing a blank screen
  // during the (cold) DB read. CourseProvider.load() is idempotent, so the
  // CourseTree's defensive ensureSectionLoaded can never double-load or reset
  // shells back to their initial state.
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
