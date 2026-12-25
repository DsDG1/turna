// Dart imports:
import 'dart:async';
import 'dart:convert';

// Flutter imports:
import 'package:flutter/foundation.dart' show visibleForTesting;
import 'package:flutter/services.dart' show AssetBundle, rootBundle;

// Package imports:
import 'package:drift/drift.dart' hide Expression;

// Project imports:
import 'package:turna/application/language_registry.dart';
import 'package:turna/core/logger.dart';
import 'package:turna/courses/bundled_media_paths.dart';
import 'package:turna/service/remote_update/media_resolver.dart';
import 'package:turna/courses/course_content_source.dart';
import 'package:turna/courses/course_loader.dart';
import 'package:turna/courses/course_validator.dart';
import 'package:turna/courses/language_manifest.dart';
import 'package:turna/courses/section_level_overlay.dart';
import 'package:turna/data/course_database.dart' hide Section, GrammarPoint;
import 'package:turna/domain/course/expression.dart';
import 'package:turna/domain/course/grammar_point.dart';
import 'package:turna/domain/course/language_codes.dart';
import 'package:turna/domain/course/pos_tag.dart';
import 'package:turna/domain/course/section.dart';
import 'package:turna/domain/course/sub_lesson_summary.dart';
import 'package:turna/domain/course/word_entry.dart';

/// Seeds [CourseDatabase] from the bundled JSON assets.
///
/// The DB is a derived cache of the bundled course JSON
/// (`assets/courses/<lang>/`, resolved through `CourseContentSource`). Content
/// is stored **normalized** — the seeder runs `parseSection` before writing the
/// `LessonContent` blob.
///
/// **Invariant:** skip only when `contentVersion` meta equals the asset
/// `index.json` version **and** at least one section row exists, or when the
/// language carries an `uninstalled:<code>` marker (user removed it). Any
/// other state triggers a full reseed. Recovery for content changes is: bump
/// `index.json` version (or wipe the course tree). Empty optional tables
/// (e.g. expressions when the asset list is `[]`) never force a reseed.
///
/// Every write path **clears course tables before INSERT** so residue cannot
/// cause primary-key conflicts on cold start.
/// Optional asset loader used by `.turnapack` import. [assetKey] is either a
/// bundled path (`assets/courses/<dir>/index.json`) or the pack-relative
/// key (`index.json`). Return `null` to fall through to [AssetBundle].
typedef CourseSource = Future<String?> Function(String assetKey);

class DatabaseSeeder {
  final CourseDatabase db;
  final AssetBundle? bundle;
  final CourseSource? source;
  final CourseContentSource contentSource;
  final Map<String, Future<Future<String> Function(String)>> _contentReaders =
      {};

  DatabaseSeeder(this.db,
      {this.bundle, this.source, CourseContentSource? contentSource})
      : contentSource = contentSource ??
            (bundle == null && debugBundle == null
                ? CourseContentSource.instance
                : CourseContentSource(
                    bundle: bundle ?? debugBundle,
                    updatesDirectory: () async => null,
                  ));

  /// Test hook: invoked inside the import transaction after language tables
  /// are cleared and before rows are written. Throw to simulate a mid-write
  /// failure and assert the outer transaction leaves zero residue.
  Future<void> Function()? debugAfterLanguageTablesCleared;

  /// Test hook: bundle used when the caller did not pass one.
  ///
  /// Exists for the retired-language fixtures: code paths that build their own
  /// seeder (the builtin reinstall path, for one) have no seam to inject an
  /// asset source, so a test that needs a language the shipped manifest no
  /// longer declares would otherwise be unable to exercise them. Mirrors
  /// [LanguageManifest.debugBundle].
  @visibleForTesting
  static AssetBundle? debugBundle;

  static const String metaContentVersion = 'contentVersion';
  static String metaContentVersionFor(String languageCode) =>
      '$metaContentVersion:${LanguageCodes.canonicalize(languageCode)}';

  /// Marker written by [CourseRepository.deleteBuiltinLanguage] so cold-start
  /// seeding does not resurrect a language the user uninstalled. Cleared by
  /// the restore path before [seedLanguage] re-runs.
  static const String metaUninstalled = 'uninstalled';
  static String metaUninstalledFor(String languageCode) =>
      '$metaUninstalled:${LanguageCodes.canonicalize(languageCode)}';

