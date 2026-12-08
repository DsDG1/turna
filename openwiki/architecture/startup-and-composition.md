---
type: concept
title: Startup, Dependency Injection, and Routing
description: What Turna does before and after the first frame, how its two-track dependency graph is composed, and how routing guards decide between fast Home boot and first-run Splash seeding.
tags: [startup, dependency-injection, routing, fast-boot, flutter]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-604a1e05f4eabb069932348e
    resource: repo://lib/application/providers.dart
  - id: openwiki-source-d1d82248fd190cf516d65121
    resource: repo://lib/main.dart
  - id: openwiki-source-a895ab1f87062d3b4c34d42f
    resource: repo://lib/routing/course_ready_guard.dart
  - id: openwiki-source-bb0c47c487436cbb62082b84
    resource: repo://lib/routing/routing.dart
  - id: openwiki-source-d615e5e56203858a06b01d70
    resource: repo://lib/service/app_startup.dart
  - id: openwiki-source-04e4b53c51ee6297b71f2e36
    resource: repo://lib/service/locator.dart
  - id: openwiki-source-9fb579427973db902c5b78f5
    resource: repo://lib/views/app.dart
  - id: openwiki-source-c9192388b1872f6fc5925bc2
    resource: repo://test/service/startup_fast_boot_test.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Startup, Dependency Injection, and Routing

Turna's startup architecture is built around one product constraint: an already-seeded install should open directly onto a usable course Home screen, while a fresh or broken install must still seed and recover safely. The implementation therefore separates **correctness-critical pre-frame work** from **expensive hydration and secondary startup work**.

## Pre-frame sequence

`main.dart` performs this sequence:

1. Install global Flutter and platform error handlers. Errors are written to the local transparency/app log only; they are not sent to a remote backend.
2. Initialize the Flutter binding and enlarge the SVG cache so bundled icons/illustrations do not repeatedly evict and reparse during tab switches.
3. Run generated Injectable registration with `configureDependencies()`.
4. Await manual `setupLocator()` so async services, application directories, preferences, and the course database are registered before `MultiProvider` constructs providers.
5. Install the AI explain-prefs cache-invalidation hook. Changing companion explain language/depth clears the process-local AI cache so stale replies in the wrong language are not replayed.
6. Run independent pre-frame tasks concurrently:
   - install transparency log capture using the cached documents directory;
   - load user AI prompt overrides;
   - apply the initial orientation lock from settings;
   - attempt `tryFastBootCourse()`.
7. Call `runApp`.
8. In a post-frame callback, install `SystemHealthMonitor` and continue startup hydration.

The ordering is deliberate. `ThemeProvider` and other app-wide providers are created immediately by `MultiProvider`, so `AppPrefs` and other async-native services must exist before the first frame. `SystemHealthMonitor` is deliberately post-frame because package-info platform calls and preference reads are not needed for first paint; it replays the log buffer, so entries written during the gap are still processed.

## Two-track dependency injection

The DI graph has two tracks.

The generated track (`configureDependencies()` / `injection.config.dart`) synchronously registers what Injectable can express: plain factories, lazy singletons, and constructor-injected services.

The manual track (`setupLocator()` in `service/locator.dart`) keeps what Injectable cannot express safely:

- async construction such as `AppPrefs`, `PackageInfo`, platform-gated TTS, and async documents-directory resolution;
- the `CourseDatabase` open/probe/restore/reopen chain;
- DAO/store registrations that must exist only when the database actually opened;
- `RemoteBackupService`, whose factory closes over asynchronously resolved app-support state and a WebDAV client builder;
- cached application-directory lookups reused by log capture, content source resolution, and Official Anki composition.

`setupLocator` opens the database before seeding. Every non-web platform, including HarmonyOS, uses `NativeDatabase` through sqlite3 FFI; web is unsupported. On HarmonyOS the loader override points at the hap-bundled `libsqlite3.so`, the same library used by Official Anki; the retired ArkData RDB bridge is not part of this path.

## Provider composition

`TurnaApp` is a thin shell around `MultiProvider(providers: providers)`. `providers.dart` builds the application-wide `ChangeNotifier` graph. Its core invariant is that every `getIt<T>()` lookup resolves the same stateful singleton instance that constructor-injected collaborators receive. If a provider accidentally creates a second copy, learner state, queue state, AI job state, or settings diverge.

