// Dart imports:
import 'dart:async';

// Flutter imports:
import 'package:flutter/material.dart';

// Package imports:
import 'package:auto_route/annotations.dart';
import 'package:provider/provider.dart';

// Project imports:
import 'package:turna/application/achievements/achievement_service.dart';
import 'package:turna/application/game_provider.dart';
import 'package:turna/application/gems_provider.dart';
import 'package:turna/application/grammar_review_provider.dart';
import 'package:turna/application/study_stats_provider.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/core/spacing.dart';
import 'package:turna/core/text_styles.dart';
import 'package:turna/core/theme.dart';
import 'package:turna/core/turna_icon_id.dart';
import 'package:turna/courses/course_loader.dart';
import 'package:turna/courses/languages/language_content_store.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/course/grammar_point.dart';
import 'package:turna/domain/course/interaction.dart';
import 'package:turna/domain/course/srs_word.dart';
import 'package:turna/domain/review/review_grade.dart';
import 'package:turna/domain/study/study_log.dart';
import 'package:turna/l10n/app_strings.dart';
import 'package:turna/views/lesson/components/interactions/interaction_renderer.dart';
import 'package:turna/views/review/components/review_components.dart';
import 'package:turna/views/widgets/practice_empty_state.dart';
import 'package:turna/views/widgets/session_shell.dart';
import 'package:turna/views/widgets/turna_icon.dart';
import 'package:turna/views/widgets/turna_snack_bar.dart';
import 'package:turna/views/widgets/turna_top_bar.dart';

enum _GrammarCardPhase { explain, practice, rate }

@RoutePage()
class GrammarReviewPage extends StatefulWidget {
  const GrammarReviewPage({super.key});

  @override
  State<GrammarReviewPage> createState() => _GrammarReviewPageState();
}

class _GrammarReviewPageState extends State<GrammarReviewPage> {
  final Set<InteractionRenderer> _renderers = getIt<Set<InteractionRenderer>>();
  String _gemSessionSequence = DateTime.now().microsecondsSinceEpoch.toString();

  bool _showExplanation = false;
  List<SrsWord> _queue = [];
  int _currentIndex = 0;
  int _sessionCount = 0;
  _GrammarCardPhase _phase = _GrammarCardPhase.explain;
  int _practiceIndex = 0;
  bool _practiceSubmitted = false;
  bool? _practiceCorrect;
  bool _rewardsGranted = false;
  bool _ratingInFlight = false;
  SrsWord? _undoPrevious;
  int? _undoIndex;
  int _xpEarned = 0;
  int _gemsEarned = 0;

  @override
  void initState() {
    super.initState();
    _loadQueue();
    final grammar = context.read<GrammarReviewProvider>();
    if (CourseLoader.databaseOrNull() != null &&
        (!grammar.isLoaded || !LanguageContentStore.active.isLoaded)) {
      unawaited(() async {
        try {
          await Future.wait([
            if (!grammar.isLoaded) grammar.ensureLoaded(),
            if (!LanguageContentStore.active.isLoaded)
              LanguageContentStore.activate(LanguageContentStore.activeCode),
          ]);
        } catch (_) {
          // Best-effort hydration.
        }
        if (mounted) _loadQueue();
      }());
    }
  }

  void _loadQueue() {
    final grammar = context.read<GrammarReviewProvider>();
    setState(() {
      _gemSessionSequence = DateTime.now().microsecondsSinceEpoch.toString();
      _queue = grammar.getDueGrammarPoints();
      _currentIndex = 0;
      _sessionCount = 0;
      _showExplanation = false;
      _phase = _GrammarCardPhase.explain;
      _practiceIndex = 0;
      _practiceSubmitted = false;
      _practiceCorrect = null;
      _rewardsGranted = false;
      _ratingInFlight = false;
      _undoPrevious = null;
      _undoIndex = null;
      _xpEarned = 0;
      _gemsEarned = 0;
    });
  }

  void _resetCardState() {
    _showExplanation = false;
    _phase = _GrammarCardPhase.explain;
    _practiceIndex = 0;
    _practiceSubmitted = false;
    _practiceCorrect = null;
  }

  List<Interaction> _practiceFor(GrammarPoint? point) =>
      point?.practiceItems ?? const <Interaction>[];

  void _onRevealExplanation() {
    setState(() {
      _showExplanation = true;
      final point = _currentPoint;
      final items = _practiceFor(point);
      _phase =
          items.isEmpty ? _GrammarCardPhase.rate : _GrammarCardPhase.practice;
      _practiceIndex = 0;
      _practiceSubmitted = false;
      _practiceCorrect = null;
    });
  }