  /// Seed or reseed from assets when needed. Returns `true` if the DB was
  /// written.
  ///
  /// Skip iff version matches and sections exist; otherwise clear + full seed.
  /// The content version is the composite of `index.json` and
  /// `expressions.json` versions (`"$indexVersion+$expressionsVersion"`), so
  /// bumping either triggers a reseed.
  Future<String> _loadAsset(String key) async {
    if (source != null) {
      final direct = await source!(key);
      if (direct != null) return direct;
      final relative = _packRelativeKey(key);
      if (relative != key) {
        final fromPack = await source!(relative);
        if (fromPack != null) return fromPack;
      }
      if (_importingFromSource) {
        throw StateError('Course pack is missing $key');
      }
    }
    for (final language in LanguageRegistry.instance.languages) {
      final prefix = '${language.assetBaseDir}/';
      if (key.startsWith(prefix)) {
        final read = await _contentReaders.putIfAbsent(
            language.code, () => contentSource.readerFor(language.code));
        return read(key.substring(prefix.length));
      }
    }
    return (bundle ?? debugBundle ?? rootBundle).loadString(key);
  }

  bool _importingFromSource = false;

  String _packRelativeKey(String key) {
    const assetsPrefix = 'assets/courses/';
    if (!key.startsWith(assetsPrefix)) return key;
    final rest = key.substring(assetsPrefix.length);
    final slash = rest.indexOf('/');
    if (slash < 0) return key;
    return rest.substring(slash + 1);
  }

  Future<String?> _tryLoadAsset(String key) async {
    try {
      return await _loadAsset(key);
    } catch (_) {
      return null;
    }
  }

  Future<bool> seedIfNeeded() async {
    await LanguageRegistry.instance.load(bundle: bundle);
    contentSource.invalidate();
    _contentReaders.clear();
    final languages = LanguageRegistry.instance.languages;
    var wrote = false;
    for (final language in languages) {
      try {
        wrote = await _seedLanguageIfNeeded(language) || wrote;
      } catch (e, st) {
        // One broken built-in language (corrupt asset / manifest / validation)
        // must not take the whole startup down with it: log, skip that
        // language, keep seeding the rest. The explicit reinstall path
        // ([seedLanguage]) still throws so a user-triggered restore surfaces
        // its error.
        logger.e(
          'Seed for ${language.code} failed; skipping that language '
          '(others continue): $e',
          stackTrace: st,
        );
      }
    }
    if (wrote) {
      CourseLoader.invalidateCaches();
    }
    return wrote;
  }

  /// Seed (or reseed) [languageCode] from [source], ignoring the packed
  /// language manifest and the same-version short-circuit when [force] is
  /// true. Writes run in one outer transaction so a failure leaves no rows.
  Future<bool> seedLanguageFromSource(
    String languageCode, {
    bool force = false,
  }) async {
    if (source == null) {
      throw StateError('seedLanguageFromSource requires a CourseSource');
    }
    if (!LanguageRegistry.instance.isLoaded) {
      await LanguageRegistry.instance.load(bundle: bundle);
    }
    final code = LanguageCodes.canonicalize(languageCode);
    final language = LanguageRegistry.instance.byCode(code);
    CourseLoader.invalidateCaches();
    _importingFromSource = true;
    try {
      return await db.transaction(() async {
        final indexRaw = await _loadAsset(CourseLoader.indexAssetFor(code));
        final index = jsonDecode(indexRaw) as Map<String, dynamic>;
        final indexLanguage = LanguageCodes.canonicalize(
          '${index['language'] ?? language.code}',
        );
        if (indexLanguage != language.code) {
          throw StateError(
            'Language manifest/index mismatch: pack ${language.code} '
            'vs index.json $indexLanguage',
          );
        }
        final indexVersion = '${index['version'] ?? 0}';
        final expressionsRaw = await _tryLoadAsset(
          CourseLoader.expressionsAssetFor(code),
        );
        final expressionsVersion = expressionsRaw == null
            ? '0'
            : '${(jsonDecode(expressionsRaw) as Map<String, dynamic>)['version'] ?? 0}';
        final assetVersion = '$indexVersion+$expressionsVersion';
        final storedVersion = await _readMeta(metaContentVersionFor(code));
        final existingSections = await (db.select(db.sections)
              ..where((t) => t.languageCode.equals(code))
              ..limit(1))
            .get();
        if (!force &&
            storedVersion == assetVersion &&
            existingSections.isNotEmpty) {
          return false;
        }
        await _clearLanguageTables(code);
        final fail = debugAfterLanguageTablesCleared;
        if (fail != null) await fail();
        await _seedLanguage(language, indexRaw: indexRaw, index: index);
        await _writeMeta(metaContentVersionFor(code), assetVersion);
        return true;
      });
    } finally {
      _importingFromSource = false;
      CourseLoader.invalidateCaches();
    }
  }

