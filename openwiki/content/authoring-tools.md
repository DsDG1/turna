---
type: concept
title: Course Authoring CLI and GUI
description: How the Python course CLI, publishing tools, and PySide6 course editor validate, edit, preview, AI-assist, finalize, and package Turna course content.
tags: [course-authoring, gui, cli, validation, publishing, ai]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-c1e4d65db970a9a4b5c11887
    resource: repo://.github/workflows/course_validation.yml
  - id: openwiki-source-f172d156308ecdc96705b231
    resource: repo://.github/workflows/gui_release.yml
  - id: openwiki-source-24cfba112292fa7f02066ec7
    resource: repo://tool/course_cli.py
  - id: openwiki-source-2e7de1b5ee0f9a74b47e1286
    resource: repo://tool/course_preview.py
  - id: openwiki-source-5874b58c467846ab8ab5681a
    resource: repo://tool/gui/README.md
  - id: openwiki-source-4e2203d9ff9878d2a62a34d5
    resource: repo://tool/gui/run_gui_tests.py
  - id: openwiki-source-5283ff72c2517f9c5291ef2b
    resource: repo://tool/gui/src/application/credential_store.py
  - id: openwiki-source-035a363b4c9ed0a410f282c1
    resource: repo://tool/gui/src/application/main_window_shell.py
  - id: openwiki-source-cb74a9cb29618d4c43190519
    resource: repo://tool/gui/src/application/save_pipeline.py
  - id: openwiki-source-284ee92ba61e68e7ba3b2d32
    resource: repo://tool/gui/src/application/workshop_controller.py
  - id: openwiki-source-1ef14e08e2c3c6272fb310a9
    resource: repo://tool/gui/src/backend/ai/config.py
  - id: openwiki-source-85fdd2c4d148b1e48706a903
    resource: repo://tool/gui/src/backend/ai/course_generate.py
  - id: openwiki-source-c817e9e5ef096a335ca1d7ef
    resource: repo://tool/gui/src/backend/course_io.py
  - id: openwiki-source-86c69b1300c7d7c90c9568d7
    resource: repo://tool/gui/src/backend/course_preview/client.py
  - id: openwiki-source-e538ddece06c5adfbbd935a4
    resource: repo://tool/gui/tool/check_ai_boundaries.py
  - id: openwiki-source-b6986c21af05199661cf050e
    resource: repo://tool/publish_course.py
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Course Authoring CLI and GUI

Turna's authoring system is not just a collection of scripts. It is a Python authoring stack whose central rule is **one validation source**: the GUI, publishing workflow, AI workshop, and CLI must converge on the same course invariants instead of each inventing a weaker local check.

## CLI responsibilities

`tool/course_cli.py` is the primary command-line contract. Its major commands include:

- `validate`: structural validation equivalent to the Dart course validator;
- `lint`: content-quality checks such as empty fields, missing audio, resource hygiene, and pedagogical warnings;
- `export-csv` / `import-csv`: vocabulary, expression, and grammar-resource interchange;
- `audio-manifest`: audio/media inventory support;
- `diff`: compare course content versions or trees.

The validator understands sections, units, lessons, sub-lessons, listening phases, dialogue scenes, guide pages, review policy, interactions, and resource references. Lint is deliberately separate from structural validation: invalid JSON shape blocks use, while lint findings may be warnings or strict-mode failures depending on workflow.

`tool/course_preview.py` supports local or published preview workflows, including publishing a section/course preview and retrieving feedback. `tool/course_quality_report.py` produces broader quality/pedagogy reports. `tool/publish_course.py` validates and lints before packaging a course release, uses a `.publish.lock`, builds release artifacts/feed metadata in a temporary directory, and refuses to commit a release when validation fails. URL validation is explicit, with cleartext HTTP allowed only when the caller opts into that development behavior.

## GUI product shape

`tool/gui` is a PySide6 local course editor and the graphical frontend to the CLI. It requires Python 3.11+ and PySide6/PyPDF2/python-docx for full use. The backend core is intentionally testable without PySide6, which matters in restricted development sandboxes.

The editor is a single-shell multi-view application:

- **Edit**: searchable/draggable Section → Unit → Lesson tree plus detail/edit/preview/JSON panels;
- **Workshop**: non-modal AI-assisted creation canvas for textbook extraction, grounded generation, local regeneration, review, and idempotent import;
- **Overview**: course-wide bird's-eye structure, validation counts, resource coverage, lesson-type distribution, empty-lesson markers, filtering/search, Markdown export, and course-health work items;
- **Resources**: vocabulary, expressions, and grammar-point tables with CSV import/export and dependency checks;
- **Copilot dock**: AI suggestions and pending apply actions;
- **Teacher mode**: structured review and interactive trial of lessons.

