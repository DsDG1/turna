# Contributing to Turna

## Development workflow

1. Install dependencies with `make setup` and hooks with `pre-commit install`.
2. Make focused changes and run the narrowest validation that covers them.
3. Run `make quality` before opening a PR when the change crosses modules.
4. Open a PR using the repository template and include the commands you ran.

## Coding conventions

- **Dart/Flutter**: `dart format` (line length 80), `flutter analyze` with
  `strict-casts: true`; files `snake_case.dart`, types `UpperCamelCase`, members
  `lowerCamelCase`. Register user-visible strings through the localization
  layer, and keep generated Drift/Freezed/AutoRoute files in sync via
  `make gen`.
- **Python**: ruff rules `E,W,F,I,UP,B,C4,SIM,C90,RUF` (plus `N` naming rules
  for root tools); `snake_case` functions/variables, `PascalCase` classes and
  exception classes. Format root tools with `ruff format`. `tool/gui/src/backend`
  must stay Qt-free; architecture checks enforce layering in `tool/gui/tool/`.
- **Rust**: `cargo fmt --check` and `cargo clippy -- -D warnings` in both Rust
  workspaces; `snake_case` functions/modules, `UpperCamelCase` types.
- **Tests**: Python `test_*.py` / `*_test.py` using `unittest`/`pytest`; Dart
  `*_test.dart`; Rust tests in crate `tests/`/`#[cfg(test)]` with tempdirs.
  Keep tests isolated (no shared mutable state or real network).
- **JSON/course model**: IDs are immutable once published; update fixtures and
  validation together.
- **Docs**: OpenWiki pages under `openwiki/` are generated. Update source or
  documentation inputs and let the OpenWiki workflow regenerate them; do not
  hand-edit generated pages.

## Dependencies and supply chain

- All project dependencies are pinned (`pubspec.lock`, `Cargo.lock`,
  `tool/gui/requirements.lock`, `requirements-tools.txt`,
  `requirements-docs.txt`).
- **Minimum release age**: dependency updates must wait at least 14 days after
  a release before being adopted (security advisories may be fast-tracked after
  review). Dependabot enforces this through `cooldown` rules in
  `.github/dependabot.yml`; do not bypass them.
- Run `make version-drift` and `make unused-deps` when touching dependency
  manifests.
- `make bundle-size` enforces size budgets in `.bundle-budgets.json`.

## Secrets

- Never commit API keys, tokens, keystores, or passwords. Use environment
  variables, `--dart-define`, OS keyring, or GitHub Actions `secrets.*`.
- `android/app/google-services.json` and `lib/firebase_options.dart` carry
  non-secret project identifiers only; supply the Firebase API key via local
  configuration/CI secret instead of hardcoding it.
- Log and error output must pass through the existing redaction helpers in each
  runtime (`_redact_secrets`, telemetry scrubbing, `OperationLog`).

## Pull requests

- Keep changes focused; include tests and docs/schema updates with code.
- Confirm `make quality` and relevant app test targets pass, or explain why a
  check was not run.
- Use the issue label taxonomy in `.github/labels.json` (`priority/*`,
  `type/*`, `area/*`).
