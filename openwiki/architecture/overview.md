---
type: concept
title: Architecture Overview
description: The subsystem boundaries, ownership rules, and runtime control flow of the Turna Flutter application.
tags: [architecture, flutter, courses, review, anki, ai, persistence]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-c06476d00b45e109d6fc5f5b
    resource: repo://lib/application/ai/engine/ai_engine.dart
  - id: openwiki-source-ec32d377dd2535d785e981bc
    resource: repo://lib/application/ai/practice/ai_practice_job_queue.dart
  - id: openwiki-source-e5a038e32a53fb72be7cfb3c
    resource: repo://lib/application/ai/practice/ai_practice_pipeline.dart
  - id: openwiki-source-662420a99ee0e1bcdc350b72
    resource: repo://lib/application/ai/textbook/textbook_import_provider.dart
  - id: openwiki-source-0869a58ace855b841eab458b
    resource: repo://lib/application/anki_official/lifecycle/official_anki_maintenance.dart
  - id: openwiki-source-58c17b41ba17b873f5eca950
    resource: repo://lib/application/anki_official/render/official_anki_reviewer_channel.dart
  - id: openwiki-source-17b2a068e97f820382e1d06c
    resource: repo://lib/application/anki_official/review/official_anki_review_ledger.dart
  - id: openwiki-source-a141310f570a6598ac3b45d2
    resource: repo://lib/application/maintenance/database_doctor_service.dart
  - id: openwiki-source-604a1e05f4eabb069932348e
    resource: repo://lib/application/providers.dart
  - id: openwiki-source-1d8bd87f346f46d46775c3fb
    resource: repo://lib/core/fsrs_engine.dart
  - id: openwiki-source-2acc7468523c78aa38ac46c9
    resource: repo://lib/courses/course_loader.dart
  - id: openwiki-source-79465645ab4ec8c899f60bac
    resource: repo://lib/courses/course_validator.dart
  - id: openwiki-source-45dd78ad92fa871761911c3f
    resource: repo://lib/data/course_database_seeder.dart
  - id: openwiki-source-d1d82248fd190cf516d65121
    resource: repo://lib/main.dart
  - id: openwiki-source-a895ab1f87062d3b4c34d42f
    resource: repo://lib/routing/course_ready_guard.dart
  - id: openwiki-source-bb0c47c487436cbb62082b84
    resource: repo://lib/routing/routing.dart
  - id: openwiki-source-d615e5e56203858a06b01d70
    resource: repo://lib/service/app_startup.dart
  - id: openwiki-source-04e4b53c51ee6297b71f2e36
    resource: repo://lib/service/locator.dart
  - id: openwiki-source-bf754285ba6d0ec3ab91fbbd
    resource: repo://lib/service/remote_backup/remote_backup_service.dart
  - id: openwiki-source-9fb579427973db902c5b78f5
    resource: repo://lib/views/app.dart
  - id: openwiki-source-36ce3e9fbee18332c200d72b
    resource: repo://native/turna_anki_core/README.md
  - id: openwiki-source-429b743e157b356f0cca4982
    resource: repo://pubspec.yaml
  - id: openwiki-source-24cfba112292fa7f02066ec7
    resource: repo://tool/course_cli.py
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Architecture Overview

Turna is a local-first Flutter language-learning application. Its architecture is best understood as a set of bounded subsystems that meet in a small number of composition points rather than as one large provider graph. The biggest correctness rule is ownership: course content, Turna SRS state, Official Anki scheduler state, AI drafts, backups, and platform capabilities are separate authorities and must not silently write through one another.

## Runtime shape

```mermaid
flowchart TD
    UI["views: lesson, home, review, settings, AI, Anki"] --> APP["application providers/controllers"]
    APP --> DOMAIN["domain models + repository interfaces"]
    APP --> DATA["data: Drift DB, DAOs, repositories, seeding"]
    APP --> COURSES["courses: manifests, loaders, validators, content source"]
    APP --> STUDY["study session + Turna SRS"]
    APP --> ANKI["official Anki engine/projection"]
    APP --> AI["AI engine + feature providers"]
    APP --> SERVICES["service: startup, backup, audio, credentials, platform"]
    ANKI --> NATIVE["Rust turna_anki_core C ABI"]
    DATA --> SQLITE["SQLite / Drift / preferences / files"]
    SERVICES --> PLATFORM["Android, iOS, OHOS capabilities"]
```

`lib/domain` defines course, review, AI, and repository-facing types without owning transport or platform behavior. `lib/data` owns Drift persistence, seeding, repositories, backup-aware database behavior, and durable local state. `lib/application` owns user-facing state machines and coordinators. `lib/views` renders and forwards intents. `lib/service` owns startup, platform integration, credentials, backup transport, and other OS-facing services.

This is not a strict layered codebase in which every lower layer is hidden. It is an ownership architecture: shared models may cross boundaries, but writes must go through the subsystem that owns the truth being changed.

## Startup and composition

`main.dart` installs local-only error handlers and starts the app. Database open and migration are part of the critical startup path because a failed migration may need to swap or restore the database before any feature reads it. Asset seeding and expensive hydration are deliberately split:

1. open/migrate the database;
2. try a fast boot that reads only active-course shells and the first section tree;
3. paint Home immediately for an already-seeded install;
4. continue seeding/hydration after the first frame;
5. run secondary hydration, catalog loading, AI credential loading, and deferred maintenance in the background.

