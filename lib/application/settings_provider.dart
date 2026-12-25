// Flutter imports:
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

// Package imports:
import 'package:injectable/injectable.dart';
import 'package:streaming_shared_preferences/streaming_shared_preferences.dart';

// Project imports:
import 'package:turna/application/grammar_review_provider.dart';
import 'package:turna/application/srs_provider.dart';
import 'package:turna/application/update/remote_config_store.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/auth/local_user.dart';
import 'package:turna/service/locator.dart';

/// App-wide user settings that need to persist across launches.
///
/// Uses [AppPrefs] / StreamingSharedPreferences under the hood and exposes
/// a [ChangeNotifier] API so the UI can react instantly.
@lazySingleton
class SettingsProvider extends ChangeNotifier {
  final AppPrefs _appPrefs;

  bool _soundEffectsEnabled = true;
  bool _hapticFeedbackEnabled = true;
  double _ttsSpeed = 1.0;
  bool _ttsFeatureEnabled = false;
  bool _readAloudExercisesEnabled = false;
  bool _dailyReminderEnabled = false;
  int _dailyReminderHour = 19;
  int _dailyReminderMinute = 0;
  bool _autoRotateEnabled = false;
  double _srsDesiredRetention = 0.9;
  bool _hasCustomFsrsWeights = false;
  String _fsrsOptimizedAt = '';
  int _fsrsOptimizedReviews = 0;
  bool _ankiForceDisableJs = false;
  int _reviewBatchSize = 25;

  SettingsProvider(this._appPrefs) {
    _load();
  }

  bool get soundEffectsEnabled => _soundEffectsEnabled;
  bool get hapticFeedbackEnabled => _hapticFeedbackEnabled;
  double get ttsSpeed => _ttsSpeed;

  /// Master gate for read-aloud: opt-in (default off). While off, auto-read
  /// never fires and course management hides the per-course TTS entry; manual
  /// speak buttons keep working. Not reset by "reset learning defaults" —
  /// it gates a feature, not a learning parameter.
  bool get ttsFeatureEnabled => _ttsFeatureEnabled;

  /// Master gate for 跟读 (mic recognition) exercises, ADR 0061: opt-in
  /// (default off). Opt-in because recognition runs through the platform
  /// speech service, which may process audio over the network; the settings
  /// copy says so. While off, read-aloud exercises degrade to listen-only
  /// cards. Not reset by "reset learning defaults".
  bool get readAloudExercisesEnabled => _readAloudExercisesEnabled;

  bool get dailyReminderEnabled => _dailyReminderEnabled;
  int get dailyReminderHour => _dailyReminderHour;
  int get dailyReminderMinute => _dailyReminderMinute;

  /// Screen auto-rotation. false (default) locks portrait; true follows device.
  bool get autoRotateEnabled => _autoRotateEnabled;

  /// FSRS target retention (0.80–0.95). Binary scoring only — not a grade UI.
  double get srsDesiredRetention => _srsDesiredRetention;
  bool get hasCustomFsrsWeights => _hasCustomFsrsWeights;
  String get fsrsOptimizedAt => _fsrsOptimizedAt;
  int get fsrsOptimizedReviews => _fsrsOptimizedReviews;

  /// Force-disable template JS in the Official Anki WebView. Encrypted
  /// decks then show ciphertext. Lite-threshold (shell-only large decks)
  /// died with the Legacy assembler.
  bool get ankiForceDisableJs => _ankiForceDisableJs;

  /// Cards per unified SRS review session (20–30 typical).
  int get reviewBatchSize => _reviewBatchSize;

  TimeOfDay get dailyReminderTime =>
      TimeOfDay(hour: _dailyReminderHour, minute: _dailyReminderMinute);

  /// Reactive preference for the local learner profile (name, avatar, goals).
  Preference<LocalUser> get authUserPreference => _appPrefs.authUser;

  /// Current local learner profile snapshot.
  LocalUser get localUser => _appPrefs.authUser.getValue();

  /// Persists an updated [LocalUser] profile and notifies listeners.
  Future<void> setLocalUser(LocalUser user) async {
    await _appPrefs.setLocalUser(user);
    notifyListeners();
  }

