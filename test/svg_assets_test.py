#!/usr/bin/env python3
"""Enforce flutter_svg compatibility and illustration constraints on all assets/*.svg."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO_ROOT / "tool"))

import validate_svg  # noqa: E402


class SvgAssetsGuardTest(unittest.TestCase):
    def test_all_shipped_svgs_pass_flutter_svg_profile(self) -> None:
        svgs = sorted((REPO_ROOT / "assets").rglob("*.svg"))
        self.assertTrue(svgs, "Expected SVG assets under assets/")
        for svg in svgs:
            rel = svg.relative_to(REPO_ROOT).as_posix()
            with self.subTest(svg=rel):
                report = validate_svg.inspect_svg(svg)
                self.assertTrue(report["valid"], msg=f"{rel}: {report['errors']}")
                self.assertEqual(report["warnings"], [], msg=f"{rel}: {report['warnings']}")


if __name__ == "__main__":
    unittest.main()
