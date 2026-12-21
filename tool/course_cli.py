#!/usr/bin/env python3
"""Command-line toolchain for producing and validating Turna course content.

Subcommands:
  validate        Run the Python equivalent of Dart's course_validator.
                  Supports --format text|json (json for GUI/CI). Enforces
                  scale ceilings: max 60 units/section, 40 lessons/unit.
  export-csv      Export vocab / expressions / grammar_points to CSV.
  import-csv      Import vocab / expressions / grammar_points from CSV.
  lint            Find content quality problems (empty fields, missing audio,
                  dangling references, unknown tags).
  audio-manifest  Emit a CSV of all referenced audio assets and their status.
  diff            Compare two course directories and list changed IDs.

All commands default to the course directory named by
`assets/courses/manifest.json` (the course the app actually ships) and can be
overridden with `--course-dir`.
"""

from __future__ import annotations

import argparse
import contextlib
import csv
import json
import math
import os
import sys
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from course_pedagogy import LEVEL_RULES, evaluate_lesson_pedagogy

REPO_ROOT = Path(__file__).resolve().parent.parent


def _packed_course_dir() -> Path:
    """The course dir the app ships, per the language manifest.

    Follows `assets/courses/manifest.json` so the default target never drifts
    from what is actually bundled. Falls back to the NouveauTurkish directory
    when the manifest is missing or malformed.
    """
    manifest = REPO_ROOT / "assets" / "courses" / "manifest.json"
    dir_name = "nouveau-turkish"
    try:
        with manifest.open("r", encoding="utf-8") as f:
            for lang in json.load(f).get("languages", []):
                if lang.get("dir"):
                    dir_name = str(lang["dir"])
                    break
    except (OSError, ValueError, KeyError):
        pass
    return Path("assets") / "courses" / dir_name


DEFAULT_COURSE_DIR = _packed_course_dir()
SOUNDS_DIR = Path("assets/sounds")

# Design-contract limits (must match lib/courses/course_validator.dart).
MAX_UNITS_PER_SECTION = 60
MAX_LESSONS_PER_UNIT = 40

ALLOWED_TAGS = {
    "pronoun",
    "greeting",
    "verb",
    "noun",
    "animal",
    "color",
    "number",
    "emotion",
    "nature",
    "travel",
    "food",
    "family",
    "question",
    "particle",
    "adjective",
    "adverb",
}

# Closed POS tag set for vocab words. Mirror of the GUI-side single source of
# truth ``tool/gui/src/backend/experience/pos_constants.py`` (POS_TAGS), which
# itself mirrors ``lib/domain/course/pos_tag.dart`` — course_cli must stay
# importable without the GUI package, so the set is duplicated here and kept
# in sync by test_resource_pos.py.
POS_TAGS = frozenset(
    {
        "noun",
        "verb",
        "adjective",
        "adverb",
        "pronoun",
        "preposition",
        "conjunction",
        "interjection",
        "numeral",
        "determiner",
    }
)


# --------------------------------------------------------------------------- #
# Loading and normalisation helpers
# --------------------------------------------------------------------------- #


def load_json(path: Path) -> Any:
    with path.open("r", encoding="utf-8") as f:
        return json.load(f)


def save_json(path: Path, data: Any) -> None:
    """Write JSON to ``path`` atomically.

    Writes to a sibling ``.tmp`` file, fsyncs it, then ``os.replace``s it
    into place. This means a crash (power loss, OOM kill, disk-full) can
    never leave a truncated JSON file at ``path`` — the destination is
    only touched atomically by the rename. Previously a crash mid-write
    could corrupt the file and the loader would then refuse to load the
    whole course. (P7/B24)

    On filesystems where ``os.replace`` is atomic (POSIX, and NTFS since
    Python 3.3), this gives full crash durability for the file content.
    The parent-directory fsync is skipped because it's expensive and the
    worst case is a renamed-in file that survives a journal replay.
    """
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    with tmp.open("w", encoding="utf-8") as f:
        json.dump(data, f, indent=2, ensure_ascii=False)
        f.write("\n")
        f.flush()
        # fsync may be unavailable on some platforms / in tests; the
        # atomic rename still protects against the most common truncation case.
        with contextlib.suppress(OSError):
            os.fsync(f.fileno())
    os.replace(tmp, path)


def load_vocab(course_dir: Path) -> list[dict[str, Any]]:
    data = load_json(course_dir / "vocab.json")
    return list(data.get("words", []))


def load_expressions(course_dir: Path) -> list[dict[str, Any]]:
    data = load_json(course_dir / "expressions.json")
    return list(data.get("expressions", []) or [])


def load_grammar_points(course_dir: Path) -> list[dict[str, Any]]:
    data = load_json(course_dir / "grammar_points.json")
    return list(data.get("grammarPoints", []))


def load_index(course_dir: Path) -> dict[str, Any]:
    return load_json(course_dir / "index.json")


def load_sections(course_dir: Path) -> list[tuple[str, dict[str, Any]]]:
    """Return list of (section_id, section_data) for every section in index.

    Skips entries missing ``id`` or ``file`` (corrupt index) instead of
    raising ``KeyError`` and aborting the whole load. (M17)
    """
    index = load_index(course_dir)
    sections: list[tuple[str, dict[str, Any]]] = []
    for entry in index.get("sections", []):
        if not isinstance(entry, dict):
            continue
        sid = entry.get("id")
        section_file_rel = entry.get("file")
        if not sid or not section_file_rel:
            continue
        section_file = course_dir / section_file_rel
        sections.append((sid, load_json(section_file)))
    return sections


def normalize_flat_lesson(lesson: dict[str, Any]) -> None:
    """Match Dart _normalizeLesson: questions -> single default stage."""
    content = lesson.get("content")
    if not isinstance(content, dict):
        return
    has_stages = "stages" in content
    has_questions = "questions" in content
    if not has_questions:
        return
    if has_stages:
        raise ValueError(f'Lesson {lesson.get("id")} declares both "stages" and "questions"')
    questions = content.pop("questions")
    lesson_name = lesson.get("name", "Practice")
    content["stages"] = [
        {
            "id": "stage-default",
            "name": lesson_name,
            "items": questions,
        }
    ]


def normalize_section(section: dict[str, Any]) -> None:
    """Apply flat-lesson normalization to every lesson in the section."""
    for unit in section.get("units", []):
        for lesson in unit.get("lessons", []):
            normalize_flat_lesson(lesson)


# --------------------------------------------------------------------------- #
# Reference collection
# --------------------------------------------------------------------------- #


def collect_word_ids(obj: Any) -> set[str]:
    ids: set[str] = set()
    if isinstance(obj, dict):
        if obj.get("runtimeType") == "showWord" and "wordId" in obj:
            ids.add(obj["wordId"])
        if obj.get("runtimeType") == "terms":
            for term in obj.get("items") or []:
                if isinstance(term, dict) and term.get("wordId"):
                    ids.add(term["wordId"])
        if "linkedWordIds" in obj:
            ids.update(obj["linkedWordIds"])
        if "wordFormMap" in obj and isinstance(obj["wordFormMap"], dict):
            ids.update(value for value in obj["wordFormMap"].values() if isinstance(value, str))
        for value in obj.values():
            ids.update(collect_word_ids(value))
    elif isinstance(obj, list):
        for item in obj:
            ids.update(collect_word_ids(item))
    return ids


def collect_expression_ids(obj: Any) -> set[str]:
    ids: set[str] = set()
    if isinstance(obj, dict):
        if obj.get("runtimeType") == "showExpression" and "expressionId" in obj:
            ids.add(obj["expressionId"])
        # showWord may carry an optional expressionId (same field name)
        if "expressionId" in obj and isinstance(obj["expressionId"], str):
            ids.add(obj["expressionId"])
        if "linkedExpressionIds" in obj:
            ids.update(obj["linkedExpressionIds"])
        if "exampleExpressionIds" in obj:
            ids.update(obj["exampleExpressionIds"])
        for value in obj.values():
            ids.update(collect_expression_ids(value))
    elif isinstance(obj, list):
        for item in obj:
            ids.update(collect_expression_ids(item))
    return ids


def collect_grammar_point_ids(obj: Any) -> set[str]:
    ids: set[str] = set()
    if isinstance(obj, dict):
        if "grammarPointId" in obj and isinstance(obj["grammarPointId"], str):
            ids.add(obj["grammarPointId"])
        if "linkedGrammarPointIds" in obj:
            ids.update(obj["linkedGrammarPointIds"])
        for value in obj.values():
            ids.update(collect_grammar_point_ids(value))
    elif isinstance(obj, list):
        for item in obj:
            ids.update(collect_grammar_point_ids(item))
    return ids


#: Media refs with this prefix resolve inside the app's Anki import dir
#: (``anki://<importId>/<file>``), not the desktop repo — audio rules skip
#: them (no bundled file to check, and anki cards legitimately appear outside
#: listening lessons).
ANKI_MEDIA_PREFIX = "anki://"
TURNAPACK_MEDIA_PREFIX = "turnapack://"


def _is_external_audio_ref(asset: str) -> bool:
    """Protocol refs resolved by the app, not by a file in this checkout."""
    normalized = asset.replace("\\", "/").strip()
    return normalized.startswith(ANKI_MEDIA_PREFIX) or normalized.startswith(TURNAPACK_MEDIA_PREFIX)


def _unsafe_media_relative(relative: str) -> bool:
    parts = relative.split("/")
    if not relative or any(part in {"", ".", ".."} for part in parts):
        return True
    return ":" in relative or relative.startswith("/") or relative.startswith("media/")


