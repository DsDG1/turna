//! Soft Autopilot: safe, deterministic, Undo-backed hygiene normalization.
//!
//! Mirrors `tool/gui/src/backend/experience/soft_autopilot.py`:
//! - Never deletes or renames existing non-empty IDs
//! - Trims leading/trailing whitespace on terms, translations, and prompt/options
//! - Fills missing empty item/stage/subLesson IDs with deterministic short IDs
//! - Deduplicates `prerequisiteLessonIds` and `linkedGrammarPointIds`

use std::collections::HashSet;

use serde_json::Value;
use turna_course_core::{CourseBundle, CourseStore};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutopilotSummary {
    pub trimmed_fields: usize,
    pub filled_missing_ids: usize,
    pub deduped_refs: usize,
    pub cleaned_zero_width: usize,
    pub collapsed_spaces: usize,
    pub stripped_quotes: usize,
    pub dropped_empty_tags: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoftFixPreview {
    pub rule: &'static str,
    pub location: String,
    pub before: String,
    pub after: String,
}

impl AutopilotSummary {
    pub fn total_changes(&self) -> usize {
        self.trimmed_fields
            + self.filled_missing_ids
            + self.deduped_refs
            + self.cleaned_zero_width
            + self.collapsed_spaces
            + self.stripped_quotes
            + self.dropped_empty_tags
    }

    pub fn human_summary(&self) -> String {
        if self.total_changes() == 0 {
            "Soft Autopilot：未发现需要规范化的卫生问题".to_string()
        } else {
            format!(
                "Soft Autopilot 已规范化：空白/引号/零宽 {} 处、补齐 ID {} 处、去重引用 {} 处、清理空标签 {} 处",
                self.trimmed_fields + self.cleaned_zero_width + self.collapsed_spaces + self.stripped_quotes,
                self.filled_missing_ids,
                self.deduped_refs,
                self.dropped_empty_tags
            )
        }
    }
}

/// Preview what Soft Autopilot would normalize without mutating `bundle`.
pub fn preview_soft_autopilot(bundle: &CourseBundle) -> AutopilotSummary {
    let mut clone = bundle.clone();
    normalize_bundle_in_place(&mut clone)
}

/// Apply Soft Autopilot onto `store` as a single Undo-able transaction (no-op if 0 changes).
pub fn run_soft_autopilot(store: &mut CourseStore) -> AutopilotSummary {
    let mut candidate = store.bundle.clone();
    let summary = normalize_bundle_in_place(&mut candidate);
    if summary.total_changes() > 0 {
        store.push_undo();
        store.bundle = candidate;
    }
    summary
}

pub fn normalize_bundle_in_place(bundle: &mut CourseBundle) -> AutopilotSummary {
    let mut summary = AutopilotSummary::default();

    for v in &mut bundle.vocab {
        clean_text_field(&mut v.term, &mut summary);
        clean_text_field(&mut v.translation, &mut summary);
        let before_tags = v.tags.len();
        v.tags.retain(|t| !t.trim().is_empty());
        summary.dropped_empty_tags += before_tags.saturating_sub(v.tags.len());
    }
    for e in &mut bundle.expressions {
        clean_text_field(&mut e.term, &mut summary);
        clean_text_field(&mut e.translation, &mut summary);
    }
    for g in &mut bundle.grammar_points {
        clean_text_field(&mut g.title, &mut summary);
        clean_text_field(&mut g.summary, &mut summary);
    }

    for sec in &mut bundle.sections {
        clean_text_field(&mut sec.name, &mut summary);
        for unit in &mut sec.units {
            clean_text_field(&mut unit.name, &mut summary);
            for lesson in &mut unit.lessons {
                clean_text_field(&mut lesson.name, &mut summary);

                // Deduplicate prerequisiteLessonIds while preserving order
                let before = lesson.prerequisite_lesson_ids.len();
                let mut seen = HashSet::new();
                lesson
                    .prerequisite_lesson_ids
                    .retain(|id| !id.trim().is_empty() && seen.insert(id.clone()));
                summary.deduped_refs += before.saturating_sub(lesson.prerequisite_lesson_ids.len());

                // Deduplicate linkedGrammarPointIds
                if let Some(arr) = lesson
                    .content
                    .get_mut("linkedGrammarPointIds")
                    .and_then(Value::as_array_mut)
                {
                    let b = arr.len();
                    let mut seen_g = HashSet::new();
                    arr.retain(|v| {
                        v.as_str()
                            .is_some_and(|s| !s.trim().is_empty() && seen_g.insert(s.to_string()))
                    });
                    summary.deduped_refs += b.saturating_sub(arr.len());
                }

                // Fill missing container/item IDs and trim options
                for key in ["stages", "subLessons", "listeningPhases"] {
                    if let Some(arr) = lesson.content.get_mut(key).and_then(Value::as_array_mut) {
                        for container in arr {
                            ensure_id(container, "st", &mut summary.filled_missing_ids);
                            if let Some(items) =
                                container.get_mut("items").and_then(Value::as_array_mut)
                            {
                                normalize_items(items, &mut summary);
                            }
                            if let Some(stages) =
                                container.get_mut("stages").and_then(Value::as_array_mut)
                            {
                                for st in stages {
                                    ensure_id(st, "st", &mut summary.filled_missing_ids);
                                    if let Some(items) =
                                        st.get_mut("items").and_then(Value::as_array_mut)
                                    {
                                        normalize_items(items, &mut summary);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    summary
}

fn clean_text_field(s: &mut String, summary: &mut AutopilotSummary) {
    // 1. Strip zero-width chars and BOM
    if s.chars()
        .any(|c| matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
    {
        *s = s
            .chars()
            .filter(|c| !matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
            .collect();
        summary.cleaned_zero_width += 1;
    }
    // 2. Trim leading/trailing whitespace
    let trimmed = s.trim();
    if trimmed.len() != s.len() {
        *s = trimmed.to_string();
        summary.trimmed_fields += 1;
    }
    // 3. Strip paired surrounding quotes `"..."` or `'...'`
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        let inner = s[1..s.len() - 1].trim();
        if !inner.is_empty() {
            *s = inner.to_string();
            summary.stripped_quotes += 1;
        }
    }
    // 4. Collapse repeated internal spaces
    if s.contains("  ") {
        let mut collapsed = String::with_capacity(s.len());
        let mut prev_space = false;
        for ch in s.chars() {
            if ch == ' ' {
                if !prev_space {
                    collapsed.push(' ');
                }
                prev_space = true;
            } else {
                collapsed.push(ch);
                prev_space = false;
            }
        }
        if collapsed != *s {
            *s = collapsed;
            summary.collapsed_spaces += 1;
        }
    }
}

fn ensure_id(obj: &mut Value, prefix: &str, counter: &mut usize) {
    if let Some(map) = obj.as_object_mut() {
        let missing = map
            .get("id")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty());
        if missing {
            map.insert(
                "id".to_string(),
                Value::String(CourseBundle::next_short_id(prefix)),
            );
            *counter += 1;
        }
    }
}

fn normalize_items(items: &mut [Value], summary: &mut AutopilotSummary) {
    for item in items {
        ensure_id(item, "it", &mut summary.filled_missing_ids);
        if let Some(map) = item.as_object_mut() {
            for field in ["prompt", "sentence", "answer", "expected", "targetText"] {
                if let Some(Value::String(s)) = map.get_mut(field) {
                    clean_text_field(s, summary);
                }
            }
            if let Some(opts) = map.get_mut("options").and_then(Value::as_array_mut) {
                for o in opts {
                    if let Value::String(s) = o {
                        clean_text_field(s, summary);
                    }
                }
            }
        }
    }
}
