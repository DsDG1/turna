---
type: how-to
title: Build, Test, and Release Operations
description: Developer validation and release workflow for Flutter, Python authoring tools, course content, official Anki native artifacts, Android distribution, and OHOS builds.
tags: [build, test, release, ci, codegen, ohos]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-c1e4d65db970a9a4b5c11887
    resource: repo://.github/workflows/course_validation.yml
  - id: openwiki-source-8b1817e5c20bffb7959ae304
    resource: repo://.github/workflows/firebase_app_distribution.yml
  - id: openwiki-source-ab959a8307f8316db3545315
    resource: repo://.github/workflows/flutter_ci.yml
  - id: openwiki-source-f172d156308ecdc96705b231
    resource: repo://.github/workflows/gui_rs_ci.yml
  - id: openwiki-source-b2ef71a90aaa902781908dca
    resource: repo://.github/workflows/official_anki.yml
  - id: openwiki-source-adc49897063a7fd250ad864f
    resource: repo://.github/workflows/ohos_ci.yml
  - id: openwiki-source-ea70eb6c045047448e446296
    resource: repo://.gitignore
  - id: openwiki-source-3a940e90373c9f4e2049d57d
    resource: repo://analysis_options.yaml
  - id: openwiki-source-9c7ec8baddd83015615bef1c
    resource: repo://dart_test.yaml
  - id: openwiki-source-012f2c78e3b1446dfc35803f
    resource: repo://Makefile
  - id: openwiki-source-36ce3e9fbee18332c200d72b
    resource: repo://native/turna_anki_core/README.md
  - id: openwiki-source-fe35933d2b83065b1dc24700
    resource: repo://tool/build_ohos.py
  - id: openwiki-source-193e84784f023672d247ed30
    resource: repo://tool/build_release.py
  - id: openwiki-source-24cfba112292fa7f02066ec7
    resource: repo://tool/course_cli.py
  - id: openwiki-source-4e2203d9ff9878d2a62a34d5
    resource: repo://.github/workflows/gui_rs_release.yml
  - id: openwiki-source-e538ddece06c5adfbbd935a4
    resource: repo://tool/gui_rs/MIGRATION_PLAN.md
  - id: openwiki-source-136ff26741db47701a2ad62e
    resource: repo://tool/run_codegen.py
  - id: openwiki-source-9902c5bf1a2ae89318bce409
    resource: repo://tool/run_python_tests.py
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Build, Test, and Release Operations

Turna has several independent gates. Do not treat “run everything” as the default workflow: targeted validation is preferred unless a release or cross-cutting change requires broader coverage. The Makefile is the human entry point because it selects correct SDKs and delegates to owned scripts.

## Codegen and static checks

Use `make gen` / `tool/run_codegen.py` for build_runner work. The script selects the correct Flutter/Dart SDK instead of depending on whichever `flutter` happens to be first on PATH. Generated files include Freezed/JSON models, injectable configuration, auto-route output, and localization artifacts. Edit source models/templates, then regenerate; do not hand-edit generated output.

`flutter analyze` uses `analysis_options.yaml`. Formatting is normal Dart formatting, but generated files and vendored trees should not be reformatted casually. `dart_test.yaml` owns test configuration.

## Flutter tests

`flutter test` is the broad app suite, but targeted tests are preferred while iterating:

- startup/seed changes: `test/service/startup_fast_boot_test.dart`, seeder/migration tests;
- course model/loading: `test/courses/`;
- review/session behavior: `test/application/review/`, `test/application/study_session/`;
- Official Anki ownership/import/render: `test/application/anki_official/`;
- backup/restore: service and data tests around remote backup;
- UI behavior: focused widget tests under `test/views/`.

Tests often encode architectural invariants. A failing guard test usually means the ownership boundary changed intentionally or accidentally; do not weaken it merely to make a refactor compile.

## Python CLI tests and Rust GUI

`tool/run_python_tests.py` runs Python-side tests under `test/`. Course CLI changes should be validated with focused pytest tests plus `course_cli validate`/`lint` against the relevant course fixture or bundled tree.