def collect_audio_assets(obj: Any) -> set[str]:
    assets: set[str] = set()
    if isinstance(obj, dict):
        if "audioAsset" in obj and isinstance(obj["audioAsset"], str):
            assets.add(obj["audioAsset"])
        # ankiCard / ankiHtmlCard / multipleChoice / fillBlank carry lists of
        # prompt-side media refs (possibly anki:// protocol refs).
        if "audioAssets" in obj and isinstance(obj["audioAssets"], list):
            assets.update(a for a in obj["audioAssets"] if isinstance(a, str))
        for value in obj.values():
            assets.update(collect_audio_assets(value))
    elif isinstance(obj, list):
        for item in obj:
            assets.update(collect_audio_assets(item))
    return assets


def is_listening_lesson(lesson: dict[str, Any], content: dict[str, Any]) -> bool:
    """True if this lesson is a listening lesson.

    Listening lessons bundle MP3 assets for their prompts; other lessons rely
    on runtime TTS for word/expression pronunciation. A lesson is listening if
    it is tagged ``template``/``type == "listening"`` or carries
    ``listeningPhases`` (the canonical structural discriminator is ``template``,
    but hand-authored JSON in the wild may set only ``type``).
    """
    return (
        lesson.get("template") == "listening"
        or lesson.get("type") == "listening"
        or bool(content.get("listeningPhases"))
    )


# --------------------------------------------------------------------------- #
# Problem dataclass for lint / validate
# --------------------------------------------------------------------------- #


@dataclass(frozen=True)
class Problem:
    level: str  # 'error' | 'warning'
    message: str
    path: str = ""  # optional machine-readable locator (file / id path)

    def to_dict(self) -> dict[str, str]:
        return {
            "level": self.level,
            "message": self.message,
            "path": self.path,
        }


class CourseValidationError(Exception):
    def __init__(self, problems: list[Problem]) -> None:
        self.problems = problems


# --------------------------------------------------------------------------- #
# Validation
# --------------------------------------------------------------------------- #


def _validate_course(course_dir: Path) -> list[Problem]:
    """Run the Python equivalent of Dart's validateCourse."""
    problems: list[Problem] = []

    vocab = load_vocab(course_dir)
    expressions = load_expressions(course_dir)
    grammar_points = load_grammar_points(course_dir)
    vocab_ids = {w["id"] for w in vocab}
    expression_ids = {e["id"] for e in expressions}
    grammar_ids = {g["id"] for g in grammar_points}

    # Validate vocab/expressions/grammar id uniqueness up front.
    for name, entries in [
        ("vocab", vocab),
        ("expressions", expressions),
        ("grammar_points", grammar_points),
    ]:
        seen: set[str] = set()
        for entry in entries:
            eid = entry.get("id", "")
            if not eid:
                problems.append(Problem("error", f"{name} entry has empty id"))
            elif eid in seen:
                problems.append(Problem("error", f"Duplicate {name} id: {eid}"))
            else:
                seen.add(eid)

    # Grammar point exampleExpressionIds must resolve.
    for gp in grammar_points:
        for eid in gp.get("exampleExpressionIds", []):
            if eid and eid not in expression_ids:
                problems.append(
                    Problem(
                        "error",
                        f"Grammar point {gp.get('id')} references missing expressionId {eid}",
                    )
                )

    sections = load_sections(course_dir)
    section_ids: set[str] = set()
    unit_ids: set[str] = set()
    lesson_ids: set[str] = set()

    for section_id, section in sections:
        try:
            normalize_section(section)
        except ValueError as exc:
            problems.append(Problem("error", str(exc)))
            continue

        sid = section.get("id", "")
        if not sid:
            problems.append(Problem("error", "Section has empty id"))
        elif sid in section_ids:
            problems.append(Problem("error", f"Duplicate section id: {sid}"))
        else:
            section_ids.add(sid)

        if sid != section_id:
            problems.append(
                Problem(
                    "error",
                    f"Section file id mismatch: index says {section_id}, file says {sid}",
                )
            )

        units = section.get("units", [])
        if len(units) > MAX_UNITS_PER_SECTION:
            problems.append(
                Problem(
                    "error",
                    f"Section {sid} has {len(units)} units (max {MAX_UNITS_PER_SECTION}).",
                    path=f"section:{sid}",
                )
            )

        local_unit_ids: set[str] = set()
        for unit in units:
            uid = unit.get("id", "")
            if not uid:
                problems.append(Problem("error", f"Unit in section {sid} has empty id"))
            elif uid in unit_ids:
                problems.append(Problem("error", f"Duplicate unit id: {uid}"))
            elif uid in local_unit_ids:
                problems.append(
                    Problem(
                        "error",
                        f"Duplicate unit id: {uid} (within section {sid})",
                    )
                )
            else:
                unit_ids.add(uid)
                local_unit_ids.add(uid)

            lessons = unit.get("lessons", [])
            if len(lessons) > MAX_LESSONS_PER_UNIT:
                problems.append(
                    Problem(
                        "error",
                        f"Unit {uid} has {len(lessons)} lessons (max {MAX_LESSONS_PER_UNIT}).",
                        path=f"section:{sid}/unit:{uid}",
                    )
                )

            local_lesson_ids: set[str] = set()
            for lesson in lessons:
                lid = lesson.get("id", "")
                if not lid:
                    problems.append(
                        Problem(
                            "error",
                            f"Lesson in unit {uid} has empty id",
                        )
                    )
                elif lid in lesson_ids:
                    problems.append(Problem("error", f"Duplicate lesson id: {lid}"))
                elif lid in local_lesson_ids:
                    problems.append(
                        Problem(
                            "error",
                            f"Duplicate lesson id: {lid} (within unit {uid})",
                        )
                    )
                else:
                    lesson_ids.add(lid)
                    local_lesson_ids.add(lid)

                _validate_lesson(lesson, vocab_ids, expression_ids, grammar_ids, problems)

    for kind, entries in (("word", vocab), ("expression", expressions)):
        for entry in entries:
            entry_id = entry.get("id", "<unknown>")
            level = entry.get("level")
            if level is not None and level not in LEVEL_RULES:
                problems.append(Problem("error", f"{kind} {entry_id} has unknown level {level!r}"))
            goal = entry.get("learningGoal", "production")
            if goal not in {"recognition", "production"}:
                problems.append(
                    Problem(
                        "error",
                        f"{kind} {entry_id} learningGoal must be recognition or production",
                    )
                )
            introduced = entry.get("introducedInLessonId")
            if introduced is not None and introduced not in lesson_ids:
                problems.append(
                    Problem(
                        "error",
                        f"{kind} {entry_id} has unknown introducedInLessonId {introduced}",
                    )
                )

    return problems


def _validate_lesson(
    lesson: dict[str, Any],
    vocab_ids: set[str],
    expression_ids: set[str],
    grammar_ids: set[str],
    problems: list[Problem],
) -> None:
    lid = lesson.get("id", "<unknown>")
    content = lesson.get("content", {})
    template = lesson.get("template", "legacy")

    stages = content.get("stages", [])
    sub_lessons = content.get("subLessons", [])
    listening_phases = content.get("listeningPhases", [])
    reading_passage = content.get("readingPassage") or content.get("passage")
    has_reading = bool(reading_passage) or bool(
        isinstance(reading_passage, list) and reading_passage
    )

    has_stages = bool(stages)
    has_sub_lessons = bool(sub_lessons)
    has_listening = bool(listening_phases)
    has_pages = bool(content.get("pages"))

    # Template / content shape consistency.
    if template == "guide":
        if not has_pages:
            problems.append(Problem("error", f"Lesson {lid} uses template guide but has no pages"))
            return
        if has_stages or has_sub_lessons or has_listening:
            problems.append(
                Problem(
                    "error",
                    f"Guide lesson {lid} must contain only ungraded pages",
                )
            )
    elif template in ("intro", "practice"):
        if not has_sub_lessons:
            problems.append(
                Problem(
                    "error",
                    f"Lesson {lid} uses template {template} but has no subLessons",
                )
            )
            return
    elif template == "listening":
        if not has_listening:
            problems.append(
                Problem(
                    "error",
                    f"Lesson {lid} uses template listening but has no listeningPhases",
                )
            )
            return
    elif template == "dialogue":
        if not isinstance(content.get("dialogueScene"), dict) or not has_stages:
            problems.append(
                Problem(
                    "error",
                    f"Lesson {lid} uses template dialogue but needs both dialogueScene and stages",
                )
            )
            return
    elif template == "reading":
        if not has_reading:
            problems.append(
                Problem(
                    "error",
                    f"Lesson {lid} uses template reading but has no readingPassage",
                )
            )
            return
    elif template == "mastery":
        if not has_stages:
            problems.append(
                Problem(
                    "error",
                    f"Lesson {lid} uses template mastery but has no stages",
                )
            )
            return
        if len(stages) > 1:
            problems.append(
                Problem(
                    "error",
                    f"Lesson {lid} uses template mastery and should have a "
                    f"single stage, but has {len(stages)}",
                )
            )
    elif (
        template in ("legacy", "review")
        and not has_stages
        and not has_sub_lessons
        and not has_listening
    ):
        problems.append(
            Problem(
                "error",
                f"Lesson {lid} has no stages, subLessons, or listeningPhases",
            )
        )
        return

    if isinstance(reading_passage, dict):
        for word_id in collect_word_ids(reading_passage):
            if word_id not in vocab_ids:
                problems.append(
                    Problem(
                        "error",
                        f"Lesson {lid} readingPassage references missing wordId {word_id}",
                    )
                )
        form_map = reading_passage.get("wordFormMap", {})
        if not isinstance(form_map, dict) or any(
            not isinstance(key, str)
            or not key.strip()
            or not isinstance(value, str)
            or not value.strip()
            for key, value in form_map.items()
        ):
            problems.append(
                Problem(
                    "error",
                    f"Lesson {lid} readingPassage wordFormMap must map non-empty surface forms to word ids",
                )
            )

    if has_stages:
        _validate_stages(lid, stages, vocab_ids, expression_ids, problems)
    if has_pages:
        _validate_guide_pages(lid, content["pages"], vocab_ids, problems)
    if has_sub_lessons:
        _validate_sub_lessons(lid, sub_lessons, vocab_ids, expression_ids, problems)
    if has_listening:
        _validate_listening_phases(lid, listening_phases, vocab_ids, expression_ids, problems)

    # Check grammar point links on interactions anywhere in the lesson.
    for gp_id in collect_grammar_point_ids(content):
        if gp_id and gp_id not in grammar_ids:
            problems.append(
                Problem(
                    "error",
                    f"Lesson {lid} references missing grammarPointId {gp_id}",
                )
            )

    if template == "dialogue":
        _validate_dialogue_scene(lesson, problems)
    if content.get("reviewPolicy") is not None:
        _validate_review_policy(lesson, problems)


