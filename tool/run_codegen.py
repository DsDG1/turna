#!/usr/bin/env python3
"""Run build_runner with the correct Flutter SDK for this repository.

The OHOS fork is required whenever ohos/local.properties points at one: the
pubspec dependency_overrides are global, so official-SDK codegen leaves a
package_config that cannot run on HarmonyOS. This script makes the choice
mechanical instead of relying on instructions.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent


def read_local_properties(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    if not path.exists():
        return values
    for raw in path.read_text(encoding="utf-8", errors="ignore").splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        values[key.strip()] = value.strip()
    return values


def flutter_executable(sdk_root: Path) -> Path:
    name = "flutter.bat" if os.name == "nt" else "flutter"
    return sdk_root / "bin" / name


def select_flutter(repo_root: Path = REPO_ROOT) -> list[str]:
    props = read_local_properties(repo_root / "ohos" / "local.properties")
    sdk = props.get("flutter.sdk")
    if sdk:
        candidate = flutter_executable(Path(sdk))
        if candidate.exists():
            return [str(candidate)]
        raise SystemExit(f"ohos/local.properties flutter.sdk does not contain flutter: {candidate}")
    fallback = shutil.which("flutter")
    if fallback:
        return [fallback]
    raise SystemExit(
        "No Flutter SDK found: ohos/local.properties has no flutter.sdk and flutter is not on PATH"
    )


def main(argv: list[str] | None = None) -> int:
    args = list(argv if argv is not None else sys.argv[1:])
    cmd = [
        *select_flutter(),
        "pub",
        "run",
        "build_runner",
        "build",
        "--delete-conflicting-outputs",
        *args,
    ]
    print("[run_codegen] " + " ".join(cmd), flush=True)
    return subprocess.call(cmd, cwd=str(REPO_ROOT))


if __name__ == "__main__":
    raise SystemExit(main())
