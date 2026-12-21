# Turna

Local-first Turkish language-learning app (Flutter), plus a Python course
authoring editor (`tool/gui`), a Rust desktop editor (`tool/gui_rs`), and a
native Anki bridge (`native/turna_anki_core`).

## Repository layout

| Path | What it is |
| --- | --- |
| `lib/`, `assets/` | Flutter app and bundled course content |
| `tool/` | Python authoring/publishing tools and course CLI |
| `tool/gui/` | PySide6 course editor |
| `tool/gui_rs/` | Rust GUI editor workspace |
| `native/turna_anki_core/` | Official Anki native bridge |
| `openwiki/` | Generated architecture/operations wiki (Zensical) |
| `schema/` | Database schema contracts (Anki import SQL) |
| `spec/openapi.yaml` | OpenAPI contract for local preview HTTP APIs |

## Fresh clone setup

Requirements: Flutter 3.44.5 (Dart >=3.2.3), Python 3.11+ (3.12 in CI),
Rust stable, Node 22 for docs/Markdown tools.

```bash
make setup
# or individually:
flutter pub get
python3 -m pip install -r requirements-tools.txt -r requirements-dev.txt
python3 -m pip install -e "tool/gui[dev,ocr]"
cargo fetch --manifest-path tool/gui_rs/Cargo.toml
pre-commit install
```

## Build

```bash
make gen                       # Dart codegen with the right SDK
make build-gui-rs              # Rust desktop editor
make build-release VERSION=0.9.1
make build-ohos                # signed OHOS debug hap (fork SDK)
make docs-build                # static OpenWiki site
```

## Test and quality gates

```bash
make analyze                   # flutter analyze
make format-check              # dart format --check
make lint-python               # ruff check (root tools + GUI)
make lint-gui                  # ruff check tool/gui
make lint-gui-rs               # clippy -D warnings
make typecheck-python          # mypy strict on new tooling scripts
make test                      # Flutter tests
make test-python               # root Python tests
make test-gui                  # Python GUI suite
make test-gui-rs               # Rust GUI workspace tests
make test-openwiki             # OpenWiki docs unit tests
make quality                   # repo-wide quality gates (wired into CI)
```

Targeted validation is preferred: run the single test file or package you
touched (`flutter test test/<file>`, `python3 -m pytest test/<file>`,
`cargo test --manifest-path tool/gui_rs/Cargo.toml -p <crate>`).

## Interactive QA

All local applications work without a remote account. There is no login gate
for the Flutter app, Python editor, Rust editor, or OpenWiki site. AI features
are optional and use an API key entered in Settings (kept in memory only) or
passed through environment/`--dart-define` at build time.

### Flutter app

```bash
flutter pub get
flutter run -d linux        # or: flutter run -d chrome / -d emulator-5554
```

Drive path: open the bundled Turkish course from the home screen, enter the
first lesson, answer a multiple-choice item, and verify XP/progress updates.
Widget tests are under `test/`.

### Python course editor (PySide6)

```bash
python3 -m pip install -e "tool/gui[dev,ocr]"
python3 -m tool.gui.src.main
```

Drive path: open course directory `assets/courses/nouveau-turkish/` via
「课程仓库 → 打开课程目录」, expand a lesson in the course tree, switch to
教师模式 (teacher mode), and answer a practice item. Headless CI runs with
`QT_QPA_PLATFORM=offscreen`; `tool/gui/README.md` documents the full UI.

### Rust desktop editor

Linux system packages: `pkg-config libdbus-1-dev libgtk-3-dev`.

```bash
cargo run --manifest-path tool/gui_rs/Cargo.toml -p turna-gui
```

Drive path: open a course directory, select a section/lesson, and exercise an
interaction or the local preview server. The preview API is documented in
`spec/openapi.yaml`.

### Course preview HTTP server (Python)

```bash
python3 tool/course_preview.py serve --root tool/var/course_preview --port 8765
curl http://127.0.0.1:8765/healthz
```

With a published course/section in the preview store, open
`http://127.0.0.1:8765/` and submit feedback on a lesson page. The server is
rate-limited and has no authentication; it is intended for local/debug use.

### OpenWiki site

```bash
python3 -m pip install -r requirements-docs.txt
make docs-serve             # http://127.0.0.1:8000
python3 -m unittest discover -s openwiki/tests -p "test_*.py"
```

Drive path: open the local site, follow the Quickstart link, and use search.
OpenWiki pages are generated content; change source/docs and let
`.github/workflows/openwiki-update.yml` refresh them.

## Secrets and configuration

Never commit secrets. Local secrets belong in environment variables or
`--dart-define` values; CI uses GitHub Actions `secrets.*`. The tracked
Firebase client config uses placeholders; supply real values through local
environment/build configuration, e.g.:

```bash
flutter run --dart-define=FIREBASE_API_KEY=<your-key>
```

See `.env.example` for documented variable names. See `CONTRIBUTING.md` for
conventions and `OPERATIONS.md` for where to observe deployments and CI.
