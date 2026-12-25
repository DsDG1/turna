from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT / "tool") not in sys.path:
    sys.path.insert(0, str(ROOT / "tool"))

from check_agents_md import check_agents_md


class CheckAgentsMdTest(unittest.TestCase):
    def _write(self, root: Path, agents: str, makefile: str = "test:\n\t@true\n") -> None:
        (root / "AGENTS.md").write_text(agents, encoding="utf-8")
        (root / "Makefile").write_text(makefile, encoding="utf-8")

    def test_valid_file_passes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "guide.md").write_text("# Guide\n", encoding="utf-8")
            agents = (
                "# Repo\n\n"
                "Setup: `flutter pub get` and `pip install -r requirements.txt`.\n"
                "Test: `make test`.\n"
                "See [guide](guide.md) for details and conventions used by agents.\n"
            )
            self._write(root, agents)
            self.assertEqual(check_agents_md(root), [])

    def test_unknown_make_target_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write(root, "# Repo\n\nRun `make deploy-prod` to ship everything safely.\n")
            errors = check_agents_md(root)
            self.assertTrue(any("deploy-prod" in error for error in errors))

    def test_broken_link_and_oversize_are_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            agents = "# Repo\n\n[lost](missing.md)\n" + ("padding " * 200)
            self._write(root, agents)
            errors = check_agents_md(root)
            self.assertTrue(any("budget" in error for error in errors))
            self.assertTrue(any("missing.md" in error for error in errors))

    def test_iso_date_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write(root, "# Repo\n\nUpdated 2024-05-01 for agents.\n")
            errors = check_agents_md(root)
            self.assertTrue(any("date" in error for error in errors))


if __name__ == "__main__":
    unittest.main()
