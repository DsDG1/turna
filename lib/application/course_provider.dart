// Dart imports:
import 'dart:async';

// Flutter imports:
import 'package:flutter/cupertino.dart';

// Package imports:
import 'package:injectable/injectable.dart';

// Project imports:
import 'package:turna/application/anki_official/official_anki_composition.dart';
import 'package:turna/application/anki_official/projection/official_anki_course_entry.dart';
import 'package:turna/application/anki_official/v2/official_anki_v2_course_read.dart';
import 'package:turna/application/builtin_language_service.dart';
import 'package:turna/application/course_catalog.dart';
import 'package:turna/application/course_catalog_ordering.dart';
import 'package:turna/application/course_pack/imported_languages.dart';
import 'package:turna/application/grammar_review_provider.dart';
import 'package:turna/application/language_provider.dart';
import 'package:turna/application/language_registry.dart';
import 'package:turna/application/mistake_provider.dart';
import 'package:turna/application/srs_provider.dart';
import 'package:turna/application/study_stats_provider.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/courses/course_loader.dart';
import 'package:turna/courses/languages/course_lookup.dart';
import 'package:turna/courses/languages/language_content_store.dart';
import 'package:turna/di/injection.dart';
import 'package:turna/domain/course/course_scope.dart';
import 'package:turna/domain/course/language_codes.dart';
import 'package:turna/domain/course/section.dart';
import 'package:turna/domain/course/unit.dart';
import 'package:turna/domain/course/lesson.dart';
import 'package:turna/domain/repositories/i_course_repository.dart';
import 'package:turna/domain/repositories/i_official_anki_v2_view_store.dart';
import 'package:turna/service/locator.dart';

/// Explicit state for per-section body loading.
///
/// Used by [CourseProvider] and consumed by [CourseTree] to decide whether
/// to show a spinner, the loaded content, an error retry button, or the empty
/// state.
enum SectionLoadState { initial, loading, loaded, error }

/// A course-scope switch failed and was rolled back: the scope, the content
/// store and every practice filter remain on the previous language.
/// [cause] carries the original failure for the caller to surface.
class CourseScopeSwitchException implements Exception {
  CourseScopeSwitchException(this.cause);

  final Object cause;

  @override
  String toString() => '课程切换失败，已恢复原语言：$cause';
}

/// State holder for the loaded course tree and the user's current
/// selection within it. All selection is keyed by stable `String` ids so
/// that inserting a new section/unit/lesson in the middle of the tree
/// cannot shift the user's view onto a different node.
///
/// The active course is identified by a typed [CourseScope] (ADR 0043):
/// the built-in language course or one Official Anki source. String scope
/// matching lives only in [CourseScopeCodec] and the one-time preference
/// migrator — business code compares typed scopes.
///
/// Sections are loaded lazily: [load] populates [_sections] with lightweight
/// shells (units empty) from the course index and pre-loads the first
/// section's body. Switching to a section triggers [ensureSectionLoaded] to
/// fetch that section's full body on demand (cached per id).
@lazySingleton
class CourseProvider extends ChangeNotifier {
  CourseProvider([this._appPrefs]);

  /// Prefs backing for [scope] persistence. Optional so tests can
  /// construct the provider without a prefs store (scope then stays
  /// builtin).
  final AppPrefs? _appPrefs;

  /// Uninstall/reinstall lifecycle for packed builtin languages; wired to
  /// this provider's scope fallback + reload chain.
  late final BuiltinLanguageLifecycleService _languageLifecycle =
      BuiltinLanguageLifecycleService(
    switchAwayIfActive: switchAwayIfActive,
    reloadAfterChange: _reloadAfterLanguageChange,
  );

  // --- Section hierarchy ---
  List<Section> _sections = const [];

  /// Unfiltered section shells/bodies (built-in course + imported Anki
  /// decks). [_sections] is the [scope]-filtered view of this list;
  /// consumers that must stay scope-independent (Anki review hub, daily
  /// challenge) read [allSections] instead.
  List<Section> _allSections = const [];
  String? _currentSectionId;
  String? _selectedUnitId;
  String? _selectedLessonId;
  bool _isLoaded = false;
  bool _fastBootPendingHydration = false;
  int _contentRevision = 0;

  /// The revision of builtin content applied during this app session.
  int get contentRevision => _contentRevision;

  /// Active course scope (typed). Built-in language course by default.
  CourseScope _scope = const BuiltinCourseScope(LanguageCodes.turkish);

  Map<String, String> _sectionLanguageCodes = const {};

  /// Catalog of selectable courses, loaded with the shells.
  List<CourseCatalogEntry> _catalogEntries = const [];

  /// Builtin languages carrying an `uninstalled:<code>` marker — candidates
  /// for the restore list on the course-management page. Refreshed with the
  /// catalog.
  List<({String code, String displayName})> _restorableLanguages = const [];

  /// Ids of sections whose full body (units/lessons) has been loaded.
  final Set<String> _loadedSectionIds = {};

  /// Cache of all loaded lessons for O(1) lookup by id.
  final Map<String, Lesson> _lessonCache = {};

  /// In-flight body loads keyed by section id (coalesces concurrent callers).
  /// The presence of a future only means a load was started; the authoritative
  /// state is tracked in [_sectionLoadStates].
  final Map<String, Future<void>> _sectionLoadFutures = {};

  /// Authoritative load state for each section body.
  final Map<String, SectionLoadState> _sectionLoadStates = {};

  /// Last error for each section body load, keyed by section id.
  final Map<String, Object> _sectionLoadErrors = {};

  bool get _currentSectionLoading =>
      _currentSectionId != null &&
      _sectionLoadStates[_currentSectionId] == SectionLoadState.loading;

  /// Immutable view of the section shells (and any loaded bodies). Order is
  /// the on-disk order. Shells have empty `units` until loaded.
  ///
  /// This is the [scope]-filtered view — see [allSections] for the
  /// unfiltered list.
  List<Section> get sections => List.unmodifiable(_sections);

  /// Unfiltered view of every section (built-in course + all imported Anki
  /// decks), regardless of [scope].
  List<Section> get allSections => List.unmodifiable(_allSections);

  /// The active typed course scope.
  CourseScope get scope => _scope;

  /// Wire key of the active scope (versioned codec). Persistence-facing
  /// consumers read this; comparisons should use [scope] instead.
  String get courseScope => _scope.wireKey;

  /// The course catalog: one entry per selectable course (builtin + one
  /// entry per Anki source), ordered by the persisted course order.
  List<CourseCatalogEntry> get catalogEntries =>
      List.unmodifiable(_catalogEntries);

