#!/usr/bin/env python3
"""Tests for executable developer-workflow tooling."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

import sys

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "tool"))

import build_ohos  # type: ignore
from run_codegen import read_local_properties  # type: ignore


class RunCodegenTest(unittest.TestCase):
    def test_local_properties_parser_ignores_comments_and_spaces(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "local.properties"
            path.write_text("# comment\nflutter.sdk=C:\\sdk\\flutter_ohos\nempty=\n", encoding="utf-8")
            values = read_local_properties(path)
            self.assertEqual(values["flutter.sdk"], r"C:\sdk\flutter_ohos")
            self.assertEqual(values["empty"], "")
            self.assertNotIn("# comment", values)


class BuildOhosTest(unittest.TestCase):
    def test_cache_cleaner_removes_only_the_two_generated_cache_trees(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            for rel in build_ohos.CACHE_DIRS:
                (root / rel).mkdir(parents=True)
                (root / rel / "generated.tmp").write_text("x", encoding="utf-8")
            keep = root / "ohos/entry/src/main/resources/rawfile/keep.txt"
            keep.parent.mkdir(parents=True, exist_ok=True)
            keep.write_text("keep", encoding="utf-8")
            removed = build_ohos.clean_generated_caches(root)
            self.assertEqual(set(removed), set(build_ohos.CACHE_DIRS))
            for rel in build_ohos.CACHE_DIRS:
                self.assertFalse((root / rel).exists())
            self.assertTrue(keep.exists())


if __name__ == "__main__":
    unittest.main()
