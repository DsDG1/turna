#!/usr/bin/env python3
"""Static guard that flags database query calls inside loop bodies.

Heuristic by design: it catches the common N+1 shape (iterating rows and
issuing a query per row) across Python, Rust and Dart sources while staying
dependency-free. Directories with vendored/generated code are excluded.
"""

from __future__ import annotations

import argparse
import ast
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

SKIP_DIRS = {
    ".git",
    ".dart_tool",
    "build",
    "dist",
    "node_modules",
    "target",
    "third_party",
    "test/fixtures",
    "native/turna_anki_core/anki",
    "tool/var",
}

PY_QUERY_METHODS = {
    "execute",
    "executemany",
    "fetchone",
    "fetchall",
    "fetchmany",
    "query",
    "query_row",
    "query_map",
}
PY_DB_TOKENS = ("conn", "cursor", "database", "session", "db")

RUST_QUERY_RE = re.compile(r"\.(?:query_row|query_map|execute|execute_batch|prepare)\s*\(")
RUST_LOOP_RE = re.compile(r"\b(?:for|while)\b[^{\n]*\{")
DART_QUERY_RE = re.compile(
    r"(?:\b(?:db|database|dao|_db|_database)\s*\.\s*\w+\s*\(|\.customSelect\s*\(|\.customStatement\s*\()"
)
DART_LOOP_RE = re.compile(r"\b(?:for|while)\s*\([^)]*\)\s*\{")


def _skip(rel: Path) -> bool:
    rel_str = rel.as_posix()
    return any(part in SKIP_DIRS or rel_str.startswith(part + "/") for part in rel.parts) or any(
        rel_str.startswith(excluded + "/") or rel_str == excluded for excluded in SKIP_DIRS
    )


def _loop_body(node: ast.AST) -> list[ast.stmt]:
    body = getattr(node, "body", [])
    return body if isinstance(body, list) else []


def _python_loop_findings(path: Path, text: str) -> list[str]:
    try:
        tree = ast.parse(text)
    except SyntaxError:
        return []
    findings: set[int] = set()

    def visit(node: ast.AST, in_loop: bool) -> None:
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)) and in_loop:
            return
        if isinstance(node, (ast.For, ast.AsyncFor, ast.While)):
            for child in ast.walk(node):
                if isinstance(child, ast.Call) and isinstance(child.func, ast.Attribute):
                    if child.func.attr not in PY_QUERY_METHODS:
                        continue
                    base = ast.unparse(child.func.value).lower()
                    if any(token in base for token in PY_DB_TOKENS):
                        findings.add(child.lineno)
            for statement in _loop_body(node):
                visit(statement, True)
            return
        for child in ast.iter_child_nodes(node):
            visit(child, in_loop)

    visit(tree, False)
    return [f"{path}:{line}: database query inside loop" for line in sorted(findings)]


def _brace_blocks(text: str, loop_re: re.Pattern[str]) -> list[tuple[int, str]]:
    blocks: list[tuple[int, str]] = []
    for match in loop_re.finditer(text):
        open_index = text.find("{", match.start(), match.end())
        if open_index < 0:
            continue
        depth = 0
        for index in range(open_index, len(text)):
            if text[index] == "{":
                depth += 1
            elif text[index] == "}":
                depth -= 1
                if depth == 0:
                    line = text.count("\n", 0, match.start()) + 1
                    blocks.append((line, text[open_index : index + 1]))
                    break
    return blocks


def _regex_loop_findings(
    path: Path,
    text: str,
    loop_re: re.Pattern[str],
    query_re: re.Pattern[str],
) -> list[str]:
    results: list[str] = []
    for loop_line, block in _brace_blocks(text, loop_re):
        for match in query_re.finditer(block):
            query_line = loop_line + block.count("\n", 0, match.start())
            results.append(
                f"{path}:{query_line}: database query inside loop (starts line {loop_line})"
            )
    return results


def scan(root: Path = ROOT) -> list[str]:
    findings: list[str] = []
    for path in sorted(root.rglob("*")):
        if not path.is_file() or path.suffix not in {".py", ".rs", ".dart"}:
            continue
        rel = path.relative_to(root)
        if _skip(rel):
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        shown = rel.as_posix()
        if path.suffix == ".py":
            findings.extend(_python_loop_findings(Path(shown), text))
        elif path.suffix == ".rs":
            findings.extend(_regex_loop_findings(Path(shown), text, RUST_LOOP_RE, RUST_QUERY_RE))
        else:
            findings.extend(_regex_loop_findings(Path(shown), text, DART_LOOP_RE, DART_QUERY_RE))
    return findings


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    findings = scan(args.root)
    if findings:
        for finding in findings:
            print(f"n-plus-one: {finding}", file=sys.stderr)
        return 1
    print("No N+1 query loops detected")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
