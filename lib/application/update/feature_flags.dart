import 'package:flutter/foundation.dart';
import 'package:turna/application/update/remote_config_store.dart';

/// UI-facing feature flags backed by signed remote config.
///
/// Wraps [RemoteConfigStore] and forwards its notifications so widgets using
/// `Provider`/`ListenableBuilder` rebuild when remote flags reload. Defaults
/// preserve current shipped behavior when a flag is not defined remotely.
class FeatureFlags extends ChangeNotifier {
  FeatureFlags({
    required RemoteConfigStore store,
    this.defaultSecondsPerItem = 10,
  }) : _store = store {
    _store.addListener(_onStoreChanged);
  }

  static const String homeBannerFlagId = 'home.banner.enabled';
  static const String aiPracticeFlagId = 'play.aiPractice.enabled';
  static const String dailyChallengeFlagId = 'play.dailyChallenge.enabled';
  static const String secondsPerItemFlagId = 'learning.secondsPerItem';

  final RemoteConfigStore _store;
  final int defaultSecondsPerItem;
  bool _disposed = false;

  /// `home.banner.enabled` (default `true`).
  bool get homeBannerEnabled =>
      _store.flagBool(homeBannerFlagId, fallback: true);

  /// `play.aiPractice.enabled` (default `true`).
  bool get aiPracticeEnabled =>
      _store.flagBool(aiPracticeFlagId, fallback: true);

  /// `play.dailyChallenge.enabled` (default `true`).
  bool get dailyChallengeEnabled =>
      _store.flagBool(dailyChallengeFlagId, fallback: true);

  /// `learning.secondsPerItem` clamped to 5..60 (default `defaultSecondsPerItem`,
  /// which defaults to `10` matching `play_hub_page.dart` `_secondsPerItem`).
  int get secondsPerItem =>
      (_store.flagInt(secondsPerItemFlagId) ?? defaultSecondsPerItem)
          .clamp(5, 60);

  bool flagBool(String id, {bool fallback = false}) =>
      _store.flagBool(id, fallback: fallback);

  int? flagInt(String id) => _store.flagInt(id);

  double? flagDouble(String id) => _store.flagDouble(id);

  void _onStoreChanged() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _store.removeListener(_onStoreChanged);
    super.dispose();
  }
}
