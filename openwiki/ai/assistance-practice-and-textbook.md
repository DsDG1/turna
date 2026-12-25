---
type: concept
title: AI Assistance, Practice Generation, and Textbook Import
description: How Turna's learner-facing AI assistants, generated practice library, and textbook import pipeline are orchestrated, persisted, verified, and kept separate from the canonical course tree.
tags: [ai, practice-generation, textbook-import, course-authoring, persistence]
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T18:54:15.095Z
sources:
  - id: openwiki-source-4cf0966761020c520e65075c
    resource: repo://lib/application/ai/ai_card_explain_provider.dart
  - id: openwiki-source-3664a060c4d760f6464ffc61
    resource: repo://lib/application/ai/ai_course_provider.dart
  - id: openwiki-source-8f34e74ccad7b5a251cbd303
    resource: repo://lib/application/ai/ai_diagnosis_provider.dart
  - id: openwiki-source-096e366db6752a226614e4bf
    resource: repo://lib/application/ai/ai_grounded_resource_provider.dart
  - id: openwiki-source-5248a0aea69c54a95713ce8a
    resource: repo://lib/application/ai/ai_hint_provider.dart
  - id: openwiki-source-3067d2575c43690135c89e4b
    resource: repo://lib/application/ai/ai_tutor_chat_provider.dart
  - id: openwiki-source-ac7364798c84bc65ac159b1d
    resource: repo://lib/application/ai/ai_tutor_chat_session.dart
  - id: openwiki-source-de891b9186abe194a8273224
    resource: repo://lib/application/ai/practice/ai_practice_generator.dart
  - id: openwiki-source-ec32d377dd2535d785e981bc
    resource: repo://lib/application/ai/practice/ai_practice_job_queue.dart
  - id: openwiki-source-e5a038e32a53fb72be7cfb3c
    resource: repo://lib/application/ai/practice/ai_practice_pipeline.dart
  - id: openwiki-source-f0c491d2ce56c2e790148605
    resource: repo://lib/application/ai/practice/ai_practice_source_context.dart
  - id: openwiki-source-eb8f05fe2e03573cf4c6e025
    resource: repo://lib/application/ai/textbook/import_plan.dart
  - id: openwiki-source-662420a99ee0e1bcdc350b72
    resource: repo://lib/application/ai/textbook/textbook_import_provider.dart
  - id: openwiki-source-ad84ed30037cad25ea1e4a6e
    resource: repo://lib/data/ai_practice_repository.dart
  - id: openwiki-source-7737390630bf821bfe3a06b9
    resource: repo://lib/domain/ai/ai_course.dart
generated: { by: "devin", at: "2026-12-07T18:54:15.095Z" }
---

# AI Assistance, Practice Generation, and Textbook Import

Turna uses AI in two distinct ways. **Assistance features** stream text or small typed answers around the learner's current question, card, mistakes, or conversation. **Generation features** produce course-shaped JSON that must survive normalization, validation, quality checks, and explicit persistence rules before it can be played.

The boundary matters: a chat answer is ephemeral assistance, an AI practice draft lives in a dedicated library, and only an approved imported/generated section may enter the course database as course content.

## Feature map

| Surface | Implementation | Output and persistence |
| --- | --- | --- |
| In-lesson hint / explanation | `AiHintProvider` | Streaming explanation plus follow-up chat for one question context; also exposes typed grammar, synonym, and sentence-breakdown helpers. |
| SRS or Anki card explanation | `AiCardExplainProvider` | Secondary explain-this-card path; it does not alter scoring, notes, scheduling, or Anki mapping. |
| Free tutor chat | `AiTutorChatProvider` | Text-only Q&A, sentence-check, or role-play conversation; sessions can be saved, restored, replaced, and deleted. |
| Learning diagnosis | `AiDiagnosisProvider` | Text-only diagnosis derived from mistakes and weak words; it is not represented as a course tree. |
| AI practice library | `AiPracticeJobQueue` + `AiPracticeGenerator` | Course-shaped section JSON stored in AI-library tables as versioned generation attempts. |
| Textbook import | `TextbookImportProvider` | Chapter knowledge extraction, editable review, conflict planning, then explicit section import through `AiCourseProvider`. |

## Assistance conversations

The in-lesson hint provider is a small state machine around one immutable question snapshot. The caller pre-extracts question data into `AiQuestionContext`, keeping the provider independent of the `Interaction` model. Explanations and follow-up replies stream through `AiEngine.chat`; cancellation preserves partial text, and generation tokens prevent superseded chunks from mutating the visible conversation.

`AiHintProvider` also contains typed companion operations. Grammar explanation, synonym comparison, and sentence decomposition use the same engine but parse constrained result shapes instead of treating the reply as an unstructured chat bubble.

The free tutor is deliberately not a course generator. `AiTutorChatMode` has only `qa`, `sentenceCheck`, and `roleplay`; the provider streams text and never parses the response as section JSON. It keeps at most a recent window of messages in the prompt and summarizes older turns so long conversations remain bounded. `AiTutorChatSessionStore` persists sessions in preferences, with one active session ID and operations to begin, activate, delete, or clear sessions.

`AiCardExplainProvider` is intentionally narrower than those conversational surfaces. It produces an explanation for review cards but explicitly does not write back to SRS state, notes, or Official Anki mappings. `AiDiagnosisProvider` likewise returns a textual diagnosis only; it consumes mistake/weak-word context rather than creating curriculum objects.

## Grounding and source context

AI generation can be grounded in existing course resources. `AiGroundedResourceProvider` loads vocabulary, expressions, and grammar resources through the course repository and formats a bounded resource context for prompts. This mirrors the authoring GUI's resource-pool grounding and encourages reuse instead of inventing duplicate resource IDs.

