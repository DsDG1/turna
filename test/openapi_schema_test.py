from __future__ import annotations

import unittest
from pathlib import Path
from typing import Any

import yaml

ROOT = Path(__file__).resolve().parents[1]
SPEC = ROOT / "spec/openapi.yaml"


def _resolve_pointer(document: dict[str, Any], pointer: str) -> Any:
    if not pointer.startswith("#/"):
        return None
    node: Any = document
    for part in pointer[2:].split("/"):
        if not isinstance(node, dict) or part not in node:
            return None
        node = node[part]
    return node


def _iter_refs(node: Any) -> list[str]:
    refs: list[str] = []
    if isinstance(node, dict):
        ref = node.get("$ref")
        if isinstance(ref, str):
            refs.append(ref)
        for value in node.values():
            refs.extend(_iter_refs(value))
    elif isinstance(node, list):
        for value in node:
            refs.extend(_iter_refs(value))
    return refs


class OpenApiSpecTest(unittest.TestCase):
    def test_spec_is_valid_openapi_and_refs_resolve(self) -> None:
        document = yaml.safe_load(SPEC.read_text(encoding="utf-8"))
        self.assertIsInstance(document, dict)
        self.assertTrue(str(document["openapi"]).startswith("3."))
        self.assertIn("paths", document)
        self.assertIn("/healthz", document["paths"])
        self.assertIn("/api/feedback", document["paths"])
        self.assertIn("/p/{previewId}/feedback", document["paths"])
        for ref in _iter_refs(document):
            self.assertIsNotNone(_resolve_pointer(document, ref), f"unresolved $ref {ref}")

    def test_feedback_schemas_document_required_fields(self) -> None:
        document = yaml.safe_load(SPEC.read_text(encoding="utf-8"))
        schemas = document["components"]["schemas"]
        self.assertIn("comment", schemas["FeedbackCreate"]["required"])
        self.assertIn("message", schemas["FeedbackForm"]["required"])
        for field in ("id", "section_id", "lesson_id", "comment", "created_at"):
            self.assertIn(field, schemas["FeedbackItem"]["required"])


if __name__ == "__main__":
    unittest.main()
