---
type: "Reference"
title: "Turna Quickstart"
openwiki_generated: true
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-8037e2358a2c4f9b2c722a11
    resource: repo://AGENTS.md
  - id: openwiki-source-c06476d00b45e109d6fc5f5b
    resource: repo://lib/application/ai/engine/ai_engine.dart
  - id: openwiki-source-e5a038e32a53fb72be7cfb3c
    resource: repo://lib/application/ai/practice/ai_practice_pipeline.dart
  - id: openwiki-source-0869a58ace855b841eab458b
    resource: repo://lib/application/anki_official/lifecycle/official_anki_maintenance.dart
  - id: openwiki-source-5bcbe8e9a697b77c560f36bf
    resource: repo://lib/application/anki_official/review/formal_review_launcher.dart
  - id: openwiki-source-17b2a068e97f820382e1d06c
    resource: repo://lib/application/anki_official/review/official_anki_review_ledger.dart
  - id: openwiki-source-410eac48aa845eec49a9124e
    resource: repo://lib/application/read_aloud_gate.dart
  - id: openwiki-source-1d8bd87f346f46d46775c3fb
    resource: repo://lib/core/fsrs_engine.dart
  - id: openwiki-source-45dd78ad92fa871761911c3f
    resource: repo://lib/data/course_database_seeder.dart
  - id: openwiki-source-ece4d58cb9a4075d3c231bed
    resource: repo://lib/data/course_database.dart
  - id: openwiki-source-d1d82248fd190cf516d65121
    resource: repo://lib/main.dart
  - id: openwiki-source-bb0c47c487436cbb62082b84
    resource: repo://lib/routing/routing.dart
  - id: openwiki-source-434d8900ada828dbc9961050
    resource: repo://lib/service/read_aloud_backend.dart
  - id: openwiki-source-d2ffe544ae5efe4ab37815ae
    resource: repo://lib/service/remote_backup/restore_staging.dart
  - id: openwiki-source-012f2c78e3b1446dfc35803f
    resource: repo://Makefile
  - id: openwiki-source-11da140c0a1d94e66d5a84d0
    resource: repo://ohos/SIGNING.local.md
  - id: openwiki-source-429b743e157b356f0cca4982
    resource: repo://pubspec.yaml
  - id: openwiki-source-23775c3de52f3ab95a13cb8b
    resource: repo://README.md
  - id: openwiki-source-2faa33ae869e40648b8d25f6
    resource: repo://test/application/anki_official/anki_import_execution_plan_test.dart
  - id: openwiki-source-82b138137d171c1929c38a09
    resource: repo://test/courses/seeder_round_trip_test.dart
  - id: openwiki-source-c9192388b1872f6fc5925bc2
    resource: repo://test/service/startup_fast_boot_test.dart
  - id: openwiki-source-fe35933d2b83065b1dc24700
    resource: repo://tool/build_ohos.py
  - id: openwiki-source-4e2203d9ff9878d2a62a34d5
    resource: repo://.github/workflows/gui_rs_ci.yml
  - id: openwiki-source-e538ddece06c5adfbbd935a4
    resource: repo://tool/gui_rs/MIGRATION_PLAN.md
  - id: openwiki-source-136ff26741db47701a2ad62e
    resource: repo://tool/run_codegen.py
  - id: openwiki-source-9902c5bf1a2ae89318bce409
    resource: repo://tool/run_python_tests.py
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---


# Turna Quickstart

Turna is a local-first Flutter language-learning application with bundled/downloaded course content, FSRS-based review, Official Anki import/review through a pinned Rust engine, AI-assisted learning/content generation, backup/restore, and Android/iOS/OHOS platform adaptations.

Use this page to orient yourself. Do not treat it as a substitute for the canonical subsystem pages.

## First facts

- Runtime app: Flutter/Dart under `lib/`.
- Course authoring: Python CLI/preview tools under `tool/` plus the Rust desktop editor workspace `tool/gui_rs`.
- Tests: mirrored under `test/`; prefer targeted validation.
- Official Anki engine: pinned upstream Anki submodule plus first-party bridge in `native/turna_anki_core`.
- OHOS support: depends on forked/overridden Flutter/plugin packages under `third_party/flutter`; do not remove those overrides casually.
- Local-first privacy: logs and errors stay local; secrets belong in secure storage; never commit credentials or signing material.
- `AGENTS.md` is intentionally minimal: targeted validation, `make gen`, `make build-ohos`, and no secrets.

## Smallest safe commands

```bash
# Regenerate Freezed/JSON/injectable/router/localization output.
make gen

# Static analysis after Dart changes.
flutter analyze

# Focused tests while iterating; examples only:
flutter test test/service/startup_fast_boot_test.dart
flutter test test/courses/seeder_round_trip_test.dart
flutter test test/application/study_session
flutter test test/application/anki_official

# Python-side tooling tests.
python tool/run_python_tests.py

# Rust desktop editor lint and tests.
cargo clippy --manifest-path tool/gui_rs/Cargo.toml --locked --workspace --all-targets -- -D warnings
cargo test --manifest-path tool/gui_rs/Cargo.toml --locked --workspace

# OHOS build; do not replace with ad hoc hvigor/flutter commands.
make build-ohos
```

Run broader `flutter test` when changing cross-cutting architecture or before release-level work. The Makefile and workflow files are authoritative when commands drift.

## Task routing map

