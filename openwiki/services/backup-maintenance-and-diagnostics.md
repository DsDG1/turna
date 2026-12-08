---
type: concept
title: Backup, Restore, Maintenance, and Diagnostics
description: How Turna exports, snapshots, restores, and diagnoses local data while preserving atomicity, integrity, mutual exclusion, and recovery evidence.
tags: [backup, restore, maintenance, diagnostics, webdav, data-safety]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-a141310f570a6598ac3b45d2
    resource: repo://lib/application/maintenance/database_doctor_service.dart
  - id: openwiki-source-bc3bb9152a2001e43a687b99
    resource: repo://lib/application/maintenance/official_storage_optimize_service.dart
  - id: openwiki-source-8c32652aa2aa24511742ef4e
    resource: repo://lib/application/maintenance/storage_inventory_service.dart
  - id: openwiki-source-cfc34f9951892d1de7960e94
    resource: repo://lib/application/system_health_monitor.dart
  - id: openwiki-source-286f11b30a1e9b1bd5375f3f
    resource: repo://lib/core/log_capture.dart
  - id: openwiki-source-49e476d314b7c4b66a4ed75c
    resource: repo://lib/core/log_redaction.dart
  - id: openwiki-source-d1d82248fd190cf516d65121
    resource: repo://lib/main.dart
  - id: openwiki-source-a4590ea0049d1e19192723be
    resource: repo://lib/routing/diagnostics_release_guard.dart
  - id: openwiki-source-bb0c47c487436cbb62082b84
    resource: repo://lib/routing/routing.dart
  - id: openwiki-source-7cfb6c9e141193f4caa6a6b0
    resource: repo://lib/service/export_service.dart
  - id: openwiki-source-3c5dbbd38bab6fe570b6944c
    resource: repo://lib/service/remote_backup/backup_manifest.dart
  - id: openwiki-source-aba52b80e91a6c07f759a833
    resource: repo://lib/service/remote_backup/remote_backup_busy_gate.dart
  - id: openwiki-source-bf754285ba6d0ec3ab91fbbd
    resource: repo://lib/service/remote_backup/remote_backup_service.dart
  - id: openwiki-source-539affd36b68d30e940883be
    resource: repo://lib/service/remote_backup/restore_applier.dart
  - id: openwiki-source-d2ffe544ae5efe4ab37815ae
    resource: repo://lib/service/remote_backup/restore_staging.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Backup, Restore, Maintenance, and Diagnostics

Backup and maintenance exist to prevent data loss in a local-first application whose state spans SQLite, preferences, Official Anki collections, media files, generated content, and secure configuration. The core rule is that neither backup nor restore may treat those stores as one flat directory copy.

## Backup scope and ownership

A backup must account for distinct authorities:

- course database rows, WAL state, schema version, SRS/review/mistake/economy history;
- preferences and local-state keys;
- Official Anki catalog, Collection, media folder, import attempts, decisions, and maintenance jobs;
- user/imported media and downloaded or generated content where applicable;
- migration backups and restore staging as recovery evidence.

Secrets are not ordinary backup payload. Credential configuration may be represented abstractly or require user re-entry depending on design, but keys/passwords must never appear in manifests, logs, or archives.

## Remote WebDAV backup

`lib/service/remote_backup` separates WebDAV transport, remote store, manifest model, snapshot construction, archive IO, busy gating, restore staging, and restore application. WebDAV is an optional user-configured replication target, not hidden cloud sync.

Backup manifests describe archive contents and integrity metadata. Media handling is content-aware/content-addressed where appropriate so duplicate media do not make archives unbounded and restore can validate payloads. Manifest finalization and archive ordering matter: a partially uploaded backup must not appear restorable merely because some files exist remotely.

Credentials and endpoint details remain user configuration. Do not log them or expose them in diagnostics.

## Snapshot and busy mutual exclusion

Backup snapshotting must coordinate with import, restore, migration, and maintenance. `RemoteBackupBusyGate` exists because reading a consistent snapshot while Official Anki import or destructive maintenance mutates underlying files can produce a backup that looks complete but cannot restore coherently.

Likewise restore must not run while review/import/backup jobs are live. Busy state is part of correctness, not UI polish. If mutual exclusion cannot be acquired, the operation should fail or wait explicitly rather than race.

## Restore staging and normalization

Restore is staged before application. Staging allows the app to validate manifest/schema compatibility, inspect checksums, normalize paths, and preserve rollback evidence before touching live state. Restore application then writes stores in a deliberate order and triggers provider reload/reconciliation.

Normalization is necessary because archives may come from different OS path conventions or older schema versions. It is not safe to blindly expand archive paths into application directories. Path traversal, absolute paths, malformed UTF-8, duplicate/conflicting entries, and unexpected file types must be rejected or contained.

Post-restore reload is required for settings, progress, SRS, gems, achievements, mistakes, course catalogs, and Official Anki state. Otherwise in-memory providers continue displaying pre-restore snapshots even though durable files changed.

## Local export/import

`export_service.dart` and application backup/restore code support local export/import flows in addition to WebDAV. These flows share the same integrity problems even without a network: partial copies, wrong schema versions, platform path differences, missing media, and user cancellation. A locally exported file is not automatically trustworthy because it came from the device.

## Database doctor and storage maintenance

`database_doctor_service.dart` inspects and repairs course-database-specific problems within the ownership rules of the derived cache and durable learning rows. It is not a generic “delete the database” button.

Storage inventory and optimization services measure file/database footprint, identify reclaimable artifacts, and coordinate destructive work. Official Anki storage optimization uses the maintenance lease/job infrastructure described in the Anki lifecycle page. Ghost purge and orphan cleanup require ownership proof; media filenames alone are not proof because multiple sources may reference identical or similar files.

## System health and transparency logs

`SystemHealthMonitor` installs after the first frame and consumes the local log buffer. System-health modules expose diagnostic capability/status information for settings surfaces. This timing keeps package-info and preference reads off startup critical path while still processing early log entries because the log buffer is replayed.

`LogCapture` is a local transparency mechanism. Logs must minimize sensitive content and use redaction for credential-shaped data. Diagnostic output should favor IDs, counts, versions, phases, and stable error codes over user content, typed answers, secrets, or full paths.

## Diagnostics-only surfaces and release guard

Some diagnostic pages are not production workflows. `DiagnosticsReleaseGuard` controls routes such as the standalone official reviewer surface so release users do not accidentally enter unsupported tooling. Repair centers, storage diagnostics, system health, transparency log, and reviewer debug surfaces may inspect or repair state, but they must not bypass the owning service or create a second mutation path.

## Failure handling principles

1. A failed backup must not overwrite the last known-good remote manifest in a way that hides the failure.
2. A failed restore must leave staging/recovery evidence and avoid half-applied live state where possible.
3. A busy operation must fail explicitly rather than race mutation.
4. A schema/version mismatch must be visible and recoverable, not silently treated as empty data.
5. Cleanup must be resumable and ownership-proven; destructive maintenance without receipts is unacceptable.
6. Diagnostics may expose counts and stable codes, but not secrets or unnecessary user content.

## Maintenance rules

- Route backup writes through snapshot/manifest/archive services, not ad hoc file copies.
- Route restore through staging/validation/application/reload, never direct extraction into live paths.
- Acquire busy or maintenance leases before destructive work.
- Preserve backup snapshots and migration backups long enough to recover from failed migrations.
- Keep diagnostics read-only unless the surface is explicitly designed as a repair workflow.
