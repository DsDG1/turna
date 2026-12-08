---
type: concept
title: Anki Import, Recognition, and Course Projection
description: How official-first .apkg imports move through atomic planning, staging, recognition/adaptation, course projection, and safe uninstall or recovery.
tags: [anki, import, recognition, projection, staging, data-safety]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-81200e236fcdff82eda78b73
    resource: repo://lib/application/anki_import/anki_import_completion_coordinator.dart
  - id: openwiki-source-6bc13bf204ba7b81a26d5de4
    resource: repo://lib/application/anki_import/anki_import_controller.dart
  - id: openwiki-source-fd4c6d627fa642837ce9128c
    resource: repo://lib/application/anki_import/anki_import_official_flow.dart
  - id: openwiki-source-0951ae514a24a6cb635b54ad
    resource: repo://lib/application/anki_import/recognition/policy/presentation_policy.dart
  - id: openwiki-source-cbc84aed6e7c5b0b1bd368d8
    resource: repo://lib/application/anki_import/recognition/recognize/recognizer.dart
  - id: openwiki-source-4f241ea52fa196c40b4c991e
    resource: repo://lib/application/anki_official/anki_deck_manager.dart
  - id: openwiki-source-6c6624944d9ca902a3d8d39f
    resource: repo://lib/application/anki_official/import/anki_import_execution_plan.dart
  - id: openwiki-source-75d68c3a3fffff1c4cd63615
    resource: repo://lib/application/anki_official/import/official_anki_staging_manager.dart
  - id: openwiki-source-3df5b33d93a32bab981a2937
    resource: repo://lib/application/anki_official/lifecycle/official_anki_startup_recovery.dart
  - id: openwiki-source-24bce7d1fbf662b8a0a13926
    resource: repo://lib/application/anki_official/projection/official_anki_course_entry.dart
  - id: openwiki-source-43be0c0095948b01ecb7c652
    resource: repo://lib/application/anki_official/projection/official_anki_mapping_suggestion.dart
  - id: openwiki-source-6db11f9ffd401e9974413489
    resource: repo://lib/application/anki_official/projection/official_anki_projection_payloads.dart
  - id: openwiki-source-28fe3525a39ea879c31cea63
    resource: repo://lib/application/anki_official/v2/official_anki_v2_decision_store.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Anki Import, Recognition, and Course Projection

Turna's Anki import path is **official-first**. The old Dart `.apkg` parser is not a product import writer; it survives only as a migration/read concern. A new import either uses the Official Anki engine or creates no source at all. This is a correctness boundary: the actual writer, persisted owner, and review-route owner must agree for every import plan.

## Atomic execution plan

`AnkiImportController` is the wizard state-machine owner. The page renders typed states and forwards intents; long operations are single-flight and generation-tagged so stale asynchronous results cannot overwrite a later user choice. `.apkg` is the real package input; `.colpkg` is accepted only so the wizard can route the user to guidance.

Each picked file produces one frozen `AnkiImportExecutionPlan`. The plan is resolved once from product mode, platform, native-library availability, feature flags, and file shape, then threaded through parse, preview, saga, projection, identity, and summary. Later stages do not re-read flags and cannot disagree about whether the import is official, unsupported, or fail-closed.

The execution kinds are intentionally strict:

- **official**: the Official Collection is the only writer; no legacy NoteStore or Turna Anki SRS writer is created;
- **unsupported**: the platform/product mode does not support import;
- **failClosed**: Official was required but runtime or capability is missing, so no source is created and the flow never degrades to a legacy writer.

Parse and commit work runs inside the remote-backup study-activity mutual-exclusion scope. A running backup surfaces as a wizard failure instead of racing the snapshot.

## Official-first staging saga

The official-first flow is a saga, not a direct write into the live collection:

<!-- openwiki: mermaid parse failed and this diagram was converted to a text fence so it does not break rendering. Fix the diagram source and restore the mermaid fence. Parser error: Heuristic: a semicolon inside a label breaks rendering; rephrase the label. -->
```text
flowchart TD
    A["picked package"] --> B["atomic execution plan"]
    B --> C["one-shot staging collection"]
    C --> D["schema/projection preview"]
    D --> E{"user confirms?"}
    E -->|"cancel/discard"| F["discard staging; live collection untouched"]
    E -->|"commit"| G["promote staging into live collection"]
    G --> H["fallback to package import when promotion unavailable"]
    H --> I["persist decisions + project v2/course views"]
```

`OfficialAnkiStagingManager` owns a one-shot staging collection directory and isolate. Staging lets the app inspect schemas, counts, mappings, media, and sample cards before the user commits. Cancellation persists discard intent and asks the staging saga to abort; the live Collection is not touched by preview cancellation. Windows file-locking is explicitly accounted for when tearing down the isolate.

Commit is single-flight. After successful live promotion, shared completion work invalidates course caches, reloads course data, and persists course ordering. Completion never silently switches the active course; opening the imported course remains a separate user intent.