| If you are changing… | Start with | Canonical page |
| --- | --- | --- |
| App startup, DI, first-frame behavior, routing guard | `lib/main.dart`, `lib/service/app_startup.dart`, `lib/service/locator.dart` | [Startup, Dependency Injection, and Routing](architecture/startup-and-composition.md) |
| Overall architecture or ownership boundaries | `lib/application`, `lib/data`, `lib/domain` | [Architecture Overview](architecture/overview.md) |
| Where code lives | repository directories | [Source Map](architecture/source-map.md) |
| Drift schema, preferences, user-state ownership | `lib/data/course_database.dart`, `lib/service/locator.dart` | [Persistence and State Ownership](architecture/persistence-and-state.md) |
| Course JSON model/validation | `lib/domain/course`, `lib/courses/course_validator.dart` | [Course Model and Validation](content/course-model-and-validation.md) |
| Course loading, OTA, packs, seeding | `lib/courses`, `lib/data/course_database_seeder.dart` | [Course Loading, Seeding, and Distribution](content/course-loading-and-distribution.md) |
| Authoring CLI/GUI | `tool/course_cli.py`, `tool/gui_rs` | [Course Authoring CLI and GUI](content/authoring-tools.md) |
| Lesson flow/renderers | `lib/application/lesson_viewmodel.dart`, `lib/views/lesson` | [Lesson Experience and Interaction Rendering](learning/lesson-experience.md) |
| Turna review/session logic | `lib/application/study_session`, `lib/core/fsrs_engine.dart` | [Review, SRS, and Study Sessions](learning/review-srs-and-study-session.md) |
| XP, gems, achievements, mistakes | `lib/application/game_provider.dart`, `lib/application/achievements` | [Progress, Gamification, and Mistakes](learning/progress-gamification-and-mistakes.md) |
| AI prompts/providers/networking | `lib/application/ai` | [AI Assistance, Practice Generation, and Textbook Import](ai/assistance-practice-and-textbook.md); [AI Runtime, Configuration, and Safety](ai/runtime-and-configuration.md) |
| Anki import/projection | `lib/application/anki_import`, `lib/application/anki_official/staging` | [Official Anki Import Recognition and Projection](anki/import-recognition-and-projection.md) |
| Anki native contract/bridge | `native/turna_anki_core`, `lib/application/anki_official/engine` | [Official Anki Native Engine and Contract](anki/native-engine-and-contract.md) |
| Anki review/render/lifecycle | `lib/application/anki_official/review`, `render`, `lifecycle` | [Official Anki Review, Rendering, and Lifecycle](anki/review-rendering-and-lifecycle.md) |
| Backup/restore/storage diagnostics | `lib/service/remote_backup`, `lib/application/maintenance` | [Backup, Restore, Maintenance, and Diagnostics](services/backup-maintenance-and-diagnostics.md) |
| Audio/TTS/read-aloud/reminders/accessibility | `lib/service`, `lib/application/audio_controller.dart` | [Audio, Speech, Accessibility, and Notifications](services/platform-capabilities.md) |
| Android/iOS/OHOS packaging and degradation | `android`, `ios`, `ohos`, `pubspec.yaml` | [Cross-Platform Shells and OHOS Adaptation](platforms/cross-platform-and-ohos.md) |
| Build/test/release workflow | `Makefile`, `.github/workflows`, `tool/build_*` | [Build, Test, and Release Operations](operations/build-test-and-release.md) |
| Security/privacy/configuration | credential, endpoint, backup, logging, licensing code | [Security, Privacy, and Configuration](operations/security-privacy-and-configuration.md) |

## Ownership rules that prevent most mistakes

1. **Course assets are authoring truth; SQLite is runtime cache plus durable learner state.** Do not confuse reseedable course rows with authoritative review/mistake/economy rows.
2. **Turna FSRS and Official Anki rslib are separate schedulers.** Never write official card scheduling state into Turna SRS rows or route official cards through legacy scheduling.
3. **AI output is a draft until validated.** Feature providers own prompts/parsing; `AiEngine` owns transport/cache/streaming.
4. **Restore and destructive maintenance require staging, validation, leases/busy gates, and post-write reload.** Direct file replacement is not a valid shortcut.
5. **Platform capability is not assumed.** OHOS, Android, and iOS differ in TTS, speech recognition, WebView, native packaging, secure storage, and file behavior.
6. **Generated files are regenerated, not hand-edited.** Use owning scripts.

## Safe change loop

1. Identify which subsystem owns the truth being changed.
2. Read the canonical wiki page and nearby tests before editing.
3. Make the smallest coherent change, including tests/fixtures/contracts when behavior changes.
4. Run focused validation first.
5. Broaden validation only when the change crosses subsystem or release boundaries.
6. Check for generated-code drift, secrets, or accidental artifact inclusion before committing.

## Platform exceptions to remember

- `make build-ohos` owns the OHOS sequence because dependency forks, native libraries, signing, and packaging order are coupled.
- iOS `TurnaAnki.xcframework` is generated and intentionally not committed.
- The standalone Official Anki reviewer route is diagnostics-gated; production formal review uses the shared session host.
- Speech recognition and read-aloud are opt-in and can degrade to listen-only.
- Missing Official Anki native capability must be explicit; it must not silently reinterpret official data as legacy state.

## Final advice

When documentation and code disagree, current source and tests on the `Notwish` branch are authoritative. Use this wiki to find the right owner and invariants, then verify exact behavior in the cited files before editing.