  /// Force one language through the seed path (restore after uninstall).
  ///
  /// The caller is responsible for clearing the `uninstalled:<code>` marker
  /// first — [_seedLanguageIfNeeded] skips marked languages.
  Future<bool> seedLanguage(String languageCode) async {
    await LanguageRegistry.instance.load(bundle: bundle);
    final code = LanguageCodes.canonicalize(languageCode);
    // byCode() synthesizes a descriptor for unknown codes, so it can't
    // distinguish manifest members — check the manifest list directly.
    if (!LanguageRegistry.instance.languages.any((l) => l.code == code)) {
      logger.w('Cannot seed unknown language $languageCode');
      return false;
    }
    final language = LanguageRegistry.instance.byCode(code);
    contentSource.invalidate(code);
    // `Map.remove` 返回被移除的 Future —— 显式丢弃它, 别让 lint 当成漏 await.
    unawaited(_contentReaders.remove(code));
    CourseLoader.invalidateCaches();
    final wrote = await _seedLanguageIfNeeded(language);
    CourseLoader.invalidateCaches();
    return wrote;
  }

  Future<bool> _seedLanguageIfNeeded(LanguageDescriptor language) async {
    // Perform read-only version checks and asset I/O outside a write
    // transaction so we never hold a SQLite write lock during asset reads.
    //
    // Fast-path for bundled/OTA sources: peek only `index.json` +
    // `expressions.json` concurrently with the DB version/existence checks.
    // When SQLite already matches the winning version, skip full OTA graph
    // validation completely; only fall through to [readerFor] when a reseed
    // is actually needed.
    if (source == null) {
      final (uninstalled, storedMeta, legacyMeta, existingSections, peeked) =
          await (
        _readMeta(metaUninstalledFor(language.code)),
        _readMeta(metaContentVersionFor(language.code)),
        language.code == LanguageCodes.turkish
            ? _readMeta(metaContentVersion)
            : Future<String?>.value(null),
        (db.select(db.sections)
              ..where((t) => t.languageCode.equals(language.code))
              ..limit(1))
            .get(),
        contentSource.peekMetadata(language.code),
      ).wait;
      if (uninstalled != null) {
        return false;
      }
      if (peeked != null && existingSections.isNotEmpty) {
        final peekVersion =
            '${peeked.version.index}+${peeked.version.expressions}';
        var storedVersion = storedMeta;
        if (language.code == LanguageCodes.turkish) {
          if (storedVersion == null) {
            storedVersion = legacyMeta;
          } else if (legacyMeta != null &&
              legacyMeta != storedVersion &&
              legacyMeta != peekVersion) {
            storedVersion = legacyMeta;
          }
        }
        if (storedVersion == peekVersion) {
          return false;
        }
      }
    } else {
      final uninstalled = await _readMeta(metaUninstalledFor(language.code));
      if (uninstalled != null) {
        return false;
      }
    }
    final (indexRaw, expressionsRaw) = await (
      _tryLoadAsset(CourseLoader.indexAssetFor(language.code)),
      _tryLoadAsset(CourseLoader.expressionsAssetFor(language.code)),
    ).wait;
    if (indexRaw == null) {
      logger.w(
        'Skipping seed for ${language.code}: missing '
        '${CourseLoader.indexAssetFor(language.code)}',
      );
      return false;
    }
    final index = jsonDecode(indexRaw) as Map<String, dynamic>;
    final indexLanguage = LanguageCodes.canonicalize(
      '${index['language'] ?? language.code}',
    );
    if (indexLanguage != language.code) {
      throw StateError(
        'Language manifest/index mismatch: manifest ${language.code} '
        'vs index.json $indexLanguage',
      );
    }
    final indexVersion = '${index['version'] ?? 0}';
    final expressionsVersion = expressionsRaw == null
        ? '0'
        : '${(jsonDecode(expressionsRaw) as Map<String, dynamic>)['version'] ?? 0}';
    final assetVersion = '$indexVersion+$expressionsVersion';

    final (storedMeta, legacyMeta, existingSections) = await (
      _readMeta(metaContentVersionFor(language.code)),
      language.code == LanguageCodes.turkish
          ? _readMeta(metaContentVersion)
          : Future<String?>.value(null),
      (db.select(db.sections)
            ..where((t) => t.languageCode.equals(language.code))
            ..limit(1))
          .get(),
    ).wait;
    var storedVersion = storedMeta;
    if (language.code == LanguageCodes.turkish) {
      if (storedVersion == null) {
        storedVersion = legacyMeta;
      } else if (legacyMeta != null &&
          legacyMeta != storedVersion &&
          legacyMeta != assetVersion) {
        storedVersion = legacyMeta;
      }
    }
    final hasSections = existingSections.isNotEmpty;

    if (storedVersion == assetVersion && hasSections) {
      return false;
    }

    if (storedVersion != null && storedVersion != assetVersion) {
      logger.i(
        'Course ${language.code} version $storedVersion → $assetVersion; reseeding',
      );
    } else if (storedVersion == assetVersion && !hasSections) {
      logger.i(
        'Course ${language.code} version $assetVersion matches but sections '
        'missing; reseeding',
      );
    } else {
      logger.i(
        'Course ${language.code} empty or unversioned; seeding $assetVersion',
      );
    }

    return db.transaction(() async {
      await _clearLanguageTables(language.code);
      await _seedLanguage(language, indexRaw: indexRaw, index: index);
      await _writeMeta(metaContentVersionFor(language.code), assetVersion);
      if (language.code == LanguageCodes.turkish) {
        await _writeMeta(metaContentVersion, assetVersion);
      }
      return true;
    });
  }