  void _onPracticeSubmit(
    bool correct, {
    String? userAnswerText,
    int? reviewQuality,
  }) {
    setState(() {
      _practiceSubmitted = true;
      _practiceCorrect = correct;
    });
  }

  void _onPracticeContinue() {
    final items = _practiceFor(_currentPoint);
    if (_practiceIndex + 1 < items.length) {
      setState(() {
        _practiceIndex++;
        _practiceSubmitted = false;
        _practiceCorrect = null;
      });
      return;
    }
    setState(() => _phase = _GrammarCardPhase.rate);
  }

  Future<void> _grantSessionRewards(int reviewedCount) async {
    if (_rewardsGranted || reviewedCount <= 0 || !mounted) return;
    _rewardsGranted = true;

    final game = context.read<GameProvider>();
    final gemsProvider = context.read<GemsProvider>();

    var xp = 0;
    try {
      xp = await game.awardXP(
        XPEvent.grammarReviewSession,
        multiplier: reviewedCount.toDouble(),
      );
    } catch (e) {
      logger.w('Error awarding grammar review XP: $e');
    }

    final gems = GemEvent.grammarReviewSession.amount;
    try {
      await gemsProvider.earnGems(
        GemEvent.grammarReviewSession,
        eventId: GemRewardEventIds.reviewSession(
          kind: 'grammar',
          completedAt: DateTime.now(),
          sessionSequence: _gemSessionSequence,
        ),
      );
    } catch (e) {
      logger.w('Error earning grammar review gems: $e');
    }

    if (!mounted) return;
    setState(() {
      _xpEarned = xp;
      _gemsEarned = gems;
    });

    // Record study activity for statistics dashboard
    try {
      await context.read<StudyStatsProvider>().recordActivity(
            type: StudyActivityType.grammarReview,
            xpEarned: xp,
            durationSeconds: 0,
            correctCount: reviewedCount,
            incorrectCount: 0,
          );
    } catch (e) {
      logger.w('Error recording grammar study stats: $e');
    }

    // Achievement evaluation after the authoritative writes above.
    try {
      await getIt<AchievementService>().recordReviewSession(
        cardsAnswered: reviewedCount,
      );
    } catch (e) {
      logger.w('Error evaluating achievements: $e');
    }
  }

  bool get _canUndo =>
      _undoPrevious != null &&
      _undoIndex != null &&
      !_ratingInFlight &&
      !_rewardsGranted;

  Future<void> _onRate(ReviewGrade grade) async {
    if (_ratingInFlight) return;
    if (_queue.isEmpty || _currentIndex >= _queue.length) return;

    final item = _queue[_currentIndex];
    final provider = context.read<GrammarReviewProvider>();
    final previous = provider.state[item.wordId] ?? SrsWord.fresh(item.wordId);
    final ratedIndex = _currentIndex;
    setState(() => _ratingInFlight = true);
    var rated = false;
    try {
      await provider.reviewWithQuality(item.wordId, grade);
      rated = true;
    } catch (e, st) {
      logger.w('Grammar review rating failed', error: e, stackTrace: st);
      if (mounted) {
        TurnaSnackBar.show(context, AppStrings.grammarRateFailed);
      }
    } finally {
      if (mounted) {
        setState(() {
          _ratingInFlight = false;
          if (rated) {
            final nextIndex = ratedIndex + 1;
            final nextCount = _sessionCount + 1;
            final finished = nextIndex >= _queue.length;
            _sessionCount = nextCount;
            _currentIndex = nextIndex;
            _resetCardState();
            if (finished) {
              _undoPrevious = null;
              _undoIndex = null;
            } else {
              _undoPrevious = previous;
              _undoIndex = ratedIndex;
            }
          }
        });
      }
    }

    if (mounted && rated && _currentIndex >= _queue.length) {
      await _grantSessionRewards(_sessionCount);
    }
  }

  Future<void> _onUndo() async {
    final previous = _undoPrevious;
    final index = _undoIndex;
    if (previous == null || index == null || !_canUndo) return;
    setState(() => _ratingInFlight = true);
    var ok = false;
    try {
      ok = await context.read<GrammarReviewProvider>().rollbackGrammarPoint(
            previous.wordId,
            previous,
          );
      if (!ok && mounted) {
        TurnaSnackBar.show(context, AppStrings.grammarRateFailed);
      }
    } catch (e, st) {
      logger.w('Grammar review undo failed', error: e, stackTrace: st);
      if (mounted) {
        TurnaSnackBar.show(context, AppStrings.grammarRateFailed);
      }
    } finally {
      if (mounted) {
        setState(() {
          _ratingInFlight = false;
          if (ok) {
            _undoPrevious = null;
            _undoIndex = null;
            _currentIndex = index;
            if (_sessionCount > 0) _sessionCount -= 1;
            _resetCardState();
          }
        });
      }
    }
  }

