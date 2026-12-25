// dart format width=80
// GENERATED CODE - DO NOT MODIFY BY HAND

// **************************************************************************
// AutoRouterGenerator
// **************************************************************************

// ignore_for_file: type=lint
// coverage:ignore-file

// ignore_for_file: no_leading_underscores_for_library_prefixes

import 'dart:async' as _i58;

import 'package:auto_route/auto_route.dart' as _i53;
import 'package:collection/collection.dart' as _i79;
import 'package:flutter/foundation.dart' as _i60;
import 'package:flutter/material.dart' as _i54;
import 'package:turna/application/ai/ai_hint_provider.dart' as _i56;
import 'package:turna/application/ai/ai_tutor_chat_provider.dart' as _i57;
import 'package:turna/application/anki_official/engine/official_anki_engine.dart'
    as _i65;
import 'package:turna/application/anki_official/official_anki_paths.dart'
    as _i63;
import 'package:turna/application/anki_official/render/official_anki_render_facade.dart'
    as _i67;
import 'package:turna/application/anki_official/render/official_anki_render_state.dart'
    as _i68;
import 'package:turna/application/anki_official/stats/official_anki_source_aware_stats.dart'
    as _i59;
import 'package:turna/application/anki_official/storage/official_anki_database.dart'
    as _i62;
import 'package:turna/application/diagnostics/cache_diagnostics_registry.dart'
    as _i70;
import 'package:turna/application/diagnostics/runtime_memory_snapshot.dart'
    as _i71;
import 'package:turna/application/maintenance/database_doctor_service.dart'
    as _i66;
import 'package:turna/application/maintenance/official_anki_ghost_purge_service.dart'
    as _i74;
import 'package:turna/application/maintenance/official_storage_optimize_service.dart'
    as _i72;
import 'package:turna/application/maintenance/storage_inventory_service.dart'
    as _i64;
import 'package:turna/application/review/review_ledger_resolver.dart' as _i76;
import 'package:turna/application/review_progress_provider.dart' as _i69;
import 'package:turna/application/settings/app_build_info.dart' as _i55;
import 'package:turna/domain/course/mistake_entry.dart' as _i61;
import 'package:turna/domain/review/recall_outcome.dart' as _i77;
import 'package:turna/domain/review/review_item.dart' as _i75;
import 'package:turna/domain/review/review_ledger.dart' as _i78;
import 'package:turna/views/ai/ai_api_config_page.dart' as _i7;
import 'package:turna/views/ai/ai_diagnosis_page.dart' as _i8;
import 'package:turna/views/ai/ai_feature_guide_page.dart' as _i9;
import 'package:turna/views/ai/ai_hint_chat_page.dart' as _i10;
import 'package:turna/views/ai/ai_hub_page.dart' as _i11;
import 'package:turna/views/ai/ai_practice_detail_page.dart' as _i12;
import 'package:turna/views/ai/ai_practice_library_page.dart' as _i13;
import 'package:turna/views/ai/ai_practice_run_page.dart' as _i14;
import 'package:turna/views/ai/ai_saved_list_page.dart' as _i15;
import 'package:turna/views/ai/ai_tutor_chat_page.dart' as _i16;
import 'package:turna/views/ai/textbook/textbook_import_page.dart' as _i49;
import 'package:turna/views/anki/anki_card_browser_page.dart' as _i17;
import 'package:turna/views/anki/anki_deck_stats_page.dart' as _i18;
import 'package:turna/views/anki/anki_import_page.dart' as _i19;
import 'package:turna/views/anki/anki_review_page.dart' as _i20;
import 'package:turna/views/anki/anki_review_session_page.dart' as _i21;
import 'package:turna/views/anki_official/official_anki_repair_center_page.dart'
    as _i38;
import 'package:turna/views/anki_official/official_anki_reviewer_page.dart'
    as _i39;
import 'package:turna/views/courses/course_management_page.dart' as _i24;
import 'package:turna/views/dictionary/dictionary_page.dart' as _i27;
import 'package:turna/views/feature/remote_feature_page.dart' as _i42;
import 'package:turna/views/home/home_page.dart' as _i29;
import 'package:turna/views/lesson/new_lesson_page.dart' as _i37;
import 'package:turna/views/play/daily_challenge_page.dart' as _i25;
import 'package:turna/views/play/weak_words_page.dart' as _i52;
import 'package:turna/views/profile/achievements_page.dart' as _i5;
import 'package:turna/views/review/grammar_review_page.dart' as _i28;
import 'package:turna/views/review/learning_insights_page.dart' as _i30;
import 'package:turna/views/review/mistake_dashboard_page.dart' as _i32;
import 'package:turna/views/review/mistake_detail_page.dart' as _i33;
import 'package:turna/views/review/mistake_list_page.dart' as _i34;
import 'package:turna/views/review/mistake_practice_page.dart' as _i35;
import 'package:turna/views/review/mistake_review_page.dart' as _i36;
import 'package:turna/views/review/review_progress_page.dart' as _i43;
import 'package:turna/views/review/review_source_detail_page.dart' as _i44;
import 'package:turna/views/review/srs_review_page.dart' as _i46;
import 'package:turna/views/review/unified_review_page.dart' as _i51;
import 'package:turna/views/settings/about_turna_page.dart' as _i2;
import 'package:turna/views/settings/avatar_rings_page.dart' as _i23;
import 'package:turna/views/settings/pages/about_settings_page.dart' as _i1;
import 'package:turna/views/settings/pages/accessibility_settings_page.dart'
    as _i3;
import 'package:turna/views/settings/pages/account_settings_page.dart' as _i4;
import 'package:turna/views/settings/pages/advanced_settings_page.dart' as _i6;
import 'package:turna/views/settings/pages/appearance_sound_settings_page.dart'
    as _i22;
import 'package:turna/views/settings/pages/data_backup_settings_page.dart'
    as _i26;
import 'package:turna/views/settings/pages/learning_settings_page.dart' as _i31;
import 'package:turna/views/settings/privacy_details_page.dart' as _i40;
import 'package:turna/views/settings/remote_backup_page.dart' as _i41;
import 'package:turna/views/settings/storage_category_items_page.dart' as _i73;
import 'package:turna/views/settings/storage_diagnostics_page.dart' as _i47;
import 'package:turna/views/settings/system_health_page.dart' as _i48;
import 'package:turna/views/settings/transparency_log_page.dart' as _i50;
import 'package:turna/views/splash/splash_page.dart' as _i45;

