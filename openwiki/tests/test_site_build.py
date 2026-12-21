from __future__ import annotations

import importlib.util
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


@unittest.skipUnless(importlib.util.find_spec("zensical"), "zensical is not installed")
class OpenWikiSiteBuildTest(unittest.TestCase):
    """Integration check: build the docs site with strict validation in a temp dir."""

    def test_strict_site_build_succeeds(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            workdir = Path(tmp)
            shutil.copytree(ROOT / "openwiki", workdir / "openwiki")
            shutil.copy2(ROOT / "mkdocs.yml", workdir / "mkdocs.yml")
            result = subprocess.run(
                [sys.executable, "-m", "zensical", "build", "--strict"],
                cwd=workdir,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(
                result.returncode,
                0,
                f"zensical build failed:\n{result.stdout}\n{result.stderr}",
            )
            self.assertTrue((workdir / "dist/openwiki/index.html").is_file())


if __name__ == "__main__":
    unittest.main()
