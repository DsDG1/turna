---
type: concept
title: Official Anki Review, Rendering, and Lifecycle
description: How official Anki cards are routed into shared study sessions, rendered safely on each platform, answered through the official scheduler, and maintained or repaired without corrupting collection state.
tags: [anki, review, rendering, scheduler, webview, maintenance]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-0869a58ace855b841eab458b
    resource: repo://lib/application/anki_official/lifecycle/official_anki_maintenance.dart
  - id: openwiki-source-175b31cf56b4534ef9ce2946
    resource: repo://lib/application/anki_official/lifecycle/official_anki_repair_executor.dart
  - id: openwiki-source-3df5b33d93a32bab981a2937
    resource: repo://lib/application/anki_official/lifecycle/official_anki_startup_recovery.dart
  - id: openwiki-source-5e72886cdf07cd7f307d7c01
    resource: repo://lib/application/anki_official/lifecycle/official_anki_storage_audit.dart
  - id: openwiki-source-4c9dfbb6bb74cf176c98b742
    resource: repo://lib/application/anki_official/render/official_anki_media_resolver.dart
  - id: openwiki-source-58c17b41ba17b873f5eca950
    resource: repo://lib/application/anki_official/render/official_anki_reviewer_channel.dart
  - id: openwiki-source-b0d1e7748557b909f0ddef5c
    resource: repo://lib/application/anki_official/render/official_anki_reviewer_protocol.dart
  - id: openwiki-source-b55e43fe114918f0033d8b4b
    resource: repo://lib/application/anki_official/render/official_anki_reviewer_router.dart
  - id: openwiki-source-952d3c4cb1ebf2ccd10ff6a6
    resource: repo://lib/application/anki_official/render/official_anki_typed_answer_controller.dart
  - id: openwiki-source-5bcbe8e9a697b77c560f36bf
    resource: repo://lib/application/anki_official/review/formal_review_launcher.dart
  - id: openwiki-source-8dfc5859b0e2b87be42166b0
    resource: repo://lib/application/anki_official/review/formal_review_source_coordinator.dart
  - id: openwiki-source-17b2a068e97f820382e1d06c
    resource: repo://lib/application/anki_official/review/official_anki_review_ledger.dart
  - id: openwiki-source-f1290436affe43bba51d93d6
    resource: repo://lib/application/anki_official/review/official_formal_review_coordinator.dart
  - id: openwiki-source-b54668ef66aeabb01b4aa323
    resource: repo://lib/application/anki_official/review/official_review_advance.dart
  - id: openwiki-source-6ae0b80000d62ca80f43f650
    resource: repo://native/turna_anki_core/contract/operations.md
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Official Anki Review, Rendering, and Lifecycle

Official Anki review is scheduler-owned. Turna may assemble UI state, render HTML, record receipts, and coordinate sessions, but it does not reimplement the scheduling decision for official cards. Every answer, bury, suspend, undo/redo, queue refresh, or quota mutation goes through the official engine and invalidates prior queue snapshots.

## Routing and formal-review ownership

`OfficialAnkiReviewerRouter` is an architectural boundary: official cards must never enter the legacy renderer. Formal review entries resolve onto the shared session host rather than choosing a separate Official versus legacy page from engine kind. Production navigation always opens `AnkiReviewSessionRoute`; tests may intercept that seam, but product code must not fork routing by backend.

`FormalReviewLauncher` resolves every formal-review entry onto one session host. Review All freezes source identity and source order at launch, then `FormalReviewSourceCoordinator` opens one owner-specific session at a time. Card order inside each source remains live in the scheduler. If the catalog is not loaded, exact official source IDs from the due repository are a fail-closed fallback; the coordinator must not synthesize an empty legacy session.

## Live queue contract

`OfficialFormalReviewCoordinator` treats a card snapshot as valid for exactly one scheduler `current`. Any answer or queue mutation invalidates it. The next card always comes from a fresh scheduler queue read, never `index + 1` over a pre-assembled array that may have shrunk or reordered.

