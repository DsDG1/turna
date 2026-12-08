// Dart imports:
import 'dart:convert';

// Flutter imports:
import 'package:flutter/foundation.dart';

// Package imports:
import 'package:get_it/get_it.dart';

// Project imports:
import 'package:turna/application/lesson_link_store.dart';
import 'package:turna/application/review_dashboard/review_data_revision.dart';
import 'package:turna/core/fsrs_engine.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/core/sm2.dart';
import 'package:turna/domain/review/review_grade.dart';
import 'package:turna/core/srs_scheduler.dart';
import 'package:turna/domain/repositories/i_review_history_store.dart';
import 'package:turna/domain/review/review_history.dart';
import 'package:turna/domain/repositories/i_srs_state_store.dart';
import 'package:turna/domain/course/language_codes.dart';
import 'package:turna/domain/course/lesson_word_link.dart';
import 'package:turna/domain/course/srs_word.dart';
import 'package:turna/service/locator.dart';

/// Shared SRS queue machinery for [SrsProvider] and [GrammarReviewProvider].
///
/// Default scheduler is FSRS ([FsrsEngine], ADR 0028). SM-2 remains available
/// for tests via [setSchedulerForTesting]. Subclasses supply [statePrefsKey]
/// (legacy blob key, used only for the one-time v7 migration) / [queueId] /
/// [logTag] and thin public API wrappers. See ADR 0013 and ADR 0021.
///
/// State is persisted in SQLite (`srs_states`, via [ISrsStateStore]); an in-memory
/// `Map<String, SrsWord>` cache (`_cachedState`) is the synchronous read source
/// so the many synchronous consumers (`dueCount`, `getDueWords()`,
/// `context.select`) are untouched. Call [ensureLoaded] once at startup (before
/// the UI reads state) to hydrate the cache; writes are write-through.
abstract class SrsQueueProvider extends ChangeNotifier {
  SrsQueueProvider(this.appPrefs, this.linkStore, this.srsDao) {
    engine = _buildFsrsEngine();
  }

  final AppPrefs appPrefs;
  final LessonLinkStore linkStore;
  final ISrsStateStore srsDao;

  /// Production default: continuous FSRS memory model (ADR 0028).
  late SrsScheduler engine;

  /// Builtin language whose rows are in the in-memory cache. Null = all
  /// languages (Anki / postpone paths).
  String? _languageFilter = LanguageCodes.turkish;

  String get languageFilter => _languageFilter ?? LanguageCodes.turkish;

  Future<void> setLanguageFilter(String? languageCode) async {
    final next =
        languageCode == null ? null : LanguageCodes.canonicalize(languageCode);
    if (next == _languageFilter && _loaded) return;
    _languageFilter = next;
    _loadGeneration++;
    _loaded = false;
    _cachedState = null;
    invalidateDueCaches();
    await ensureLoaded();
    // Bump only after the new language is hydrated: a bump issued while
    // [state] is still empty lets revision-keyed consumers (dashboard /
    // insights) cache an empty snapshot under the fresh revision.
    _bumpReviewDataRevision();
  }

  void _bumpReviewDataRevision() {
    try {
      if (GetIt.I.isRegistered<ReviewDataRevision>()) {
        GetIt.I<ReviewDataRevision>().bump();
      }
    } catch (_) {/* ReviewDataRevision optional — best-effort bump */}
  }

  /// Override scheduler in unit tests (e.g. deterministic SM-2).
  @visibleForTesting
  void setSchedulerForTesting(SrsScheduler scheduler) {
    engine = scheduler;
  }

  double _readDesiredRetention() {
    final raw = appPrefs.preferences
        .getDouble(LocalStateKeys.srsDesiredRetention, defaultValue: 0.9)
        .getValue();
    return raw.clamp(0.8, 0.95);
  }

