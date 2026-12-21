---
name: turna-local-qa
description: Bring up a Turna application locally and drive an end-to-end interactive QA path (Flutter app, Python editor, Rust editor, or OpenWiki preview).
---

# Turna Local QA

Use this skill to exercise a user-visible flow locally instead of relying only
on unit tests.

## Paths

### Flutter app
1. `flutter pub get`
2. `flutter run -d linux` (or `-d chrome` / an Android emulator).
3. Open the bundled Turkish course, start the first lesson, answer a
   multiple-choice item, and confirm progress/XP updates. No login is required.

### Python course editor
1. `python3 -m pip install -e "tool/gui[dev,ocr]"`
2. `python3 -m tool.gui.src.main` (headless: `QT_QPA_PLATFORM=offscreen`).
3. Open `assets/courses/nouveau-turkish/`, select a lesson, open 教师模式, and
   answer an item. AI features are optional; leave the API key empty for
   offline QA.

### Rust desktop editor
1. `cargo run --manifest-path tool/gui_rs/Cargo.toml -p turna-gui`.
2. Open a course directory, select a section/lesson, and exercise an
   interaction or start the local preview server.

### OpenWiki site
1. `python3 -m pip install -r requirements-docs.txt`
2. `make docs-serve`
3. Open the served URL, follow Quickstart, and use search.

## Course preview HTTP API
1. `python3 tool/course_preview.py serve --port 8765`
2. Verify `curl http://127.0.0.1:8765/healthz` returns `{"ok": true}` and the
   response carries `X-Request-ID`.
3. Open the catalog, click a published preview, and submit feedback.

Capture the URL, commands, and observed result as evidence.
