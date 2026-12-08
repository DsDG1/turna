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
}

impl AutopilotSummary {
    pub fn total_changes(&self) -> usize {
        self.trimmed_fields + self.filled_missing_ids + self.deduped_refs
    }

    pub fn human_summary(&self) -> String {
        if self.total_changes() == 0 {
            "Soft Autopilot：未发现需要规范化的卫生问题".to_string()
        } else {
            format!(
                "Soft Autopilot 已规范化：修剪空白 {} 处、补齐缺失 ID {} 处、去重引用 {} 处",
                self.trimmed_fields, self.filled_missing_ids, self.deduped_refs
            )
        }
    }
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
        trim_string(&mut v.term, &mut summary.trimmed_fields);
        trim_string(&mut v.translation, &mut summary.trimmed_fields);
    }
    for e in &mut bundle.expressions {
        trim_string(&mut e.term, &mut summary.trimmed_fields);
        trim_string(&mut e.translation, &mut summary.trimmed_fields);
    }
    for g in &mut bundle.grammar_points {
        trim_string(&mut g.title, &mut summary.trimmed_fields);
        trim_string(&mut g.summary, &mut summary.trimmed_fields);
    }

    for sec in &mut bundle.sections {
        trim_string(&mut sec.name, &mut summary.trimmed_fields);
        for unit in &mut sec.units {
            trim_string(&mut unit.name, &mut summary.trimmed_fields);
            for lesson in &mut unit.lessons {
                trim_string(&mut lesson.name, &mut summary.trimmed_fields);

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

fn trim_string(s: &mut String, counter: &mut usize) {
    let trimmed = s.trim();
    if trimmed.len() != s.len() {
        *s = trimmed.to_string();
        *counter += 1;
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
                    trim_string(s, &mut summary.trimmed_fields);
                }
            }
            if let Some(opts) = map.get_mut("options").and_then(Value::as_array_mut) {
                for o in opts {
                    if let Value::String(s) = o {
                        trim_string(s, &mut summary.trimmed_fields);
                    }
                }
            }
        }
    }
}
