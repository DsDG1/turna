// Dart imports:
import 'dart:async';
import 'dart:math';

// Flutter imports:
import 'package:flutter/foundation.dart';

// Package imports:
import 'package:injectable/injectable.dart';

// Project imports:
import 'package:turna/application/study_session/anki_study_session_host.dart';
import 'package:turna/application/anki_official/engine/official_anki_lesson_completion_service.dart';
import 'package:turna/application/anki_official/projection/anki_lesson_card_key_resolver.dart';
import 'package:turna/application/anki_official/v2/official_anki_v2_lesson_content.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/application/study_session/study_product_analytics.dart';
import 'package:turna/application/study_session/study_session_controller.dart';
import 'package:turna/domain/anki/canonical_card_key.dart';
import 'package:turna/domain/anki/card_presentation.dart';
import 'package:turna/domain/anki/study_models.dart';
import 'package:turna/domain/review/recall_outcome.dart';
import 'package:turna/application/audio_controller.dart';
import 'package:turna/application/course_provider.dart';
import 'package:turna/application/grammar_review_provider.dart';
import 'package:turna/application/lesson_completion_coordinator.dart';
import 'package:turna/application/lesson_progress_provider.dart';
import 'package:turna/application/mistake_provider.dart';
import 'package:turna/application/review/review_lesson_sampler.dart';
import 'package:turna/application/lesson_srs_undo_log.dart';
import 'package:turna/application/srs_provider.dart';
import 'package:turna/domain/review/review_grade.dart';
import 'package:turna/application/language_registry.dart';
import 'package:turna/courses/course_loader.dart';
import 'package:turna/courses/languages/language_content_store.dart';
import 'package:turna/domain/course/course_scope.dart';
import 'package:turna/domain/course/interaction.dart';
import 'package:turna/domain/course/guide_page.dart';
import 'package:turna/domain/course/interaction_state.dart';
import 'package:turna/domain/course/language_codes.dart';
import 'package:turna/domain/course/lesson.dart';
import 'package:turna/domain/course/lesson_segment.dart';
import 'package:turna/domain/course/lesson_word_link.dart';
import 'package:turna/domain/course/mistake_entry.dart';
import 'package:turna/domain/course/stage.dart';
import 'package:turna/domain/course/sub_lesson.dart';

/// Describes the UI state after an answer is submitted.
enum AnswerState {
  none,
  selected,
  correct,
  incorrect,
  readyForNext,
}

extension AnswerStateX on AnswerState {
  bool get isCorrect =>
      this == AnswerState.correct || this == AnswerState.readyForNext;
  bool get isIncorrect => this == AnswerState.incorrect;
}

/// Snapshot of one submitted question for the lesson-completion summary.
class QuestionResult {
  final String prompt;
  final bool correct;
  final String? userAnswer;
  final String? correctAnswer;

  const QuestionResult({
    required this.prompt,
    required this.correct,
    this.userAnswer,
    this.correctAnswer,
  });
}

class _SubmittedInteraction {
  final int stageIndex;
  final int interactionIndex;
  final String itemId;
  final bool correct;

  const _SubmittedInteraction({
    required this.stageIndex,
    required this.interactionIndex,
    required this.itemId,
    required this.correct,
  });
}

/// SRS rollback entry captured before [LessonViewModel._applySrsOutcome]
/// fires a grade. [LessonViewModel.undoLastInteraction] walks the stack in
/// LIFO order so the most recent grade is rolled back first; entries for
/// expression / grammar-point grades are tracked alongside word entries so
/// a single undo restores all three when the lesson's interaction touched
/// more than one queue.

/// ViewModel for the lesson flow.
///
/// Owns progression through [Stage]s inside a [Lesson]. Practice lessons —
/// normal, listening, reading, review, challenge, or a flat list of
/// questions — are modelled as `lesson.content.stages`, each holding a
/// `List<Interaction>`. Guide lessons instead advance through ungraded
/// `content.pages` and settle only their course-completion record.
///
/// Practice renderers report correctness via [submitInteraction]; the
/// ViewModel decides when to advance and when the lesson is complete.
@lazySingleton
class LessonViewModel extends ChangeNotifier {
  final CourseProvider _courseProvider;
  final AudioController _audioController;
  final SrsProvider _srsProvider;
  final MistakeProvider _mistakeProvider;
  final GrammarReviewProvider _grammarReviewProvider;
  final LessonCompletionCoordinator _completionCoordinator;
  final LessonProgressProvider? _progressProvider;
  final ReviewLessonSampler _reviewSampler = const ReviewLessonSampler();
  final Random _reviewRandom;

  LessonViewModel(
    this._courseProvider,
    this._audioController,
    this._srsProvider,
    this._mistakeProvider,
    this._grammarReviewProvider,
    this._completionCoordinator, {
    LessonProgressProvider? progressProvider,
    // 不经 GetIt 解析（Random 未注册，见 ai_engine.dart 的同款处理）；
    // 生产路径走 `?? Random()` 兜底，测试仍可注入固定种子。
    @ignoreParam Random? reviewRandom,
  })  : _progressProvider = progressProvider,
        _reviewRandom = reviewRandom ?? Random(),
        _srsUndoStack = LessonSrsUndoLog(
          srs: _srsProvider,
          grammar: _grammarReviewProvider,
        );

  // --- Lesson state ---
  Lesson? _lesson;
  List<Stage> _cachedStages = const [];
  int _currentGuidePageIndex = 0;
  int _currentStageIndex = 0;
  int _currentInteractionIndex = 0;
  int _totalMistakes = 0;
  bool _isComplete = false;
  DateTime? _lessonStartTime;
  int _correctAnswers = 0;
  int _incorrectAnswers = 0;

  // --- Sub-lesson ("小课") segmentation state ---
  //
  // A lesson authored with sub-lessons plays as n segments; every other
  // lesson is one segment. The counters above stay lesson-cumulative (the
  // lesson completion settles on them); each segment snapshots its starting
  // values as a baseline so its own result dialog can show "this sub-lesson"
  // numbers by subtraction, with no second set of counters to keep in step.
  List<LessonSegment> _segments = const [];
  int _currentSegmentIndex = 0;

  /// Set when [loadLesson] was given a `subLessonId` that targets one
  /// sub-lesson of a multi-sub-lesson lesson: the walker then plays a
  /// synthesized single-sub-lesson instance (one session = one sub-lesson,
  /// ADR 0063). Null on every other load — flat lessons, the legacy chained
  /// walk, synthetic instances. `parentWasComplete` is captured at load so
  /// the settlement gate cannot be flipped mid-session by its own writes.
  ({
    String lessonId,
    String subLessonId,
    List<String> allSubIds,
    bool parentWasComplete
  })? _subLessonSession;