  GrammarPoint? get _currentPoint {
    if (_queue.isEmpty || _currentIndex >= _queue.length) return null;
    return grammarPointById[_queue[_currentIndex].wordId];
  }

  @override
  Widget build(BuildContext context) {
    final dueCount = context.select((GrammarReviewProvider p) => p.dueCount);

    if (_queue.isEmpty) {
      return Scaffold(
        backgroundColor: TurnaTheme.scaffoldBg(context),
        appBar: TurnaTopBar(title: AppStrings.reviewGrammarReviewTitle),
        body: PracticeEmptyState(
          title: AppStrings.reviewNoItemsDue,
          message: dueCount > 0
              ? AppStrings.reviewDueCountMessage(
                  dueCount,
                  AppStrings.reviewGrammarDueMessage,
                )
              : AppStrings.reviewGrammarEmptyMessage,
          actionLabel: AppStrings.commonRefresh,
          onAction: _loadQueue,
        ),
      );
    }

    if (_currentIndex >= _queue.length) {
      return ReviewCompletionState(
        reviewedCount: _sessionCount,
        dueCount: dueCount,
        xpEarned: _xpEarned,
        gemsEarned: _gemsEarned,
        onDone: () => Navigator.of(context).pop(),
        onReviewMore: _loadQueue,
        title: AppStrings.reviewGrammarSessionComplete,
        completionMessage: AppStrings.reviewGrammarCompletionMessage(
          _sessionCount,
        ),
      );
    }

    final item = _queue[_currentIndex];
    final point = grammarPointById[item.wordId];
    final practiceItems = _practiceFor(point);

    // 会话顶带（R08）：三相位（解释 / 练习 / 自评）共用同一副骨架；语法
    // 队列短，用分段圆点。撤销是上下文动作键。
    return Scaffold(
      backgroundColor: TurnaTheme.scaffoldBg(context),
      appBar: SessionProgressBand(
        currentIndex: _currentIndex + 1,
        totalCount: _queue.length,
        style: SessionProgressStyle.dots,
        actions: [
          IconButton(
            tooltip: AppStrings.commonUndoLastCard,
            icon: const TurnaIcon(TurnaIconId.undo, size: 20),
            onPressed: _canUndo ? _onUndo : null,
          ),
        ],
      ),
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(
            AppSpacing.pageMargin,
            AppSpacing.lg,
            AppSpacing.pageMargin,
            AppSpacing.lg,
          ),
          child:
              _phase == _GrammarCardPhase.practice && practiceItems.isNotEmpty
                  ? _PracticePanel(
                      interaction: practiceItems[_practiceIndex],
                      renderers: _renderers,
                      submitted: _practiceSubmitted,
                      correct: _practiceCorrect,
                      onSubmit: _onPracticeSubmit,
                      progressLabel: AppStrings.reviewGrammarPracticeLabel(
                        _practiceIndex + 1,
                        practiceItems.length,
                      ),
                    )
                  : _GrammarCard(
                      word: item,
                      point: point,
                      showExplanation: _showExplanation,
                      onFlip: _onRevealExplanation,
                    ),
        ),
      ),
      bottomNavigationBar: SessionActionBand(
        child: _buildPhaseAction(practiceItems),
      ),
    );
  }

  /// 阶段动作带内容：explain / practice 相位是全宽主操作，rate 相位是
  /// 双档评分带（ReviewGrade.unknown → outline、known → primary）。
  Widget _buildPhaseAction(List<Interaction> practiceItems) {
    if (_phase == _GrammarCardPhase.rate) {
      final passDays = context.read<GrammarReviewProvider>().previewOutcomeDays(
            _queue[_currentIndex],
            ReviewOutcome.pass,
          );
      return SessionRatingBand(
        above: Text(
          AppStrings.reviewGrammarDoYouUnderstand,
          textAlign: TextAlign.center,
          style: AppTextStyles.captionSm(context),
        ),
        actions: [
          SessionRatingAction(
            label: AppStrings.reviewDontKnow,
            tone: SessionRatingTone.outline,
            interval: AppStrings.reviewIntervalMinutes(10),
            onPressed: () => unawaited(_onRate(ReviewGrade.unknown)),
          ),
          SessionRatingAction(
            label: AppStrings.reviewKnowIt,
            tone: SessionRatingTone.primary,
            interval:
                passDays > 0 ? AppStrings.reviewIntervalDays(passDays) : null,
            onPressed: () => unawaited(_onRate(ReviewGrade.known)),
          ),
        ],
        enabled: !_ratingInFlight,
      );
    }
    if (_phase == _GrammarCardPhase.practice && _practiceSubmitted) {
      return SessionPrimaryAction(
        label: _practiceIndex + 1 < practiceItems.length
            ? AppStrings.reviewGrammarNextPractice
            : AppStrings.reviewGrammarRateGrammar,
        onPressed: _onPracticeContinue,
      );
    }
    if (_phase == _GrammarCardPhase.explain) {
      return SessionPrimaryAction(
        label: AppStrings.reviewGrammarShowExplanation,
        onPressed: _onRevealExplanation,
      );
    }
    // 练习相位未提交：核对 CTA 由题面 renderer 自管，动作带收空但位置恒定。
    return const SizedBox.shrink();
  }
}

