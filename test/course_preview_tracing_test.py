from __future__ import annotations

import json
import re
import sys
import tempfile
import threading
import unittest
import urllib.request
from pathlib import Path

_ROOT = Path(__file__).resolve().parents[1]
_SERVICE = _ROOT / "tool" / "course_preview_service"
if str(_SERVICE) not in sys.path:
    sys.path.insert(0, str(_SERVICE))
_TEST_DIR = Path(__file__).resolve().parent
if str(_TEST_DIR) not in sys.path:
    sys.path.insert(0, str(_TEST_DIR))

from src.backend.course_preview.server import create_server
from src.backend.course_preview.store import PreviewStore
from course_preview_test import sample_section


class PreviewRequestIdTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        store = PreviewStore(self.tmp.name)
        store.publish(sample_section())
        self.server = create_server("127.0.0.1", 0, store, public_base="")
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.base = f"http://127.0.0.1:{self.server.server_address[1]}"
        self.addCleanup(self._stop)

    def _stop(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=3)

    def test_echoes_valid_request_id_and_generates_one_when_missing(self) -> None:
        request = urllib.request.Request(
            f"{self.base}/healthz",
            headers={"X-Request-ID": "trace-abc-123"},
        )
        with urllib.request.urlopen(request, timeout=5) as response:
            self.assertEqual(response.headers["X-Request-ID"], "trace-abc-123")
            self.assertEqual(json.load(response), {"ok": True})

        with urllib.request.urlopen(f"{self.base}/healthz", timeout=5) as response:
            generated = response.headers["X-Request-ID"]
        self.assertRegex(generated, r"^[0-9a-f]{16}$")

    def test_rejects_untrusted_request_id_values(self) -> None:
        request = urllib.request.Request(
            f"{self.base}/healthz",
            headers={"X-Request-ID": "bad value;injected"},
        )
        with urllib.request.urlopen(request, timeout=5) as response:
            generated = response.headers["X-Request-ID"]
        self.assertTrue(re.fullmatch(r"[0-9a-f]{16}", generated))


if __name__ == "__main__":
    unittest.main()