_REVIEW_POOL_TYPES = {
    "multipleChoice",
    "multiSelect",
    "fillBlank",
    "translateSentence",
    "listenAndPick",
    "typeTheWord",
    "reorderSentence",
    "readingMcq",
    "readingTrueFalse",
    "readingShortAnswer",
    "readAloud",
}


def _validate_guide_pages(
    lesson_id: str,
    pages: Any,
    vocab_ids: set[str],
    problems: list[Problem],
) -> None:
    if not isinstance(pages, list):
        problems.append(Problem("error", f"Guide lesson {lesson_id} pages must be a list"))
        return
    page_ids: set[str] = set()
    block_ids: set[str] = set()
    for page in pages:
        if not isinstance(page, dict):
            problems.append(Problem("error", f"Guide lesson {lesson_id} has an invalid page"))
            continue
        page_id = str(page.get("id") or "")
        if not page_id:
            problems.append(
                Problem("error", f"Guide lesson {lesson_id} has a page with an empty id")
            )
        elif page_id in page_ids:
            problems.append(Problem("error", f"Duplicate guide page id {page_id} in {lesson_id}"))
        page_ids.add(page_id)
        if not str(page.get("title") or "").strip():
            problems.append(Problem("error", f"Guide page {page_id} has an empty title"))
        blocks = page.get("blocks")
        if not isinstance(blocks, list) or not blocks:
            problems.append(Problem("error", f"Guide page {page_id} has no blocks"))
            continue
        if page.get("nextSubLessonId") is not None and page.get("nextLessonId") is None:
            problems.append(
                Problem(
                    "error",
                    f"Guide page {page_id} has nextSubLessonId without nextLessonId",
                )
            )
        for block in blocks:
            if not isinstance(block, dict):
                problems.append(Problem("error", f"Guide page {page_id} has an invalid block"))
                continue
            block_id = str(block.get("id") or "")
            if not block_id:
                problems.append(
                    Problem("error", f"Guide page {page_id} has a block with an empty id")
                )
            elif block_id in block_ids:
                problems.append(
                    Problem("error", f"Duplicate guide block id {block_id} in {lesson_id}")
                )
            block_ids.add(block_id)
            runtime_type = block.get("runtimeType")
            if runtime_type == "text":
                if not str(block.get("body") or "").strip():
                    problems.append(
                        Problem("error", f"Guide text block {block_id} has an empty body")
                    )
            elif runtime_type == "terms":
                items = block.get("items")
                if not isinstance(items, list) or not items:
                    problems.append(Problem("error", f"Guide terms block {block_id} has no items"))
                    continue
                for term in items:
                    if not isinstance(term, dict) or not str(term.get("text") or "").strip():
                        problems.append(
                            Problem("error", f"Guide terms block {block_id} has an empty term")
                        )
                        continue
                    word_id = term.get("wordId")
                    if word_id is not None and word_id not in vocab_ids:
                        problems.append(
                            Problem(
                                "error",
                                f"Guide term {term['text']} references missing wordId {word_id}",
                            )
                        )
            elif runtime_type == "classification":
                categories = block.get("categories")
                cards = block.get("cards")
                if not isinstance(categories, list) or len(categories) < 2:
                    problems.append(
                        Problem(
                            "error",
                            f"Guide classification {block_id} needs at least two categories",
                        )
                    )
                    categories = []
                if not isinstance(cards, list) or not cards:
                    problems.append(
                        Problem("error", f"Guide classification {block_id} has no cards")
                    )
                    cards = []
                category_ids: set[str] = set()
                for category in categories:
                    if not isinstance(category, dict):
                        continue
                    category_id = str(category.get("id") or "")
                    if not category_id or not str(category.get("label") or "").strip():
                        problems.append(
                            Problem(
                                "error", f"Guide classification {block_id} has an invalid category"
                            )
                        )
                    elif category_id in category_ids:
                        problems.append(
                            Problem("error", f"Duplicate category id {category_id} in {block_id}")
                        )
                    category_ids.add(category_id)
                card_ids: set[str] = set()
                for card in cards:
                    if not isinstance(card, dict):
                        continue
                    card_id = str(card.get("id") or "")
                    if not card_id or not str(card.get("text") or "").strip():
                        problems.append(
                            Problem("error", f"Guide classification {block_id} has an invalid card")
                        )
                    elif card_id in card_ids:
                        problems.append(
                            Problem(
                                "error", f"Duplicate classification card id {card_id} in {block_id}"
                            )
                        )
                    card_ids.add(card_id)
                    category_id = str(card.get("categoryId") or "")
                    if category_id not in category_ids:
                        problems.append(
                            Problem(
                                "error",
                                f"Guide classification card {card_id} references missing category {category_id}",
                            )
                        )
            elif runtime_type == "suffixBuilder":
                examples = block.get("examples")
                if not isinstance(examples, list) or not examples:
                    problems.append(
                        Problem("error", f"Guide suffix builder {block_id} has no examples")
                    )
                    continue
                example_ids: set[str] = set()
                for example in examples:
                    if not isinstance(example, dict):
                        continue
                    example_id = str(example.get("id") or "")
                    if (
                        not example_id
                        or not str(example.get("root") or "").strip()
                        or not str(example.get("rootMeaning") or "").strip()
                    ):
                        problems.append(
                            Problem(
                                "error", f"Guide suffix builder {block_id} has an invalid example"
                            )
                        )
                    elif example_id in example_ids:
                        problems.append(
                            Problem(
                                "error", f"Duplicate suffix example id {example_id} in {block_id}"
                            )
                        )
                    example_ids.add(example_id)
                    steps = example.get("steps")
                    if not isinstance(steps, list) or not steps:
                        problems.append(
                            Problem("error", f"Guide suffix example {example_id} has no steps")
                        )
                        continue
                    for step in steps:
                        if not isinstance(step, dict) or any(
                            not str(step.get(key) or "").strip()
                            for key in ("suffix", "result", "meaning")
                        ):
                            problems.append(
                                Problem(
                                    "error",
                                    f"Guide suffix example {example_id} has an incomplete step",
                                )
                            )
            elif runtime_type == "wordOrder":
                tokens = block.get("tokens")
                if not isinstance(tokens, list) or not tokens:
                    problems.append(
                        Problem("error", f"Guide word order block {block_id} has no tokens")
                    )
                    continue
                token_ids: set[str] = set()
                has_optional = False
                for token in tokens:
                    if not isinstance(token, dict):
                        continue
                    token_id = str(token.get("id") or "")
                    if not token_id or any(
                        not str(token.get(key) or "").strip() for key in ("text", "role", "meaning")
                    ):
                        problems.append(
                            Problem(
                                "error", f"Guide word order block {block_id} has an invalid token"
                            )
                        )
                    elif token_id in token_ids:
                        problems.append(
                            Problem(
                                "error", f"Duplicate sentence token id {token_id} in {block_id}"
                            )
                        )
                    token_ids.add(token_id)
                    has_optional = has_optional or token.get("optional") is True
                if has_optional and not str(block.get("optionalToggleLabel") or "").strip():
                    problems.append(
                        Problem(
                            "error",
                            f"Guide word order block {block_id} has optional tokens but no optionalToggleLabel",
                        )
                    )
            else:
                problems.append(
                    Problem(
                        "error",
                        f"Guide block {block_id} has unknown runtimeType {runtime_type!r}",
                    )
                )


