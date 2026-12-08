---
type: concept
title: Lesson Experience and Interaction Rendering
description: Runtime flow for course lessons, sub-lessons, interaction rendering, completion, mistakes, undo, resume, and media behavior.
tags: [lessons, interactions, rendering, completion, mistakes]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-9ce2a6129655b4afd5adafa4
    resource: repo://lib/application/lesson_completion_coordinator.dart
  - id: openwiki-source-2203d2f67d11d284cc33dc83
    resource: repo://lib/application/lesson_progress_provider.dart
  - id: openwiki-source-882830e51aba96479fbec204
    resource: repo://lib/application/lesson_viewmodel.dart
  - id: openwiki-source-2acc7468523c78aa38ac46c9
    resource: repo://lib/courses/course_loader.dart
  - id: openwiki-source-95930ad88c60f4e7d69c85b6
    resource: repo://lib/domain/course/interaction.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Lesson Experience and Interaction Rendering

The lesson experience is coordinated by `LessonViewModel`, not by individual renderer widgets. Renderers report correctness; the ViewModel owns progression, submission state, SRS outcomes, mistakes, undo, segment boundaries, and completion triggering.

## Loading and lesson forms

`loadLesson` first uses already-populated lesson bodies when available. Course-tree lessons normally contain only L1 metadata with empty content, so the ViewModel falls through to the v2 lesson supply and then `CourseLoader.loadLessonById`. `loadLessonInstance` accepts synthesized in-memory lessons such as daily challenge or mistake-review sessions; both entry points share the same reset path so they cannot drift.

Practice lessons are modeled as stages containing interactions. Guide lessons instead advance through ungraded pages and settle only their course-completion bit: no XP, gems, correctness summary, or study-activity settlement.

## Sub-lesson sessions

A multi-sub-lesson lesson can play as segments. Completed sub-lessons are skipped on re-entry, so a half-finished segmented lesson resumes at its first unfinished node; a fully complete lesson deliberately replays from the beginning. When a specific `subLessonId` is opened, the ViewModel synthesizes a one-segment lesson instance while retaining parent context. That makes progress counters, undo, result dialogs, and completion settlement session-scoped without special-casing every widget.

Non-final segment completion parks the walker and blocks `advance` until the user acknowledges the sub-lesson result dialog and calls `continueToNextSegment`. The final segment goes straight to lesson completion.

## Interaction dispatch and identity

Interactions are dispatched through renderer components under `lib/views/lesson/components/interactions/`. The renderer selected depends on the sealed `Interaction` variant: choice, multi-select, fill blank, translate, listen-pick, dictation, read-aloud, reorder, reading types, show-word, Anki flip, image recall, and listen-only each have dedicated behavior.

Per-item state is keyed by stage ID plus the interaction's stable ID. Legacy items without IDs fall back to `legacy-<index>` so keys remain stable across parent-stage reordering. Unknown/corrupt interaction types use the sentinel path described by the course model and must not be registered into SRS.

## Submission, SRS, and mistakes

A renderer submits a binary correctness verdict through `submitInteraction`. Items are submitted at most once per lesson pass; retries or resets clear submission state. Question results are cached incrementally in submission order, so completion UI does not rewalk every stage or keep a separate completed-count counter that can drift.

When a concrete word/expression ID exists, the ViewModel feeds binary pass/fail into FSRS. Sentinel IDs and unregistered phantoms are skipped. Lessons register `ShowWord` interactions and linked grammar points into the appropriate queues when loaded.

Wrong answers normally go to the mistake log. Synthetic review sessions can load with `recordMistakes:false` so their own completion pruning does not create a feedback loop; individual objectively graded submissions can still override that choice with a card-specific word ID.

## Undo and retry

Undo is a two-layer restore. Before applying a grade, the ViewModel captures prior word/expression/grammar SRS snapshots for every queue touched. `undoLastInteraction` first restores visible card/counter state and then awaits durable rollback through the SRS queue gate. If an in-flight grade still holds the gate, undo returns false and the entry remains available for a later retry.

Mastery lessons have an 80% pass threshold. Finishing every interaction without reaching it is distinct from not starting; the UI can offer `retryMastery`, which resets progression and drains undo state.

## Completion coordination

Lesson completion is idempotent. `advance` fires completion asynchronously so side effects continue even if the user backs out quickly; a guard prevents double completion from repeated advance or mastery retry.

`LessonCompletionCoordinator` owns side effects outside the ViewModel: XP, gems, progress records, study statistics, and achievements. Ordering matters because authoritative writes must land before the single achievement evaluation, giving the evaluator a consistent metric snapshot. Each side effect is independent so one failure does not abort the rest.

A targeted sub-lesson session pays rewards as its own reward unit. Lesson-level completion is recorded only when the session finishes the last remaining sub-lesson; lesson perfect state means every sub-lesson was perfect. Flat lessons settle directly with their own perfect flag.

`LessonProgressProvider` owns completed/perfect lesson and sub-lesson sets. Sub-lesson completion writes are idempotent and do not by themselves mark the parent lesson complete. Restores can refresh cached sets; language uninstall cascades remove that language's lessons and rewrite derived counters.

## Media, audio, and platform degradation

Interaction renderers use the shared audio/TTS/read-aloud infrastructure rather than owning platform playback policy. Prompt/answer-face media rules come from the interaction model. Dictation must not expose answer text before submit; image recall requires prompt-proven images; read-aloud degrades to listen-only when recognition is unavailable. Imported Anki media strips resolve media through source-aware paths rather than assuming bundled assets.

## Maintenance rules

1. Put progression rules in `LessonViewModel`, not renderers.
2. Renderer widgets should report verdicts and display state, not write SRS/progress directly.
3. Preserve stable item IDs and sentinel filtering when adding interaction types.
4. Route completion rewards through the coordinator so achievement ordering remains consistent.
5. Do not record mistakes from synthetic review sessions unless the session intentionally overrides the rule.
6. Treat undo as a durable multi-queue rollback, not just a UI index decrement.