  /// Uninstalled builtin languages that can be restored (marker cleared +
  /// assets reseeded) from the course-management page.
  List<({String code, String displayName})> get restorableBuiltinLanguages =>
      List.unmodifiable(_restorableLanguages);

  /// Persist the course order shown in the course-management page. [wires]
  /// uses the v1 codec wire keys (see [CourseScopeCodec]).
  ///
  /// The new order is applied to [catalogEntries] synchronously (before the
  /// first await) so a ReorderableListView drop lands on the final layout in
  /// the same frame — the SDK resets its gap animations immediately, so a
  /// rebuild that only arrives after the prefs write + catalog reload makes
  /// the card bounce back to its old slot and then teleport (the drag
  /// "flash"). The async tail below re-derives the same order and is a
  /// no-op visually.
  Future<void> persistCourseOrder(List<String> wires) async {
    _applyOrderToCatalog(wires);
    notifyListeners();
    final prefs = _appPrefs;
    if (prefs == null) return;
    await prefs.setStringList(PrefsConstants.courseOrder, wires);
    await _reloadCatalog();
    notifyListeners();
  }

  /// Synchronous half of [persistCourseOrder]: reorder the cached catalog
  /// entries by [wires] via [CourseCatalogOrdering.applyOrder] (plan P4
  /// extraction — the rules live there, unit-tested without a database).
  void _applyOrderToCatalog(List<String> wires) {
    _catalogEntries = CourseCatalogOrdering.applyOrder(_catalogEntries, wires);
  }

  /// Persist the Anki review-hub deck order: the builtin course stays
  /// first, decks land right after it in the user's drag order, and
  /// non-deck courses keep their relative order. [reorderedImportIds] are
  /// the deck import/source ids in their new tile order.
  Future<void> reorderAnkiDecks(List<String> reorderedImportIds) async {
    await persistCourseOrder(CourseCatalogOrdering.deckReorderWires(
      entries: _catalogEntries,
      reorderedImportIds: reorderedImportIds,
    ));
  }

  /// Pin a deck directly after the builtin course in the persisted order.
  Future<void> pinAnkiDeck(String importId) async {
    final pinnedWire = _catalogEntries
        .where((entry) => entry.officialSourceId == importId)
        .map((entry) => entry.wireKey)
        .firstOrNull;
    if (pinnedWire == null) return;
    final wires = _catalogEntries
        .map((entry) => entry.wireKey)
        .where((wire) => wire != pinnedWire)
        .toList();
    final builtinWire = _catalogEntries
        .where((e) => e.isBuiltin)
        .map((e) => e.wireKey)
        .firstOrNull;
    final at = builtinWire == null ? -1 : wires.indexOf(builtinWire);
    wires.insert(at < 0 ? 0 : at + 1, pinnedWire);
    await persistCourseOrder(wires);
  }

  /// Whether [load] has completed at least once.
  bool get isLoaded => _isLoaded;

  /// True when startup seeding or the first [load] failed. Splash shows this
  /// instead of spinning until the process is killed.
  bool _bootFailed = false;
  bool get bootFailed => _bootFailed;

  /// 官方课程树视图读失败。内置课程壳仍在；课程树只显示固定文案。
  /// 下次读成功或视图不可用（未装配）时清空。不走 [bootFailed]。
  Object? _officialTreeLoadError;
  Object? get officialTreeLoadError => _officialTreeLoadError;

  void reportBootFailure() {
    if (_bootFailed) return;
    _bootFailed = true;
    notifyListeners();
  }

  void clearBootFailure() {
    if (!_bootFailed) return;
    _bootFailed = false;
    notifyListeners();
  }

  /// Id of the currently-focused section, or `null` if none selected
  /// (e.g. before [load] completes or the section list is empty).
  String? get currentSectionId => _currentSectionId;
  String? get selectedUnitId => _selectedUnitId;
  String? get selectedLessonId => _selectedLessonId;

  /// True while the current section's body is loading on demand. UI can use
  /// this (together with `currentSection.units.isEmpty`) to show a spinner.
  bool get isCurrentSectionLoading => _currentSectionLoading;

  /// Whether [id] is currently loading.
  bool isSectionLoading(String id) =>
      _sectionLoadStates[id] == SectionLoadState.loading;

  /// The load state for [id]. Defaults to [SectionLoadState.initial].
  SectionLoadState sectionLoadState(String id) =>
      _sectionLoadStates[id] ?? SectionLoadState.initial;

  /// The last error encountered while loading [id], or `null` if none.
  Object? sectionLoadError(String id) => _sectionLoadErrors[id];

  Section? get currentSection {
    if (_currentSectionId == null) return null;
    return findSectionById(_currentSectionId!);
  }

  Unit? get currentUnit {
    final section = currentSection;
    if (section == null || _selectedUnitId == null) return null;
    return findUnitById(_selectedUnitId!);
  }

  Lesson? get currentLesson {
    if (_selectedLessonId == null) return null;
    return findLessonById(_selectedLessonId!);
  }

  List<Unit> get currentUnits => currentSection?.units ?? const [];

  // --- Lookup helpers ---

  /// Look up a [Section] by id (shells are real Sections, so this works
  /// before a section's body is loaded).
  Section? findSectionById(String id) {
    for (final s in _sections) {
      if (s.id == id) return s;
    }
    return null;
  }

  /// Look up a [Unit] by id, searching only sections whose bodies have been
  /// loaded. An id in a not-yet-loaded section returns `null`.
  Unit? findUnitById(String id) {
    for (final section in _sections) {
      if (!_loadedSectionIds.contains(section.id)) continue;
      for (final unit in section.units) {
        if (unit.id == id) return unit;
      }
    }
    return null;
  }

  /// Look up a [Lesson] by id across loaded sections' units. An id in a
  /// not-yet-loaded section returns `null`.
  Lesson? findLessonById(String id) {
    final cached = _lessonCache[id];
    if (cached != null) return cached;
    for (final section in _sections) {
      if (!_loadedSectionIds.contains(section.id)) continue;
      for (final unit in section.units) {
        for (final lesson in unit.lessons) {
          if (lesson.id == id) {
            _lessonCache[id] = lesson;
            return lesson;
          }
        }
      }
    }
    return null;
  }

  // --- Loading ---

  /// v2 视图 section id 集（flag 关时空）：这些 section 的壳自带完整
  /// units/lessons，[ensureSectionLoaded] 无需再走 drift 装载。
  Set<String> _v2SectionIds = <String>{};