  List<double>? _readFsrsParameters() {
    final raw = appPrefs.preferences
        .getString(LocalStateKeys.srsFsrsParameters, defaultValue: '')
        .getValue();
    if (raw.isEmpty) return null;
    try {
      final decoded = jsonDecode(raw);
      if (decoded is! List) return null;
      final list = decoded.map((e) => (e as num).toDouble()).toList();
      if (list.length != 21) return null;
      return list;
    } catch (_) {
      return null;
    }
  }

  FsrsEngine _buildFsrsEngine() => FsrsEngine(
        desiredRetention: _readDesiredRetention(),
        parameters: _readFsrsParameters(),
      );

  /// Rebuild the FSRS engine when the user changes target retention.
  /// No-op when tests have injected [Sm2Engine] (or another non-FSRS engine).
  void setDesiredRetention(double value) {
    if (engine is Sm2Engine) return;
    final clamped = value.clamp(0.8, 0.95);
    engine = FsrsEngine(
      desiredRetention: clamped,
      parameters: _readFsrsParameters(),
    );
  }

  /// Apply optimized FSRS weights (or null to restore defaults).
  Future<void> setFsrsParameters(List<double>? parameters) async {
    if (parameters == null || parameters.isEmpty) {
      await appPrefs.setString(LocalStateKeys.srsFsrsParameters, '');
    } else {
      await appPrefs.setString(
        LocalStateKeys.srsFsrsParameters,
        jsonEncode(parameters),
      );
    }
    if (engine is Sm2Engine) return;
    engine = _buildFsrsEngine();
  }

  /// Whether personalized weights are stored.
  bool get hasCustomFsrsParameters {
    final raw = appPrefs.preferences
        .getString(LocalStateKeys.srsFsrsParameters, defaultValue: '')
        .getValue();
    return raw.isNotEmpty;
  }

  /// Preview next interval days for [outcome] without mutating state.
  int previewOutcomeDays(SrsWord word, ReviewOutcome outcome) =>
      engine.previewIntervalDays(word, outcome.quality);

  /// Preview the next failed-review delay with the same local-day history
  /// context used by [reviewItem]. Returns `null` for non-FSRS schedulers.
  Future<int?> previewFailMinutesFor(
    SrsWord word, {
    DateTime? now,
  }) async {
    final eng = engine;
    if (eng is! FsrsEngine) return null;
    final reviewedAt = now ?? DateTime.now();
    var sameDayFails = 0;
    final reviewDao = _effectiveReviewDao;
    if (reviewDao != null) {
      try {
        sameDayFails = await reviewDao.countFailsOnLocalDay(
          word.wordId,
          reviewedAt,
          languageCode: languageFilter,
        );
      } catch (_) {
        sameDayFails = 0;
      }
    }
    return eng.previewFailMinutes(
      word,
      sameDayFailsBefore: sameDayFails,
    );
  }

  /// Binary review API (ADR 0028). Prefer this over raw quality ints.
  Future<SrsWord?> reviewWithOutcome(
    String id,
    ReviewOutcome outcome, {
    String? eventSourceKey,
  }) =>
      reviewItem(id, outcome.quality, eventSourceKey: eventSourceKey);

  /// Legacy prefs key for the JSON state blob. Used only as the migration
  /// source when hydrating from an empty SQLite table for the first time.
  @protected
  String get statePrefsKey;

  /// Discriminator stored on each `srs_states` row (`'srs'` / `'grammar'`).
  @protected
  String get queueId;

  /// Tag used in logger messages.
  @protected
  String get logTag;

  Map<String, SrsWord>? _cachedState;
  List<SrsWord>? _cachedDueItems;
  ({SrsItemType? type, bool excludeAnki})? _cachedDueArgs;
  DateTime? _cachedDueComputedAt;
  DateTime? _cachedDueValidUntil;
  bool _loaded = false;

  /// Whether [ensureLoaded] has completed for the current language filter.
  bool get isLoaded => _loaded;

  /// Monotonic token bumped by [setLanguageFilter] and [reloadFromStorage].
  /// A hydration run or in-flight grade started under an older token discards
  /// its result — a slow load for language A must not merge into the cache
  /// after the user already switched to B, and a pre-reload grade must not
  /// commit the pre-reload map over freshly restored rows.
  int _loadGeneration = 0;