  Future<String?> _readMeta(String key) async {
    final row = await (db.select(db.courseMeta)
          ..where((t) => t.key.equals(key)))
        .getSingleOrNull();
    return row?.value;
  }

  Future<void> _writeMeta(String key, String value) async {
    await db.into(db.courseMeta).insertOnConflictUpdate(
          CourseMetaCompanion(
            key: Value(key),
            value: Value(value),
          ),
        );
  }

  Future<void> _clearLanguageTables(String languageCode) async {
    final code = LanguageCodes.canonicalize(languageCode);
    await db.transaction(() async {
      await (db.delete(db.lessonContents)
            ..where((t) => t.languageCode.equals(code)))
          .go();
      await (db.delete(db.lessons)..where((t) => t.languageCode.equals(code)))
          .go();
      await (db.delete(db.units)..where((t) => t.languageCode.equals(code)))
          .go();
      await (db.delete(db.sections)..where((t) => t.languageCode.equals(code)))
          .go();
      await (db.delete(db.vocabulary)
            ..where((t) => t.languageCode.equals(code)))
          .go();
      await (db.delete(db.grammarPoints)
            ..where((t) => t.languageCode.equals(code)))
          .go();
      await (db.delete(db.expressions)
            ..where((t) => t.languageCode.equals(code)))
          .go();
    });
  }

  Future<void> _seedLanguage(
    LanguageDescriptor language, {
    required String indexRaw,
    required Map<String, dynamic> index,
  }) async {
    final code = language.code;
    await MediaResolver.prepareLogicalIndex();
    String? resolveMedia(String relative) =>
        MediaResolver.resolveLogicalMediaRef(relative, languageCode: code);
    final vocabRaw = await _loadAsset(CourseLoader.vocabAssetFor(code));
    final vocab = parseVocabulary(vocabRaw);
    final grammarPoints = await _loadGrammarPointsAsset(code);
    final expressions = await _loadExpressionsAsset(code);
    // srs_states is keyed by (language_code, id) with no queue column in the
    // PK — a shared id across the vocab/grammar/expression pools would let
    // schedule rows clobber each other. Reject the language before writing.
    final collisions = collectResourceIdCollisionErrors(
      vocabulary: vocab,
      grammarPoints: grammarPoints,
      expressions: expressions,
    );
    if (collisions.isNotEmpty) {
      for (final err in collisions) {
        logger.e(err);
      }
      throw CourseValidationException(collisions);
    }
    // Cross-language gate for the flat pools: ids collide across languages in
    // the same way unit/lesson ids do (srs_states shares the pools), so a pack
    // reusing another course's vocabulary/grammar/expression id is rejected
    // before any write. Anki pseudo-rows never gate reseeding.
    final poolErrors = <String>[
      ...collectCrossCoursePoolIdErrorsAgainst(
        [for (final w in vocab) w.id],
        await _crossCoursePoolIds('vocabulary', code),
        'vocabulary',
      ),
      ...collectCrossCoursePoolIdErrorsAgainst(
        [for (final gp in grammarPoints) gp.id],
        await _crossCoursePoolIds('grammar_points', code),
        'grammar point',
      ),
      ...collectCrossCoursePoolIdErrorsAgainst(
        [for (final e in expressions) e.id],
        await _crossCoursePoolIds('expressions', code),
        'expression',
      ),
    ];
    if (poolErrors.isNotEmpty) {
      for (final err in poolErrors) {
        logger.e(err);
      }
      throw CourseValidationException(poolErrors);
    }
    await _seedSections(
      language,
      index: index,
      vocab: vocab,
      resolveMedia: resolveMedia,
    );
    await _seedGrammarPoints(
      language,
      grammarPoints,
      resolveMedia: resolveMedia,
    );
    await _seedExpressions(
      language,
      expressions,
      resolveMedia: resolveMedia,
    );
  }