## Source identity, unfinished imports, and recovery

A source digest and catalog identity are established before commit so re-picking the same package can be recognized. If the picked package matches an active source, the wizard offers open/replace semantics rather than blindly duplicating it.

Interrupted or unfinished official imports are first-class state. The wizard refuses a new pick while an unfinished official import blocks the catalog, and the failure surface offers discard/resume semantics rather than hiding the partial state. `OfficialAnkiStartupRecovery` is the single startup entry for lease acquisition, repair/census, re-anchoring, and pending cleanup; it uses the same composition root as the normal importer when engine access is required.

## Recognition model

Recognition is notetype-level, not card-level. `CardRecognizer` runs once per notetype from declared structure, sample values, and template facts. A role-binding solver first binds fields to semantic roles such as prompt/response/audio/options. Independent archetype rules then contribute weighted evidence across structure, binding, and content layers; ties prefer the earlier layer. Corroborating evidence can raise confidence, but cards are never reclassified individually.

The result carries:

- archetype and confidence;
- evidence signals;
- role bindings;
- field count and template-facts hash.

Persisted mapping statuses are collapsed to `auto`, `review`, `manual`, and `skipped`. High-confidence recognition can become automatic, uncertain cases request human review, manual means the user took ownership, and skipped excludes a notetype from exercises. Recognition provenance and template-face facts ride with the mapping so later presentation decisions do not need another engine round-trip.

User-edited mappings are guarded: prompt and response may not share a field except for single-field/cloze notetypes. Rows written before recognition existed decode with version-zero provenance, and rows without face facts cannot prove media sides.

## Per-card extraction and presentation policy

After the notetype plan exists, `OfficialAnkiRoleValues` validates and extracts each card under that plan. Cards are checked for archetype conformance; a card that violates the notetype archetype falls back to fidelity/original rendering rather than being re-recognized. Examples include missing cloze markers, unalignable options, or complex/script content absent from the samples.

`OfficialAnkiPresentationPolicy` is the single card-level decision point. It maps archetype, extracted values, mapping trust, enabled kinds, and formal-review mode to one projection kind plus explicit reasons. Important fallbacks are:

- formal review keeps the original card first because changing prompt direction or hints changes recall difficulty;
- low-confidence untrusted recognition falls back to `canonicalLink` fidelity rendering;
- archetype violations fall back to `canonicalLink`, except short pair-like choice cards may degrade to flip;
- choice cards require explicit resolvable options before becoming single- or multi-select;
- image recall and dictation are opt-in only and require proven media plus suitable short answers;
- audio-first cards use listening presentations only when the kind is enabled and audio exists.

Media provenance is conservative. Projection extraction records every media occurrence with the face it was proven to belong to. If any occurrence needed for a flip presentation has an unknown face, the card degrades to `canonicalLink`; unknown-side media is never rendered before reveal because it might expose the answer.

## Projection into course-like learning

`OfficialAnkiCourseEntry` exposes official projected sections only when course-entry projection is enabled and the source projection is active. It reads the view-store index and optional v2 catalog, never projection staging. Cold-start behavior deliberately still resolves v1 projected sections when the importer catalog is not yet open.

Projection payloads convert recognized card values into course-like vocabulary/items and interaction kinds. The canonical-link kind preserves original Anki rendering as a linked/fidelity presentation. Structured kinds include flip, multiple-choice, multi-select, listen-pick, type-answer, fill-blank, translate, image-recall, and dictation, but availability is constrained by recognition, mapping, enabled kinds, and media proof.

`OfficialAnkiV2DecisionStore` persists mapping decisions inside the Collection through the engine config operations. Writes are atomic at the Collection layer, same-value rewrites are no-ops, corrupt values read as missing, and deleting a source removes its decision keyspace.

## Uninstall and deferred cleanup

`AnkiDeckManager` centralizes uninstall. It resolves the persisted owner from CourseDatabase authority rather than trusting a course-tree prefix. Official hard uninstall deletes the source's notes/cards from the Official Collection and drops projection rows, vocabulary rows, unification bookkeeping, catalog rows, review history, and mistake-log entries in the same saga.

Collection deletion is structured, not best-effort. If the engine is unavailable or deletion fails, the source is marked for pending/retiring cleanup and its catalog/migration rows are retained because they are the only way to find the notes again. The user-visible removal is deferred, and startup or explicit retry resumes cleanup. Ids that resolve to no owner are already gone and report as removed rather than creating legacy cleanup writers.

## Maintenance rules

1. Never add a parallel import writer or re-derive the execution plan halfway through the wizard.
2. Preview and recognition must remain staging-only; live Collection writes belong to commit.
3. Keep recognition at notetype granularity and presentation decisions inside the single policy resolver.
4. Treat unknown media faces as answer-sensitive and preserve original rendering.
5. Never delete catalog/migration rows when Collection cleanup fails; they are recovery evidence.
6. Cache invalidation and course-order refresh are completion concerns, not permission to switch the learner's active course.
