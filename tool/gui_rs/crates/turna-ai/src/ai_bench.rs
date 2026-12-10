//! Offline hygiene probes for AI-generated course sections.
//!
//! Mirrors `tool/gui/src/backend/ai_bench.py`: counts `[待补]` placeholders,
//! `needs-review` / `auto-fix` tags, empty translations, duplicate MCQ options,
//! and dangling resource references on a `Section`.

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

fn iter_resource_entries(section: &Section) -> Vec<(&'static str, &Value)> {
    let mut out = Vec::new();
    for key in ["words", "expressions", "grammarPoints"] {
        if let Some(arr) = section.extra.get(key).and_then(Value::as_array) {
            for entry in arr {
                if entry.is_object() {
                    out.push((key, entry));
                }
            }
        }
    }
    out
}

/// Count embedded resource fields equal to (or containing) the `[待补]` placeholder.
pub fn count_placeholders(section: &Section) -> usize {
    let mut n = 0usize;
    for (_key, entry) in iter_resource_entries(section) {
        for field in ["term", "translation", "title", "explanation"] {
            if let Some(s) = entry.get(field).and_then(Value::as_str) {
                if s.trim() == PLACEHOLDER || s.contains(PLACEHOLDER) {
                    n += 1;
                }
            }
        }
    }
    n
}

/// Count embedded resource entries carrying `needs-review` or `auto-fix` tags.
pub fn count_needs_review(section: &Section) -> usize {
    let mut n = 0usize;
    for (_key, entry) in iter_resource_entries(section) {
        if let Some(tags) = entry.get("tags").and_then(Value::as_array) {
            let flagged = tags.iter().filter_map(Value::as_str).any(|t| {
                let low = t.trim().to_ascii_lowercase();
                low == NEEDS_REVIEW_TAG || low == AUTO_FIX_TAG
            });
            if flagged {
                n += 1;
            }
        }
    }
    n
}

/// Count embedded resource entries with empty `translation` (words/expressions)
/// or empty `explanation` (grammarPoints).
pub fn count_empty_translations(section: &Section) -> usize {
    let mut n = 0usize;
    for (key, entry) in iter_resource_entries(section) {
        if key == "grammarPoints" {
            let expl = entry
                .get("explanation")
                .or_else(|| entry.get("summary"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if expl.is_empty() {
                n += 1;
            }
        } else {
            let trans = entry
                .get("translation")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if trans.is_empty() {
                n += 1;
            }
        }
    }
    n
}

/// Return human-readable dangling `wordId` / `expressionId` / `grammarPointId` references
/// that are referenced by lesson items but absent from the section's embedded resource arrays.
pub fn find_dangling_refs(section: &Section) -> Vec<String> {
    let collect_ids = |key: &str| -> HashSet<String> {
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
                let Some(options) = item.get("options").and_then(Value::as_array) else {
                    continue;
                };
                if options.len() < 2 {
                    continue;
                }
                let normalized: Vec<String> = options
                    .iter()
                    .map(|v| match v {
                        Value::String(s) => s.trim().to_string(),
                        other => other.to_string(),
                    })
                    .collect();
                let uniq: HashSet<&String> = normalized.iter().collect();
                if uniq.len() != normalized.len() {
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
    let dangling = find_dangling_refs(section);
    let dangling_ref_count = dangling.len();
    let placeholder_count = count_placeholders(section);
    let needs_review_count = count_needs_review(section);
    let empty_translation_count = count_empty_translations(section);
    let mcq_dup_options = count_mcq_duplicate_options(section);

    let unit_count = section.units.len();
    let lesson_count = section.units.iter().map(|u| u.lessons.len()).sum();
    let word_count = section
        .extra
        .get("words")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|v| v.is_object()).count())
        .unwrap_or(0);
    let expression_count = section
        .extra
        .get("expressions")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|v| v.is_object()).count())
        .unwrap_or(0);
    let grammar_count = section
        .extra
        .get("grammarPoints")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|v| v.is_object()).count())
        .unwrap_or(0);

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
        dangling_refs: dangling.into_iter().take(20).collect(),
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
