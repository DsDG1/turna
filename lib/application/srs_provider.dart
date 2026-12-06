// Package imports:
import 'package:injectable/injectable.dart';

// Project imports:
import 'package:turna/application/srs_queue_provider.dart';
import 'package:turna/domain/review/review_grade.dart';
import 'package:turna/domain/course/lesson_word_link.dart';
import 'package:turna/domain/course/srs_word.dart';
import 'package:turna/domain/review/srs_scheduling_gateway.dart';
import 'package:turna/service/locator.dart';

/// Manages word + expression SRS state in the `srs_states` SQLite table
/// (queue `'srs'`; migrated from [LocalStateKeys.srsState] in schema v7).
@lazySingleton
class SrsProvider extends SrsQueueProvider implements SrsSchedulingGateway {
  SrsProvider(super.appPrefs, super.linkStore, super.srsDao);

  List<SrsWord>? _cachedDueExpressions;
  DateTime? _cachedExpressionComputedAt;
  DateTime? _cachedExpressionValidUntil;
  Set<String>? _cachedDueWordIdSet;
  List<SrsWord>? _dueWordIdSetSource;

  @override
  String get statePrefsKey => LocalStateKeys.srsState;

  @override
  String get queueId => 'srs';

  @override
  String get logTag => 'SrsProvider';

  /// Register a new word as fresh (due immediately) if not yet seen.
  void registerWord(
    String wordId, {
    SrsSourceKind sourceKind = SrsSourceKind.course,
    String sourceId = 'course',
    String? ownerId,
  }) =>
      registerItem(
        wordId,
        type: SrsItemType.word,
        sourceKind: sourceKind,
        sourceId: sourceId,
        ownerId: ownerId,
      );

  /// Register multiple new words.
  void registerAll(Iterable<String> wordIds) =>
      registerAllItems(wordIds, type: SrsItemType.word);

  /// Register a new expression as fresh if not yet seen.
  void registerExpression(String expressionId) =>
      registerItem(expressionId, type: SrsItemType.expression);

  /// Register multiple new expressions.
  void registerAllExpressions(Iterable<String> expressionIds) =>
      registerAllItems(expressionIds, type: SrsItemType.expression);

  /// Bulk-import externally-migrated SRS states (Anki deck import). Existing
  /// ids are skipped so re-imports are idempotent.
  Future<void> bulkImportStates(Map<String, SrsWord> states) =>
      importStates(states);

  /// Remove all entries whose id starts with [prefix] (Anki deck uninstall).
  Future<void> removeByPrefix(String prefix) => removeItemsByPrefix(prefix);

  /// Remove only ids created by a failed import transaction.
  Future<void> rollbackImportedIds(Iterable<String> ids) =>
      removeImportedItems(ids);

  /// Persist first-seen lesson links for words/expressions.
  Future<void> recordLessonLinks({
    required Iterable<String> wordIds,
    required String lessonId,
    required String lessonName,
    LinkType type = LinkType.word,
  }) =>
      recordLinks(
        ids: wordIds,
        lessonId: lessonId,
        lessonName: lessonName,
        type: type,
      );

  String? getLessonNameForWord(String wordId) =>
      linkStore.lessonNameFor(wordId);

  String? getLessonNameForExpression(String expressionId) =>
      linkStore.lessonNameFor(expressionId);

  Future<SrsWord?> reviewWord(String wordId, int quality) =>
      reviewItem(wordId, quality);

  Future<SrsWord?> reviewWithQuality(String wordId, ReviewGrade grade) =>
      reviewWithOutcome(wordId, grade.outcome);

  /// Binary pass/fail for a word (记住·做对 / 没记住·做错).
  @override
  Future<SrsWord?> reviewWordOutcome(
    String wordId,
    ReviewOutcome outcome, {
    String? eventSourceKey,
  }) =>
      reviewWithOutcome(
        wordId,
        outcome,
        eventSourceKey: eventSourceKey,
      );

  Future<bool> undoWordReview(String wordId, SrsWord previous) =>
      undoReview(wordId, previous);

  Future<void> setWordFlags(
    String wordId, {
    bool? suspended,
    bool? buried,
  }) =>
      setItemFlags(wordId, suspended: suspended, buried: buried);