  /// In-flight hydration latch: concurrent [ensureLoaded] callers join the
  /// same future instead of racing a second load or returning before the
  /// cache is hydrated. [_loadingGeneration] is the token the in-flight run
  /// was started under; a bumped [_loadGeneration] makes the latch stale so
  /// the next caller starts a fresh load under the new filter.
  Future<void>? _loading;
  int _loadingGeneration = -1;

  /// Ids with a grade currently in flight (between [reviewItem] start and the
  /// completion of its DB persists). [undoReview] refuses while a grade is in
  /// flight so the grade can't overwrite an undo restored mid-grade.
  final Set<String> _gradesInFlight = {};

  IReviewHistoryStore? _reviewDao;
  bool _reviewDaoResolved = false;

  /// The review-history DAO, lazily resolved from the DI container so the base
  /// class doesn't force every test to inject it. Null when unavailable (tests
  /// without DI) - review-event logging is then silently skipped. Resolved once
  /// and cached; [IReviewHistoryStore] transitively needs `CourseDatabase`, so it
  /// only resolves in production (where [setupLocator] has opened the DB).
  IReviewHistoryStore? get _effectiveReviewDao {
    if (_reviewDaoResolved) return _reviewDao;
    _reviewDaoResolved = true;
    try {
      _reviewDao = GetIt.instance<IReviewHistoryStore>();
    } catch (_) {
      _reviewDao = null;
    }
    return _reviewDao;
  }

  /// Inject a [IReviewHistoryStore] directly for tests that assert on events.
  @visibleForTesting
  void setReviewHistoryDaoForTesting(IReviewHistoryStore dao) {
    _reviewDao = dao;
    _reviewDaoResolved = true;
  }

  String get _migratedFlag => 'srs.migratedToSqlite.$queueId';

  /// id -> current [SrsWord]. Never-seen ids are absent. Returns an empty map
  /// until [ensureLoaded] hydrates from SQLite; callers must await
  /// [ensureLoaded] before reading pre-existing state.
  Map<String, SrsWord> get state {
    _cachedState ??= <String, SrsWord>{};
    return _cachedState!;
  }

  /// Hydrate the in-memory cache from SQLite. On the first hydrate of an empty
  /// table, transparently migrates the legacy prefs blob (if any) and backfills
  /// the DB. Idempotent; safe to call multiple times. Concurrent callers join
  /// the in-flight load (when it still belongs to the current generation), and
  /// a failed load leaves [_loaded] false so the next call retries.
  Future<void> ensureLoaded() {
    if (_loaded) return Future.value();
    final inFlight = _loading;
    if (inFlight != null && _loadingGeneration == _loadGeneration) {
      return inFlight;
    }
    final generation = _loadGeneration;
    late final Future<void> future;
    future = _hydrate(generation).whenComplete(() {
      if (identical(_loading, future)) _loading = null;
    });
    _loading = future;
    _loadingGeneration = generation;
    return future;
  }

  Future<void> _hydrate(int generation) async {
    final filterAtStart = _languageFilter;
    try {
      var loaded = await srsDao.loadQueue(
        queueId,
        languageCode: filterAtStart,
      );
      if (loaded.isEmpty && !_migrationDone()) {
        loaded = await _migrateFromPrefs(filterAtStart);
      }
      // A newer setLanguageFilter/reloadFromStorage superseded this run; its
      // own load owns the cache now. Merging here would mix languages or
      // resurrect rows the reload just pruned.
      if (_loadGeneration != generation) return;
      final current = _cachedState ?? <String, SrsWord>{};
      // Merge: don't clobber in-memory mutations made before load completed.
      for (final e in loaded.entries) {
        current.putIfAbsent(e.key, () => e.value);
      }
      _cachedState = current;
      _loaded = true;
      invalidateDueCaches();
      notifyListeners();
    } catch (e, st) {
      logger.w('$logTag ensureLoaded failed: $e', stackTrace: st);
      _cachedState ??= <String, SrsWord>{};
    }
  }

