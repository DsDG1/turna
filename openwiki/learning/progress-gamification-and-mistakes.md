---
type: concept
title: Progress, Gamification, and Mistakes
description: How lesson and review events settle into durable progress, XP, streaks, gems, cosmetics, achievements, study statistics, mistake state, and dashboard projections.
tags: [progress, xp, streaks, gems, achievements, mistakes]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-02c8a969b6e4bc0f2357b990
    resource: repo://lib/application/achievements/achievement_service.dart
  - id: openwiki-source-9222bb34fe04040de6771e87
    resource: repo://lib/application/game_provider.dart
  - id: openwiki-source-321e6b28bd55862e0edb946b
    resource: repo://lib/application/gems_provider.dart
  - id: openwiki-source-2203d2f67d11d284cc33dc83
    resource: repo://lib/application/lesson_progress_provider.dart
  - id: openwiki-source-a5f5191c463b731d1217c76c
    resource: repo://lib/application/mistake_provider.dart
  - id: openwiki-source-057f6636cea49e751eb8fe8c
    resource: repo://lib/application/mistake_review_assembler.dart
  - id: openwiki-source-8468a553875545edfdbf2bd2
    resource: repo://lib/application/progress_provider.dart
  - id: openwiki-source-d06b2f2629dcf9f18306fb00
    resource: repo://lib/application/streak_provider.dart
  - id: openwiki-source-d1bd2a3ff6f5fa10198516dc
    resource: repo://lib/application/study_stats_provider.dart
  - id: openwiki-source-7bfde14a5b3059c6904897d2
    resource: repo://lib/data/gem_ledger_dao.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Progress, Gamification, and Mistakes

Progress and gamification are durable user state, not derived course cache. The central design is to funnel learning events through narrow providers and idempotent ledgers, then project them into UI-facing statistics. Parallel direct writes are dangerous because counters, rewards, achievements, and restore behavior must agree.

## Progress projections

`ProgressProvider` is a read-only UI seam over lesson-completion state. It combines GameProvider lesson completion with per-sub-lesson records from `LessonProgressProvider`. Course-tree widgets do not need to know about XP, streaks, or gems to answer completed/perfect state.

Parent completion and sub-lesson completion are related but not identical. Legacy completed lessons predate per-node records, so callers must treat a completed parent as implying its sub-lessons when displaying tree state. New sub-lesson writes fire no lesson-level stream event, which is why ProgressProvider also listens directly to LessonProgressProvider.

## XP, streaks, and study statistics

`ScoreProvider` owns total XP persistence at the score key. Lesson and review completion coordinators calculate awards; UI widgets must not add XP ad hoc.

`StreakProvider` owns streak preference state and resolves practice-day transitions on app open or qualifying activity. A display-preserving path exists that does not touch StudyLog, review events, dueAt, or SRS APIs; use it only when the user explicitly chooses cosmetic preservation rather than recording learning activity.

`StudyStatsProvider` records completed study activities and projects daily/weekly/history statistics: time, accuracy, XP, lessons, reviews, weak words, and Anki-specific activity. Anki statistics are derived by filtering study logs whose lesson IDs carry the `anki-` prefix; this is a projection, not scheduler truth.

## Gems and cosmetic economy

`GemsProvider` is the UI/wallet facade. It serializes mutating writes through a write chain so simultaneous rewards or spends cannot lose deltas or drive balance negative. Achievement rewards, lesson rewards, review rewards, spends, resets, and restore reconciliation all funnel through the same writer boundary.

`GemLedgerDao` is the durable auditable economy store. Ledger balance is opening balance plus committed signed events. Event IDs are unique, so repeated rewards return as already-recorded instead of double-crediting. Constraint detection intentionally matches error-message shape rather than `SqliteException` type because different storage backends report the same SQLite constraint differently.

Cosmetic purchase is atomic: spend row and entitlement row are inserted in one SQLite transaction. A repeated purchase with the same idempotency key is a success/no-op rather than a second charge. The migration from preference-based gems uses fixed migration transaction IDs and verifies expected balance before completion.

The preferences wallet is a fast mirror and may lag an in-flight write briefly. Diagnostics may expose a numeric reconciliation difference, but must not expose transaction identifiers or wallet contents beyond the intended UI.

## Achievements

`AchievementService` is the single writer for the unified achievement system. Every unlock path—lesson completion, review completion, startup reconcile—goes through `evaluateAndReward`:

1. evaluate published series against the metric snapshot;
2. persist unlock with `rewardGranted=false`;
3. grant gems through GemsProvider;
4. persist `rewardGranted=true`;
5. notify listeners and derive feedback from unseen unlocks.

A crash between persistence and grant is healed by `recoverPendingRewards` on startup, making reward payment exactly-once at the user-visible level. Achievement state v1 data is migration input only; production writes belong to the v2 service/repository state.

## Mistake capture and mastery

`MistakeProvider` maintains a FIFO wrong-answer log with a bounded entry count. It also maintains two dashboard aggregates: daily new-mistake counts for a limited local-day window and cumulative mastered total.

A mistake leaves the active log when it reaches the rewrite goal or is answered correctly in mistake review. Review completion removes only correctly answered entries and counts them as mastered. Undoing a false “forgotten” grade removes the entry without counting mastery because nothing was learned.

Anki uninstall deletion uses explicit source/card identity matching. Legacy IDs, official tree IDs, and card-scoped projection/practice IDs have different shapes, so deletion must not rely on one naive prefix.

`MistakeReviewAssembler` builds a synthetic one-stage review lesson from frozen interaction snapshots, newest mistakes first. Its `entryIds` list is ordered one-to-one with assembled interactions so results can be zipped back to source mistake entries. Entries without snapshots are skipped. Synthetic review sessions suppress normal mistake recording to avoid a feedback loop.

## Restore and reset semantics

Restore must refresh or hydrate providers after replacing persisted blobs: study stats re-emits aggregates, mistake state drops stale decoded state before hydration, gems re-runs idempotent migration/reconciliation, achievements reload persisted state, and progress providers refresh completed sets.

Account reset is coordinated. GameProvider reset combines score, streak, gems, achievements, cosmetics, and lesson progress in an ordered pass and emits one consistent aggregate. Achievement reset clears v2 state, projection, and migration marker while v1 migration input is cleared by the broader account reset.

## Maintenance rules

1. Never write gem balance directly from UI; use the serialized provider/ledger path.
2. Rewards that can be retried must have stable idempotency keys.
3. Achievements must be evaluated after authoritative XP/progress/study-log writes, not before.
4. Do not count uninstall or undo cleanup as mastery.
5. Treat dashboard statistics as projections from durable logs/mistake state, not independent truth.
6. After restore, explicitly reload or reconcile every affected provider.