  Future<SrsWord?> reviewExpression(String expressionId, int quality) =>
      reviewItem(expressionId, quality);

  Future<SrsWord?> reviewExpressionWithQuality(
    String expressionId,
    ReviewGrade grade,
  ) =>
      reviewWithOutcome(expressionId, grade.outcome);

  @override
  Future<SrsWord?> reviewExpressionOutcome(
    String expressionId,
    ReviewOutcome outcome, {
    String? eventSourceKey,
  }) =>
      reviewWithOutcome(
        expressionId,
        outcome,
        eventSourceKey: eventSourceKey,
      );

  /// Public surface for [LessonViewModel.undoLastInteraction] to roll back
  /// a word grade captured before the most recent submission. Delegates to
  /// the base class' gate-protected [SrsQueueProvider.undoReview] so an
  /// in-flight grade can't overwrite the restored state. [previous] is the
  /// snapshot taken in [LessonViewModel._applySrsOutcome]; when it is null
  /// (e.g. the grade was for a freshly registered word the lesson never
  /// saw before), we restore the in-memory fresh state, not a freshly
  /// re-registered one — otherwise the undo would silently re-register the
  /// id with a different timestamp.
  @override
  Future<bool> rollbackWord(
    String wordId,
    SrsWord? previous, {
    String? eventSourceKey,
  }) =>
      undoReview(
        wordId,
        previous ?? state[wordId] ?? SrsWord.fresh(wordId),
        eventSourceKey: eventSourceKey,
      );

  /// Same as [rollbackWord] but for the expression queue.
  @override
  Future<bool> rollbackExpression(
    String expressionId,
    SrsWord? previous, {
    String? eventSourceKey,
  }) =>
      undoReview(
        expressionId,
        previous ?? state[expressionId] ?? SrsWord.fresh(expressionId),
        eventSourceKey: eventSourceKey,
      );

  /// Words whose `dueAt` is in the past or now (primary due cache).
  /// Excludes Anki cards so general SRS only reviews course words.
  List<SrsWord> getDueWords([DateTime? now]) => getDueItems(
        typeFilter: SrsItemType.word,
        now: now,
        usePrimaryCache: true,
        excludeAnki: true,
      );

  /// Anki cards whose `dueAt` is in the past or now.
  @override
  List<SrsWord> getDueAnkiWords([DateTime? now]) {
    final cutoff = now ?? DateTime.now();
    return state.values
        .where(
          (w) =>
              (w.wordId.startsWith('anki-') ||
                  w.wordId.startsWith('official-anki-')) &&
              !w.isSuspended &&
              !w.isBuried &&
              !w.dueAt.isAfter(cutoff),
        )
        .toList()
      ..sort((a, b) {
        if (a.isLeech != b.isLeech) return a.isLeech ? 1 : -1;
        return a.dueAt.compareTo(b.dueAt);
      });
  }

  /// Stable identity set of due word ids — derived from the primary due list
  /// instance so `context.select` equality holds while that cache is valid,
  /// and rebuilt automatically once the `[computedAt, validUntil)` window
  /// expires (a card crossing its dueAt by wall clock alone must surface here,
  /// not wait for the next write).
  Set<String> get dueWordIdSet {
    final due = getDueWords();
    final cached = _cachedDueWordIdSet;
    if (cached != null && identical(due, _dueWordIdSetSource)) return cached;
    _dueWordIdSetSource = due;
    return _cachedDueWordIdSet = due.map((w) => w.wordId).toSet();
  }

  /// Expressions whose `dueAt` is in the past or now (secondary cache, same
  /// `[computedAt, validUntil)` wall-clock validity as the primary cache).
  List<SrsWord> getDueExpressions([DateTime? now]) {
    final cutoff = now ?? DateTime.now();
    if (_cachedDueExpressions != null &&
        !cutoff.isBefore(_cachedExpressionComputedAt!) &&
        (_cachedExpressionValidUntil == null ||
            cutoff.isBefore(_cachedExpressionValidUntil!))) {
      return _cachedDueExpressions!;
    }
    final computed = computeDueItemsDetailed(
      typeFilter: SrsItemType.expression,
      now: cutoff,
      excludeAnki: true,
    );
    _cachedDueExpressions = computed.due;
    _cachedExpressionComputedAt = cutoff;
    _cachedExpressionValidUntil = computed.nextDueAt;
    return computed.due;
  }