  void _load() {
    _soundEffectsEnabled =
        _readBool(LocalStateKeys.soundEffects, compiledDefault: true);
    _hapticFeedbackEnabled =
        _readBool(LocalStateKeys.haptic, compiledDefault: true);
    _ttsSpeed = _readDouble(LocalStateKeys.ttsSpeed, compiledDefault: 1.0);
    _ttsFeatureEnabled =
        _readBool(LocalStateKeys.ttsFeatureEnabled, compiledDefault: false);
    _readAloudExercisesEnabled = _readBool(
      LocalStateKeys.readAloudExercisesEnabled,
      compiledDefault: false,
    );
    _dailyReminderEnabled =
        _readBool(LocalStateKeys.dailyReminderEnabled, compiledDefault: false);
    _dailyReminderHour =
        _readInt(LocalStateKeys.dailyReminderHour, compiledDefault: 19);
    _dailyReminderMinute =
        _readInt(LocalStateKeys.dailyReminderMinute, compiledDefault: 0);
    _autoRotateEnabled =
        _readBool(LocalStateKeys.autoRotate, compiledDefault: false);
    _srsDesiredRetention = _readDouble(
      LocalStateKeys.srsDesiredRetention,
      compiledDefault: 0.9,
    ).clamp(0.8, 0.95);
    _hasCustomFsrsWeights = _appPrefs.preferences
        .getString(LocalStateKeys.srsFsrsParameters, defaultValue: '')
        .getValue()
        .isNotEmpty;
    _fsrsOptimizedAt = _appPrefs.preferences
        .getString(LocalStateKeys.srsFsrsOptimizedAt, defaultValue: '')
        .getValue();
    _fsrsOptimizedReviews = _appPrefs.preferences
        .getInt(LocalStateKeys.srsFsrsOptimizedReviews, defaultValue: 0)
        .getValue();
    _ankiForceDisableJs =
        _readBool(LocalStateKeys.ankiForceDisableJs, compiledDefault: false);
    final stored =
        _readInt(LocalStateKeys.reviewBatchSize, compiledDefault: 25);
    _reviewBatchSize =
        (stored == 20 || stored == 25 || stored == 30) ? stored : 25;
  }

  // Precedence for compiled settings: explicit local value -> remote default
  // (active signed config) -> compiled default. A value equal to the compiled
  // default only counts as explicit when a setter marker was recorded.
  bool _readBool(String key, {required bool compiledDefault}) {
    final stored = _appPrefs.preferences
        .getBool(key, defaultValue: compiledDefault)
        .getValue();
    if (stored != compiledDefault || _appPrefs.isExplicitlySet(key)) {
      return stored;
    }
    final remote = _remoteDefaultFor(key);
    return remote is bool ? remote : compiledDefault;
  }

  int _readInt(String key, {required int compiledDefault}) {
    final stored = _appPrefs.preferences
        .getInt(key, defaultValue: compiledDefault)
        .getValue();
    if (stored != compiledDefault || _appPrefs.isExplicitlySet(key)) {
      return stored;
    }
    final remote = _remoteDefaultFor(key);
    return remote is int ? remote : compiledDefault;
  }

  double _readDouble(String key, {required double compiledDefault}) {
    final stored = _appPrefs.preferences
        .getDouble(key, defaultValue: compiledDefault)
        .getValue();
    if (stored != compiledDefault || _appPrefs.isExplicitlySet(key)) {
      return stored;
    }
    final remote = _remoteDefaultFor(key);
    return remote is num ? remote.toDouble() : compiledDefault;
  }

  Object? _remoteDefaultFor(String key) {
    if (!getIt.isRegistered<RemoteConfigStore>()) return null;
    return getIt<RemoteConfigStore>().remoteDefault(key);
  }

  /// Current compiled setting value for a remote setting id, used by remote
  /// visibility conditions that compare against a compiled setting.
  Object? compiledValueFor(String id) {
    switch (id) {
      case LocalStateKeys.soundEffects:
        return _soundEffectsEnabled;
      case LocalStateKeys.haptic:
        return _hapticFeedbackEnabled;
      case LocalStateKeys.ttsSpeed:
        return _ttsSpeed;
      case LocalStateKeys.ttsFeatureEnabled:
        return _ttsFeatureEnabled;
      case LocalStateKeys.readAloudExercisesEnabled:
        return _readAloudExercisesEnabled;
      case LocalStateKeys.dailyReminderEnabled:
        return _dailyReminderEnabled;
      case LocalStateKeys.dailyReminderHour:
        return _dailyReminderHour;
      case LocalStateKeys.dailyReminderMinute:
        return _dailyReminderMinute;
      case LocalStateKeys.autoRotate:
        return _autoRotateEnabled;
      case LocalStateKeys.srsDesiredRetention:
        return _srsDesiredRetention;
      case LocalStateKeys.ankiForceDisableJs:
        return _ankiForceDisableJs;
      case LocalStateKeys.reviewBatchSize:
        return _reviewBatchSize;
      default:
        return null;
    }
  }