  /// v1 壳 + v2 视图壳（B6 读面分叉；flag 关时 v2 侧为空），同时返回
  /// `sectionId -> languageCode` 映射，避免对 `sections` 表做重复全表扫描。
  ///
  /// 视图 SQL 失败时保留内置壳并记下 [officialTreeLoadError]，不把官方课
  /// 程伪装成「没有」。
  Future<({List<Section> shells, Map<String, String> languageCodes})>
      _shellsWithV2AndLanguages() async {
    final read = _v2Read();
    final dbFuture = _loadDbShellsAndLanguages();
    if (read == null) {
      _officialTreeLoadError = null;
      return dbFuture;
    }
    final (dbResult, v2Shells) = await (
      dbFuture,
      _safeV2Shells(read),
    ).wait;
    if (v2Shells.isEmpty) return dbResult;
    return (
      shells: [...dbResult.shells, ...v2Shells],
      languageCodes: dbResult.languageCodes,
    );
  }

  Future<({List<Section> shells, Map<String, String> languageCodes})>
      _loadDbShellsAndLanguages() async {
    try {
      return await CourseLoader.loadAllSectionShellsWithLanguages();
    } catch (_) {
      final shells = await loadSectionShells();
      Map<String, String> codes;
      try {
        codes = await CourseLoader.sectionLanguageCodes();
      } catch (_) {
        codes = const {};
      }
      return (shells: shells, languageCodes: codes);
    }
  }

  Future<List<Section>> _safeV2Shells(OfficialAnkiV2CourseRead read) async {
    try {
      final v2Shells = await read.sectionShells();
      _officialTreeLoadError = null;
      return v2Shells;
    } catch (error, stackTrace) {
      _officialTreeLoadError = error;
      logger.w(
        'CourseProvider: v2 section shells unavailable',
        error: error,
        stackTrace: stackTrace,
      );
      return const [];
    }
  }

  Future<Set<String>> _loadV2SectionIds() async {
    final read = _v2Read();
    if (read == null) return const {};
    try {
      return await read.activeSectionIds();
    } catch (_) {
      return const {};
    }
  }

  ICourseRepository? _repositoryOrNull() {
    try {
      return CourseLoader.repositoryOrNull();
    } catch (_) {
      // Optional dependency guard: DB/repository may be absent in widget tests.
      return null;
    }
  }

  IOfficialAnkiV2ViewStore? _v2ViewStoreOrNull() {
    try {
      return CourseLoader.v2ViewStoreOrNull();
    } catch (_) {
      // Optional dependency guard: DB/view store may be absent in widget tests.
      return null;
    }
  }

  OfficialAnkiV2CourseRead? _v2Read() {
    final catalog = OfficialAnkiCompositionRoot.readOnlyCatalog;
    final viewStore = _v2ViewStoreOrNull();
    if (catalog == null || viewStore == null) return null;
    return OfficialAnkiV2CourseRead(catalog: catalog, viewStore: viewStore);
  }

  /// Fast pre-first-frame boot from an already-seeded SQLite database.
  ///
  /// Loads only the active scope's section shells and the first section's L1
  /// tree (units + lesson metadata) so [HomePage] can render directly on frame
  /// 1 without showing [SplashPage] or a course-validation spinner. Returns
  /// `false` (leaving [isLoaded] false) when the database has no sections for
  /// the active scope (first install / empty DB), letting the normal splash
  /// seeding path take over.
  ///
  /// Call [completeBackgroundHydration] after the first frame to hydrate the
  /// full course catalog (card counts, Official Anki decks) and practice stores
  /// (vocabulary, SRS, grammar, mistakes).
  Future<bool> tryFastLoadFromDb() async {
    if (_isLoaded) return true;
    final repo = _repositoryOrNull();
    if (repo == null) return false;

    final (uninstalled, dbResult) = await (
      _safeUninstalledLanguageCodes(repo),
      _loadDbShellsAndLanguages(),
    ).wait;

    if (dbResult.shells.isEmpty) return false;

    await _restoreScopeFromPrefs(uninstalled: uninstalled);
    _sectionLanguageCodes = dbResult.languageCodes;

    List<Section> rawShells = dbResult.shells;
    Set<String>? officialActive;
    if (_scope is OfficialAnkiCourseScope) {
      final read = _v2Read();
      final (v2Ids, active, v2Shells) = await (
        _loadV2SectionIds(),
        OfficialAnkiCourseEntry.flagsOf().allowsCourseEntry
            ? OfficialAnkiCourseEntry.resolveActiveSectionIds()
            : Future<Set<String>?>.value(null),
        read == null
            ? Future<List<Section>>.value(const [])
            : _safeV2Shells(read),
      ).wait;
      _v2SectionIds = v2Ids;
      officialActive = active;
      if (v2Shells.isNotEmpty) {
        rawShells = [...rawShells, ...v2Shells];
      }
    }

    _allSections = OfficialAnkiCourseEntry.filterShells(
      rawShells,
      activeIds: officialActive,
    );
    _sections = _applyScopeFilter(_allSections);

    if (_sections.isEmpty) {
      // Builtin DB empty or scoped Official Anki deck missing — let the full
      // startup path (seeding / fallback) handle it cleanly.
      _allSections = const [];
      _sectionLanguageCodes = const {};
      _sections = const [];
      _v2SectionIds = <String>{};
      return false;
    }

    // Seed lightweight builtin catalog entries immediately (zero extra DB
    // queries); full card counts and Official Anki catalog entries arrive in
    // [completeBackgroundHydration].
    _catalogEntries = _buildLightweightBuiltinCatalog(
      shells: _allSections,
      languageBySection: _sectionLanguageCodes,
      uninstalledLanguageCodes: uninstalled,
    );
    _currentSectionId = _sections.first.id;
    _selectedUnitId = null;
    _selectedLessonId = null;
    for (final section in _sections) {
      _sectionLoadStates.putIfAbsent(
        section.id,
        () => SectionLoadState.initial,
      );
    }

    if (_currentSectionId != null) {
      await ensureSectionLoaded(_currentSectionId!);
    }
    _isLoaded = true;
    _fastBootPendingHydration = true;
    notifyListeners();
    return true;
  }