  List<SrsWord> getMixedWords(int n) {
    final seen = state.values
        .where((w) =>
            w.type == SrsItemType.word &&
            !w.wordId.startsWith('anki-') &&
            !w.wordId.startsWith('official-anki-') &&
            w.reps >= 1)
        .toList();
    seen.shuffle();
    return seen.take(n).toList();
  }

  List<SrsWord> getMixedExpressions(int n) {
    final seen = state.values
        .where((w) =>
            w.type == SrsItemType.expression &&
            !w.wordId.startsWith('anki-') &&
            !w.wordId.startsWith('official-anki-') &&
            w.reps >= 1)
        .toList();
    seen.shuffle();
    return seen.take(n).toList();
  }

  List<SrsWord> getLapseWords() {
    return state.values
        .where((w) =>
            w.type == SrsItemType.word &&
            !w.wordId.startsWith('anki-') &&
            !w.wordId.startsWith('official-anki-') &&
            w.lapses > 0)
        .toList()
      ..sort((a, b) => b.lapses.compareTo(a.lapses));
  }

  List<SrsWord> getLapseExpressions() {
    return state.values
        .where((w) =>
            w.type == SrsItemType.expression &&
            !w.wordId.startsWith('anki-') &&
            !w.wordId.startsWith('official-anki-') &&
            w.lapses > 0)
        .toList()
      ..sort((a, b) => b.lapses.compareTo(a.lapses));
  }

  ({
    int wordSeen,
    int wordRegistered,
    int exprSeen,
    int exprRegistered,
    int lapseTotal,
  })? _cachedCounts;

  ({
    int wordSeen,
    int wordRegistered,
    int exprSeen,
    int exprRegistered,
    int lapseTotal,
  }) _ensureCounts() {
    final cached = _cachedCounts;
    if (cached != null) return cached;
    var wordSeen = 0;
    var wordRegistered = 0;
    var exprSeen = 0;
    var exprRegistered = 0;
    var lapseTotal = 0;
    for (final w in state.values) {
      if (w.wordId.startsWith('anki-') ||
          w.wordId.startsWith('official-anki-')) {
        continue;
      }
      if (w.type == SrsItemType.word) {
        wordRegistered++;
        if (w.reps >= 1) wordSeen++;
        if (w.lapses > 0) lapseTotal++;
      } else if (w.type == SrsItemType.expression) {
        exprRegistered++;
        if (w.reps >= 1) exprSeen++;
        if (w.lapses > 0) lapseTotal++;
      }
    }
    return _cachedCounts = (
      wordSeen: wordSeen,
      wordRegistered: wordRegistered,
      exprSeen: exprSeen,
      exprRegistered: exprRegistered,
      lapseTotal: lapseTotal,
    );
  }

  /// Cached count of non-Anki words + expressions with lapses > 0.
  int get lapseCount => _ensureCounts().lapseTotal;

  /// Count of due Anki cards without allocating/sorting the list.
  int get dueAnkiCount {
    final cutoff = DateTime.now();
    var count = 0;
    for (final w in state.values) {
      if ((w.wordId.startsWith('anki-') ||
              w.wordId.startsWith('official-anki-')) &&
          !w.isSuspended &&
          !w.isBuried &&
          !w.dueAt.isAfter(cutoff)) {
        count++;
      }
    }
    return count;
  }

  @override
  int get dueCount => getDueWords().length;
  int get totalSeen => _ensureCounts().wordSeen;
  int get totalRegistered => _ensureCounts().wordRegistered;

  @override
  int get expressionDueCount => getDueExpressions().length;
  int get expressionTotalSeen => _ensureCounts().exprSeen;
  int get expressionTotalRegistered => _ensureCounts().exprRegistered;

  @override
  void invalidateDueCaches() {
    super.invalidateDueCaches();
    _cachedDueExpressions = null;
    _cachedExpressionComputedAt = null;
    _cachedExpressionValidUntil = null;
    _cachedDueWordIdSet = null;
    _dueWordIdSetSource = null;
    _cachedCounts = null;
  }
}