/// generated route for
/// [_i1.AboutSettingsPage]
class AboutSettingsRoute extends _i53.PageRouteInfo<void> {
  const AboutSettingsRoute({List<_i53.PageRouteInfo>? children})
      : super(AboutSettingsRoute.name, initialChildren: children);

  static const String name = 'AboutSettingsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i1.AboutSettingsPage();
    },
  );
}

/// generated route for
/// [_i2.AboutTurnaPage]
class AboutTurnaRoute extends _i53.PageRouteInfo<AboutTurnaRouteArgs> {
  AboutTurnaRoute({
    _i54.Key? key,
    _i55.AppBuildInfo? buildInfo,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          AboutTurnaRoute.name,
          args: AboutTurnaRouteArgs(key: key, buildInfo: buildInfo),
          initialChildren: children,
        );

  static const String name = 'AboutTurnaRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<AboutTurnaRouteArgs>(
        orElse: () => const AboutTurnaRouteArgs(),
      );
      return _i2.AboutTurnaPage(key: args.key, buildInfo: args.buildInfo);
    },
  );
}

class AboutTurnaRouteArgs {
  const AboutTurnaRouteArgs({this.key, this.buildInfo});

  final _i54.Key? key;

  final _i55.AppBuildInfo? buildInfo;

  @override
  String toString() {
    return 'AboutTurnaRouteArgs{key: $key, buildInfo: $buildInfo}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! AboutTurnaRouteArgs) return false;
    return key == other.key && buildInfo == other.buildInfo;
  }

  @override
  int get hashCode => key.hashCode ^ buildInfo.hashCode;
}

/// generated route for
/// [_i3.AccessibilitySettingsPage]
class AccessibilitySettingsRoute extends _i53.PageRouteInfo<void> {
  const AccessibilitySettingsRoute({List<_i53.PageRouteInfo>? children})
      : super(AccessibilitySettingsRoute.name, initialChildren: children);

  static const String name = 'AccessibilitySettingsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i3.AccessibilitySettingsPage();
    },
  );
}

/// generated route for
/// [_i4.AccountSettingsPage]
class AccountSettingsRoute extends _i53.PageRouteInfo<void> {
  const AccountSettingsRoute({List<_i53.PageRouteInfo>? children})
      : super(AccountSettingsRoute.name, initialChildren: children);

  static const String name = 'AccountSettingsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i4.AccountSettingsPage();
    },
  );
}

/// generated route for
/// [_i5.AchievementsPage]
class AchievementsRoute extends _i53.PageRouteInfo<void> {
  const AchievementsRoute({List<_i53.PageRouteInfo>? children})
      : super(AchievementsRoute.name, initialChildren: children);

  static const String name = 'AchievementsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i5.AchievementsPage();
    },
  );
}

/// generated route for
/// [_i6.AdvancedSettingsPage]
class AdvancedSettingsRoute extends _i53.PageRouteInfo<void> {
  const AdvancedSettingsRoute({List<_i53.PageRouteInfo>? children})
      : super(AdvancedSettingsRoute.name, initialChildren: children);

  static const String name = 'AdvancedSettingsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i6.AdvancedSettingsPage();
    },
  );
}

/// generated route for
/// [_i7.AiApiConfigPage]
class AiApiConfigRoute extends _i53.PageRouteInfo<void> {
  const AiApiConfigRoute({List<_i53.PageRouteInfo>? children})
      : super(AiApiConfigRoute.name, initialChildren: children);

  static const String name = 'AiApiConfigRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i7.AiApiConfigPage();
    },
  );
}

/// generated route for
/// [_i8.AiDiagnosisPage]
class AiDiagnosisRoute extends _i53.PageRouteInfo<void> {
  const AiDiagnosisRoute({List<_i53.PageRouteInfo>? children})
      : super(AiDiagnosisRoute.name, initialChildren: children);

  static const String name = 'AiDiagnosisRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i8.AiDiagnosisPage();
    },
  );
}

/// generated route for
/// [_i9.AiFeatureGuidePage]
class AiFeatureGuideRoute extends _i53.PageRouteInfo<void> {
  const AiFeatureGuideRoute({List<_i53.PageRouteInfo>? children})
      : super(AiFeatureGuideRoute.name, initialChildren: children);

  static const String name = 'AiFeatureGuideRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i9.AiFeatureGuidePage();
    },
  );
}

/// generated route for
/// [_i10.AiHintChatPage]
class AiHintChatRoute extends _i53.PageRouteInfo<AiHintChatRouteArgs> {
  AiHintChatRoute({
    _i54.Key? key,
    _i56.AiQuestionContext? context,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          AiHintChatRoute.name,
          args: AiHintChatRouteArgs(key: key, context: context),
          initialChildren: children,
        );

  static const String name = 'AiHintChatRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<AiHintChatRouteArgs>(
        orElse: () => const AiHintChatRouteArgs(),
      );
      return _i10.AiHintChatPage(key: args.key, context: args.context);
    },
  );
}

class AiHintChatRouteArgs {
  const AiHintChatRouteArgs({this.key, this.context});

  final _i54.Key? key;

  final _i56.AiQuestionContext? context;

  @override
  String toString() {
    return 'AiHintChatRouteArgs{key: $key, context: $context}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! AiHintChatRouteArgs) return false;
    return key == other.key && context == other.context;
  }

  @override
  int get hashCode => key.hashCode ^ context.hashCode;
}

/// generated route for
/// [_i11.AiHubPage]
class AiHubRoute extends _i53.PageRouteInfo<void> {
  const AiHubRoute({List<_i53.PageRouteInfo>? children})
      : super(AiHubRoute.name, initialChildren: children);

  static const String name = 'AiHubRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i11.AiHubPage();
    },
  );
}

/// generated route for
/// [_i12.AiPracticeDetailPage]
class AiPracticeDetailRoute
    extends _i53.PageRouteInfo<AiPracticeDetailRouteArgs> {
  AiPracticeDetailRoute({
    _i54.Key? key,
    required String courseId,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          AiPracticeDetailRoute.name,
          args: AiPracticeDetailRouteArgs(key: key, courseId: courseId),
          initialChildren: children,
        );

  static const String name = 'AiPracticeDetailRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<AiPracticeDetailRouteArgs>();
      return _i12.AiPracticeDetailPage(key: args.key, courseId: args.courseId);
    },
  );
}

