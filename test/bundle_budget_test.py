from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT / "tool") not in sys.path:
    sys.path.insert(0, str(ROOT / "tool"))

from check_bundle_sizes import check_budgets


class BundleBudgetTest(unittest.TestCase):
    def test_reports_ok_skip_and_over_budget(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "assets").mkdir()
            (root / "assets/data.bin").write_bytes(b"x" * 100)
            (root / "build").mkdir()
            (root / "build/app.apk").write_bytes(b"x" * 200)
            config = {
                "budgets": {
                    "assets": {"paths": ["assets"], "max_bytes": 150},
                    "apk": {"globs": ["build/*.apk"], "max_bytes": 150},
                    "missing": {"globs": ["dist/*.zip"], "max_bytes": 10},
                }
            }
            (root / ".bundle-budgets.json").write_text(json.dumps(config), encoding="utf-8")
            results = {result.name: result for result in check_budgets(root)}
            self.assertTrue(results["assets"].ok)
            self.assertFalse(results["apk"].ok)
            self.assertTrue(results["missing"].skipped)


if __name__ == "__main__":
    unittest.main()