  /// Force the in-memory queue to match SQLite after an external transactional
  /// restore or bulk schedule edit.
  /// Bumps [_loadGeneration] so a still-running [ensureLoaded] started before
  /// the restore discards its result instead of merging pre-restore rows back
  /// in, and bumps the review-data revision so revision-keyed dashboards drop
  /// snapshots computed from the pre-restore tables.
  Future<void> reloadFromStorage() async {
    _loadGeneration++;
    final loaded = await srsDao.loadQueue(
      queueId,
      languageCode: _languageFilter,
    );
    _cachedState = loaded;
    _loaded = true;
    invalidateDueCaches();
    notifyListeners();
    _bumpReviewDataRevision();
  }

  bool _migrationDone() => appPrefs.preferences
      .getBool(_migratedFlag, defaultValue: false)
      .getValue();

  /// One-time migration of the legacy prefs blob into SQLite. Returns the
  /// parsed map (empty on parse failure). Always marks the migration done so a
  /// corrupt blob is not retried. [languageCode] is the filter captured when
  /// the hydration run started, so a switch racing the load can't re-tag the
  /// backfilled rows.
  Future<Map<String, SrsWord>> _migrateFromPrefs(String? languageCode) async {
    final raw = appPrefs.preferences
        .getString(statePrefsKey, defaultValue: '{}')
        .getValue();
    Map<String, SrsWord> migrated = {};
    try {
      final decoded = jsonDecode(raw) as Map<String, dynamic>;
      migrated = decoded.map(
        (k, v) => MapEntry(k, SrsWord.fromJson(v as Map<String, dynamic>)),
      );
      if (migrated.isNotEmpty) {
        await srsDao.upsertBatch(
          queueId,
          migrated.values,
          languageCode: languageCode ?? LanguageCodes.turkish,
        );
      }
    } catch (e) {
      logger.w('$logTag legacy blob parse failed; starting empty: $e');
    }
    await appPrefs.preferences.setBool(_migratedFlag, true);
    return migrated;
  }

  /// Register [id] as fresh if unseen.
  @protected
  void registerItem(
    String id, {
    SrsItemType type = SrsItemType.word,
    SrsSourceKind sourceKind = SrsSourceKind.builtin,
    String? sourceId,
    String? ownerId,
  }) {
    final current = state;
    if (current.containsKey(id)) return;
    final fresh = SrsWord.fresh(id).copyWith(
      type: type,
      sourceKind: queueId == 'grammar' ? SrsSourceKind.grammar : sourceKind,
      sourceId: queueId == 'grammar' ? 'grammar' : (sourceId ?? languageFilter),
      ownerId: ownerId,
    );
    current[id] = fresh;
    // Persist only the newly registered row. Rewriting the whole queue here
    // was an O(queue) amplification per unseen word (a 10k-card import made
    // every answered question rewrite 10k rows) and it raced the graded-row
    // upsert the caller fires right after: drift executes same-connection
    // writes in dispatch order, so fresh-then-graded leaves the graded row
    // durable, but a full-queue batch made that ordering window wide.
    _commit(current);
    _writeBatch([fresh]);
    _bumpReviewDataRevision();
  }

  /// Register many ids as fresh.
  @protected
  void registerAllItems(
    Iterable<String> ids, {
    SrsItemType type = SrsItemType.word,
    SrsSourceKind sourceKind = SrsSourceKind.builtin,
    String? sourceId,
    String? ownerId,
  }) {
    final current = state;
    final newlyAdded = <SrsWord>[];
    for (final id in ids) {
      if (!current.containsKey(id)) {
        final fresh = SrsWord.fresh(id).copyWith(
          type: type,
          sourceKind: queueId == 'grammar' ? SrsSourceKind.grammar : sourceKind,
          sourceId:
              queueId == 'grammar' ? 'grammar' : (sourceId ?? languageFilter),
          ownerId: ownerId,
        );
        current[id] = fresh;
        newlyAdded.add(fresh);
      }
    }
    if (newlyAdded.isNotEmpty) {
      // Same incremental persistence contract as [registerItem].
      _commit(current);
      _writeBatch(newlyAdded);
      _bumpReviewDataRevision();
    }
  }