class AiPracticeDetailRouteArgs {
  const AiPracticeDetailRouteArgs({this.key, required this.courseId});

  final _i54.Key? key;

  final String courseId;

  @override
  String toString() {
    return 'AiPracticeDetailRouteArgs{key: $key, courseId: $courseId}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! AiPracticeDetailRouteArgs) return false;
    return key == other.key && courseId == other.courseId;
  }

  @override
  int get hashCode => key.hashCode ^ courseId.hashCode;
}

/// generated route for
/// [_i13.AiPracticeLibraryPage]
class AiPracticeLibraryRoute extends _i53.PageRouteInfo<void> {
  const AiPracticeLibraryRoute({List<_i53.PageRouteInfo>? children})
      : super(AiPracticeLibraryRoute.name, initialChildren: children);

  static const String name = 'AiPracticeLibraryRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i13.AiPracticeLibraryPage();
    },
  );
}

/// generated route for
/// [_i14.AiPracticeRunPage]
class AiPracticeRunRoute extends _i53.PageRouteInfo<AiPracticeRunRouteArgs> {
  AiPracticeRunRoute({
    _i54.Key? key,
    required String practiceId,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          AiPracticeRunRoute.name,
          args: AiPracticeRunRouteArgs(key: key, practiceId: practiceId),
          initialChildren: children,
        );

  static const String name = 'AiPracticeRunRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<AiPracticeRunRouteArgs>();
      return _i14.AiPracticeRunPage(key: args.key, practiceId: args.practiceId);
    },
  );
}

class AiPracticeRunRouteArgs {
  const AiPracticeRunRouteArgs({this.key, required this.practiceId});

  final _i54.Key? key;

  final String practiceId;

  @override
  String toString() {
    return 'AiPracticeRunRouteArgs{key: $key, practiceId: $practiceId}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! AiPracticeRunRouteArgs) return false;
    return key == other.key && practiceId == other.practiceId;
  }

  @override
  int get hashCode => key.hashCode ^ practiceId.hashCode;
}

/// generated route for
/// [_i15.AiSavedListPage]
class AiSavedListRoute extends _i53.PageRouteInfo<void> {
  const AiSavedListRoute({List<_i53.PageRouteInfo>? children})
      : super(AiSavedListRoute.name, initialChildren: children);

  static const String name = 'AiSavedListRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i15.AiSavedListPage();
    },
  );
}

/// generated route for
/// [_i16.AiTutorChatPage]
class AiTutorChatRoute extends _i53.PageRouteInfo<AiTutorChatRouteArgs> {
  AiTutorChatRoute({
    _i54.Key? key,
    _i57.AiTutorChatMode? initialMode,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          AiTutorChatRoute.name,
          args: AiTutorChatRouteArgs(key: key, initialMode: initialMode),
          initialChildren: children,
        );

  static const String name = 'AiTutorChatRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<AiTutorChatRouteArgs>(
        orElse: () => const AiTutorChatRouteArgs(),
      );
      return _i16.AiTutorChatPage(key: args.key, initialMode: args.initialMode);
    },
  );
}

class AiTutorChatRouteArgs {
  const AiTutorChatRouteArgs({this.key, this.initialMode});

  final _i54.Key? key;

  final _i57.AiTutorChatMode? initialMode;

  @override
  String toString() {
    return 'AiTutorChatRouteArgs{key: $key, initialMode: $initialMode}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! AiTutorChatRouteArgs) return false;
    return key == other.key && initialMode == other.initialMode;
  }

  @override
  int get hashCode => key.hashCode ^ initialMode.hashCode;
}

/// generated route for
/// [_i17.AnkiCardBrowserPage]
class AnkiCardBrowserRoute
    extends _i53.PageRouteInfo<AnkiCardBrowserRouteArgs> {
  AnkiCardBrowserRoute({
    _i54.Key? key,
    required String importId,
    required String title,
    String? sectionId,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          AnkiCardBrowserRoute.name,
          args: AnkiCardBrowserRouteArgs(
            key: key,
            importId: importId,
            title: title,
            sectionId: sectionId,
          ),
          initialChildren: children,
        );

  static const String name = 'AnkiCardBrowserRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<AnkiCardBrowserRouteArgs>();
      return _i17.AnkiCardBrowserPage(
        key: args.key,
        importId: args.importId,
        title: args.title,
        sectionId: args.sectionId,
      );
    },
  );
}

class AnkiCardBrowserRouteArgs {
  const AnkiCardBrowserRouteArgs({
    this.key,
    required this.importId,
    required this.title,
    this.sectionId,
  });

  final _i54.Key? key;

  final String importId;

  final String title;

  final String? sectionId;

  @override
  String toString() {
    return 'AnkiCardBrowserRouteArgs{key: $key, importId: $importId, title: $title, sectionId: $sectionId}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! AnkiCardBrowserRouteArgs) return false;
    return key == other.key &&
        importId == other.importId &&
        title == other.title &&
        sectionId == other.sectionId;
  }

  @override
  int get hashCode =>
      key.hashCode ^ importId.hashCode ^ title.hashCode ^ sectionId.hashCode;
}

/// generated route for
/// [_i18.AnkiDeckStatsPage]
class AnkiDeckStatsRoute extends _i53.PageRouteInfo<AnkiDeckStatsRouteArgs> {
  AnkiDeckStatsRoute({
    _i54.Key? key,
    required String importId,
    required String title,
    _i58.Future<_i59.OfficialAnkiSourceAwareStatsSnapshot>? Function(String)?
        statsLoader,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          AnkiDeckStatsRoute.name,
          args: AnkiDeckStatsRouteArgs(
            key: key,
            importId: importId,
            title: title,
            statsLoader: statsLoader,
          ),
          initialChildren: children,
        );

  static const String name = 'AnkiDeckStatsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<AnkiDeckStatsRouteArgs>();
      return _i18.AnkiDeckStatsPage(
        key: args.key,
        importId: args.importId,
        title: args.title,
        statsLoader: args.statsLoader,
      );
    },
  );
}

class AnkiDeckStatsRouteArgs {
  const AnkiDeckStatsRouteArgs({
    this.key,
    required this.importId,
    required this.title,
    this.statsLoader,
  });

