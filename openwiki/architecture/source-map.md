---
type: reference
title: Source Map
description: Directory-by-directory map of Turna's Flutter app, native engine, authoring tools, assets, platform shells, tests, generated code, and vendored trees.
tags: [source-map, repository, architecture, navigation]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-ed77bc20b48d193bace3dde6
    resource: repo://.gitmodules
  - id: openwiki-source-3a940e90373c9f4e2049d57d
    resource: repo://analysis_options.yaml
  - id: openwiki-source-c2285fe9fbba68070682bc2f
    resource: repo://android/app/build.gradle
  - id: openwiki-source-3a9afa2e806805f91db8d3d7
    resource: repo://assets/anki_reviewer/manifest.json
  - id: openwiki-source-3d5e35fc3b9caf3c76c9d841
    resource: repo://assets/anki_reviewer/mathjax/tex-svg-full.js
  - id: openwiki-source-38d47ea55a4b10f7a6066664
    resource: repo://assets/anki_reviewer/reviewer.html
  - id: openwiki-source-77a6fb6197bee876a09d2ad2
    resource: repo://assets/courses/manifest.json
  - id: openwiki-source-6b14ca291075d465e80dd578
    resource: repo://assets/courses/nouveau-turkish/index.json
  - id: openwiki-source-888cf1bcd197bdc5abfd77ab
    resource: repo://ios/Runner.xcodeproj/project.pbxproj
  - id: openwiki-source-604a1e05f4eabb069932348e
    resource: repo://lib/application/providers.dart
  - id: openwiki-source-f2f4685b4e0f3d55fddcbce3
    resource: repo://lib/courses/language_manifest.dart
  - id: openwiki-source-d1d82248fd190cf516d65121
    resource: repo://lib/main.dart
  - id: openwiki-source-9fb579427973db902c5b78f5
    resource: repo://lib/views/app.dart
  - id: openwiki-source-012f2c78e3b1446dfc35803f
    resource: repo://Makefile
  - id: openwiki-source-3d30f5f74a3ae5ec8f2a9407
    resource: repo://native/turna_anki_core/Cargo.toml
  - id: openwiki-source-36ce3e9fbee18332c200d72b
    resource: repo://native/turna_anki_core/README.md
  - id: openwiki-source-c5d582a656d59f91d72a01b6
    resource: repo://ohos/build-profile.json5
  - id: openwiki-source-429b743e157b356f0cca4982
    resource: repo://pubspec.yaml
  - id: openwiki-source-2faa33ae869e40648b8d25f6
    resource: repo://test/application/anki_official/anki_import_execution_plan_test.dart
  - id: openwiki-source-82b138137d171c1929c38a09
    resource: repo://test/courses/seeder_round_trip_test.dart
  - id: openwiki-source-c9192388b1872f6fc5925bc2
    resource: repo://test/service/startup_fast_boot_test.dart
  - id: openwiki-source-a1726a2ae20d4a921428d596
    resource: repo://third_party/flutter/flutter_secure_storage/README.md
  - id: openwiki-source-24cfba112292fa7f02066ec7
    resource: repo://tool/course_cli.py
  - id: openwiki-source-5874b58c467846ab8ab5681a
    resource: repo://tool/course_preview_service/deploy_course_preview.py
  - id: openwiki-source-136ff26741db47701a2ad62e
    resource: repo://tool/run_codegen.py
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Source Map

This page is optimized for lookup. It tells you where a kind of code belongs, which trees are generated or vendored, and which directories should not be treated as ordinary first-party source.

Tracked-size landmarks in the current tree: `lib` about 693 files, `test` about 509, `assets` 156, `ohos` 419, `third_party` 552, `android` 74, `ios` 51, and `native/turna_anki_core` 61 first-party files plus a very large upstream Anki submodule. `tool/` holds authoring scripts, the standalone course preview service, and the Rust GUI workspace (`tool/gui_rs`).

## Root files

