## Summary

Describe what changed and why.

## Related issues

Link issues or context (e.g., `Closes #123`).

## Testing done

List the exact commands run and their result:

- [ ] `make analyze` / `make format-check` (Dart)
- [ ] `make lint-python` / `make lint-gui` / `make guard-gui`
- [ ] `make test` / `make test-python` / `make test-gui`
- [ ] `make lint-gui-rs` / `make test-gui-rs`
- [ ] `make test-openwiki` / `make docs-build`
- [ ] `make quality`

## Verification notes

Screenshots/video, logs, or manual QA steps for the affected interactive paths
(see README "Interactive QA"). Note any check that could not run.

## Checklist

- [ ] No secrets, credentials, or PII added to code/logs/repo.
- [ ] Dependency manifests updated and pinned where needed (`make version-drift`, `make unused-deps`).
- [ ] Schema/API/docs updated (`schema/`, `spec/openapi.yaml`, README/CONTRIBUTING).
- [ ] OpenWiki generated pages were not hand-edited.
- [ ] Changes are focused on the stated problem.