  /// Set when the current segment just finished but the lesson has more.
  /// The page answers by showing the sub-lesson result dialog, then calling
  /// [continueToNextSegment]. The last segment never sets this — it goes
  /// straight to the lesson completion path instead.
  bool _awaitingSegmentContinue = false;
  int _segmentCorrectBase = 0;
  int _segmentIncorrectBase = 0;
  int _segmentResultsBase = 0;

  /// Total interaction count across all stages, cached at lesson load. A
  /// lesson pass never changes its stage/item structure, so recomputing the
  /// fold on every [progress] / [currentQuestionNumber] read is wasteful —
  /// especially as several widgets read these getters per VM notify.
  int _cachedTotalItemCount = 0;

  /// Idempotency guard for [_onLessonCompleted]. `advance()` calls it
  /// fire-and-forget (the Future keeps running after the widget unmounts —
  /// Flutter doesn't tear down pending Futures on dispose — so the XP/gems/
  /// progress/study-stats side effects are not lost on fast back-out). This
  /// guard prevents a double completion if `advance()` is invoked twice or a
  /// mastery retry re-passes after a prior completion already started.
  bool _completionStarted = false;

  // Mastery-specific state
  int _masteryAttempts = 0;
  bool _masteryPassed = false;

  /// When false, wrong answers are NOT recorded to [MistakeProvider]. Used by
  /// synthetic review sessions (e.g. mistake review) whose own completion
  /// prunes the log — recording fresh entries there would create a feedback
  /// loop. Set by [loadLessonInstance] and reset to `true` by [loadLesson].
  bool _recordsMistakes = true;

  /// Per-item submission state, keyed by [interactionItemId] — uses the
  /// item's stable `id` field when present, falling back to `legacy-$idx`.
  final Map<String, InteractionState> _interactionStates = {};

  /// Cached [QuestionResult]s in submission order. Appended once per
  /// [submitInteraction] (an item is submitted at most once per lesson pass —
  /// re-submits only happen via [retryMastery]/[reset], which clear this list)
  /// so the completion-summary dialog doesn't re-walk every stage/item and
  /// re-allocate the whole list on every build.
  final List<QuestionResult> _questionResults = [];
  final List<_SubmittedInteraction> _submittedInteractions = [];

  /// Per-queue captured `previous` snapshots for [undoLastInteraction]
  /// (plan P4 extraction — see [LessonSrsUndoLog]). Populated in
  /// [_applySrsOutcome] before the grade fires; one entry per queue (word /
  /// expression / grammar-point) that the interaction touched. Drained in
  /// [retryMastery] / [_resetToLesson].
  final LessonSrsUndoLog _srsUndoStack;

  // --- Getters ---

  Lesson? get lesson => _lesson;
  LessonType get lessonType => _lesson?.type ?? LessonType.normal;
  bool get isGuide => _lesson?.template == LessonTemplate.guide;
  bool get isComplete => _isComplete;

  int get guidePageIndex => _currentGuidePageIndex;
  int get guidePageCount => _lesson?.content.pages.length ?? 0;
  GuidePage? get currentGuidePage {
    final pages = _lesson?.content.pages;
    if (pages == null || pages.isEmpty) return null;
    return pages[_currentGuidePageIndex.clamp(0, pages.length - 1)];
  }

  // --- Sub-lesson playback API ---

  /// True when this lesson plays as several segments (its sub-lessons). A
  /// single-segment lesson never pauses mid-way, so the page can skip the
  /// sub-lesson affordances entirely — which is what keeps flat lessons
  /// pixel-identical to before segmentation existed.
  bool get isSegmented => _segments.length > 1;

  /// 1-based position inside [segmentCount], for the "小课 k/n" readout.
  int get segmentNumber => _currentSegmentIndex + 1;
  int get segmentCount => _segments.length;

  /// Name of the segment currently playing, or null when nothing loaded.
  /// Null on single-segment lessons too: the lesson name already says it.
  String? get currentSegmentName => isSegmented
      ? _segments.isEmpty
          ? null
          : _segments[_currentSegmentIndex].name
      : null;

  /// True right after a non-final segment finished, waiting for the player
  /// to continue. While set, [advance] is a no-op so the result dialog cannot
  /// be tapped through.
  bool get awaitingSegmentContinue => _awaitingSegmentContinue;

  /// Interactions in the current segment. This is the denominator the
  /// sub-lesson result dialog reports against.
  int get segmentItemCount {
    if (_segments.isEmpty) return 0;
    return _segments[_currentSegmentIndex].stages.fold<int>(
          0,
          (sum, stage) => sum + stage.items.length,
        );
  }

  /// Correct answers within the current segment only.
  int get segmentCorrect => _correctAnswers - _segmentCorrectBase;

  /// Wrong answers within the current segment only.
  int get segmentIncorrect => _incorrectAnswers - _segmentIncorrectBase;

  /// This segment's submissions, in order, for its result dialog.
  List<QuestionResult> get segmentQuestionResults =>
      List.unmodifiable(_questionResults.sublist(_segmentResultsBase));

  /// Set after a redo flush that did not write every not-yet-rated card.
  /// The completion dialog shows [AppStrings.lessonAnkiRedoFlushFailed].
  bool get officialRedoFlushFailed => _officialRedoFlushFailed;
  bool _officialRedoFlushFailed = false;

  bool get isMastery => _lesson?.isMastery ?? false;
  bool get masteryPassed => _masteryPassed;
  int get masteryAttempts => _masteryAttempts;

  /// True only when the user has finished every interaction of a mastery
  /// lesson but failed to reach the 80% pass threshold. Distinguishes the
  /// "walked off the end" state from the freshly-loaded "not started" state
  /// (both have [_masteryPassed] == false) by requiring that there is no
  /// current interaction left to render.
  bool get masteryFailed =>
      _lesson != null &&
      _lesson!.isMastery &&
      !_isComplete &&
      !_masteryPassed &&
      currentInteraction == null;

  int get correctAnswers => _correctAnswers;
  int get incorrectAnswers => _incorrectAnswers;
  int get totalInteractionCount => _totalItemCount;

  /// Seconds elapsed since the lesson started. Returns 0 when no lesson is
  /// loaded or the clock has not been set.
  int get durationSeconds {
    final start = _lessonStartTime;
    if (start == null) return 0;
    return DateTime.now().difference(start).inSeconds;
  }

  /// A per-question snapshot of the user's performance, in submission order.
  /// Backed by the incrementally-maintained [_questionResults] cache so the
  /// completion dialog's build path is O(1) instead of re-walking every
  /// stage/item. Also serves as the single source of truth for the submitted-
  /// item count ([progress] reads [_questionResults.length]), so there is no
  /// separate completed-count counter to keep in lockstep across resets.
  List<QuestionResult> get questionResults =>
      List.unmodifiable(_questionResults);

  /// 1-based index of the question the user is currently answering, clamped
  /// to [totalInteractionCount] when the lesson is complete. Returns 0 when
  /// there is no lesson.
  int get currentQuestionNumber {
    if (_lesson == null || _totalItemCount == 0) return 0;
    if (_isComplete) return _totalItemCount;
    final flat = _flatItemIndex();
    return flat < _totalItemCount ? flat + 1 : _totalItemCount;
  }