def _validate_dialogue_scene(lesson: dict[str, Any], problems: list[Problem]) -> None:
    lesson_id = lesson.get("id", "<unknown>")
    scene = lesson.get("content", {}).get("dialogueScene")
    if not isinstance(scene, dict):
        return
    scene_id = scene.get("id", "")
    if not str(scene_id).strip():
        problems.append(Problem("error", f"Dialogue lesson {lesson_id} has empty scene id"))

    characters: set[str] = set()
    for character in scene.get("characters", []):
        character_id = character.get("id", "")
        name = character.get("name", "")
        if not str(character_id).strip() or not str(name).strip():
            problems.append(
                Problem("error", f"Dialogue scene {scene_id} has character with empty id or name")
            )
        elif character_id in characters:
            problems.append(Problem("error", f"Duplicate dialogue character id: {character_id}"))
        else:
            characters.add(character_id)

    turns = scene.get("turns", [])
    if not turns:
        problems.append(Problem("error", f"Dialogue scene {scene_id} has no turns"))

    interactions = [
        item
        for stage in lesson.get("content", {}).get("stages", [])
        for item in stage.get("items", [])
    ]
    interaction_by_id: dict[str, dict[str, Any]] = {}
    for item in interactions:
        item_id = item.get("id", "")
        if not item_id:
            continue
        if item_id in interaction_by_id:
            problems.append(Problem("error", f"Dialogue interaction id {item_id} is not unique"))
        else:
            interaction_by_id[item_id] = item

    turn_ids: set[str] = set()
    referenced_ids: list[str] = []
    learner_turns = 0
    for turn in turns:
        turn_id = turn.get("id", "")
        speaker_id = turn.get("speakerId", "")
        if not str(turn_id).strip():
            problems.append(Problem("error", f"Dialogue scene {scene_id} has turn with empty id"))
        elif turn_id in turn_ids:
            problems.append(Problem("error", f"Duplicate dialogue turn id: {turn_id}"))
        else:
            turn_ids.add(turn_id)
        if speaker_id not in characters:
            problems.append(
                Problem(
                    "error", f"Dialogue turn {turn_id} references missing speakerId {speaker_id}"
                )
            )

        text = turn.get("text")
        interaction_id = turn.get("interactionId")
        has_text = text is not None
        has_interaction = interaction_id is not None
        if has_text == has_interaction:
            problems.append(
                Problem(
                    "error",
                    f"Dialogue turn {turn_id} must declare exactly one of text or interactionId",
                )
            )
            continue
        if has_text:
            if not str(text).strip():
                problems.append(Problem("error", f"Dialogue turn {turn_id} has empty text"))
            continue

        learner_turns += 1
        if interaction_id in referenced_ids:
            problems.append(
                Problem(
                    "error",
                    f"Dialogue interaction {interaction_id} is referenced by multiple turns",
                )
            )
        referenced_ids.append(interaction_id)
        item = interaction_by_id.get(interaction_id)
        if item is None:
            problems.append(
                Problem(
                    "error",
                    f"Dialogue turn {turn_id} references missing interactionId {interaction_id}",
                )
            )
        elif item.get("runtimeType") not in _REVIEW_POOL_TYPES:
            problems.append(
                Problem(
                    "error",
                    f"Dialogue turn {turn_id} references non-response interaction {interaction_id}",
                )
            )

    if learner_turns == 0:
        problems.append(
            Problem("error", f"Dialogue scene {scene_id} has no learner response turns")
        )
    for item in interactions:
        item_id = item.get("id", "")
        if item_id and item_id not in referenced_ids:
            problems.append(
                Problem("error", f"Dialogue interaction {item_id} is not referenced by a turn")
            )

    authored_ids = [item.get("id", "") for item in interactions]
    if len(referenced_ids) == len(authored_ids) and referenced_ids != authored_ids:
        problems.append(
            Problem("error", f"Dialogue learner turns must follow stage item order in {lesson_id}")
        )


def _validate_review_policy(lesson: dict[str, Any], problems: list[Problem]) -> None:
    lesson_id = lesson.get("id", "<unknown>")
    content = lesson.get("content", {})
    policy = content.get("reviewPolicy")
    if not isinstance(policy, dict):
        problems.append(Problem("error", f"Review lesson {lesson_id} has invalid reviewPolicy"))
        return
    if lesson.get("template", "legacy") != "review":
        problems.append(Problem("error", f"Lesson {lesson_id} has reviewPolicy but is not review"))
    if content.get("subLessons") or content.get("listeningPhases"):
        problems.append(
            Problem("error", f"Review lesson {lesson_id} reviewPolicy requires flat stages")
        )

    pool = [item for stage in content.get("stages", []) for item in stage.get("items", [])]
    min_items = policy.get("minItems")
    max_items = policy.get("maxItems")
    if not isinstance(min_items, int) or isinstance(min_items, bool):
        min_items = 0
    if not isinstance(max_items, int) or isinstance(max_items, bool):
        max_items = -1
    if min_items < 1 or max_items < min_items:
        problems.append(
            Problem("error", f"Review lesson {lesson_id} must use 1 <= minItems <= maxItems")
        )
    if max_items > len(pool):
        problems.append(
            Problem(
                "error",
                f"Review lesson {lesson_id} maxItems {max_items} exceeds pool size {len(pool)}",
            )
        )
    for item in pool:
        if item.get("runtimeType") not in _REVIEW_POOL_TYPES:
            problems.append(
                Problem(
                    "error",
                    f"Review lesson {lesson_id} pool contains non-gradable or imported item {item.get('id', '')}",
                )
            )

    weights = policy.get("typeWeights", {})
    if not isinstance(weights, dict):
        problems.append(Problem("error", f"Review lesson {lesson_id} has invalid typeWeights"))
        return
    for runtime_type, weight in weights.items():
        if runtime_type not in _REVIEW_POOL_TYPES:
            problems.append(
                Problem(
                    "error", f"Review lesson {lesson_id} has unsupported typeWeight {runtime_type}"
                )
            )
        if (
            not isinstance(weight, (int, float))
            or isinstance(weight, bool)
            or not math.isfinite(weight)
            or weight <= 0
        ):
            problems.append(
                Problem(
                    "error",
                    f"Review lesson {lesson_id} typeWeight {runtime_type} must be finite and greater than zero",
                )
            )


_INTERACTION_REQUIRED_FIELDS: dict[str, tuple[tuple[str, str, bool], ...]] = {
    "showWord": (("wordId", "string", True),),
    "multipleChoice": (
        ("prompt", "string", True),
        ("options", "string_list", True),
        ("correctIndex", "int", False),
    ),
    "multiSelect": (
        ("prompt", "string", True),
        ("options", "string_list", True),
        ("correctIndices", "int_list", True),
    ),
    "fillBlank": (("sentence", "string", True), ("answer", "string", True)),
    "translateSentence": (("source", "string", True), ("expected", "string", True)),
    "listenAndPick": (
        ("audioAsset", "string", True),
        ("prompt", "string", True),
        ("options", "string_list", True),
        ("correctIndex", "int", False),
    ),
    "typeTheWord": (
        ("audioAsset", "string", True),
        ("prompt", "string", True),
        ("expected", "string", True),
    ),
    "listenOnly": (),
    "reorderSentence": (
        ("scrambled", "string_list", True),
        ("correct", "string_list", True),
    ),
    "readingMcq": (
        ("prompt", "string", True),
        ("options", "string_list", True),
        ("correctIndex", "int", False),
    ),
    "readingTrueFalse": (
        ("statement", "string", True),
        ("answer", "bool", False),
    ),
    "readingShortAnswer": (
        ("prompt", "string", True),
        ("expectedAnswer", "string", True),
    ),
    "ankiCard": (("front", "string", True), ("back", "string", True)),
    "ankiHtmlCard": (
        ("frontHtml", "string", True),
        ("backHtml", "string", True),
        ("css", "string", False),
        ("mediaBasePath", "string", False),
    ),
    "imageRecall": (
        ("imageAssets", "string_list", True),
        ("answerText", "string", True),
    ),
    "dictation": (("audioAssets", "string_list", True), ("expected", "string", True)),
    "readAloud": (("targetText", "string", True),),
}

_INTERACTION_FIELD_KINDS = {
    "id": "string",
    "wordId": "string",
    "context": "string",
    "grammarPointId": "string",
    "expressionId": "string",
    "term": "string",
    "translation": "string",
    "pronunciation": "string",
    "audioAsset": "string",
    "imageAsset": "string",
    "example": "string",
    "prompt": "string",
    "options": "string_list",
    "correctIndex": "int",
    "correctIndices": "int_list",
    "minSelections": "int",
    "maxSelections": "int",
    "sentence": "string",
    "hint": "string",
    "choices": "string_list",
    "audioAssets": "string_list",
    "imageAssets": "string_list",
    "source": "string",
    "expected": "string",
    "acceptedAnswers": "string_list",
    "hints": "string_list",
    "transcript": "string",
    "scrambled": "string_list",
    "correct": "string_list",
    "statement": "string",
    "expectedAnswer": "string",
    "front": "string",
    "back": "string",
    "frontHtml": "string",
    "backHtml": "string",
    "css": "string",
    "mediaBasePath": "string",
    "allowJs": "bool",
    "sourceNoteId": "string",
    "sourceCardId": "string",
    "answerText": "string",
    "targetText": "string",
}


def _interaction_value_matches(value: Any, kind: str) -> bool:
    if kind == "string":
        return isinstance(value, str)
    if kind == "int":
        return type(value) is int
    if kind == "bool":
        return type(value) is bool
    if kind == "string_list":
        return isinstance(value, list) and all(isinstance(entry, str) for entry in value)
    if kind == "int_list":
        return isinstance(value, list) and all(type(entry) is int for entry in value)
    return False


