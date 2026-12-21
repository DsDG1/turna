-- Read-only contract for external Anki collection archives (.apkg).
--
-- Turna imports existing Anki collections; it does not own this schema.
-- Both the Python editor importer (tool/gui/src/backend/anki_import.py) and
-- the Rust editor importer (tool/gui_rs/crates/turna-course-core/src/anki_import.rs)
-- read these tables from collection.anki2 / collection.anki21 inside the
-- archive. Keep this file in sync with the columns those importers query.
--
-- The Rust host also reads live notes/cards/config rows through the official
-- Anki rslib bridge (native/turna_anki_core/bridge), which expects the full
-- upstream Anki schema. This file documents the stable import subset.

CREATE TABLE col (
    id    INTEGER PRIMARY KEY,
    decks TEXT NOT NULL,  -- JSON map of deck id -> deck object (name, ...)
    models TEXT NOT NULL  -- JSON map of note type id -> model object (fields, templates, ...)
);

CREATE TABLE notes (
    id   INTEGER PRIMARY KEY,
    mid  INTEGER NOT NULL,  -- note type id into col.models
    flds TEXT NOT NULL,     -- fields joined by 0x1f
    tags TEXT NOT NULL      -- space-delimited tags with leading/trailing spaces
);

CREATE TABLE cards (
    id     INTEGER PRIMARY KEY,
    nid    INTEGER NOT NULL,  -- notes.id
    did    INTEGER NOT NULL,  -- deck id
    ord    INTEGER NOT NULL DEFAULT 0,
    queue  INTEGER NOT NULL DEFAULT 0,
    due    INTEGER NOT NULL DEFAULT 0,
    ivl    INTEGER NOT NULL DEFAULT 0,
    factor INTEGER NOT NULL DEFAULT 2500,
    reps   INTEGER NOT NULL DEFAULT 0,
    lapses INTEGER NOT NULL DEFAULT 0
);