  /// The stages of the current lesson (empty before [loadLesson] completes).
  List<Stage> get _stages => _cachedStages;

  /// Current stage, or `null` if out of range.
  Stage? get currentStage {
    if (_lesson == null) return null;
    if (_currentStageIndex < 0 || _currentStageIndex >= _stages.length) {
      return null;
    }
    return _stages[_currentStageIndex];
  }

  /// The current [Interaction] if there is one at the current index.
  Interaction? get currentInteraction {
    final stage = currentStage;
    if (stage == null) return null;
    if (_currentInteractionIndex < 0 ||
        _currentInteractionIndex >= stage.items.length) {
      return null;
    }
    return stage.items[_currentInteractionIndex];
  }

  /// The ID for the current interaction item. Composed from the parent
  /// stage's id and the interaction's own [id] field; items without an
  /// explicit id get a `legacy-$index` key so the synthetic id remains
  /// stable across reorderings of the parent stage.
  String get currentInteractionId {
    final stageId = currentStage?.id ?? 'unknown';
    final itemId = currentInteraction?.id ?? '';
    return interactionItemId(stageId, itemId, _currentInteractionIndex);
  }

  /// The [InteractionState] for the current item.
  InteractionState get currentInteractionState =>
      _interactionStates[currentInteractionId] ?? InteractionState.idle;

  /// Name of the current stage (e.g. "Vocabulary", "Practice").
  String? get currentStageName => currentStage?.name;

  /// 0.0 → 1.0 progress through the entire lesson.
  double get progress {
    if (_lesson == null) return 0.0;
    final total = _totalItemCount;
    if (total == 0) return 0.0;
    return _questionResults.length / total;
  }

  /// Progress within the current stage.
  double get currentStageProgress {
    final current = _stageItemCount;
    if (current == 0) return 0.0;
    return _currentInteractionIndex / current;
  }

  bool get isLastInteraction {
    if (_lesson == null) return true;
    if (_currentStageIndex < _stageCount - 1) return false;
    return _currentInteractionIndex >= _stageItemCount - 1;
  }

  bool get isLastStageItem => _currentInteractionIndex >= _stageItemCount - 1;

  bool get hasSubmitted => currentInteractionState.submitted;
  bool get isAnswerCorrect => currentInteractionState.correct == true;

  // --- Methods ---

  /// Load a lesson by ID and reset all progress state.
  ///
  /// Uses [CourseProvider] only when the cached [Lesson] already has body
  /// content (tests / preloaded full lessons). The course tree holds L1
  /// metadata with empty [Lesson.content], so those fall through to the
  /// v2 supply (Official Anki v2 lessons derive content from cards) and
  /// then to [CourseLoader.loadLessonById] (L2).
  ///
  /// [subLessonId] targets one sub-lesson of a multi-sub-lesson lesson: the
  /// session then plays a synthesized instance holding just that sub-lesson
  /// (see [_targetedSubLessonSession]). Returns `true` if the lesson was
  /// found and loaded.
  Future<bool> loadLesson(String lessonId, {String? subLessonId}) async {
    // Fast-boot hydrates vocabulary/SRS/mistakes in the background right after
    // HomePage paints. Coalesce onto those already-in-flight futures if the
    // learner taps a lesson within the first few milliseconds of launch; once
    // hydrated, all checks below short-circuit synchronously.
    if (CourseLoader.databaseOrNull() != null) {
      final activeCode = switch (_courseProvider.scope) {
        BuiltinCourseScope(languageCode: final code) =>
          LanguageCodes.canonicalize(code),
        _ => LanguageRegistry.instance.defaultCode,
      };
      final needsContent = !LanguageContentStore.of(activeCode).isLoaded ||
          LanguageContentStore.activeCode != activeCode;
      final needsSrs = !_srsProvider.isLoaded;
      final needsGrammar = !_grammarReviewProvider.isLoaded;
      if (needsContent || needsSrs || needsGrammar) {
        await Future.wait([
          if (needsContent) LanguageContentStore.activate(activeCode),
          if (needsSrs) _srsProvider.ensureLoaded(),
          if (needsGrammar) _grammarReviewProvider.ensureLoaded(),
          _mistakeProvider.ensureLoaded(),
        ]);
      } else {
        await _mistakeProvider.ensureLoaded();
      }
    }

    Lesson? lesson = _courseProvider.findLessonById(lessonId);
    if (lesson != null && !_lessonHasBody(lesson)) {
      lesson = null;
    }
    // v2 official-Anki 课时：正文派生自卡（lesson content is derived from
    // the scheduler's cards）。内置课时的 id 不以 `official-anki-` 开头，
    // 直接跳过避免每次打开内置课都多查一次 `anki_course_tree_view`。
    if (lesson == null && lessonId.startsWith('official-anki-')) {
      final v2Outcome = await OfficialAnkiV2LessonContent.lessonFor(lessonId);
      lesson = v2Outcome.lesson;
      final v2Failure = v2Outcome.failure;
      if (lesson == null && v2Failure != null) {
        logger.w(
          'v2 lesson $lessonId derive failed (${v2Failure.name}); '
          'falling back to the v1 pipeline',
        );
      }
    }
    if (lesson == null) {
      try {
        lesson = await CourseLoader.loadLessonById(lessonId);
      } catch (e) {
        logger.w('loadLesson($lessonId) failed: $e');
        lesson = null;
      }
    }
    if (lesson == null) {
      _lesson = null;
      _segments = const [];
      _cachedStages = const [];
      _cachedTotalItemCount = 0;
      _currentSegmentIndex = 0;
      _awaitingSegmentContinue = false;
      _subLessonSession = null;
      _questionResults.clear();
      notifyListeners();
      return false;
    }

    final fresh = lesson;
    _lesson = fresh;
    _recordsMistakes = true; // real lessons always record wrong answers
    await _ankiKeyResolver.ensureOfficialCardIndex(fresh.id);
    final session = _targetedSubLessonSession(fresh, subLessonId);
    _resetToLesson(_reviewSampler.sample(
      session,
      mistakes: _mistakeProvider.entries,
      random: _reviewRandom,
    ));

    notifyListeners();
    return true;
  }

