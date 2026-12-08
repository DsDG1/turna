---
type: concept
title: Official Anki Native Engine and Contract
description: The pinned Anki rslib dependency, Turna patch discipline, C ABI, versioned JSON operation contract, host/native compatibility, platform linkage, and licensing obligations.
tags: [anki, rust, ffi, contract, native, licensing]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-307f6de6cb7d5b0e7cb6847f
    resource: repo://lib/application/anki_official/engine/official_anki_in_process.dart
  - id: openwiki-source-58079a7194f61d4ff47673bc
    resource: repo://lib/application/anki_official/engine/official_anki_native_availability.dart
  - id: openwiki-source-33a1c6ad1c0774c534787672
    resource: repo://lib/application/anki_official/engine/official_anki_worker.dart
  - id: openwiki-source-ad8c09ef656415d186424178
    resource: repo://native/turna_anki_core/bridge/src/abi.rs
  - id: openwiki-source-d53cf037f53f3ab29eb60f86
    resource: repo://native/turna_anki_core/bridge/src/contract.rs
  - id: openwiki-source-abd5e5903e6dba7baf71624a
    resource: repo://native/turna_anki_core/bridge/src/lib.rs
  - id: openwiki-source-af979b393975f2f757e03933
    resource: repo://native/turna_anki_core/build.rs
  - id: openwiki-source-3d30f5f74a3ae5ec8f2a9407
    resource: repo://native/turna_anki_core/Cargo.toml
  - id: openwiki-source-6ea30523c8fedf864ffe3213
    resource: repo://native/turna_anki_core/contract/compatibility.md
  - id: openwiki-source-6ae0b80000d62ca80f43f650
    resource: repo://native/turna_anki_core/contract/operations.md
  - id: openwiki-source-43367b144c94ca82e4d972c5
    resource: repo://native/turna_anki_core/licenses/SOURCE-OFFER.md
  - id: openwiki-source-0ea50150c31ee75db89641a2
    resource: repo://native/turna_anki_core/licenses/THIRD-PARTY-NOTICES-DRAFT.md
  - id: openwiki-source-36ce3e9fbee18332c200d72b
    resource: repo://native/turna_anki_core/README.md
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Official Anki Native Engine and Contract

`native/turna_anki_core` is Turna's pinned official Anki Rust core and C ABI. It exists so formal Anki import, rendering, scheduling, maintenance, and collection ownership can use upstream Anki semantics instead of reimplementing them in Dart. The bridge is a Turna-owned boundary around upstream `rslib`; it is not a general copy of Anki's protobuf or desktop architecture.

## Pinned upstream and patch discipline

The `anki/` directory is a Git submodule detached at upstream commit `967aa0d578fc75181e292e95326f9b58698da25c` (`25.09.2-370-g967aa0d57`). The build intentionally must not follow `origin/main` or point Cargo at an arbitrary machine-local Anki checkout. The only allowed Cargo paths are repository-relative paths under `native/turna_anki_core/anki`.

The reproducible tree is the upstream pin plus six reviewed patches:

1. export `ProgressState`;
2. export `clear_study_queues` for off-queue answers;
3. export `encode_iri_paths` for bridge display HTML;
4. export `ImportProgressView` and its re-export for `LATEST_PROGRESS`;
5. the media-toggle / foreign-collection import support used by staged import and `PROMOTE_STAGING_COLLECTION`.

`build.rs` derives expected marker lines from `patches/*.patch` and fails the build when the submodule is missing or unpatched. It also compares `contract/BACKEND_COMMIT` with the submodule HEAD and panics on drift unless `TURNA_ANKI_ALLOW_PIN_DRIFT=1` is explicitly set for a diagnostic build. This turns pin and patch mistakes into build failures rather than opaque rslib compile errors.

A fork mirror exists only as a convenient way to fetch the exact pinned tree. It is not the build authority; the submodule pin plus replayed patches remains authoritative.

## Crate shape and build inputs

The bridge crate `turna_anki_bridge` builds `cdylib`, `rlib`, and `staticlib` artifacts. It is a standalone Cargo package rather than a workspace because upstream `rslib` already belongs to the Anki workspace. The crate depends on `anki` and `anki_proto` through repository-relative paths and enables Tokio `io-util` locally because feature unification differs when `rslib` is built outside the full Anki workspace.