  /// Merge externally-migrated states (e.g. an Anki deck import) into the
  /// queue. Existing ids are left untouched so re-imports stay idempotent -
  /// the caller's per-id skip and this check together make double imports
  /// harmless.
  @protected
  Future<void> importStates(Map<String, SrsWord> incoming) async {
    final current = state;
    final newlyAdded = <SrsWord>[];
    for (final entry in incoming.entries) {
      if (!current.containsKey(entry.key)) {
        current[entry.key] = entry.value;
        newlyAdded.add(entry.value);
      }
    }
    if (newlyAdded.isEmpty) return;
    _commit(current);
    await _writeBatch(newlyAdded);
    _bumpReviewDataRevision();
  }

  /// Remove every entry whose id starts with [prefix] (e.g. uninstalling an
  /// imported Anki deck removes its `anki-<importId>-` entries).
  @protected
  Future<void> removeItemsByPrefix(String prefix) async {
    final current = state;
    final keys = current.keys.where((k) => k.startsWith(prefix)).toList();
    for (final key in keys) {
      current.remove(key);
    }
    if (keys.isNotEmpty) _commit(current);
    try {
      await srsDao.deleteByPrefix(prefix, queue: queueId);
    } catch (e, st) {
      logger.w('$logTag removeItemsByPrefix failed: $e', stackTrace: st);
    }
    // Cards left the queue: revision-keyed dashboards must drop snapshots
    // that still count them (and their just-deleted review events).
    _bumpReviewDataRevision();
  }

  /// Schedule a review for [id], gated against concurrent undo. The UI enables
  /// Undo as soon as a grade is submitted (before this writes); without the
  /// gate, an undo fired during the fail-path await would be overwritten when
  /// this resumes. See [_gradesInFlight].
  @protected
  Future<SrsWord?> reviewItem(
    String id,
    int quality, {
    String? eventSourceKey,
  }) async {
    _gradesInFlight.add(id);
    try {
      return await _doReviewItem(
        id,
        quality,
        eventSourceKey: eventSourceKey,
      );
    } finally {
      _gradesInFlight.remove(id);
    }
  }