The app shell watches `ThemeProvider` and `AccessibilityProvider` in one selector so theme mode, high contrast, text scaling, reduced motion, and MediaQuery overrides stay consistent. High contrast selects alternate light/dark themes. Text scaling is multiplicative on top of the operating-system scale rather than replacing it. Reduced motion also sets accessible navigation and disables animations at the root MediaQuery.

The shell observes application lifecycle transitions. When the app is paused, hidden, or detached it stops system TTS and speech playback so audio does not keep playing in the background.

Localization currently registers Material/Widgets/Cupertino delegates and supports Chinese and English locales.

## Orientation and system UI

Initial orientation is applied before the first frame from `SettingsProvider.autoRotateEnabled`: default false means portrait-only, while true follows device orientation. `_OrientationController` listens for runtime setting changes and reapplies the same policy without restarting the app.

The app builder updates Android/iOS status/navigation-bar overlay style only when resolved brightness or high-contrast state actually changes. This avoids platform-channel spam during keyboard/MediaQuery frames.

## Fast boot versus first-run seed

`tryFastBootCourse()` is the already-seeded fast path. It reads only the active course's section shells and the first section's L1 tree directly from the already-open SQLite database. If it can populate `CourseProvider`, `HomeRoute` passes `CourseReadyGuard` on frame one with no Splash and no validation spinner. It returns false for a fresh/empty database or any error, allowing routing to fall back to Splash.

`continueTurnaStartup()` runs after the first frame. On a normal fast boot it performs secondary hydration—vocabulary, SRS, AI credentials, full catalog, background seed/version checks, deferred maintenance—off the UI critical path. On a fresh install or retry it performs initial seeding, loads the course tree enough for Home to appear, and only then starts secondary hydration in the background.

This means “fast boot” does not skip correctness: database open/migration already happened, and seed/version validation still occurs later. It only moves non-blocking work off the first frame.

## Routing model

`AppRouter` is an Injectable lazy singleton using generated auto-route types. Its default route type is adaptive with predictive back enabled: Android/Fuchsia/desktop use Material-style behavior, iOS/macOS use Cupertino-style behavior, and web has no transition. Do not force one platform transition globally or add ad hoc durations in the router.

`HomeRoute` is initial and guarded. The route table registers feature routes explicitly; many course-dependent routes use `CourseReadyGuard`, while static settings/health pages intentionally do not. `UnifiedReviewRoute` remains registered as a deep-link fallback even though production embeds the unified review widget inside another page rather than pushing it.

`OfficialAnkiReviewerRoute` is guarded by `DiagnosticsReleaseGuard`, reflecting that the standalone reviewer is diagnostic rather than the normal formal-review path.

## CourseReadyGuard behavior

`CourseReadyGuard` checks `CourseProvider.isLoaded`:

- true: navigation proceeds;
- false: the original navigation is rejected and the router replaces the stack with `SplashRoute`.

Splash itself is unguarded, avoiding a redirect loop. On an already-seeded fast boot, `isLoaded` is true before frame one and Home opens directly. On a fresh install, the guard redirects to Splash where seeding and first-run copy live. Once critical first-launch hydration completes, Home can proceed without waiting for slow credential probes or full SRS/vocabulary hydration.

Course-dependent deep links reuse the same guard. Static settings, privacy, transparency-log, backup configuration, and system-health pages remain available without course content so users can diagnose or configure the app even when content is broken.

## Startup recovery boundaries

Startup recovery is split by ownership:

- course DB migration open/probe/backup/restore/reopen belongs to locator/database startup;
- seeding and scope repair belong to `ensureCourseDatabaseReady`;
- official Anki lease/repair/re-anchor/pending cleanup belongs to Official startup recovery;
- backup/restore busy state and post-restore provider reload belong to backup services and post-restore registries.

Do not collapse these into one “startup fix everything” function. Each has different destructive potential and different evidence requirements.

## Common failure modes to avoid

1. Registering a provider before async locator setup completes, causing missing singletons or duplicate state.
2. Moving secure-storage or package-info probes back onto the first-frame path without measuring startup impact.
3. Treating fast boot as a reason to skip migration, seed validation, or post-frame hydration.
4. Adding a guard to Splash itself and creating a redirect loop.
5. Forking route behavior by platform inside individual pages when the router's adaptive policy already owns transitions.
6. Creating a second instance of a stateful service instead of using the singleton shared with constructor-injected collaborators.
