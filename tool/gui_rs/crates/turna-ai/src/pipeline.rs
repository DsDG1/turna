//! 6-dimension + pedagogy content quality scoring, rich JSON Schema (with embedded resources),
//! true 7-step resumable Phased/Refine Pipeline (outline validation + retry, parallel per-lesson
//! fill, rule-based resource auto-fix + `[待补]` stub synthesis, real `ai_fill_needs_review` &
//! `ai_fill_listening_gaps`, ID-deletion rollback guard, real-time progress reporting), and
//! `NativeCourseValidator` validate-and-retry loop.
//!
//! Mirrors the retired Python editor, `ai_pipeline.py`, `ai_phased.py`,
//! `backend/ai/resource_fix.py`, `backend/ai/section_ops.py`, and `backend/ai/validate_loop.py`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;
use turna_course_core::{
    build_vocab_role_map, evaluate_lesson_pedagogy_with_roles, extract_section_resources,
    fold_turkish, iter_lesson_interactions, level_rule, pedagogy_prompt_block, CourseBundle,
    CourseIndex, Lesson, NativeCourseValidator, ProblemLevel, Section, SectionShell, Unit,
};

use crate::ai_bench::probe_section_hygiene_with_errors;
use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage};

/// Rich strict JSON Schema object passed to OpenAI-compatible `response_format: json_schema`,
/// including optional embedded `words`, `expressions`, and `grammarPoints`.
pub fn section_json_schema() -> Value {
    json!({
        "name": "turna_section",
        "strict": true,
        "schema": {
            "type": "object",
            "additionalProperties": false,
            "required": [
                "id",
                "name",
                "description",
                "level",
                "prerequisiteSectionIds",
                "words",
                "expressions",
                "grammarPoints",
                "units"
            ],
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "description": { "type": "string" },
                "level": { "type": "string" },
                "prerequisiteSectionIds": { "type": "array", "items": { "type": "string" } },
                "words": { "type": "array", "items": { "type": "object" } },
                "expressions": { "type": "array", "items": { "type": "object" } },
                "grammarPoints": { "type": "array", "items": { "type": "object" } },
                "units": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["id", "name", "lessons"],
                        "properties": {
                            "id": { "type": "string" },
                            "name": { "type": "string" },
                            "description": { "type": "string" },
                            "lessons": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "required": ["id", "name", "template", "content"],
                                    "properties": {
                                        "id": { "type": "string" },
                                        "name": { "type": "string" },
                                        "template": { "type": "string" },
                                        "content": { "type": "object" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

/// Port of Python `ai/prompts.py` template content shapes, all 17 interaction type specs
/// (excluding `ankiCard` / `ankiHtmlCard` from AI generation), and resource self-consistency rules.
pub fn template_and_interaction_schema_block(
    template: &str,
    target_lang: &str,
    source_lang: &str,
) -> String {
    let tpl_example = match template.trim().to_ascii_lowercase().as_str() {
        "listening" => {
            r#""content": { "listeningPhases": [{ "id": "lp1", "name": "Phase 1", "type": "wordPairing", "audioAsset": "", "transcript": "...", "items": [{ "runtimeType": "listenAndPick", "id": "...", "audioAsset": "", "prompt": "...", "options": ["A","B","C","D"], "correctIndex": 0 }] }] }"#
        }
        "reading" => {
            r#""content": { "readingPassage": { "title": "...", "paragraphs": ["..."], "difficulty": 1, "linkedWordIds": [], "linkedExpressionIds": [] }, "stages": [{ "id": "st1", "name": "Reading Check", "items": [{ "runtimeType": "readingMcq", "id": "...", "prompt": "...", "options": ["A","B","C","D"], "correctIndex": 0 }] }] }"#
        }
        "dialogue" => {
            r#""content": { "dialogueScene": { "id": "scene1", "title": "...", "characters": [{ "id": "host", "name": "Ayşe" }, { "id": "learner", "name": "你" }], "turns": [{ "id": "t1", "speakerId": "host", "text": "..." }, { "id": "t2", "speakerId": "learner", "interactionId": "i1" }] }, "stages": [{ "id": "st1", "name": "Dialogue Response", "items": [{ "runtimeType": "multipleChoice", "id": "i1", "prompt": "...", "options": ["A","B","C","D"], "correctIndex": 0 }] }] }"#
        }
        "guide" => {
            r#""content": { "pages": [{ "id": "gp1", "title": "...", "kicker": "", "intro": "...", "blocks": [{ "runtimeType": "text", "id": "gb1", "title": "...", "body": "..." }] }] } (block types: text | terms | classification | suffixBuilder | wordOrder)"#
        }
        "review" => {
            r#""content": { "reviewPolicy": { "minItems": 8, "maxItems": 14 }, "stages": [{ "id": "st1", "name": "Review Pool", "items": [{ "runtimeType": "fillBlank", "id": "...", "sentence": "_____, ...", "answer": "...", "choices": ["..."], "hint": "..." }] }] }"#
        }
        "mastery" => {
            r#""content": { "stages": [{ "id": "st1", "name": "Mastery Quiz", "items": [{ "runtimeType": "multipleChoice", "id": "...", "prompt": "...", "options": ["A","B","C","D"], "correctIndex": 0 }] }] }"#
        }
        _ => {
            r#""content": { "subLessons": [{ "id": "sl1", "name": "New Words & Practice", "stages": [{ "id": "st1", "name": "Stage 1", "items": [{ "runtimeType": "showWord", "id": "...", "wordId": "w-...", "context": "..." }, { "runtimeType": "translateSentence", "id": "...", "source": "...", "expected": "...", "hints": [] }, { "runtimeType": "fillBlank", "id": "...", "sentence": "_____, ...", "answer": "...", "hint": "..." }] }] }] }"#
        }
    };

    format!(
        "【Turna 课型模板与 17 种交互题型契约（{target_lang} <-> {source_lang}）】：\n\
         当前主模板（{template}）典型结构：{tpl_example}\n\
         全部 17 种交互 runtimeType 规范：\n\
         - showWord: {{ wordId, term?, translation?, context? }}（新词引入，必须引用顶层 words.id）\n\
         - multipleChoice: {{ prompt, options(4), correctIndex(0..3) }}\n\
         - multiSelect: {{ prompt, options(>=3), correctIndices([int]), minSelections?, maxSelections? }}\n\
         - fillBlank: {{ sentence(含单个___), answer, choices?, hint? }}\n\
         - translateSentence: {{ source({source_lang}), expected({target_lang}), hints? }}\n\
         - listenAndPick: {{ audioAsset, transcript?, prompt, options(4), correctIndex }}\n\
         - typeTheWord: {{ audioAsset, transcript?, prompt, expected }}\n\
         - listenOnly: {{ audioAsset?, transcript?, prompt? }}\n\
         - reorderSentence: {{ scrambled([str]), correct([str]), prompt?, acceptedAnswers? }}\n\
         - readingMcq: {{ prompt, options(4), correctIndex }}\n\
         - readingTrueFalse: {{ statement, answer(bool) }}\n\
         - readingShortAnswer: {{ prompt, expectedAnswer, acceptedAnswers? }}\n\
         - readAloud: {{ targetText({target_lang}), prompt? }}\n\
         - dictation: {{ audioAsset?, prompt, expected }}\n\
         - imageRecall: {{ prompt, imageAsset, answerText }}\n\
         - ankiCard / ankiHtmlCard: 仅限设备端 Anki 导入，AI 生成课程时严禁输出这两种类型！\n\
         自洽硬规则：\n\
         1. 顶层先定义 words / expressions / grammarPoints，再在 units/lessons 中引用，禁止悬空外键 ID；\n\
         2. 任何 word/expression 必须有非空 term 与 translation（禁止空串或占位符）；\n\
         3. 非 guide/review/dialogue/listening/reading/mastery 课程至少 1 个 subLesson/stage，且有 >=3 道非空题。"
    )
}

fn summarize_existing_course_resources(existing: Option<&Value>) -> String {
    let Some(val) = existing else {
        return String::new();
    };
    let mut parts = Vec::new();
    for (key, label) in [
        ("vocab", "已有课程词汇"),
        ("expressions", "已有课程表达"),
        ("grammarPoints", "已有课程语法"),
    ] {
        if let Some(arr) = val.get(key).and_then(Value::as_array) {
            if !arr.is_empty() {
                let sample: Vec<String> = arr
                    .iter()
                    .take(40)
                    .filter_map(|item| {
                        let id = item.get("id").and_then(Value::as_str)?;
                        let name = item
                            .get("term")
                            .or_else(|| item.get("title"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        Some(if name.is_empty() {
                            id.to_string()
                        } else {
                            format!("{id}:{name}")
                        })
                    })
                    .collect();
                parts.push(format!(
                    "- {label}（共 {} 条，示例，禁止 ID 冲突可优先复现）：{}",
                    arr.len(),
                    sample.join("、")
                ));
            }
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("\n\n【现有课程资源上下文】：\n{}", parts.join("\n"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentQualityIssue {
    pub dimension: String,
    pub severity: String, // "warning" | "error"
    pub lesson_id: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityDimensionScore {
    pub dimension: String,
    pub label: String,
    pub score: f32,
    pub fix_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityReport {
    pub mean: f32,
    pub lesson_count: usize,
    pub empty_lessons: usize,
    pub unique_interaction_types: usize,
    pub dimensions: Vec<QualityDimensionScore>,
    pub issues: Vec<ContentQualityIssue>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GenerationSummary {
    pub units_count: usize,
    pub lessons_count: usize,
    pub items_count: usize,
    pub empty_lessons: usize,
    pub quality_mean: f32,
    pub validation_errors: usize,
    pub elapsed_secs: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LessonBalanceReport {
    pub balanced: bool,
    pub total: usize,
    pub unique: usize,
    pub counts: BTreeMap<String, usize>,
    pub hint_hit: bool,
    pub missing_hint_types: Vec<String>,
    pub dominant_type: Option<String>,
    pub dominant_share: f32,
    pub score: f32,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsurfacedWord {
    pub word_id: String,
    pub term: String,
    pub intro_lesson_id: String,
    pub section_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitSpiralReport {
    pub section_id: String,
    pub total_introduced: usize,
    pub surfaced_count: usize,
    pub unsurfaced_count: usize,
    pub unsurfaced: Vec<UnsurfacedWord>,
}

fn template_hint_types(template: &str) -> Option<&'static [&'static str]> {
    match template.trim() {
        "intro" => Some(&[
            "showWord",
            "multipleChoice",
            "listenAndPick",
            "translateSentence",
        ]),
        "practice" => Some(&[
            "multipleChoice",
            "fillBlank",
            "translateSentence",
            "reorderSentence",
        ]),
        "review" => Some(&["multipleChoice", "translateSentence", "fillBlank"]),
        "listening" => Some(&["listenAndPick", "typeTheWord", "multipleChoice"]),
        "reading" => Some(&[
            "multipleChoice",
            "readingMcq",
            "readingTrueFalse",
            "readingShortAnswer",
        ]),
        "mastery" => Some(&[
            "multipleChoice",
            "fillBlank",
            "translateSentence",
            "listenAndPick",
            "multiSelect",
        ]),
        "dialogue" => Some(&[
            "multipleChoice",
            "fillBlank",
            "translateSentence",
            "reorderSentence",
            "readAloud",
        ]),
        _ => None,
    }
}

/// Evaluate per-lesson interaction diversity, template hint match, and dominant-type share
/// (mirrors `content_quality.py:evaluate_lesson_balance`).
pub fn evaluate_lesson_balance(lesson: &Lesson) -> LessonBalanceReport {
    if lesson.template.as_deref().unwrap_or("mixed").trim() == "guide" {
        return evaluate_lesson_balance_with_items(lesson, &[]);
    }
    let items = iter_lesson_interactions(lesson);
    evaluate_lesson_balance_with_items(lesson, &items)
}

fn evaluate_lesson_balance_with_items(lesson: &Lesson, items: &[&Value]) -> LessonBalanceReport {
    let tpl = lesson.template.as_deref().unwrap_or("mixed").trim();
    if tpl == "guide" {
        let pages = lesson
            .content
            .get("pages")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        return if pages == 0 {
            LessonBalanceReport {
                balanced: false,
                total: 0,
                unique: 0,
                counts: BTreeMap::new(),
                hint_hit: false,
                missing_hint_types: Vec::new(),
                dominant_type: None,
                dominant_share: 0.0,
                score: 0.0,
                issues: vec![format!("导览课 {} 没有页面", lesson.id)],
            }
        } else {
            LessonBalanceReport {
                balanced: true,
                total: pages,
                unique: 1,
                counts: BTreeMap::new(),
                hint_hit: true,
                missing_hint_types: Vec::new(),
                dominant_type: None,
                dominant_share: 0.0,
                score: 1.0,
                issues: Vec::new(),
            }
        };
    }

    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for it in items {
        if let Some(rt) = it
            .get("runtimeType")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *counts.entry(rt.to_string()).or_insert(0) += 1;
        }
    }

    let total: usize = counts.values().sum();
    let unique = counts.len();
    let mut issues = Vec::new();
    if total == 0 {
        return LessonBalanceReport {
            balanced: false,
            total: 0,
            unique: 0,
            counts,
            hint_hit: false,
            missing_hint_types: Vec::new(),
            dominant_type: None,
            dominant_share: 0.0,
            score: 0.2,
            issues: vec![format!("课时 {} 没有任何题目", lesson.id)],
        };
    }

    let mut dominant_type = None;
    let mut dominant_share = 0.0f32;
    for (rt, &c) in &counts {
        let share = c as f32 / total as f32;
        if share > dominant_share {
            dominant_share = share;
        }
        if total >= 3 && share >= 0.70 && dominant_type.is_none() {
            dominant_type = Some(rt.clone());
            issues.push(format!("{rt} 题型占比过高 ({:.0}%)", share * 100.0));
        }
    }

    let mut hint_hit = true;
    let mut missing_hint_types = Vec::new();
    let mut hit_score = 1.0f32;
    if let Some(hints) = template_hint_types(tpl) {
        let any_hit = hints.iter().any(|h| counts.contains_key(*h));
        if !any_hit {
            hint_hit = false;
            hit_score = 0.45;
            missing_hint_types = hints.iter().map(|s| (*s).to_string()).collect();
            issues.push(format!(
                "课时 {}（template={tpl}）未包含推荐核心题型：{}",
                lesson.id,
                missing_hint_types.join(", ")
            ));
        }
    }

    if tpl == "listening" {
        let has_phases = lesson
            .content
            .get("listeningPhases")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        if !has_phases {
            hit_score = hit_score.min(0.40);
            issues.push(format!("listening 课时 {} 缺少 listeningPhases", lesson.id));
        }
    }

    let diversity = (unique as f32 / 3.0).min(1.0);
    let mut score = 0.55 * diversity + 0.45 * hit_score;
    if dominant_type.is_some() {
        score = (score - 0.15).max(0.0);
    }
    let balanced = issues.is_empty() && hint_hit && dominant_type.is_none();

    LessonBalanceReport {
        balanced,
        total,
        unique,
        counts,
        hint_hit,
        missing_hint_types,
        dominant_type,
        dominant_share,
        score: score.clamp(0.0, 1.0),
        issues,
    }
}

/// Evaluate spiral vocabulary gaps across lessons in a section
/// (mirrors `content_quality.py:evaluate_unit_spiral`).
pub fn evaluate_unit_spiral(section: &Section) -> UnitSpiralReport {
    let mut word_map: HashMap<String, String> = HashMap::new(); // id -> term
    if let Some(words) = section.extra.get("words").and_then(Value::as_array) {
        for w in words {
            if let Some(wid) = w
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let term = w
                    .get("term")
                    .or_else(|| w.get("word"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                word_map.insert(wid.to_string(), term);
            }
        }
    }

    let ordered_lessons: Vec<&Lesson> = section
        .units
        .iter()
        .flat_map(|u| u.lessons.iter())
        .collect();

    // Precompute per-lesson `(word_ids, folded_texts)` once in O(L * I) instead of
    // re-folding per `(word, lesson, item)`.
    let mut intro_order: Vec<String> = Vec::new();
    let mut intro_lesson: HashMap<String, (usize, String)> = HashMap::new();
    let mut lesson_indices: Vec<(HashSet<String>, Vec<String>)> =
        Vec::with_capacity(ordered_lessons.len());

    for (idx, lesson) in ordered_lessons.iter().enumerate() {
        let items = iter_lesson_interactions(lesson);
        let mut word_ids: HashSet<String> = HashSet::new();
        let mut folded_texts: Vec<String> = Vec::new();

        if let Some(wfm) = lesson
            .content
            .get("readingPassage")
            .and_then(|rp| rp.get("wordFormMap"))
            .and_then(Value::as_object)
        {
            for v in wfm.values() {
                if let Some(s) = v.as_str() {
                    word_ids.insert(s.to_string());
                }
            }
        }

        for it in &items {
            if let Some(wid) = it
                .get("wordId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                word_ids.insert(wid.to_string());
                if word_map.contains_key(wid) && !intro_lesson.contains_key(wid) {
                    intro_order.push(wid.to_string());
                    intro_lesson.insert(wid.to_string(), (idx, lesson.id.clone()));
                }
            }
            for arr_field in ["options", "choices", "scrambled", "correct"] {
                if let Some(arr) = it.get(arr_field).and_then(Value::as_array) {
                    for v in arr {
                        if let Some(s) = v.as_str() {
                            folded_texts.push(fold_turkish(s));
                        }
                    }
                }
            }
            for str_field in [
                "expected",
                "expectedAnswer",
                "answer",
                "targetText",
                "prompt",
                "sentence",
            ] {
                if let Some(s) = it.get(str_field).and_then(Value::as_str) {
                    folded_texts.push(fold_turkish(s));
                }
            }
        }
        lesson_indices.push((word_ids, folded_texts));
    }

    let mut surfaced: HashSet<String> = HashSet::new();
    for (wid, (intro_idx, _)) in &intro_lesson {
        let term = word_map.get(wid).map(String::as_str).unwrap_or("");
        let folded_term = fold_turkish(term);
        let allow_substr = folded_term.chars().count() > 2;
        for (l_word_ids, l_folded_texts) in lesson_indices.iter().skip(intro_idx + 1) {
            if l_word_ids.contains(wid.as_str()) {
                surfaced.insert(wid.clone());
                break;
            }
            if !folded_term.is_empty()
                && l_folded_texts
                    .iter()
                    .any(|v| v == &folded_term || (allow_substr && v.contains(&folded_term)))
            {
                surfaced.insert(wid.clone());
                break;
            }
        }
    }

    let mut unsurfaced = Vec::new();
    for wid in &intro_order {
        if !surfaced.contains(wid) {
            if let Some((_, intro_lid)) = intro_lesson.get(wid) {
                unsurfaced.push(UnsurfacedWord {
                    word_id: wid.clone(),
                    term: word_map.get(wid).cloned().unwrap_or_default(),
                    intro_lesson_id: intro_lid.clone(),
                    section_id: section.id.clone(),
                });
            }
        }
    }

    UnitSpiralReport {
        section_id: section.id.clone(),
        total_introduced: intro_lesson.len(),
        surfaced_count: surfaced.len(),
        unsurfaced_count: unsurfaced.len(),
        unsurfaced,
    }
}

/// Canonical Chinese fix hint for a single quality dimension
/// (mirrors `content_quality.py:build_quality_fix_hint_for_dimension`).
pub fn build_quality_fix_hint_for_dimension(dim: &str) -> String {
    match dim.trim() {
        "coverage" => "补全空课时内容，并确保章节 words[] 中的核心词汇在至少一道非 showWord 练习题中复现".to_string(),
        "balance" => "丰富每课的互动题型组合（如 fillBlank、reorderSentence、translateSentence），匹配模板推荐题型并避免单一题型占比 ≥70%".to_string(),
        "distractor" => "确保每道选择题提供 3-4 个不重复、长度相近且有区分度的干扰项，且 correctIndex 在合法范围内".to_string(),
        "level_fit" => "按当前 CEFR 等级控制每课新词上限与目标句词数上限，消除伪填空/歧义题并保持合理题量".to_string(),
        "audio_ready" => "为所有听力阶段（listeningPhases）及听力题（listenAndPick/typeTheWord/listenOnly）补齐 audioAsset 与完整 transcript".to_string(),
        "resource_hygiene" => "消除悬空资源引用（wordId/expressionId/grammarPointId）、补全 [待补] 占位与空释义，并清理 needs-review/auto-fix 标签".to_string(),
        other => format!("按「{other}」相关教学法与规范要求整体改进草稿并保留全部既有 ID"),
    }
}

/// Build a detailed fix hint for one quality dimension using a specific `QualityReport`.
pub fn build_quality_fix_hint_for_report_dimension(report: &QualityReport, dim: &str) -> String {
    let d = if dim.trim().is_empty() {
        "coverage"
    } else {
        dim.trim()
    };
    let score = report
        .dimensions
        .iter()
        .find(|x| x.dimension == d)
        .map(|x| x.score)
        .unwrap_or(0.0);
    let mut lines = vec![format!(
        "请优先提升内容质量维度「{d}」（当前 {:.2}；保持全部 id 不变）：",
        score
    )];
    let matched: Vec<&ContentQualityIssue> =
        report.issues.iter().filter(|i| i.dimension == d).collect();
    if matched.is_empty() {
        lines.push(format!("- {}", build_quality_fix_hint_for_dimension(d)));
    } else {
        for iss in matched.into_iter().take(16) {
            if iss.lesson_id.is_empty() {
                lines.push(format!("- {}", iss.message));
            } else {
                lines.push(format!("- [{}] {}", iss.lesson_id, iss.message));
            }
        }
    }
    lines.join("\n")
}

fn estimate_sentence_words(text: &str) -> usize {
    let t = text.trim();
    if t.is_empty() {
        return 0;
    }
    let parts: Vec<&str> = t.split_whitespace().collect();
    if parts.len() >= 2 {
        return parts.len();
    }
    t.chars().count().clamp(1, 40)
}

fn is_listening_runtime_type(rt: &str) -> bool {
    matches!(rt, "listenAndPick" | "typeTheWord" | "listenOnly")
        || rt.to_ascii_lowercase().contains("listen")
}

/// 6-dimension + `pedagogy.rs` + `ai_bench.rs` deterministic quality scorer (0.0 ..= 1.0),
/// matching the retired Python editor.
pub fn score_section_quality(section: &Section) -> QualityReport {
    score_section_quality_with_errors(section, &[])
}

/// 6-dimension quality scorer incorporating external validator structural errors.
pub fn score_section_quality_with_errors(
    section: &Section,
    structural_errors: &[String],
) -> QualityReport {
    let mut lesson_count = 0usize;
    let mut empty_lessons = 0usize;
    let mut rts: HashSet<&str> = HashSet::new();
    let mut notes = Vec::new();
    let mut issues = Vec::new();

    let sec_level = section.level.as_deref().unwrap_or("A1");
    let rule = level_rule(sec_level);
    let (embedded_words, _embedded_exprs, _embedded_grammar) = extract_section_resources(section);
    let vocab_roles = build_vocab_role_map(&embedded_words);

    // 1. Collect section defined words for coverage check (pre-folding terms once)
    let mut word_hits: HashMap<String, usize> = HashMap::new();
    let mut word_terms: Vec<(String, String, String)> = Vec::new();
    if let Some(words) = section.extra.get("words").and_then(Value::as_array) {
        for w in words {
            if let Some(wid) = w
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let term = w
                    .get("term")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let folded = fold_turkish(&term);
                word_hits.insert(wid.to_string(), 0);
                word_terms.push((wid.to_string(), term, folded));
            }
        }
    }

    let mut balance_scores: Vec<f32> = Vec::new();
    let mut mcq_total = 0usize;
    let mut mcq_penalties = 0.0f32;
    let mut dup_count = 0usize;
    let mut sentence_checked = 0usize;
    let mut sentence_long_hits = 0usize;
    let mut pedagogy_level_penalties = 0usize;

    let mut listening_lessons = 0usize;
    let mut phase_count = 0usize;
    let mut empty_phases = 0usize;
    let mut listening_phase_missing = 0usize;
    let mut listening_item_count = 0usize;
    let mut listening_item_missing = 0usize;
    let mut missing_rt_items = 0usize;
    let mut blob_buf = String::new();

    for u in &section.units {
        for l in &u.lessons {
            lesson_count += 1;
            if l.is_empty() {
                empty_lessons += 1;
                issues.push(ContentQualityIssue {
                    dimension: "coverage".to_string(),
                    severity: "error".to_string(),
                    lesson_id: l.id.clone(),
                    message: format!("课时「{}」为空课时，缺少内容或互动题", l.name),
                });
            }

            let items = iter_lesson_interactions(l);
            for it in &items {
                if let Some(rt) = it.get("runtimeType").and_then(Value::as_str) {
                    rts.insert(rt);
                }
            }

            // Per-lesson balance evaluation reusing already-collected items
            let bal = evaluate_lesson_balance_with_items(l, &items);
            balance_scores.push(bal.score);
            for msg in bal.issues {
                issues.push(ContentQualityIssue {
                    dimension: "balance".to_string(),
                    severity: "warning".to_string(),
                    lesson_id: l.id.clone(),
                    message: msg,
                });
            }

            // Canonical pedagogy evaluation reusing prebuilt `VocabRoleMap`
            let ped_findings = evaluate_lesson_pedagogy_with_roles(l, sec_level, &vocab_roles);
            for pf in ped_findings {
                let dim = if pf.code.starts_with("level_") {
                    pedagogy_level_penalties += 1;
                    "level_fit"
                } else if pf.code.contains("ambiguous") || pf.code == "answer_position" {
                    "distractor"
                } else {
                    "balance"
                };
                issues.push(ContentQualityIssue {
                    dimension: dim.to_string(),
                    severity: "warning".to_string(),
                    lesson_id: l.id.clone(),
                    message: pf.message,
                });
            }

            // Listening phases check (borrowed `&[Value]`, zero cloning)
            let phases: &[Value] = l
                .content
                .get("listeningPhases")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let tpl = l.template.as_deref().unwrap_or("");
            let has_listen_items = items.iter().any(|it| {
                is_listening_runtime_type(
                    it.get("runtimeType").and_then(Value::as_str).unwrap_or(""),
                )
            });
            if tpl == "listening" || !phases.is_empty() || has_listen_items {
                listening_lessons += 1;
                phase_count += phases.len();
                for ph in phases {
                    let pid = ph.get("id").and_then(Value::as_str).unwrap_or("?");
                    let ph_type = ph.get("type").and_then(Value::as_str).unwrap_or("");
                    let ph_items = ph.get("items").and_then(Value::as_array);
                    if ph_type != "summary" && ph_items.map(Vec::len).unwrap_or(0) == 0 {
                        empty_phases += 1;
                        issues.push(ContentQualityIssue {
                            dimension: "audio_ready".to_string(),
                            severity: "warning".to_string(),
                            lesson_id: l.id.clone(),
                            message: format!("listening 阶段 {pid} 无题目"),
                        });
                    }
                    let has_audio = ph
                        .get("audioAsset")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty());
                    let has_tr = ph
                        .get("transcript")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty());
                    if !has_audio || !has_tr {
                        listening_phase_missing += 1;
                        issues.push(ContentQualityIssue {
                            dimension: "audio_ready".to_string(),
                            severity: "warning".to_string(),
                            lesson_id: l.id.clone(),
                            message: format!(
                                "听力课时「{}」阶段 {pid} 缺少 audioAsset 或 transcript",
                                l.name
                            ),
                        });
                    }
                }
            }

            // Item-level checks (coverage, distractor, level_fit, audio_ready, hygiene)
            for it in &items {
                let rt = it.get("runtimeType").and_then(Value::as_str).unwrap_or("");
                if rt.is_empty() {
                    missing_rt_items += 1;
                }

                // Coverage: non-showWord practice hits for section words[]
                if rt != "showWord" && !word_hits.is_empty() {
                    if let Some(wid) = it.get("wordId").and_then(Value::as_str) {
                        if let Some(h) = word_hits.get_mut(wid) {
                            *h += 1;
                        }
                    }
                    for key in ["wordIds", "correctWordIds"] {
                        if let Some(arr) = it.get(key).and_then(Value::as_array) {
                            for cid in arr.iter().filter_map(Value::as_str) {
                                if let Some(h) = word_hits.get_mut(cid) {
                                    *h += 1;
                                }
                            }
                        }
                    }
                    blob_buf.clear();
                    for f in ["expected", "source", "prompt", "sentence", "answer"] {
                        if let Some(s) = it.get(f).and_then(Value::as_str) {
                            if !blob_buf.is_empty() {
                                blob_buf.push(' ');
                            }
                            blob_buf.push_str(s);
                        }
                    }
                    if let Some(opts) = it.get("options").and_then(Value::as_array) {
                        for o in opts.iter().filter_map(Value::as_str) {
                            if !blob_buf.is_empty() {
                                blob_buf.push(' ');
                            }
                            blob_buf.push_str(o);
                        }
                    }
                    let folded_blob = fold_turkish(&blob_buf);
                    for (wid, _term, folded_term) in &word_terms {
                        if !folded_term.is_empty() && folded_blob.contains(folded_term.as_str()) {
                            if let Some(h) = word_hits.get_mut(wid) {
                                *h += 1;
                            }
                        }
                    }
                }

                // Distractor checks on any item with `options` (>= 2) or MCQ runtimeType
                let opts_arr = it.get("options").and_then(Value::as_array);
                let is_mcq_rt = matches!(rt, "multipleChoice" | "listenAndPick" | "readingMcq");
                if is_mcq_rt || opts_arr.is_some_and(|a| a.len() >= 2) {
                    mcq_total += 1;
                    let opts: Vec<String> = opts_arr
                        .map(|arr| {
                            arr.iter()
                                .map(|v| match v {
                                    Value::String(s) => s.trim().to_string(),
                                    other => other.to_string(),
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let uniq: HashSet<&String> = opts.iter().collect();
                    if opts.len() != uniq.len() {
                        mcq_penalties += 1.0;
                        if opts.len() >= 2 {
                            dup_count += 1;
                        }
                        issues.push(ContentQualityIssue {
                            dimension: "distractor".to_string(),
                            severity: "error".to_string(),
                            lesson_id: l.id.clone(),
                            message: format!("课时「{}」选择题 options 存在重复项", l.name),
                        });
                    }
                    let nonempty: Vec<&String> = opts.iter().filter(|s| !s.is_empty()).collect();
                    if nonempty.len() < 2 || (is_mcq_rt && nonempty.len() < 3) {
                        mcq_penalties += 1.0;
                        issues.push(ContentQualityIssue {
                            dimension: "distractor".to_string(),
                            severity: "warning".to_string(),
                            lesson_id: l.id.clone(),
                            message: format!(
                                "课时「{}」选择题有效选项不足（仅 {} 个）",
                                l.name,
                                nonempty.len()
                            ),
                        });
                    }
                    // Option length-outlier ratio (>= 3x && >= 12)
                    if let (Some(min_len), Some(max_len)) = (
                        nonempty.iter().map(|s| s.chars().count()).min(),
                        nonempty.iter().map(|s| s.chars().count()).max(),
                    ) {
                        if max_len >= 3 * min_len.max(1) && max_len >= 12 {
                            mcq_penalties += 0.5;
                            issues.push(ContentQualityIssue {
                                dimension: "distractor".to_string(),
                                severity: "warning".to_string(),
                                lesson_id: l.id.clone(),
                                message: format!(
                                    "课时「{}」选项长度差异过大（最短 {min_len} vs 最长 {max_len}）",
                                    l.name
                                ),
                            });
                        }
                    }
                    // correctIndex bounds check
                    if let Some(ci) = it.get("correctIndex").and_then(Value::as_i64) {
                        if ci < 0 || (ci as usize) >= opts.len() {
                            mcq_penalties += 1.0;
                            issues.push(ContentQualityIssue {
                                dimension: "distractor".to_string(),
                                severity: "error".to_string(),
                                lesson_id: l.id.clone(),
                                message: format!(
                                    "课时「{}」选择题 correctIndex={ci} 越界（选项数 {}）",
                                    l.name,
                                    opts.len()
                                ),
                            });
                        }
                    }
                }

                // Level fit: target sentence word caps
                let sentence_candidates: Vec<String> = match rt {
                    "reorderSentence" => it
                        .get("correct")
                        .and_then(Value::as_array)
                        .map(|a| {
                            vec![a
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")]
                        })
                        .unwrap_or_default(),
                    "translateSentence" | "typeTheWord" | "dictation" => it
                        .get("expected")
                        .and_then(Value::as_str)
                        .map(|s| vec![s.to_string()])
                        .unwrap_or_default(),
                    "fillBlank" => it
                        .get("answer")
                        .and_then(Value::as_str)
                        .map(|s| vec![s.to_string()])
                        .unwrap_or_default(),
                    "readingShortAnswer" => it
                        .get("expectedAnswer")
                        .and_then(Value::as_str)
                        .map(|s| vec![s.to_string()])
                        .unwrap_or_default(),
                    "readAloud" => it
                        .get("targetText")
                        .and_then(Value::as_str)
                        .map(|s| vec![s.to_string()])
                        .unwrap_or_default(),
                    "listenOnly" => it
                        .get("transcript")
                        .and_then(Value::as_str)
                        .map(|s| vec![s.to_string()])
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
                for cand in sentence_candidates {
                    if cand.trim().is_empty() {
                        continue;
                    }
                    sentence_checked += 1;
                    let wc = estimate_sentence_words(&cand);
                    if wc > rule.sentence_words {
                        sentence_long_hits += 1;
                        if sentence_long_hits <= 5 {
                            issues.push(ContentQualityIssue {
                                dimension: "level_fit".to_string(),
                                severity: "warning".to_string(),
                                lesson_id: l.id.clone(),
                                message: format!(
                                    "目标句约 {wc} 词，偏长于 {sec_level} 建议（≤{}）",
                                    rule.sentence_words
                                ),
                            });
                        }
                    }
                }

                // Audio ready: item-level listening items
                if is_listening_runtime_type(rt) {
                    listening_item_count += 1;
                    let audio = it
                        .get("audioAsset")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    let tr = it
                        .get("transcript")
                        .or_else(|| it.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    let has_audio = !audio.is_empty();
                    let mut has_tr = !tr.is_empty();
                    if !has_tr && has_audio {
                        has_tr = phases.iter().any(|ph| {
                            ph.get("audioAsset").and_then(Value::as_str).map(str::trim)
                                == Some(audio)
                                && ph
                                    .get("transcript")
                                    .and_then(Value::as_str)
                                    .is_some_and(|s| !s.trim().is_empty())
                        });
                    }
                    if !has_audio && !has_tr {
                        listening_item_missing += 1;
                        issues.push(ContentQualityIssue {
                            dimension: "audio_ready".to_string(),
                            severity: "warning".to_string(),
                            lesson_id: l.id.clone(),
                            message: format!(
                                "课时「{}」听力题 ({rt}) 缺少 audioAsset / transcript",
                                l.name
                            ),
                        });
                    } else if has_audio && !has_tr {
                        listening_item_missing += 1;
                        issues.push(ContentQualityIssue {
                            dimension: "audio_ready".to_string(),
                            severity: "warning".to_string(),
                            lesson_id: l.id.clone(),
                            message: format!(
                                "课时「{}」听力题 ({rt}) 有音频但缺少 transcript",
                                l.name
                            ),
                        });
                    }
                }
            }
        }
    }

    if lesson_count == 0 {
        return QualityReport {
            mean: 0.0,
            lesson_count: 0,
            empty_lessons: 0,
            unique_interaction_types: 0,
            dimensions: Vec::new(),
            issues: Vec::new(),
            notes: vec!["章节没有课时".to_string()],
        };
    }

    // Dimension 1: coverage (word practice coverage blended with non-empty lesson ratio)
    let non_empty_ratio = (lesson_count - empty_lessons) as f32 / lesson_count as f32;
    let coverage = if word_hits.is_empty() {
        non_empty_ratio
    } else {
        let covered_words = word_hits.values().filter(|&&n| n > 0).count();
        for (wid, term, _folded) in &word_terms {
            if word_hits.get(wid).copied().unwrap_or(0) == 0 {
                let display = if term.is_empty() {
                    wid.as_str()
                } else {
                    term.as_str()
                };
                issues.push(ContentQualityIssue {
                    dimension: "coverage".to_string(),
                    severity: "warning".to_string(),
                    lesson_id: String::new(),
                    message: format!("词「{display}」未在练习中复现（仅 showWord 或未引用）"),
                });
            }
        }
        let word_cov = covered_words as f32 / word_hits.len() as f32;
        (word_cov * non_empty_ratio).clamp(0.0, 1.0)
    };
    if empty_lessons > 0 {
        notes.push(format!("{empty_lessons} 节空课"));
    }

    // Dimension 2: balance (average per-lesson balance score)
    let balance = if balance_scores.is_empty() {
        0.0
    } else {
        (balance_scores.iter().sum::<f32>() / balance_scores.len() as f32).clamp(0.0, 1.0)
    };
    if rts.len() < 3 {
        notes.push(format!("题型较单一（仅 {} 种）", rts.len()));
    }

    // Dimension 3: distractor (penalties + duplicate options cap at 0.5)
    let mut distractor = if mcq_total == 0 {
        1.0
    } else {
        (1.0 - (mcq_penalties / mcq_total as f32)).clamp(0.0, 1.0)
    };
    if dup_count > 0 && distractor > 0.5 {
        distractor = 0.5;
    }
    if distractor < 0.85 {
        notes.push("部分选择题干扰项不足、长度失衡或存在重复/越界".to_string());
    }

    // Dimension 4: level_fit (CEFR per-lesson word cap + target sentence word cap + pedagogy)
    let mut level_fit = 1.0f32;
    let words_per_lesson = embedded_words.len() as f32 / lesson_count as f32;
    if words_per_lesson > rule.max_new_words as f32 {
        level_fit -= 0.35;
        issues.push(ContentQualityIssue {
            dimension: "level_fit".to_string(),
            severity: "warning".to_string(),
            lesson_id: String::new(),
            message: format!(
                "{sec_level} 平均每课词量约 {words_per_lesson:.1}，超过建议上限 {}",
                rule.max_new_words
            ),
        });
    }
    if sentence_checked > 0 {
        let ratio_long = sentence_long_hits as f32 / sentence_checked as f32;
        level_fit -= (ratio_long * 0.8).min(0.5);
    }
    if pedagogy_level_penalties > 0 {
        level_fit -= (pedagogy_level_penalties as f32 * 0.08).min(0.3);
        notes.push(format!("CEFR 等级适配提示 {pedagogy_level_penalties} 条"));
    }
    let level_fit = level_fit.clamp(0.0, 1.0);

    // Dimension 5: audio_ready (listeningPhases + item-level listening items)
    let audio_ready = if listening_lessons == 0 && listening_item_count == 0 {
        1.0
    } else {
        let mut s = 1.0f32;
        if empty_phases > 0 {
            s -= (0.15 * empty_phases as f32).min(0.4);
        }
        if listening_phase_missing > 0 && phase_count > 0 {
            s -= (0.4 * (listening_phase_missing as f32 / phase_count as f32)).min(0.4);
        }
        if listening_item_count > 0 {
            s -= (0.5 * (listening_item_missing as f32 / listening_item_count as f32)).min(0.6);
        } else if listening_lessons > 0 && phase_count > 0 && empty_phases == phase_count {
            s = 0.25;
        }
        s.clamp(0.0, 1.0)
    };
    if audio_ready < 1.0 {
        notes.push("部分听力阶段或听力题缺少 audioAsset / transcript".to_string());
    }

    // Dimension 6: resource_hygiene (ai_bench probes + structural errors + missing runtimeType)
    let hygiene = probe_section_hygiene_with_errors(section, structural_errors);
    for dref in &hygiene.dangling_refs {
        issues.push(ContentQualityIssue {
            dimension: "resource_hygiene".to_string(),
            severity: "error".to_string(),
            lesson_id: String::new(),
            message: format!("悬空引用：{dref}"),
        });
    }
    if hygiene.placeholder_count > 0 {
        issues.push(ContentQualityIssue {
            dimension: "resource_hygiene".to_string(),
            severity: "warning".to_string(),
            lesson_id: String::new(),
            message: format!("{} 个字段仍为 [待补]", hygiene.placeholder_count),
        });
    }
    if hygiene.needs_review_count > 0 {
        issues.push(ContentQualityIssue {
            dimension: "resource_hygiene".to_string(),
            severity: "warning".to_string(),
            lesson_id: String::new(),
            message: format!(
                "{} 条资源带 needs-review/auto-fix 标签",
                hygiene.needs_review_count
            ),
        });
    }
    if hygiene.empty_translation_count > 0 {
        issues.push(ContentQualityIssue {
            dimension: "resource_hygiene".to_string(),
            severity: "warning".to_string(),
            lesson_id: String::new(),
            message: format!(
                "{} 条资源 translation/explanation 为空",
                hygiene.empty_translation_count
            ),
        });
    }

    let word_denom = hygiene.word_count.max(1) as f32;
    let mut resource_hygiene = 1.0f32;
    resource_hygiene -= (hygiene.dangling_ref_count as f32 * 0.25).min(0.50);
    resource_hygiene -= ((hygiene.placeholder_count as f32 / word_denom) * 0.50).min(0.35);
    resource_hygiene -= ((hygiene.needs_review_count as f32 / word_denom) * 0.40).min(0.25);
    resource_hygiene -= ((hygiene.empty_translation_count as f32 / word_denom) * 0.30).min(0.20);
    if hygiene.error_count > 0 {
        resource_hygiene -= (hygiene.error_count as f32 * 0.10).min(0.40);
    }
    if missing_rt_items > 0 {
        resource_hygiene -= (missing_rt_items as f32 * 0.10).min(0.30);
    }
    let resource_hygiene = resource_hygiene.clamp(0.0, 1.0);
    if resource_hygiene < 1.0 {
        notes.push("存在资源卫生问题（悬空引用、[待补] 占位、空释义或结构错误）".to_string());
    }

    let dimensions = vec![
        QualityDimensionScore {
            dimension: "coverage".to_string(),
            label: "词汇与课时覆盖率".to_string(),
            score: coverage,
            fix_hint: (coverage < 1.0).then(|| build_quality_fix_hint_for_dimension("coverage")),
        },
        QualityDimensionScore {
            dimension: "balance".to_string(),
            label: "题型配比".to_string(),
            score: balance,
            fix_hint: (balance < 0.75).then(|| build_quality_fix_hint_for_dimension("balance")),
        },
        QualityDimensionScore {
            dimension: "distractor".to_string(),
            label: "干扰项质量".to_string(),
            score: distractor,
            fix_hint: (distractor < 0.85)
                .then(|| build_quality_fix_hint_for_dimension("distractor")),
        },
        QualityDimensionScore {
            dimension: "level_fit".to_string(),
            label: "CEFR 等级适配".to_string(),
            score: level_fit,
            fix_hint: (level_fit < 0.75).then(|| build_quality_fix_hint_for_dimension("level_fit")),
        },
        QualityDimensionScore {
            dimension: "audio_ready".to_string(),
            label: "听力就绪度".to_string(),
            score: audio_ready,
            fix_hint: (audio_ready < 1.0)
                .then(|| build_quality_fix_hint_for_dimension("audio_ready")),
        },
        QualityDimensionScore {
            dimension: "resource_hygiene".to_string(),
            label: "资源卫生健康度".to_string(),
            score: resource_hygiene,
            fix_hint: (resource_hygiene < 1.0)
                .then(|| build_quality_fix_hint_for_dimension("resource_hygiene")),
        },
    ];

    let mean = ((coverage + balance + distractor + level_fit + audio_ready + resource_hygiene)
        / 6.0)
        .clamp(0.0, 1.0);

    QualityReport {
        mean,
        lesson_count,
        empty_lessons,
        unique_interaction_types: rts.len(),
        dimensions,
        issues,
        notes,
    }
}

/// Deterministic rule-based resource auto-fix BEFORE LLM repair (mirrors `backend/ai/resource_fix.py`):
/// - ensures valid section/unit/lesson/stage IDs
/// - normalizes MCQ items (strips legacy `correctAnswer`, clamps `correctIndex`) across all containers
/// - hydrates referenced `grounded_pool` words/expressions/grammarPoints into `section.extra`
/// - synthesizes `[待补]` + `["auto-fix", "needs-review"]` stubs for any remaining dangling
///   `wordId` / `expressionId` / `grammarPointId` references not found in `grounded_pool`
///
/// Returns the number of rule-based fixes applied.
pub fn apply_rule_based_resource_fix(section: &mut Section, grounded_pool: &Value) -> usize {
    let mut fixes = 0usize;
    if section.id.trim().is_empty() {
        section.id = "section-draft".to_string();
        fixes += 1;
    }

    let mut referenced_word_ids = HashSet::new();
    let mut referenced_expr_ids = HashSet::new();
    let mut referenced_gp_ids = HashSet::new();
    // Preserve first-seen item context for best-effort stub synthesis
    let mut word_item_hints: HashMap<String, Value> = HashMap::new();
    let mut expr_item_hints: HashMap<String, Value> = HashMap::new();
    let mut gp_item_hints: HashMap<String, Value> = HashMap::new();

    for (ui_idx, u) in section.units.iter_mut().enumerate() {
        if u.id.trim().is_empty() {
            u.id = format!("{}-u{}", section.id, ui_idx + 1);
            fixes += 1;
        }
        for (li_idx, l) in u.lessons.iter_mut().enumerate() {
            if l.id.trim().is_empty() {
                l.id = format!("{}-l{}", u.id, li_idx + 1);
                fixes += 1;
            }
            if l.template
                .as_deref()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
            {
                l.template = Some("intro".to_string());
                fixes += 1;
            }
            // Fix item-level glitches in stages, subLessons[*].stages, listeningPhases, and questions
            if let Some(stages) = l.content.get_mut("stages").and_then(Value::as_array_mut) {
                fixes += normalize_stages_array(
                    stages,
                    &mut word_item_hints,
                    &mut expr_item_hints,
                    &mut gp_item_hints,
                );
            }
            if let Some(subs) = l
                .content
                .get_mut("subLessons")
                .and_then(Value::as_array_mut)
            {
                for (sub_i, sub) in subs.iter_mut().enumerate() {
                    if let Some(sub_obj) = sub.as_object_mut() {
                        if sub_obj
                            .get("id")
                            .and_then(Value::as_str)
                            .map(|s| s.trim().is_empty())
                            .unwrap_or(true)
                        {
                            sub_obj.insert(
                                "id".to_string(),
                                Value::String(format!("sl{}", sub_i + 1)),
                            );
                            fixes += 1;
                        }
                        if let Some(stages) =
                            sub_obj.get_mut("stages").and_then(Value::as_array_mut)
                        {
                            fixes += normalize_stages_array(
                                stages,
                                &mut word_item_hints,
                                &mut expr_item_hints,
                                &mut gp_item_hints,
                            );
                        }
                    }
                }
            }
            if let Some(phases) = l
                .content
                .get_mut("listeningPhases")
                .and_then(Value::as_array_mut)
            {
                for (pi, ph) in phases.iter_mut().enumerate() {
                    if let Some(ph_obj) = ph.as_object_mut() {
                        if ph_obj
                            .get("id")
                            .and_then(Value::as_str)
                            .map(|s| s.trim().is_empty())
                            .unwrap_or(true)
                        {
                            ph_obj.insert("id".to_string(), Value::String(format!("lp{}", pi + 1)));
                            fixes += 1;
                        }
                        if let Some(items) = ph_obj.get_mut("items").and_then(Value::as_array_mut) {
                            for item in items.iter_mut() {
                                fixes += normalize_item_rules(item);
                                record_item_ref_hints(
                                    item,
                                    &mut word_item_hints,
                                    &mut expr_item_hints,
                                    &mut gp_item_hints,
                                );
                            }
                        }
                    }
                }
            }
            if let Some(qs) = l.content.get_mut("questions").and_then(Value::as_array_mut) {
                for item in qs.iter_mut() {
                    fixes += normalize_item_rules(item);
                    record_item_ref_hints(
                        item,
                        &mut word_item_hints,
                        &mut expr_item_hints,
                        &mut gp_item_hints,
                    );
                }
            }

            let refs = l.collect_resource_refs();
            referenced_word_ids.extend(refs.words);
            referenced_expr_ids.extend(refs.expressions);
            referenced_gp_ids.extend(refs.grammar_points);
        }
    }

    // 1. Hydrate embedded section words/expressions/grammarPoints from grounded_pool if referenced
    fixes += hydrate_embedded_resources(
        section,
        grounded_pool,
        &["vocab", "words"],
        "words",
        &referenced_word_ids,
    );
    fixes += hydrate_embedded_resources(
        section,
        grounded_pool,
        &["expressions"],
        "expressions",
        &referenced_expr_ids,
    );
    fixes += hydrate_embedded_resources(
        section,
        grounded_pool,
        &["grammarPoints", "grammar"],
        "grammarPoints",
        &referenced_gp_ids,
    );

    // 2. Synthesize `[待补]` + `["auto-fix", "needs-review"]` stubs for any remaining dangling refs
    fixes += synthesize_dangling_stubs(
        section,
        "words",
        &referenced_word_ids,
        &word_item_hints,
        StubKind::Word,
    );
    fixes += synthesize_dangling_stubs(
        section,
        "expressions",
        &referenced_expr_ids,
        &expr_item_hints,
        StubKind::Expression,
    );
    fixes += synthesize_dangling_stubs(
        section,
        "grammarPoints",
        &referenced_gp_ids,
        &gp_item_hints,
        StubKind::GrammarPoint,
    );

    fixes
}

#[derive(Clone, Copy)]
enum StubKind {
    Word,
    Expression,
    GrammarPoint,
}

fn normalize_stages_array(
    stages: &mut [Value],
    word_hints: &mut HashMap<String, Value>,
    expr_hints: &mut HashMap<String, Value>,
    gp_hints: &mut HashMap<String, Value>,
) -> usize {
    let mut fixes = 0usize;
    for (si, st) in stages.iter_mut().enumerate() {
        if let Some(obj) = st.as_object_mut() {
            if obj
                .get("id")
                .and_then(Value::as_str)
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
            {
                obj.insert("id".to_string(), Value::String(format!("s{}", si + 1)));
                fixes += 1;
            }
            if let Some(items) = obj.get_mut("items").and_then(Value::as_array_mut) {
                for item in items.iter_mut() {
                    fixes += normalize_item_rules(item);
                    record_item_ref_hints(item, word_hints, expr_hints, gp_hints);
                }
            }
        }
    }
    fixes
}

fn record_item_ref_hints(
    item: &Value,
    word_hints: &mut HashMap<String, Value>,
    expr_hints: &mut HashMap<String, Value>,
    gp_hints: &mut HashMap<String, Value>,
) {
    if let Some(wid) = item
        .get("wordId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        word_hints
            .entry(wid.to_string())
            .or_insert_with(|| item.clone());
    }
    if let Some(wids) = item.get("wordIds").and_then(Value::as_array) {
        for wid in wids
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            word_hints
                .entry(wid.to_string())
                .or_insert_with(|| item.clone());
        }
    }
    if let Some(eid) = item
        .get("expressionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        expr_hints
            .entry(eid.to_string())
            .or_insert_with(|| item.clone());
    }
    if let Some(gid) = item
        .get("grammarPointId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        gp_hints
            .entry(gid.to_string())
            .or_insert_with(|| item.clone());
    }
}

fn synthesize_dangling_stubs(
    section: &mut Section,
    sec_key: &str,
    referenced_ids: &HashSet<String>,
    item_hints: &HashMap<String, Value>,
    kind: StubKind,
) -> usize {
    if referenced_ids.is_empty() {
        return 0;
    }
    let mut existing_ids: HashSet<String> = section
        .extra
        .get(sec_key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.get("id").and_then(Value::as_str).map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut sorted_refs: Vec<&String> = referenced_ids.iter().collect();
    sorted_refs.sort();

    let mut to_add = Vec::new();
    for id in sorted_refs {
        let id = id.trim();
        if id.is_empty() || !existing_ids.insert(id.to_string()) {
            continue;
        }
        let hint = item_hints.get(id);
        let stub = match kind {
            StubKind::Word => {
                let mut term = String::new();
                let mut translation = String::new();
                if let Some(item) = hint {
                    if let Some(ctx) = item
                        .get("context")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if let Some((lhs, rhs)) = ctx.split_once('—') {
                            term = lhs.trim().to_string();
                            translation = rhs.trim().to_string();
                        } else {
                            term = ctx.to_string();
                        }
                    }
                    if term.is_empty() {
                        term = item
                            .get("expected")
                            .or_else(|| item.get("source"))
                            .or_else(|| item.get("prompt"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(id)
                            .to_string();
                    }
                    if translation.is_empty() {
                        translation = item
                            .get("expectedAnswer")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("[待补]")
                            .to_string();
                    }
                }
                if term.is_empty() {
                    term = id.to_string();
                }
                if translation.is_empty() {
                    translation = "[待补]".to_string();
                }
                json!({
                    "id": id,
                    "term": term,
                    "translation": translation,
                    "pronunciation": Value::Null,
                    "audioAsset": Value::Null,
                    "tags": ["auto-fix", "needs-review"],
                })
            }
            StubKind::Expression => {
                let expected = hint
                    .and_then(|it| it.get("expected").or_else(|| it.get("expectedAnswer")))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id);
                let prompt = hint
                    .and_then(|it| it.get("prompt").or_else(|| it.get("source")))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("[待补]");
                json!({
                    "id": id,
                    "term": expected,
                    "translation": prompt,
                    "pronunciation": Value::Null,
                    "audioAsset": Value::Null,
                    "tags": ["auto-fix", "needs-review"],
                })
            }
            StubKind::GrammarPoint => {
                json!({
                    "id": id,
                    "title": id,
                    "explanation": "[待补]",
                    "exampleExpressionIds": [],
                    "exampleSentenceIds": [],
                    "practiceItems": [],
                    "tags": ["auto-fix", "needs-review"],
                })
            }
        };
        to_add.push(stub);
    }

    if to_add.is_empty() {
        return 0;
    }
    let added = to_add.len();
    let arr = section
        .extra
        .entry(sec_key.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(list) = arr.as_array_mut() {
        list.extend(to_add);
    }
    added
}

fn normalize_item_rules(item: &mut Value) -> usize {
    let mut fixes = 0usize;
    let Some(obj) = item.as_object_mut() else {
        return 0;
    };
    let rt = obj
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if matches!(
        rt.as_str(),
        "multipleChoice" | "listenAndPick" | "readingMcq"
    ) {
        // Remove non-schema correctAnswer if present
        if obj.remove("correctAnswer").is_some() {
            fixes += 1;
        }
        if let Some(opts) = obj.get("options").and_then(Value::as_array) {
            let len = opts.len();
            if len > 0 {
                let ci = obj.get("correctIndex").and_then(Value::as_u64).unwrap_or(0) as usize;
                if ci >= len {
                    obj.insert("correctIndex".to_string(), json!(0));
                    fixes += 1;
                }
            }
        }
    }
    fixes
}

fn hydrate_embedded_resources(
    section: &mut Section,
    pool: &Value,
    pool_keys: &[&str],
    sec_key: &str,
    referenced_ids: &HashSet<String>,
) -> usize {
    if referenced_ids.is_empty() {
        return 0;
    }
    let mut existing_ids: HashSet<String> = section
        .extra
        .get(sec_key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.get("id").and_then(Value::as_str).map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut to_add = Vec::new();
    for &pk in pool_keys {
        if let Some(pool_arr) = pool.get(pk).and_then(Value::as_array) {
            for entry in pool_arr {
                if let Some(id) = entry.get("id").and_then(Value::as_str) {
                    if referenced_ids.contains(id) && existing_ids.insert(id.to_string()) {
                        to_add.push(entry.clone());
                    }
                }
            }
        }
    }
    if to_add.is_empty() {
        return 0;
    }
    let added = to_add.len();
    let arr = section
        .extra
        .entry(sec_key.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(list) = arr.as_array_mut() {
        list.extend(to_add);
    }
    added
}

// ---------------------------------------------------------------------------
// Real LLM Second Passes: `ai_fill_needs_review` & `ai_fill_listening_gaps`
// ---------------------------------------------------------------------------

/// Scan embedded `words`, `expressions`, and `grammarPoints` for entries needing a second-pass
/// LLM completion (`[待补]` placeholder, `needs-review` / `auto-fix` tag, or empty gloss).
pub fn collect_needs_review_targets(section: &Section) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for key in ["words", "expressions"] {
        if let Some(arr) = section.extra.get(key).and_then(Value::as_array) {
            for entry in arr {
                if !entry.is_object() {
                    continue;
                }
                let has_flag_tag =
                    entry
                        .get("tags")
                        .and_then(Value::as_array)
                        .is_some_and(|tags| {
                            tags.iter().filter_map(Value::as_str).any(|t| {
                                let low = t.trim().to_ascii_lowercase();
                                low == "needs-review" || low == "auto-fix"
                            })
                        });
                let trans = entry
                    .get("translation")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let term = entry
                    .get("term")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if has_flag_tag
                    || trans.is_empty()
                    || trans.contains("[待补]")
                    || term.contains("[待补]")
                {
                    out.push((key.to_string(), entry.clone()));
                }
            }
        }
    }
    if let Some(arr) = section.extra.get("grammarPoints").and_then(Value::as_array) {
        for entry in arr {
            if !entry.is_object() {
                continue;
            }
            let has_flag_tag = entry
                .get("tags")
                .and_then(Value::as_array)
                .is_some_and(|tags| {
                    tags.iter().filter_map(Value::as_str).any(|t| {
                        let low = t.trim().to_ascii_lowercase();
                        low == "needs-review" || low == "auto-fix"
                    })
                });
            let expl = entry
                .get("explanation")
                .or_else(|| entry.get("summary"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if has_flag_tag || expl.is_empty() || expl.contains("[待补]") {
                out.push(("grammarPoints".to_string(), entry.clone()));
            }
        }
    }
    out
}

/// Real LLM second pass filling `[待补]` / `needs-review` / `auto-fix` vocab, expression,
/// and grammar entries in `section`, stripping `"needs-review"` and `"auto-fix"` tags on success
/// (mirrors `backend/ai/section_ops.py:fill_needs_review_resources`).
pub async fn ai_fill_needs_review(
    client: &AiClient,
    cfg: &AiConfig,
    section: &mut Section,
    target_lang: &str,
    source_lang: &str,
    cancel: Option<&AtomicBool>,
) -> Result<usize, AiError> {
    let targets = collect_needs_review_targets(section);
    if targets.is_empty() {
        return Ok(0);
    }

    let payload: Vec<Value> = targets
        .iter()
        .map(|(bucket, entry)| {
            json!({
                "bucket": bucket,
                "id": entry.get("id").and_then(Value::as_str).unwrap_or(""),
                "term": entry.get("term").or_else(|| entry.get("title")).and_then(Value::as_str).unwrap_or(""),
                "translation": entry.get("translation").and_then(Value::as_str).unwrap_or(""),
                "pronunciation": entry.get("pronunciation").and_then(Value::as_str).unwrap_or(""),
                "title": entry.get("title").and_then(Value::as_str).unwrap_or(""),
                "explanation": entry.get("explanation").and_then(Value::as_str).unwrap_or(""),
                "tags": entry.get("tags").cloned().unwrap_or_else(|| json!([])),
            })
        })
        .collect();

    let prompt = format!(
        "你是语言课程词条补全助手。目标语：{target_lang}；释义语：{source_lang}。\n\
         下列条目缺少可靠释义或带有待审标记（[待补]/needs-review/auto-fix）。\
         请为每一项补全可教的 term、translation、pronunciation、tags（grammarPoints 用 title/explanation）。\n\
         只返回 JSON 对象：{{\"entries\":[{{\"id\":\"...\",\"term\":\"...\",\"translation\":\"...\",\
         \"pronunciation\":\"...\",\"tags\":[\"...\"],\"title\":\"...\",\"explanation\":\"...\"}}]}}\n\
         要求：严禁修改 id；translation/explanation 禁止空或「[待补]」；不要包含 needs-review 或 auto-fix 标签。\n\n{}",
        serde_json::to_string(&json!({ "entries": payload })).unwrap_or_default()
    );

    let val = client
        .chat_json(
            cfg,
            &[
                ChatMessage::system(
                    "You complete language-course glossary entries. Output ONLY valid JSON, no prose, no markdown fences.",
                ),
                ChatMessage::user(prompt),
            ],
            None,
            cancel,
        )
        .await?;

    let Some(updates) = val.get("entries").and_then(Value::as_array) else {
        return Ok(0);
    };
    let mut by_id: HashMap<String, &Value> = HashMap::new();
    for u in updates {
        if let Some(id) = u
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            by_id.insert(id.to_string(), u);
        }
    }

    let mut updated = 0usize;
    for key in ["words", "expressions", "grammarPoints"] {
        if let Some(arr) = section.extra.get_mut(key).and_then(Value::as_array_mut) {
            for entry in arr.iter_mut() {
                let Some(obj) = entry.as_object_mut() else {
                    continue;
                };
                let uid = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let Some(patch) = by_id.get(&uid) else {
                    continue;
                };
                if key == "grammarPoints" {
                    let expl = patch
                        .get("explanation")
                        .or_else(|| patch.get("translation"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if !expl.is_empty() && !expl.contains("[待补]") {
                        if let Some(title) = patch
                            .get("title")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            obj.insert("title".to_string(), Value::String(title.to_string()));
                        }
                        obj.insert("explanation".to_string(), Value::String(expl.to_string()));
                        strip_review_tags(obj, patch.get("tags").and_then(Value::as_array));
                        updated += 1;
                    }
                } else {
                    let trans = patch
                        .get("translation")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if !trans.is_empty() && !trans.contains("[待补]") {
                        if let Some(term) = patch
                            .get("term")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            obj.insert("term".to_string(), Value::String(term.to_string()));
                        }
                        obj.insert("translation".to_string(), Value::String(trans.to_string()));
                        if let Some(pron) = patch
                            .get("pronunciation")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            obj.insert(
                                "pronunciation".to_string(),
                                Value::String(pron.to_string()),
                            );
                        }
                        strip_review_tags(obj, patch.get("tags").and_then(Value::as_array));
                        updated += 1;
                    }
                }
            }
        }
    }

    Ok(updated)
}

fn strip_review_tags(obj: &mut Map<String, Value>, patch_tags: Option<&Vec<Value>>) {
    let mut cleaned: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let existing = obj
        .get("tags")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for v in existing
        .into_iter()
        .chain(patch_tags.cloned().unwrap_or_default())
    {
        if let Some(t) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let low = t.to_ascii_lowercase();
            if low == "needs-review" || low == "auto-fix" {
                continue;
            }
            if seen.insert(low) {
                cleaned.push(Value::String(t.to_string()));
            }
        }
    }
    obj.insert("tags".to_string(), Value::Array(cleaned));
}

/// Separate step for filling empty lessons when `empty_lessons > 0`.
pub async fn ai_fill_empty_lessons(
    client: &AiClient,
    cfg: &AiConfig,
    section: &mut Section,
    target_lang: &str,
    cancel: Option<&AtomicBool>,
) -> Result<usize, AiError> {
    let level = section.level.clone().unwrap_or_else(|| "A1".to_string());
    let mut filled_count = 0usize;
    for u in &mut section.units {
        for l in &mut u.lessons {
            if !l.is_empty() {
                continue;
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(AiError::Cancelled);
            }
            let tpl_str = l.template.as_deref().unwrap_or("intro");
            let ped = pedagogy_prompt_block(&level, target_lang, tpl_str);
            let fp = format!(
                "课时 `{}` ({}) 目前为空，请按模板 `{tpl_str}` 补齐完整可教内容，严格保留 id=\"{}\"，仅输出合法 Lesson JSON。\n\n{ped}",
                l.name, l.id, l.id
            );
            if let Ok(v) = client
                .chat_json(
                    cfg,
                    &[
                        ChatMessage::system("你是 Turna 课时补全专家，仅输出合法 Lesson JSON。"),
                        ChatMessage::user(fp),
                    ],
                    None,
                    cancel,
                )
                .await
            {
                if let Ok(mut filled) = serde_json::from_value::<Lesson>(v) {
                    filled.id = l.id.clone();
                    if filled.template.is_none() {
                        filled.template = l.template.clone();
                    }
                    *l = filled;
                    filled_count += 1;
                }
            }
        }
    }
    Ok(filled_count)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListeningGap {
    /// `"phase"` or `"item"`
    pub kind: String,
    pub id: String,
    pub lesson_id: String,
    pub runtime_type: String,
    pub prompt: String,
    pub existing_audio: String,
    pub existing_transcript: String,
}

fn has_listening_gap_obj(obj: &Map<String, Value>) -> bool {
    let audio = obj
        .get("audioAsset")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let tr = obj
        .get("transcript")
        .or_else(|| obj.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    audio.is_empty() || tr.is_empty()
}

/// Collect both `listeningPhases` AND item-level listening items (`listenAndPick`, `typeTheWord`,
/// `listenOnly`) missing `audioAsset` or `transcript`.
pub fn collect_listening_gaps(section: &Section) -> Vec<ListeningGap> {
    let mut out = Vec::new();
    for u in &section.units {
        for l in &u.lessons {
            if let Some(phases) = l.content.get("listeningPhases").and_then(Value::as_array) {
                for (pi, ph) in phases.iter().enumerate() {
                    if let Some(obj) = ph.as_object() {
                        if has_listening_gap_obj(obj) {
                            let pid = obj
                                .get("id")
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("{}-ph{}", l.id, pi + 1));
                            out.push(ListeningGap {
                                kind: "phase".to_string(),
                                id: pid,
                                lesson_id: l.id.clone(),
                                runtime_type: obj
                                    .get("type")
                                    .and_then(Value::as_str)
                                    .unwrap_or("listeningPhase")
                                    .to_string(),
                                prompt: obj
                                    .get("name")
                                    .or_else(|| obj.get("title"))
                                    .and_then(Value::as_str)
                                    .unwrap_or(&l.name)
                                    .to_string(),
                                existing_audio: obj
                                    .get("audioAsset")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim()
                                    .to_string(),
                                existing_transcript: obj
                                    .get("transcript")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim()
                                    .to_string(),
                            });
                        }
                    }
                }
            }
            for (idx, it) in iter_lesson_interactions(l).into_iter().enumerate() {
                let Some(obj) = it.as_object() else {
                    continue;
                };
                let rt = obj.get("runtimeType").and_then(Value::as_str).unwrap_or("");
                if is_listening_runtime_type(rt) && has_listening_gap_obj(obj) {
                    let iid = obj
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("{}-it{}", l.id, idx + 1));
                    let prompt = obj
                        .get("prompt")
                        .or_else(|| obj.get("sentence"))
                        .or_else(|| obj.get("expected"))
                        .or_else(|| obj.get("word"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    out.push(ListeningGap {
                        kind: "item".to_string(),
                        id: iid,
                        lesson_id: l.id.clone(),
                        runtime_type: rt.to_string(),
                        prompt,
                        existing_audio: obj
                            .get("audioAsset")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_string(),
                        existing_transcript: obj
                            .get("transcript")
                            .or_else(|| obj.get("text"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_string(),
                    });
                }
            }
        }
    }
    out
}

/// Real LLM second pass over BOTH `listeningPhases` AND item-level listening items
/// (`listenAndPick`, `typeTheWord`, `listenOnly`) missing `audioAsset` or `transcript`.
/// Generates speakable target-language transcripts/IDs without overwriting existing non-empty values
/// (mirrors `backend/ai/section_ops.py:fill_listening_gaps`).
pub async fn ai_fill_listening_gaps(
    client: &AiClient,
    cfg: &AiConfig,
    section: &mut Section,
    target_lang: &str,
    source_lang: &str,
    cancel: Option<&AtomicBool>,
) -> Result<usize, AiError> {
    let gaps = collect_listening_gaps(section);
    if gaps.is_empty() {
        return Ok(0);
    }

    let payload: Vec<Value> = gaps
        .iter()
        .map(|g| {
            json!({
                "id": g.id,
                "kind": g.kind,
                "runtimeType": g.runtime_type,
                "prompt": g.prompt,
                "audioAsset": g.existing_audio,
                "transcript": g.existing_transcript,
            })
        })
        .collect();

    let prompt = format!(
        "你是语言课程听力题补全助手。目标语：{target_lang}；释义语：{source_lang}。\n\
         下列听力阶段或听力题缺少 audioAsset 与/或 transcript。请为每一项**只补全缺失的字段**：\n\
         - audioAsset：音频资源名或可朗读的目标语文本\n\
         - transcript：完整可朗读的目标语文字内容\n\
         已有非空值的字段请原样保留，绝不要覆盖。\n\
         只返回 JSON 对象：{{\"entries\":[{{\"id\":\"...\",\"audioAsset\":\"...\",\"transcript\":\"...\"}}]}}\n\n{}",
        serde_json::to_string(&json!({ "entries": payload })).unwrap_or_default()
    );

    let val = client
        .chat_json(
            cfg,
            &[
                ChatMessage::system(
                    "You complete audio assets and transcripts for language-course listening items and phases. Output ONLY valid JSON, no prose, no markdown fences.",
                ),
                ChatMessage::user(prompt),
            ],
            None,
            cancel,
        )
        .await?;

    let Some(updates) = val.get("entries").and_then(Value::as_array) else {
        return Ok(0);
    };
    let mut by_id: HashMap<String, (String, String)> = HashMap::new();
    for u in updates {
        if let Some(id) = u
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let audio = u
                .get("audioAsset")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let tr = u
                .get("transcript")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            by_id.insert(id.to_string(), (audio, tr));
        }
    }

    let apply_patch = |obj: &mut Map<String, Value>, fallback_id: &str| -> usize {
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_id);
        let Some((audio, tr)) = by_id.get(id) else {
            return 0;
        };
        let mut changed = 0usize;
        let cur_audio = obj
            .get("audioAsset")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if cur_audio.is_empty() && !audio.is_empty() {
            obj.insert("audioAsset".to_string(), Value::String(audio.clone()));
            changed += 1;
        }
        let cur_tr = obj
            .get("transcript")
            .or_else(|| obj.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if cur_tr.is_empty() && !tr.is_empty() {
            obj.insert("transcript".to_string(), Value::String(tr.clone()));
            changed += 1;
        }
        changed
    };

    let mut filled = 0usize;
    for u in &mut section.units {
        for l in &mut u.lessons {
            let lid = l.id.clone();
            let mut item_idx = 0usize;

            // Mirror `turna_course_core::iter_lesson_interactions` exact container traversal order:
            // `subLessons` -> `stages` -> `listeningPhases` -> `items` -> `questions`.
            for container_key in ["subLessons", "stages", "listeningPhases"] {
                if let Some(arr) = l
                    .content
                    .get_mut(container_key)
                    .and_then(Value::as_array_mut)
                {
                    for (ci, container) in arr.iter_mut().enumerate() {
                        if let Some(c_obj) = container.as_object_mut() {
                            if container_key == "listeningPhases" {
                                filled += apply_patch(c_obj, &format!("{lid}-ph{}", ci + 1));
                            }
                            if let Some(items) =
                                c_obj.get_mut("items").and_then(Value::as_array_mut)
                            {
                                for it in items.iter_mut() {
                                    item_idx += 1;
                                    if let Some(obj) = it.as_object_mut() {
                                        let rt = obj
                                            .get("runtimeType")
                                            .and_then(Value::as_str)
                                            .unwrap_or("");
                                        if is_listening_runtime_type(rt) {
                                            filled +=
                                                apply_patch(obj, &format!("{lid}-it{item_idx}"));
                                        }
                                    }
                                }
                            }
                            if let Some(stages) =
                                c_obj.get_mut("stages").and_then(Value::as_array_mut)
                            {
                                for st in stages.iter_mut() {
                                    if let Some(items) =
                                        st.get_mut("items").and_then(Value::as_array_mut)
                                    {
                                        for it in items.iter_mut() {
                                            item_idx += 1;
                                            if let Some(obj) = it.as_object_mut() {
                                                let rt = obj
                                                    .get("runtimeType")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("");
                                                if is_listening_runtime_type(rt) {
                                                    filled += apply_patch(
                                                        obj,
                                                        &format!("{lid}-it{item_idx}"),
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            for flat_key in ["items", "questions"] {
                if let Some(items) = l.content.get_mut(flat_key).and_then(Value::as_array_mut) {
                    for it in items.iter_mut() {
                        item_idx += 1;
                        if let Some(obj) = it.as_object_mut() {
                            let rt = obj.get("runtimeType").and_then(Value::as_str).unwrap_or("");
                            if is_listening_runtime_type(rt) {
                                filled += apply_patch(obj, &format!("{lid}-it{item_idx}"));
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(filled)
}

// ---------------------------------------------------------------------------
// ID-Deletion Guard (`section_ops.py:structural_diff`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedNodeIds {
    pub units: Vec<String>,
    pub lessons: Vec<String>,
    pub words: Vec<String>,
    pub expressions: Vec<String>,
    pub grammar_points: Vec<String>,
}

impl DeletedNodeIds {
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
            && self.lessons.is_empty()
            && self.words.is_empty()
            && self.expressions.is_empty()
            && self.grammar_points.is_empty()
    }
}

fn collect_extra_ids(section: &Section, key: &str) -> HashSet<String> {
    section
        .extra
        .get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.get("id").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Find every existing ID (units, lessons, embedded words/expressions/grammarPoints)
/// present in `before` that was deleted or renamed away in `after`.
pub fn find_deleted_node_ids(before: &Section, after: &Section) -> DeletedNodeIds {
    let before_units: HashSet<String> = before
        .units
        .iter()
        .map(|u| u.id.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let after_units: HashSet<String> = after
        .units
        .iter()
        .map(|u| u.id.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let before_lessons: HashSet<String> = before
        .units
        .iter()
        .flat_map(|u| u.lessons.iter())
        .map(|l| l.id.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let after_lessons: HashSet<String> = after
        .units
        .iter()
        .flat_map(|u| u.lessons.iter())
        .map(|l| l.id.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let diff_sorted = |a: &HashSet<String>, b: &HashSet<String>| -> Vec<String> {
        let mut v: Vec<String> = a.difference(b).cloned().collect();
        v.sort();
        v
    };

    let before_words = collect_extra_ids(before, "words");
    let after_words = collect_extra_ids(after, "words");
    let before_exprs = collect_extra_ids(before, "expressions");
    let after_exprs = collect_extra_ids(after, "expressions");
    let before_gp = collect_extra_ids(before, "grammarPoints");
    let after_gp = collect_extra_ids(after, "grammarPoints");

    DeletedNodeIds {
        units: diff_sorted(&before_units, &after_units),
        lessons: diff_sorted(&before_lessons, &after_lessons),
        words: diff_sorted(&before_words, &after_words),
        expressions: diff_sorted(&before_exprs, &after_exprs),
        grammar_points: diff_sorted(&before_gp, &after_gp),
    }
}

fn section_lesson_count(sec: &Section) -> usize {
    sec.units.iter().map(|u| u.lessons.len()).sum()
}

/// Guard against LLM edits that accidentally delete or rename existing unit, lesson,
/// or embedded `words`/`expressions`/`grammarPoints` IDs.
pub fn llm_edit_deleted_nodes(before: &Section, after: &Section) -> bool {
    !find_deleted_node_ids(before, after).is_empty()
}

/// Validate a standalone Section JSON using `NativeCourseValidator` purely in memory.
pub fn validate_section_with_native(section: &Section, language: &str) -> Vec<String> {
    let (vocab, expressions, grammar_points) = extract_section_resources(section);
    let bundle = CourseBundle {
        index: CourseIndex {
            version: 1,
            language: language.to_string(),
            sections: vec![SectionShell {
                id: section.id.clone(),
                name: section.name.clone(),
                description: section.description.clone(),
                level: section.level.clone(),
                prerequisite_section_ids: section.prerequisite_section_ids.clone(),
                file: format!("sections/{}.json", section.id),
                extra: Default::default(),
            }],
            extra: Default::default(),
        },
        sections: vec![section.clone()],
        vocab,
        expressions,
        grammar_points,
        ..Default::default()
    };

    let res = NativeCourseValidator.validate_bundle(&bundle);
    res.problems
        .into_iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .map(|p| format!("[{}] {}", p.path, p.message))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepStatus {
    Pending,
    Running,
    Done,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineStep {
    pub id: String,
    pub label: String,
    pub status: StepStatus,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerationMode {
    Fast,
    Refine,
}

#[derive(Debug, Clone)]
pub struct DraftGenerationRequest {
    pub topic: String,
    pub level: String,
    pub unit_count: usize,
    pub lessons_per_unit: usize,
    pub template: String,
    pub mode: GenerationMode,
    pub extra_prompt: String,
    pub target_lang: String,
    pub grounded_pool: Value,
    pub existing_course_resources: Option<Value>,
    pub chat_context: Vec<ChatMessage>,
    pub skip_fix: bool,
    pub skip_explain: bool,
}

/// Serializable partial pipeline snapshot enabling cancel-and-resume from outline / completed lessons.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PipelineResumeState {
    pub outline: Option<Value>,
    pub partial_section: Option<Value>,
    pub completed_lesson_ids: Vec<String>,
    pub steps: Vec<PipelineStep>,
}

#[derive(Debug, Clone)]
pub struct PipelineResult {
    pub steps: Vec<PipelineStep>,
    pub section_json: Value,
    pub quality: Option<QualityReport>,
    pub summary: GenerationSummary,
    pub explanation: String,
}

pub fn initial_pipeline_steps(
    mode: GenerationMode,
    skip_fix: bool,
    skip_explain: bool,
) -> Vec<PipelineStep> {
    vec![
        PipelineStep {
            id: "outline".to_string(),
            label: "1. 章节大纲规划与校验".to_string(),
            status: if mode == GenerationMode::Fast {
                StepStatus::Skipped
            } else {
                StepStatus::Pending
            },
            note: String::new(),
        },
        PipelineStep {
            id: "fill".to_string(),
            label: if mode == GenerationMode::Refine {
                "2. 并行逐课内容填充".to_string()
            } else {
                "2. 快速生成整节 JSON".to_string()
            },
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "resource_fix".to_string(),
            label: "3. 规则引擎资源自动补全".to_string(),
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "validate".to_string(),
            label: "4. 原生校验与错误回灌重修".to_string(),
            status: if skip_fix {
                StepStatus::Skipped
            } else {
                StepStatus::Pending
            },
            note: String::new(),
        },
        PipelineStep {
            id: "quality".to_string(),
            label: "5. 6 维质量评分与缺口补全".to_string(),
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "fix".to_string(),
            label: "6. 低分维度定向精修".to_string(),
            status: if skip_fix || mode == GenerationMode::Fast {
                StepStatus::Skipped
            } else {
                StepStatus::Pending
            },
            note: String::new(),
        },
        PipelineStep {
            id: "explain".to_string(),
            label: "7. 生成通俗设计说明".to_string(),
            status: if skip_explain {
                StepStatus::Skipped
            } else {
                StepStatus::Pending
            },
            note: String::new(),
        },
    ]
}

fn emit_progress(tx: Option<&mpsc::Sender<Vec<PipelineStep>>>, steps: &[PipelineStep]) {
    if let Some(sender) = tx {
        let _ = sender.send(steps.to_vec());
    }
}

/// Execute the 7-step generation pipeline without a progress channel.
pub async fn run_generation_pipeline(
    client: &AiClient,
    cfg: &AiConfig,
    req: &DraftGenerationRequest,
    cancel: Option<&AtomicBool>,
) -> Result<PipelineResult, AiError> {
    run_generation_pipeline_with_progress(client, cfg, req, cancel, None).await
}

/// Execute the true 7-step Phased/Refine generation pipeline with real-time progress reporting.
pub async fn run_generation_pipeline_with_progress(
    client: &AiClient,
    cfg: &AiConfig,
    req: &DraftGenerationRequest,
    cancel: Option<&AtomicBool>,
    progress_tx: Option<mpsc::Sender<Vec<PipelineStep>>>,
) -> Result<PipelineResult, AiError> {
    run_generation_pipeline_resumable(client, cfg, req, None, cancel, progress_tx).await
}

/// Execute the 7-step Phased/Refine generation pipeline with cancel-and-resume persistence.
///
/// When `resume` is supplied:
/// - A stored `outline` is reused in `Refine` mode without re-calling Step 1.
/// - Already-completed lessons in `partial_section` (`completed_lesson_ids`) are preserved and skipped in Step 2.
/// - On cancellation mid-pipeline, all completed progress (outline, partial section, completed lesson IDs, steps)
///   is written back into `resume` before returning `Err(AiError::Cancelled)`.
pub async fn run_generation_pipeline_resumable(
    client: &AiClient,
    cfg: &AiConfig,
    req: &DraftGenerationRequest,
    mut resume: Option<&mut PipelineResumeState>,
    cancel: Option<&AtomicBool>,
    progress_tx: Option<mpsc::Sender<Vec<PipelineStep>>>,
) -> Result<PipelineResult, AiError> {
    let started = Instant::now();
    let mut steps = initial_pipeline_steps(req.mode, req.skip_fix, req.skip_explain);
    emit_progress(progress_tx.as_ref(), &steps);
    let schema = section_json_schema();

    let mut chat_summary = String::new();
    if !req.chat_context.is_empty() {
        chat_summary.push_str("\n\n【前期对话讨论共识（请务必遵循）】：\n");
        for m in req.chat_context.iter().rev().take(6).rev() {
            chat_summary.push_str(&format!(
                "- {}: {}\n",
                m.role,
                m.content.chars().take(240).collect::<String>()
            ));
        }
    }

    let pool_str: Arc<str> =
        Arc::from(serde_json::to_string(&req.grounded_pool).unwrap_or_default());
    let existing_resources_block =
        summarize_existing_course_resources(req.existing_course_resources.as_ref());
    let section_pedagogy = pedagogy_prompt_block(&req.level, &req.target_lang, &req.template);
    let schema_contract =
        template_and_interaction_schema_block(&req.template, &req.target_lang, "Chinese");
    let genre_block = crate::ai_genre::genre_prompt_block();
    let genre_plan = crate::ai_genre::plan_genre_batches(
        &format!("{} {}", req.topic, req.extra_prompt),
        &req.template,
    );
    let planned_templates = genre_plan
        .lesson_templates_for_count((req.unit_count.max(1) * req.lessons_per_unit.max(1)).max(1));
    let sys = format!(
        "你是 Turna 语言课程设计师。请严格输出合法的 Turna Section JSON 对象，\
         包含 id、name、description、level、prerequisiteSectionIds、words、expressions、grammarPoints、units\
         （每个 unit 含 id/name/description/lessons，每个 lesson 含 id/name/template/content）。\
         目标语言：{}，CEFR 等级：{}，默认课型模板：{}。\n\n{schema_contract}\n\n{genre_block}\n\n{section_pedagogy}{existing_resources_block}",
        req.target_lang, req.level, req.template
    );

    let mut section_json = if req.mode == GenerationMode::Refine {
        // Step 1: Outline + structure validation + retry once (or reuse from resume state)
        let outline = if let Some(existing_outline) =
            resume.as_deref().and_then(|r| r.outline.clone())
        {
            steps[0].status = StepStatus::Done;
            steps[0].note = "复用已保存大纲".to_string();
            emit_progress(progress_tx.as_ref(), &steps);
            existing_outline
        } else {
            steps[0].status = StepStatus::Running;
            emit_progress(progress_tx.as_ref(), &steps);

            let outline_prompt = format!(
                "请为以下主题规划章节教学大纲 JSON（只输出结构与词表，不写完整题目 content）：\n\
                 输出结构：{{\"id\":\"sec-xxx\",\"name\":\"...\",\"description\":\"...\",\"level\":\"{}\",\"prerequisiteSectionIds\":[],\
                 \"words\":[{{\"id\":\"w-...\",\"term\":\"...\",\"translation\":\"...\",\"tags\":[]}}],\
                 \"expressions\":[],\"grammarPoints\":[],\
                 \"units\":[{{\"id\":\"sec-xxx-u1\",\"name\":\"...\",\"description\":\"...\",\
                 \"lessons\":[{{\"id\":\"sec-xxx-u1-l1\",\"name\":\"...\",\"template\":\"{}\",\"goal\":\"...\"}}]}}]}}。\n\
                 要求：{} 个 Unit，每 Unit {} 节课时。\n\
                 主题：{}\n额外要求：{}\n参考知识点池：{}\n{}\n\n{}\n\n{}{}",
                req.level,
                req.template,
                req.unit_count,
                req.lessons_per_unit,
                req.topic,
                req.extra_prompt,
                pool_str,
                chat_summary,
                genre_block,
                section_pedagogy,
                existing_resources_block,
            );

            let mut ol = client
                .chat_json(
                    cfg,
                    &[
                        ChatMessage::system("你是 Turna 课程大纲规划师，仅输出合法 JSON 大纲。"),
                        ChatMessage::user(&outline_prompt),
                    ],
                    None,
                    cancel,
                )
                .await?;

            let has_valid_units = |v: &Value| -> bool {
                v.get("units")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        !arr.is_empty()
                            && arr.iter().any(|u| {
                                u.get("lessons")
                                    .and_then(Value::as_array)
                                    .map(|ls| !ls.is_empty())
                                    .unwrap_or(false)
                            })
                    })
                    .unwrap_or(false)
            };
            if !has_valid_units(&ol) {
                ol = client
                    .chat_json(
                        cfg,
                        &[
                            ChatMessage::system("你是 Turna 课程大纲规划师。上次大纲缺少非空 units/lessons，请重新输出合法大纲 JSON。"),
                            ChatMessage::user(&outline_prompt),
                        ],
                        None,
                        cancel,
                    )
                    .await?;
            }
            steps[0].status = StepStatus::Done;
            steps[0].note = "大纲结构校验通过".to_string();
            if let Some(ref mut r) = resume {
                r.outline = Some(ol.clone());
                r.steps = steps.clone();
            }
            emit_progress(progress_tx.as_ref(), &steps);
            ol
        };

        // Step 2: Parallel per-lesson fill bounded by `cfg.max_parallel_lessons` (resume-aware)
        steps[1].status = StepStatus::Running;
        emit_progress(progress_tx.as_ref(), &steps);

        let mut sec_obj = outline.as_object().cloned().unwrap_or_else(Map::new);
        let sec_id = sec_obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("section-draft")
            .to_string();
        let sec_name = sec_obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&req.topic)
            .to_string();
        let sec_desc = sec_obj
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let raw_units = sec_obj
            .get("units")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        // Build lookup of previously completed lessons from `resume.partial_section`
        let mut completed_set: HashSet<String> = resume
            .as_deref()
            .map(|r| r.completed_lesson_ids.iter().cloned().collect())
            .unwrap_or_default();
        let mut prev_lessons_by_id: HashMap<String, Lesson> = HashMap::new();
        if let Some(prev_sec_val) = resume.as_deref().and_then(|r| r.partial_section.as_ref()) {
            if let Ok(prev_sec) = serde_json::from_value::<Section>(prev_sec_val.clone()) {
                for u in prev_sec.units {
                    for l in u.lessons {
                        if completed_set.contains(&l.id) && !l.is_empty() {
                            prev_lessons_by_id.insert(l.id.clone(), l);
                        }
                    }
                }
            }
        }

        if raw_units.is_empty() {
            // Fallback single-shot if outline still lacked units
            let fill_prompt = format!(
                "请严格按照以下大纲生成完整可运行的 Turna Section JSON：\n大纲：{}\n知识点池：{}\n额外要求：{}",
                serde_json::to_string(&outline).unwrap_or_default(),
                pool_str,
                req.extra_prompt
            );
            let filled = client
                .chat_json(
                    cfg,
                    &[ChatMessage::system(&sys), ChatMessage::user(fill_prompt)],
                    Some(&schema),
                    cancel,
                )
                .await?;
            steps[1].status = StepStatus::Done;
            steps[1].note = "回退整节填充完成".to_string();
            if let Some(ref mut r) = resume {
                r.partial_section = Some(filled.clone());
                r.steps = steps.clone();
            }
            emit_progress(progress_tx.as_ref(), &steps);
            filled
        } else {
            let sem = Arc::new(Semaphore::new(cfg.max_parallel_lessons.clamp(1, 8)));
            let mut lesson_specs: Vec<(usize, usize, Value, String, String)> = Vec::new();
            let mut assembled_units: Vec<Unit> = Vec::new();
            let mut total_lessons = 0usize;
            let mut already_done = 0usize;

            for (ui, uval) in raw_units.iter().enumerate() {
                let uid = uval
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("{sec_id}-u{}", ui + 1));
                let uname = uval
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("新单元")
                    .to_string();
                let udesc = uval
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let raw_lessons = uval
                    .get("lessons")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut lessons = Vec::new();
                for (li, lval) in raw_lessons.iter().enumerate() {
                    let fallback_tpl = planned_templates
                        .get(total_lessons)
                        .map(String::as_str)
                        .unwrap_or(&req.template);
                    total_lessons += 1;
                    let lid = lval
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("{uid}-l{}", li + 1));
                    let lname = lval
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("新课时")
                        .to_string();
                    let raw_tpl = lval
                        .get("template")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty());
                    let tpl = match raw_tpl {
                        Some("mixed") | None if !genre_plan.directives.is_empty() => {
                            fallback_tpl.to_string()
                        }
                        Some(t) => t.to_string(),
                        None => req.template.clone(),
                    };

                    if let Some(prev_l) = prev_lessons_by_id.remove(&lid) {
                        lessons.push(prev_l);
                        already_done += 1;
                    } else {
                        lessons.push(Lesson {
                            id: lid.clone(),
                            name: lname,
                            description: String::new(),
                            template: Some(tpl.clone()),
                            lesson_type: None,
                            prerequisite_lesson_ids: Vec::new(),
                            content: Map::new(),
                            extra: BTreeMap::new(),
                        });
                        lesson_specs.push((ui, li, lval.clone(), uname.clone(), tpl));
                    }
                }
                assembled_units.push(Unit {
                    id: uid,
                    name: uname,
                    description: udesc,
                    prerequisite_unit_ids: None,
                    lessons,
                    extra: BTreeMap::new(),
                });
            }

            let futs = lesson_specs
                .into_iter()
                .map(|(ui, li, lspec, uname, lesson_tpl)| {
                    let sem = Arc::clone(&sem);
                    let pool_ref = Arc::clone(&pool_str);
                    let target_lang = req.target_lang.clone();
                    let level = req.level.clone();
                    let extra_prompt = req.extra_prompt.clone();
                    let lid = assembled_units[ui].lessons[li].id.clone();
                    async move {
                        let _permit = sem.acquire().await.ok();
                        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                            return (ui, li, Err(AiError::Cancelled));
                        }
                        let ped = pedagogy_prompt_block(&level, &target_lang, &lesson_tpl);
                        let l_schema = template_and_interaction_schema_block(
                            &lesson_tpl,
                            &target_lang,
                            "Chinese",
                        );
                        let l_sys = format!(
                            "你是 Turna 单课教研作者（目标语言：{target_lang}，CEFR：{level}）。\
                             仅输出一个合法的 Lesson JSON 对象：{{\"id\":\"{lid}\",\"name\":\"...\",\
                             \"template\":\"{lesson_tpl}\",\"content\":{{...}}}}。\n\n{l_schema}\n\n{ped}"
                        );
                        let l_user = format!(
                            "所属单元：{uname}\n课时大纲规格：{}\n参考知识点池：{pool_ref}\n额外要求：{extra_prompt}",
                            serde_json::to_string(&lspec).unwrap_or_default()
                        );
                        let res = client
                            .chat_json(
                                cfg,
                                &[ChatMessage::system(l_sys), ChatMessage::user(l_user)],
                                None,
                                cancel,
                            )
                            .await;
                        (ui, li, res)
                    }
                });

            let results = join_all(futs).await;
            let mut filled_ok = already_done;
            let mut was_cancelled = false;
            for (ui, li, res) in results {
                match res {
                    Ok(lval) => {
                        if let Ok(mut parsed_l) = serde_json::from_value::<Lesson>(lval) {
                            let lid = assembled_units[ui].lessons[li].id.clone();
                            parsed_l.id = lid.clone();
                            assembled_units[ui].lessons[li] = parsed_l;
                            completed_set.insert(lid);
                            filled_ok += 1;
                        }
                    }
                    Err(AiError::Cancelled) => {
                        was_cancelled = true;
                    }
                    Err(_) => {}
                }
            }

            let assembled = Section {
                id: sec_id,
                name: sec_name,
                description: sec_desc,
                level: Some(req.level.clone()),
                prerequisite_section_ids: None,
                units: assembled_units,
                extra: {
                    sec_obj.remove("id");
                    sec_obj.remove("name");
                    sec_obj.remove("description");
                    sec_obj.remove("level");
                    sec_obj.remove("units");
                    sec_obj.into_iter().collect()
                },
            };
            let assembled_val =
                serde_json::to_value(&assembled).map_err(|e| AiError::Json(e.to_string()))?;

            if was_cancelled || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                steps[1].status = StepStatus::Failed;
                steps[1].note = format!("已取消（保留已完成 {filled_ok}/{total_lessons} 课）");
                if let Some(ref mut r) = resume {
                    r.partial_section = Some(assembled_val);
                    let mut ids: Vec<String> = completed_set.into_iter().collect();
                    ids.sort();
                    r.completed_lesson_ids = ids;
                    r.steps = steps.clone();
                }
                emit_progress(progress_tx.as_ref(), &steps);
                return Err(AiError::Cancelled);
            }

            steps[1].status = StepStatus::Done;
            steps[1].note = format!(
                "并行填充完成 ({filled_ok}/{total_lessons} 课，并发度 {})",
                cfg.max_parallel_lessons.clamp(1, 8)
            );
            if let Some(ref mut r) = resume {
                r.partial_section = Some(assembled_val.clone());
                let mut ids: Vec<String> = completed_set.into_iter().collect();
                ids.sort();
                r.completed_lesson_ids = ids;
                r.steps = steps.clone();
            }
            emit_progress(progress_tx.as_ref(), &steps);
            assembled_val
        }
    } else {
        // Fast single-shot mode (can also reuse a partial section from resume if present)
        steps[1].status = StepStatus::Running;
        emit_progress(progress_tx.as_ref(), &steps);
        let user = format!(
            "主题：{}\n要求：生成 {} 个 Unit，每个 Unit 含 {} 节课时，主课型模板 {}。\n\
             额外要求：{}\n参考知识点池（如非空请优先覆盖）：{}\n{}{}",
            req.topic,
            req.unit_count,
            req.lessons_per_unit,
            req.template,
            req.extra_prompt,
            pool_str,
            chat_summary,
            existing_resources_block,
        );
        let out = client
            .chat_json(
                cfg,
                &[ChatMessage::system(&sys), ChatMessage::user(user)],
                Some(&schema),
                cancel,
            )
            .await?;
        steps[1].status = StepStatus::Done;
        steps[1].note = "整节 JSON 生成完成".to_string();
        if let Some(ref mut r) = resume {
            r.partial_section = Some(out.clone());
            r.steps = steps.clone();
        }
        emit_progress(progress_tx.as_ref(), &steps);
        out
    };

    // Step 3: Deterministic rule-based resource auto-fix BEFORE LLM repair
    steps[2].status = StepStatus::Running;
    emit_progress(progress_tx.as_ref(), &steps);
    let mut parsed_sec = serde_json::from_value::<Section>(section_json.clone()).ok();
    if let Some(ref mut sec) = parsed_sec {
        let fixed_cnt = apply_rule_based_resource_fix(sec, &req.grounded_pool);
        if let Ok(v) = serde_json::to_value(&*sec) {
            section_json = v;
        }
        steps[2].status = StepStatus::Done;
        steps[2].note = format!("规则引擎自动补全 {fixed_cnt} 处");
    } else {
        steps[2].status = StepStatus::Skipped;
        steps[2].note = "跳过（待校验修复结构）".to_string();
    }
    emit_progress(progress_tx.as_ref(), &steps);

    // Step 4: NativeCourseValidator + error-feedback retry (skipped when `req.skip_fix` is true)
    let mut val_errors = parsed_sec
        .as_ref()
        .map(|s| validate_section_with_native(s, &req.target_lang))
        .unwrap_or_else(|| vec!["JSON 无法反序列化为合法 Section 结构".to_string()]);

    if req.skip_fix {
        steps[3].status = StepStatus::Skipped;
        steps[3].note = if val_errors.is_empty() {
            "已跳过 LLM 修复（原生校验通过）".to_string()
        } else {
            format!("已跳过 LLM 修复（发现 {} 条校验问题）", val_errors.len())
        };
    } else {
        steps[3].status = StepStatus::Running;
        emit_progress(progress_tx.as_ref(), &steps);

        let mut repair_attempts = 0usize;
        while !val_errors.is_empty() && repair_attempts < 2 {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                if let Some(ref mut r) = resume {
                    r.partial_section = Some(section_json);
                    r.steps = steps;
                }
                return Err(AiError::Cancelled);
            }
            repair_attempts += 1;
            let fix_prompt = format!(
                "以下 Turna Section JSON 未通过原生校验器，请针对每一条错误进行精确修复并输出完整合法 JSON\
                 （严禁删除或改动已有 unit/lesson/words/expressions/grammarPoints ID）：\n\
                 错误列表：\n- {}\n\n原 JSON：\n{}",
                val_errors.join("\n- "),
                serde_json::to_string(&section_json).unwrap_or_default()
            );
            if let Ok(repaired) = client
                .chat_json(
                    cfg,
                    &[
                        ChatMessage::system(
                            "你是 Turna JSON 校验修复专家，仅输出修复后的合法 Section JSON。",
                        ),
                        ChatMessage::user(fix_prompt),
                    ],
                    Some(&schema),
                    cancel,
                )
                .await
            {
                if let Ok(mut cand) = serde_json::from_value::<Section>(repaired.clone()) {
                    let _ = apply_rule_based_resource_fix(&mut cand, &req.grounded_pool);
                    let deleted = parsed_sec
                        .as_ref()
                        .map(|before| llm_edit_deleted_nodes(before, &cand))
                        .unwrap_or(false);
                    if !deleted {
                        val_errors = validate_section_with_native(&cand, &req.target_lang);
                        section_json = serde_json::to_value(&cand).unwrap_or(repaired);
                        parsed_sec = Some(cand);
                    } else {
                        steps[3].note = "检测到修复误删既有 ID，已回滚".to_string();
                        break;
                    }
                }
            } else {
                break;
            }
        }

        if val_errors.is_empty() {
            steps[3].status = StepStatus::Done;
            steps[3].note = if repair_attempts > 0 {
                format!("原生校验通过（自动修复 {repair_attempts} 轮）")
            } else {
                "原生校验一次通过".to_string()
            };
        } else {
            steps[3].status = StepStatus::Failed;
            steps[3].note = format!("仍有 {} 条校验问题", val_errors.len());
        }
    }
    emit_progress(progress_tx.as_ref(), &steps);

    // Step 5: 6-dim quality score + real `ai_fill_needs_review` + separate empty-lesson fill + real `ai_fill_listening_gaps`
    steps[4].status = StepStatus::Running;
    emit_progress(progress_tx.as_ref(), &steps);
    if let Some(ref mut sec) = parsed_sec {
        let mut q0 = score_section_quality_with_errors(sec, &val_errors);
        let mut extra_filled = 0usize;

        // 5a. Real LLM second pass filling `[待补]` / `needs-review` / `auto-fix` entries
        if cfg.fill_needs_review && !req.skip_fix {
            if let Ok(n) =
                ai_fill_needs_review(client, cfg, sec, &req.target_lang, "Chinese", cancel).await
            {
                extra_filled += n;
            }
        }

        // 5b. Separate step: fill empty lessons when empty lessons exist
        if q0.empty_lessons > 0 && !req.skip_fix {
            if let Ok(n) = ai_fill_empty_lessons(client, cfg, sec, &req.target_lang, cancel).await {
                extra_filled += n;
            }
        }

        // 5c. Real LLM listening gap fill (both `listeningPhases` and item-level listening items)
        if !req.skip_fix {
            if let Some(audio_dim) = q0.dimensions.iter().find(|d| d.dimension == "audio_ready") {
                if audio_dim.score < 1.0 {
                    if let Ok(n) = ai_fill_listening_gaps(
                        client,
                        cfg,
                        sec,
                        &req.target_lang,
                        "Chinese",
                        cancel,
                    )
                    .await
                    {
                        extra_filled += n;
                    }
                }
            }
        }

        if extra_filled > 0 {
            val_errors = validate_section_with_native(sec, &req.target_lang);
            q0 = score_section_quality_with_errors(sec, &val_errors);
            if let Ok(v) = serde_json::to_value(&*sec) {
                section_json = v;
            }
        }
        steps[4].status = StepStatus::Done;
        steps[4].note = format!(
            "6 维均分 {:.0}%（{} 课，{} 题型{}）",
            q0.mean * 100.0,
            q0.lesson_count,
            q0.unique_interaction_types,
            if extra_filled > 0 {
                format!("，补齐 {extra_filled} 项缺口")
            } else {
                String::new()
            }
        );
    } else {
        steps[4].status = StepStatus::Skipped;
    }
    let (mut quality, mut spiral_report) = if let Some(ref sec) = parsed_sec {
        let mut q = score_section_quality_with_errors(sec, &val_errors);
        let sp = evaluate_unit_spiral(sec);
        if !sp.unsurfaced.is_empty() {
            let preview: Vec<String> = sp
                .unsurfaced
                .iter()
                .take(6)
                .map(|w| w.term.clone())
                .collect();
            q.notes.push(format!(
                "词汇螺旋缺口（{} 个词引入后未复现）：{}",
                sp.unsurfaced.len(),
                preview.join("、")
            ));
        }
        (Some(q), sp)
    } else {
        (None, UnitSpiralReport::default())
    };
    emit_progress(progress_tx.as_ref(), &steps);

    // Step 6: Targeted dimension-driven refine (if score < 0.80 or spiral gaps exist and not skipped, with ID-deletion rollback guard)
    if steps[5].status == StepStatus::Pending {
        if let Some(ref q) = quality {
            if q.mean < 0.80 || !spiral_report.unsurfaced.is_empty() {
                steps[5].status = StepStatus::Running;
                emit_progress(progress_tx.as_ref(), &steps);
                let mut hints: Vec<String> = q
                    .dimensions
                    .iter()
                    .filter(|d| d.fix_hint.is_some())
                    .map(|d| build_quality_fix_hint_for_report_dimension(q, &d.dimension))
                    .collect();
                if !spiral_report.unsurfaced.is_empty() {
                    let terms: Vec<String> = spiral_report
                        .unsurfaced
                        .iter()
                        .take(8)
                        .map(|w| format!("{}({})", w.term, w.word_id))
                        .collect();
                    hints.push(format!(
                        "【螺旋复现补齐】：以下词汇仅首次引入而后续课时未出现巩固练习，请在后续课时中补充复现题：{}",
                        terms.join("、")
                    ));
                }
                let fix_prompt = format!(
                    "请针对以下 6 维质量评分与螺旋复现暴露的短板定向精修 Section JSON\
                     （严格保留原有所有 unit/lesson/words/expressions/grammarPoints ID 与合法结构）：\n{}\n\n原 JSON：\n{}",
                    hints.join("\n\n"),
                    serde_json::to_string(&section_json).unwrap_or_default()
                );
                if let Ok(refined) = client
                    .chat_json(
                        cfg,
                        &[
                            ChatMessage::system(
                                "你是 Turna 课程精修专家，仅输出改进后的合法 Section JSON。",
                            ),
                            ChatMessage::user(fix_prompt),
                        ],
                        Some(&schema),
                        cancel,
                    )
                    .await
                {
                    if let Ok(mut sec2) = serde_json::from_value::<Section>(refined.clone()) {
                        let _ = apply_rule_based_resource_fix(&mut sec2, &req.grounded_pool);
                        let deleted = parsed_sec
                            .as_ref()
                            .map(|before| llm_edit_deleted_nodes(before, &sec2))
                            .unwrap_or(false);
                        if deleted {
                            steps[5].status = StepStatus::Failed;
                            steps[5].note =
                                "精修误删既有节点/资源 ID，已自动回滚保留初稿".to_string();
                        } else {
                            val_errors = validate_section_with_native(&sec2, &req.target_lang);
                            let mut q2 = score_section_quality_with_errors(&sec2, &val_errors);
                            spiral_report = evaluate_unit_spiral(&sec2);
                            if !spiral_report.unsurfaced.is_empty() {
                                let p: Vec<String> = spiral_report
                                    .unsurfaced
                                    .iter()
                                    .take(6)
                                    .map(|w| w.term.clone())
                                    .collect();
                                q2.notes.push(format!("仍有螺旋缺口：{}", p.join("、")));
                            }
                            section_json = serde_json::to_value(&sec2).unwrap_or(refined);
                            parsed_sec = Some(sec2);
                            quality = Some(q2.clone());
                            steps[5].status = StepStatus::Done;
                            steps[5].note = format!("精修后 6 维均分 {:.0}%", q2.mean * 100.0);
                        }
                    } else {
                        steps[5].status = StepStatus::Failed;
                        steps[5].note = "精修产物反序列化失败，已保留原草稿".to_string();
                    }
                } else {
                    steps[5].status = StepStatus::Failed;
                    steps[5].note = "精修请求失败，保留初稿".to_string();
                }
            } else {
                steps[5].status = StepStatus::Skipped;
                steps[5].note = "质量达标 (≥80%)，跳过精修".to_string();
            }
        }
    }
    emit_progress(progress_tx.as_ref(), &steps);

    // Step 7: Human-readable explanation
    let mut explanation = String::new();
    if steps[6].status == StepStatus::Pending && !cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    {
        steps[6].status = StepStatus::Running;
        emit_progress(progress_tx.as_ref(), &steps);
        let exp_prompt = format!(
            "用简洁中文向教研老师总结这份课程草稿的教学设计亮点与覆盖知识点（150 字以内）：\n{}",
            serde_json::to_string(&section_json).unwrap_or_default()
        );
        if let Ok(txt) = client
            .chat_stream(
                cfg,
                crate::config::ModelRole::Chat,
                &[ChatMessage::user(exp_prompt)],
                cancel,
                |_| {},
            )
            .await
        {
            explanation = txt;
            steps[6].status = StepStatus::Done;
            steps[6].note = "已生成设计说明".to_string();
        } else {
            steps[6].status = StepStatus::Failed;
        }
    }
    if let Some(ref mut r) = resume {
        r.partial_section = Some(section_json.clone());
        r.steps = steps.clone();
    }
    emit_progress(progress_tx.as_ref(), &steps);

    let summary = GenerationSummary {
        units_count: parsed_sec.as_ref().map(|s| s.units.len()).unwrap_or(0),
        lessons_count: parsed_sec.as_ref().map(section_lesson_count).unwrap_or(0),
        items_count: parsed_sec
            .as_ref()
            .map(|s| {
                s.units
                    .iter()
                    .flat_map(|u| u.lessons.iter())
                    .map(Lesson::item_count)
                    .sum()
            })
            .unwrap_or(0),
        empty_lessons: quality.as_ref().map(|q| q.empty_lessons).unwrap_or(0),
        quality_mean: quality.as_ref().map(|q| q.mean).unwrap_or(0.0),
        validation_errors: val_errors.len(),
        elapsed_secs: started.elapsed().as_secs_f32(),
    };

    Ok(PipelineResult {
        steps,
        section_json,
        quality,
        summary,
        explanation,
    })
}
