---
type: concept
title: Course Authoring CLI and GUI
description: How the Python course CLI, publishing tools, standalone preview service, and Rust desktop editor validate, edit, preview, AI-assist, finalize, and package Turna course content.
tags: [course-authoring, gui, cli, validation, publishing, ai]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-c1e4d65db970a9a4b5c11887
    resource: repo://.github/workflows/course_validation.yml
  - id: openwiki-source-f172d156308ecdc96705b231
    resource: repo://.github/workflows/gui_rs_ci.yml
  - id: openwiki-source-24cfba112292fa7f02066ec7
    resource: repo://tool/course_cli.py
  - id: openwiki-source-2e7de1b5ee0f9a74b47e1286
    resource: repo://tool/course_preview.py
  - id: openwiki-source-5874b58c467846ab8ab5681a
    resource: repo://tool/gui_rs/MIGRATION_PLAN.md
  - id: openwiki-source-86c69b1300c7d7c90c9568d7
    resource: repo://tool/course_preview_service/src/backend/course_preview/client.py
  - id: openwiki-source-e538ddece06c5adfbbd935a4
    resource: repo://tool/course_preview_service/deploy_course_preview.py
  - id: openwiki-source-b6986c21af05199661cf050e
    resource: repo://tool/publish_course.py
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Course Authoring CLI and GUI

Turna's authoring system is not just a collection of scripts. It is an authoring stack whose central rule is **one validation source**: the desktop editor, publishing workflow, AI workshop, and CLI must converge on the same course invariants instead of each inventing a weaker local check. The legacy PySide6 editor in `tool/gui` has been removed; the Rust desktop editor in `tool/gui_rs` is the sole graphical course editor.

## CLI responsibilities

`tool/course_cli.py` is the primary command-line contract. Its major commands include:

- `validate`: structural validation equivalent to the Dart course validator;
- `lint`: content-quality checks such as empty fields, missing audio, resource hygiene, and pedagogical warnings;
- `export-csv` / `import-csv`: vocabulary, expression, and grammar-resource interchange;
- `audio-manifest`: audio/media inventory support;
- `diff`: compare course content versions or trees.

The validator understands sections, units, lessons, sub-lessons, listening phases, dialogue scenes, guide pages, review policy, interactions, and resource references. Lint is deliberately separate from structural validation: invalid JSON shape blocks use, while lint findings may be warnings or strict-mode failures depending on workflow.

`tool/course_preview.py` supports local or published preview workflows, including publishing a section/course preview and retrieving feedback; its HTTP server and deploy package live in the standalone `tool/course_preview_service/` directory (preserving the remote `src.backend.course_preview` module path). `tool/course_quality_report.py` produces broader quality/pedagogy reports. `tool/publish_course.py` validates and lints before packaging a course release, uses a `.publish.lock`, builds release artifacts/feed metadata in a temporary directory, and refuses to commit a release when validation fails. URL validation is explicit, with cleartext HTTP allowed only when the caller opts into that development behavior.

## Rust desktop editor

`tool/gui_rs` is an egui/eframe native Rust desktop course editor and the graphical frontend to the authoring tools. Its workspace is split into `turna-course-core` (lossless JSON model/IO, undo/redo, native validation, health, grading, merge, presets, import/export), `turna-ai`, `turna-media`, `turna-git`, `turna-experience`, and the `turna-gui` shell.

The editor is a single-shell multi-view application:

- **Edit**: searchable/draggable Section → Unit → Lesson tree plus detail/edit/blueprint/JSON panels;
- **Workshop**: non-modal AI-assisted creation canvas for textbook extraction, grounded generation, local regeneration, review, and idempotent import;
- **Overview**: course-wide bird's-eye structure, validation counts, resource coverage, lesson-type distribution, empty-lesson markers, filtering/search, Markdown export, and course-health work items;
- **Resources**: vocabulary, expressions, and grammar-point tables with CSV import/export and dependency checks;
- **Copilot dock**: AI suggestions and pending apply actions;
- **Teacher mode**: structured review and interactive trial of lessons.

Activity-bar badges surface validation errors, incomplete workshop imports, and unread Copilot suggestions. Layout state persists in the workspace layout file.

## Save pipeline and rollback safety

Saving is a pipeline, not a direct file write. Ctrl+S, menu, command palette, and close flows share the same path. The save pipeline normalizes Soft Autopilot rules, writes through a same-volume staging directory with backups, and validates through the native `NativeCourseValidator`. If validation fails, on-disk files remain unchanged and in-memory edits are preserved with dirty state so the author can fix and resave rather than losing work.

