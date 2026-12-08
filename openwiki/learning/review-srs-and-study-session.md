---
type: concept
title: Review, SRS, and Study Sessions
description: Turna's FSRS/SM-2 scheduling model, queue ownership, unified study-session state machine, receipts, idempotency, undo, due calculation, and settlement.
tags: [srs, fsrs, sm2, review, study-session, undo]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-17b2a068e97f820382e1d06c
    resource: repo://lib/application/anki_official/review/official_anki_review_ledger.dart
  - id: openwiki-source-f3d826ac7bbdb02b4d7c820a
    resource: repo://lib/application/grammar_review_provider.dart
  - id: openwiki-source-9ce2a6129655b4afd5adafa4
    resource: repo://lib/application/lesson_completion_coordinator.dart
  - id: openwiki-source-882830e51aba96479fbec204
    resource: repo://lib/application/lesson_viewmodel.dart
  - id: openwiki-source-a297dec312c1fe49b2eba924
    resource: repo://lib/application/review_dashboard/review_dashboard_repository.dart
  - id: openwiki-source-6468b89fc94cee00e07fb5be
    resource: repo://lib/application/srs_provider.dart
  - id: openwiki-source-67b4d458e1df940ff26c2920
    resource: repo://lib/application/srs_queue_provider.dart
  - id: openwiki-source-4dd62e66e6ba75ae838ad49d
    resource: repo://lib/application/study_session/session_settlement_service.dart
  - id: openwiki-source-5de05b91148b18a05feae525
    resource: repo://lib/application/study_session/study_ledger_adapters.dart
  - id: openwiki-source-b097dfcad566c74081bc6b33
    resource: repo://lib/application/study_session/study_session_controller.dart
  - id: openwiki-source-1d8bd87f346f46d46775c3fb
    resource: repo://lib/core/fsrs_engine.dart
  - id: openwiki-source-a321d8b8e81b4b1e966dd0c4
    resource: repo://lib/core/fsrs_optimizer.dart
  - id: openwiki-source-afcf60cf3ea7f1aa73dcd6e6
    resource: repo://lib/core/sm2.dart
  - id: openwiki-source-a88babff0dae7ec7c2ae9c99
    resource: repo://lib/domain/repositories/i_review_history_store.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Review, SRS, and Study Sessions

Turna has two review authorities. **Turna SRS** schedules built-in course words, expressions, grammar points, and projected lightweight review items. **Official Anki rslib** schedules official cards inside the Collection. They share UI/session infrastructure but must never share scheduling truth.

## Scheduling algorithms and domain types

`sm2.dart` implements the legacy SM-2 quality-grade scheduler. `fsrs_engine.dart`, `fsrs_optimizer.dart`, `fsrs_relearn.dart`, and `srs_scheduler.dart` implement the newer FSRS-oriented state, desired-retention targeting, local weight fitting, relearn behavior, and scheduling calculations. Binary lesson outcomes are mapped into pass/fail scheduling inputs; there is no user-facing grade scale merely because SM-2 internally uses quality numbers.

Domain review types define card identity, queue ownership, review events, ledger rows, due state, and session summaries. Review history is durable evidence used for retention/activity analysis and FSRS optimization; it is not a transient UI log.

## Queue ownership

`SrsQueueProvider` is the shared base for word/expression and grammar queues. It owns durable row reads/writes through `ISrsStateStore`, in-memory due caches, review application, undo gates, and review-event recording. `SrsProvider` handles the word/expression queue; `GrammarReviewProvider` handles grammar points.

Queue identity matters. The durable `srs_states.queue` column isolates queues even though they share a table, and cross-pool item IDs must remain unique within a language. Deletion by prefix is used for deck uninstall but is dangerous unless source identity is exact.

Due calculation is time-aware. Providers cache due lists/counts only inside explicit validity windows so wall-clock movement can make a card due without waiting for the next write. Anki-owned IDs are excluded from ordinary course SRS due lists.

## Unified study-session state machine

`lib/application/study_session` provides the shared host used by review sessions and formal Official Anki sessions. `StudySessionController` coordinates a batch of study items, presentation state, mutation results, completion, and summary propagation. `anki_study_session_host.dart` adapts the host to review routing while `study_ledger_adapters.dart` maps backend-specific ledgers into a common interface.

A session is not simply “iterate an array”. The controller expects ledger/backend implementations to report whether the current item is still owed after mutation and may rebuild its visible item list when the backing queue changes. This is how Official Anki live queues participate without weakening scheduler ownership.

## Presentation and mutation receipts

Presentation receipts record that an item was actually shown. Mutation receipts record the outcome of answer/undo/bury/suspend/advance operations. These receipts are correctness and idempotency infrastructure, not analytics decoration.

A mutation receipt must correspond to exactly one scheduler mutation or explicit failure. Retries, duplicate taps, lifecycle interruptions, or platform page loss must not create duplicate durable grades. Presentation acknowledgement is separate from mutation: a card can fail to draw before any answer is attempted, and that must not be reported as completion.

The shared session layer uses stable item/session IDs so duplicate events can be detected and ignored or reconciled. Native reviewer surfaces must feed results back through the controller; a WebView or ArkTS page must never become a hidden scheduler owner.

## Undo and idempotency

Turna review undo restores prior SRS row state through gate-protected queue methods. If a grade write is in flight, undo is refused rather than racing it. Lesson-level undo restores visible counters separately but delegates durable rollback to the queue owner.

Review history deletion for undo is deliberately narrow: delete the latest event for the affected card only when it corresponds to the mutation being undone. Do not bulk-delete by time or session because mixed queues or retries may interleave events.

Idempotency depends on stable event/card/session identity. Retrying a mutation after uncertainty must consult durable state or use unique keys; simply reapplying an answer can double-count history, rewards, or review statistics.

## Session settlement

`SessionSettlementService` turns completed sessions into rewards, progress, study stats, achievement evaluation, and review ledger completion. Lesson completion and review completion share the same broad ordering principle: authoritative writes land before achievement evaluation.

Settlement must distinguish empty, interrupted, partially completed, and completed sessions. A queue that becomes empty because all cards were answered differs from a load failure or a session abandoned before presentation. Receipts and ledger state drive that distinction.

## Review dashboard and statistics

Review dashboard code projects durable review events, SRS states, mistake state, study logs, and source identity into due counts, retention, activity, heatmaps, weak areas, and per-source breakdowns. It is read-side projection. A dashboard must never mutate scheduler rows to make numbers convenient.

FSRS optimization uses stored review history to fit local weights. Settings store desired retention, optimized weights, fit timestamps, and sample counts. Applying optimized parameters must be transactional across persistence and scheduler refresh; a shim that only updates display state is deprecated.

## Official Anki boundary

Official Anki formal review uses the unified host but not Turna FSRS. Its ledger asks the refreshed official queue whether the mutated card is still owed. Bury, suspend, undo/redo, quota extension, and ahead-of-time answers are official operations. Turna may settle XP/progress/statistics around those operations, but it must not write equivalent scheduling state into `srs_states` for official cards.

## Maintenance rules

1. Decide whether an item belongs to Turna SRS or Official Anki before touching review code.
2. Never infer official scheduler outcomes from ratings; refresh/read the owning queue.
3. Keep presentation, mutation, settlement, and analytics events distinct.
4. Make retries idempotent through stable identities and durable state checks.
5. Undo must restore the exact scheduler state it captured, not approximate by reversing intervals.
6. Dashboards and analytics are projections; scheduler rows and review events are the durable inputs.
