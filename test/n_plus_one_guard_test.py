from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT / "tool") not in sys.path:
    sys.path.insert(0, str(ROOT / "tool"))

from check_n_plus_one import scan


class NPlusOneGuardTest(unittest.TestCase):
    def test_flags_python_rust_and_dart_query_loops(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "bad.py").write_text(
                "def load(conn, rows):\n    for row in rows:\n        conn.execute('SELECT 1')\n",
                encoding="utf-8",
            )
            (root / "bad.rs").write_text(
                "fn load(conn: &Connection, rows: &[i64]) {\n"
                "    for id in rows {\n"
                '        let _ = conn.query_row("SELECT 1", [], |_| Ok(1));\n'
                "    }\n"
                "}\n",
                encoding="utf-8",
            )
            (root / "bad.dart").write_text(
                "Future<void> load() async {\n"
                "  for (final row in rows) {\n"
                "    await db.getSingle(row);\n"
                "  }\n"
                "}\n",
                encoding="utf-8",
            )
            findings = scan(root)
            joined = "\n".join(findings)
            self.assertIn("bad.py", joined)
            self.assertIn("bad.rs", joined)
            self.assertIn("bad.dart", joined)

    def test_allows_single_query_outside_loop(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "good.py").write_text(
                "def load(conn):\n    return conn.execute('SELECT 1').fetchall()\n",
                encoding="utf-8",
            )
            self.assertEqual(scan(root), [])


if __name__ == "__main__":
    unittest.main()