def _validate_interaction(
    lesson_id: str,
    stage_id: str,
    item: Any,
    problems: list[Problem],
    context_prefix: str = "",
) -> None:
    prefix = f"{context_prefix} / " if context_prefix else ""
    if not isinstance(item, dict):
        problems.append(
            Problem(
                "error", f"{prefix}Item in stage {stage_id} (lesson {lesson_id}) must be an object"
            )
        )
        return
    runtime_type = item.get("runtimeType")
    item_id = item.get("id") or "<missing id>"
    location = f"{prefix}{runtime_type or 'Interaction'} {item_id} in stage {stage_id} (lesson {lesson_id})"
    if runtime_type not in _INTERACTION_REQUIRED_FIELDS:
        problems.append(Problem("error", f"{location} has Unknown runtimeType {runtime_type!r}"))
        return

    required = _INTERACTION_REQUIRED_FIELDS[runtime_type]
    required_names = {name for name, _kind, _non_empty in required}
    for name, kind, non_empty in required:
        if name not in item:
            problems.append(Problem("error", f"{location} is missing required field {name}"))
            continue
        value = item[name]
        if not _interaction_value_matches(value, kind):
            problems.append(Problem("error", f"{location} field {name} must be {kind}"))
        elif non_empty and (
            (isinstance(value, str) and not value.strip())
            or (isinstance(value, list) and not value)
        ):
            problems.append(Problem("error", f"{location} field {name} must not be empty"))

    for name, value in item.items():
        if name in required_names or name == "runtimeType":
            continue
        kind = _INTERACTION_FIELD_KINDS.get(name)
        if kind is not None and not _interaction_value_matches(value, kind):
            problems.append(Problem("error", f"{location} field {name} must be {kind}"))

    if "correctAnswer" in item and "correctIndex" in required_names:
        problems.append(
            Problem("error", f"{location} uses unsupported correctAnswer; use correctIndex")
        )

    if runtime_type in {"multipleChoice", "listenAndPick", "readingMcq"}:
        options = item.get("options")
        correct_index = item.get("correctIndex")
        if isinstance(options, list) and all(isinstance(option, str) for option in options):
            if len(options) < 2:
                problems.append(Problem("error", f"{location} needs at least two options"))
            if len({option.strip().casefold() for option in options}) != len(options):
                problems.append(Problem("error", f"{location} has duplicate options"))
            if type(correct_index) is int and not 0 <= correct_index < len(options):
                problems.append(Problem("error", f"{location} correctIndex is out of range"))

    if runtime_type == "multiSelect":
        options = item.get("options")
        indices = item.get("correctIndices")
        if isinstance(options, list) and all(isinstance(option, str) for option in options):
            if len(options) < 2:
                problems.append(Problem("error", f"{location} needs at least two options"))
            if len({option.strip().casefold() for option in options}) != len(options):
                problems.append(Problem("error", f"{location} has duplicate options"))
            if isinstance(indices, list) and all(type(index) is int for index in indices):
                if len(set(indices)) != len(indices):
                    problems.append(Problem("error", f"{location} correctIndices must be unique"))
                if any(index < 0 or index >= len(options) for index in indices):
                    problems.append(Problem("error", f"{location} correctIndices are out of range"))
                minimum = item.get("minSelections", 1)
                maximum = item.get("maxSelections")
                if type(minimum) is int and minimum < 1:
                    problems.append(
                        Problem("error", f"{location} minSelections must be at least 1")
                    )
                if type(minimum) is int and type(maximum) is int and minimum > maximum:
                    problems.append(
                        Problem("error", f"{location} minSelections exceeds maxSelections")
                    )
                if type(minimum) is int and len(indices) < minimum:
                    problems.append(
                        Problem("error", f"{location} has fewer correct answers than minSelections")
                    )
                if type(maximum) is int and len(indices) > maximum:
                    problems.append(
                        Problem("error", f"{location} has more correct answers than maxSelections")
                    )

    if runtime_type == "reorderSentence":
        scrambled = item.get("scrambled")
        correct = item.get("correct")
        if (
            isinstance(scrambled, list)
            and isinstance(correct, list)
            and all(isinstance(token, str) for token in [*scrambled, *correct])
            and any(correct.count(token) > scrambled.count(token) for token in correct)
        ):
            problems.append(
                Problem(
                    "error",
                    f"{location} correct tokens must be present in scrambled; extra decoys are allowed",
                )
            )
        accepted = item.get("acceptedAnswers") or []
        if (
            isinstance(correct, list)
            and all(isinstance(token, str) for token in correct)
            and isinstance(accepted, list)
            and all(isinstance(answer, str) for answer in accepted)
        ):
            for answer in accepted:
                if sorted(answer.split()) != sorted(correct):
                    problems.append(
                        Problem(
                            "error",
                            f"{location} acceptedAnswer must use the same word tokens as correct",
                        )
                    )


def _validate_stages(
    lesson_id: str,
    stages: list[Any],
    vocab_ids: set[str],
    expression_ids: set[str],
    problems: list[Problem],
    context_prefix: str = "",
) -> None:
    prefix = f"{context_prefix} / " if context_prefix else ""
    stage_ids: set[str] = set()
    for stage in stages:
        sid = stage.get("id", "")
        if not sid:
            problems.append(
                Problem(
                    "error",
                    f"{prefix}Stage in lesson {lesson_id} has empty id",
                )
            )
        elif sid in stage_ids:
            problems.append(
                Problem(
                    "error",
                    f"{prefix}Duplicate stage id {sid} in lesson {lesson_id}",
                )
            )
        else:
            stage_ids.add(sid)

        items = stage.get("items", [])
        if not items:
            problems.append(
                Problem(
                    "error",
                    f"{prefix}Stage {sid} in lesson {lesson_id} has no items",
                )
            )
            continue

        item_ids: set[str] = set()
        for i, item in enumerate(items):
            _validate_interaction(lesson_id, sid, item, problems, context_prefix=context_prefix)
            if not isinstance(item, dict):
                continue
            item_id = item.get("id", "")
            if not item_id:
                problems.append(
                    Problem(
                        "error",
                        f"{prefix}Item #{i} in stage {sid} (lesson {lesson_id}) has empty id",
                    )
                )
            elif item_id in item_ids:
                problems.append(
                    Problem(
                        "error",
                        f"{prefix}Duplicate item id {item_id} in stage {sid} (lesson {lesson_id})",
                    )
                )
            else:
                item_ids.add(item_id)

            if item.get("runtimeType") == "showWord":
                word_id = item.get("wordId")
                if word_id and word_id not in vocab_ids:
                    problems.append(
                        Problem(
                            "error",
                            f"{prefix}ShowWord {item_id} in stage {sid} "
                            f"(lesson {lesson_id}) references missing wordId "
                            f"{word_id}",
                        )
                    )
                expr_id = item.get("expressionId")
                if expr_id and expr_id not in expression_ids:
                    problems.append(
                        Problem(
                            "error",
                            f"{prefix}ShowWord {item_id} in stage {sid} "
                            f"(lesson {lesson_id}) references missing "
                            f"expressionId {expr_id}",
                        )
                    )


def _validate_sub_lessons(
    lesson_id: str,
    sub_lessons: list[Any],
    vocab_ids: set[str],
    expression_ids: set[str],
    problems: list[Problem],
) -> None:
    sub_ids: set[str] = set()
    for sub in sub_lessons:
        sid = sub.get("id", "")
        if not sid:
            problems.append(
                Problem(
                    "error",
                    f"SubLesson in lesson {lesson_id} has empty id",
                )
            )
        elif sid in sub_ids:
            problems.append(
                Problem(
                    "error",
                    f"Duplicate subLesson id {sid} in lesson {lesson_id}",
                )
            )
        else:
            sub_ids.add(sid)

        stages = sub.get("stages", [])
        if not stages:
            problems.append(
                Problem(
                    "error",
                    f"SubLesson {sid} in lesson {lesson_id} has no stages",
                )
            )
            continue

        _validate_stages(
            lesson_id,
            stages,
            vocab_ids,
            expression_ids,
            problems,
            context_prefix=sid,
        )


def _validate_listening_phases(
    lesson_id: str,
    phases: list[Any],
    vocab_ids: set[str],
    expression_ids: set[str],
    problems: list[Problem],
) -> None:
    phase_ids: set[str] = set()
    for phase in phases:
        pid = phase.get("id", "")
        if not pid:
            problems.append(
                Problem(
                    "error",
                    f"ListeningPhase in lesson {lesson_id} has empty id",
                )
            )
        elif pid in phase_ids:
            problems.append(
                Problem(
                    "error",
                    f"Duplicate listeningPhase id {pid} in lesson {lesson_id}",
                )
            )
        else:
            phase_ids.add(pid)

        phase_type = phase.get("type", "dialogue")
        items = phase.get("items", [])
        if phase_type != "summary" and not items:
            problems.append(
                Problem(
                    "error",
                    f"ListeningPhase {pid} in lesson {lesson_id} has no items",
                )
            )
            continue

        item_ids: set[str] = set()
        for i, item in enumerate(items):
            _validate_interaction(lesson_id, pid, item, problems)
            if not isinstance(item, dict):
                continue
            item_id = item.get("id", "")
            if not item_id:
                problems.append(
                    Problem(
                        "error",
                        f"Item #{i} in listeningPhase {pid} (lesson {lesson_id}) has empty id",
                    )
                )
            elif item_id in item_ids:
                problems.append(
                    Problem(
                        "error",
                        f"Duplicate item id {item_id} in listeningPhase {pid} (lesson {lesson_id})",
                    )
                )
            else:
                item_ids.add(item_id)

            if item.get("runtimeType") == "showWord":
                word_id = item.get("wordId")
                if word_id and word_id not in vocab_ids:
                    problems.append(
                        Problem(
                            "error",
                            f"ShowWord {item_id} in listeningPhase {pid} "
                            f"(lesson {lesson_id}) references missing wordId "
                            f"{word_id}",
                        )
                    )
                expr_id = item.get("expressionId")
                if expr_id and expr_id not in expression_ids:
                    problems.append(
                        Problem(
                            "error",
                            f"ShowWord {item_id} in listeningPhase {pid} "
                            f"(lesson {lesson_id}) references missing "
                            f"expressionId {expr_id}",
                        )
                    )


