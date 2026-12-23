// Dart imports:
import 'dart:async';

// Flutter imports:
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart' show ScrollDirection;

// Package imports:
import 'package:auto_route/auto_route.dart';
import 'package:provider/provider.dart';

// Project imports:
import 'package:turna/application/accessibility_provider.dart';
import 'package:turna/application/anki_official/engine/official_anki_home_due_sync.dart';
import 'package:turna/application/cosmetic_provider.dart';
import 'package:turna/application/course_provider.dart';
import 'package:turna/application/game_provider.dart';
import 'package:turna/application/gems_provider.dart';
import 'package:turna/application/grammar_review_provider.dart';
import 'package:turna/application/language_provider.dart';
import 'package:turna/application/mistake_provider.dart';
import 'package:turna/application/settings_provider.dart';
import 'package:turna/application/srs_provider.dart';
import 'package:turna/application/study_stats_provider.dart';
import 'package:turna/application/update/feature_flags.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/routing/routing.gr.dart';
import 'package:turna/service/tab_router.dart';
import 'package:turna/views/courses/course_tree.dart';
import 'package:turna/views/splash/splash_page.dart';
import 'package:turna/views/widgets/ambient_backdrop.dart';
import 'package:turna/views/widgets/turna_page_content.dart';
import 'package:turna/views/widgets/turna_sheet.dart';
import 'package:turna/views/home/components/components.dart';
import 'package:turna/views/home/components/scroll_hide_bar.dart';
import 'package:turna/views/home/components/tab_stack.dart';
import 'package:turna/views/home/scroll_hide_policy.dart';
import 'package:turna/views/home/streak_broken_dialog.dart';
import 'package:turna/views/play/play_hub_page.dart';
import 'package:turna/views/profile/profile_page.dart';
import 'package:turna/views/settings/settings_page.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/core/spacing.dart';
import 'package:turna/core/text_styles.dart';
import 'package:turna/core/theme.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/views/widgets/turna_icon.dart';

@RoutePage()
class HomePage extends StatefulWidget {
  const HomePage({super.key});

  @override
  State<StatefulWidget> createState() {
    return _HomePageState();
  }
}

class _HomePageState extends State<HomePage> {
  int currentIndex = 0;
  final ScrollHidePolicy _hidePolicy = ScrollHidePolicy();
  String? _contentUpdateVersion;
  CourseProvider? _courseProvider;
  int _observedContentRevision = 0;

  /// Lazy visited tabs (Plan 3 §23.2): a tab subtree is built on first
  /// visit and kept mounted afterwards (state/scroll survive), but hidden
  /// tabs are [Offstage] + [TickerMode]-disabled so they cost no frames.
  /// This is what stops Play Hub's Official-due refresh from firing at app
  /// start when the user has never opened the Play tab.
  final List<bool> _visited = [true, false, false, false];

  static const _screens = [
    CourseTree(),
    PlayHubPage(),
    ProfilePage(),
    SettingsPage(),
  ];

  @override
  void initState() {
    super.initState();
    getIt<TabRouter>().index.addListener(_onTabRouteChanged);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      initSession();
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final course = context.read<CourseProvider>();
    if (identical(course, _courseProvider)) return;
    _courseProvider?.removeListener(_onCourseContentChanged);
    _courseProvider = course;
    _observedContentRevision = course.contentRevision;
    course.addListener(_onCourseContentChanged);
  }

  void _onCourseContentChanged() {
    final revision = _courseProvider!.contentRevision;
    if (revision == _observedContentRevision) return;
    _observedContentRevision = revision;
    unawaited(
      _maybePromptContentUpdate().catchError((
        Object error,
        StackTrace stackTrace,
      ) {
        logger.w(
          'Content update prompt failed',
          error: error,
          stackTrace: stackTrace,
        );
      }),
    );
  }

  final ValueNotifier<bool> _barHidden = ValueNotifier<bool>(false);

  @override
  void dispose() {
    _barHidden.dispose();
    _courseProvider?.removeListener(_onCourseContentChanged);
    getIt<TabRouter>().index.removeListener(_onTabRouteChanged);
    super.dispose();
  }

  void _onTabRouteChanged() {
    _onTabIndexChanged(getIt<TabRouter>().index.value);
  }

  bool _onScrollNotification(ScrollNotification notification) {
    if (notification is ScrollUpdateNotification) {
      final changed = _hidePolicy.onScrollUpdate(
        axis: notification.metrics.axis,
        pixels: notification.metrics.pixels,
        scrollDelta: notification.scrollDelta,
      );
      if (changed) {
        _barHidden.value = _hidePolicy.hidden;
      }
    } else if (notification is UserScrollNotification &&
        notification.direction == ScrollDirection.idle) {
      _hidePolicy.onSettled();
    }
    return false;
  }