The dependency-injection graph has two tracks. Generated Injectable registration covers synchronous factories and lazy singletons. Manual locator setup keeps async construction, platform directory resolution, the database open/probe/restore/reopen chain, DAO registrations that exist only after a successful open, and services whose factories close over async state.

`providers.dart` builds the app-wide `ChangeNotifier` graph. Its invariant is that every `getIt<T>()` used there resolves the same stateful singleton instance constructor-injected collaborators receive; creating parallel instances would split learner state.

Routing uses generated auto-route code. `CourseReadyGuard` redirects Home to Splash until course shells are ready, while the fast-boot path attempts to make that redirect unnecessary for normal launches.

## Course content pipeline

Course content starts as versioned JSON assets, downloaded updates, imported course packs, AI/textbook-generated sections, or Official Anki projections. The course layer validates and parses this content, while `CourseContentSource` chooses the effective bundled/downloaded source and `CourseLoader` supplies cached runtime trees.

The database is the runtime cache and durable local progress store, not the authoring format. Seeding copies the active content into SQLite with stable IDs so progress can attach to content. Cache invalidation is explicit after imports, AI saves, content updates, and projection rebuilds.

Course validation is shared between runtime, Python authoring tools, and AI generation. This reuse is architectural: it prevents generated or imported JSON from becoming playable merely because one UI forgot to check it.

## Learning and Turna SRS

Lesson screens turn validated course content into interactions, completion state, mistakes, XP, gems, achievements, and progress. Lesson completion is coordinated rather than scattered through individual widgets.

Turna's own review system is FSRS/SM-2-based and separate from Anki scheduling. Turna SRS rows, review ledgers, queue construction, undo/idempotency, and study-session settlement own the behavior of built-in or projected course items. The unified study-session layer supplies presentation receipts, mutation receipts, completion handling, progress settlement, and analytics-independent session summaries.

## Official Anki subsystem

Official Anki is a self-contained subsystem with three distinct planes:

- **native/engine plane**: pinned Rust core, versioned JSON contract, serialized engine calls, scheduler ownership;
- **import/projection plane**: staging, recognition, mapping decisions, course-like projection, source identity;
- **review/lifecycle plane**: shared formal-review host, rendering/media safety, undo/redo, maintenance leases, startup repair.

The official engine owns the Collection and all formal scheduling for official cards. Turna must not write parallel legacy rows or reinterpret scheduler outcomes. Projection may make official content appear course-like, but projection decisions are stored as inputs and rebuilt views, not as independent scheduling truth.

## AI subsystem

AI has the same separation pattern. Feature providers own prompts and parsing; `AiEngine` owns transport, cache, streaming, cancellation, and usage accounting. Conversational assistance does not write curriculum. Practice generation writes versioned AI-library rows. Textbook import writes canonical course content only after user review and the centralized validated save path.

AI configuration keeps non-secret settings in preferences and keys in secure storage. Prompt guardrails are shared across companion surfaces so feature-specific providers do not each invent safety behavior.

## Backup, restore, and maintenance

Backup/restore treats the local device as the source of truth and remote WebDAV as a replication target. Content-addressed media, archive ordering, manifest atomicity, restore staging, and mutual exclusion exist because course DB rows, Official Anki collections, media files, preferences, and generated content have different consistency boundaries.

Maintenance is deliberately explicit. Migration backup, database doctor, Official Anki maintenance leases/jobs, storage audit, and startup recovery avoid concurrent destructive work and preserve evidence needed for retry.

## Platform adaptation

Android, iOS, and OHOS share the Flutter application but diverge in packaging and capability. OHOS requires forked/dependency-overridden Flutter and plugin stacks, a native reviewer ability, different media/service behavior, and a dedicated build pipeline. iOS Official Anki uses a statically linked xcframework; Android uses shared libraries. Platform capability checks must fail closed or degrade explicitly instead of assuming feature parity.

## Cross-cutting rules

1. **One owner per write.** Course JSON, Turna SRS, Official Anki Collection, AI drafts, preferences, and remote backup state have separate owners.
2. **Validate at the boundary.** Imported, generated, downloaded, and projected content must pass the shared validation/normalization path before becoming playable.
3. **Fast boot must not skip correctness.** Critical migration happens before frame one; optional hydration and validation move after it.
4. **Scheduler truth is backend-specific.** Turna FSRS never schedules official Anki cards; the official engine never schedules Turna exercise words.
5. **Long-running work is recoverable.** AI jobs, import sagas, backup/restore, and Anki maintenance persist enough state to retry or fail closed.
6. **Platform degradation is explicit.** Missing native libraries, plug-ins, secure stores, audio backends, or WebView capabilities must surface as capability states rather than silent data loss.

## Where to go next

- Startup and DI details: [Startup, Dependency Injection, and Routing](startup-and-composition.md)
- Directory-by-directory lookup: [Source Map](source-map.md)
- Persistence ownership and schema details: [Persistence and State Ownership](persistence-and-state.md)
- Course content contracts: [Course Model and Validation](../content/course-model-and-validation.md)
- Turna scheduling: [Review, SRS, and Study Sessions](../learning/review-srs-and-study-session.md)
- Official Anki boundary: [Official Anki Native Engine and Contract](../anki/native-engine-and-contract.md)