  /// Apply the sub-lesson session targeting for [subLessonId]: when it names
  /// one sub-lesson of a multi-sub-lesson lesson, record the parent context
  /// ([_subLessonSession]) and return a synthesized 1-sub-lesson copy of
  /// [lesson] — the walker's single-segment machinery then plays exactly
  /// that sub-lesson (counters, progress bar, undo and the completion dialog
  /// all become session-scoped for free, and the copy's single segment keeps
  /// its `subLessonId` so the completion sweep records the node). Any other
  /// input returns [lesson] unchanged with the session context cleared.
  Lesson _targetedSubLessonSession(Lesson lesson, String? subLessonId) {
    _subLessonSession = null;
    if (subLessonId == null) return lesson;
    final subs = lesson.content.subLessons;
    if (subs.length < 2) {
      logger.w(
        'sub-lesson session requested for ${lesson.id} but it plays as one '
        'segment; loading the whole lesson',
      );
      return lesson;
    }
    SubLesson? target;
    for (final sub in subs) {
      if (sub.id == subLessonId) target = sub;
    }
    if (target == null) {
      logger.w(
        'sub-lesson $subLessonId not found in ${lesson.id}; '
        'loading the whole lesson',
      );
      return lesson;
    }
    final progress = _progressProvider;
    _subLessonSession = (
      lessonId: lesson.id,
      subLessonId: target.id,
      allSubIds: [for (final sub in subs) sub.id],
      parentWasComplete: progress?.isLessonCompleted(lesson.id) ?? false,
    );
    return lesson.copyWith(
      content: lesson.content.copyWith(subLessons: [target]),
    );
  }

  /// True when [lesson] carries playable content (not L1 tree metadata).
  static bool _lessonHasBody(Lesson lesson) {
    final c = lesson.content;
    return c.stages.isNotEmpty ||
        c.pages.isNotEmpty ||
        c.subLessons.isNotEmpty ||
        c.listeningPhases.isNotEmpty ||
        c.dialogueScene != null ||
        c.readingPassage != null ||
        c.passage.isNotEmpty;
  }

  /// Load an in-memory [Lesson] directly, bypassing the by-id lookup. Used
  /// for synthesized lessons that are not registered in the course tree
  /// (e.g. the Daily Challenge deck assembled at runtime). Resets all
  /// progress state exactly like [loadLesson].
  ///
  /// Pass [recordMistakes] `false` for synthetic review sessions that manage
  /// their own mistake-log pruning (e.g. mistake review) so wrong answers do
  /// not create new entries — avoiding a feedback loop. The flag is reset to
  /// `true` on the next load.
  void loadLessonInstance(Lesson lesson, {bool recordMistakes = true}) {
    _lesson = lesson;
    _recordsMistakes = recordMistakes;
    _subLessonSession = null;
    // Synthetic lessons never hold Official projection rows; the resolve is
    // a cheap indexed lookup that keeps the cache correct for the rare
    // case where the instance actually is a projected lesson.
    unawaited(_ankiKeyResolver.ensureOfficialCardIndex(lesson.id));
    _resetToLesson(_reviewSampler.sample(
      lesson,
      mistakes: _mistakeProvider.entries,
      random: _reviewRandom,
    ));
    notifyListeners();
  }

  /// Apply [lesson] as the current lesson and reset all progression state.
  /// Shared by [loadLesson] and [loadLessonInstance] so the two entry points
  /// can never drift apart.
  void _resetToLesson(Lesson lesson) {
    _currentGuidePageIndex = 0;
    _segments = lesson.segments;
    _cachedStages = [
      for (final segment in _segments) ...segment.stages,
    ];
    _currentSegmentIndex = _resumeSegmentIndex(lesson);
    _currentStageIndex = _segmentStartStage(_currentSegmentIndex);
    _currentInteractionIndex = 0;
    _awaitingSegmentContinue = false;
    _totalMistakes = 0;
    _isComplete = false;
    _completionStarted = false;
    _officialRedoFlushFailed = false;
    _lessonStartTime = DateTime.now();
    _correctAnswers = 0;
    _incorrectAnswers = 0;
    _interactionStates.clear();
    _questionResults.clear();
    _submittedInteractions.clear();
    _srsUndoStack.clear();
    _masteryAttempts = 0;
    _masteryPassed = !lesson.isMastery; // default true for non-mastery lessons
    _captureSegmentBaselines();
    _cachedTotalItemCount = _cachedStages.fold<int>(
      0,
      (sum, stage) => sum + stage.items.length,
    );

    // Register SRS words referenced by ShowWord interactions.
    _registerSrsWords();
    // Register grammar points this lesson teaches.
    _registerGrammarPoints();
  }

  /// Index of the segment a fresh load of [lesson] should start from.
  ///
  /// Sub-lessons already recorded as completed are skipped, so re-entering a
  /// half-walked segmented lesson resumes at its first unfinished sub-lesson
  /// instead of replaying from the top. A lesson that is already complete
  /// replays from the very beginning — a finished lesson is a deliberate
  /// re-run, not an interrupted one — and so does any lesson the progress
  /// provider cannot answer for (tests, synthetic instances).
  int _resumeSegmentIndex(Lesson lesson) {
    final progress = _progressProvider;
    if (_segments.length <= 1 || progress == null) return 0;
    if (progress.isLessonCompleted(lesson.id)) return 0;
    for (var i = 0; i < _segments.length; i++) {
      final subId = _segments[i].subLessonId;
      if (subId == null || !progress.isSubLessonCompleted(lesson.id, subId)) {
        return i;
      }
    }
    // Every sub-lesson is recorded but the lesson itself never settled
    // (e.g. the completion write was interrupted): replay the last segment
    // so the lesson can still finish through the normal path.
    return _segments.length - 1;
  }

  /// First stage index of segment [index] inside the flattened stage list.
  int _segmentStartStage(int index) {
    var start = 0;
    for (var i = 0; i < index && i < _segments.length; i++) {
      start += _segments[i].stages.length;
    }
    return start;
  }

  /// Stage index one past the current segment's last stage — the boundary
  /// [advance] stops at. Equals [_cachedStages.length] for the final segment,
  /// which is what routes the last segment into the completion path.
  int get _segmentEndStage =>
      _segmentStartStage(_currentSegmentIndex) +
      (_segments.isEmpty ? 0 : _segments[_currentSegmentIndex].stages.length);

  void _captureSegmentBaselines() {
    _segmentCorrectBase = _correctAnswers;
    _segmentIncorrectBase = _incorrectAnswers;
    _segmentResultsBase = _questionResults.length;
  }

  void previousGuidePage() {
    if (!isGuide || _isComplete || _currentGuidePageIndex == 0) return;
    _currentGuidePageIndex--;
    notifyListeners();
  }

  void nextGuidePage() {
    if (!isGuide || _isComplete || guidePageCount == 0) return;
    if (_currentGuidePageIndex < guidePageCount - 1) {
      _currentGuidePageIndex++;
      notifyListeners();
      return;
    }
    unawaited(_completeGuide());
  }

  void restartGuide() {
    if (!isGuide) return;
    _currentGuidePageIndex = 0;
    _isComplete = false;
    _completionStarted = false;
    notifyListeners();
  }

  Future<void> _completeGuide() async {
    if (_completionStarted) return;
    _completionStarted = true;
    _isComplete = true;
    notifyListeners();
    try {
      await _completionCoordinator.completeGuide(lessonId: _lesson!.id);
    } catch (e, st) {
      logger.w(
        'Guide completion failed: ${_lesson!.id}',
        error: e,
        stackTrace: st,
      );
    }
  }