  /// Finishes non-critical hydration deferred from [tryFastLoadFromDb] (or
  /// `load(deferPracticeSync: true)`): merges Official Anki v2 shells, loads
  /// the full course catalog (card counts, imported language names, Official
  /// Anki decks), and hydrates practice stores (`LanguageContentStore`, SRS,
  /// grammar, mistakes, stats).
  Future<void> completeBackgroundHydration() async {
    if (_fastBootPendingHydration) {
      _fastBootPendingHydration = false;
      try {
        final read = _v2Read();
        if (read != null) {
          final (v2Ids, active, v2Shells) = await (
            _loadV2SectionIds(),
            OfficialAnkiCourseEntry.flagsOf().allowsCourseEntry
                ? OfficialAnkiCourseEntry.resolveActiveSectionIds()
                : Future<Set<String>?>.value(null),
            _safeV2Shells(read),
          ).wait;
          _v2SectionIds = v2Ids;
          if (v2Shells.isNotEmpty) {
            final loadedById = {
              for (final s in _allSections)
                if (_loadedSectionIds.contains(s.id)) s.id: s,
            };
            final existingIds = {for (final s in _allSections) s.id};
            final mergedRaw = <Section>[
              ..._allSections,
              for (final s in v2Shells)
                if (!existingIds.contains(s.id)) s,
            ];
            final filtered = OfficialAnkiCourseEntry.filterShells(
              mergedRaw,
              activeIds: active,
            );
            _allSections = [
              for (final s in filtered) loadedById[s.id] ?? s,
            ];
            _sections = _applyScopeFilter(_allSections);
          }
        }
        await _reloadCatalog(
          shells: _allSections,
          languageBySection: _sectionLanguageCodes,
        );
        notifyListeners();
      } catch (e, st) {
        logger.w(
          'CourseProvider.completeBackgroundHydration catalog refresh failed',
          error: e,
          stackTrace: st,
        );
      }
    }
    await _syncPracticeLanguage();
  }

  /// Reloads the visible course tree and bumps [contentRevision] after a
  /// background startup seed actually wrote updated content (e.g., following
  /// an app upgrade). Serialized with scope switches.
  Future<void> handleBackgroundReseed() {
    final run = _scopeSwitchChain.then((_) async {
      await Future.wait(_sectionLoadFutures.values.toList());
      for (final lang in LanguageRegistry.instance.languages) {
        LanguageContentStore.drop(lang.code);
      }
      await reloadCourse();
      _contentRevision++;
      notifyListeners();
    });
    _scopeSwitchChain = run.then<void>((_) {}, onError: (Object _) {});
    return run;
  }

  List<CourseCatalogEntry> _buildLightweightBuiltinCatalog({
    required List<Section> shells,
    required Map<String, String> languageBySection,
    required Set<String> uninstalledLanguageCodes,
  }) {
    final codesFromDb = <String>{};
    for (final section in shells) {
      if (_isAnyAnkiSection(section)) continue;
      final code =
          CourseCatalog.builtinLanguageOf(section.id, languageBySection);
      if (code != null) codesFromDb.add(code);
    }
    final builtinCodes = <String>[
      for (final language in LanguageRegistry.instance.languages)
        if (codesFromDb.contains(language.code) &&
            !uninstalledLanguageCodes.contains(language.code))
          language.code,
      for (final code in codesFromDb)
        if (!LanguageRegistry.instance.languages.any((l) => l.code == code) &&
            !uninstalledLanguageCodes.contains(code))
          code,
    ];
    return List.unmodifiable([
      for (final code in builtinCodes)
        CourseCatalogEntry(
          scope: BuiltinCourseScope(code),
          displayName:
              ImportedLanguageRegistry.instance.displayNameOrNull(code) ??
                  LanguageRegistry.instance.displayName(code),
          isBuiltin: true,
          sectionCount: shells
              .where((s) =>
                  !_isAnyAnkiSection(s) &&
                  CourseCatalog.builtinLanguageOf(s.id, languageBySection) ==
                      code)
              .length,
        ),
    ]);
  }

  /// Load the course shells from the index and pre-load the first
  /// section's body so the course tree has something to show immediately.
  ///
  /// Idempotent: a second invocation while [_isLoaded] is already true is a
  /// no-op. This was previously unconditional, which let widget rebuilds
  /// (e.g. switching away from the Learn tab and back via [AnimatedSwitcher])
  /// reset [_sections] back to shells while [_loadedSectionIds] still
  /// claimed they were populated — the user saw a blank Course Tree.
  ///
  /// Pass [deferPracticeSync] = true on cold startup when the caller will
  /// invoke [completeBackgroundHydration] right after the home page mounts so
  /// splash never waits on vocabulary/SRS hydration.
  Future<void> load({bool deferPracticeSync = false}) async {
    if (_isLoaded) {
      logger.i('CourseProvider.load: already loaded, skipping re-entry');
      return;
    }
    logger.i('CourseProvider.load: first load, fetching from DB');
    final repo = _repositoryOrNull();
    final (uninstalled, v2Ids, officialActive, shellsAndLangs) = await (
      repo == null
          ? Future<Set<String>>.value(const <String>{})
          : _safeUninstalledLanguageCodes(repo),
      _loadV2SectionIds(),
      OfficialAnkiCourseEntry.flagsOf().allowsCourseEntry
          ? OfficialAnkiCourseEntry.resolveActiveSectionIds()
          : Future<Set<String>?>.value(null),
      _shellsWithV2AndLanguages(),
    ).wait;

    await _restoreScopeFromPrefs(uninstalled: uninstalled);
    _v2SectionIds = v2Ids;
    final rawShells = shellsAndLangs.shells;
    _sectionLanguageCodes = shellsAndLangs.languageCodes;
    _allSections = OfficialAnkiCourseEntry.filterShells(
      rawShells,
      activeIds: officialActive,
    );
    await _reloadCatalog(
      shells: _allSections,
      uninstalled: uninstalled,
      languageBySection: _sectionLanguageCodes,
    );
    _sections = _applyScopeFilter(_allSections);
    if (_scope case BuiltinCourseScope() when _sections.isEmpty) {
      // No builtin content (data wipe): keep the builtin scope with an
      // empty tree rather than thrashing the preference.
    } else if (_sections.isEmpty && _catalogStillHasScope(_scope)) {
      // Visibility (manifest fingerprint / catalogOf) missed an installed
      // source. Do not treat that as uninstall — bounce-to-builtin is what
      // made "开始学习" look stuck on the built-in tree.
      logger.w(
        'CourseProvider.load: scope "$_scope" visibility missed sections; '
        'keeping installed source',
      );
      final ownedIds = {
        for (final section in rawShells)
          if (_sectionInScope(section)) section.id,
      };
      _allSections = OfficialAnkiCourseEntry.filterShells(
        rawShells,
        activeIds: ownedIds,
      );
      await _reloadCatalog(
        shells: _allSections,
        uninstalled: uninstalled,
        languageBySection: _sectionLanguageCodes,
      );
      _sections = _applyScopeFilter(_allSections);
    } else if (_sections.isEmpty) {
      // The scoped source was uninstalled — fall back to the built-in
      // course rather than showing an empty tree.
      logger.w(
        'CourseProvider.load: scope "$_scope" matches no sections, '
        'falling back to built-in course',
      );
      _scope = _fallbackBuiltin();
      await _persistScope();
      _sections = _applyScopeFilter(_allSections);
    }
    _currentSectionId = _sections.isNotEmpty ? _sections.first.id : null;
    _selectedUnitId = null;
    _selectedLessonId = null;
    for (final section in _sections) {
      _sectionLoadStates.putIfAbsent(
        section.id,
        () => SectionLoadState.initial,
      );
    }
    if (deferPracticeSync) {
      if (_currentSectionId != null) {
        await ensureSectionLoaded(_currentSectionId!);
      }
      _isLoaded = true;
      notifyListeners();
      return;
    }
    _isLoaded = true;
    notifyListeners();
    await _syncPracticeLanguage();
    if (_currentSectionId != null) {
      await ensureSectionLoaded(_currentSectionId!);
    }
  }

