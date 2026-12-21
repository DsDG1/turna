#!/usr/bin/env python3
"""Build the HarmonyOS companion artifact with the repository's required sequence.

This exists so the fork-SDK/pub-get/cache-cleaning ordering is executable
rather than tribal knowledge. It only removes the two generated cache trees
that the hvigor bulk-delete guard otherwise stops on.
"""

from __future__ import annotations

import argparse
import shutil
import subprocess
from pathlib import Path

from run_codegen import REPO_ROOT, select_flutter

CACHE_DIRS = (
    Path("ohos/entry/src/main/resources/rawfile/flutter_assets"),
    Path("ohos/entry/build/default/cache/default/default@CompileArkTS"),
)


def clean_generated_caches(repo_root: Path = REPO_ROOT) -> list[Path]:
    removed: list[Path] = []
    root = repo_root.resolve()
    for rel in CACHE_DIRS:
        path = (root / rel).resolve()
        if root not in path.parents:
            raise ValueError(f"refusing to remove path outside repo: {path}")
        if path.exists():
            shutil.rmtree(path)
            removed.append(rel)
    return removed


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact", choices=["hap", "app"], nargs="?", default="hap")
    parser.add_argument("--release", action="store_true", help="build release instead of debug")
    parser.add_argument(
        "--no-pub", action="store_true", help="skip the preparatory fork-SDK pub get"
    )
    parser.add_argument("--skip-cache-clean", action="store_true")
    parser.add_argument(
        "extra", nargs=argparse.REMAINDER, help="extra flutter build arguments after --"
    )
    args = parser.parse_args(argv)

    flutter = select_flutter()
    mode = "--release" if args.release else "--debug"
    if not args.skip_cache_clean:
        for path in clean_generated_caches():
            print(f"[build_ohos] removed generated cache {path}")
    if not args.no_pub and subprocess.call([*flutter, "pub", "get"], cwd=str(REPO_ROOT)) != 0:
        return 1
    cmd = [*flutter, "build", args.artifact, mode, "--no-pub"]
    extra = list(args.extra)
    if extra and extra[0] == "--":
        extra = extra[1:]
    cmd.extend(extra)
    print("[build_ohos] " + " ".join(cmd), flush=True)
    return subprocess.call(cmd, cwd=str(REPO_ROOT))


if __name__ == "__main__":
    raise SystemExit(main())