Rendered faces are cached per source/card for the lifetime of the session. That cache exists to avoid rendering the same card twice when the live queue is rebuilt; it does not make the queue itself static. Non-blocking render failures ride with the batch and appear in the session summary. If the queue is non-empty but nothing can render, the load outcome is a visible retryable product error and no answer/bury/suspend has been issued.

`official_review_advance.dart` makes mutation ordering explicit:

1. commit the scheduler mutation;
2. rebuild/read the scheduler queue;
3. advance the shared session controller to the scheduler's current card;
4. present that card;
5. acknowledge presentation only after the present succeeds.

This ordering matters most on HarmonyOS, where the native reviewer ability stops Flutter frames underneath it. Advancing without an in-place present leaves the native page waiting forever, while acknowledging presentation before a real move can corrupt receipt state. Advance failure is therefore an error/retry receipt, not a fake `ok` or `ok_complete`.

## Session ledger and due accounting

`OfficialAnkiReviewLedger` implements the shared `ReviewLedger` interface using the official scheduler. Immediately after a mutation, it asks whether the refreshed queue still owes the card rather than inferring due state from the selected rating. A learning card answered “good” can still be owed in the same session, and a lapsed card answered “again” certainly is. Error or truncated-queue cases conservatively count the card as still owed because an extra due count is safer than hiding a card the learner will see next.

The shared `StudySessionController` and settlement service handle presentation receipts, mutation receipts, idempotency, completion, XP/progress settlement, and session summaries. Official-specific code supplies the scheduler-backed batch, ledger, render data, and advance semantics. Do not bypass the receipt pipeline by letting a native page or WebView mutate scheduler state without feeding the outcome back into the controller.

## Rendering pipeline

`OfficialAnkiRenderFacade` is the UI-facing render/compare entry. Engine rendering returns raw goldens plus display HTML. UI displays only the processed display fields; raw `questionHtml` and `answerHtml` remain unencoded goldens for comparison/testing.

Native rendering performs official template evaluation, AV extraction, IRI path encoding, `%`/`?` protection, and CSS `url()` encoding. It also supplies typed-answer metadata, body class, template ordinal, CSS, and AV tags. The browser flag is false in production reviewer renders, and native forces partial rendering off.

A rendered face must stay in fidelity WebView when it contains AV tags, complex HTML/scripts, rich media behavior, or other content that a stripped flip face cannot represent safely. Flip extraction is a presentation optimization, not permission to drop media or evaluate partial HTML.

## Typed answers

Typed-answer comparison is engine-owned. `COMPARE_TYPED_ANSWER` receives the card ID, marker, and provided text and returns comparison HTML plus whether expected text exists. Dart must not parse `{{cN::...}}` markers itself to reconstruct expected answers. `OfficialAnkiTypedAnswerController` coordinates input state and engine comparison so typed answer display stays consistent with Anki's own cloze/type-in semantics.

## Media resolution and HTML safety

`OfficialAnkiMediaResolver` canonicalizes media filenames exactly as stored on disk. It does not NFC/NFD-rename files, strip directories into a different identity, or “normalize” Unicode into names the collection does not contain. Resolution fails closed when paths are unset, the extension is not media-like, the file is missing, or the name attempts traversal.

Media provenance remains answer-sensitive. Projection/fallback logic never renders unknown-side media before reveal because it may expose the answer. HTML media references are extracted from the card's own HTML rather than pushing every collection media file to the reviewer.

The reviewer shell assets under `assets/anki_reviewer` provide the local HTML/CSS/JS frame and MathJax payload. Remote web content is not the trust base for card rendering. Media bytes are served through controlled local/origin-server paths rather than exposing arbitrary filesystem paths to the WebView.

## Android versus HarmonyOS presentation

Android/desktop-style embedding uses the Flutter reviewer surfaces and WebView shell around the rendered display HTML. HarmonyOS uses a separate native reviewer ability because platform WebView and channel behavior differ.

`OfficialAnkiReviewerChannel` is the Dart half of the HarmonyOS reviewer contract. Its wire vocabulary lives in `OfficialAnkiReviewerProtocol` and is mirrored name-for-name in ArkTS; guard tests make renames loud because a production mismatch otherwise appears only as a missing-plugin failure on device.

