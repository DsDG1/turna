//! Offline hygiene probes for AI-generated course sections.
//!
//! Mirrors `retired-python-gui/src/backend/ai_bench.py`: counts `[待补]` placeholders,
//! `needs-review` / `auto-fix` tags, empty translations, duplicate MCQ options,
//! and dangling resource references on a `Section`.

use std::borrow::Cow;
use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use turna_course_core::{iter_lesson_interactions, Section};

pub const PLACEHOLDER: &str = "[待补]";
const NEEDS_REVIEW_TAG: &str = "needs-review";
const AUTO_FIX_TAG: &str = "auto-fix";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionHygieneReport {
    pub ok: bool,
    pub has_units: bool,
    pub error_count: usize,
    pub placeholder_count: usize,
    pub needs_review_count: usize,
    pub empty_translation_count: usize,
    pub dangling_ref_count: usize,
    pub dangling_refs: Vec<String>,
    pub mcq_dup_options: usize,
    pub unit_count: usize,
    pub lesson_count: usize,
    pub word_count: usize,
    pub expression_count: usize,
    pub grammar_count: usize,
}

#[inline]
fn entry_placeholder_count(entry: &Value) -> usize {
    let mut n = 0usize;
    for field in ["term", "translation", "title", "explanation"] {
        if let Some(s) = entry.get(field).and_then(Value::as_str) {
            if s.trim() == PLACEHOLDER || s.contains(PLACEHOLDER) {
                n += 1;
            }
        }
    }
    n
}

#[inline]
fn entry_needs_review(entry: &Value) -> bool {
    entry
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| {
            tags.iter().filter_map(Value::as_str).any(|t| {
                let tr = t.trim();
                tr.eq_ignore_ascii_case(NEEDS_REVIEW_TAG) || tr.eq_ignore_ascii_case(AUTO_FIX_TAG)
            })
        })
}

#[inline]
fn entry_empty_translation(key: &str, entry: &Value) -> bool {
    if key == "grammarPoints" {
        entry
            .get("explanation")
            .or_else(|| entry.get("summary"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .is_empty()
    } else {
        entry
            .get("translation")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .is_empty()
    }
}

#[inline]
fn item_has_dup_options(item: &Value) -> bool {
    let Some(options) = item.get("options").and_then(Value::as_array) else {
        return false;
    };
    if options.len() < 2 {
        return false;
    }
    let mut seen: HashSet<Cow<'_, str>> = HashSet::with_capacity(options.len());
    for v in options {
        let key: Cow<'_, str> = match v {
            Value::String(s) => Cow::Borrowed(s.trim()),
            other => Cow::Owned(other.to_string()),
        };
        if !seen.insert(key) {
            return true;
        }
    }
    false
}

/// Count embedded resource fields equal to (or containing) the `[待补]` placeholder.
pub fn count_placeholders(section: &Section) -> usize {
    let mut n = 0usize;
    for key in ["words", "expressions", "grammarPoints"] {
        if let Some(arr) = section.extra.get(key).and_then(Value::as_array) {
            for entry in arr {
                if entry.is_object() {
                    n += entry_placeholder_count(entry);
                }
            }
        }
    }
    n
}

/// Count embedded resource entries carrying `needs-review` or `auto-fix` tags.
pub fn count_needs_review(section: &Section) -> usize {
    let mut n = 0usize;
    for key in ["words", "expressions", "grammarPoints"] {
        if let Some(arr) = section.extra.get(key).and_then(Value::as_array) {
            for entry in arr {
                if entry.is_object() && entry_needs_review(entry) {
                    n += 1;
                }
            }
        }
    }
    n
}

/// Count embedded resource entries with empty `translation` (words/expressions)
/// or empty `explanation` (grammarPoints).
pub fn count_empty_translations(section: &Section) -> usize {
    let mut n = 0usize;
    for key in ["words", "expressions", "grammarPoints"] {
        if let Some(arr) = section.extra.get(key).and_then(Value::as_array) {
            for entry in arr {
                if entry.is_object() && entry_empty_translation(key, entry) {
                    n += 1;
                }
            }
        }
    }
    n
}

/// Return human-readable dangling `wordId` / `expressionId` / `grammarPointId` references
/// that are referenced by lesson items but absent from the section's embedded resource arrays.
pub fn find_dangling_refs(section: &Section) -> Vec<String> {
    let collect_ids = |key: &str| -> HashSet<&str> {
        section
            .extra
            .get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.get("id").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };

    let word_ids = collect_ids("words");
    let expr_ids = collect_ids("expressions");
    let grammar_ids = collect_ids("grammarPoints");

    let mut missing = Vec::new();
    for unit in &section.units {
        for lesson in &unit.lessons {
            let lid = if lesson.id.is_empty() {
                "?"
            } else {
                lesson.id.as_str()
            };
            for item in iter_lesson_interactions(lesson) {
                if let Some(wid) = item
                    .get("wordId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !word_ids.contains(wid) {
                        missing.push(format!("lesson {lid}: wordId「{wid}」"));
                    }
                }
                if let Some(wids) = item.get("wordIds").and_then(Value::as_array) {
                    for w in wids.iter().filter_map(Value::as_str).map(str::trim) {
                        if !w.is_empty() && !word_ids.contains(w) {
                            missing.push(format!("lesson {lid}: wordId「{w}」"));
                        }
                    }
                }
                if let Some(eid) = item
                    .get("expressionId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !expr_ids.contains(eid) {
                        missing.push(format!("lesson {lid}: expressionId「{eid}」"));
                    }
                }
                if let Some(gid) = item
                    .get("grammarPointId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !grammar_ids.contains(gid) {
                        missing.push(format!("lesson {lid}: grammarPointId「{gid}」"));
                    }
                }
            }
        }
    }
    missing
}