  /// Every id in [table] owned by another non-Anki language — the prime set
  /// for cross-course pool checks in [_seedLanguage].
  Future<Set<String>> _crossCoursePoolIds(String table, String code) async {
    final rows = await db.customSelect(
      'SELECT id FROM $table '
      'WHERE language_code != ? AND language_code != ?',
      variables: [
        Variable.withString(code),
        Variable.withString('anki'),
      ],
    ).get();
    return {for (final row in rows) row.read<String>('id')};
  }

  Future<void> _seedSections(
    LanguageDescriptor language, {
    required Map<String, dynamic> index,
    required List<WordEntry> vocab,
    MediaRefResolver? resolveMedia,
  }) async {
    final entries = (index['sections'] as List).cast<Map<String, dynamic>>();
    final code = language.code;
    final baseDir = CourseLoader.baseDirFor(code);

    // Vocabulary first (independent of the section tree).
    await db.batch((b) {
      for (final w in vocab) {
        b.insert(
          db.vocabulary,
          VocabularyCompanion(
            id: Value(w.id),
            languageCode: Value(code),
            term: Value(w.term),
            translation: Value(w.translation),
            pronunciation: Value(w.pronunciation),
            audioAsset: Value(
              rewriteBundledMediaRef(
                w.audioAsset,
                baseDir,
                resolveMedia: resolveMedia,
              ),
            ),
            pos: Value(PosTag.parse(w.pos)?.name),
            tags: Value(jsonEncode(w.tags)),
          ),
        );
      }
    });

    // Stream per section: parse → cross-id check against running sets → write
    // → drop Freezed graph. Avoids holding all ~9300 lesson bodies in RAM.
    //
    // Prime with every other language's ids except Anki pseudo-rows so a
    // second imported pack also collides with the first. Anki import rows
    // are excluded — their ids never gate course reseeding.
    final seenSectionIds = <String>{
      for (final row in await (db.selectOnly(db.sections)
            ..addColumns([db.sections.id])
            ..where(
              db.sections.languageCode.equals(code).not() &
                  db.sections.languageCode.equals('anki').not(),
            ))
          .get())
        row.read(db.sections.id)!,
    };
    final seenUnitIds = <String>{
      for (final row in await (db.selectOnly(db.units)
            ..addColumns([db.units.id])
            ..where(
              db.units.languageCode.equals(code).not() &
                  db.units.languageCode.equals('anki').not(),
            ))
          .get())
        row.read(db.units.id)!,
    };
    final seenLessonIds = <String>{
      for (final row in await (db.selectOnly(db.lessons)
            ..addColumns([db.lessons.id])
            ..where(
              db.lessons.languageCode.equals(code).not() &
                  db.lessons.languageCode.equals('anki').not(),
            ))
          .get())
        row.read(db.lessons.id)!,
    };
    var sectionCount = 0;

    for (var sOrder = 0; sOrder < entries.length; sOrder++) {
      final entry = entries[sOrder];
      final file = entry['file'] as String;
      final raw = await _loadAsset('$baseDir/$file');
      // parseSection runs _normalizeSection -> stored normalized.
      final section = parseSection(raw);

      final crossErrors = collectCrossCourseIdErrorsAgainst(
        section,
        seenSectionIds: seenSectionIds,
        seenUnitIds: seenUnitIds,
        seenLessonIds: seenLessonIds,
      );
      if (crossErrors.isNotEmpty) {
        for (final err in crossErrors) {
          logger.e(err);
        }
        throw CourseValidationException(crossErrors);
      }

      // Scale contract (same ceilings as course_validator).
      if (section.units.length > kMaxUnitsPerSection) {
        throw CourseValidationException([
          'Section ${section.id} has ${section.units.length} units '
              '(max $kMaxUnitsPerSection).',
        ]);
      }
      for (final u in section.units) {
        if (u.lessons.length > kMaxLessonsPerUnit) {
          throw CourseValidationException([
            'Unit ${u.id} has ${u.lessons.length} lessons '
                '(max $kMaxLessonsPerUnit).',
          ]);
        }
      }

      await db.transaction(() async {
        await db.into(db.sections).insert(
              SectionsCompanion(
                id: Value(section.id),
                languageCode: Value(code),
                name: Value(section.name),
                description: Value(section.description),
                level: Value(
                  sectionLevelForSeed(
                    bodyLevel: section.level,
                    indexLevel: entry['level'],
                  ),
                ),
                prerequisiteSectionIds:
                    Value(jsonEncode(section.prerequisiteSectionIds)),
                sortOrder: Value(sOrder),
              ),
            );

        // One drift round-trip per table instead of per row: `.turnapack`
        // imports can carry ~9300 lessons, and per-lesson awaits make the
        // section transaction run for minutes. Same companions as the vocab
        // batch above; the transaction keeps section atomicity.
        await db.batch((b) {
          for (var uOrder = 0; uOrder < section.units.length; uOrder++) {
            final u = section.units[uOrder];
            b.insert(
              db.units,
              UnitsCompanion(
                id: Value(u.id),
                languageCode: Value(code),
                sectionId: Value(section.id),
                name: Value(u.name),
                description: Value(u.description),
                prerequisiteUnitIds: Value(jsonEncode(u.prerequisiteUnitIds)),
                sortOrder: Value(uOrder),
              ),
            );
          }
        });
        await db.batch((b) {
          for (final u in section.units) {
            for (var lOrder = 0; lOrder < u.lessons.length; lOrder++) {
              final l = u.lessons[lOrder];
              b.insert(
                db.lessons,
                LessonsCompanion(
                  id: Value(l.id),
                  languageCode: Value(code),
                  unitId: Value(u.id),
                  name: Value(l.name),
                  description: Value(l.description),
                  type: Value(l.type.name),
                  template: Value(l.template.name),
                  prerequisiteLessonIds:
                      Value(jsonEncode(l.prerequisiteLessonIds)),
                  subLessonSummaries: Value(
                    SubLessonSummariesCodec.encode(
                      SubLessonSummariesCodec.fromSubLessons(
                        l.content.subLessons,
                      ),
                    ),
                  ),
                  sortOrder: Value(lOrder),
                ),
              );
            }
          }
        });
        await db.batch((b) {
          for (final u in section.units) {
            for (final l in u.lessons) {
              b.insert(
                db.lessonContents,
                LessonContentsCompanion(
                  lessonId: Value(l.id),
                  languageCode: Value(code),
                  contentJson: Value(
                    jsonEncode(
                      rewriteBundledMediaTree(
                        l.content.toJson(),
                        baseDir,
                        resolveMedia: resolveMedia,
                      ),
                    ),
                  ),
                ),
              );
            }
          }
        });
      });
      sectionCount++;
      logger.i(
        'Seeded section ${section.id} '
        '(${section.units.length} units, order $sOrder)',
      );
    }

    logger.i('Seeded course database: $sectionCount sections, '
        '${vocab.length} vocab words');
  }

