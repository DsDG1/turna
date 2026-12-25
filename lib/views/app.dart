// Dart imports:
import 'dart:async' show unawaited;

// Flutter imports:
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_localizations/flutter_localizations.dart';

// Package imports:
import 'package:provider/provider.dart';

// Project imports:
import 'package:turna/application/accessibility_provider.dart';
import 'package:turna/application/audio_controller.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/providers.dart';
import 'package:turna/application/update/foreground_update_coordinator.dart';
import 'package:turna/application/update/update_controller.dart';
import 'package:turna/application/theme_provider.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/routing/routing.dart';
import 'package:turna/core/theme.dart';

final router = getIt<AppRouter>();

class TurnaApp extends StatelessWidget {
  const TurnaApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MultiProvider(
      providers: providers,
      child: _AppShell(),
    );
  }
}

/// Resolves the active theme + accessibility overrides, then builds
/// [MaterialApp.router]. Watching both [ThemeProvider] and
/// [AccessibilityProvider] in one selector avoids two separate rebuilds and
/// keeps the theme/MediaQuery decisions consistent.
class _AppShell extends StatefulWidget {
  @override
  State<_AppShell> createState() => _AppShellState();
}

class _AppShellState extends State<_AppShell> with WidgetsBindingObserver {
  late final _routeConfig = router.config();
  Brightness? _lastOverlayBrightness;
  bool? _lastOverlayHighContrast;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) {
      if (getIt.isRegistered<UpdateController>()) {
        unawaited(getIt<UpdateController>().onAppResumed());
      }
      if (getIt.isRegistered<ForegroundUpdateCoordinator>()) {
        getIt<ForegroundUpdateCoordinator>().onAppResumed();
      }
      return;
    }
    if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden ||
        state == AppLifecycleState.detached) {
      if (getIt.isRegistered<UpdateController>()) {
        getIt<UpdateController>().onAppPaused();
      }
      if (getIt.isRegistered<ForegroundUpdateCoordinator>()) {
        getIt<ForegroundUpdateCoordinator>().onAppPaused();
      }
      unawaited(getIt<AudioController>().stopSystemTts());
      unawaited(getIt<AudioController>().stopSpeechPlayer());
    }
  }

  @override
  Widget build(BuildContext context) {
    final themeMode = context.select<ThemeProvider, ThemeMode>(
      (p) => p.themeMode,
    );
    final acc = context.select<AccessibilityProvider, _AccSnapshot>(
      (p) => _AccSnapshot(
        textScaler: p.textScaler,
        reducedMotion: p.reducedMotion,
        highContrast: p.highContrast,
      ),
    );

    final ThemeData light;
    final ThemeData dark;
    if (acc.highContrast) {
      light = TurnaTheme.highContrastLightTheme;
      dark = TurnaTheme.highContrastDarkTheme;
    } else {
      light = TurnaTheme.lightTheme;
      dark = TurnaTheme.darkTheme;
    }

    return _OrientationController(
      child: MaterialApp.router(
        debugShowCheckedModeBanner: false,
        title: 'Turna',
        localizationsDelegates: const [
          GlobalMaterialLocalizations.delegate,
          GlobalWidgetsLocalizations.delegate,
          GlobalCupertinoLocalizations.delegate,
        ],
        supportedLocales: const [Locale('zh'), Locale('en')],
        theme: light,
        darkTheme: dark,
        themeMode: themeMode,
        routerConfig: _routeConfig,
        builder: (context, child) {
          // Keep Android/iOS status + nav bar in sync with the resolved
          // theme (including ThemeMode.system and high-contrast). Only call
          // SystemChrome when brightness/highContrast actually change so
          // keyboard MediaQuery frames don't spam the platform channel.
          final brightness = Theme.of(context).brightness;
          if (brightness != _lastOverlayBrightness ||
              acc.highContrast != _lastOverlayHighContrast) {
            _lastOverlayBrightness = brightness;
            _lastOverlayHighContrast = acc.highContrast;
            SystemChrome.setSystemUIOverlayStyle(
              TurnaTheme.systemUiOverlayFor(
                brightness: brightness,
                highContrast: acc.highContrast,
              ),
            );
          }

          // Apply the accessibility MediaQuery overrides at the root so every
          // descendant inherits them: text magnification and (when reduced
          // motion is on) Flutter's accessibleNavigation / disableAnimations
          // flags, which make AnimatedSwitcher / page transitions resolve
          // instantly.
          final mq = MediaQuery.of(context);
          return MediaQuery(
            data: mq.copyWith(
              // App text-scale is a multiplier ON TOP of the OS scale, not a
              // replacement: a user with system large fonts keeps them.
              textScaler: TextScaler.linear(
                mq.textScaler.scale(1.0) * acc.textScaler.scale(1.0),
              ),
              accessibleNavigation:
                  acc.reducedMotion || mq.accessibleNavigation,
              disableAnimations:
                  acc.reducedMotion ? true : mq.disableAnimations,
            ),
            child: child!,
          );
        },
      ),
    );
  }
}

/// Applies the user's auto-rotation preference at runtime.
///
/// [main] locks orientation before the first frame; this controller keeps it
/// in sync when the user toggles the setting (Settings > 外观 > 自动旋转屏幕).
/// Default off = portrait-only; on = follow device orientation.
class _OrientationController extends StatefulWidget {
  final Widget child;

  const _OrientationController({required this.child});

  @override
  State<_OrientationController> createState() => _OrientationControllerState();
}

class _OrientationControllerState extends State<_OrientationController> {
  late bool _autoRotate;

  @override
  void initState() {
    super.initState();
    final settings = context.read<SettingsProvider>();
    _autoRotate = settings.autoRotateEnabled;
    settings.addListener(_onSettingsChanged);
    _apply();
  }

  void _onSettingsChanged() {
    final settings = context.read<SettingsProvider>();
    if (settings.autoRotateEnabled == _autoRotate) return;
    _autoRotate = settings.autoRotateEnabled;
    _apply();
  }

  void _apply() {
    SystemChrome.setPreferredOrientations(
      _autoRotate ? [] : [DeviceOrientation.portraitUp],
    );
  }

  @override
  void dispose() {
    context.read<SettingsProvider>().removeListener(_onSettingsChanged);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.child;
}

class _AccSnapshot {
  const _AccSnapshot({
    required this.textScaler,
    required this.reducedMotion,
    required this.highContrast,
  });

  final TextScaler textScaler;
  final bool reducedMotion;
  final bool highContrast;

  @override
  bool operator ==(Object other) =>
      other is _AccSnapshot &&
      other.textScaler == textScaler &&
      other.reducedMotion == reducedMotion &&
      other.highContrast == highContrast;

  @override
  int get hashCode => Object.hash(textScaler, reducedMotion, highContrast);
}