  final _i54.Key? key;

  final String importId;

  final String title;

  final _i58.Future<_i59.OfficialAnkiSourceAwareStatsSnapshot>? Function(
    String,
  )? statsLoader;

  @override
  String toString() {
    return 'AnkiDeckStatsRouteArgs{key: $key, importId: $importId, title: $title, statsLoader: $statsLoader}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! AnkiDeckStatsRouteArgs) return false;
    return key == other.key &&
        importId == other.importId &&
        title == other.title;
  }

  @override
  int get hashCode => key.hashCode ^ importId.hashCode ^ title.hashCode;
}

/// generated route for
/// [_i19.AnkiImportPage]
class AnkiImportRoute extends _i53.PageRouteInfo<void> {
  const AnkiImportRoute({List<_i53.PageRouteInfo>? children})
      : super(AnkiImportRoute.name, initialChildren: children);

  static const String name = 'AnkiImportRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i19.AnkiImportPage();
    },
  );
}

/// generated route for
/// [_i20.AnkiReviewPage]
class AnkiReviewRoute extends _i53.PageRouteInfo<void> {
  const AnkiReviewRoute({List<_i53.PageRouteInfo>? children})
      : super(AnkiReviewRoute.name, initialChildren: children);

  static const String name = 'AnkiReviewRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i20.AnkiReviewPage();
    },
  );
}

/// generated route for
/// [_i21.AnkiReviewSessionPage]
class AnkiReviewSessionRoute
    extends _i53.PageRouteInfo<AnkiReviewSessionRouteArgs> {
  AnkiReviewSessionRoute({
    _i60.Key? key,
    String? sectionId,
    bool? officialOwner,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          AnkiReviewSessionRoute.name,
          args: AnkiReviewSessionRouteArgs(
            key: key,
            sectionId: sectionId,
            officialOwner: officialOwner,
          ),
          initialChildren: children,
        );

  static const String name = 'AnkiReviewSessionRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<AnkiReviewSessionRouteArgs>(
        orElse: () => const AnkiReviewSessionRouteArgs(),
      );
      return _i21.AnkiReviewSessionPage(
        key: args.key,
        sectionId: args.sectionId,
        officialOwner: args.officialOwner,
      );
    },
  );
}

class AnkiReviewSessionRouteArgs {
  const AnkiReviewSessionRouteArgs({
    this.key,
    this.sectionId,
    this.officialOwner,
  });

  final _i60.Key? key;

  final String? sectionId;

  final bool? officialOwner;

  @override
  String toString() {
    return 'AnkiReviewSessionRouteArgs{key: $key, sectionId: $sectionId, officialOwner: $officialOwner}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! AnkiReviewSessionRouteArgs) return false;
    return key == other.key &&
        sectionId == other.sectionId &&
        officialOwner == other.officialOwner;
  }

  @override
  int get hashCode =>
      key.hashCode ^ sectionId.hashCode ^ officialOwner.hashCode;
}

/// generated route for
/// [_i22.AppearanceSoundSettingsPage]
class AppearanceSoundSettingsRoute extends _i53.PageRouteInfo<void> {
  const AppearanceSoundSettingsRoute({List<_i53.PageRouteInfo>? children})
      : super(AppearanceSoundSettingsRoute.name, initialChildren: children);

  static const String name = 'AppearanceSoundSettingsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i22.AppearanceSoundSettingsPage();
    },
  );
}

/// generated route for
/// [_i23.AvatarRingsPage]
class AvatarRingsRoute extends _i53.PageRouteInfo<void> {
  const AvatarRingsRoute({List<_i53.PageRouteInfo>? children})
      : super(AvatarRingsRoute.name, initialChildren: children);

  static const String name = 'AvatarRingsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i23.AvatarRingsPage();
    },
  );
}

/// generated route for
/// [_i24.CourseManagementPage]
class CourseManagementRoute
    extends _i53.PageRouteInfo<CourseManagementRouteArgs> {
  CourseManagementRoute({
    _i54.Key? key,
    String? highlightWire,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          CourseManagementRoute.name,
          args: CourseManagementRouteArgs(
            key: key,
            highlightWire: highlightWire,
          ),
          initialChildren: children,
        );

  static const String name = 'CourseManagementRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<CourseManagementRouteArgs>(
        orElse: () => const CourseManagementRouteArgs(),
      );
      return _i24.CourseManagementPage(
        key: args.key,
        highlightWire: args.highlightWire,
      );
    },
  );
}

class CourseManagementRouteArgs {
  const CourseManagementRouteArgs({this.key, this.highlightWire});

  final _i54.Key? key;

  final String? highlightWire;

  @override
  String toString() {
    return 'CourseManagementRouteArgs{key: $key, highlightWire: $highlightWire}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! CourseManagementRouteArgs) return false;
    return key == other.key && highlightWire == other.highlightWire;
  }

  @override
  int get hashCode => key.hashCode ^ highlightWire.hashCode;
}

/// generated route for
/// [_i25.DailyChallengePage]
class DailyChallengeRoute extends _i53.PageRouteInfo<void> {
  const DailyChallengeRoute({List<_i53.PageRouteInfo>? children})
      : super(DailyChallengeRoute.name, initialChildren: children);

  static const String name = 'DailyChallengeRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i25.DailyChallengePage();
    },
  );
}

/// generated route for
/// [_i26.DataBackupSettingsPage]
class DataBackupSettingsRoute extends _i53.PageRouteInfo<void> {
  const DataBackupSettingsRoute({List<_i53.PageRouteInfo>? children})
      : super(DataBackupSettingsRoute.name, initialChildren: children);

  static const String name = 'DataBackupSettingsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i26.DataBackupSettingsPage();
    },
  );
}

/// generated route for
/// [_i27.DictionaryPage]
class DictionaryRoute extends _i53.PageRouteInfo<void> {
  const DictionaryRoute({List<_i53.PageRouteInfo>? children})
      : super(DictionaryRoute.name, initialChildren: children);

  static const String name = 'DictionaryRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i27.DictionaryPage();
    },
  );
}

/// generated route for
/// [_i28.GrammarReviewPage]
class GrammarReviewRoute extends _i53.PageRouteInfo<void> {
  const GrammarReviewRoute({List<_i53.PageRouteInfo>? children})
      : super(GrammarReviewRoute.name, initialChildren: children);