  Future<void> initSession() async {
    context.read<LanguageProvider>().initLanguage();
    final gameProvider = context.read<GameProvider>();
    final gemsProvider = context.read<GemsProvider>();
    final cosmeticProvider = context.read<CosmeticProvider>();

    await Future.wait([
      gameProvider.ensureUserGameFields(),
      gemsProvider.ensureGemsInitialized(),
    ]);
    // Entitlements depend on the gem-ledger opening/reconciliation above.
    await cosmeticProvider.ensureInitialized();
    final streakResult = await gameProvider.checkStreakOnAppOpen();

    if (!mounted) return;
    var shownModal = false;
    shownModal = await maybePromptTtsAvailability(context);
    if (!mounted) return;

    if (!shownModal && streakResult == StreakCheckResult.broken) {
      await showDialog<void>(
        context: context,
        barrierDismissible: true,
        builder: (_) => const StreakBrokenDialog(),
      );
    }

    if (!mounted) return;
    unawaited(const OfficialAnkiHomeDueSync().refresh());
    await _maybePromptContentUpdate();
  }

  Future<void> _maybePromptContentUpdate() async {
    final course = context.read<CourseProvider>();
    final storedVersion = await course.pendingContentUpdateVersion();
    if (storedVersion == null || !mounted) return;

    final game = context.read<GameProvider>();
    if (game.completedLessonIds.isEmpty) {
      // No progress to protect: silently acknowledge, no dialog.
      await course.acknowledgeSpecificContentVersion(storedVersion);
      return;
    }

    if (!mounted) return;
    setState(() => _contentUpdateVersion = storedVersion);
  }

  Future<void> _acknowledgeContentUpdate() async {
    final version = _contentUpdateVersion;
    if (version == null) return;
    await context.read<CourseProvider>().acknowledgeSpecificContentVersion(
          version,
        );
    if (mounted) setState(() => _contentUpdateVersion = null);
  }

  Future<void> _resetProgressAfterConfirm() async {
    // R18 全局弹层：三档动作走 [showTurnaSheet]（次左主右，危险动词染红）。
    final go = await showTurnaSheet<bool>(
      context: context,
      title: AppStrings.contentUpdateResetConfirmTitle,
      subtitle: AppStrings.contentUpdateResetConfirmBody,
      body: const SizedBox.shrink(),
      actions: [
        TurnaSheetAction(
          label: AppStrings.commonCancel,
          onPressed: () => Navigator.of(context).pop(false),
        ),
        TurnaSheetAction(
          label: AppStrings.contentUpdateExportFirst,
          onPressed: () {
            Navigator.of(context).pop(false);
            AutoRouter.of(context).push(const DataBackupSettingsRoute());
          },
        ),
        TurnaSheetAction(
          label: AppStrings.contentUpdateResetProgress,
          primary: true,
          destructive: true,
          onPressed: () => Navigator.of(context).pop(true),
        ),
      ],
    );
    if (go != true || !mounted) return;
    await Future.wait([
      context.read<GameProvider>().resetLessonProgress(),
      context.read<MistakeProvider>().clear(),
      context.read<StudyStatsProvider>().clearAll(),
      context.read<SrsProvider>().clear(),
      context.read<GrammarReviewProvider>().clear(),
    ]);
    await _acknowledgeContentUpdate();
  }

  // Play / Profile / Settings 都以页内 pageTitle 开篇，这里只占状态栏；
  // Learn 保留课程切换与连胜顶栏。
  final List<PreferredSizeWidget> appBars = [
    const LearnTopBar(),
    const TabBodySpacer(),
    const TabBodySpacer(),
    const TabBodySpacer(),
  ];