  /// Collects cross-course section/unit/lesson id uniqueness errors from the
  /// assembled [sections]. Runtime mirror of the CI-only `validateCourse`
  /// check — runtime `validateSection` only checks within a single section.
  ///
  /// The flat pools (vocabulary / grammar points / expressions) are checked
  /// separately in [_seedLanguage] against the other languages' rows.
  @visibleForTesting
  static List<String> collectCrossCourseIdErrors(Iterable<Section> sections) {
    final sectionIds = <String>{};
    final unitIds = <String>{};
    final lessonIds = <String>{};
    final errors = <String>[];
    for (final section in sections) {
      errors.addAll(
        collectCrossCourseIdErrorsAgainst(
          section,
          seenSectionIds: sectionIds,
          seenUnitIds: unitIds,
          seenLessonIds: lessonIds,
        ),
      );
    }
    return errors;
  }

  /// Streaming variant: merge [section] into running id sets; returns only
  /// new errors for this section. Mutates the seen sets on success paths for
  /// unique ids (duplicates are still recorded in the sets so later
  /// collisions continue to be detected).
  static List<String> collectCrossCourseIdErrorsAgainst(
    Section section, {
    required Set<String> seenSectionIds,
    required Set<String> seenUnitIds,
    required Set<String> seenLessonIds,
  }) {
    final errors = <String>[];
    if (section.id.isNotEmpty && !seenSectionIds.add(section.id)) {
      errors.add('Duplicate section id across course: ${section.id}');
    }
    for (final u in section.units) {
      if (u.id.isEmpty) continue;
      if (!seenUnitIds.add(u.id)) {
        errors.add('Duplicate unit id across course: ${u.id}');
      }
      for (final l in u.lessons) {
        if (l.id.isEmpty) continue;
        if (!seenLessonIds.add(l.id)) {
          errors.add('Duplicate lesson id across course: ${l.id}');
        }
      }
    }
    return errors;
  }