The HarmonyOS contract is asymmetric by necessity. The origin server answers `onInterceptRequest` synchronously, so it cannot call back into Dart when media is requested. Dart therefore pushes the card's referenced media before `present`. Small files are base64-pushed into the native per-card cache; files above the direct-read threshold remain on disk and are range-read by the origin server. Payloads large enough to jank the UI are base64-encoded in a background isolate, and media pushes are bounded in parallelism because the reviewer already carries a multi-megabyte MathJax payload.

The channel distinguishes settled from transient media outcomes. Missing/rejected names and large files served from disk are settled and must not be retried forever; transient read/channel failures remain unsettled and are retried on the next present. `present` returns the frame's own acknowledgement rather than collapsing all outcomes into success, because “card drew” and “frame gave up” require different recovery.

## Reviewer actions beyond rating

Formal review supports undo/redo, bury, suspend, redo, and quota-sensitive flows through official operations. Operations that mutate the queue must rebuild the live queue and advance through the same scheduler-current contract as a normal answer. Answer-ahead and new-quota extension are explicit contract operations and must not be imitated by editing deck preferences or manipulating local rows.

Lesson/unlock integration treats Anki formal review as a quota-bearing learning activity without turning it into Turna FSRS. Turna-side lesson progress and gamification settlement happen in the shared study-session layer; scheduling remains official-engine state.

## Collection storage, leases, and maintenance

Official catalog state lives in a separate SQLite catalog/database alongside the official collection and media folder. `OfficialAnkiMaintenanceLease` uses one profile-scoped row with owner token, operation kind, heartbeat, expiry, and optional process ID. A live unexpired lease owned by another token prevents concurrent destructive maintenance; acquiring or reacquiring the lease is an atomic SQLite upsert.

`OfficialAnkiMaintenanceJobDao` persists maintenance jobs with pending/retry-wait/running/completed/failed states, attempt counts, byte statistics, and stable error codes. Enqueue is idempotent for the same profile/kind/source while a job is pending or retry-waiting. Retryable failure returns to retry-wait; explicit retry resets state and clears the error.

Maintenance operations include collection integrity checks, media garbage collection, empty metadata pruning, compaction, backup/restore-related work, and v2 retire cleanup. They are engine/collection operations with byte/count receipts, not ad hoc file deletion. Compaction reports before/after/reclaimed bytes or a skip reason.

## Startup repair and audit

`OfficialAnkiStartupRecovery` is the single startup entry: acquire the maintenance lease, run repair/census, re-anchor projections or source state, and drain pending cleanup. Achievements and orphan-media cleanup remain separate concerns. Engine opening uses the same composition root as the normal importer/due sync path.

`OfficialAnkiRepairExecutor` first drives pending v2 retire sequences for `pending_cleanup` or `retiring` sources, then drains pending maintenance jobs. It logs per-source failures and continues rather than letting one bad source block all recovery.

`OfficialAnkiStorageAudit` is read-only. Its receipts contain IDs, hashes, counts, bytes, phases, and error codes—never card text, HTML, typed answers, or media paths. It reports source/attempt state counts, card associations, maintenance backlog, file sizes, and SQLite page/free-list statistics for collection and catalog files.

## Diagnostics-only surfaces

The reviewer/debug pages and repair center are useful diagnostics, but they are not alternate owners of scheduler truth. A diagnostic card view may inspect rendering, source rows, projection rows, or maintenance state; it must not create a second scheduling path or mutate the collection outside the engine operations and maintenance lease rules. UI error views should expose stable codes and retry boundaries rather than raw card content or secret filesystem details.

## Maintenance rules

1. Never route official cards to legacy rendering or legacy scheduling.
2. After any scheduler mutation, read the refreshed official queue before choosing the next card.
3. Feed every native/WebView mutation back through the shared session controller; do not let platform UI become a hidden scheduler owner.
4. Display only processed display HTML and resolve media through the canonical resolver/origin-server rules.
5. Do not parse cloze/type-in expected answers in Dart.
6. Acquire the maintenance lease before destructive maintenance and persist long-running cleanup as resumable jobs.
7. Keep diagnostic receipts metadata-only; no card text, typed answers, HTML, or media paths.