  /// Returns null if unknown. Records [lastReviewedAt] and appends a row to
  /// `review_events` (when a [IReviewHistoryStore] is available) so the
  /// memory-curve features have per-card history. Uses [engine] (FSRS by
  /// default).
  Future<SrsWord?> _doReviewItem(
    String id,
    int quality, {
    String? eventSourceKey,
  }) async {
    final current = state;
    final word = current[id];
    if (word == null) return null;
    final reviewedAt = DateTime.now();
    // Grade under the language the card was hydrated with: every DB write
    // below uses this snapshot, and the in-memory commit is skipped if a
    // language switch raced an await in here — otherwise a Turkish card's
    // grade would land in the French row and clobber the French cache.
    // [_loadGeneration] additionally guards against a same-language
    // [reloadFromStorage] swapping _cachedState mid-grade.
    final filterAtStart = _languageFilter;
    final generationAtStart = _loadGeneration;
    final languageAtStart = filterAtStart ?? LanguageCodes.turkish;

    // Same-day fail ladder needs how many fails already logged today.
    var sameDayFails = 0;
    final reviewDao = _effectiveReviewDao;
    if (quality < 3 && reviewDao != null) {
      try {
        sameDayFails = await reviewDao.countFailsOnLocalDay(
          id,
          reviewedAt,
          languageCode: languageAtStart,
        );
      } catch (_) {
        sameDayFails = 0;
      }
    }

    final SrsWord graded;
    final eng = engine;
    if (eng is FsrsEngine) {
      graded = eng.reviewWithFailContext(
        word,
        quality,
        now: reviewedAt,
        sameDayFailsBefore: sameDayFails,
      );
    } else {
      graded = eng.review(word, quality, now: reviewedAt);
    }
    final updated = graded.copyWith(lastReviewedAt: reviewedAt);
    current[id] = updated;
    if (_languageFilter == filterAtStart) {
      // A same-language reload (restore / pack re-import) swapped
      // _cachedState mid-grade: committing [current] would repoint the
      // cache to the pre-reload map and drop the reloaded rows. Merge the
      // graded row into the live map instead — the upsert below lands the
      // same row in the DB either way.
      final live = _loadGeneration == generationAtStart ? current : state;
      live[id] = updated;
      _commit(live);
    }
    try {
      await srsDao.upsert(
        queueId,
        updated,
        languageCode: languageAtStart,
      );
    } catch (e, st) {
      logger.w('$logTag reviewItem persist failed: $e', stackTrace: st);
    }
    if (reviewDao != null) {
      try {
        await reviewDao.insertEvent(ReviewEventRecord(
          cardId: id,
          queue: queueId,
          reviewedAt: reviewedAt,
          quality: quality.clamp(0, 5),
          prevIntervalDays: word.intervalDays,
          nextIntervalDays: updated.intervalDays,
          prevEase: word.ease,
          nextEase: updated.ease,
          reps: updated.reps,
          lapses: updated.lapses,
          type: updated.type,
          sourceKey: eventSourceKey,
          sourceKind:
              queueId == 'grammar' ? SrsSourceKind.grammar : updated.sourceKind,
          sourceId: queueId == 'grammar' ? 'grammar' : updated.sourceId,
          ownerId: updated.ownerId,
          languageCode: languageAtStart,
        ));
        // Review data actually changed: invalidate dashboard/insights caches
        // (Plan 3 §16.5). Guarded — tests construct this provider without DI.
        _bumpReviewDataRevision();
      } catch (e, st) {
        logger.w('$logTag reviewEvent record failed: $e', stackTrace: st);
      }
    }
    return updated;
  }

  /// Roll back a known set of newly imported ids without touching older
  /// states that share the same import prefix.
  @protected
  Future<void> removeImportedItems(Iterable<String> ids) async {
    final uniqueIds = ids.toSet();
    if (uniqueIds.isEmpty) return;
    final current = state;
    var changed = false;
    for (final id in uniqueIds) {
      changed = current.remove(id) != null || changed;
    }
    if (changed) _commit(current);
    // Scope to this queue in one statement; an unscoped delete would also
    // drop a same-wordId row living in another queue/language's pool.
    await srsDao.deleteMany(uniqueIds, queue: queueId);
    _bumpReviewDataRevision();
  }

  /// Restore the state captured immediately before the latest review of [id]
  /// and remove that review event. The caller owns the one-step undo stack.
  ///
  /// Returns false (without restoring) if a grade for [id] is still in flight
  /// - the UI enables Undo before [reviewItem] writes, so refusing here
  /// prevents the in-flight grade from overwriting the restored state when it
  /// resumes. The caller leaves the undo entry in place and retries once the
  /// grade completes.
  @protected
  Future<bool> undoReview(
    String id,
    SrsWord previous, {
    String? eventSourceKey,
  }) async {
    if (_gradesInFlight.contains(id)) return false;
    final current = state;
    // Same snapshot pattern as _doReviewItem: the event deletes below await,
    // so a language switch racing them must not re-tag the restored row or
    // write the old language's word into the new language's cache.
    // [_loadGeneration] additionally guards against a same-language
    // [reloadFromStorage] swapping _cachedState mid-undo.
    final filterAtStart = _languageFilter;
    final generationAtStart = _loadGeneration;
    final languageAtStart = filterAtStart ?? LanguageCodes.turkish;
    final reviewDao = _effectiveReviewDao;
    // The review write and its history event are persisted independently, so
    // the user can reach Undo before the event insert finishes. Restoring the
    // captured state is still safe; deleting the event is best-effort.
    if (reviewDao != null) {
      if (eventSourceKey == null) {
        await reviewDao.deleteLatestForCard(id, languageCode: languageAtStart);
      } else {
        await reviewDao.deleteBySourceKey(eventSourceKey);
      }
    }
    if (_languageFilter == filterAtStart) {
      // Same reload race as _doReviewItem: a bumped generation means the
      // cache was swapped mid-await — merge into the live map instead of
      // committing the stale pre-reload map.
      final live = _loadGeneration == generationAtStart ? current : state;
      live[id] = previous;
      _commit(live);
    }
    try {
      await srsDao.upsert(
        queueId,
        previous,
        languageCode: languageAtStart,
      );
    } catch (e, st) {
      logger.w('$logTag undo persist failed: $e', stackTrace: st);
    }
    // The review event above was deleted and the card state rolled back —
    // revision-keyed dashboard/insights caches still count the undone review
    // until they see a new revision.
    _bumpReviewDataRevision();
    return true;
  }

