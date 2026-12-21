# Turna — Agent Guide

Setup: `flutter pub get`; `python3 -m pip install -r requirements-tools.txt -r requirements-dev.txt`; `python3 -m pip install -e "tool/gui[dev,ocr]"`; `cargo fetch --manifest-path tool/gui_rs/Cargo.toml`; `pre-commit install`.

Validate (targeted):

- Lint/format/types: `make format-check`, `make lint-python`, `make lint-gui`, `make lint-gui-rs`, `make typecheck-python`, `make analyze`.
- Tests: `make test-openwiki`, `make test-python`, `make test-gui`, `make test-gui-rs`; single test: `flutter test test/<file>`.
- Gates: `make quality`.

Build: `make gen`, `make build-gui-rs`, `make build-release VERSION=X.Y.Z`, `make build-ohos`.

Conventions: IDs immutable; no Qt in `tool/gui/src/backend`; Dart strict-casts + format; Python ruff naming; Rust clippy `-D warnings`; never commit secrets—use env or `--dart-define`.

QA: [README](README.md). OpenWiki `openwiki/` is generated: use retrieval or `openwiki/quickstart.md`, do not hand-edit.
