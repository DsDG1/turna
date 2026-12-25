---
type: concept
title: Security, Privacy, and Configuration
description: Concrete local-first trust boundaries for credentials, network endpoints, logs, backups, files, AI traffic, dependency forks, licensing, and operational settings.
tags: [security, privacy, credentials, logging, backup, compliance]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-ff9293e2e96768b9fce9c04c
    resource: repo://.github/workflows/dependency_review.yml
  - id: openwiki-source-ac62f9467542842ea032e0f4
    resource: repo://lib/application/ai/engine/ai_http_client.dart
  - id: openwiki-source-4c9dfbb6bb74cf176c98b742
    resource: repo://lib/application/anki_official/render/official_anki_media_resolver.dart
  - id: openwiki-source-30ae2c27825bc21383a9d776
    resource: repo://lib/application/course_pack/course_pack_importer.dart
  - id: openwiki-source-82d33b616e28c73d554c42b6
    resource: repo://lib/application/settings_provider.dart
  - id: openwiki-source-003a0bd6c57b6942721db57b
    resource: repo://lib/core/endpoint_url_policy.dart
  - id: openwiki-source-286f11b30a1e9b1bd5375f3f
    resource: repo://lib/core/log_capture.dart
  - id: openwiki-source-49e476d314b7c4b66a4ed75c
    resource: repo://lib/core/log_redaction.dart
  - id: openwiki-source-d1d82248fd190cf516d65121
    resource: repo://lib/main.dart
  - id: openwiki-source-04e4b53c51ee6297b71f2e36
    resource: repo://lib/service/locator.dart
  - id: openwiki-source-3c5dbbd38bab6fe570b6944c
    resource: repo://lib/service/remote_backup/backup_manifest.dart
  - id: openwiki-source-bf754285ba6d0ec3ab91fbbd
    resource: repo://lib/service/remote_backup/remote_backup_service.dart
  - id: openwiki-source-d2ffe544ae5efe4ab37815ae
    resource: repo://lib/service/remote_backup/restore_staging.dart
  - id: openwiki-source-0ab5014535a2459e461d4fa6
    resource: repo://lib/service/secure_credential_store.dart
  - id: openwiki-source-5e373528dadbabdd5e697f82
    resource: repo://lib/utils/validated_file_picker.dart
  - id: openwiki-source-e1cf3ddc24781bd4c5f7f1a7
    resource: repo://native/turna_anki_core/licenses/ANKI-LICENSE
  - id: openwiki-source-43367b144c94ca82e4d972c5
    resource: repo://native/turna_anki_core/licenses/SOURCE-OFFER.md
  - id: openwiki-source-36ce3e9fbee18332c200d72b
    resource: repo://native/turna_anki_core/README.md
  - id: openwiki-source-429b743e157b356f0cca4982
    resource: repo://pubspec.yaml
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Security, Privacy, and Configuration

Turna is local-first: learning content, progress, SRS state, logs, mistakes, AI drafts, and backups are primarily device-local. Network features exist—AI providers, optional WebDAV backup, content update download—but they are explicit user/configuration boundaries rather than hidden telemetry.

## Secrets and credentials

AI provider keys and backup credentials belong in secure credential storage, not preferences, logs, course JSON, tests, or git. Non-secret endpoint/model/tuning settings may live in preferences. Migration markers may record that a plaintext-to-secure-store migration completed, but must never contain the key itself.

Never print or commit real keys, tokens, signing material, WebDAV passwords, or user endpoints beyond public/example configuration. Logs must use the central redaction helpers before persisting error details. Redaction is a backstop for bearer/API-key-shaped material, not proof that arbitrary personal data is safe to log.

## Endpoint and network policy

`endpoint_url_policy.dart` owns endpoint validation policy. AI/backup URL handling must preserve scheme, credential, local-network, redirect, and cleartext rules deliberately. Official HTTP clients do not blindly follow redirects when requests carry bearer credentials because redirecting credentials to a different host is a credential-leak risk.