  /// Submit the current interaction with a correctness verdict.
  ///
  /// [recordMistake] overrides the lesson-level `recordMistakes` flag for
  /// this one submission — sessions that load with `recordMistakes: false`
  /// (e.g. Anki review) can still opt objectively-graded items into the
  /// mistake log while keeping self-graded flip cards out of it.
  /// [mistakeWordId] attaches a word id to the mistake entry when the
  /// interaction itself does not carry one (Anki cards are not ShowWords).
  void submitInteraction(
    bool correct, {
    String? userAnswerText,
    int? reviewQuality,
    bool? recordMistake,
    String? mistakeWordId,
  }) {
    if (_lesson == null) return;
    final interaction = currentInteraction;
    if (interaction != null && _isAnkiOwned(interaction, mistakeWordId)) {
      unawaited(
        _submitAnkiOwned(
          correct: correct,
          userAnswerText: userAnswerText,
          recordMistake: recordMistake,
          mistakeWordId: mistakeWordId,
        ),
      );
      return;
    }

    _submitStandardInteraction(
      correct,
      userAnswerText: userAnswerText,
      reviewQuality: reviewQuality,
      recordMistake: recordMistake,
      mistakeWordId: mistakeWordId,
    );
  }

  void _submitStandardInteraction(
    bool correct, {
    String? userAnswerText,
    int? reviewQuality,
    bool? recordMistake,
    String? mistakeWordId,
  }) {
    final interaction = currentInteraction;
    if (!correct) {
      _totalMistakes++;
      _incorrectAnswers++;
      _audioController.playRandomErrorSound();
      if (recordMistake ?? _recordsMistakes) {
        _recordMistake(userAnswerText, wordId: mistakeWordId);
      }
    } else {
      _correctAnswers++;
      if (userAnswerText != 'read-aloud-skipped' &&
          userAnswerText != 'read-aloud-degraded') {
        _audioController.playRandomLevelUpSound();
      }
    }

    // Count this item as completed exactly once per pass — guard against a
    // double-submit of the same item inflating the progress counter (which is
    // [_questionResults.length]). retry/reset clear the list, so re-submits
    // after a reset start from zero again.
    final wasAlreadySubmitted =
        _interactionStates[currentInteractionId]?.submitted ?? false;

    _interactionStates[currentInteractionId] = InteractionState(
      submitted: true,
      correct: correct,
      userAnswerText: userAnswerText,
    );

    // Incrementally cache the completion-summary snapshot so the dialog's
    // build path is O(1), and so [progress] (which reads
    // [_questionResults].length) advances by exactly one per submitted item.
    // Guarded by wasAlreadySubmitted so a double-submit of one item doesn't
    // append a duplicate row — the completion summary and the mistake-review
    // zip (which pairs results with entryIds by index) rely on one row per
    // item. retry/reset clear _questionResults, so re-submits after a reset
    // start fresh.
    if (interaction != null && !wasAlreadySubmitted) {
      _questionResults.add(
        QuestionResult(
          prompt: interactionPromptLabel(interaction),
          correct: correct,
          userAnswer: userAnswerText,
          correctAnswer: interactionCorrectAnswerLabel(interaction),
        ),
      );
      // Binary SRS signal: 做对/做错 → pass/fail (same pipeline as flashcards).
      _applySrsOutcome(
        correct: correct,
        reviewQuality: reviewQuality,
        wordId: mistakeWordId,
        interaction: interaction,
      );
      _submittedInteractions.add(_SubmittedInteraction(
        stageIndex: _currentStageIndex,
        interactionIndex: _currentInteractionIndex,
        itemId: currentInteractionId,
        correct: correct,
      ));
    }

    notifyListeners();
  }

  /// Feed lesson exercise grades into FSRS as binary pass/fail (ADR 0028).
  /// Only runs when a concrete word/expression id is known; skips intro-only
  /// ShowWord sentinel ids and unregistered phantoms.
  void _applySrsOutcome({
    required bool correct,
    int? reviewQuality,
    String? wordId,
    required Interaction interaction,
  }) {
    final outcome = ReviewOutcome.fromCorrect(correct);

    String? effectiveWordId = wordId;
    String? expressionId;
    String? grammarPointId;
    if (interaction is ShowWord) {
      if (effectiveWordId == null || effectiveWordId.isEmpty) {
        effectiveWordId = interaction.wordId;
      }
      expressionId = interaction.expressionId;
    } else if (interaction is AnkiCard || interaction is AnkiHtmlCard) {
      // Flip cards studied through the standard lesson path: the assembler
      // ids the interaction '<wordId>-c<ord>' (review sessions re-id them
      // 'anki-review-<wordId>'), so the SRS wordId is recoverable from the
      // interaction id. Without this branch a course-path flip card would
      // never reach the FSRS queue.
      if (effectiveWordId == null || effectiveWordId.isEmpty) {
        effectiveWordId = ankiWordIdFromInteractionId(interaction.id);
      }
    }

    // Capture pre-grade `previous` snapshots so [undoLastInteraction] can
    // roll back the SRS state when the user taps Undo. Captured AFTER
    // registerWord so a never-before-seen word's `previous` reflects the
    // fresh state that registerWord just inserted (the rollback then
    // restores that same fresh state — restoring the new-card "never
    // seen" condition the user expected before this lesson attempt).
    if (effectiveWordId != null &&
        effectiveWordId.isNotEmpty &&
        !effectiveWordId.startsWith(unknownInteractionWordIdPrefix) &&
        !effectiveWordId.startsWith('mistake-review-') &&
        !_isAnkiOwned(interaction, effectiveWordId)) {
      _srsProvider.registerWord(effectiveWordId);
      _srsUndoStack.captureWord(
        effectiveWordId,
        _srsProvider.state[effectiveWordId],
      );
      unawaited(
        reviewQuality == null
            ? _srsProvider.reviewWordOutcome(effectiveWordId, outcome)
            : _srsProvider.reviewWord(effectiveWordId, reviewQuality),
      );
    }

    if (expressionId != null &&
        expressionId.isNotEmpty &&
        !_ankiKeyResolver.isAnkiOwnedId(expressionId)) {
      _srsProvider.registerExpression(expressionId);
      _srsUndoStack.captureExpression(
        expressionId,
        _srsProvider.state[expressionId],
      );
      unawaited(_srsProvider.reviewExpressionOutcome(expressionId, outcome));
    }

    // Grammar points use the same binary pass/fail FSRS path.
    grammarPointId = interactionGrammarPointId(interaction);
    if (grammarPointId != null && grammarPointId.isNotEmpty) {
      _grammarReviewProvider.registerGrammarPoint(grammarPointId);
      _srsUndoStack.captureGrammarPoint(
        grammarPointId,
        _grammarReviewProvider.state[grammarPointId],
      );
      unawaited(
          _grammarReviewProvider.reviewWithOutcome(grammarPointId, outcome));
    }
  }