Activity-bar badges surface validation errors, incomplete workshop imports, and unread Copilot suggestions. Layout state persists through QSettings.

## Save pipeline and rollback

Saving is a pipeline, not a direct file write. Ctrl+S, menu, command palette, and close flows share the same path. The save pipeline normalizes Soft Autopilot rules, writes course files, then runs `course_cli validate` and `lint`. If validation fails, the editor restores the prior in-memory and on-disk state rather than leaving a broken course half-saved.

This rollback property is a core reason GUI editing is safer than manual JSON editing. Long saves are designed so the window remains movable; UI responsiveness is not a license to weaken validation.

## AI workshop and Copilot architecture

The workshop is a four-stage non-modal canvas organized around project library plus materials/knowledge/draft/import work. Draft work is conversational, but import is explicit and idempotent. Textbook extraction can turn source material into editable resource candidates; grounded generation reuses existing course resources; local regeneration targets selected lessons or resources rather than rewriting the whole course blindly.

Backend AI code includes OpenAI-compatible client/config/preset handling, phased generation, validation loops, repair, cache, streaming, usage accounting, resource fixing, and quality checks. Application controllers turn those backend operations into non-blocking UI jobs. The credential store is an architectural boundary for secrets: documentation and logs must never expose keys.

The Copilot/Experience subsystem is a planner/action pipeline. It routes intents, gathers scoped context, proposes actions, applies guarded patches/transactions, records timeline/metrics, and uses circuit breakers/deferred stores for unreliable operations. Suggestions cover validation errors, empty lessons, attachments, hygiene, listening, resources, textbook import, quality, and structure. AI output is not automatically trusted as course content; it passes through validation, user review, and explicit apply/import boundaries.

## Resource management and references

Resources are first-class authoring data. Vocabulary, expressions, and grammar points can be edited in tables, imported/exported as CSV, scanned for reference dependencies, and reused as grounding input. Course-health checks detect empty lessons, spiral/repetition problems, reading/listening issues, low-quality content, and resource conflicts. These scans are read-only until the user chooses a locate or execute action.

Media management distinguishes referenced, registered, missing, and human-review-pending media. Finalization requires current referenced media to exist, be registered, and complete human review. Ordinary save may retain candidate media, but final delivery cannot.

## Preview and feedback revision

Teacher preview is local and interactive. Web preview is a separate rough-review workflow: drafts can be published as private question links through the preview service, reviewers comment per question, and local AI plus diff tooling can help revise content. Feedback-driven changes are not automatically imported into the course; the author explicitly reviews and applies them.

This separation prevents a public/private preview service from becoming course truth. The local repository remains authoritative.

## Finalize and publish workflow

Finalization combines:

1. save validation;
2. media existence/registration/human-review checks;
3. same-ID content diff;
4. report export.

The GUI's “finalize/hand to app” path does not assign the external OTA release version. Release versioning belongs to the application update/package tooling. `publish_course.py` validates and lints before assembling release artifacts; `--strict` treats lint warnings as errors. A `.publish.lock` prevents concurrent publish operations in the same output directory.

## Backend/UI layering contract

The GUI is split into application controllers/services and backend domain logic. Backend modules are headless and unit-testable: course IO/adapters, validation use, AI pipeline, textbook extraction, media, health, import strategy, exchange/delivery, preview, release, and experience policies. Application modules own Qt lifecycle, controllers, workers, docks, selection, shells, save host, and UI guards.

`tool/gui/tool/check_ai_boundaries.py` and related guards exist because AI and experience logic easily leak across layers if unchecked. Treat backend layering violations as architecture failures, not style preferences.

## Testing and packaging

`tool/gui/run_gui_tests.py` is the GUI test entry. Tests cover headless backend behavior, validation/save pipeline, AI parsing/repair, import strategy, media/resource rules, and selected Qt/controller behavior. Course validation CI runs course JSON validation/lint plus Python CLI tests when course assets or authoring tools change. GUI release workflow packages the editor separately from app release.

PySide6 is a UI dependency, not a backend-test requirement. When sandbox installation fails with Windows permission errors, run GUI/packaging in a normal system terminal while keeping backend unit tests headless.

## Maintenance rules

1. Never duplicate validation rules in GUI code; call or mirror the shared CLI validator contract deliberately.
2. Keep backend modules headless; Qt types belong in application/UI layers.
3. Save through the rollback pipeline, not direct ad hoc writes.
4. Treat AI output as a draft until validation and explicit user apply/import succeed.
5. Do not log or expose AI credentials; use the credential-store boundary.
6. Finalize only after media, diff, validation, and human-review gates pass; publishing is a separate versioned release operation.