  /// Cross-course uniqueness for one flat id pool (vocabulary / grammar
  /// points / expressions). [seenIds] is primed with every other language's
  /// ids; duplicates are still added so later collisions keep being detected.
  static List<String> collectCrossCoursePoolIdErrorsAgainst(
    Iterable<String> ids,
    Set<String> seenIds,
    String poolName,
  ) {
    final errors = <String>[];
    for (final id in ids) {
      if (id.isEmpty) continue;
      if (!seenIds.add(id)) {
        errors.add('Duplicate $poolName id across course: $id');
      }
    }
    return errors;
  }

  Future<List<GrammarPoint>> _loadGrammarPointsAsset(String code) async {
    final raw = await _tryLoadAsset(
      CourseLoader.grammarPointsAssetFor(code),
    );
    return raw == null ? const <GrammarPoint>[] : parseGrammarPoints(raw);
  }

  Future<List<Expression>> _loadExpressionsAsset(String code) async {
    final raw = await _tryLoadAsset(
      CourseLoader.expressionsAssetFor(code),
    );
    return raw == null ? const <Expression>[] : parseExpressions(raw);
  }

  Future<void> _seedGrammarPoints(
    LanguageDescriptor language,
    List<GrammarPoint> points, {
    MediaRefResolver? resolveMedia,
  }) async {
    if (points.isEmpty) return;
    final code = language.code;

    await db.batch((b) {
      for (final gp in points) {
        b.insert(
          db.grammarPoints,
          GrammarPointsCompanion(
            id: Value(gp.id),
            languageCode: Value(code),
            title: Value(gp.title),
            explanation: Value(gp.explanation),
            exampleExpressionIds: Value(jsonEncode(gp.exampleExpressionIds)),
            exampleSentenceIds: Value(jsonEncode(gp.exampleSentenceIds)),
            practiceItems: Value(
              jsonEncode(
                rewriteBundledMediaTree(
                  gp.practiceItems.map((i) => i.toJson()).toList(),
                  CourseLoader.baseDirFor(code),
                  resolveMedia: resolveMedia,
                ),
              ),
            ),
          ),
        );
      }
    });

    logger.i('Seeded grammar points: ${points.length}');
  }

  Future<void> _seedExpressions(
    LanguageDescriptor language,
    List<Expression> expressions, {
    MediaRefResolver? resolveMedia,
  }) async {
    if (expressions.isEmpty) return;
    final code = language.code;

    await db.batch((b) {
      for (final e in expressions) {
        b.insert(
          db.expressions,
          ExpressionsCompanion(
            id: Value(e.id),
            languageCode: Value(code),
            term: Value(e.term),
            translation: Value(e.translation),
            pronunciation: Value(e.pronunciation),
            audioAsset: Value(
              rewriteBundledMediaRef(
                e.audioAsset,
                CourseLoader.baseDirFor(code),
                resolveMedia: resolveMedia,
              ),
            ),
            tags: Value(jsonEncode(e.tags)),
          ),
        );
      }
    });

    logger.i('Seeded expressions: ${expressions.length}');
  }
}