  /// Shared key-resolution rules + projection-index cache for this lesson
  /// (also feeds the completion service below).
  final AnkiLessonCardKeyResolver _ankiKeyResolver =
      AnkiLessonCardKeyResolver();

  /// Official-Anki completion side effects (unlock / redo flush / quota).
  late final OfficialAnkiLessonCompletionService _ankiCompletion =
      OfficialAnkiLessonCompletionService(keyResolver: _ankiKeyResolver);

  AnkiStudySessionHost? _ankiHost;

  CanonicalCardKey? _canonicalKey(Interaction interaction) =>
      _ankiKeyResolver.canonicalKeyForAnkiInteraction(
        interaction,
        lessonId: _lesson?.id ?? '',
      );

  bool _isAnkiOwned(Interaction interaction, String? wordId) =>
      _ankiKeyResolver.isAnkiOwnedInteraction(
        interaction,
        wordId,
        lessonId: _lesson?.id ?? '',
      );

  /// Whether the currently displayed interaction belongs to an imported
  /// memory-card deck (official projection or legacy card).
  bool get isCurrentInteractionAnkiOwned {
    final interaction = currentInteraction;
    if (interaction == null) return false;
    return _isAnkiOwned(interaction, null);
  }

  AnkiStudySessionHost _ankiSessionHost() {
    final override = AnkiStudySessionHost.debugOverride;
    if (override != null) return override;
    // Doc 35 L2: course-lesson Anki items are practice-only (no ledger
    // write), so the resolver carries no Turna leg anymore.
    return _ankiHost ??= AnkiStudySessionHost(
      resolver: const StudyLedgerResolver(),
    );
  }

  Future<void> _submitAnkiOwned({
    required bool correct,
    String? userAnswerText,
    bool? recordMistake,
    String? mistakeWordId,
  }) async {
    final interaction = currentInteraction;
    if (interaction == null) return;
    final key = _canonicalKey(interaction);
    // ADR 0037: every anki-owned interaction stays out of the language
    // mistake book and Turna FSRS, including a failed or missing commit.
    final controller = await _commitAnkiCourse(interaction, correct, key);
    _applyAnkiCourseSubmit(
      interaction: interaction,
      correct: correct,
      userAnswerText: userAnswerText,
      recordMistake: recordMistake,
      mistakeWordId: mistakeWordId,
      receipt: controller?.lastReceipt,
    );
  }

  void _applyAnkiCourseSubmit({
    required Interaction interaction,
    required bool correct,
    String? userAnswerText,
    bool? recordMistake,
    String? mistakeWordId,
    StudyEventReceipt? receipt,
  }) {
    if (receipt != null) {
      StudyProductAnalytics.instance.record(receipt);
    }

    if (!correct) {
      _totalMistakes++;
      _incorrectAnswers++;
      _audioController.playRandomErrorSound();
      // ADR 0037: imported Anki cards never write the language mistake book.
    } else {
      _correctAnswers++;
      _audioController.playRandomLevelUpSound();
    }
    final wasAlreadySubmitted =
        _interactionStates[currentInteractionId]?.submitted ?? false;
    _interactionStates[currentInteractionId] = InteractionState(
      submitted: true,
      correct: correct,
      userAnswerText: userAnswerText,
    );
    if (!wasAlreadySubmitted) {
      _questionResults.add(
        QuestionResult(
          prompt: interactionPromptLabel(interaction),
          correct: correct,
          userAnswer: userAnswerText,
          correctAnswer: interactionCorrectAnswerLabel(interaction),
        ),
      );
      _submittedInteractions.add(_SubmittedInteraction(
        stageIndex: _currentStageIndex,
        interactionIndex: _currentInteractionIndex,
        itemId: currentInteractionId,
        correct: correct,
      ));
    }
    notifyListeners();
  }

  Future<StudySessionController?> _commitAnkiCourse(
    Interaction interaction,
    bool correct,
    CanonicalCardKey? key,
  ) async {
    final resolved = key ?? _canonicalKey(interaction);
    if (resolved == null) return null;
    final front = interaction is AnkiCard ? interaction.front : '';
    final back = interaction is AnkiCard ? interaction.back : '';
    final item = AnkiStudySessionHost.itemForCourse(
      key: resolved,
      presentation: FlipCardPresentation(
        cardKey: resolved,
        frontText: front,
        backText: back,
        sourceFingerprint: 'lesson',
      ),
      courseId: _lesson?.id ?? '',
      placementId: _lesson?.id ?? '',
    );
    try {
      return await _ankiSessionHost().driveFlip(
        item: item,
        outcome: correct ? RecallOutcome.remembered : RecallOutcome.forgotten,
      );
    } catch (_) {
      return null;
    }
  }

  /// Advance to the next interaction (or stage). Called after the user
  /// acknowledges the current result (tap "Continue" / "Got It").
  void advance() {
    if (_lesson == null || _isComplete || _awaitingSegmentContinue) return;
    final interaction = currentInteraction;
    if (interaction != null &&
        _isAnkiOwned(interaction, null) &&
        !(_interactionStates[currentInteractionId]?.submitted ?? false)) {
      return;
    }

    _currentInteractionIndex++;

    // Check if we've exhausted the current stage.
    if (_currentInteractionIndex >= _stageItemCount) {
      _currentInteractionIndex = 0;
      _currentStageIndex++;

      // Check if all stages are done.
      if (_currentStageIndex >= _stageCount) {
        // Mastery lesson: require 80% accuracy
        if (_lesson!.isMastery) {
          final accuracy =
              _totalItemCount == 0 ? 0.0 : _correctAnswers / _totalItemCount;
          if (accuracy >= 0.8) {
            _masteryPassed = true;
            unawaited(_onLessonCompleted());
          } else {
            _masteryPassed = false;
            // Don't mark complete; UI will show "Try Again" dialog
            notifyListeners();
          }
          return;
        }

        unawaited(_onLessonCompleted());
        return;
      }

      // End of a sub-lesson segment with more to come: pause here rather
      // than flowing into the next sub-lesson's first question. The stage
      // index already points into the next segment, so continuing is just a
      // segment-index bump — but until then [currentInteraction] peeking
      // ahead is harmless: the result dialog is modal and [advance] is
      // gated on [_awaitingSegmentContinue].
      if (_currentStageIndex >= _segmentEndStage) {
        _onSegmentCompleted();
        return;
      }
    }

    notifyListeners();
  }

  /// Records the current segment as finished and parks the walker at the
  /// boundary for the page to show the sub-lesson result dialog.
  void _onSegmentCompleted() {
    final segment = _segments[_currentSegmentIndex];
    _awaitingSegmentContinue = true;
    final lesson = _lesson;
    final progress = _progressProvider;
    final subId = segment.subLessonId;
    if (lesson != null && progress != null && subId != null) {
      // Best-effort: the persisted record only decides where a re-entry
      // resumes, so a failed write costs a replayed sub-lesson, not a lost
      // one — and the pause itself must not fail because of it.
      unawaited(
        progress
            .recordSubLessonCompletion(
          lessonId: lesson.id,
          subLessonId: subId,
        )
            .catchError((Object e, StackTrace st) {
          logger.w(
            'sub-lesson completion record failed '
            '(${lesson.id}::$subId): $e',
            error: e,
            stackTrace: st,
          );
        }),
      );
    }
    notifyListeners();
  }

