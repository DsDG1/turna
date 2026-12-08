---
type: concept
title: Course Loading, Seeding, and Distribution
description: How bundled, downloaded, imported, generated, and projected course content reaches the runtime through source selection, validation, seeding, SQLite caching, lazy loading, and invalidation.
tags: [courses, content-ota, course-pack, seeding, caching]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-77a6fb6197bee876a09d2ad2
    resource: repo://assets/courses/manifest.json
  - id: openwiki-source-0918a7fe28b360635805cc60
    resource: repo://lib/application/course_catalog.dart
  - id: openwiki-source-30ae2c27825bc21383a9d776
    resource: repo://lib/application/course_pack/course_pack_importer.dart
  - id: openwiki-source-471a8c893382764ca7196a86
    resource: repo://lib/application/course_pack/course_pack_media.dart
  - id: openwiki-source-4e030f4edbefa622582e1f8a
    resource: repo://lib/application/course_provider.dart
  - id: openwiki-source-a3f92043fc14e1f5224bfdd6
    resource: repo://lib/application/language_registry.dart
  - id: openwiki-source-c4b05b92fd23723215ba39f1
    resource: repo://lib/courses/course_content_source.dart
  - id: openwiki-source-2acc7468523c78aa38ac46c9
    resource: repo://lib/courses/course_loader.dart
  - id: openwiki-source-f2f4685b4e0f3d55fddcbce3
    resource: repo://lib/courses/language_manifest.dart
  - id: openwiki-source-45dd78ad92fa871761911c3f
    resource: repo://lib/data/course_database_seeder.dart
  - id: openwiki-source-243dbc0a2bef3ba5a0b933bd
    resource: repo://lib/service/content_ota/course_ota_service.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Course Loading, Seeding, and Distribution

Turna separates **course authoring truth**, **downloaded distribution artifacts**, and the **runtime SQLite cache**. Understanding that ordering prevents two common bugs: mixing files from different content versions, and treating seeded rows as if they were the editable source of truth.

## Source-of-truth ordering

For a built-in language, candidate content comes from:

1. downloaded updates under the app documents directory in `content_updates/<language>/`;
2. bundled assets under `assets/courses/<asset-dir>/`;
3. imported `.turnapack` content, which is seeded through the same normalized database path but has its own package constraints;
4. generated or imported sections, which enter through explicit validated save/import paths rather than pretending to be bundled assets.

`CourseContentSource` selects one complete source per built-in language. It compares index version first and expressions version second; bundled assets win ties. A selected download is fully parsed and validated before use and then pinned as an immutable JSON snapshot. Reads do not fall through file-by-file, so a section cannot accidentally mix a downloaded `index.json` with bundled unit files from another version.

`readerFor` returns a source-pinned reader. Path rules reject traversal and non-JSON reads. `pinForSeed` holds a source stable for a complete seed even if another caller invalidates the shared selection mid-seed.

## Startup metadata versus full validation

A full downloaded-course validation reads every section file. Doing that on every launch just to decide whether SQLite is current would be wasteful. `CourseContentSource` therefore exposes a lightweight metadata peek that reads only `index.json` and optional `expressions.json` for startup version checks.

The lightweight check is only a gate. When reseeding or actual content reading is required, the code falls through to the fully validating reader with bundled fallback behavior. Do not use the metadata peek as proof that a downloaded tree is playable.

## Language registry and manifest

`assets/courses/manifest.json` declares packed built-in languages. Each descriptor carries canonical language code, display metadata, preferred TTS locale, and asset directory. `LanguageManifest`/`LanguageRegistry` load this declaration so runtime code does not hard-code the old Turkish directory or assume one built-in language.

The current shipped built-in tree centers on `nouveau-turkish`; retired course trees may exist as test fixtures rather than shipped content. Adding a language requires both the manifest entry and the complete asset tree. Registry loading must happen before seeding because seed iteration follows the registry.

## Seeding into SQLite

