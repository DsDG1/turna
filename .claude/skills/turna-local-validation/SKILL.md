---
name: turna-local-validation
description: Run targeted validation and quality gates for the Turna repository (Flutter, Python GUI/tools, Rust GUI, OpenWiki) without triggering full CI.
---

# Turna Local Validation

Use this skill when changing code in the Turna repository and you need to pick
the cheapest validation that proves the change.

## Steps

1. Identify the touched modules from `git diff --name-only`.
2. Run the narrowest command(s):
   - Dart/Flutter: `flutter analyze`, `dart format --output=none --set-exit-if-changed lib test`, `flutter test test/<file>`.
   - Root Python tools: `python3 -m ruff check tool/*.py`, `python3 -m ruff format --check tool/*.py`, `python3 -m mypy tool/check_*.py`, `python3 -m pytest test/<file>`.
   - Python GUI: `python3 -m ruff check tool/gui`, `make guard-gui`, `python3 tool/gui/run_gui_tests.py affected -j 4` (set `QT_QPA_PLATFORM=offscreen` when headless).
   - Rust GUI: `cargo fmt --manifest-path tool/gui_rs/Cargo.toml --all -- --check`, `cargo clippy --manifest-path tool/gui_rs/Cargo.toml --locked --workspace --all-targets -- -D warnings`, `cargo test --manifest-path tool/gui_rs/Cargo.toml --locked --workspace`.
   - OpenWiki: `python3 -m unittest discover -s openwiki/tests -p "test_*.py"` and `python3 -m zensical build --strict` when zensical is installed.
3. Run repo-wide gates before a broad PR: `python3 tool/check_agents_md.py`, `python3 tool/check_version_drift.py`, `python3 tool/check_n_plus_one.py`, `python3 tool/check_bundle_sizes.py`, `make quality`.
4. Report the exact commands and exit status. Do not claim a check passed unless it ran.
