#!/usr/bin/env python3
"""Run a lightweight DAST smoke suite against a built static site directory.

Starts a local HTTP server on an ephemeral port and probes the running site for
common deployment mistakes: exposed dotfiles/secrets, path traversal, reflected
XSS, and unsupported HTTP methods. Intended for the built OpenWiki site in CI
and as a fast local pre-deploy check.
"""

from __future__ import annotations

import argparse
import functools
import http.server
import sys
import threading
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SENSITIVE_PATHS = (
    "/.env",
    "/.git/config",
    "/../pubspec.yaml",
    "/%2e%2e/pubspec.yaml",
    "/%2e%2e/%2e%2e/etc/passwd",
    "/mkdocs.yml",
)
SECRET_MARKERS = (
    "DATABASE_URL=",
    "API_KEY=",
    "[core]",
    "PyYAML==",
    "root:",
    "name: turna",
)
XSS_PAYLOAD = "<script>alert(1)</script>"


@dataclass(frozen=True)
class ProbeResult:
    name: str
    ok: bool
    detail: str


class _QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, format: str, *args: object) -> None:
        return


def _request(base_url: str, path: str, method: str = "GET") -> tuple[int, str, str]:
    url = urllib.parse.urljoin(base_url, path)
    request = urllib.request.Request(url, method=method)
    try:
        with urllib.request.urlopen(request, timeout=10) as response:
            body = response.read().decode("utf-8", errors="replace")
            return response.status, response.headers.get("Content-Type", ""), body
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", errors="replace")
        return exc.code, exc.headers.get("Content-Type", "") if exc.headers else "", body


def scan_site(root: Path) -> list[ProbeResult]:
    handler = functools.partial(_QuietHandler, directory=str(root))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base_url = f"http://127.0.0.1:{server.server_address[1]}/"
    results: list[ProbeResult] = []
    try:
        status, content_type, body = _request(base_url, "/")
        ok_index = status == 200 and "text/html" in content_type and "<html" in body.lower()
        results.append(ProbeResult("/", ok_index, f"status={status} content-type={content_type}"))

        for path in SENSITIVE_PATHS:
            status, _, body = _request(base_url, path)
            leaked = status == 200 and any(marker in body for marker in SECRET_MARKERS)
            results.append(
                ProbeResult(
                    f"sensitive {path}",
                    not leaked,
                    f"status={status} leaked={leaked}",
                )
            )

        status, _, body = _request(base_url, f"/?q={urllib.parse.quote(XSS_PAYLOAD)}")
        reflected = XSS_PAYLOAD in body
        results.append(
            ProbeResult("reflected-xss", not reflected, f"status={status} reflected={reflected}")
        )

        for method in ("TRACE", "DELETE"):
            status, _, _ = _request(base_url, "/", method=method)
            results.append(ProbeResult(f"method {method}", status >= 400, f"status={status}"))
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
    return results


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=ROOT / "dist/openwiki",
        help="Built static site directory to serve and probe",
    )
    args = parser.parse_args(argv)
    root = args.root.resolve()
    if not root.is_dir():
        print(f"dast-smoke: site directory not found: {root}", file=sys.stderr)
        return 2
    results = scan_site(root)
    failures = [result for result in results if not result.ok]
    for result in results:
        marker = "ok" if result.ok else "FAIL"
        print(f"[{marker}] {result.name}: {result.detail}")
    if failures:
        print(f"dast-smoke: {len(failures)} probe(s) failed", file=sys.stderr)
        return 1
    print("dast-smoke: all probes passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