Host builds require the Rust toolchain from `rust-toolchain.toml`, `protoc` 31.1, the checked-out submodule, applied patches, and Anki's FTL submodules. The build scripts centralize those requirements instead of relying on ambient developer state.

## Exported C ABI

The public C ABI is intentionally small and stable:

- `turna_anki_abi_version`
- `turna_anki_engine_new`
- `turna_anki_engine_open`
- `turna_anki_call`
- `turna_anki_cancel`
- `turna_anki_engine_close`
- `turna_anki_buffer_free`

`TURNA_ANKI_ABI_VERSION` is currently `1`. Handles are `u64` registry IDs, never raw `Collection` pointers. The engine lifecycle is `Created -> Open -> Closed -> released`. Buffers returned across FFI are owned by Rust until the caller invokes `turna_anki_buffer_free`; tests cover close-idempotence, oversized input, empty input, and memory-release behavior.

The Dart `OfficialAnkiNativeTransport` is the process-local owner of those symbols. Android and other dynamic-library platforms load a shared library; iOS links a static xcframework and therefore looks symbols up in `DynamicLibrary.process()` rather than opening a file. A separate ABI probe can load the library without opening an engine handle, allowing diagnostics to distinguish “cannot load” from higher-level capability refusals.

## Versioned JSON contract

The transport payload inside `turna_anki_call` is versioned JSON, not the archived spike proto. Current contract version is **1.13**. Operations are numbered append-only; retired numbers are never reused.

The compatibility rules are explicit:

- different major versions reject with `CONTRACT_VERSION_MISMATCH`;
- same major with an older Dart minor ignores unknown additive response fields;
- same major with a newer Dart minor may call new operations only when `ENGINE_INFO.capabilities` includes them;
- deleting a field, changing its type, or changing default semantics requires a major bump;
- backend commit is injected at native build time from `contract/BACKEND_COMMIT`.

Most request/response DTOs are camelCase. Four snake-case compatibility families remain on the wire: import-log IDs, deck-tree counts, undo status fields, and `LATEST_PROGRESS` operation fields. `answerToken` is opaque and single-use, while `GET_REVIEW_QUEUE` creates a new session/queue epoch.

## Operation families

The v1.13 table covers these broad families:

| Family | Representative operations |
| --- | --- |
| Engine/collection lifecycle | `ENGINE_INFO`, `OPEN_COLLECTION`, `CLOSE_COLLECTION`, `CHECK_COLLECTION` |
| Import/staging | `IMPORT_PACKAGE`, `LATEST_PROGRESS`, `CANCEL_OPERATION`, `SUMMARIZE_IMPORTED_NOTES`, `PROMOTE_STAGING_COLLECTION` |
| Browsing/projection | `LIST_DECK_TREE`, `SEARCH_CARDS_PAGE`, `GET_NOTE_CARDS_BATCH`, `GET_CARD_DESCRIPTORS_BATCH`, projection schema/read/row operations |
| Review scheduling | current deck, queue, next-state description, answer, undo/redo, counts, congrats, bury/suspend, stats |
| Mutation/maintenance | delete notes/cards, schedule-as-new, answer-ahead, quota extension, media GC, metadata prune, compact, checkpoint diff |
| Collection config | `GET_CONFIG`, `SET_CONFIG` |

Operation 9, the old unbounded `SEARCH_CARDS`, is permanently retired in v1.10 and must never be reused. Paged search uses `SEARCH_CARDS_PAGE`.

`SUMMARIZE_IMPORTED_NOTES` is a SQL aggregate used for import previews, replacing a per-note descriptor walk. `PROMOTE_STAGING_COLLECTION` is the single live write after the user confirms a staged import; on failure the saga falls back to importing the original package. `with_media:false` skips both package media copy and staging media-folder copy.

## Content generation versus paging generation

`BEGIN_PROJECTION_READ.collectionGeneration` has content-generation semantics. It advances only for content-changing operations such as package import, note/card deletion, undo/redo, restore, and collection reopen. It intentionally survives scheduling-only mutations such as answering or burying cards, so a projection snapshot remains usable while review progress changes.