  static const String name = 'GrammarReviewRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i28.GrammarReviewPage();
    },
  );
}

/// generated route for
/// [_i29.HomePage]
class HomeRoute extends _i53.PageRouteInfo<void> {
  const HomeRoute({List<_i53.PageRouteInfo>? children})
      : super(HomeRoute.name, initialChildren: children);

  static const String name = 'HomeRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i29.HomePage();
    },
  );
}

/// generated route for
/// [_i30.LearningInsightsPage]
class LearningInsightsRoute extends _i53.PageRouteInfo<void> {
  const LearningInsightsRoute({List<_i53.PageRouteInfo>? children})
      : super(LearningInsightsRoute.name, initialChildren: children);

  static const String name = 'LearningInsightsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i30.LearningInsightsPage();
    },
  );
}

/// generated route for
/// [_i31.LearningSettingsPage]
class LearningSettingsRoute extends _i53.PageRouteInfo<void> {
  const LearningSettingsRoute({List<_i53.PageRouteInfo>? children})
      : super(LearningSettingsRoute.name, initialChildren: children);

  static const String name = 'LearningSettingsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i31.LearningSettingsPage();
    },
  );
}

/// generated route for
/// [_i6.LegacyCompatibilityPage]
class LegacyCompatibilityRoute extends _i53.PageRouteInfo<void> {
  const LegacyCompatibilityRoute({List<_i53.PageRouteInfo>? children})
      : super(LegacyCompatibilityRoute.name, initialChildren: children);

  static const String name = 'LegacyCompatibilityRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i6.LegacyCompatibilityPage();
    },
  );
}

/// generated route for
/// [_i32.MistakeDashboardPage]
class MistakeDashboardRoute extends _i53.PageRouteInfo<void> {
  const MistakeDashboardRoute({List<_i53.PageRouteInfo>? children})
      : super(MistakeDashboardRoute.name, initialChildren: children);

  static const String name = 'MistakeDashboardRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i32.MistakeDashboardPage();
    },
  );
}

/// generated route for
/// [_i33.MistakeDetailPage]
class MistakeDetailRoute extends _i53.PageRouteInfo<MistakeDetailRouteArgs> {
  MistakeDetailRoute({
    _i54.Key? key,
    required _i61.MistakeEntry entry,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          MistakeDetailRoute.name,
          args: MistakeDetailRouteArgs(key: key, entry: entry),
          initialChildren: children,
        );

  static const String name = 'MistakeDetailRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<MistakeDetailRouteArgs>();
      return _i33.MistakeDetailPage(key: args.key, entry: args.entry);
    },
  );
}

class MistakeDetailRouteArgs {
  const MistakeDetailRouteArgs({this.key, required this.entry});

  final _i54.Key? key;

  final _i61.MistakeEntry entry;

  @override
  String toString() {
    return 'MistakeDetailRouteArgs{key: $key, entry: $entry}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! MistakeDetailRouteArgs) return false;
    return key == other.key && entry == other.entry;
  }

  @override
  int get hashCode => key.hashCode ^ entry.hashCode;
}

/// generated route for
/// [_i34.MistakeListPage]
class MistakeListRoute extends _i53.PageRouteInfo<void> {
  const MistakeListRoute({List<_i53.PageRouteInfo>? children})
      : super(MistakeListRoute.name, initialChildren: children);

  static const String name = 'MistakeListRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i34.MistakeListPage();
    },
  );
}

/// generated route for
/// [_i35.MistakePracticePage]
class MistakePracticeRoute
    extends _i53.PageRouteInfo<MistakePracticeRouteArgs> {
  MistakePracticeRoute({
    _i54.Key? key,
    required _i61.MistakeEntry entry,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          MistakePracticeRoute.name,
          args: MistakePracticeRouteArgs(key: key, entry: entry),
          initialChildren: children,
        );

  static const String name = 'MistakePracticeRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<MistakePracticeRouteArgs>();
      return _i35.MistakePracticePage(key: args.key, entry: args.entry);
    },
  );
}

class MistakePracticeRouteArgs {
  const MistakePracticeRouteArgs({this.key, required this.entry});

  final _i54.Key? key;

  final _i61.MistakeEntry entry;

  @override
  String toString() {
    return 'MistakePracticeRouteArgs{key: $key, entry: $entry}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! MistakePracticeRouteArgs) return false;
    return key == other.key && entry == other.entry;
  }

  @override
  int get hashCode => key.hashCode ^ entry.hashCode;
}

/// generated route for
/// [_i36.MistakeReviewPage]
class MistakeReviewRoute extends _i53.PageRouteInfo<void> {
  const MistakeReviewRoute({List<_i53.PageRouteInfo>? children})
      : super(MistakeReviewRoute.name, initialChildren: children);

  static const String name = 'MistakeReviewRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i36.MistakeReviewPage();
    },
  );
}

/// generated route for
/// [_i37.NewLessonPage]
class NewLessonRoute extends _i53.PageRouteInfo<NewLessonRouteArgs> {
  NewLessonRoute({
    _i54.Key? key,
    required String lessonId,
    String? subLessonId,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          NewLessonRoute.name,
          args: NewLessonRouteArgs(
            key: key,
            lessonId: lessonId,
            subLessonId: subLessonId,
          ),
          initialChildren: children,
        );

  static const String name = 'NewLessonRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<NewLessonRouteArgs>();
      return _i37.NewLessonPage(
        key: args.key,
        lessonId: args.lessonId,
        subLessonId: args.subLessonId,
      );
    },
  );
}

class NewLessonRouteArgs {
  const NewLessonRouteArgs({
    this.key,
    required this.lessonId,
    this.subLessonId,
  });

  final _i54.Key? key;

  final String lessonId;

  final String? subLessonId;

  @override
  String toString() {
    return 'NewLessonRouteArgs{key: $key, lessonId: $lessonId, subLessonId: $subLessonId}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! NewLessonRouteArgs) return false;
    return key == other.key &&
        lessonId == other.lessonId &&
        subLessonId == other.subLessonId;
  }

  @override
  int get hashCode => key.hashCode ^ lessonId.hashCode ^ subLessonId.hashCode;
}

