---
type: concept
title: Persistence and State Ownership
description: How Turna separates derived course cache, authoritative learner state, preferences, Drift schema migrations, seeding, backup recovery, and in-memory provider state.
tags: [persistence, drift, sqlite, preferences, migrations, state]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-9222bb34fe04040de6771e87
    resource: repo://lib/application/game_provider.dart
  - id: openwiki-source-82d33b616e28c73d554c42b6
    resource: repo://lib/application/settings_provider.dart
  - id: openwiki-source-6468b89fc94cee00e07fb5be
    resource: repo://lib/application/srs_provider.dart
  - id: openwiki-source-45dd78ad92fa871761911c3f
    resource: repo://lib/data/course_database_seeder.dart
  - id: openwiki-source-ece4d58cb9a4075d3c231bed
    resource: repo://lib/data/course_database.dart
  - id: openwiki-source-7c08c7828e5244f8e6b9d4ee
    resource: repo://lib/data/course_db_backup.dart
  - id: openwiki-source-04e4b53c51ee6297b71f2e36
    resource: repo://lib/service/locator.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Persistence and State Ownership

Turna has several persistence mechanisms, and they are not interchangeable. The most important maintenance skill is deciding whether data is **derived/reseedable**, **authoritative learner state**, **configuration**, or **recovery evidence**. That decision determines where it belongs and whether a migration may delete it.

## Storage authorities

| Store | Owns | Rebuildable? | Notes |
| --- | --- | --- | --- |
| Bundled/downloaded course JSON | Authoring truth for built-in/OTA content | Yes on device | Assets and content source remain upstream of SQLite. |
| `CourseDatabase` Drift DB | Normalized course cache, SRS state, review events, mistakes, AI library, gem/economy rows, v2 view rows | Mixed | Course tree is derived; learner history and economy rows are not freely disposable. |
| Preferences (`AppPrefs`) | Settings, lightweight user profile/game keys, migration markers, scoped UI preferences | No for user choices | Single source for many local-state keys. |
| Secure credential store | AI and backup secrets | No | Never mirror secrets into preferences/logs. |
| Official Anki catalog/collection | Official source identity, decisions, maintenance jobs, collection cards/notes/media | No | Separate SQLite/catalog plus rslib Collection authority. |
| Files/backups/media | Media payloads, backup snapshots/staging, migration DB backups | Mixed | Often recovery evidence; deletion requires ownership proof. |

`CourseDatabase` is intentionally a hybrid. Its course tree tables are a normalized derived cache seeded from course JSON, but the same database also contains durable user learning state. Treating the entire file as disposable would lose SRS history, review events, mistakes, gem ledger state, and AI library rows.

## Drift schema shape

The Drift database currently uses schema version 35 and includes these core table families:

- course tree: `Sections`, `Units`, `Lessons`, `LessonContents`;
- resources: `Vocabulary`, `Expressions`, `GrammarPoints`;
- cache metadata: `CourseMeta`;
- Turna review state/history: `SrsStates`, `ReviewEvents`;
- mistakes: `Mistakes`, `MistakeAggregates`;
- AI practice library: `AiCourses`, `AiCourseVersions`.

Small lists such as prerequisites, vocabulary tags, grammar examples, and practice drills are stored as JSON text instead of join tables. Lesson bodies are normalized `LessonContent.toJson()` blobs; index rows make tree navigation cheap without loading every body.

Schema v26 introduced composite `(language_code, id)` primary keys so overlapping IDs from different languages can coexist. Older decorative single-column foreign-key clauses were removed because foreign keys were never globally enabled and a single-column reference cannot validly reference a composite parent key. Language deletion therefore cascades explicitly inside repository transactions.

## Migration philosophy

`CourseDatabase.kSchemaVersion` is the single schema literal used by tests and backup code. Migrations are explicit stepwise `if (from < n)` upgrades. `beforeOpen` ensures performance indexes. Creation also ensures auxiliary tables not represented in the core Drift table list, including Anki unification tables, gem economy tables, v2 course-tree views, review-source identity backfill, and indexes.

Downgrades are special. If the on-disk schema is newer than the running code, the migration wipes course-related tables and recreates the current schema. That is acceptable only because the course tree is reseedable; the same policy must not be generalized to stores whose rows are authoritative user data. This is a deliberate crash-loop avoidance mechanism, not a claim that all data in the file is disposable.

Before risky migration/open work, `course_db_backup.dart` can snapshot the SQLite file. The backup logic understands WAL state: a non-empty `-wal` sidecar means a header-only `user_version` fast path is unreliable, so the code opens SQLite or avoids falsely skipping backup. Restore-from-backup is a last-resort startup recovery path: copy the newest compatible snapshot over a broken database, rerun migrations, and accept rollback of derived/recent data rather than a permanent startup crash.