  /// Continues past a finished segment into the next one. Called by the page
  /// after the sub-lesson result dialog is acknowledged. A no-op anywhere
  /// else, so a stray double-tap cannot skip a sub-lesson.
  void continueToNextSegment() {
    if (!_awaitingSegmentContinue) return;
    if (_currentSegmentIndex >= _segments.length - 1) return;
    _awaitingSegmentContinue = false;
    _currentSegmentIndex++;
    _captureSegmentBaselines();
    notifyListeners();
  }

  /// Rewind the most recently submitted interaction. The SRS layer owns the
  /// durable state rollback; this method restores the visible card and lesson
  /// counters to the same point, then awaits the SRS rollback for every
  /// queue (word / expression / grammar-point) the interaction touched.
  ///
  /// Returns a [Future] that completes with `true` when the UI counters and
  /// the SRS state are both restored; `false` when the SRS rollback gate is
  /// still held by an in-flight grade (the caller should leave the undo
  /// entry in place and re-tap once the gate releases — see
  /// [SrsQueueProvider.undoReview]).
  Future<bool> undoLastInteraction() async {
    if (_submittedInteractions.isEmpty || _awaitingSegmentContinue) {
      return false;
    }
    // Undo may not cross a sub-lesson boundary: rewinding into a finished
    // segment would resurrect its already-reported result while the segment
    // index stays put, desyncing the baselines. Within the current segment
    // the indices the undo restores are exactly the ones that were current.
    if (_submittedInteractions.last.stageIndex <
        _segmentStartStage(_currentSegmentIndex)) {
      return false;
    }
    final last = _submittedInteractions.removeLast();
    _currentStageIndex = last.stageIndex;
    _currentInteractionIndex = last.interactionIndex;
    _interactionStates.remove(last.itemId);
    if (last.correct) {
      if (_correctAnswers > 0) _correctAnswers--;
    } else {
      if (_incorrectAnswers > 0) _incorrectAnswers--;
      if (_totalMistakes > 0) _totalMistakes--;
    }
    if (_questionResults.isNotEmpty) _questionResults.removeLast();
    _isComplete = false;
    _completionStarted = false;
    _officialRedoFlushFailed = false;
    notifyListeners();

    // Roll every entry the rewound interaction added back in LIFO order
    // (one word + zero or one expression + zero or one grammar point).
    return _srsUndoStack.rollbackAll();
  }

  /// Retry a mastery lesson after failing.
  void retryMastery() {
    if (_lesson == null || !_lesson!.isMastery) return;
    _masteryAttempts++;
    _currentSegmentIndex = 0;
    _currentStageIndex = 0;
    _currentInteractionIndex = 0;
    _totalMistakes = 0;
    _isComplete = false;
    _completionStarted = false;
    _officialRedoFlushFailed = false;
    _masteryPassed = false;
    _lessonStartTime = DateTime.now();
    _correctAnswers = 0;
    _incorrectAnswers = 0;
    _interactionStates.clear();
    _questionResults.clear();
    _submittedInteractions.clear();
    _srsUndoStack.clear();
    _awaitingSegmentContinue = false;
    _captureSegmentBaselines();
    notifyListeners();
  }

  /// Reset to beginning of lesson (for retry).
  void reset() {
    _currentSegmentIndex = 0;
    _currentStageIndex = 0;
    _currentInteractionIndex = 0;
    _totalMistakes = 0;
    _isComplete = false;
    _completionStarted = false;
    _officialRedoFlushFailed = false;
    _lessonStartTime = DateTime.now();
    _correctAnswers = 0;
    _incorrectAnswers = 0;
    _interactionStates.clear();
    _questionResults.clear();
    _submittedInteractions.clear();
    _srsUndoStack.clear();
    _awaitingSegmentContinue = false;
    _captureSegmentBaselines();
    notifyListeners();
  }

  // --- Private helpers ---

  int get _stageCount => _stages.length;

  int get _stageItemCount {
    if (_currentStageIndex < 0 || _currentStageIndex >= _stages.length) {
      return 0;
    }
    return _stages[_currentStageIndex].items.length;
  }

  int get _totalItemCount => _cachedTotalItemCount;

  /// Flat (across all stages) 0-based index of the current item.
  int _flatItemIndex() {
    var index = 0;
    for (var s = 0; s < _currentStageIndex && s < _stages.length; s++) {
      index += _stages[s].items.length;
    }
    return index + _currentInteractionIndex;
  }

  /// Register all ShowWord interactions and register their wordIds in SRS.
  void _registerSrsWords() {
    if (_lesson == null) return;
    final wordIds = <String>{};
    final expressionIds = <String>{};
    for (final stage in _stages) {
      for (final item in stage.items) {
        if (item is ShowWord) {
          // Skip the synthetic fallback ShowWord that Interaction.fromJson
          // emits for an unknown/corrupted runtimeType — its wordId is a
          // diagnostic sentinel (unknownInteractionWordIdPrefix + rt), not a
          // real vocab id. Registering it would pollute the SRS queue with a
          // phantom, unanswerable card and record a bogus lesson link.
          if (item.wordId.isNotEmpty &&
              !item.wordId.startsWith(unknownInteractionWordIdPrefix) &&
              !_ankiKeyResolver.isAnkiOwnedId(item.wordId)) {
            wordIds.add(item.wordId);
          }
          if (item.expressionId != null &&
              item.expressionId!.isNotEmpty &&
              !_ankiKeyResolver.isAnkiOwnedId(item.expressionId!)) {
            expressionIds.add(item.expressionId!);
          }
        }
      }
    }
    if (wordIds.isNotEmpty) {
      _srsProvider.registerAll(wordIds);
      _srsProvider.recordLessonLinks(
        wordIds: wordIds,
        lessonId: _lesson!.id,
        lessonName: _lesson!.name,
        type: LinkType.word,
      );
    }
    if (expressionIds.isNotEmpty) {
      _srsProvider.registerAllExpressions(expressionIds);
      _srsProvider.recordLessonLinks(
        wordIds: expressionIds,
        lessonId: _lesson!.id,
        lessonName: _lesson!.name,
        type: LinkType.expression,
      );
    }
  }

  /// Register grammar points this lesson teaches into the grammar-review SRS
  /// queue (keyed by grammarPointId).
  void _registerGrammarPoints() {
    if (_lesson == null) return;
    final ids = _lesson!.content.linkedGrammarPointIds;
    if (ids.isEmpty) return;
    _grammarReviewProvider.registerAll(ids);
    _grammarReviewProvider.recordLessonLinks(
      ids: ids,
      lessonId: _lesson!.id,
      lessonName: _lesson!.name,
    );
  }