/// generated route for
/// [_i38.OfficialAnkiRepairCenterPage]
class OfficialAnkiRepairCenterRoute
    extends _i53.PageRouteInfo<OfficialAnkiRepairCenterRouteArgs> {
  OfficialAnkiRepairCenterRoute({
    _i54.Key? key,
    _i62.OfficialAnkiDatabase? catalog,
    _i63.OfficialAnkiPaths? paths,
    _i64.StorageInventoryService? scanner,
    _i65.OfficialAnkiEngine? engine,
    _i66.DatabaseDoctorService? doctor,
    _i58.Future<void> Function(String)? onContinueImport,
    _i58.Future<void> Function(String)? onDiscardImport,
    _i58.Future<void> Function(String)? onRetryCleanup,
    _i58.Future<void> Function(String)? onDeleteQuarantine,
    _i58.Future<void> Function(String)? onExportDiagnostics,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          OfficialAnkiRepairCenterRoute.name,
          args: OfficialAnkiRepairCenterRouteArgs(
            key: key,
            catalog: catalog,
            paths: paths,
            scanner: scanner,
            engine: engine,
            doctor: doctor,
            onContinueImport: onContinueImport,
            onDiscardImport: onDiscardImport,
            onRetryCleanup: onRetryCleanup,
            onDeleteQuarantine: onDeleteQuarantine,
            onExportDiagnostics: onExportDiagnostics,
          ),
          initialChildren: children,
        );

  static const String name = 'OfficialAnkiRepairCenterRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<OfficialAnkiRepairCenterRouteArgs>(
        orElse: () => const OfficialAnkiRepairCenterRouteArgs(),
      );
      return _i38.OfficialAnkiRepairCenterPage(
        key: args.key,
        catalog: args.catalog,
        paths: args.paths,
        scanner: args.scanner,
        engine: args.engine,
        doctor: args.doctor,
        onContinueImport: args.onContinueImport,
        onDiscardImport: args.onDiscardImport,
        onRetryCleanup: args.onRetryCleanup,
        onDeleteQuarantine: args.onDeleteQuarantine,
        onExportDiagnostics: args.onExportDiagnostics,
      );
    },
  );
}

class OfficialAnkiRepairCenterRouteArgs {
  const OfficialAnkiRepairCenterRouteArgs({
    this.key,
    this.catalog,
    this.paths,
    this.scanner,
    this.engine,
    this.doctor,
    this.onContinueImport,
    this.onDiscardImport,
    this.onRetryCleanup,
    this.onDeleteQuarantine,
    this.onExportDiagnostics,
  });

  final _i54.Key? key;

  final _i62.OfficialAnkiDatabase? catalog;

  final _i63.OfficialAnkiPaths? paths;

  final _i64.StorageInventoryService? scanner;

  final _i65.OfficialAnkiEngine? engine;

  final _i66.DatabaseDoctorService? doctor;

  final _i58.Future<void> Function(String)? onContinueImport;

  final _i58.Future<void> Function(String)? onDiscardImport;

  final _i58.Future<void> Function(String)? onRetryCleanup;

  final _i58.Future<void> Function(String)? onDeleteQuarantine;

  final _i58.Future<void> Function(String)? onExportDiagnostics;

  @override
  String toString() {
    return 'OfficialAnkiRepairCenterRouteArgs{key: $key, catalog: $catalog, paths: $paths, scanner: $scanner, engine: $engine, doctor: $doctor, onContinueImport: $onContinueImport, onDiscardImport: $onDiscardImport, onRetryCleanup: $onRetryCleanup, onDeleteQuarantine: $onDeleteQuarantine, onExportDiagnostics: $onExportDiagnostics}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! OfficialAnkiRepairCenterRouteArgs) return false;
    return key == other.key &&
        catalog == other.catalog &&
        paths == other.paths &&
        scanner == other.scanner &&
        engine == other.engine &&
        doctor == other.doctor;
  }

  @override
  int get hashCode =>
      key.hashCode ^
      catalog.hashCode ^
      paths.hashCode ^
      scanner.hashCode ^
      engine.hashCode ^
      doctor.hashCode;
}

/// generated route for
/// [_i39.OfficialAnkiReviewerPage]
class OfficialAnkiReviewerRoute
    extends _i53.PageRouteInfo<OfficialAnkiReviewerRouteArgs> {
  OfficialAnkiReviewerRoute({
    _i60.Key? key,
    required String sourceId,
    required int cardId,
    required _i63.OfficialAnkiPaths paths,
    _i67.OfficialAnkiRenderFacade? facade,
    _i68.OfficialAnkiReviewerController? controller,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          OfficialAnkiReviewerRoute.name,
          args: OfficialAnkiReviewerRouteArgs(
            key: key,
            sourceId: sourceId,
            cardId: cardId,
            paths: paths,
            facade: facade,
            controller: controller,
          ),
          initialChildren: children,
        );

  static const String name = 'OfficialAnkiReviewerRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<OfficialAnkiReviewerRouteArgs>();
      return _i39.OfficialAnkiReviewerPage(
        key: args.key,
        sourceId: args.sourceId,
        cardId: args.cardId,
        paths: args.paths,
        facade: args.facade,
        controller: args.controller,
      );
    },
  );
}

class OfficialAnkiReviewerRouteArgs {
  const OfficialAnkiReviewerRouteArgs({
    this.key,
    required this.sourceId,
    required this.cardId,
    required this.paths,
    this.facade,
    this.controller,
  });

  final _i60.Key? key;

  final String sourceId;

  final int cardId;

  final _i63.OfficialAnkiPaths paths;

  final _i67.OfficialAnkiRenderFacade? facade;

  final _i68.OfficialAnkiReviewerController? controller;

  @override
  String toString() {
    return 'OfficialAnkiReviewerRouteArgs{key: $key, sourceId: $sourceId, cardId: $cardId, paths: $paths, facade: $facade, controller: $controller}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! OfficialAnkiReviewerRouteArgs) return false;
    return key == other.key &&
        sourceId == other.sourceId &&
        cardId == other.cardId &&
        paths == other.paths &&
        facade == other.facade &&
        controller == other.controller;
  }

  @override
  int get hashCode =>
      key.hashCode ^
      sourceId.hashCode ^
      cardId.hashCode ^
      paths.hashCode ^
      facade.hashCode ^
      controller.hashCode;
}

/// generated route for
/// [_i40.PrivacyDetailsPage]
class PrivacyDetailsRoute extends _i53.PageRouteInfo<void> {
  const PrivacyDetailsRoute({List<_i53.PageRouteInfo>? children})
      : super(PrivacyDetailsRoute.name, initialChildren: children);