## Seeding and language-scoped cache identity

`DatabaseSeeder` writes normalized course content from the active `CourseContentSource` into SQLite. It skips only when the language-specific content-version meta matches and at least one section row exists, or when the language carries an `uninstalled:<code>` marker. Any other state triggers a full clear-and-reseed for that language.

The content-version key is composite: `contentVersion:<canonical-language-code>`. The value combines the `index.json` and `expressions.json` versions, so changing either resource family forces reseed. Course tables are cleared before inserts so residue cannot create primary-key conflicts, and language import writes run in an outer transaction so a mid-write failure leaves no partial tree.

Seeding is language-scoped. One broken built-in language logs and is skipped during automatic startup seeding so it cannot prevent other languages from loading; explicit reinstall still surfaces errors to the user. Successful seed writes invalidate `CourseLoader` caches.

## Repository boundary

`CourseRepository` is the main read/write abstraction over the course cache. It exposes section shells, full sections, lessons, vocabulary, expressions, grammar points, language deletion/reinstall, AI section writes, and v2 view-store access. Feature code should use repository interfaces rather than constructing SQL or editing tables directly.

Other repository interfaces separate durable concerns:

- `ISrsStateStore` owns queue-scoped SRS row persistence;
- `IReviewHistoryStore` owns review-event history and retention/activity queries;
- `IMistakeRepository` owns mistake rows and aggregate migration/replacement;
- `IGemLedger` owns idempotent gem economy operations and migration from preferences;
- `IStudyLogRepository` owns daily study statistics;
- `IOfficialAnkiV2ViewStore` owns projected v2 view rows.

These interfaces are important because backup, restore, migration, and tests can replace or inspect implementations without changing UI providers.

## Preferences and local user state

`LocalStateKeys` is the single source of truth for preference keys covering game progression, cosmetics, achievements, SRS tuning, AI migration markers, content-update acknowledgement, and schema-version bookkeeping. `AppPrefs` wraps `StreamingSharedPreferences` and adds course-scoped key handling: the empty scope means built-in course state, while `anki:<importId>` scopes imported-deck state.

`SettingsProvider` is the reactive facade for persisted settings. It exposes instant UI state while writing through `AppPrefs`. Restore flows can call `reloadFromPrefs` so displayed values match restored persisted state without an app restart.

Some settings are deliberately feature gates rather than learning parameters. Read-aloud and microphone recognition are opt-in because they use platform speech capabilities; reset-learning-defaults does not silently re-enable them. Learning reset covers TTS speed, reminders, and desired retention, not target language, theme, accessibility, sound/haptics, or lesson progress.

## In-memory provider caches

Providers are not merely passive views over SQLite. `SrsProvider` maintains due-list and count caches with wall-clock validity windows so a card can become due without waiting for the next write. Identity sets are derived from stable list instances so `context.select` equality behaves correctly. Undo methods are gate-protected so an in-flight grade cannot overwrite a restored state.

`GameProvider` is a facade over score, streak, gems, cosmetics, achievements, and lesson progress. It exists for UI/test API stability, but new code should prefer narrower sub-providers when one concern is enough. Aggregate resets are ordered and emit one consistent `UserGameState` because parallel preference writes used to race and notify stale combinations.

## Backup-relevant boundaries

A backup cannot treat “the app database” as one indivisible truth. At minimum it must account for:

- course DB rows and WAL consistency;
- preferences and local-state keys;
- Official Anki catalog, Collection, media folder, decisions, and maintenance jobs;
- user media/course-pack or downloaded content state;
- migration backups and restore staging as recovery evidence.

Restore must reload or invalidate in-memory providers after writing persisted state. Seeding markers such as `uninstalled:<code>` affect whether a language is resurrected, so restore and reinstall paths must clear or preserve them deliberately.

## Maintenance rules

1. Put new authoritative learner state behind a repository/store interface, not directly in a widget or provider.
2. Do not use the course-tree downgrade wipe as precedent for deleting user history.
3. Add schema changes through `kSchemaVersion`, explicit migration steps, migration tests, and backup-aware reasoning.
4. Keep composite language scoping intact for all new course-content rows.
5. Clear and reseed inside transactions; never append imported course rows over residue.
6. Invalidate `CourseLoader` or provider caches after any write that changes course content or restored persisted state.
7. Treat preferences as user configuration, secure storage as secrets, SQLite as structured local state, and files as separately owned payloads.