  /// Re-reads every persisted setting and notifies listeners. Used after a
  /// backup restore so displayed values match the persisted snapshot without
  /// an app restart (PostRestoreReloadRegistry step).
  void reload() {
    _load();
    notifyListeners();
  }

  Future<void> setSoundEffects(bool value) async {
    _soundEffectsEnabled = value;
    await _appPrefs.setBool(LocalStateKeys.soundEffects, value: value);
    notifyListeners();
  }

  Future<void> setHapticFeedback(bool value) async {
    _hapticFeedbackEnabled = value;
    await _appPrefs.setBool(LocalStateKeys.haptic, value: value);
    notifyListeners();
  }

  Future<void> setTtsSpeed(double value) async {
    final clamped = value.clamp(0.5, 2.0);
    _ttsSpeed = clamped;
    await _appPrefs.setDouble(LocalStateKeys.ttsSpeed, clamped);
    notifyListeners();
  }

  Future<void> setTtsFeatureEnabled(bool value) async {
    _ttsFeatureEnabled = value;
    await _appPrefs.setBool(LocalStateKeys.ttsFeatureEnabled, value: value);
    notifyListeners();
  }

  Future<void> setReadAloudExercisesEnabled(bool value) async {
    _readAloudExercisesEnabled = value;
    await _appPrefs.setBool(
      LocalStateKeys.readAloudExercisesEnabled,
      value: value,
    );
    notifyListeners();
  }

  Future<void> setReviewBatchSize(int value) async {
    _reviewBatchSize = (value == 20 || value == 25 || value == 30) ? value : 25;
    await _appPrefs.setInt(LocalStateKeys.reviewBatchSize, _reviewBatchSize);
    notifyListeners();
  }

  Future<void> setDailyReminderEnabled(bool value) async {
    _dailyReminderEnabled = value;
    await _appPrefs.setBool(LocalStateKeys.dailyReminderEnabled, value: value);
    notifyListeners();
  }

  Future<void> setDailyReminderTime(TimeOfDay time) async {
    _dailyReminderHour = time.hour;
    _dailyReminderMinute = time.minute;
    await _appPrefs.setInt(LocalStateKeys.dailyReminderHour, time.hour);
    await _appPrefs.setInt(LocalStateKeys.dailyReminderMinute, time.minute);
    notifyListeners();
  }

  Future<void> setAutoRotateEnabled(bool value) async {
    _autoRotateEnabled = value;
    await _appPrefs.setBool(LocalStateKeys.autoRotate, value: value);
    notifyListeners();
  }

  // ──────────────────────────────────────────────────────────────
  // Per-course smart-TTS settings (keyed by course scope).
  // ──────────────────────────────────────────────────────────────

  /// Whether tapping an option / revealing a card auto-reads it aloud, for
  /// the course identified by [scope] ('' = built-in, 'anki:importId' =
  /// imported deck). Defaults to true (auto-read on).
  bool autoReadOnTapFor(String scope) {
    return _appPrefs.preferences
        .getBool(LocalStateKeys.autoReadOnTapKey(scope), defaultValue: true)
        .getValue();
  }

  Future<void> setAutoReadOnTapFor(String scope, bool value) async {
    await _appPrefs.setBool(LocalStateKeys.autoReadOnTapKey(scope),
        value: value);
    notifyListeners();
  }

  /// BCP-47 base code of the "translation / native" language for the course
  /// identified by [scope]. Used as the TTS fallback voice for plain-Latin
  /// text that is neither the target language nor a detectable non-Latin
  /// script. Defaults to 'en'.
  String nativeLanguageCodeFor(String scope) {
    return _appPrefs.preferences
        .getString(LocalStateKeys.nativeLanguageKey(scope), defaultValue: 'en')
        .getValue();
  }

  Future<void> setNativeLanguageCodeFor(String scope, String value) async {
    await _appPrefs.setString(LocalStateKeys.nativeLanguageKey(scope), value);
    notifyListeners();
  }

  Future<void> setAnkiForceDisableJs(bool value) async {
    _ankiForceDisableJs = value;
    await _appPrefs.setBool(LocalStateKeys.ankiForceDisableJs, value: value);
    notifyListeners();
  }

  Future<void> setSrsDesiredRetention(double value) async {
    final clamped = value.clamp(0.8, 0.95);
    _srsDesiredRetention = clamped;
    await _appPrefs.setDouble(LocalStateKeys.srsDesiredRetention, clamped);
    // Hot-reload FSRS engines without restarting the app. Guarded by
    // isRegistered instead of a swallow-all catch: a scheduling consumer
    // that IS registered but fails must surface, not silently drift.
    if (getIt.isRegistered<SrsProvider>()) {
      getIt<SrsProvider>().setDesiredRetention(clamped);
    }
    if (getIt.isRegistered<GrammarReviewProvider>()) {
      getIt<GrammarReviewProvider>().setDesiredRetention(clamped);
    }
    notifyListeners();
  }

