---
type: reference
title: Course Model and Validation
description: The reusable JSON/domain contract for Turna languages, sections, units, lessons, interactions, learning resources, media references, normalization, structural validation, and lint-level quality checks.
tags: [course-model, validation, lesson-templates, interactions, authoring]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-77a6fb6197bee876a09d2ad2
    resource: repo://assets/courses/manifest.json
  - id: openwiki-source-6b14ca291075d465e80dd578
    resource: repo://assets/courses/nouveau-turkish/index.json
  - id: openwiki-source-2acc7468523c78aa38ac46c9
    resource: repo://lib/courses/course_loader.dart
  - id: openwiki-source-79465645ab4ec8c899f60bac
    resource: repo://lib/courses/course_validator.dart
  - id: openwiki-source-f2f4685b4e0f3d55fddcbce3
    resource: repo://lib/courses/language_manifest.dart
  - id: openwiki-source-49f04743d1e303f3baf51a53
    resource: repo://lib/domain/course/expression.dart
  - id: openwiki-source-f42d7f4e3b129148808e723e
    resource: repo://lib/domain/course/grammar_point.dart
  - id: openwiki-source-95930ad88c60f4e7d69c85b6
    resource: repo://lib/domain/course/interaction.dart
  - id: openwiki-source-cbe7b9184e21f68ab3f8fae6
    resource: repo://lib/domain/course/lesson_content.dart
  - id: openwiki-source-04701add5649819833c32889
    resource: repo://lib/domain/course/word_entry.dart
  - id: openwiki-source-24cfba112292fa7f02066ec7
    resource: repo://tool/course_cli.py
  - id: openwiki-source-18eae81d73ccf9446abf8fc1
    resource: repo://tool/course_pedagogy.py
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# Course Model and Validation

Turna course JSON is a reusable curriculum contract, not a UI-specific payload. The bundled `nouveau-turkish` course is the concrete example, but the same model is used by downloaded updates, course packs, AI-generated sections, textbook imports, and authoring tools.

## Package-level shape

`assets/courses/manifest.json` declares packed built-in languages under a `languages` list. A language descriptor supplies canonical code, display metadata, TTS locale, and the asset directory. A language tree then contains at minimum:

- `index.json`: version, language code, and section shells;
- `vocab.json`: vocabulary pool;
- optional `expressions.json` and grammar/resource files depending on course layout;
- section JSON files under `sections/`;
- media assets referenced by course content.

`index.json` is an index, not the whole course body. Sections, units, lessons, and resource references are normalized into SQLite during seeding; lesson bodies are loaded lazily at runtime.

## Curriculum hierarchy

The structural hierarchy is:

```text
language index
└── Section
    └── Unit
        └── Lesson
            └── LessonContent
```

`Section` is the top-level curriculum grouping. Units group lessons inside a section. Lessons have stable IDs, names/descriptions, template/type metadata, prerequisite IDs, and a body represented by `LessonContent`.

IDs are not cosmetic. They drive database keys, progress, SRS registration, mistake links, resource references, cache lookups, and import conflict behavior. Uniqueness rules are therefore structural correctness requirements, not lint preferences.

## LessonContent union-like body

`LessonContent` is a union-like shape whose optional fields serve different templates:

| Template/content family | Main fields |
| --- | --- |
| Guide | ungraded page-based `pages` |
| Normal/review/challenge | flat `stages` |
| Intro/practice | `subLessons` |
| Listening | `listeningPhases`, optional audio |
| Dialogue | `dialogueScene` plus response `stages` |
| Reading | structured `readingPassage` plus question `stages` |
| Review pools | optional per-session sampling rules |

All fields are optional for backward compatibility. The loader can normalize legacy flat question layouts into the appropriate structure. A valid lesson must still contain at least one recognized content structure: guide pages, stages, sub-lessons, or listening phases.

Lessons can declare grammar point IDs. Opening the lesson uses those links to register grammar points into the grammar-review queue.

## Resource pools

Vocabulary entries are global per-language resources decoupled from lessons. `ShowWord` interactions reference them by ID. A word can carry translation, pronunciation/audio metadata, tags, and a closed part-of-speech tag when present.

Expressions are multi-word phrases tracked separately from single words because they need independent SRS state, origin-lesson tracking, and TTS/audio behavior.

Grammar points are reusable explanations/patterns. They can link example expressions/sentences and optional practice drills shown during grammar review. Cross-pool ID uniqueness matters within a language because SRS state is keyed by language plus item ID without queue in the primary key; a word, expression, and grammar point sharing an ID would clobber one another's schedule rows.