  /// Ensure the section's full body (units/lessons) is loaded and replace
  /// its shell with the populated [Section]. Cached per id via
  /// [CourseLoader.loadSection]; concurrent calls coalesce.
  ///
  /// The load outcome is reflected in [sectionLoadState] and
  /// [sectionLoadError] so the UI can show loading / error / content states
  /// instead of falling back to a blank or gray empty state.
  ///
  /// The in-flight future is registered in [_sectionLoadFutures] BEFORE the
  /// loading-state [notifyListeners]: listeners run synchronously, and a
  /// listener that re-calls this method for the same id must coalesce onto
  /// the in-flight future — notifying first let the re-entrant call see an
  /// empty map and start a duplicate fetch (the repeated "starting fetch"
  /// log lines / self-sustaining retry storm). The future always completes
  /// normally; load failures are surfaced via
  /// [sectionLoadState]/[sectionLoadError] because several
  /// callers await it fire-and-forget without an error handler.
  Future<void> ensureSectionLoaded(String id) {
    if (_loadedSectionIds.contains(id)) {
      _sectionLoadStates[id] = SectionLoadState.loaded;
      return Future<void>.value();
    }
    if (findSectionById(id) == null) {
      logger.w('CourseProvider.ensureSectionLoaded($id): section not in index');
      _sectionLoadStates[id] = SectionLoadState.error;
      _sectionLoadErrors[id] = StateError('Section $id not found in index');
      notifyListeners();
      return Future<void>.value();
    }
    final inFlight = _sectionLoadFutures[id];
    if (inFlight != null) return inFlight;

    final completer = Completer<void>();
    _sectionLoadFutures[id] = completer.future;
    _sectionLoadStates[id] = SectionLoadState.loading;
    _sectionLoadErrors.remove(id);
    notifyListeners();
    // v2 视图 section：壳即正文（units/lessons 已在壳里），无需 drift
    // 装载——直接置 loaded，课时卡映射由 lesson card index 的 v2 分支供。
    if (_v2SectionIds.contains(id)) {
      _loadedSectionIds.add(id);
      _sectionLoadStates[id] = SectionLoadState.loaded;
      notifyListeners();
      completer.complete();
      return completer.future;
    }
    logger.i('CourseProvider.ensureSectionLoaded($id): starting fetch');
    () async {
      try {
        // Scope the fetch to the owning language when the id map is loaded —
        // ids are unique per language only, and this is the read-side guard.
        final full = await CourseLoader.loadSection(
          id,
          languageCode: _sectionLanguageCodes[id],
        );
        logger.i(
          'CourseProvider.ensureSectionLoaded($id): body received, '
          'replacing shell',
        );
        _replaceSection(full);
        _loadedSectionIds.add(id);
        _sectionLoadStates[id] = SectionLoadState.loaded;
      } catch (e, st) {
        logger.e(
          'CourseProvider.ensureSectionLoaded($id) failed',
          error: e,
          stackTrace: st,
        );
        _sectionLoadStates[id] = SectionLoadState.error;
        _sectionLoadErrors[id] = e;
      } finally {
        // reloadSection may have reset the slot while this load was in
        // flight — only clear our own registration.
        if (identical(_sectionLoadFutures[id], completer.future)) {
          unawaited(_sectionLoadFutures.remove(id));
        }
        notifyListeners();
        completer.complete();
      }
    }();
    return completer.future;
  }

  void _replaceSection(Section full) {
    _allSections = _replacedIn(_allSections, full);
    _sections = _replacedIn(_sections, full);
  }

  /// Return a copy of [list] with the section matching [full]'s id replaced,
  /// refreshing the lesson cache when a replacement happened.
  List<Section> _replacedIn(List<Section> list, Section full) {
    for (var i = 0; i < list.length; i++) {
      if (list[i].id == full.id) {
        final updated = List<Section>.of(list);
        updated[i] = full;
        for (final unit in full.units) {
          for (final lesson in unit.lessons) {
            _lessonCache[lesson.id] = lesson;
          }
        }
        return List.unmodifiable(updated);
      }
    }
    return list;
  }

  /// Clear any cached error/state for [id] and reload its body from scratch.
  Future<void> reloadSection(String id) async {
    _loadedSectionIds.remove(id);
    unawaited(_sectionLoadFutures.remove(id));
    _sectionLoadErrors.remove(id);
    _sectionLoadStates[id] = SectionLoadState.initial;
    notifyListeners();
    await ensureSectionLoaded(id);
  }

  /// Drop all shell/body state and re-run [load] from the database.
  ///
  /// Always invalidates [CourseLoader] process caches so callers that mutate
  /// the DB (Anki import, uninstall, AI course write) see fresh section shells
  /// and vocabulary without having to remember a separate invalidate step.
  ///
  /// Used by the course-tree empty-shell error UI so "Retry" can recover
  /// after a transient DB failure. Does not reseed assets — that still
  /// requires a content-version bump or clearing app data.
  Future<void> reloadCourse() async {
    logger.i('CourseProvider.reloadCourse: resetting and reloading shells');
    // Must drop CourseLoader's memoized shells/vocab — otherwise reload reads
    // the pre-mutation snapshot and newly imported Anki decks never appear
    // in [allSections] / [catalogEntries].
    CourseLoader.invalidateCaches();
    _isLoaded = false;
    _fastBootPendingHydration = false;
    _sections = const [];
    _allSections = const [];
    _currentSectionId = null;
    _selectedUnitId = null;
    _selectedLessonId = null;
    _loadedSectionIds.clear();
    _lessonCache.clear();
    _sectionLoadFutures.clear();
    _sectionLoadStates.clear();
    _sectionLoadErrors.clear();
    notifyListeners();
    await load();
  }