The Rust desktop editor workspace (`tool/gui_rs`) has its own gates: `cargo fmt --all -- --check`, `make lint-gui-rs`, and `make test-gui-rs`. The legacy Python GUI editor (`tool/gui`) has been removed; the standalone course preview service lives in `tool/course_preview_service/`.

## Course validation gate

`.github/workflows/course_validation.yml` owns course-content validation in CI. It runs structural validation/lint and Python CLI tests when course assets or authoring tools change. Structural failures mean content is unsafe to load; lint failures mean quality/release policy violations. Publishing strict mode can elevate lint warnings into release blockers.

## Flutter CI and Android/Firebase release

`.github/workflows/flutter_ci.yml` owns ordinary Flutter analysis/test/build gates. `.github/workflows/firebase_app_distribution.yml` owns Android release packaging/distribution. `tool/build_release.py` coordinates release builds and version invariants; do not manually copy artifacts around when the script owns naming, versioning, and output layout.

Release-version invariants matter because Android/iOS/OHOS artifacts, course OTA packages, and crash diagnostics need consistent identity. A local experiment should not silently bump version codes or overwrite distribution artifacts.

## Official Anki native CI

`.github/workflows/official_anki.yml` owns native-engine contract/build validation. The native build is not a normal cargo build of upstream Anki: it uses `native/turna_anki_core` scripts, a pinned upstream submodule, exact patch series, contract fixtures, and platform packaging. Treat contract operation/status changes as cross-language breaking changes requiring Rust, Dart, tests, and documentation updates together.

## OHOS build and CI

`.github/workflows/ohos_ci.yml` and `tool/build_ohos.py` own OpenHarmony/HarmonyOS builds. Use `make build-ohos` rather than ad hoc hvigor/flutter commands. The build depends on forked/dependency-overridden Flutter and plug-ins, generated or bundled native libraries, signing configuration, hvigor project state, and OHOS-specific packaging.

`tool/ohos_ci_prepare.py` prepares CI-local dependency or SDK state. Do not commit real signing secrets or device-specific local files. The OHOS build sequence is deliberately centralized because ordering and fork selection are part of correctness.

## Rust GUI CI and release

`.github/workflows/gui_rs_ci.yml` owns Rust GUI format/clippy/test gates (Linux and Windows) plus a release smoke build; `.github/workflows/gui_rs_release.yml` builds single-file native executables for Windows, Linux, and macOS on `gui-rs-v*` tags and publishes checksums. They are separate from mobile app release; do not treat a successful mobile Flutter build as evidence the editor binary is valid.

## Artifact ownership

Build artifacts belong in `build/`, `dist/`, platform build outputs, or release-script-defined locations. They are not source truth. Generated iOS `TurnaAnki.xcframework`, OHOS hvigor outputs, native platform libraries, app packages, and course release archives should be reproducible from their owning scripts and not hand-edited.

## Choosing validation

| Change type | Minimum useful validation |
| --- | --- |
| Course JSON/content | targeted `course_cli validate`/`lint`, affected course tests |
| Course parser/seeder/loader | focused `test/courses` and migration/seeder tests |
| Lesson/review behavior | focused application/session tests plus widget test if UI state changed |
| Official Anki contract | native contract fixtures/tests plus Dart bridge tests |
| Backup/restore | focused backup staging/manifest/restore tests |
| Startup/boot | startup fast-boot and database migration tests |
| Rust GUI workspace | `make lint-gui-rs test-gui-rs` (`cargo fmt/clippy/test`) |
| Release process | owning release workflow/script, not ad hoc artifact copies |

## Operational rules

1. Prefer targeted validation first; broaden before release or when cross-cutting architecture changes.
2. Use `make gen` and `make build-ohos` because SDK/toolchain selection is part of correctness.
3. Never commit secrets, signing material, or generated artifacts that scripts are expected to produce.
4. Update tests and contract fixtures in the same change as protocol/schema behavior.
5. Respect workflow ownership: course validation, Flutter CI, Rust GUI CI/release, Android distribution, OHOS CI, and official Anki CI are separate gates.