Practice generation has four source modes: `mistakes`, `weakWords`, `difficult`, and `custom`. `AiPracticeSourceContextBuilder` turns those modes into prompt context: mistake and weak-word summaries, difficult-course signals, or no extra source material for a purely custom topic. Unknown persisted source values degrade to `custom`, so a renamed enum does not make an old row unusable.

## Practice-library data model

The practice library is intentionally separate from the canonical course tree. It uses two Drift-backed tables:

- `ai_courses` is the learner-visible collection identity: title, language, topic, source kind, favourite flag, expiry, and timestamps.
- `ai_course_versions` is one row per generation attempt: status, section JSON, request snapshot, quality report, progress, error, explanation, and timestamps.

This split lets regeneration append a new version without overwriting older playable content. The UI can therefore show version history and fall back after a failed regeneration instead of losing the last good section.

A draft expires seven days after course creation. The clock is not rolling or reset by use; pinning/favouriting clears the deadline. Startup and library-open sweeps delete expired unpinned rows. Generation status is `queued`, `running`, `ready`, `failed`, or `interrupted`; unknown persisted status values become `failed` rather than appearing busy forever.

## Phased generation pipeline

`AiPracticeGenerator` implements a phased section-generation pipeline:

```mermaid
flowchart TD
    A["request + source context"] --> B["outline generation"]
    B --> C["normalize + validate outline"]
    C --> D["fill lessons one at a time"]
    D --> E["checkpoint after completed lessons"]
    E --> F["assemble section"]
    F --> G["structural + resource validation"]
    G --> H["quality report + optional polish"]
    H --> I["ready version in AI library"]
```

Network calls go through `AiEngine`, but shape rules live in network-free pipeline/normalizer code. The generator borrows the authoring tool's reliability patterns: deterministic pre-validation normalization, a bounded repair loop with temperature decay, compact retry after output-token truncation, per-lesson checkpoints, and optional second-pass glossary repair.

The outline phase validates IDs, expected unit/lesson counts, supported templates, word resource integrity, duplicate IDs, and target-word references. The section shell then locks IDs and templates before lesson bodies are filled. `spliceLesson` replaces a body without allowing the model to rewrite the locked lesson identity or template. Final validation normalizes resources, checks resource self-consistency, parses the result as a `Section`, and applies the same `CourseValidator` rules used by regular course content.

## Job queue, recovery, and editing lifecycle

`AiPracticeJobQueue` is the app-level owner of generation jobs. Because it lives above the router, navigation does not cancel work. It is not an OS background service: if the process dies, startup marks rows that were queued or running as `interrupted`, and the learner chooses whether to retry. Only one job runs at a time, and lessons are filled sequentially, keeping API burst rates predictable.

The queue persists a version immediately as `queued`, starts it in FIFO order, and updates progress in memory more often than it writes progress to SQLite. Checkpoints are different: completed lesson checkpoints are persisted unconditionally so a large custom course does not lose completed lessons when interrupted. Checkpoint JSON carries a private `_checkpointCompletedIds` field while running; the final ready write removes that field.

Failure handling is explicit. Cancellation becomes a failed head version with a cancellation message; validation/generation exceptions store user-safe messages; unexpected exceptions pass through the AI error mapper. Retry can resume from checkpointed lessons or restart from scratch. Additional operations support whole-course free-form adjustment, single-lesson regeneration, deletion, pinning, and restoration of the prior ready version when an adjust fails.
## Textbook import pipeline

The textbook importer mirrors the GUI authoring pipeline inside the app. Its high-level steps are file selection, chapter selection, extraction, human review/edit, conflict preview, and import. `MarkdownChopper` splits Markdown-ish input into chapters by headings; extraction then asks the AI for structured words, expressions, and grammar points per selected chapter.

Extraction results are editable before import. `EditableResource` rows can be kept or dropped, updated, removed, filtered in review, and counted by resource kind. The provider then prepares conflict previews and `SectionImportPlan` entries. Import actions include append, merge, skip, replace, and append-as-new; append-as-new rewrites descendant IDs when necessary so copied sections do not collide with existing content.

The actual course write is deliberately centralized. `TextbookImportProvider.importSections` calls `AiCourseProvider.saveSectionJson`, which normalizes and validates resources, parses the section, writes it through `ICourseRepository.saveAiCourseSection`, and invalidates `CourseLoader` caches. This is the important distinction from practice drafts: textbook import is an explicit user-approved content import, so it can enter the course tree; practice-library versions remain outside the tree until a separate surface chooses to consume them.

## Failure and quality semantics

- Invalid JSON is repaired through a bounded loop instead of immediately discarding the job.
- Validation errors are persisted as user-safe failure messages, while detailed validator output remains available for logs/debugging.
- Interrupted generation is never silently resumed as if the process had stayed alive; the learner explicitly retries it.
- Expired unpublished drafts are pruned automatically, while pinned drafts survive expiry.
- Quality reports travel with the version row as machine-readable JSON, so the library can distinguish a structurally valid section from one that merely exists.

## Extension guidance

Add a new AI assistance feature by keeping domain prompt construction and parsing in a feature provider and delegating only HTTP/cache/stream/cancel behavior to `AiEngine`. Do not let a conversational feature write course JSON directly. Add a new generation source by extending `AiPracticeSource`, its source-context builder, persistence mapping, tests, and the job-library UI in one change. If generated content is meant to become canonical course content, route it through the same normalization, validation, repository write, and cache-invalidation path used by textbook import.