  /// Applies a completed local content update and refreshes the visible course.
  ///
  /// Serialized with scope switches. Learning progress is retained; the home
  /// page offers the existing keep/reset choice when the content version changes.
  Future<bool> refreshBuiltinContent(String languageCode) {
    final run = _scopeSwitchChain.then((_) async {
      await Future.wait(_sectionLoadFutures.values.toList());
      final changed = await _languageLifecycle.refreshContent(languageCode);
      if (changed) {
        await reloadCourse();
        _contentRevision++;
        notifyListeners();
      }
      return changed;
    });
    _scopeSwitchChain = run.then<void>((_) {}, onError: (Object _) {});
    return run;
  }

  /// Returns the currently seeded content version when it has not been
  /// acknowledged yet, or `null` if unseeded or already acknowledged.
  Future<String?> pendingContentUpdateVersion() async {
    final prefs = _appPrefs;
    final repo = _repositoryOrNull();
    if (prefs == null || repo == null) return null;
    final storedVersion = await repo.contentVersion();
    if (storedVersion == null) return null;
    final acknowledged = prefs.preferences
        .getString(LocalStateKeys.contentVersionAcknowledged, defaultValue: '')
        .getValue();
    return storedVersion == acknowledged ? null : storedVersion;
  }

  /// Persists [version] as the acknowledged course content version.
  Future<void> acknowledgeSpecificContentVersion(String version) async {
    final prefs = _appPrefs;
    if (prefs == null) return;
    try {
      await prefs.setString(
        LocalStateKeys.contentVersionAcknowledged,
        version,
      );
    } catch (error) {
      logger.w('Failed to acknowledge content version $version', error: error);
    }
  }

  /// Marks the currently seeded content version as acknowledged.
  ///
  /// Used after a settings-driven restore to bundled content: the version
  /// moves *down*, which would otherwise re-arm the ADR-0002 keep/reset prompt
  /// on the next launch even though the user chose that rollback. A preference
  /// write must never turn a successful restore into an error, so failures are
  /// logged only.
  Future<void> acknowledgeContentVersion() async {
    final prefs = _appPrefs;
    if (prefs == null) return;
    final repo = _repositoryOrNull();
    if (repo == null) return;
    final stored = await repo.contentVersion();
    if (stored == null) return;
    try {
      await prefs.setString(LocalStateKeys.contentVersionAcknowledged, stored);
    } catch (error) {
      logger.w('Failed to acknowledge content version $stored', error: error);
    }
  }

  // --- Course scope switching ---

  /// Switch the course scope (typed) and reload the tree. Persists the
  /// choice so it survives restarts; [load] falls back to the builtin
  /// course when the scoped source no longer exists.
  ///
  /// 持久化只写 prefs（兼容 v1 读面）。
  /// Move off [languageCode] if it is the active builtin scope (pack import
  /// about to rewrite that language).
  Future<void> switchAwayIfActive(String languageCode) async {
    final code = LanguageCodes.canonicalize(languageCode);
    if (_scope == BuiltinCourseScope(code)) {
      await setScope(_fallbackBuiltin());
    }
  }

  /// Switch the course scope (typed) and reload the tree. Persists the
  /// choice so it survives restarts; [load] falls back to the builtin
  /// course when the scoped source no longer exists.
  ///
  /// Failure semantics (plan P3): the target language's content is loaded
  /// BEFORE any state changes, and any later failure (practice-language
  /// cascade, persistence) rolls the scope, the content store and every
  /// practice filter back to the previous language, then rethrows
  /// [CourseScopeSwitchException] so the caller can surface it. Rapid
  /// consecutive switches are serialized — one switch always fully applies
  /// (or rolls back) before the next starts.
  Future<void> setScope(CourseScope next) {
    final run = _scopeSwitchChain.then((_) => _setScopeExclusive(next));
    _scopeSwitchChain = run.then<void>((_) {}, onError: (Object _) {});
    return run;
  }

  Future<void> _scopeSwitchChain = Future<void>.value();

  Future<void> _setScopeExclusive(CourseScope next) async {
    if (next == _scope && _isLoaded) return;
    final previous = _scope;
    final nextCode = _practiceLanguageFor(next);
    // Phase 1 — prepare: load the target language content before touching
    // any state. A load failure leaves scope, content and every practice
    // filter on the current language.
    try {
      await LanguageContentStore.of(nextCode).ensureLoaded();
    } catch (error) {
      logger.w('CourseProvider: content load for "$nextCode" failed, '
          'switch to "$next" refused: $error');
      throw CourseScopeSwitchException(error);
    }
    // Phase 2 — commit and cascade; any failure rolls back to `previous`.
    _scope = next;
    await _persistScope();
    try {
      await reloadCourse();
      // reloadCourse → load already ran a best-effort sync; the critical
      // re-run is idempotent (early-exit guards) and turns any cascade
      // failure into a rollback instead of a half-switched app.
      await _syncPracticeLanguageTo(nextCode, critical: true);
    } catch (error) {
      logger.w('CourseProvider: switch to "$next" failed ($error); '
          'rolling back to "$previous"');
      await _rollbackTo(previous);
      throw CourseScopeSwitchException(error);
    }
  }

  /// Restores [previous] everywhere after a failed switch: scope +
  /// persistence + tree reload + practice-language cascade. The previous
  /// language's content is still loaded (it was active before), so the
  /// rollback cannot fail on content grounds; any residual error is logged
  /// and leaves the rollback best-effort.
  Future<void> _rollbackTo(CourseScope previous) async {
    try {
      _scope = previous;
      await _persistScope();
      CourseLoader.invalidateCaches();
      await reloadCourse();
      await _syncPracticeLanguageTo(
        _practiceLanguageFor(previous),
        critical: true,
      );
    } catch (error) {
      logger.w('CourseProvider: rollback to "$previous" failed: $error');
    }
  }

  /// The practice language a scope implies.
  String _practiceLanguageFor(CourseScope scope) => switch (scope) {
        BuiltinCourseScope(languageCode: final code) =>
          LanguageCodes.canonicalize(code),
        _ => LanguageRegistry.instance.defaultCode,
      };

