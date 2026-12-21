from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT / "tool") not in sys.path:
    sys.path.insert(0, str(ROOT / "tool"))

from check_version_drift import find_drift


class VersionDriftTest(unittest.TestCase):
    def test_matching_cargo_and_python_pins_pass(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "a").mkdir()
            (root / "b").mkdir()
            (root / "a/Cargo.toml").write_text(
                '[workspace.dependencies]\nserde = "1"\nsha2 = "0.10"\n', encoding="utf-8"
            )
            (root / "b/Cargo.toml").write_text(
                '[dependencies]\nserde = "1.0"\nsha2 = "0.10.9"\n', encoding="utf-8"
            )
            (root / "pyproject.toml").write_text(
                '[project]\ndependencies = ["PyYAML==6.0.3"]\n', encoding="utf-8"
            )
            (root / "requirements-tools.txt").write_text("PyYAML==6.0.3\n", encoding="utf-8")
            self.assertEqual(find_drift(root), [])

    def test_cargo_and_python_drift_are_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "a").mkdir()
            (root / "b").mkdir()
            (root / "a/Cargo.toml").write_text(
                '[dependencies]\nsha2 = "0.10"\ntokio = "1.40"\n', encoding="utf-8"
            )
            (root / "b/Cargo.toml").write_text(
                '[dependencies]\nsha2 = "0.11"\ntokio = "1.54"\n', encoding="utf-8"
            )
            (root / "pyproject.toml").write_text(
                '[project]\ndependencies = ["PyYAML==6.0.3"]\n', encoding="utf-8"
            )
            (root / "requirements-tools.txt").write_text("PyYAML==6.0.4\n", encoding="utf-8")
            drift = "\n".join(find_drift(root))
            self.assertIn("Cargo version drift for sha2", drift)
            self.assertIn("Cargo version drift for tokio", drift)
            self.assertIn("Python pin drift for pyyaml", drift)

    def test_workflow_toolchain_drift_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            workflows = root / ".github/workflows"
            workflows.mkdir(parents=True)
            (workflows / "a.yml").write_text(
                "with:\n  flutter-version: 3.44.5\n  python-version: '3.12'\n", encoding="utf-8"
            )
            (workflows / "b.yml").write_text(
                "with:\n  flutter-version: 3.44.9\n  python-version: '3.13'\n", encoding="utf-8"
            )
            drift = "\n".join(find_drift(root))
            self.assertIn("flutter-version drift", drift)
            self.assertIn("python-version drift", drift)


if __name__ == "__main__":
    unittest.main()
