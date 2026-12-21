from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT / "tool") not in sys.path:
    sys.path.insert(0, str(ROOT / "tool"))

from dast_smoke import scan_site


class DastSmokeTest(unittest.TestCase):
    def test_clean_site_passes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "index.html").write_text(
                "<!doctype html><html><body>ok</body></html>", encoding="utf-8"
            )
            results = scan_site(root)
            failures = [result for result in results if not result.ok]
            self.assertEqual(failures, [])

    def test_exposed_dotenv_is_detected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "index.html").write_text(
                "<!doctype html><html><body>ok</body></html>", encoding="utf-8"
            )
            (root / ".env").write_text(
                "DATABASE_URL=postgres://user:pass@localhost/db\n", encoding="utf-8"
            )
            results = {result.name: result for result in scan_site(root)}
            self.assertFalse(results["sensitive /.env"].ok)


if __name__ == "__main__":
    unittest.main()
