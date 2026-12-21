#!/usr/bin/env python3
"""Detect dependency and toolchain version drift across build modules.

The repository has several independent build modules (Flutter app, Python
GUI editor, Rust GUI workspace, native Anki bridge) plus CI workflows that pin
toolchains. This script compares declarations that are expected to agree:

- Cargo dependency requirements for the same crate across all Cargo manifests;
- exact Python ``==`` pins for the same package across pyproject/requirements;
- pinned Flutter and Python toolchain versions across workflow files.

It exits non-zero when drift is found, printing each conflicting declaration.
"""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
from collections import defaultdict
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]

SKIP_DIRS = {
    ".git",
    ".dart_tool",
    "build",
    "dist",
    "node_modules",
    "target",
    "third_party",
}
EXCLUDED_ANCESTORS = (Path("native/turna_anki_core/anki"),)

CARGO_DEP_SECTIONS = ("dependencies", "dev-dependencies", "build-dependencies")
PYTHON_PIN_RE = re.compile(r"^\s*([A-Za-z0-9_.-]+)(?:\[[^\]]*\])?\s*==\s*([^;\s#]+)")
CARGO_VERSION_RE = re.compile(r"^[=~^]*\s*v?(\d+)(?:\.(\d+))?")


def _walk_files(root: Path, name: str) -> list[Path]:
    found: list[Path] = []
    for path in root.rglob(name):
        rel = path.relative_to(root)
        if any(part in SKIP_DIRS for part in rel.parts[:-1]):
            continue
        if any(rel.is_relative_to(excluded) for excluded in EXCLUDED_ANCESTORS):
            continue
        found.append(path)
    return sorted(found)


def _cargo_version(value: Any) -> str | None:
    if isinstance(value, str):
        return value
    if isinstance(value, dict):
        version = value.get("version")
        if isinstance(version, str):
            return version
    return None


def _parse_cargo_requirement(raw: str) -> tuple[int, int | None] | None:
    match = CARGO_VERSION_RE.match(raw.strip())
    if not match:
        return None
    major = int(match.group(1))
    minor = int(match.group(2)) if match.group(2) is not None else None
    return major, minor


def _requirements_conflict(first: tuple[int, int | None], second: tuple[int, int | None]) -> bool:
    a_major, a_minor = first
    b_major, b_minor = second
    if a_major != b_major:
        return True
    if a_minor is None or b_minor is None:
        return False
    return a_minor != b_minor


def _check_cargo(root: Path) -> list[str]:
    declarations: dict[str, list[tuple[tuple[int, int | None], str]]] = defaultdict(list)
    for manifest in _walk_files(root, "Cargo.toml"):
        try:
            data = tomllib.loads(manifest.read_text(encoding="utf-8"))
        except (OSError, tomllib.TOMLDecodeError):
            continue
        sections: list[dict[str, Any]] = []
        workspace = data.get("workspace")
        if isinstance(workspace, dict):
            deps = workspace.get("dependencies")
            if isinstance(deps, dict):
                sections.append(deps)
        for section_name in CARGO_DEP_SECTIONS:
            section = data.get(section_name)
            if isinstance(section, dict):
                sections.append(section)
        rel = str(manifest.relative_to(root))
        for deps in sections:
            for crate, spec in deps.items():
                if isinstance(spec, dict) and (
                    "path" in spec or "git" in spec or spec.get("workspace")
                ):
                    continue
                raw_version = _cargo_version(spec)
                if raw_version is None:
                    continue
                parsed = _parse_cargo_requirement(raw_version)
                if parsed is not None:
                    declarations[crate].append((parsed, f"{rel}: {crate} = {raw_version!r}"))

    errors: list[str] = []
    for crate, entries in sorted(declarations.items()):
        first_req, _ = entries[0]
        conflicts = [source for req, source in entries if _requirements_conflict(first_req, req)]
        if conflicts:
            joined = "; ".join(source for _, source in entries)
            errors.append(f"Cargo version drift for {crate}: {joined}")
    return errors


def _normalize_python_name(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def _python_pins_from_pyproject(path: Path) -> list[tuple[str, str]]:
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return []
    specs: list[str] = []
    project = data.get("project")
    if isinstance(project, dict):
        deps = project.get("dependencies")
        if isinstance(deps, list):
            specs.extend(str(item) for item in deps)
        optional = project.get("optional-dependencies")
        if isinstance(optional, dict):
            for group in optional.values():
                if isinstance(group, list):
                    specs.extend(str(item) for item in group)
    pins: list[tuple[str, str]] = []
    for spec in specs:
        match = PYTHON_PIN_RE.match(spec)
        if match:
            pins.append((_normalize_python_name(match.group(1)), match.group(2)))
    return pins


def _python_pins_from_requirements(path: Path) -> list[tuple[str, str]]:
    pins: list[tuple[str, str]] = []
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except OSError:
        return pins
    for line in lines:
        stripped = line.strip()
        if not stripped or stripped.startswith(("#", "-r", "-c", "--")):
            continue
        match = PYTHON_PIN_RE.match(stripped)
        if match:
            pins.append((_normalize_python_name(match.group(1)), match.group(2)))
    return pins


def _check_python(root: Path) -> list[str]:
    declarations: dict[str, list[tuple[str, str]]] = defaultdict(list)
    pyprojects = [root / "pyproject.toml", root / "tool/gui/pyproject.toml"]
    for path in pyprojects:
        if path.is_file():
            rel = str(path.relative_to(root))
            for name, version in _python_pins_from_pyproject(path):
                declarations[name].append((version, f"{rel}: {name}=={version}"))
    for req in sorted(root.rglob("*requirements*.txt")):
        rel_path = req.relative_to(root)
        if any(part in SKIP_DIRS for part in rel_path.parts[:-1]):
            continue
        for name, version in _python_pins_from_requirements(req):
            declarations[name].append((version, f"{rel_path}: {name}=={version}"))

    errors: list[str] = []
    for name, entries in sorted(declarations.items()):
        versions = {version for version, _ in entries}
        if len(versions) > 1:
            joined = "; ".join(source for _, source in entries)
            errors.append(f"Python pin drift for {name}: {joined}")
    return errors


def _check_workflow_toolchains(root: Path) -> list[str]:
    workflows = sorted((root / ".github/workflows").glob("*.yml"))
    errors: list[str] = []
    patterns = {
        "flutter-version": re.compile(r"flutter-version:\s*['\"]?([0-9][^'\"\s#]*)"),
        "python-version": re.compile(r"python-version:\s*['\"]?([0-9][^'\"\s#]*)"),
    }
    for label, pattern in patterns.items():
        seen: dict[str, list[str]] = defaultdict(list)
        for workflow in workflows:
            try:
                text = workflow.read_text(encoding="utf-8")
            except OSError:
                continue
            for version in pattern.findall(text):
                seen[version].append(workflow.name)
        if len(seen) > 1:
            details = "; ".join(
                f"{version} ({', '.join(sorted(set(files)))})"
                for version, files in sorted(seen.items())
            )
            errors.append(f"Workflow {label} drift: {details}")
    return errors


def find_drift(root: Path = ROOT) -> list[str]:
    return _check_cargo(root) + _check_python(root) + _check_workflow_toolchains(root)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    drift = find_drift(args.root)
    if drift:
        for finding in drift:
            print(f"version-drift: {finding}", file=sys.stderr)
        return 1
    print("No dependency or toolchain version drift detected")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
