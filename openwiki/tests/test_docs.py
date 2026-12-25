from __future__ import annotations

import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WIKI_ROOT = ROOT / "openwiki"
LINK_RE = re.compile(r"\[[^\]]*\]\(([^)]+)\)")
FENCED_CODE_RE = re.compile(r"```.*?```", re.DOTALL)


def _markdown_pages() -> list[Path]:
    return sorted(path for path in WIKI_ROOT.rglob("*.md") if ".claims" not in path.parts)


class OpenWikiDocsTest(unittest.TestCase):
    def test_internal_markdown_links_resolve(self) -> None:
        broken: list[str] = []
        for page in _markdown_pages():
            text = FENCED_CODE_RE.sub("", page.read_text(encoding="utf-8"))
            for raw_target in LINK_RE.findall(text):
                target = raw_target.strip().split()[0]
                if target.startswith(("#", "http://", "https://", "mailto:")):
                    continue
                path_part = target.split("#", 1)[0]
                if not path_part:
                    continue
                destination = (page.parent / path_part).resolve()
                if destination.is_dir() or path_part.endswith("/"):
                    destination = destination / "index.md"
                if not destination.exists():
                    broken.append(f"{page.relative_to(ROOT)} -> {raw_target}")
        self.assertEqual(broken, [], "Broken OpenWiki links:\n" + "\n".join(broken))

    def test_pages_have_single_top_level_heading(self) -> None:
        problems: list[str] = []
        for page in _markdown_pages():
            text = FENCED_CODE_RE.sub("", page.read_text(encoding="utf-8"))
            headings = re.findall(r"^#\s+.+$", text, re.MULTILINE)
            if page.name == "index.md":
                if not headings:
                    problems.append(f"{page.relative_to(ROOT)} has no H1 heading")
            elif len(headings) != 1:
                problems.append(f"{page.relative_to(ROOT)} has {len(headings)} H1 headings")
        self.assertEqual(problems, [], "\n".join(problems))

    def test_page_manifest_and_claims_are_consistent(self) -> None:
        manifest = json.loads((WIKI_ROOT / ".page-manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest.get("schemaVersion"), 1)
        pages = manifest.get("pages")
        self.assertIsInstance(pages, dict)
        for page_path in pages:
            self.assertTrue(
                (ROOT / page_path.lstrip("/")).is_file(),
                f"manifest references missing page {page_path}",
            )
        claim_files = sorted((WIKI_ROOT / ".claims").rglob("*.json"))
        self.assertGreater(len(claim_files), 0)
        for claim_file in claim_files:
            payload = json.loads(claim_file.read_text(encoding="utf-8"))
            self.assertEqual(payload.get("schemaVersion"), 1, str(claim_file))
            claims = payload.get("claims")
            self.assertIsInstance(claims, list, str(claim_file))
            for claim in claims:
                self.assertTrue(claim.get("id"))
                self.assertTrue(claim.get("statement"))
                self.assertIsInstance(claim.get("evidence"), list)

    def test_mkdocs_site_configuration_points_at_openwiki(self) -> None:
        config = (ROOT / "mkdocs.yml").read_text(encoding="utf-8")
        self.assertRegex(config, r"(?m)^docs_dir:\s*openwiki\s*$")
        self.assertRegex(config, r"(?m)^site_dir:\s*dist/openwiki\s*$")
        requirements = (ROOT / "requirements-docs.txt").read_text(encoding="utf-8")
        self.assertRegex(requirements, r"(?m)^zensical==\d")


if __name__ == "__main__":
    unittest.main()