Background saves report progress/result events back to the UI so long writes do not freeze the window. Formal media/delivery gates still run before publishing.

## AI workshop and Copilot architecture

The workshop is a four-stage non-modal canvas organized around project library plus materials/knowledge/draft/import work. Draft work is conversational, but import is explicit and idempotent. Textbook extraction can turn source material into editable resource candidates; grounded generation reuses existing course resources; local regeneration targets selected lessons or resources rather than rewriting the whole course blindly.

Backend AI code in `turna-ai` includes OpenAI-compatible client/config/preset handling, phased generation, validation loops, repair, cache, streaming, usage accounting, resource fixing, and quality checks. UI jobs run on background threads/runtime tasks. AI credentials are kept in memory or OS keyring/configuration files and must never be exposed in logs or documentation.

The Copilot/Experience subsystem in `turna-experience` is a planner/action pipeline. It routes intents, gathers scoped context, proposes actions, applies guarded patches/transactions, records timeline/metrics, and uses circuit breakers/deferred stores for unreliable operations. Suggestions cover validation errors, empty lessons, attachments, hygiene, listening, resources, textbook import, quality, and structure. AI output is not automatically trusted as course content; it passes through validation, user review, and explicit apply/import boundaries.

## Resource management and references

Resources are first-class authoring data. Vocabulary, expressions, and grammar points can be edited in tables, imported/exported as CSV, scanned for reference dependencies, and reused as grounding input. Course-health checks detect empty lessons, spiral/repetition problems, reading/listening issues, low-quality content, and resource conflicts. These scans are read-only until the user chooses a locate or execute action.

Media management distinguishes referenced, registered, missing, and human-review-pending media. Finalization requires current referenced media to exist, be registered, and complete human review. Ordinary save may retain candidate media, but final delivery cannot.

## Preview and feedback revision

Teacher preview is local and interactive. Web preview combines the Rust editor's local preview HTTP server/static export with the standalone Python preview service (`tool/course_preview_service`) for published private links: reviewers comment per question, and AI plus diff tooling can help revise content. Feedback-driven changes are not automatically imported into the course; the author explicitly reviews and applies them.

This separation prevents a public/private preview service from becoming course truth. The local repository remains authoritative.

## Finalize and publish workflow

Finalization combines:

1. save validation;
2. media existence/registration/human-review checks;
3. same-ID content diff;
4. report export.

The editor's “finalize/hand to app” path does not assign the external OTA release version. Release versioning belongs to the application update/package tooling. `publish_course.py` validates and lints before assembling release artifacts; `--strict` treats lint warnings as errors. A `.publish.lock` prevents concurrent publish operations in the same output directory.

## Workspace layering contract

The Rust workspace keeps domain logic headless and unit-testable in library crates (`turna-course-core`, `turna-ai`, `turna-media`, `turna-git`, `turna-experience`); `turna-gui` owns egui views, dialogs, docking, shortcuts, and background-job plumbing. Views return actions/intents instead of embedding validation or IO rules. The legacy Python GUI layering/ratchet guards were removed together with `tool/gui`.

## Testing and packaging

`cargo clippy --manifest-path tool/gui_rs/Cargo.toml --locked --workspace --all-targets -- -D warnings` and `cargo test --manifest-path tool/gui_rs/Cargo.toml --locked --workspace` are the Rust GUI gates (`make lint-gui-rs` / `make test-gui-rs`). `.github/workflows/gui_rs_ci.yml` runs format/clippy/tests, and `.github/workflows/gui_rs_release.yml` builds single-file native executables. Python authoring tools run through `tool/run_python_tests.py`; course validation CI runs course JSON validation/lint plus Python CLI tests when course assets or authoring tools change.

## Maintenance rules

1. Never duplicate validation rules in editor code; the Rust editor uses `NativeCourseValidator` with parity tests against `tool/course_cli.py`.
2. Keep domain crates headless; egui types belong in `turna-gui`.
3. Save through the atomic pipeline, not direct ad hoc writes.
4. Treat AI output as a draft until validation and explicit user apply/import succeed.
5. Do not log or expose AI credentials; use OS keyring/config boundaries.
6. Finalize only after media, diff, validation, and human-review gates pass; publishing is a separate versioned release operation.
