from __future__ import annotations

import sqlite3
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = ROOT / "schema/anki_collection.sql"


class SchemaContractTest(unittest.TestCase):
    def test_anki_schema_supports_importer_queries(self) -> None:
        sql = SCHEMA.read_text(encoding="utf-8")
        conn = sqlite3.connect(":memory:")
        try:
            conn.executescript(sql)
            columns = {
                table: {row[1] for row in conn.execute(f"PRAGMA table_info({table})")}
                for table in ("col", "notes", "cards")
            }
            self.assertTrue({"decks", "models"}.issubset(columns["col"]))
            self.assertTrue({"id", "mid", "flds", "tags"}.issubset(columns["notes"]))
            self.assertTrue(
                {
                    "id",
                    "nid",
                    "did",
                    "ord",
                    "queue",
                    "due",
                    "ivl",
                    "factor",
                    "reps",
                    "lapses",
                }.issubset(columns["cards"])
            )
            conn.execute("SELECT decks, models FROM col LIMIT 1").fetchone()
            conn.execute("SELECT id, mid, flds, tags FROM notes ORDER BY id").fetchall()
            conn.execute(
                "SELECT id, nid, did, ord, queue, due, ivl, factor, reps, lapses "
                "FROM cards ORDER BY id"
            ).fetchall()
        finally:
            conn.close()


if __name__ == "__main__":
    unittest.main()