  static const String name = 'PrivacyDetailsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i40.PrivacyDetailsPage();
    },
  );
}

/// generated route for
/// [_i41.RemoteBackupPage]
class RemoteBackupRoute extends _i53.PageRouteInfo<void> {
  const RemoteBackupRoute({List<_i53.PageRouteInfo>? children})
      : super(RemoteBackupRoute.name, initialChildren: children);

  static const String name = 'RemoteBackupRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i41.RemoteBackupPage();
    },
  );
}

/// generated route for
/// [_i42.RemoteFeaturePage]
class RemoteFeatureRoute extends _i53.PageRouteInfo<RemoteFeatureRouteArgs> {
  RemoteFeatureRoute({
    _i54.Key? key,
    required String bundleId,
    required String pageId,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          RemoteFeatureRoute.name,
          args: RemoteFeatureRouteArgs(
            key: key,
            bundleId: bundleId,
            pageId: pageId,
          ),
          initialChildren: children,
        );

  static const String name = 'RemoteFeatureRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<RemoteFeatureRouteArgs>();
      return _i42.RemoteFeaturePage(
        key: args.key,
        bundleId: args.bundleId,
        pageId: args.pageId,
      );
    },
  );
}

class RemoteFeatureRouteArgs {
  const RemoteFeatureRouteArgs({
    this.key,
    required this.bundleId,
    required this.pageId,
  });

  final _i54.Key? key;

  final String bundleId;

  final String pageId;

  @override
  String toString() {
    return 'RemoteFeatureRouteArgs{key: $key, bundleId: $bundleId, pageId: $pageId}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! RemoteFeatureRouteArgs) return false;
    return key == other.key &&
        bundleId == other.bundleId &&
        pageId == other.pageId;
  }

  @override
  int get hashCode => key.hashCode ^ bundleId.hashCode ^ pageId.hashCode;
}

/// generated route for
/// [_i43.ReviewProgressPage]
class ReviewProgressRoute extends _i53.PageRouteInfo<void> {
  const ReviewProgressRoute({List<_i53.PageRouteInfo>? children})
      : super(ReviewProgressRoute.name, initialChildren: children);

  static const String name = 'ReviewProgressRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i43.ReviewProgressPage();
    },
  );
}

/// generated route for
/// [_i44.ReviewSourceDetailPage]
class ReviewSourceDetailRoute
    extends _i53.PageRouteInfo<ReviewSourceDetailRouteArgs> {
  ReviewSourceDetailRoute({
    _i54.Key? key,
    required _i69.ReviewSource source,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          ReviewSourceDetailRoute.name,
          args: ReviewSourceDetailRouteArgs(key: key, source: source),
          initialChildren: children,
        );

  static const String name = 'ReviewSourceDetailRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<ReviewSourceDetailRouteArgs>();
      return _i44.ReviewSourceDetailPage(key: args.key, source: args.source);
    },
  );
}

class ReviewSourceDetailRouteArgs {
  const ReviewSourceDetailRouteArgs({this.key, required this.source});

  final _i54.Key? key;

  final _i69.ReviewSource source;

  @override
  String toString() {
    return 'ReviewSourceDetailRouteArgs{key: $key, source: $source}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! ReviewSourceDetailRouteArgs) return false;
    return key == other.key && source == other.source;
  }

  @override
  int get hashCode => key.hashCode ^ source.hashCode;
}

/// generated route for
/// [_i45.SplashPage]
class SplashRoute extends _i53.PageRouteInfo<void> {
  const SplashRoute({List<_i53.PageRouteInfo>? children})
      : super(SplashRoute.name, initialChildren: children);

  static const String name = 'SplashRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i45.SplashPage();
    },
  );
}

/// generated route for
/// [_i46.SrsReviewPage]
class SrsReviewRoute extends _i53.PageRouteInfo<void> {
  const SrsReviewRoute({List<_i53.PageRouteInfo>? children})
      : super(SrsReviewRoute.name, initialChildren: children);

  static const String name = 'SrsReviewRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i46.SrsReviewPage();
    },
  );
}

/// generated route for
/// [_i47.StorageDiagnosticsPage]
class StorageDiagnosticsRoute
    extends _i53.PageRouteInfo<StorageDiagnosticsRouteArgs> {
  StorageDiagnosticsRoute({
    _i54.Key? key,
    _i64.StorageInventoryService? scanner,
    _i70.CacheDiagnosticsRegistry? cacheRegistry,
    _i58.Future<_i71.RuntimeMemorySnapshot> Function()? memorySampler,
    _i58.Future<_i72.OfficialStorageOptimizeResult> Function({
      required bool force,
    })? optimizeDatabases,
    _i58.Future<List<_i73.StorageDeletableItem>> Function()?
        listOfficialSources,
    _i58.Future<bool> Function(String)? uninstall,
    _i58.Future<_i74.OfficialAnkiGhostPurgeResult> Function()?
        forcePurgeOfficial,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          StorageDiagnosticsRoute.name,
          args: StorageDiagnosticsRouteArgs(
            key: key,
            scanner: scanner,
            cacheRegistry: cacheRegistry,
            memorySampler: memorySampler,
            optimizeDatabases: optimizeDatabases,
            listOfficialSources: listOfficialSources,
            uninstall: uninstall,
            forcePurgeOfficial: forcePurgeOfficial,
          ),
          initialChildren: children,
        );

  static const String name = 'StorageDiagnosticsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<StorageDiagnosticsRouteArgs>(
        orElse: () => const StorageDiagnosticsRouteArgs(),
      );
      return _i47.StorageDiagnosticsPage(
        key: args.key,
        scanner: args.scanner,
        cacheRegistry: args.cacheRegistry,
        memorySampler: args.memorySampler,
        optimizeDatabases: args.optimizeDatabases,
        listOfficialSources: args.listOfficialSources,
        uninstall: args.uninstall,
        forcePurgeOfficial: args.forcePurgeOfficial,
      );
    },
  );
}

class StorageDiagnosticsRouteArgs {
  const StorageDiagnosticsRouteArgs({
    this.key,
    this.scanner,
    this.cacheRegistry,
    this.memorySampler,
    this.optimizeDatabases,
    this.listOfficialSources,
    this.uninstall,
    this.forcePurgeOfficial,
  });

