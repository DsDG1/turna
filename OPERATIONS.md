# Operations and deployment observability

This page is the entry point for checking deployment and CI impact.

## Where to look

| Surface | Where to observe |
| --- | --- |
| CI quality and tests | GitHub Actions: `Flutter CI`, `Turna GUI (Rust) CI`, `OpenWiki Site`, `Official Anki`, `OHOS CI` |
| Test timing and coverage | Workflow artifacts: `test-timing-*.json`, `lcov-info`; job logs show per-test durations (`--reporter expanded`, `pytest --durations`) |
| OpenWiki deployment | GitHub Pages environment from `OpenWiki Site`; build output `dist/openwiki` |
| Android releases | GitHub Releases (`v*` tags / `workflow_dispatch`) and Firebase App Distribution (when secrets are configured) |
| Rust/Python desktop releases | `GUI (Rust) Release` / `GUI Release` workflow artifacts and Releases |
| Failure alerting / issues | `Failure Alert` workflow posts to Discord (if `DISCORD_WEBHOOK_URL` is set) and opens/updates a `ci-failure` GitHub issue |
| Local health probes | Python preview `GET /healthz`; Rust local preview `GET /healthz`; OpenWiki site build is validated with `zensical build --strict` |
| Security scans | `Dependency Review` on PRs, `DAST Baseline` (OWASP ZAP baseline against the built OpenWiki site), secret scanning |

## Deploy impact checklist

1. Open the GitHub Actions run for the workflow that built/deployed the change
   and confirm the artifact/release link.
2. For OpenWiki, check the Pages environment URL and run `make docs-build`
   locally with `--strict` validation.
3. For mobile distribution, check the GitHub Release assets and the Firebase
   App Distribution console/testers group configured by workflow inputs.
4. For local runtime changes, verify the `/healthz` endpoint and structured
   logs include the `X-Request-ID` correlation header.
5. If a workflow fails, check the `ci-failure` issue (or `Failure Alert`
   workflow run) for the failing job URL and recent commits.

## Runbooks

- **Flutter CI failure**: run `make analyze test`; coverage floor is 55% and
  reported in the `Coverage summary` step.
- **Python GUI failure**: run `make lint-gui guard-gui test-gui`; use
  `python3 tool/gui/run_gui_tests.py affected -j 4` for a narrow retry.
- **Rust GUI failure**: run `make lint-gui-rs test-gui-rs`; check `cargo fmt`.
- **Native Anki failure**: follow `native/turna_anki_core/build-android/README.md`
  and `build-android/host-test.sh`.
- **Preview server issue**: check `GET /healthz`, rate limits, and the
  structured logs carrying `X-Request-ID`.
