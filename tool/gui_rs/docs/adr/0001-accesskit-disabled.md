# ADR 0001: Keep `accesskit` disabled in `eframe`

- Status: accepted
- Date: 2026-12-21
- Scope: `tool/gui_rs` (`turna-gui`)

## Context

`eframe` enables the `accesskit` feature by default. In the `0.31` line it pulled
`accesskit_consumer 0.26.0`, which could panic with an `Option::unwrap()` on
`None` when a node was both updated and orphaned in the same frame. That pattern
is common on Windows when UI Automation is active while dock tabs or menus
switch, and a panic terminates the editor process, risking unsaved course edits.

We build `eframe` with `default-features = false` and the explicit feature set
`default_fonts`, `glow`, `wayland`, `x11`, which keeps AccessKit off. After the
2026-12-21 upgrade to `egui`/`eframe` `0.38` we re-checked the feature wiring and
kept AccessKit disabled: the new line has not yet been verified on Windows with
UI Automation enabled, so the upgrade alone is not treated as a fix.

## Decision

Keep `accesskit` disabled until upstream `accesskit_consumer` is confirmed fixed
and `turna-gui` has been exercised on Windows with UI Automation enabled.

## Consequences

- Screen-reader / AccessKit semantics are not exposed by the Rust desktop editor.
- Panic hooks and crash recovery still guard the editor, and a crash cannot be
  triggered through the disabled AccessKit tree.
- Re-evaluate when upgrading `egui`/`eframe`:
  1. Check the upstream `accesskit_consumer` changelog and issue tracker for the
     update/orphan panic fix.
  2. Enable `accesskit` on a branch and run the headless GUI tests plus a
     Windows UI Automation smoke session (dock tabs, menus, dialogs).
  3. Only make AccessKit a default feature once that verification passes.