| Path | Role |
| --- | --- |
| `Makefile` | Human entry points for codegen, analysis, tests, release builds, OHOS orchestration, and GUI checks. |
| `pubspec.yaml` / `pubspec.lock` | Flutter dependencies, assets, dependency overrides, and pinned resolution. The overrides are load-bearing for OHOS/forked plug-ins. |
| `analysis_options.yaml` | Dart analyzer/lint configuration. |
| `build.yaml` / `dart_test.yaml` | build_runner and test configuration. |
| `AGENTS.md` | Minimal agent rules and the managed OpenWiki block. |
| `README.md` | Intentionally minimal project readme; deep operational knowledge lives in code comments, tests, native docs, and this wiki. |
| `LICENSE` / `CHANGELOG.md` | Project license and historical product changelog. |
| `.gitmodules` | Declares the upstream Anki submodule. |
| `.github/workflows/` | CI/release/course-validation/official-Anki/OHOS/OpenWiki workflows. |

`build/`, `dist/`, `logs/`, `.dart_tool/`, IDE directories, and generated OpenHarmony/build outputs are local artifacts, not source of truth.

## `lib/` — Flutter application

| Directory | Responsibility |
| --- | --- |
| `lib/main.dart` | Process entry, local-only global error handlers, startup invocation. |
| `lib/views/` | Flutter UI. Large subareas include home/courses/lesson/review/dictionary/settings/AI/Anki/profile. Widgets should forward intents to controllers/providers rather than owning subsystem writes. |
| `lib/application/` | Application state machines, providers, coordinators, use-case orchestration, feature flags, import/review/AI/backup/gamification logic. |
| `lib/domain/` | Course, review, AI, repository-interface, and shared value types. Freezed/JSON models live here where they are domain contracts. |
| `lib/data/` | Drift database, DAOs, repositories, seeding, migration backup, and persistence adapters. |
| `lib/courses/` | Course manifests, content source, loader/cache, validation/parsing, bundled media paths, language support. |
| `lib/service/` | Startup/DI glue, backup transport, credentials, audio/speech backends, migration import, platform services. |
| `lib/core/` | Cross-cutting utilities: logging/redaction, FSRS/SM-2, endpoint policy, health/performance primitives. |
| `lib/routing/` | AutoRoute root, generated router import, guards. |
| `lib/di/` | Injectable configuration and manual service-module support. |
| `lib/l10n/` / `lib/gen/` | Localization input/generated output boundary; generated files should not be hand-edited. |
| `lib/utils/` | Small shared utilities such as validated file picking. |

### Important `lib/application` subtrees

- `ai/`: engine choke point, prompts/guardrails, tutor/hint/diagnosis, practice generation, textbook import.
- `anki_import/`: wizard state machine and recognition/adaptation pipeline.
- `anki_official/`: engine ownership, staging/import, projection, rendering/review, lifecycle/storage/v2 views.
- `study_session/`: shared session controller, settlement, analytics, ledger adapters.
- `review/`, `review_dashboard/`: due/review coordination and statistics surfaces.
- `backup/`, `restore/`, `maintenance/`, `diagnostics/`: data-safety and operational subsystems.
- `course_pack/`, `migration/`, `settings/`, `achievements/`: scoped application features.

## `assets/`

`assets/courses/` contains bundled course content. The active shipped tree centers on `assets/courses/nouveau-turkish`; retired languages may exist only as fixtures or removed content. Adding a language requires an asset tree plus manifest registration, not just loose JSON files.

`assets/anki_reviewer/` contains the local reviewer HTML/CSS/JS shell and vendored MathJax payload used to render official Anki cards. Treat it as a controlled runtime shell, not arbitrary web content.

Other assets include images, icons, fonts/sound resources, and course media. Media referenced by course JSON must exist in the declared asset tree or imported-pack media layout.

## `test/`

`test/` mirrors the app architecture rather than being one flat test folder. Important areas:

- `test/application/`: provider, coordinator, AI, Anki, backup, gamification, review tests;
- `test/data/` and `test/courses/`: database, migration, seeder, parser/validator tests;
- `test/service/`: startup, backup, audio/speech, platform service tests;
- `test/views/`: widget and page tests;
- `test/fixtures/`: controlled course and Anki fixtures;
- `test/BASELINE.md` and related receipts where present: historical manual/E2E evidence, not a substitute for automated tests.

Tests often encode architecture invariants. When changing ownership or routing behavior, look for guard tests before assuming no coverage exists.

## `tool/`

`tool/` contains first-party development and authoring automation.