## Interaction model

`Interaction` is a sealed union covering practice interactions and reading-comprehension questions. This lets `LessonViewModel` iterate one list and the renderer registry dispatch every exercise consistently.

Each variant carries a stable ID when authored. Empty legacy IDs fall back to `legacy-<index>` keys. Optional `grammarPointId` links mistakes to grammar review.

Important families include:

- display: `showWord`;
- selection: single-choice, multi-select, listen-pick;
- production: fill-blank, translate, type-the-word, reorder, read-aloud;
- reading: multiple choice, true/false, short answer;
- Anki/projection: plain flip, HTML fidelity flip, image recall, dictation;
- listen-only ungraded cards.

Unknown or corrupted `runtimeType` values degrade to a sentinel `ShowWord` rather than crashing JSON parsing. Consumers recognize the sentinel prefix, skip SRS registration, and render a placeholder instead of treating it as a real vocabulary item.

## Media semantics

Media references are part of correctness, especially for Anki projection. Plain flip and rich HTML cards distinguish prompt-face media, answer-face media, and unproven media. Unproven media must not appear before reveal because it may expose the answer.

Image recall uses only images proven to belong to the prompt face. Dictation uses audio as the prompt and must not display answer text, subtitles, or alt text before submit. Read-aloud uses normal TTS for model audio and degrades to listen-only when platform recognition is unavailable.

Course-pack media is constrained to the package's allowed media tree and rewritten during import. Bundled media must exist in the declared asset layout.

## Structural validation

`validateCourse` is the whole-course offline/seed/CI gate. It collects all violations into one `CourseValidationException` instead of failing one at a time. Structural invariants include:

- non-empty section, unit, lesson, stage, interaction, sub-lesson, and listening-phase IDs;
- unique section IDs;
- unit and lesson IDs unique across the course;
- stage IDs unique within a lesson and item IDs unique within a stage;
- sub-lesson and listening-phase IDs unique within a lesson;
- at least one item per stage and one content structure per lesson;
- every word/expression reference resolving to the corresponding resource pool;
- cross-pool ID uniqueness within a language;
- hard performance ceilings for tree size.

`validateSection` is the per-section gate used for isolated/generated/imported sections. It checks everything possible without the rest of the course, but deliberately does not prove cross-course unit/lesson uniqueness.

`validateSectionTree` is the lightweight runtime L1 gate for lazy course loading. It checks IDs, within-section uniqueness, and hard unit/lesson-count ceilings only. It does not walk lesson bodies because bodies are empty on the tree path and deep validation already belongs to seed/CI/import boundaries.

## Normalization

Parsing and seeding normalize course JSON before persistence. Normalization can fill legacy shapes, repair or prune dangling resource references where the model allows it, preserve stable IDs, and store lesson bodies in canonical `LessonContent` JSON form. Reads then deserialize normalized blobs instead of re-interpreting every historical authoring variation.

Normalization is not permission to accept invalid content. Structural validation still decides whether the normalized result is playable.

## Validation versus lint/pedagogy

Structural validation answers “can the runtime safely use this course?” Lint and pedagogy answer “is this good course content?” The distinction matters:

- missing IDs, duplicate IDs, dangling resource references, empty stages, and impossible tree sizes are structural failures;
- empty prose, missing audio, weak distractors, poor spiral coverage, low-quality items, or resource hygiene problems are lint/pedagogy findings;
- publishing strict mode may promote lint warnings to release-blocking failures, but that does not make them runtime structural errors.

`tool/course_cli.py validate` is the Python equivalent of the Dart structural validator. `lint` and `course_pedagogy.py` layer quality/pedagogy checks. The GUI must use this shared contract rather than defining a parallel validation system.

## Maintenance rules

1. Give every new authored entity a stable unique ID; do not rely on legacy index fallback for new content.
2. Add interaction variants through the sealed model, parser, validator, renderer registry, AI normalization, authoring tools, and tests together.
3. Preserve unknown-runtimeType sentinel behavior; crashing one lesson body can otherwise break an entire course load.
4. Keep resource IDs unique across word/expression/grammar pools within a language.
5. Validate generated or imported sections with `validateSection` and whole-course integration with `validateCourse` before treating them as canonical content.
6. Do not move deep body validation into lazy runtime tree loading; it defeats the cold-start scaling design.