  final _i54.Key? key;

  final _i64.StorageInventoryService? scanner;

  final _i70.CacheDiagnosticsRegistry? cacheRegistry;

  final _i58.Future<_i71.RuntimeMemorySnapshot> Function()? memorySampler;

  final _i58.Future<_i72.OfficialStorageOptimizeResult> Function({
    required bool force,
  })? optimizeDatabases;

  final _i58.Future<List<_i73.StorageDeletableItem>> Function()?
      listOfficialSources;

  final _i58.Future<bool> Function(String)? uninstall;

  final _i58.Future<_i74.OfficialAnkiGhostPurgeResult> Function()?
      forcePurgeOfficial;

  @override
  String toString() {
    return 'StorageDiagnosticsRouteArgs{key: $key, scanner: $scanner, cacheRegistry: $cacheRegistry, memorySampler: $memorySampler, optimizeDatabases: $optimizeDatabases, listOfficialSources: $listOfficialSources, uninstall: $uninstall, forcePurgeOfficial: $forcePurgeOfficial}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! StorageDiagnosticsRouteArgs) return false;
    return key == other.key &&
        scanner == other.scanner &&
        cacheRegistry == other.cacheRegistry;
  }

  @override
  int get hashCode => key.hashCode ^ scanner.hashCode ^ cacheRegistry.hashCode;
}

/// generated route for
/// [_i48.SystemHealthPage]
class SystemHealthRoute extends _i53.PageRouteInfo<void> {
  const SystemHealthRoute({List<_i53.PageRouteInfo>? children})
      : super(SystemHealthRoute.name, initialChildren: children);

  static const String name = 'SystemHealthRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i48.SystemHealthPage();
    },
  );
}

/// generated route for
/// [_i49.TextbookImportPage]
class TextbookImportRoute extends _i53.PageRouteInfo<void> {
  const TextbookImportRoute({List<_i53.PageRouteInfo>? children})
      : super(TextbookImportRoute.name, initialChildren: children);

  static const String name = 'TextbookImportRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i49.TextbookImportPage();
    },
  );
}

/// generated route for
/// [_i50.TransparencyLogPage]
class TransparencyLogRoute extends _i53.PageRouteInfo<void> {
  const TransparencyLogRoute({List<_i53.PageRouteInfo>? children})
      : super(TransparencyLogRoute.name, initialChildren: children);

  static const String name = 'TransparencyLogRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i50.TransparencyLogPage();
    },
  );
}

/// generated route for
/// [_i51.UnifiedReviewPage]
class UnifiedReviewRoute extends _i53.PageRouteInfo<UnifiedReviewRouteArgs> {
  UnifiedReviewRoute({
    _i54.Key? key,
    required List<_i75.ReviewItem> items,
    required _i76.ReviewLedgerResolver ledgerResolver,
    String? title,
    int remainingDue = 0,
    _i54.VoidCallback? onReviewMore,
    _i58.Future<void> Function(_i75.ReviewItem, _i77.RecallOutcome)?
        onOutcomeRecorded,
    _i58.Future<void> Function(_i78.ReviewEventReceipt)? onOutcomeUndone,
    List<_i53.PageRouteInfo>? children,
  }) : super(
          UnifiedReviewRoute.name,
          args: UnifiedReviewRouteArgs(
            key: key,
            items: items,
            ledgerResolver: ledgerResolver,
            title: title,
            remainingDue: remainingDue,
            onReviewMore: onReviewMore,
            onOutcomeRecorded: onOutcomeRecorded,
            onOutcomeUndone: onOutcomeUndone,
          ),
          initialChildren: children,
        );

  static const String name = 'UnifiedReviewRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      final args = data.argsAs<UnifiedReviewRouteArgs>();
      return _i51.UnifiedReviewPage(
        key: args.key,
        items: args.items,
        ledgerResolver: args.ledgerResolver,
        title: args.title,
        remainingDue: args.remainingDue,
        onReviewMore: args.onReviewMore,
        onOutcomeRecorded: args.onOutcomeRecorded,
        onOutcomeUndone: args.onOutcomeUndone,
      );
    },
  );
}

class UnifiedReviewRouteArgs {
  const UnifiedReviewRouteArgs({
    this.key,
    required this.items,
    required this.ledgerResolver,
    this.title,
    this.remainingDue = 0,
    this.onReviewMore,
    this.onOutcomeRecorded,
    this.onOutcomeUndone,
  });

  final _i54.Key? key;

  final List<_i75.ReviewItem> items;

  final _i76.ReviewLedgerResolver ledgerResolver;

  final String? title;

  final int remainingDue;

  final _i54.VoidCallback? onReviewMore;

  final _i58.Future<void> Function(_i75.ReviewItem, _i77.RecallOutcome)?
      onOutcomeRecorded;

  final _i58.Future<void> Function(_i78.ReviewEventReceipt)? onOutcomeUndone;

  @override
  String toString() {
    return 'UnifiedReviewRouteArgs{key: $key, items: $items, ledgerResolver: $ledgerResolver, title: $title, remainingDue: $remainingDue, onReviewMore: $onReviewMore, onOutcomeRecorded: $onOutcomeRecorded, onOutcomeUndone: $onOutcomeUndone}';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! UnifiedReviewRouteArgs) return false;
    return key == other.key &&
        const _i79.ListEquality<_i75.ReviewItem>().equals(items, other.items) &&
        ledgerResolver == other.ledgerResolver &&
        title == other.title &&
        remainingDue == other.remainingDue &&
        onReviewMore == other.onReviewMore;
  }

  @override
  int get hashCode =>
      key.hashCode ^
      const _i79.ListEquality<_i75.ReviewItem>().hash(items) ^
      ledgerResolver.hashCode ^
      title.hashCode ^
      remainingDue.hashCode ^
      onReviewMore.hashCode;
}

/// generated route for
/// [_i52.WeakWordsPage]
class WeakWordsRoute extends _i53.PageRouteInfo<void> {
  const WeakWordsRoute({List<_i53.PageRouteInfo>? children})
      : super(WeakWordsRoute.name, initialChildren: children);

  static const String name = 'WeakWordsRoute';

  static _i53.PageInfo page = _i53.PageInfo(
    name,
    builder: (data) {
      return const _i52.WeakWordsPage();
    },
  );
}