  Future<void> uninstallBuiltinLanguage(String languageCode) =>
      _languageLifecycle.uninstall(languageCode);

  /// Restore a previously uninstalled builtin language: clear the marker and
  /// reseed its content from the packed assets. Learning progress (SRS /
  /// history / mistakes) was deleted at uninstall time and stays gone.
  Future<void> reinstallBuiltinLanguage(String languageCode) =>
      _languageLifecycle.reinstall(languageCode);

  /// After [languageCode]'s content changed: fall back to another builtin
  /// scope when that language was active, otherwise just reload.
  Future<void> _reloadAfterLanguageChange(String code) async {
    if (_scope == BuiltinCourseScope(code)) {
      await setScope(_fallbackBuiltin());
    } else {
      await reloadCourse();
    }
  }

  Future<void> _syncPracticeLanguage({bool critical = false}) async {
    final code = switch (_scope) {
      BuiltinCourseScope(languageCode: final languageCode) =>
        LanguageCodes.canonicalize(languageCode),
      _ => LanguageRegistry.instance.defaultCode,
    };
    return _syncPracticeLanguageTo(code, critical: critical);
  }

  /// Drives every practice consumer to [code]. With [critical] set (the
  /// scope-switch path), the first failure rethrows so the caller can roll
  /// the whole switch back; the boot path keeps the historical tolerant
  /// behavior (log each failure, keep going — the app must still start).
  Future<void> _syncPracticeLanguageTo(
    String code, {
    bool critical = false,
  }) async {
    try {
      await LanguageContentStore.activate(code);
    } catch (error) {
      // The compatibility globals still hold the previous language; switching
      // the downstream providers anyway would leave TTS/AI/stats on the new
      // language while vocab/grammar lookups resolve against the old one.
      logger.w('CourseProvider: content store activate for "$code" failed '
          '(keeping the previous language everywhere): $error');
      if (critical) rethrow;
      return;
    }
    Object? firstFailure;
    void note(Object error, String what) {
      logger.w('CourseProvider: $what failed: $error');
      firstFailure ??= error;
    }

    await Future.wait([
      () async {
        try {
          if (getIt.isRegistered<LanguageProvider>()) {
            final languageProvider = getIt<LanguageProvider>();
            languageProvider.setLanguageCode(code);
            // Keep prefs in sync with the practice language. Awaited (plan P3):
            // a failed preference write participates in the rollback instead of
            // racing it as an unhandled fire-and-forget.
            await languageProvider.cacheLanguage();
          }
        } catch (error) {
          note(error, 'language sync');
        }
      }(),
      () async {
        try {
          if (getIt.isRegistered<SrsProvider>()) {
            await getIt<SrsProvider>().setLanguageFilter(code);
          }
        } catch (error) {
          note(error, 'SRS language sync');
        }
      }(),
      () async {
        try {
          if (getIt.isRegistered<GrammarReviewProvider>()) {
            await getIt<GrammarReviewProvider>().setLanguageFilter(code);
          }
        } catch (error) {
          note(error, 'grammar language sync');
        }
      }(),
      () async {
        try {
          if (getIt.isRegistered<MistakeProvider>()) {
            await getIt<MistakeProvider>().setLanguage(code);
          }
        } catch (error) {
          note(error, 'mistake language sync');
        }
      }(),
    ]);
    try {
      if (getIt.isRegistered<StudyStatsProvider>()) {
        getIt<StudyStatsProvider>().setLanguage(code);
      }
    } catch (error) {
      note(error, 'stats language sync');
    }
    if (critical && firstFailure != null) {
      throw firstFailure!;
    }
  }

  /// Compatibility entry point: accepts a v1 codec wire key (or an empty
  /// string for the builtin fallback). Pre-cutover `'anki:<id>'` values are
  /// no longer resolved against the catalog — the legacy scope repair chain
  /// is retired (plan P1) and unknown values fall back to builtin. Prefer
  /// [setScope].
  Future<void> setCourseScope(String raw) async {
    final decoded = CourseScopeCodec.decode(raw.trim());
    if (decoded != null) {
      await setScope(decoded);
      return;
    }
    if (raw.trim().isNotEmpty) {
      logger.w('CourseProvider.setCourseScope: unresolvable scope "$raw", '
          'falling back to builtin');
    }
    await setScope(_fallbackBuiltin());
  }

  /// Keep only the sections belonging to the active scope: built-in course
  /// (everything except ALL Anki sections → legacy and official alike, ADR 0043) or exactly one source's sections.
  List<Section> _applyScopeFilter(List<Section> shells) {
    return [
      for (final s in shells)
        if (_sectionInScope(s)) s
    ];
  }

  bool _catalogStillHasScope(CourseScope scope) {
    return switch (scope) {
      BuiltinCourseScope() => _catalogEntries.any((e) => e.scope == scope) ||
          _catalogEntries.any((e) => e.isBuiltin),
      OfficialAnkiCourseScope(sourceId: final id) =>
        _catalogEntries.any((e) => e.officialSourceId == id),
    };
  }

  bool _sectionInScope(Section s) {
    return switch (_scope) {
      BuiltinCourseScope(languageCode: final code) =>
        _isAnyAnkiSection(s) == false &&
            CourseCatalog.builtinLanguageOf(s.id, _sectionLanguageCodes) ==
                LanguageCodes.canonicalize(code),
      OfficialAnkiCourseScope(sourceId: final id) =>
        CourseCatalog.officialSourceIdFromSectionId(s.id) == id,
    };
  }

  CourseScope _fallbackBuiltin() =>
      CourseCatalog.fallbackBuiltin(_catalogEntries);

  /// True for every Legacy or Official Anki section regardless of level
  /// tagging — the builtin language course must never show either
  /// (ADR 0043).
  static bool _isAnyAnkiSection(Section s) {
    return s.level == 'Anki' ||
        s.level == 'OfficialAnki' ||
        OfficialAnkiCourseEntry.isOfficialSectionId(s.id);
  }

  Future<Set<String>> _safeUninstalledLanguageCodes(
    ICourseRepository repo,
  ) async {
    try {
      return await repo.uninstalledLanguageCodes();
    } catch (error) {
      logger.w('CourseProvider: uninstall-marker check failed: $error');
      return const <String>{};
    }
  }

