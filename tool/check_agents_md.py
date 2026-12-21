#!/usr/bin/env python3
"""Validate that the always-injected AGENTS.md stays accurate and compact.

Checks:
- exists and is non-empty;
- stays at or below the 1024-byte budget enforced by docs_hygiene_test;
- contains no ISO dates that silently rot;
- every ``make <target>`` command refers to a target in the Makefile;
- every relative Markdown link resolves to an existing path.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

MAX_BYTES = 1024
DATE_RE = re.compile(r"\b20\d\d-\d\d-\d\d\b")
MAKE_CMD_RE = re.compile(r"\bmake\s+([A-Za-z0-9_-]+)")
TARGET_RE = re.compile(r"^([A-Za-z0-9_-]+)\s*:(?!=)", re.MULTILINE)
LINK_RE = re.compile(r"\[[^\]]*\]\(([^)]+)\)")

ROOT = Path(__file__).resolve().parents[1]


def extract_make_targets(makefile_text: str) -> set[str]:
    """Return concrete Makefile targets (excluding dot-targets like .PHONY)."""
    return {match for match in TARGET_RE.findall(makefile_text) if not match.startswith(".")}


def check_agents_md(root: Path = ROOT) -> list[str]:
    """Return a list of human-readable validation errors (empty means OK)."""
    agents = root / "AGENTS.md"
    errors: list[str] = []
    if not agents.is_file():
        return ["AGENTS.md is missing"]

    raw = agents.read_bytes()
    if len(raw) > MAX_BYTES:
        errors.append(f"AGENTS.md is {len(raw)} bytes; budget is {MAX_BYTES}")
    text = raw.decode("utf-8")
    if len(text.strip()) <= 100:
        errors.append("AGENTS.md is too short to guide an agent")

    date_match = DATE_RE.search(text)
    if date_match:
        errors.append(f"AGENTS.md contains a brittle date: {date_match.group(0)}")

    makefile = root / "Makefile"
    if makefile.is_file():
        targets = extract_make_targets(makefile.read_text(encoding="utf-8"))
        for target in sorted(set(MAKE_CMD_RE.findall(text))):
            if target not in targets:
                errors.append(f"AGENTS.md references unknown make target: make {target}")

    for raw_target in LINK_RE.findall(text):
        target = raw_target.strip().split()[0]
        if target.startswith(("#", "http://", "https://", "mailto:")):
            continue
        path_part = target.split("#", 1)[0]
        if not path_part:
            continue
        resolved = (root / path_part).resolve()
        try:
            resolved.relative_to(root.resolve())
        except ValueError:
            errors.append(f"AGENTS.md link escapes repository: {raw_target}")
            continue
        if not resolved.exists():
            errors.append(f"AGENTS.md link target does not exist: {raw_target}")
    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    errors = check_agents_md(args.root)
    if errors:
        for error in errors:
            print(f"AGENTS.md: {error}", file=sys.stderr)
        return 1
    print("AGENTS.md OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