  @override
  Widget build(BuildContext context) {
    final flags = _maybeProviderWatch<FeatureFlags>(context);
    final mq = MediaQuery.of(context);
    final bg = currentIndex == 0
        ? TurnaTheme.scaffoldBg(context)
        : TurnaTheme.surfaceColor(context);
    // L0 环境层（ADR 0068）：底色 + 三片极淡天光。外壳传 [bg] 而不是让
    // 环境层自己取主题色 —— Tab 之间底色本来就不同，光斑层不该改这个事实。
    return AmbientBackdrop(
      baseColor: bg,
      child: Scaffold(
        backgroundColor: Colors.transparent,
        appBar: appBars[currentIndex],
        extendBody: true,
        bottomNavigationBar: ValueListenableBuilder<bool>(
          valueListenable: _barHidden,
          builder: (_, hidden, child) => ScrollHideBar(
            hidden: hidden,
            child: child!,
          ),
          child: TextTabBar(
            items: [
              TextTabItem(label: AppStrings.commonNavLearn),
              TextTabItem(label: AppStrings.commonNavPlay),
              TextTabItem(label: AppStrings.commonNavProfile),
              TextTabItem(label: AppStrings.commonNavSettings),
            ],
            selectedIndex: currentIndex,
            onTap: onBottomNavigatorTapped,
          ),
        ),
        body: MediaQuery(
          data: mq.copyWith(
            padding: mq.padding.copyWith(
              bottom: mq.padding.bottom + TextTabBar.overlayExtent,
            ),
          ),
          child: Column(
            children: [
              if ((flags?.homeBannerEnabled ?? true) &&
                  _contentUpdateVersion != null)
                Padding(
                  padding: const EdgeInsets.fromLTRB(
                    AppSpacing.pageMarginCompact,
                    AppSpacing.sm,
                    AppSpacing.pageMarginCompact,
                    AppSpacing.xs,
                  ),
                  child: Container(
                    padding: const EdgeInsets.fromLTRB(
                      AppSpacing.lg,
                      AppSpacing.md,
                      AppSpacing.sm,
                      AppSpacing.sm,
                    ),
                    decoration: TurnaTheme.glassDecoration(
                      context,
                      TurnaTheme.brandTeal,
                      level: GlassLevel.l1Subtle,
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        Row(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            const Padding(
                              padding: EdgeInsets.only(top: 2),
                              child: TurnaIcon(
                                TurnaIconId.info,
                                size: 18,
                                color: TurnaTheme.brandTeal,
                              ),
                            ),
                            const SizedBox(width: AppSpacing.sm),
                            Expanded(
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Text(
                                    AppStrings.contentUpdateTitle,
                                    style: AppTextStyles.cardTitle(context),
                                  ),
                                  const SizedBox(height: AppSpacing.xs),
                                  Text(
                                    AppStrings.contentUpdateBannerMessage,
                                    style: AppTextStyles.captionSm(context),
                                  ),
                                ],
                              ),
                            ),
                            IconButton(
                              tooltip: AppStrings.commonClose,
                              onPressed: _acknowledgeContentUpdate,
                              icon: const TurnaIcon(
                                TurnaIconId.close,
                                size: 18,
                              ),
                            ),
                          ],
                        ),
                        const SizedBox(height: AppSpacing.xs),
                        Wrap(
                          alignment: WrapAlignment.end,
                          spacing: AppSpacing.sm,
                          children: [
                            TextButton(
                              onPressed: _resetProgressAfterConfirm,
                              style: TextButton.styleFrom(
                                foregroundColor: TurnaTheme.error,
                              ),
                              child: Text(
                                AppStrings.contentUpdateResetProgress,
                              ),
                            ),
                            TextButton(
                              onPressed: _acknowledgeContentUpdate,
                              child: Text(AppStrings.contentUpdateKeepProgress),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ),
                ),
              Expanded(
                child: NotificationListener<ScrollNotification>(
                  onNotification: _onScrollNotification,
                  child: TurnaPageContent(
                    maxWidth: 960,
                    child: TabStack(
                      index: currentIndex,
                      children: [
                        for (var i = 0; i < _screens.length; i++)
                          _visited[i] ? _screens[i] : const SizedBox.shrink(),
                      ],
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  void onBottomNavigatorTapped(int index) {
    final a11y = context.read<AccessibilityProvider>();
    if (!a11y.quietFeedback) {
      context.read<SettingsProvider>().triggerHaptic(HapticFeedbackType.light);
    }
    if (_hidePolicy.hidden) {
      _hidePolicy.reveal();
      setState(() {});
    }
    // Route through TabRouter so external callers (e.g. the lesson "去设置"
    // dialog) and the nav bar share one write path. The listener applies it.
    getIt<TabRouter>().switchTo(index);
  }

  void _onTabIndexChanged(int index) {
    if (index == currentIndex) return;
    setState(() {
      currentIndex = index;
      _hidePolicy.reveal();
      _visited[index] = true;
    });
  }
}

T? _maybeProviderWatch<T>(BuildContext context) {
  try {
    return context.watch<T>();
  } on ProviderNotFoundException {
    return null;
  }
}
