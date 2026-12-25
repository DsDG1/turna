#!/usr/bin/env python3
"""Report bundle/binary sizes and enforce budgets from .bundle-budgets.json.

Targets can be directories (tree size) or glob patterns (built artifacts).
Missing optional artifacts are reported as skipped so the check is useful both
locally and in CI stages that only produce some artifacts.
"""

from __future__ import annotations

import argparse
import json
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any, cast

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_CONFIG = ROOT / ".bundle-budgets.json"


@dataclass(frozen=True)
class BudgetResult:
    name: str
    max_bytes: int
    measured_bytes: int | None
    matched: tuple[str, ...]

    @property
    def ok(self) -> bool:
        return self.measured_bytes is None or self.measured_bytes <= self.max_bytes

    @property
    def skipped(self) -> bool:
        return self.measured_bytes is None


def _tree_size(path: Path) -> int:
    if path.is_file():
        return path.stat().st_size
    return sum(child.stat().st_size for child in path.rglob("*") if child.is_file())


def measure_budget(root: Path, name: str, spec: dict[str, Any]) -> BudgetResult:
    max_bytes = int(spec["max_bytes"])
    patterns = [str(item) for item in cast(list[Any], spec.get("globs", spec.get("paths", [])))]
    matches: list[Path] = []
    for pattern in patterns:
        if any(char in pattern for char in "*?["):
            matches.extend(sorted(root.glob(pattern)))
        else:
            candidate = root / pattern
            if candidate.exists():
                matches.append(candidate)
    unique = sorted({match.resolve() for match in matches})
    if not unique:
        return BudgetResult(name=name, max_bytes=max_bytes, measured_bytes=None, matched=())
    total = sum(_tree_size(path) for path in unique)
    matched = tuple(str(path.relative_to(root.resolve())) for path in unique)
    return BudgetResult(name=name, max_bytes=max_bytes, measured_bytes=total, matched=matched)


def check_budgets(root: Path = ROOT, config_path: Path | None = None) -> list[BudgetResult]:
    path = config_path or root / ".bundle-budgets.json"
    data = cast(dict[str, Any], json.loads(path.read_text(encoding="utf-8")))
    budgets = cast(dict[str, dict[str, Any]], data.get("budgets", {}))
    return [measure_budget(root, name, spec) for name, spec in sorted(budgets.items())]


def _human(num: int) -> str:
    return f"{num / (1024 * 1024):.2f} MiB"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--config", type=Path, default=None)
    parser.add_argument("--json", action="store_true", help="Emit machine-readable JSON")
    args = parser.parse_args(argv)
    try:
        results = check_budgets(args.root, args.config)
    except (OSError, KeyError, ValueError, json.JSONDecodeError) as exc:
        print(f"bundle-size check failed: {exc}", file=sys.stderr)
        return 1

    failures = [result for result in results if not result.ok]
    if args.json:
        payload = [
            {
                "name": r.name,
                "maxBytes": r.max_bytes,
                "measuredBytes": r.measured_bytes,
                "ok": r.ok,
                "skipped": r.skipped,
                "matched": list(r.matched),
            }
            for r in results
        ]
        print(json.dumps(payload, indent=2))
    else:
        for r in results:
            if r.skipped:
                print(f"[skip] {r.name}: no built artifact present")
            else:
                status = "ok" if r.ok else "OVER"
                print(
                    f"[{status}] {r.name}: {_human(r.measured_bytes or 0)} / "
                    f"{_human(r.max_bytes)} ({', '.join(r.matched)})"
                )
    if failures:
        for r in failures:
            print(
                f"bundle-size: {r.name} is {_human(r.measured_bytes or 0)}, "
                f"budget {_human(r.max_bytes)}",
                file=sys.stderr,
            )
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