class _PracticePanel extends StatelessWidget {
  final Interaction interaction;
  final Set<InteractionRenderer> renderers;
  final bool submitted;
  final bool? correct;
  final OnInteractionSubmit onSubmit;
  final String progressLabel;

  const _PracticePanel({
    required this.interaction,
    required this.renderers,
    required this.submitted,
    required this.correct,
    required this.onSubmit,
    required this.progressLabel,
  });

  @override
  Widget build(BuildContext context) {
    final renderer = lookupRenderer(renderers, interaction);
    return Container(
      width: double.infinity,
      padding: AppSpacing.cardPadding,
      // ADR 0062：题干卡 → teal L1 玻璃。
      decoration: TurnaTheme.glassDecoration(
        context,
        TurnaTheme.glassFocus,
        level: GlassLevel.l1,
        borderRadius: TurnaTheme.borderRadius,
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            progressLabel,
            style: AppTextStyles.captionSm(context).copyWith(
              color: TurnaTheme.brandTeal,
              fontWeight: FontWeight.w700,
            ),
          ),
          const SizedBox(height: AppSpacing.md),
          Expanded(
            child: renderer.build(
              interaction,
              InteractionState(submitted: submitted, correct: correct),
              submitted ? (_, {userAnswerText, reviewQuality}) {} : onSubmit,
            ),
          ),
        ],
      ),
    );
  }
}

class _GrammarCard extends StatelessWidget {
  final SrsWord word;
  final GrammarPoint? point;
  final bool showExplanation;
  final VoidCallback onFlip;

  const _GrammarCard({
    required this.word,
    required this.point,
    required this.showExplanation,
    required this.onFlip,
  });

  @override
  Widget build(BuildContext context) {
    return GestureDetector(
      onTap: showExplanation ? null : onFlip,
      child: Container(
        width: double.infinity,
        padding: const EdgeInsets.all(AppSpacing.xl),
        // ADR 0062：语法点解释卡 → teal L1 玻璃（内容卡层级）。
        decoration: TurnaTheme.glassDecoration(
          context,
          TurnaTheme.glassFocus,
          level: GlassLevel.l1,
          borderRadius: TurnaTheme.borderRadius,
        ),
        child: SingleChildScrollView(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (point != null) ...[
                Text(
                  point!.title,
                  style: AppTextStyles.promptLg(context)
                      .copyWith(fontWeight: FontWeight.w700),
                  textAlign: TextAlign.center,
                ),
                const SizedBox(height: AppSpacing.xl),
                if (showExplanation) ...[
                  Divider(height: 1, color: TurnaTheme.dividerBg(context)),
                  const SizedBox(height: AppSpacing.lg),
                  Text(
                    point!.explanation,
                    style: AppTextStyles.bodyText(context),
                  ),
                  const SizedBox(height: AppSpacing.lg),
                  Consumer<GrammarReviewProvider>(
                    builder: (context, grammar, _) {
                      final lessonName = grammar.getLessonNameForGrammarPoint(
                        word.wordId,
                      );
                      return Text(
                        lessonName != null
                            ? AppStrings.reviewGrammarLearnedIn(lessonName)
                            : AppStrings.reviewGrammarFirstSeen(word.wordId),
                        style: AppTextStyles.captionSm(context)
                            .copyWith(color: TurnaTheme.textHintColor(context)),
                      );
                    },
                  ),
                ] else ...[
                  Text(
                    AppStrings.reviewGrammarTapToReveal,
                    style: AppTextStyles.captionSm(context)
                        .copyWith(color: TurnaTheme.textHintColor(context)),
                    textAlign: TextAlign.center,
                  ),
                ],
              ] else ...[
                Text(
                  word.wordId,
                  style: AppTextStyles.promptLg(context)
                      .copyWith(fontWeight: FontWeight.w700),
                  textAlign: TextAlign.center,
                ),
                const SizedBox(height: AppSpacing.lg),
                Text(
                  AppStrings.reviewGrammarPointNotFound,
                  style: AppTextStyles.captionSm(context)
                      .copyWith(color: TurnaTheme.textHintColor(context)),
                  textAlign: TextAlign.center,
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}