  /// Marker codes + content counts for [CourseCatalog.load]; empty when the
  /// DB is not reachable (tests without a DB).
  Future<(Set<String>, Map<String, int>)> _uninstalledAndCardCounts({
    Set<String>? knownUninstalled,
  }) async {
    final repo = _repositoryOrNull();
    if (repo == null) return (const <String>{}, const <String, int>{});
    if (knownUninstalled != null) {
      return (knownUninstalled, await repo.builtinCardCounts());
    }
    return (
      repo.uninstalledLanguageCodes(),
      repo.builtinCardCounts(),
    ).wait;
  }

  Future<void> _reloadCatalog({
    List<Section>? shells,
    Set<String>? uninstalled,
    Map<String, String>? languageBySection,
  }) async {
    final repo = _repositoryOrNull();
    final viewStore = _v2ViewStoreOrNull();
    final (resolvedUninstalled, cardCounts) = await _uninstalledAndCardCounts(
      knownUninstalled: uninstalled,
    );
    final entries = await CourseCatalog.load(
      shells: shells ?? _allSections,
      languageBySection: languageBySection ??
          (_sectionLanguageCodes.isNotEmpty ? _sectionLanguageCodes : null),
      courseRepository: repo,
      v2ViewStore: viewStore,
      uninstalledLanguageCodes: resolvedUninstalled,
      builtinCardCounts: cardCounts,
    );
    _restorableLanguages = List.unmodifiable([
      for (final code in resolvedUninstalled)
        (
          code: code,
          displayName:
              ImportedLanguageRegistry.instance.displayNameOrNull(code) ??
                  LanguageRegistry.instance.displayName(code),
        ),
    ]);
    final stored = _appPrefs?.preferences.getStringList(
            PrefsConstants.courseOrder,
            defaultValue: const []).getValue() ??
        const <String>[];

    final byWire = {for (final e in entries) e.wireKey: e};
    // Map legacy stored keys onto wires for orders written by older builds.
    final wireForStored = <String, String>{};
    byWire.forEach((wire, entry) {
      switch (entry.scope) {
        case BuiltinCourseScope():
          wireForStored.putIfAbsent('', () => wire);
        case OfficialAnkiCourseScope(sourceId: final id):
          wireForStored['anki:$id'] = wire;
      }
    });

    final ordered = <CourseCatalogEntry>[];
    final seen = <String>{};
    for (final storedKey in stored) {
      final wire = CourseScopeCodec.isEncodedKey(storedKey)
          ? storedKey
          : wireForStored[storedKey];
      if (wire == null) continue;
      final entry = byWire[wire];
      if (entry == null || !seen.add(wire)) continue;
      ordered.add(entry);
    }
    // Sources not yet in the stored order go last.
    for (final entry in entries) {
      if (seen.add(entry.wireKey)) ordered.add(entry);
    }
    _catalogEntries = List.unmodifiable(ordered);
  }

  Future<void> _restoreScopeFromPrefs({Set<String>? uninstalled}) async {
    final prefs = _appPrefs;
    if (prefs == null) return;
    final raw = prefs.courseScope.getValue();
    final decoded = CourseScopeCodec.decode(raw);
    if (decoded != null) {
      _scope = decoded;
      // A persisted builtin scope may point at a language the user
      // uninstalled if the process died between the uninstall transaction
      // and the scope persist. Restoring it verbatim would leave the Learn
      // tab permanently empty, so fall back to an installed builtin course.
      if (decoded is BuiltinCourseScope) {
        try {
          final Set<String> resolvedUninstalled;
          if (uninstalled != null) {
            resolvedUninstalled = uninstalled;
          } else {
            final repo = _repositoryOrNull();
            resolvedUninstalled = repo == null
                ? const <String>{}
                : await repo.uninstalledLanguageCodes();
          }
          if (resolvedUninstalled
              .contains(LanguageCodes.canonicalize(decoded.languageCode))) {
            logger
                .w('CourseProvider: persisted scope "$decoded" is uninstalled; '
                    'falling back to a builtin course');
            _scope = _fallbackBuiltin();
            await _persistScope();
          }
        } catch (error) {
          logger.w('CourseProvider: uninstall-marker check failed: $error');
        }
      }
      return;
    }
    // Pre-cutover legacy values are no longer resolved against the catalog
    // (plan P1): an unparseable persisted scope falls back to a builtin
    // course instead of guessing an owner.
    if (raw.trim().isEmpty) {
      _scope = _fallbackBuiltin();
      return;
    }
    logger.w('CourseProvider: unparseable persisted scope, '
        'falling back to a builtin course');
    _scope = _fallbackBuiltin();
  }

  Future<void> _persistScope() async {
    final prefs = _appPrefs;
    if (prefs == null) return;
    await prefs.setString(PrefsConstants.courseScope, _scope.wireKey);
  }

  // --- Selection (all id-based, so middle-of-tree inserts are safe) ---

  void switchToSection(String id) {
    if (findSectionById(id) == null) return;
    _currentSectionId = id;
    _selectedUnitId = null;
    _selectedLessonId = null;
    notifyListeners();
    // Load the section's body on demand (fire-and-forget); keep this method
    // synchronous so PopupMenuButton.onSelected callers need no changes.
    ensureSectionLoaded(id);
  }

  /// Select a unit by id. If the unit lives in a not-yet-loaded section,
  /// loads **only that section's** L1 tree (via DB reverse lookup), not every
  /// unloaded section.
  Future<void> selectUnit(String id) async {
    if (findUnitById(id) != null) {
      _selectUnitInternal(id);
      return;
    }
    try {
      final sectionId = await CourseLoader.sectionIdForUnit(id);
      if (sectionId == null) return;
      await ensureSectionLoaded(sectionId);
    } catch (e, st) {
      logger.e('selectUnit($id) failed', error: e, stackTrace: st);
      return;
    }
    if (findUnitById(id) != null) {
      _selectUnitInternal(id);
    }
  }

  void _selectUnitInternal(String id) {
    _selectedUnitId = id;
    _selectedLessonId = null;
    notifyListeners();
  }

  /// Select a lesson by id; loads only the owning section's L1 tree when needed.
  Future<void> selectLesson(String id) async {
    if (findLessonById(id) != null) {
      _selectedLessonId = id;
      notifyListeners();
      return;
    }
    try {
      final sectionId = await CourseLoader.sectionIdForLesson(id);
      if (sectionId == null) return;
      await ensureSectionLoaded(sectionId);
    } catch (e, st) {
      logger.e('selectLesson($id) failed', error: e, stackTrace: st);
      return;
    }
    if (findLessonById(id) != null) {
      _selectedLessonId = id;
      notifyListeners();
    }
  }
}