def cmd_validate(args: argparse.Namespace) -> int:
    problems = _validate_course(args.course_dir)
    errors = [p for p in problems if p.level == "error"]
    fmt = getattr(args, "format", "text") or "text"
    if fmt == "json":
        payload = {
            "ok": not errors,
            "errorCount": len(errors),
            "problems": [p.to_dict() for p in problems],
        }
        print(json.dumps(payload, ensure_ascii=False, indent=2))
        return 1 if errors else 0
    for p in problems:
        path_part = f" [{p.path}]" if p.path else ""
        print(f"{p.level.upper()}: {p.message}{path_part}")
    if errors:
        print(f"\nValidation failed with {len(errors)} error(s).")
        return 1
    print("Validation passed.")
    return 0


# --------------------------------------------------------------------------- #
# CSV import / export
# --------------------------------------------------------------------------- #


def _join_list(value: Any) -> str:
    if isinstance(value, list):
        return ", ".join(str(v) for v in value)
    return str(value) if value is not None else ""


def _split_list(value: str) -> list[str]:
    if not value or not value.strip():
        return []
    return [part.strip() for part in value.split(",") if part.strip()]


def _write_csv(path: Path, headers: list[str], rows: list[dict[str, str]]) -> None:
    with path.open("w", encoding="utf-8", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=headers)
        writer.writeheader()
        for row in rows:
            writer.writerow({h: row.get(h, "") for h in headers})


def _read_csv(path: Path, problems: list[Problem] | None = None) -> list[dict[str, str]]:
    """Read CSV rows, trying UTF-8 (with BOM) → GBK → locale encoding.

    A bare utf-8 open rejected every Windows-exported GBK sheet (#20).
    When no encoding decodes, an error Problem lands in *problems* (never
    an exception out of the import command); the caller aborts on it.
    """
    import locale as _locale

    encodings = ["utf-8-sig", "gbk"]
    pref = ""
    try:
        pref = str(_locale.getpreferredencoding(False) or "")
    except Exception:
        pref = ""
    norm = pref.lower().replace("-", "").replace("_", "")
    if pref and norm not in {"utf8", "gbk"}:
        encodings.append(pref)

    last_error: Exception | None = None
    for enc in encodings:
        try:
            with path.open("r", encoding=enc, newline="") as f:
                reader = csv.DictReader(f)
                return list(reader)
        except UnicodeDecodeError as exc:
            last_error = exc
        except LookupError:
            continue
        except OSError as exc:
            # Unreadable file/permission — no encoding will help.
            last_error = exc
            break
    if problems is not None:
        problems.append(
            Problem(
                level="error",
                message=(
                    f"无法识别编码（支持 UTF-8/GBK）：{path.name}"
                    + (f" — {last_error}" if last_error else "")
                ),
            )
        )
    return []


def build_csv_rows(
    row_type: str,
    entries: list[dict[str, Any]],
) -> tuple[list[str], list[dict[str, str]]]:
    """Return (headers, rows) for the given resource type. Pure: no I/O."""
    if row_type == "vocab":
        # pos belongs to vocabulary only — expressions carry no part of speech.
        headers = ["id", "term", "translation", "pronunciation", "audioAsset", "tags", "pos"]
        rows = [
            {
                "id": e.get("id", ""),
                "term": e.get("term", ""),
                "translation": e.get("translation", ""),
                "pronunciation": e.get("pronunciation") or "",
                "audioAsset": e.get("audioAsset") or "",
                "tags": _join_list(e.get("tags", [])),
                "pos": e.get("pos") or "",
            }
            for e in sorted(entries, key=lambda x: x.get("id", ""))
        ]
    elif row_type == "expressions":
        headers = ["id", "term", "translation", "pronunciation", "audioAsset", "tags"]
        rows = [
            {
                "id": e.get("id", ""),
                "term": e.get("term", ""),
                "translation": e.get("translation", ""),
                "pronunciation": e.get("pronunciation") or "",
                "audioAsset": e.get("audioAsset") or "",
                "tags": _join_list(e.get("tags", [])),
            }
            for e in sorted(entries, key=lambda x: x.get("id", ""))
        ]
    elif row_type == "grammar_points":
        headers = [
            "id",
            "title",
            "explanation",
            "exampleExpressionIds",
            "exampleSentenceIds",
        ]
        rows = [
            {
                "id": e.get("id", ""),
                "title": e.get("title", ""),
                "explanation": e.get("explanation", ""),
                "exampleExpressionIds": _join_list(e.get("exampleExpressionIds", [])),
                "exampleSentenceIds": _join_list(e.get("exampleSentenceIds", [])),
            }
            for e in sorted(entries, key=lambda x: x.get("id", ""))
        ]
    else:
        raise ValueError(f"Unknown export type: {row_type}")
    return headers, rows


def _build_entry(
    row: dict[str, str],
    row_type: str,
    existing_by_id: dict[str, dict[str, Any]],
) -> dict[str, Any]:
    if row_type == "vocab":
        return {
            "id": row["id"].strip(),
            "term": row["term"].strip(),
            "translation": row["translation"].strip(),
            "pronunciation": (row.get("pronunciation") or "").strip() or None,
            "audioAsset": (row.get("audioAsset") or "").strip() or None,
            "tags": _split_list(row.get("tags", "")),
            "pos": (row.get("pos") or "").strip().lower() or None,
        }
    if row_type == "expressions":
        return {
            "id": row["id"].strip(),
            "term": row["term"].strip(),
            "translation": row["translation"].strip(),
            "pronunciation": (row.get("pronunciation") or "").strip() or None,
            "audioAsset": (row.get("audioAsset") or "").strip() or None,
            "tags": _split_list(row.get("tags", "")),
        }
    # grammar_points: preserve practiceItems from existing (CSV omits it)
    return {
        "id": row["id"].strip(),
        "title": row["title"].strip(),
        "explanation": row.get("explanation", "").strip(),
        "exampleExpressionIds": _split_list(row.get("exampleExpressionIds", "")),
        "exampleSentenceIds": _split_list(row.get("exampleSentenceIds", "")),
        "practiceItems": existing_by_id.get(row["id"].strip(), {}).get("practiceItems", []),
    }


def _vocab_id_prefix(existing_by_id: dict[str, dict[str, Any]]) -> str:
    prefixes = {
        entry_id[: entry_id.index("w-") + 2] for entry_id in existing_by_id if "w-" in entry_id
    }
    return prefixes.pop() if len(prefixes) == 1 else ""


def merge_csv_rows(
    row_type: str,
    existing_entries: list[dict[str, Any]],
    rows: list[dict[str, str]],
    expression_ids: set[str],
) -> tuple[list[dict[str, Any]], list[Problem]]:
    """Merge CSV rows into existing entries by id. Pure: no I/O.

    Returns (merged_entries, problems). Upsert semantics: rows update/add by id,
    existing entries absent from CSV are kept. grammar_points practiceItems is
    preserved from existing.
    """
    existing_by_id = {e["id"]: e for e in existing_entries}
    problems: list[Problem] = []
    for row in rows:
        problems.extend(_validate_import_row(row, row_type, existing_by_id, expression_ids))
    errors = [p for p in problems if p.level == "error"]
    if errors:
        return list(existing_entries), problems
    merged = dict(existing_by_id)
    for row in rows:
        entry = _build_entry(row, row_type, existing_by_id)
        merged[entry["id"]] = entry
    merged_list = sorted(merged.values(), key=lambda e: e["id"])
    return merged_list, problems


def cmd_export_csv(args: argparse.Namespace) -> int:
    course_dir = args.course_dir
    out_path = Path(args.output)

    if args.type == "vocab":
        entries = load_vocab(course_dir)
    elif args.type == "expressions":
        entries = load_expressions(course_dir)
    elif args.type == "grammar_points":
        entries = load_grammar_points(course_dir)
    else:
        print(f"Unknown export type: {args.type}", file=sys.stderr)
        return 1

    headers, rows = build_csv_rows(args.type, entries)
    _write_csv(out_path, headers, rows)
    print(f"Exported {len(rows)} {args.type} row(s) to {out_path}")
    return 0


def _validate_import_row(
    row: dict[str, str],
    row_type: str,
    existing_by_id: dict[str, dict[str, Any]],
    expression_ids: set[str],
) -> list[Problem]:
    problems: list[Problem] = []
    eid = row.get("id", "").strip()

    if not eid:
        problems.append(Problem("error", "Row has empty id"))

    if row_type == "grammar_points":
        title = row.get("title", "").strip()
        if not title:
            problems.append(Problem("error", f"Row {eid or '?'} has empty title"))
    else:
        term = row.get("term", "").strip()
        translation = row.get("translation", "").strip()
        if not term:
            problems.append(Problem("error", f"Row {eid or '?'} has empty term"))
        if not translation:
            problems.append(Problem("error", f"Row {eid or '?'} has empty translation"))

    expected_prefix = _vocab_id_prefix(existing_by_id) if row_type == "vocab" else ""
    if row_type == "vocab" and eid and expected_prefix and not eid.startswith(expected_prefix):
        problems.append(
            Problem(
                "warning",
                f"Vocab id {eid} does not match this course's prefix '{expected_prefix}'",
            )
        )

    if row_type == "grammar_points":
        for expr_id in _split_list(row.get("exampleExpressionIds", "")):
            if expr_id and expr_id not in expression_ids:
                problems.append(
                    Problem(
                        "error",
                        f"Grammar point {eid} references missing expressionId {expr_id}",
                    )
                )

    return problems