AI feature traffic is user-configured provider traffic. Prompt/content boundaries differ by feature: companion assistance can include limited lesson context, generation uses assembled learner evidence, and diagnostic/logging paths must not echo secrets. Cached AI responses are local process/disk/cache behavior and must never become a remote sync mechanism.

## Logging and transparency

`log_capture.dart` provides the local transparency/app log. Global error handlers write locally only; they do not send crashes to a remote backend. Logs are valuable debugging evidence but can contain sensitive paths, endpoint fragments, course identifiers, or error payloads, so capture and display surfaces should minimize and redact rather than dump raw state.

`log_redaction.dart` is a pure non-throwing sanitizer for common credential shapes. It does not replace careful data minimization. Diagnostic receipts should use IDs, counts, hashes, phases, and error codes rather than card text, typed answers, secrets, or full media/content paths.

## Backup integrity and confidentiality

Remote backup is optional WebDAV replication, not invisible cloud sync. Backup manifests, archive ordering, content-addressed media, staging, and restore validation exist because a backup is only useful if corruption or partial upload cannot silently destroy local state.

The WebDAV endpoint and credential are sensitive configuration. Mutual exclusion with import/maintenance prevents concurrent mutation during snapshot or restore. Restore is a high-risk operation: it writes preferences, databases, files, and must trigger provider reload/reconciliation. Backup code must not treat remote file presence as proof of integrity without manifest/checksum/order validation.

## File and path validation

`validated_file_picker.dart` and import helpers exist because file pickers and archives can expose transient, inaccessible, or malicious paths. Validate file size, extension/type, UTF-8, path traversal, archive entries, media roots, and platform accessibility before copying or parsing. Course packs, backups, textbooks, and Anki packages must never be trusted merely because the user selected them.

Path traversal defenses are especially important for zip/tar-like archives, media resolution, and reviewer URL handling. Canonicalization is part of security, not just correctness.

## Dependency overrides and supply-chain risk

`pubspec.yaml` contains load-bearing dependency overrides/forks for platform compatibility, especially OHOS. These forks increase supply-chain and maintenance responsibility: they are not free upstream upgrades. `third_party` contents should be treated as vendored dependencies with explicit update review.

Dependency-review CI exists to catch risky dependency changes. Do not casually add a new network, crypto, file-access, or platform plugin without considering permissions, maintenance, platform support, and whether an existing controlled dependency already covers the need.

## Native Anki licensing and compliance

The pinned upstream Anki engine is AGPL-licensed. `native/turna_anki_core/licenses` and upstream-notice artifacts are part of distribution compliance. License bundling scripts preserve required notices. Distribution of the native engine or derivative works must respect source-offer/license obligations; this is an operational requirement, not an optional documentation detail.

## Operational configuration knobs

Security-relevant configuration includes:

- AI base URL/model/key and strict schema/reasoning options;
- WebDAV endpoint/credentials and backup enablement;
- read-aloud and microphone recognition opt-ins;
- diagnostics/release-only reviewer routes;
- auto-backup, restore, logging, transparency, and storage-maintenance surfaces;
- platform dependency overrides and signing/build configuration.

Feature gates should fail closed when secure storage, native libraries, file access, microphones, or network capabilities are unavailable. Silent fallback to insecure storage or unrestricted network behavior is not acceptable.

## Concrete failure modes to preserve

1. Redirected AI requests must not carry bearer credentials to unexpected hosts.
2. A crash during backup/restore must leave staged evidence or a recoverable original, not a half-overwritten live database.
3. Secure-store unavailability must surface as credential capability failure rather than silently writing plaintext.
4. A malformed archive must not write outside its extraction root.
5. Constraint, permission, or file-not-found errors must not be misreported as successful idempotent operations.
6. Dependency fork updates must be deliberate and reviewable, not implicit floating upgrades.

## Maintenance rules

- Put secrets only behind the secure credential boundary.
- Validate endpoints, URLs, files, archive entries, and media paths at trust boundaries.
- Redact before logging; minimize before redaction.
- Keep backup/restore atomicity and mutual-exclusion evidence.
- Preserve license notices and source-offer artifacts for the AGPL native engine.
- Treat dependency overrides as security-sensitive configuration, not ordinary version noise.