| Path | Role |
| --- | --- |
| `tool/run_codegen.py` | Correct-SDK build_runner/codegen orchestration. Prefer `make gen`. |
| `tool/course_cli.py` | Course validation/lint/preview CLI. |
| `tool/course_pedagogy.py`, `course_quality_report.py` | Pedagogy/content-quality rules and reports. |
| `tool/course_preview.py`, `publish_course.py` | Authoring preview and publishing helpers. |
| `tool/course_preview_service/` | Standalone Python course preview service and SSH/VPS deploy package (`src.backend.course_preview` module path). |
| `tool/build_release.py`, `build_ohos.py`, `ohos_ci_prepare.py` | Release and OHOS build orchestration. |
| `tool/run_python_tests.py` | Python-side test runner. |
| `tool/gui_rs/` | Rust desktop course editor workspace (`turna-gui` shell plus core/AI/media/git/experience crates), with its own tests and CI. |
| `tool/official_anki_spike/` | Fixture generation and native bridge spike/test utilities. |
| `tool/live/`, `tool/mappings/`, `tool/workbuddy/` | Specialized development/support tooling; inspect before reuse rather than assuming app runtime use. |

Python tools are production-relevant authoring infrastructure, not throwaway scripts. The legacy PySide6 editor (`tool/gui/`) has been removed; the Rust desktop editor is the graphical authoring frontend.

## `native/turna_anki_core/`

First-party bridge-owned content includes `bridge/`, `contract/`, `patches/`, `build-android/`, `build-ios/`, `build-ohos/`, `licenses/`, `probe-ohos/`, and small tools. These define the Turna C ABI, operation contract, platform packaging, licensing notices, and upstream patch discipline.

`native/turna_anki_core/anki/` is a large upstream Anki Git submodule pinned to an explicit commit and patched locally. Do not treat it as first-party Turna code, do not update it to `origin/main`, and do not make casual edits there. Changes belong in reviewed patches or upstream-pin updates.

## Platform shells

| Path | Role |
| --- | --- |
| `android/` | Flutter Android host, Gradle configuration, manifests, native library packaging hooks. |
| `ios/` | Flutter iOS host, Xcode project, reviewer native pieces, framework linkage. `TurnaAnki.xcframework` is generated and intentionally not committed. |
| `ohos/` | OpenHarmony/HarmonyOS host application, entry ability, ArkTS/native integration, hvigor configuration, signing/local build support, bundled native libraries. |
| `third_party/` | Vendored or forked dependencies required by the OHOS/Flutter compatibility strategy. These are load-bearing dependency overrides, not optional reference copies. |

## Other notable trees

- `research/`: large PDFs/product pedagogy background; useful context but not code evidence for runtime behavior.
- `.agents/`, `.claude/`, `.opencode/`, `.zcode/`, `.mimosa/`: agent/tool configuration or caches. Do not treat them as app architecture.
- `openwiki/`: generated wiki output and OpenWiki run state. Do not manually edit `.claims` sidecars or run metadata.
- `skills-lock.json`: external skill/tooling lock metadata, not application runtime configuration.

## Generated or vendored areas

Generated files include `*.g.dart`, `*.freezed.dart`, generated router/localization/injectable output, build artifacts, the iOS xcframework, and many OHOS build products. Edit source templates/models and regenerate through the documented commands.

Vendored/large external trees include upstream Anki, MathJax inside `assets/anki_reviewer`, forked dependencies in `third_party`, and dependency overrides referenced by `pubspec.yaml`. Their update process is different from first-party refactors and should be deliberate.

## Quick routing heuristic

- Changing course JSON shape? Start in `lib/domain/course`, `lib/courses`, `assets/courses`, `tool/course_cli.py`, and validator tests.
- Changing lesson behavior? Start in `lib/views/lesson`, `lib/application/lesson_*`, domain interaction models, and lesson tests.
- Changing review scheduling? Decide first whether it is Turna SRS (`lib/core`, `lib/application/srs*`) or Official Anki (`lib/application/anki_official`, `native/turna_anki_core`).
- Changing AI networking? Start in `lib/application/ai/engine`; changing AI meaning/prompts belongs in the feature provider.
- Changing startup blank screen, seeding, or first-frame behavior? Start in `lib/main.dart`, `lib/service/app_startup.dart`, `lib/service/locator.dart`, routing guard, and startup tests.
- Changing OHOS behavior? Inspect both Dart capability gates and `ohos/`/fork overrides; do not assume Android plugin behavior carries over.