`DatabaseSeeder` turns the selected source into normalized SQLite rows. It loads the registry, invalidates stale content-source selections, iterates languages, and seeds each language independently. A broken built-in language is logged and skipped during automatic startup seeding so one corrupt asset tree does not prevent all others; explicit reinstall still surfaces errors.

Seeding skips only when the language-scoped content-version metadata matches and at least one section row exists, or when an `uninstalled:<code>` marker says the user removed that language. Otherwise it clears language tables and rewrites the tree in an outer transaction. Content version combines index and expressions versions, so either family can force reseed.

Imported packs use the same seeder machinery with a pack-aware source loader. Pack-relative keys are resolved deliberately, and missing required files while importing are errors rather than silent fallthrough.

## CourseLoader runtime caches

`CourseLoader` is the runtime read layer over SQLite. It is designed so cold start does not grow with total lesson count:

- startup reads section shells plus vocabulary/grammar/expression indexes;
- full section L1 trees load on demand;
- lesson bodies load on demand by lesson id;
- section and lesson loads coalesce concurrent in-flight requests;
- failed loads are not cached, allowing later retry;
- lesson bodies use an insertion-order LRU capped by `lessonBodyCacheCap`.

Section shells are real `Section` objects with empty unit lists. They carry id, name, description, level, and section prerequisites for selection UI. `loadSection` rebuilds the populated tree and uses tree-level validation only; deep content validation remains a seed/CI responsibility. Empty stored level values can be filled from bundled index shells for older rows without requiring a content-version bump.

`invalidateCaches()` drops process-lifetime load caches. It must be called after content reseed, pack import, OTA installation/removal, projection rebuild, or any write that changes course rows. In-flight readers may keep their old pinned snapshots, but subsequent reads must not use stale process caches.

## CourseProvider and catalog

`CourseProvider` owns active course-tree state exposed to UI. It depends on seeded database state and must not be loaded before `ensureCourseDatabaseReady` completes. Select operations use parent lookup queries so only the required section tree is loaded rather than hydrating the entire course.

`CourseCatalog` and language registry logic distinguish built-in languages, imported packs, generated content, and Anki projections. Course identity is not just a section id: language codes, course scopes, source ownership, and course order all affect display and persistence. Course-order preferences store scopes, where empty scope means the built-in course and `anki:<importId>` identifies an imported Anki deck.

## OTA content updates

The content-OTA service downloads and installs complete course update packages into `content_updates/<language>/`. Installation and runtime selection share the same parser/validator path: an update that cannot be read as a valid complete course cannot replace the installed directory.

Update installation is therefore all-or-nothing at the source-selection level. After install or removal, callers must invalidate content-source selections, reseed if needed, reload course/language caches, and only then display new data. Downloaded updates are distribution artifacts; they do not bypass seeding or validation.

## Course-pack import

`.turnapack` import is deliberately constrained. The importer rejects oversized or malformed archives, invalid UTF-8, invalid or reserved language codes, missing display/license attribution, missing `index.json`/`vocab.json`, mismatched `index.language`, and media references outside the allowed package media tree. Media references are rewritten into the runtime layout as content is imported.

A course pack is not simply unzipped into assets. It is validated and seeded through controlled source-loading code so the resulting database rows obey the same normalized model as bundled content.

## Fallback behavior

Fallback is version-aware, not file-by-file. If a downloaded update is unusable, bundled assets can win the complete-source selection. If one language fails during automatic seed, other languages continue. If a section/lesson load fails, the failure is not cached and can be retried after repair. If a user uninstalls a built-in language, the seed marker prevents cold-start resurrection until restore/reinstall deliberately clears it.

## Maintenance rules

1. Never read course JSON file-by-file across bundled and downloaded trees; use a pinned `CourseContentSource` snapshot.
2. Do not treat metadata-only version checks as full validation.
3. Reseed and invalidate caches after OTA install/removal, pack import, or direct section writes.
4. Keep deep validation at seed/import/CI boundaries; runtime tree loading should remain lightweight.
5. Do not hard-code language directory names; resolve through the language registry/manifest.
6. Preserve uninstalled-language markers unless the user explicitly restores the language.
