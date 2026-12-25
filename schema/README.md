# Database schemas

- `anki_collection.sql` documents the external Anki SQLite collection tables
  that Turna's Python and Rust importers read from `.apkg` archives.
- The Flutter app owns its local course cache through Drift tables and
  migrations under `lib/data/` (see `lib/data/course_database.dart` and the
  OpenWiki persistence page for the ownership map).

The schema files are validated by `test/schema_contract_test.py`.