  /// Record a wrong answer in the mistake log.
  ///
  /// [wordId] overrides the id derived from the interaction — Anki review
  /// sessions pass the card's SRS word id so weak-word aggregation can see
  /// the mistake (their interactions are not ShowWords).
  void _recordMistake(String? userAnswerText, {String? wordId}) {
    final lesson = _lesson;
    final stage = currentStage;
    final interaction = currentInteraction;
    if (lesson == null || stage == null || interaction == null) return;

    final correctAnswer = interactionCorrectAnswerLabel(interaction);

    var effectiveWordId = wordId;
    if (interaction is ShowWord) effectiveWordId ??= interaction.wordId;

    // Prefer an explicit link on the interaction; fall back to a single
    // lesson-level linked grammar point when unambiguous.
    String? grammarPointId = interactionGrammarPointId(interaction);
    if (grammarPointId == null || grammarPointId.isEmpty) {
      final linked = lesson.content.linkedGrammarPointIds;
      if (linked.length == 1) grammarPointId = linked.first;
    }

    final entry = MistakeEntry(
      id: '${lesson.id}#${stage.id}#${interaction.id}#${DateTime.now().millisecondsSinceEpoch}',
      lessonId: lesson.id,
      stageId: stage.id,
      interactionId: interaction.id,
      wordId: effectiveWordId,
      grammarPointId: grammarPointId,
      interactionSnapshot: interaction,
      userAnswer: userAnswerText ?? '',
      correctAnswer: correctAnswer ?? '',
      timestamp: DateTime.now(),
    );

    _mistakeProvider.record(entry);

    // Grammar due-now on mistake is handled in [_applySrsOutcome] when the
    // interaction carries a grammar link; keep markDue for ambiguous
    // lesson-level single grammar fallback above.
    if (grammarPointId != null &&
        grammarPointId.isNotEmpty &&
        interactionGrammarPointId(interaction) == null) {
      unawaited(_grammarReviewProvider.markDueNow(grammarPointId));
    }
  }

  /// Word / expression ids taught by the current lesson, for the study log
  /// and the unique-words achievement projection. Applies the same filters
  /// as [_registerSrsWords]: skip unknown-interaction sentinels and Anki-owned
  /// ids.
  List<String> lessonWordIds() {
    if (_lesson == null) return const [];
    final ids = <String>{};
    for (final stage in _stages) {
      for (final item in stage.items) {
        if (item is ShowWord) {
          if (item.wordId.isNotEmpty &&
              !item.wordId.startsWith(unknownInteractionWordIdPrefix) &&
              !_ankiKeyResolver.isAnkiOwnedId(item.wordId)) {
            ids.add(item.wordId);
          }
          final expressionId = item.expressionId;
          if (expressionId != null &&
              expressionId.isNotEmpty &&
              !_ankiKeyResolver.isAnkiOwnedId(expressionId)) {
            ids.add(expressionId);
          }
        }
      }
    }
    return ids.toList(growable: false);
  }

  Future<void> _onLessonCompleted() async {
    if (_completionStarted) return;
    _completionStarted = true;
    final lesson = _lesson;
    if (lesson == null) return;

    // The final segment never passes through _onSegmentCompleted — lesson
    // completion replaces its boundary — so sweep every segment's record
    // here, before the settlement side-effects. The adds are idempotent:
    // sub-lessons that already recorded at their boundary no-op, and a
    // boundary write that failed gets its second chance.
    final progress = _progressProvider;
    if (progress != null) {
      for (final segment in _segments) {
        final subId = segment.subLessonId;
        if (subId == null) continue;
        unawaited(
          progress
              .recordSubLessonCompletion(
                  lessonId: lesson.id, subLessonId: subId)
              .catchError((Object e, StackTrace st) {
            logger.w(
              'sub-lesson completion record failed (${lesson.id}::$subId): $e',
              error: e,
              stackTrace: st,
            );
          }),
        );
      }
    }

    try {
      _officialRedoFlushFailed = await _ankiCompletion.onLessonComplete(
        lessonId: lesson.id,
        stages: _stages,
        submitted: [
          for (final s in _submittedInteractions)
            (
              stageIndex: s.stageIndex,
              interactionIndex: s.interactionIndex,
              correct: s.correct,
            ),
        ],
      );
    } catch (e, st) {
      logger.w('Official Anki lesson complete side-effect failed: $e\n$st');
    }

    // Sub-lesson session settlement (ADR 0063): XP/gems pay out for every
    // session (the session is the reward unit); the lesson-level completion
    // record only lands when this session finishes the last remaining
    // sub-lesson of a not-yet-complete parent, and "perfect lesson" then
    // means every sub-lesson was perfect. The sweep above already recorded
    // this sub-lesson's completion; record its perfect here.
    final session = _subLessonSession;
    final sessionPerfect = _totalMistakes == 0;
    var settlesLesson = true;
    var settlesLessonPerfect = false;
    if (session != null) {
      settlesLesson = false;
      if (!session.parentWasComplete) {
        settlesLesson = session.allSubIds.every(
          (id) =>
              id == session.subLessonId ||
              (progress?.isSubLessonCompleted(session.lessonId, id) ?? false),
        );
        if (settlesLesson) {
          settlesLessonPerfect = session.allSubIds.every(
            (id) => id == session.subLessonId
                ? sessionPerfect
                : (progress?.isSubLessonPerfect(session.lessonId, id) ?? false),
          );
        }
      }
      if (sessionPerfect && progress != null) {
        unawaited(
          progress
              .recordSubLessonPerfect(
            lessonId: session.lessonId,
            subLessonId: session.subLessonId,
          )
              .catchError((Object e, StackTrace st) {
            logger.w(
              'sub-lesson perfect record failed '
              '(${session.lessonId}::${session.subLessonId}): $e',
              error: e,
              stackTrace: st,
            );
          }),
        );
      }
    }

    _isComplete = true;
    notifyListeners();
    try {
      await _completionCoordinator.complete(
        lessonId: lesson.id,
        wasPerfect: sessionPerfect,
        correctAnswers: _correctAnswers,
        incorrectAnswers: _incorrectAnswers,
        lessonStartTime: _lessonStartTime,
        wordIds: lessonWordIds(),
        subLessonId: session?.subLessonId,
        settlesLesson: session == null || settlesLesson,
        settlesLessonPerfect: settlesLessonPerfect,
      );
    } catch (e, st) {
      // Fire-and-forget: an unhandled exception here would surface as a
      // framework error after the widget unmounts. Log and swallow so a
      // side-effect failure (XP/gems/stats) doesn't crash the app. The
      // side effects in [LessonCompletionCoordinator] are already
      // individually guarded, this is the outer backstop.
      logger.w('LessonCompletionCoordinator failed: $e\n$st');
    }
  }
}