  /// Update imported Anki flags while preserving all scheduling fields.
  @protected
  Future<void> setItemFlags(
    String id, {
    bool? suspended,
    bool? buried,
  }) async {
    final current = state[id];
    if (current == null) return;
    final updated = current.copyWith(
      isSuspended: suspended ?? current.isSuspended,
      isBuried: buried ?? current.isBuried,
    );
    state[id] = updated;
    _commit(state);
    try {
      await srsDao.upsert(
        queueId,
        updated,
        languageCode: languageFilter,
      );
    } catch (e, st) {
      logger.w('$logTag flag persist failed: $e', stackTrace: st);
    }
    _bumpReviewDataRevision();
  }

  /// Due items, optionally filtered by [typeFilter]. Uses the primary due
  /// cache when [usePrimaryCache] is true. The cache is keyed on the filter
  /// args (callers with different filters can't poison each other) and stays
  /// valid for cutoffs in `[computedAt, validUntil)` — the wall-clock window
  /// during which the due set cannot change on its own. State writes always
  /// invalidate it via [invalidateDueCaches].
  @protected
  List<SrsWord> getDueItems({
    SrsItemType? typeFilter,
    DateTime? now,
    bool usePrimaryCache = true,
    bool excludeAnki = false,
  }) {
    final cutoff = now ?? DateTime.now();
    final args = (type: typeFilter, excludeAnki: excludeAnki);
    if (usePrimaryCache &&
        _cachedDueItems != null &&
        _cachedDueArgs == args &&
        !cutoff.isBefore(_cachedDueComputedAt!) &&
        (_cachedDueValidUntil == null ||
            cutoff.isBefore(_cachedDueValidUntil!))) {
      return _cachedDueItems!;
    }
    final computed = computeDueItemsDetailed(
      typeFilter: typeFilter,
      now: cutoff,
      excludeAnki: excludeAnki,
    );
    if (usePrimaryCache) {
      _cachedDueItems = computed.due;
      _cachedDueArgs = args;
      _cachedDueComputedAt = cutoff;
      _cachedDueValidUntil = computed.nextDueAt;
    }
    return computed.due;
  }

  /// Computes due items plus [nextDueAt] — the earliest not-yet-due `dueAt`
  /// under the same filters, i.e. when the due set can next change by wall
  /// clock alone (and therefore how long the [due] list may be cached).
  @protected
  ({List<SrsWord> due, DateTime? nextDueAt}) computeDueItemsDetailed({
    SrsItemType? typeFilter,
    DateTime? now,
    bool excludeAnki = false,
  }) {
    final cutoff = now ?? DateTime.now();
    DateTime? nextDue;
    final result = state.values.where(
      (w) {
        final eligible = (typeFilter == null || w.type == typeFilter) &&
            (!excludeAnki ||
                (!w.wordId.startsWith('anki-') &&
                    !w.wordId.startsWith('official-anki-'))) &&
            !w.isSuspended &&
            !w.isBuried;
        if (!eligible) return false;
        if (w.dueAt.isAfter(cutoff)) {
          if (nextDue == null || w.dueAt.isBefore(nextDue!)) {
            nextDue = w.dueAt;
          }
          return false;
        }
        return true;
      },
    ).toList()
      // Leeches (chronically failed cards) are deprioritized to the end of
      // the queue so they don't crowd out ordinary due cards.
      ..sort((a, b) {
        if (a.isLeech != b.isLeech) return a.isLeech ? 1 : -1;
        return a.dueAt.compareTo(b.dueAt);
      });
    return (due: result, nextDueAt: nextDue);
  }