Paging tokens have their own page generation that advances on every mutating operation. Do not conflate the two counters: one protects stable content projection, the other detects mutation during paging.

## Config operations and atomicity

`GET_CONFIG` reads one Collection config entry and treats missing or unparsable JSON as absent. `SET_CONFIG` writes one entry inside a single Collection transaction using rslib `set_config_json`; it is not undoable, but a mid-operation kill cannot leave a half-written key.

Write gates are part of the trust boundary:

- keys must start with `turna.`, so the bridge cannot overwrite Anki-native keys such as scheduler or current-deck config;
- values must be JSON objects no larger than 256 KiB serialized;
- explicit or omitted null deletes the key idempotently;
- every write/delete advances content generation because decisions are projection input.

## Scheduler and maintenance semantics

`DELETE_NOTES` is note-scoped and removes every card belonging to listed notes, which suits source uninstall when decks are shared. `DELETE_CARDS` removes exact cards and deletes a note only after its final card disappears. `SCHEDULE_CARDS_AS_NEW` is an explicit reset primitive, not a casual repair operation.

`ANSWER_AHEAD_CARDS` answers cards outside today's due queue through a temporary official filtered deck, skips cards already rated today, then empties and removes that deck. `ENSURE_TODAY_NEW_QUOTA` uses Official Custom Study `NewLimitDelta` to extend today's remaining new-card quota without permanently editing the deck preset.

Media garbage collection is count/byte oriented on the production envelope and does not expose filename ownership guesses. Metadata pruning re-checks use counts and never removes stock notetype 1 or Default deck 1. Compaction vacuums only after space/lock checks and returns before/after byte counts or a skip reason.

## Platform linkage

Android uses `cargo-ndk` and produces ABI-specific shared libraries through `build-android`. The Android workflow verifies symbols and packaged artifacts because a wrong-ABI or missing library cannot be fixed in Dart.

iOS consumes the `staticlib` artifact as `TurnaAnki.xcframework`; it is deliberately not committed. A fresh clone must run `build-ios/build.sh` before `flutter build ios` or `flutter run`. The Xcode project force-keeps all seven exported symbols with `-Wl,-u,_<symbol>`, uses non-global stripping, disables bitcode, and targets iOS 15. `verify_symbols.sh` requires an arm64 slice, seven exported `turna_anki_*` text symbols, and a minimum archive size so dead-code elimination failures are loud.

HarmonyOS uses the same ABI concept but has separate packaging, capability gates, API-level questions, and build scripts. The raw ABI probe exists partly to measure whether a declared minimum API can actually load the library without confusing that result with higher-level product refusal.

## Dart engine ownership

Dart never exposes raw FFI handles to feature code. `OfficialAnkiEngine` is the domain-facing interface, `OfficialAnkiWorker` serializes calls through one owner, and `OfficialAnkiInProcessHost` provides same-isolate import when the worker isolate cannot start. `OfficialAnkiNativeAvailability` dlopens/probes once and caches the result because cutover flags alone cannot prove that the binary is packaged. Sources already recorded as official never degrade to legacy behavior; when their engine is missing they fail closed with diagnostics because their data lives only in the official collection.

## Licensing and distribution obligations

Upstream Anki is AGPLv3-or-later, and the bridge crate is also licensed AGPL-3.0-or-later. The repository carries `licenses/ANKI-LICENSE`, draft third-party notices, and a source offer. The engineering conclusion is “go with conditions”: Turna's GPLv3 status alone does not satisfy Anki AGPL obligations. Distribution, notices, and corresponding-source availability must therefore be treated as release requirements, not optional documentation.

## Maintenance rules

1. Do not update the submodule to a branch tip; update only to an explicit reviewed commit and refresh the pin table plus compatibility evidence.
2. Keep patches small exports or upstream-compatible behavior changes, and keep their marker lines checkable by `build.rs`.
3. Add operations only by appending new numbers and additive fields inside the same major version.
4. Never reuse operation 9.
5. Keep raw templates, filename lists, and other unnecessary internals off production envelopes when aggregate or derived facts suffice.
6. Rebuild and reverify platform artifacts whenever the pin, patches, exported symbols, or toolchain table changes.