/// Count MCQ-like items whose `options` list has duplicate trimmed entries.
pub fn count_mcq_duplicate_options(section: &Section) -> usize {
    let mut n = 0usize;
    for unit in &section.units {
        for lesson in &unit.lessons {
            for item in iter_lesson_interactions(lesson) {
                if item_has_dup_options(item) {
                    n += 1;
                }
            }
        }
    }
    n
}

/// Run all offline hygiene probes on a `Section`.
pub fn probe_section_hygiene(section: &Section) -> SectionHygieneReport {
    probe_section_hygiene_with_errors(section, &[])
}

/// Run all offline hygiene probes on a `Section`, incorporating external structural errors.
pub fn probe_section_hygiene_with_errors(
    section: &Section,
    structural_errors: &[String],
) -> SectionHygieneReport {
    // Fused pass 1: scan embedded resource arrays once for counts, IDs, placeholders, flags & empty glosses.
    let mut word_ids: HashSet<&str> = HashSet::new();
    let mut expr_ids: HashSet<&str> = HashSet::new();
    let mut grammar_ids: HashSet<&str> = HashSet::new();
    let mut word_count = 0usize;
    let mut expression_count = 0usize;
    let mut grammar_count = 0usize;
    let mut placeholder_count = 0usize;
    let mut needs_review_count = 0usize;
    let mut empty_translation_count = 0usize;

    for (bucket_idx, key) in ["words", "expressions", "grammarPoints"]
        .into_iter()
        .enumerate()
    {
        if let Some(arr) = section.extra.get(key).and_then(Value::as_array) {
            for entry in arr {
                if !entry.is_object() {
                    continue;
                }
                match bucket_idx {
                    0 => word_count += 1,
                    1 => expression_count += 1,
                    _ => grammar_count += 1,
                }
                if let Some(id) = entry
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    match bucket_idx {
                        0 => {
                            word_ids.insert(id);
                        }
                        1 => {
                            expr_ids.insert(id);
                        }
                        _ => {
                            grammar_ids.insert(id);
                        }
                    }
                }
                placeholder_count += entry_placeholder_count(entry);
                if entry_needs_review(entry) {
                    needs_review_count += 1;
                }
                if entry_empty_translation(key, entry) {
                    empty_translation_count += 1;
                }
            }
        }
    }

    // Fused pass 2: scan lessons and interaction items once for dangling refs & duplicate MCQ options.
    let unit_count = section.units.len();
    let mut lesson_count = 0usize;
    let mut dangling_ref_count = 0usize;
    let mut dangling_refs: Vec<String> = Vec::new();
    let mut mcq_dup_options = 0usize;

    for unit in &section.units {
        for lesson in &unit.lessons {
            lesson_count += 1;
            let lid = if lesson.id.is_empty() {
                "?"
            } else {
                lesson.id.as_str()
            };
            for item in iter_lesson_interactions(lesson) {
                if let Some(wid) = item
                    .get("wordId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !word_ids.contains(wid) {
                        dangling_ref_count += 1;
                        if dangling_refs.len() < 20 {
                            dangling_refs.push(format!("lesson {lid}: wordId「{wid}」"));
                        }
                    }
                }
                if let Some(wids) = item.get("wordIds").and_then(Value::as_array) {
                    for w in wids.iter().filter_map(Value::as_str).map(str::trim) {
                        if !w.is_empty() && !word_ids.contains(w) {
                            dangling_ref_count += 1;
                            if dangling_refs.len() < 20 {
                                dangling_refs.push(format!("lesson {lid}: wordId「{w}」"));
                            }
                        }
                    }
                }
                if let Some(eid) = item
                    .get("expressionId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !expr_ids.contains(eid) {
                        dangling_ref_count += 1;
                        if dangling_refs.len() < 20 {
                            dangling_refs.push(format!("lesson {lid}: expressionId「{eid}」"));
                        }
                    }
                }
                if let Some(gid) = item
                    .get("grammarPointId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !grammar_ids.contains(gid) {
                        dangling_ref_count += 1;
                        if dangling_refs.len() < 20 {
                            dangling_refs.push(format!("lesson {lid}: grammarPointId「{gid}」"));
                        }
                    }
                }
                if item_has_dup_options(item) {
                    mcq_dup_options += 1;
                }
            }
        }
    }

    let error_count = structural_errors
        .iter()
        .filter(|s| !s.trim().is_empty())
        .count();
    let has_units = unit_count > 0;
    let ok = has_units && error_count == 0 && dangling_ref_count == 0;

    SectionHygieneReport {
        ok,
        has_units,
        error_count,
        placeholder_count,
        needs_review_count,
        empty_translation_count,
        dangling_ref_count,
        dangling_refs,
        mcq_dup_options,
        unit_count,
        lesson_count,
        word_count,
        expression_count,
        grammar_count,
    }
}

/// One-line hygiene summary matching `ai_bench.py:format_hygiene_line`.
pub fn format_hygiene_line(report: &SectionHygieneReport) -> String {
    format!(
        "errors={} · 待补={} · needs-review={} · dangling={} · lessons={}",
        report.error_count,
        report.placeholder_count,
        report.needs_review_count,
        report.dangling_ref_count,
        report.lesson_count
    )
}