def cmd_import_csv(args: argparse.Namespace) -> int:
    course_dir = args.course_dir
    in_path = Path(args.input)
    dry_run = args.dry_run

    if args.type == "vocab":
        json_path = course_dir / "vocab.json"
        data = load_json(json_path)
        existing_entries = list(data.get("words", []))
        key = "words"
        row_type = "vocab"
    elif args.type == "expressions":
        json_path = course_dir / "expressions.json"
        data = load_json(json_path)
        existing_entries = list(data.get("expressions", []) or [])
        key = "expressions"
        row_type = "expressions"
    elif args.type == "grammar_points":
        json_path = course_dir / "grammar_points.json"
        data = load_json(json_path)
        existing_entries = list(data.get("grammarPoints", []))
        key = "grammarPoints"
        row_type = "grammar_points"
    else:
        print(f"Unknown import type: {args.type}", file=sys.stderr)
        return 1

    read_problems: list[Problem] = []
    rows = _read_csv(in_path, problems=read_problems)
    for p in read_problems:
        print(f"{p.level.upper()}: {p.message}")
    if any(p.level == "error" for p in read_problems):
        print("\nImport aborted: unreadable CSV.", file=sys.stderr)
        return 1
    expression_ids = {e["id"] for e in load_expressions(course_dir)}

    new_entries, problems = merge_csv_rows(row_type, existing_entries, rows, expression_ids)

    errors = [p for p in problems if p.level == "error"]
    for p in problems:
        print(f"{p.level.upper()}: {p.message}")

    if errors:
        print(f"\nImport aborted: {len(errors)} error(s).", file=sys.stderr)
        return 1

    data[key] = new_entries

    if dry_run:
        print(
            f"Dry run: would write {len(rows)} imported row(s), "
            f"resulting in {len(new_entries)} total {args.type} entry(ies)."
        )
        return 0

    save_json(json_path, data)
    print(
        f"Imported {len(rows)} row(s) into {json_path}; "
        f"total {args.type} entries: {len(new_entries)}"
    )
    return 0


# --------------------------------------------------------------------------- #
# Lint
# --------------------------------------------------------------------------- #


def _lint_entries(
    entries: list[dict[str, Any]],
    kind: str,
    referenced_ids: set[str],
    problems: list[Problem],
) -> None:
    terms: dict[str, list[str]] = defaultdict(list)
    translations: dict[str, list[str]] = defaultdict(list)

    for entry in entries:
        eid = entry.get("id", "")
        term = entry.get("term", "")
        translation = entry.get("translation", "")
        tags = entry.get("tags", []) or []

        if not term:
            problems.append(Problem("error", f"{kind} {eid} has empty term"))
        if not translation:
            problems.append(Problem("error", f"{kind} {eid} has empty translation"))

        if kind == "word":
            pos = entry.get("pos")
            if pos and pos not in POS_TAGS:
                problems.append(
                    Problem(
                        "warning",
                        f"word {eid} has unknown pos '{pos}' "
                        f"(expected one of: {', '.join(sorted(POS_TAGS))})",
                    )
                )

        if term:
            terms[term].append(eid)
        if translation:
            translations[translation].append(eid)

        if not tags:
            problems.append(Problem("warning", f"{kind} {eid} has no tags"))
        for tag in tags:
            if tag not in ALLOWED_TAGS:
                problems.append(
                    Problem(
                        "warning",
                        f"{kind} {eid} has unknown tag '{tag}'",
                    )
                )

        if eid and eid not in referenced_ids:
            problems.append(Problem("warning", f"{kind} {eid} is not referenced by any lesson"))

    for term, ids in terms.items():
        if len(ids) > 1:
            problems.append(
                Problem(
                    "warning",
                    f"Duplicate {kind} term '{term}' across ids: {', '.join(ids)}",
                )
            )
    for translation, ids in translations.items():
        if len(ids) > 1:
            problems.append(
                Problem(
                    "warning",
                    f"Duplicate {kind} translation '{translation}' across ids: {', '.join(ids)}",
                )
            )


def cmd_lint(args: argparse.Namespace) -> int:
    course_dir = args.course_dir
    strict = args.strict

    vocab = load_vocab(course_dir)
    expressions = load_expressions(course_dir)
    grammar_points = load_grammar_points(course_dir)

    vocab_ids = {w["id"] for w in vocab}
    expression_ids = {e["id"] for e in expressions}
    grammar_ids = {g["id"] for g in grammar_points}

    # Collect references from sections.
    referenced_word_ids: set[str] = set()
    referenced_expression_ids: set[str] = set()
    referenced_grammar_ids: set[str] = set()
    referenced_audio: dict[str, set[tuple[str, bool]]] = defaultdict(set)

    for section_id, section in load_sections(course_dir):
        normalize_section(section)
        for unit in section.get("units", []):
            for lesson in unit.get("lessons", []):
                lid = lesson.get("id", "")
                loc = f"{section_id}/{unit.get('id', '')}/{lid}"
                content = lesson.get("content", {})
                referenced_word_ids.update(collect_word_ids(content))
                referenced_expression_ids.update(collect_expression_ids(content))
                referenced_grammar_ids.update(collect_grammar_point_ids(content))
                is_listening = is_listening_lesson(lesson, content)
                for asset in collect_audio_assets(content):
                    referenced_audio[asset].add((loc, is_listening))

    problems: list[Problem] = []

    _lint_entries(vocab, "word", referenced_word_ids, problems)
    _lint_entries(expressions, "expression", referenced_expression_ids, problems)

    # Grammar points lint.
    for gp in grammar_points:
        gid = gp.get("id", "")
        title = gp.get("title", "")
        if not title:
            problems.append(Problem("error", f"grammar point {gid} has empty title"))
        if gid not in referenced_grammar_ids:
            problems.append(
                Problem("warning", f"grammar point {gid} is not referenced by any lesson")
            )
        for eid in gp.get("exampleExpressionIds", []):
            if eid and eid not in expression_ids:
                problems.append(
                    Problem(
                        "error",
                        f"grammar point {gid} references missing expressionId {eid}",
                    )
                )

    # Dangling references in sections.
    for section_id, section in load_sections(course_dir):
        normalize_section(section)
        for unit in section.get("units", []):
            for lesson in unit.get("lessons", []):
                lid = lesson.get("id", "")
                loc = f"{section_id}/{unit.get('id', '')}/{lid}"
                content = lesson.get("content", {})
                for finding in evaluate_lesson_pedagogy(
                    lesson, level=str(section.get("level") or "A1"), vocab=vocab
                ):
                    problems.append(
                        Problem(
                            finding.severity,
                            f"{finding.message} [{loc}]",
                            path=f"{loc}/{finding.code}",
                        )
                    )
                for wid in collect_word_ids(content):
                    if wid and wid not in vocab_ids:
                        problems.append(
                            Problem(
                                "error",
                                f"Dangling wordId {wid} in {loc}",
                            )
                        )
                for eid in collect_expression_ids(content):
                    if eid and eid not in expression_ids:
                        problems.append(
                            Problem(
                                "error",
                                f"Dangling expressionId {eid} in {loc}",
                            )
                        )
                for gid in collect_grammar_point_ids(content):
                    if gid and gid not in grammar_ids:
                        problems.append(
                            Problem(
                                "error",
                                f"Dangling grammarPointId {gid} in {loc}",
                            )
                        )

    # Missing audio files (only required for listening-lesson assets that
    # are not word/expression ids; word/expression audio is TTS at runtime).
    for asset, locations in sorted(referenced_audio.items()):
        if _is_external_audio_ref(asset):
            # anki:// and turnapack:// resolve inside the app, not this checkout.
            continue
        if asset in vocab_ids or asset in expression_ids:
            continue

        normalized = asset.replace("\\", "/").strip()
        # Course-local media/ files are real paths on any lesson, not listening ids.
        if normalized.startswith("media/"):
            media_path = _audio_asset_path(asset, "listening", course_dir)
            if not media_path.is_file():
                locs = sorted({loc for loc, _is_listening in locations})
                problems.append(
                    Problem(
                        "warning",
                        f"Missing audio file for listening asset '{asset}' "
                        f"(referenced in {', '.join(locs)})",
                    )
                )
            continue

        listening_locs = {loc for loc, is_listening in locations if is_listening}
        non_listening_locs = {loc for loc, is_listening in locations if not is_listening}

        if non_listening_locs:
            problems.append(
                Problem(
                    "error",
                    f"audioAsset '{asset}' referenced outside a listening "
                    f"lesson: {', '.join(sorted(non_listening_locs))}",
                )
            )
            continue

        if not listening_locs:
            continue

        asset_path = _audio_asset_path(asset, "listening", course_dir)
        if not asset_path.exists():
            problems.append(
                Problem(
                    "warning",
                    f"Missing audio file for listening asset '{asset}' "
                    f"(referenced in {', '.join(sorted(listening_locs))})",
                )
            )

    for p in problems:
        print(f"{p.level.upper()}: {p.message}")

    errors = [p for p in problems if p.level == "error"]
    if errors:
        print(f"\nLint found {len(errors)} error(s).")
        return 1
    if strict and any(p.level == "warning" for p in problems):
        print("\nLint failed in strict mode due to warnings.")
        return 1
    print("Lint passed.")
    return 0


# --------------------------------------------------------------------------- #
# Audio manifest
# --------------------------------------------------------------------------- #


def _audio_language_code(language: str) -> str:
    normalized = str(language or "").strip().replace("_", "-").lower()
    if normalized in {"tr", "tr-tr", "turkish"}:
        return "tr"
    return normalized.split("-", 1)[0]


def sound_directory_for_language(language: str) -> str:
    """Return the bundled-sound directory for a canonical language code."""
    code = _audio_language_code(language)
    if code == "tr":
        return "turkish"
    return code or "en"