  /// Due count for the default-args primary due cache (see [getDueItems]).
  /// Goes through [getDueItems] so an expired `[computedAt, validUntil)`
  /// window recomputes instead of serving the stale count.
  @protected
  int get primaryDueCount => getDueItems().length;

  /// Count of the currently cached primary due list, or null when no primary
  /// cache is populated (test observability).
  @protected
  int? get primaryCachedDueCount => _cachedDueItems?.length;

  /// First-seen lesson links; notifies only when at least one id is new.
  @protected
  Future<void> recordLinks({
    required Iterable<String> ids,
    required String lessonId,
    required String lessonName,
    required LinkType type,
  }) async {
    final anyNew = ids.any((id) => !linkStore.containsId(id));
    await linkStore.upsertFirstSeen(
      ids: ids,
      lessonId: lessonId,
      lessonName: lessonName,
      type: type,
    );
    if (anyNew) notifyListeners();
  }

  /// Encode state the same way the legacy prefs blob did (ADR 0011
  /// benchmarks). Kept for tests that assert on the JSON shape.
  @visibleForTesting
  static String encodeStateForPersist(Map<String, SrsWord> map) =>
      jsonEncode(map.map((k, v) => MapEntry(k, v.toJson())));

  /// Invalidate primary due caches. Subclasses with extra caches must override
  /// and call `super.invalidateDueCaches()`.
  @protected
  @mustCallSuper
  void invalidateDueCaches() {
    _cachedDueItems = null;
    _cachedDueArgs = null;
    _cachedDueComputedAt = null;
    _cachedDueValidUntil = null;
  }

  /// Update in-memory cache, invalidate due caches, and notify listeners
  /// synchronously. The DB write is deferred to the caller ([_writeBatch] /
  /// [_writeOne]) so the per-card hot path can persist a single row.
  void _commit(Map<String, SrsWord> map) {
    _cachedState = map;
    invalidateDueCaches();
    notifyListeners();
  }

  /// [persist] for subclasses that mutate a single item then hand back the full
  /// map (e.g. [GrammarReviewProvider.markDueNow]). Commits synchronously then
  /// writes the whole map through (acceptable for the rare single-item paths;
  /// the hot review path uses [_writeOne] via [reviewItem]).
  @protected
  Future<void> persist(Map<String, SrsWord> map) async {
    _commit(map);
    await _writeBatch(map.values, languageCode: _languageFilter);
    _bumpReviewDataRevision();
  }

  /// Persist a single modified [word] without rewriting the entire queue table.
  @protected
  Future<void> persistOne(Map<String, SrsWord> map, SrsWord word) async {
    _commit(map);
    try {
      await srsDao.upsert(
        queueId,
        word,
        languageCode: languageFilter,
      );
    } catch (e, st) {
      logger.w('$logTag persistOne failed: $e', stackTrace: st);
    }
    _bumpReviewDataRevision();
  }

  Future<void> _writeBatch(
    Iterable<SrsWord> words, {
    String? languageCode,
  }) async {
    try {
      await srsDao.upsertBatch(
        queueId,
        words,
        languageCode: languageCode ?? languageFilter,
      );
    } catch (e, st) {
      logger.w('$logTag writeBatch failed: $e', stackTrace: st);
    }
  }

  /// Clear queue state (content-update reset) for the current language only —
  /// one language's content bump must not wipe another language's progress.
  Future<void> clear() async {
    _cachedState = <String, SrsWord>{};
    invalidateDueCaches();
    notifyListeners();
    try {
      await srsDao.clearQueue(queueId, languageCode: _languageFilter);
    } catch (e, st) {
      logger.w('$logTag clear failed: $e', stackTrace: st);
    }
    _bumpReviewDataRevision();
  }
}
