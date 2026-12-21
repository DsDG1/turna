#!/usr/bin/env python3
"""Run Python unit tests under test/ with a strict per-module timeout."""

from __future__ import annotations

import argparse
import subprocess
import sys
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
TEST_ROOT = REPO_ROOT / "test"


def discover_test_files(patterns: list[str] | None = None) -> list[Path]:
    files = sorted(TEST_ROOT.rglob("*_test.py"))
    if not patterns:
        return files
    return [f for f in files if any(p in f.as_posix() for p in patterns)]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "patterns",
        nargs="*",
        help="Optional substring filters for test file paths",
    )
    parser.add_argument(
        "--timeout",
        type=int,
        default=15,
        help="Per-module wall-clock timeout in seconds (default: 15)",
    )
    args = parser.parse_args(argv)

    files = discover_test_files(args.patterns)
    if not files:
        print("No matching *_test.py files found.", file=sys.stderr)
        return 1

    failures: list[str] = []
    t0 = time.monotonic()
    for path in files:
        rel = path.relative_to(REPO_ROOT).as_posix()
        try:
            proc = subprocess.run(
                [
                    sys.executable,
                    "-m",
                    "unittest",
                    "discover",
                    "-s",
                    str(path.parent),
                    "-p",
                    path.name,
                ],
                cwd=str(REPO_ROOT),
                timeout=args.timeout,
                capture_output=True,
                text=True,
            )
            if proc.returncode != 0:
                failures.append(rel)
                print(f"[FAIL] {rel}\n{proc.stdout}\n{proc.stderr}", file=sys.stderr)
            else:
                print(f"[PASS] {rel}")
        except subprocess.TimeoutExpired:
            failures.append(rel)
            print(f"[TIMEOUT] {rel} exceeded {args.timeout}s", file=sys.stderr)

    elapsed = time.monotonic() - t0
    print(f"Ran {len(files)} Python test module(s) in {elapsed:.1f}s ({len(failures)} failed)")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