def _course_storage_root(course_dir: Path | None = None, repo_root: Path | None = None) -> Path:
    if course_dir is not None:
        base = Path(course_dir).resolve()
        workspace = base.parent
        if (workspace / "workspace.json").is_file():
            return workspace
        if repo_root is not None:
            return Path(repo_root).resolve()
        for parent in (base, *base.parents):
            if (parent / "pubspec.yaml").is_file() or (parent / "assets" / "courses").is_dir():
                return parent
    elif repo_root is not None:
        return Path(repo_root).resolve()
    return REPO_ROOT


def sounds_dir_for_course(course_dir: Path | None = None, repo_root: Path | None = None) -> Path:
    language = ""
    if course_dir is not None:
        try:
            index = load_json(Path(course_dir) / "index.json")
            language = str(index.get("language") or index.get("lang") or "")
        except (OSError, ValueError, TypeError, AttributeError):
            language = ""
    root = _course_storage_root(course_dir, repo_root)
    return root / "assets" / "sounds" / sound_directory_for_language(language)


def _audio_asset_path(
    asset: str,
    kind: str,
    course_dir: Path | None = None,
    repo_root: Path | None = None,
) -> Path:
    """Resolve an authored audio ref without depending on the process cwd."""
    del kind
    normalized = asset.replace("\\", "/").strip()
    if normalized.startswith("media/"):
        relative = normalized[len("media/") :]
        base = Path(course_dir) if course_dir is not None else Path(".")
        if _unsafe_media_relative(relative):
            return base / "__unsafe_media_ref__"
        return base / "media" / relative
    if normalized.startswith("assets/"):
        root = _course_storage_root(course_dir, repo_root)
        candidates = [root / normalized]
        if course_dir is not None:
            base = Path(course_dir).resolve()
            candidates.extend(parent / normalized for parent in (base, *base.parents))
        for candidate in candidates:
            if candidate.is_file():
                return candidate
        return candidates[0]

    canonical = sounds_dir_for_course(course_dir, repo_root) / "listening" / f"{asset}.mp3"
    if canonical.is_file():
        return canonical
    root = _course_storage_root(course_dir, repo_root)
    language = ""
    if course_dir is not None:
        try:
            index = load_json(Path(course_dir) / "index.json")
            language = str(index.get("language") or index.get("lang") or "")
        except (OSError, ValueError, TypeError, AttributeError):
            language = ""
    code = _audio_language_code(language)
    legacy = [
        root / "assets" / "sounds" / "listening" / f"{asset}.mp3",
    ]
    if code and code != sound_directory_for_language(language):
        legacy.append(root / "assets" / "sounds" / code / "listening" / f"{asset}.mp3")
    for candidate in legacy:
        if candidate.is_file():
            return candidate
    return canonical


def build_audio_manifest(course_dir: Path) -> list[dict[str, str]]:
    """Return manifest rows for referenced listening assets. Pure computation.

    Each row: {asset_id, type, referenced_by, status}.
    status = 'present' if the asset file exists else 'missing'.
    """
    vocab = {w["id"]: w for w in load_vocab(course_dir)}
    expressions = {e["id"]: e for e in load_expressions(course_dir)}
    word_and_expr_ids = set(vocab.keys()) | set(expressions.keys())

    referenced: dict[str, set[str]] = {}
    for section_id, section in load_sections(course_dir):
        normalize_section(section)
        for unit in section.get("units", []):
            for lesson in unit.get("lessons", []):
                lid = lesson.get("id", "")
                loc = f"{section_id}/{unit.get('id', '')}/{lid}"
                content = lesson.get("content", {})
                if not is_listening_lesson(lesson, content):
                    continue
                for asset in collect_audio_assets(content):
                    if _is_external_audio_ref(asset):
                        continue
                    if asset in word_and_expr_ids:
                        continue
                    referenced.setdefault(asset, set()).add(loc)

    rows: list[dict[str, str]] = []
    for asset, locations in sorted(referenced.items()):
        asset_path = _audio_asset_path(asset, "listening", course_dir)
        status = "present" if asset_path.exists() else "missing"
        rows.append(
            {
                "asset_id": asset,
                "type": "listening",
                "referenced_by": "; ".join(sorted(locations)),
                "status": status,
            }
        )
    return rows


def cmd_audio_manifest(args: argparse.Namespace) -> int:
    course_dir = args.course_dir
    out_path = Path(args.output)

    rows = build_audio_manifest(course_dir)
    total = len(rows)
    present = sum(1 for r in rows if r["status"] == "present")

    headers = ["asset_id", "type", "referenced_by", "status"]
    _write_csv(out_path, headers, rows)

    print(f"Wrote audio manifest ({len(rows)} listening assets) to {out_path}")
    pct = f"{present / total * 100:.1f}%" if total else "n/a"
    print(f"\nCoverage: {present}/{total} ({pct})")
    return 0


# --------------------------------------------------------------------------- #
# Diff
# --------------------------------------------------------------------------- #


def _content_map(course_dir: Path, key: str) -> dict[str, str]:
    data = load_json(course_dir / f"{key}.json")
    entries = {
        "vocab": data.get("words", []),
        "expressions": data.get("expressions", []) or [],
        "grammar_points": data.get("grammarPoints", []),
    }.get(key, [])
    return {
        str(entry["id"]): json.dumps(
            entry, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        )
        for entry in entries
        if isinstance(entry, dict) and entry.get("id")
    }


def _section_content_map(course_dir: Path) -> dict[str, str]:
    index = load_index(course_dir)
    result = {}
    for entry in index.get("sections", []):
        if not entry.get("id"):
            continue
        section = load_json(course_dir / entry["file"])
        result[str(entry["id"])] = json.dumps(
            {"index": entry, "section": section},
            ensure_ascii=False,
            sort_keys=True,
            separators=(",", ":"),
        )
    return result


def _diff_maps(
    before: dict[str, str],
    after: dict[str, str],
    label: str,
) -> list[str]:
    added = after.keys() - before.keys()
    removed = before.keys() - after.keys()
    changed = {
        entry_id for entry_id in before.keys() & after.keys() if before[entry_id] != after[entry_id]
    }
    unchanged = before.keys() & after.keys() - changed
    lines: list[str] = []
    if added:
        lines.append(f"  added ({label}): {', '.join(sorted(added))}")
    if removed:
        lines.append(f"  removed ({label}): {', '.join(sorted(removed))}")
    if changed:
        lines.append(f"  changed content ({label}): {', '.join(sorted(changed))}")
    if unchanged:
        lines.append(f"  unchanged content ({label}): {len(unchanged)} id(s)")
    return lines


def cmd_diff(args: argparse.Namespace) -> int:
    before_dir = Path(args.before)
    after_dir = Path(args.after)

    print(f"Diff: {before_dir} -> {after_dir}")
    for label, key in [
        ("vocab", "vocab"),
        ("expressions", "expressions"),
        ("grammar_points", "grammar_points"),
    ]:
        lines = _diff_maps(_content_map(before_dir, key), _content_map(after_dir, key), label)
        if lines:
            print(f"\n{label}:")
            for line in lines:
                print(line)

    lines = _diff_maps(
        _section_content_map(before_dir), _section_content_map(after_dir), "sections"
    )
    if lines:
        print("\nsections:")
        for line in lines:
            print(line)

    return 0


# --------------------------------------------------------------------------- #
# CLI entry point
# --------------------------------------------------------------------------- #


def _course_dir(value: str) -> Path:
    path = Path(value)
    if not path.is_dir():
        raise argparse.ArgumentTypeError(f"Not a directory: {value}")
    return path


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Turna course content toolchain",
    )
    parser.add_argument(
        "--course-dir",
        type=_course_dir,
        default=DEFAULT_COURSE_DIR,
        help=f"Course directory to operate on (default: {DEFAULT_COURSE_DIR.as_posix()})",
    )
    subparsers = parser.add_subparsers(dest="command", required=True)

    # validate
    p_validate = subparsers.add_parser("validate", help="Validate course JSON against invariants")
    p_validate.add_argument(
        "--format",
        choices=["text", "json"],
        default="text",
        help="Output format (json is for GUI / CI machine consumption)",
    )
    p_validate.set_defaults(func=cmd_validate)

    # export-csv
    p_export = subparsers.add_parser(
        "export-csv", help="Export vocab/expressions/grammar_points to CSV"
    )
    p_export.add_argument(
        "--type",
        required=True,
        choices=["vocab", "expressions", "grammar_points"],
        help="Which table to export",
    )
    p_export.add_argument("--output", required=True, help="Output CSV file path")
    p_export.set_defaults(func=cmd_export_csv)

    # import-csv
    p_import = subparsers.add_parser(
        "import-csv", help="Import vocab/expressions/grammar_points from CSV"
    )
    p_import.add_argument(
        "--type",
        required=True,
        choices=["vocab", "expressions", "grammar_points"],
        help="Which table to import",
    )
    p_import.add_argument("--input", required=True, help="Input CSV file path")
    p_import.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate without writing files",
    )
    p_import.set_defaults(func=cmd_import_csv)

    # lint
    p_lint = subparsers.add_parser("lint", help="Check content quality (warnings and errors)")
    p_lint.add_argument(
        "--strict",
        action="store_true",
        help="Treat warnings as errors",
    )
    p_lint.set_defaults(func=cmd_lint)

    # audio-manifest
    p_audio = subparsers.add_parser(
        "audio-manifest", help="Generate CSV of referenced audio assets"
    )
    p_audio.add_argument("--output", required=True, help="Output CSV file path")
    p_audio.set_defaults(func=cmd_audio_manifest)

    # diff
    p_diff = subparsers.add_parser("diff", help="Compare two course directories by id sets")
    p_diff.add_argument("--before", required=True, help="Before course directory")
    p_diff.add_argument("--after", required=True, help="After course directory")
    p_diff.set_defaults(func=cmd_diff)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