  /// Persist optimized FSRS weights and refresh schedulers.
  ///
  /// DEPRECATED orchestration shim: the transactional implementation lives
  /// in [ApplyFsrsParametersCommand] (both consumers must succeed before
  /// the optimized metadata is written). This shim remains for callers that
  /// only need the display state refreshed and is scheduled for removal
  /// once all call sites use the command.
  Future<void> applyFsrsParameters(
    List<double> parameters, {
    required int reviewCount,
  }) async {
    try {
      await getIt<SrsProvider>().setFsrsParameters(parameters);
      await getIt<GrammarReviewProvider>().setFsrsParameters(parameters);
    } on Object catch (error) {
      throw StateError('FSRS consumers failed to apply parameters: $error');
    }
    final now = DateTime.now().toIso8601String();
    await _appPrefs.setString(LocalStateKeys.srsFsrsOptimizedAt, now);
    await _appPrefs.setInt(LocalStateKeys.srsFsrsOptimizedReviews, reviewCount);
    _hasCustomFsrsWeights = true;
    _fsrsOptimizedAt = now;
    _fsrsOptimizedReviews = reviewCount;
    notifyListeners();
  }

  /// Clear custom FSRS weights. Same transactional note as
  /// [applyFsrsParameters] — prefer [ApplyFsrsParametersCommand].
  Future<void> clearFsrsParameters() async {
    try {
      await getIt<SrsProvider>().setFsrsParameters(null);
      await getIt<GrammarReviewProvider>().setFsrsParameters(null);
    } on Object catch (error) {
      throw StateError('FSRS consumers failed to clear parameters: $error');
    }
    await _appPrefs.setString(LocalStateKeys.srsFsrsParameters, '');
    await _appPrefs.setString(LocalStateKeys.srsFsrsOptimizedAt, '');
    await _appPrefs.setInt(LocalStateKeys.srsFsrsOptimizedReviews, 0);
    _hasCustomFsrsWeights = false;
    _fsrsOptimizedAt = '';
    _fsrsOptimizedReviews = 0;
    notifyListeners();
  }

  /// Restore learning-related prefs to their factory defaults.
  ///
  /// Does **not** change target language, theme, accessibility, sound/haptics,
  /// or lesson progress — only TTS speed, daily reminder, and SRS desired
  /// retention. Orchestration (audio, reminder schedule, Anki limits) lives
  /// in [ResetLearningSettingsCommand] — the provider only owns the prefs.
  Future<void> resetLearningDefaults() async {
    _ttsSpeed = 1.0;
    _dailyReminderEnabled = false;
    _dailyReminderHour = 19;
    _dailyReminderMinute = 0;
    _srsDesiredRetention = 0.9;
    await _appPrefs.setDouble(LocalStateKeys.ttsSpeed, 1.0);
    await _appPrefs.setBool(LocalStateKeys.dailyReminderEnabled, value: false);
    await _appPrefs.setInt(LocalStateKeys.dailyReminderHour, 19);
    await _appPrefs.setInt(LocalStateKeys.dailyReminderMinute, 0);
    await _appPrefs.setDouble(LocalStateKeys.srsDesiredRetention, 0.9);
    if (getIt.isRegistered<SrsProvider>()) {
      getIt<SrsProvider>().setDesiredRetention(0.9);
    }
    if (getIt.isRegistered<GrammarReviewProvider>()) {
      getIt<GrammarReviewProvider>().setDesiredRetention(0.9);
    }
    notifyListeners();
  }

  /// Restore legacy-compatibility (旧版与兼容性) prefs to their factory
  /// defaults. Never deletes user data — only the WebView JS tunable
  /// owned by the compatibility page.
  Future<void> resetLegacyCompatibilityDefaults() async {
    _ankiForceDisableJs = false;
    await _appPrefs.setBool(LocalStateKeys.ankiForceDisableJs, value: false);
    notifyListeners();
  }

  /// Lightweight helper so other controllers don't have to import
  /// [HapticFeedback] directly or repeat the enabled-check.
  void triggerHaptic(HapticFeedbackType type) {
    if (!_hapticFeedbackEnabled) return;
    switch (type) {
      case HapticFeedbackType.light:
        HapticFeedback.lightImpact();
      case HapticFeedbackType.medium:
        HapticFeedback.mediumImpact();
      case HapticFeedbackType.heavy:
        HapticFeedback.heavyImpact();
    }
  }
}

enum HapticFeedbackType { light, medium, heavy }
