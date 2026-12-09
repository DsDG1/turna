//! Soft Autopilot: safe, deterministic, Undo-backed hygiene normalization + SavePipeline.
//!
//! Mirrors `tool/gui/src/backend/experience/soft_autopilot.py` & `save_pipeline.py`:
//! - Never deletes or renames existing non-empty IDs
//! - Whitelist text cleaning on vocab/expressions/grammar/titles/item text (zero-width, trim,
//!   balanced ASCII & CJK quotes `""`/`''`/`“”`/`‘’`/`「」`/`『』`, any Unicode whitespace collapse)
//! - Drops empty tags, deduplicates `prerequisiteLessonIds` and `linkedGrammarPointIds`
//! - Produces per-field `SoftFixPreview` list for expandable diff in `PreviewHost`
//! - Failure-isolated `run_save_pipeline` with post-save quality hint & optional `SaveBrief`

use std::collections::HashSet;

use serde_json::Value;
use turna_course_core::{
    compute_section_quality_mean, CourseBundle, CourseStore, CourseValidator, ProblemLevel,
};

use crate::skills::build_save_brief;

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
                self.trimmed_fields
                    + self.cleaned_zero_width
                    + self.collapsed_spaces
                    + self.stripped_quotes,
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

/// Preview per-field diff items for `PreviewHost` expandable view without mutating `bundle`.
pub fn preview_soft_autopilot_items(
    bundle: &CourseBundle,
) -> (AutopilotSummary, Vec<SoftFixPreview>) {
    let mut clone = bundle.clone();
    let mut previews = Vec::new();
    let summary = normalize_bundle_collecting(&mut clone, Some(&mut previews));
    (summary, previews)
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
    normalize_bundle_collecting(bundle, None)
}

fn normalize_bundle_collecting(
    bundle: &mut CourseBundle,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
) -> AutopilotSummary {
    let mut summary = AutopilotSummary::default();

    for v in &mut bundle.vocab {
        clean_text_field(&mut v.term, &format!("vocab:{}.term", v.id), &mut summary, previews.as_deref_mut());
        clean_text_field(&mut v.translation, &format!("vocab:{}.translation", v.id), &mut summary, previews.as_deref_mut());
        if let Some(ref mut pron) = v.pronunciation {
            clean_text_field(pron, &format!("vocab:{}.pronunciation", v.id), &mut summary, previews.as_deref_mut());
        }
        let before_tags = v.tags.len();
        v.tags.retain(|t| !t.trim().is_empty());
        let dropped = before_tags.saturating_sub(v.tags.len());
        if dropped > 0 {
            summary.dropped_empty_tags += dropped;
            push_preview(
                &mut previews,
                "drop_empty_tag",
                format!("vocab:{}.tags", v.id),
                format!("{before_tags} tags"),
                format!("{} tags", v.tags.len()),
            );
        }
    }
    for e in &mut bundle.expressions {
        clean_text_field(&mut e.term, &format!("expr:{}.term", e.id), &mut summary, previews.as_deref_mut());
        clean_text_field(&mut e.translation, &format!("expr:{}.translation", e.id), &mut summary, previews.as_deref_mut());
        if let Some(ref mut pron) = e.pronunciation {
            clean_text_field(pron, &format!("expr:{}.pronunciation", e.id), &mut summary, previews.as_deref_mut());
        }
        let before_tags = e.tags.len();
        e.tags.retain(|t| !t.trim().is_empty());
        let dropped = before_tags.saturating_sub(e.tags.len());
        if dropped > 0 {
            summary.dropped_empty_tags += dropped;
            push_preview(
                &mut previews,
                "drop_empty_tag",
                format!("expr:{}.tags", e.id),
                format!("{before_tags} tags"),
                format!("{} tags", e.tags.len()),
            );
        }
    }
    for g in &mut bundle.grammar_points {
        clean_text_field(&mut g.title, &format!("grammar:{}.title", g.id), &mut summary, previews.as_deref_mut());
        clean_text_field(&mut g.explanation, &format!("grammar:{}.explanation", g.id), &mut summary, previews.as_deref_mut());
    }

    for sec in &mut bundle.sections {
        let sid = sec.id.clone();
        clean_text_field(&mut sec.name, &format!("section:{sid}.name"), &mut summary, previews.as_deref_mut());
        for unit in &mut sec.units {
            let uid = unit.id.clone();
            clean_text_field(&mut unit.name, &format!("unit:{uid}.name"), &mut summary, previews.as_deref_mut());
            for lesson in &mut unit.lessons {
                let lid = lesson.id.clone();
                clean_text_field(&mut lesson.name, &format!("lesson:{lid}.name"), &mut summary, previews.as_deref_mut());

                // Deduplicate prerequisiteLessonIds while preserving order
                let before = lesson.prerequisite_lesson_ids.len();
                let mut seen = HashSet::new();
                lesson
                    .prerequisite_lesson_ids
                    .retain(|id| !id.trim().is_empty() && seen.insert(id.clone()));
                let diff = before.saturating_sub(lesson.prerequisite_lesson_ids.len());
                if diff > 0 {
                    summary.deduped_refs += diff;
                    push_preview(
                        &mut previews,
                        "dedup_prereq",
                        format!("lesson:{lid}.prerequisiteLessonIds"),
                        format!("{before} refs"),
                        format!("{} refs", lesson.prerequisite_lesson_ids.len()),
                    );
                }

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
                    let diff_g = b.saturating_sub(arr.len());
                    if diff_g > 0 {
                        summary.deduped_refs += diff_g;
                        push_preview(
                            &mut previews,
                            "dedup_grammar",
                            format!("lesson:{lid}.linkedGrammarPointIds"),
                            format!("{b} refs"),
                            format!("{} refs", arr.len()),
                        );
                    }
                }

                // Fill missing container/item IDs and clean text fields
                for key in ["stages", "subLessons", "listeningPhases"] {
                    if let Some(arr) = lesson.content.get_mut(key).and_then(Value::as_array_mut) {
                        for (ci, container) in arr.iter_mut().enumerate() {
                            ensure_id(
                                container,
                                "st",
                                &format!("lesson:{lid}.{key}[{ci}].id"),
                                &mut summary.filled_missing_ids,
                                previews.as_deref_mut(),
                            );
                            if let Some(items) =
                                container.get_mut("items").and_then(Value::as_array_mut)
                            {
                                normalize_items(
                                    items,
                                    &format!("lesson:{lid}.{key}[{ci}]"),
                                    &mut summary,
                                    previews.as_deref_mut(),
                                );
                            }
                            if let Some(stages) =
                                container.get_mut("stages").and_then(Value::as_array_mut)
                            {
                                for (si, st) in stages.iter_mut().enumerate() {
                                    ensure_id(
                                        st,
                                        "st",
                                        &format!("lesson:{lid}.{key}[{ci}].stages[{si}].id"),
                                        &mut summary.filled_missing_ids,
                                        previews.as_deref_mut(),
                                    );
                                    if let Some(items) =
                                        st.get_mut("items").and_then(Value::as_array_mut)
                                    {
                                        normalize_items(
                                            items,
                                            &format!("lesson:{lid}.{key}[{ci}].stages[{si}]"),
                                            &mut summary,
                                            previews.as_deref_mut(),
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

    summary
}

fn push_preview(
    previews: &mut Option<&mut Vec<SoftFixPreview>>,
    rule: &'static str,
    location: String,
    before: String,
    after: String,
) {
    if let Some(list) = previews.as_deref_mut() {
        if list.len() < 120 {
            list.push(SoftFixPreview {
                rule,
                location,
                before,
                after,
            });
        }
    }
}

fn clean_text_field(
    s: &mut String,
    location: &str,
    summary: &mut AutopilotSummary,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
) {
    let original = s.clone();
    let mut rule_applied: Option<&'static str> = None;

    // 1. Strip zero-width chars and BOM
    if s.chars()
        .any(|c| matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
    {
        *s = s
            .chars()
            .filter(|c| !matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
            .collect();
        summary.cleaned_zero_width += 1;
        rule_applied = Some("strip_zero_width");
    }

    // 2. Trim leading/trailing whitespace
    let trimmed = s.trim();
    if trimmed.len() != s.len() {
        *s = trimmed.to_string();
        summary.trimmed_fields += 1;
        rule_applied.get_or_insert("trim_whitespace");
    }

    // 3. Strip paired surrounding quotes (ASCII + CJK quotes)
    let quote_pairs = [
        ('"', '"'),
        ('\'', '\''),
        ('“', '”'),
        ('‘', '’'),
        ('「', '」'),
        ('『', '』'),
    ];
    for (open_q, close_q) in quote_pairs {
        if s.starts_with(open_q) && s.ends_with(close_q) {
            let open_len = open_q.len_utf8();
            let close_len = close_q.len_utf8();
            if s.len() > open_len + close_len {
                let inner = s[open_len..s.len() - close_len].trim();
                if !inner.is_empty() {
                    *s = inner.to_string();
                    summary.stripped_quotes += 1;
                    rule_applied = Some("strip_quotes");
                    break;
                }
            }
        }
    }

    // 4. Collapse any repeated or non-ASCII horizontal whitespace runs (tabs, NBSP, fullwidth space)
    let needs_collapse = s.contains("  ")
        || s.chars()
            .any(|c| matches!(c, '\t' | '\u{00A0}' | '\u{3000}'));
    if needs_collapse {
        let mut collapsed = String::with_capacity(s.len());
        let mut prev_space = false;
        for ch in s.chars() {
            if matches!(ch, ' ' | '\t' | '\u{00A0}' | '\u{3000}') {
                if !prev_space {
                    collapsed.push(' ');
                }
                prev_space = true;
            } else {
                collapsed.push(ch);
                prev_space = false;
            }
        }
        let collapsed = collapsed.trim().to_string();
        if collapsed != *s {
            *s = collapsed;
            summary.collapsed_spaces += 1;
            rule_applied = Some("collapse_spaces");
        }
    }

    if *s != original {
        push_preview(
            &mut previews,
            rule_applied.unwrap_or("normalize"),
            location.to_string(),
            original,
            s.clone(),
        );
    }
}

fn ensure_id(
    obj: &mut Value,
    prefix: &str,
    location: &str,
    counter: &mut usize,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
) {
    if let Some(map) = obj.as_object_mut() {
        let missing = map
            .get("id")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty());
        if missing {
            let new_id = CourseBundle::next_short_id(prefix);
            map.insert("id".to_string(), Value::String(new_id.clone()));
            *counter += 1;
            push_preview(
                &mut previews,
                "fill_missing_id",
                location.to_string(),
                "(空)".to_string(),
                new_id,
            );
        }
    }
}

fn normalize_items(
    items: &mut [Value],
    loc_prefix: &str,
    summary: &mut AutopilotSummary,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
) {
    for (ii, item) in items.iter_mut().enumerate() {
        ensure_id(
            item,
            "it",
            &format!("{loc_prefix}.items[{ii}].id"),
            &mut summary.filled_missing_ids,
            previews.as_deref_mut(),
        );
        if let Some(map) = item.as_object_mut() {
            for field in ["prompt", "sentence", "answer", "expected", "targetText"] {
                if let Some(Value::String(s)) = map.get_mut(field) {
                    clean_text_field(
                        s,
                        &format!("{loc_prefix}.items[{ii}].{field}"),
                        summary,
                        previews.as_deref_mut(),
                    );
                }
            }
            if let Some(opts) = map.get_mut("options").and_then(Value::as_array_mut) {
                for (oi, o) in opts.iter_mut().enumerate() {
                    if let Value::String(s) = o {
                        clean_text_field(
                            s,
                            &format!("{loc_prefix}.items[{ii}].options[{oi}]"),
                            summary,
                            previews.as_deref_mut(),
                        );
                    }
                }
            }
        }
    }
}

// ── Failure-Isolated SavePipeline ──────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct SavePipelineResult {
    pub ok: bool,
    pub autopilot_summary: Option<AutopilotSummary>,
    pub save_message: String,
    pub warnings_count: usize,
    pub errors_count: usize,
    pub quality_hint: Option<String>,
    pub save_brief: Option<String>,
    pub isolated_notes: Vec<String>,
}

/// Failure-isolated SavePipeline:
/// 1. Optional Soft Autopilot hygiene (Undo-backed)
/// 2. Atomic staged save + validation via `CourseStore::save_with_validator`
/// 3. Post-save yellow quality hint (if any section quality < 70%)
/// 4. Optional `SaveBrief` operational summary
pub fn run_save_pipeline(
    store: &mut CourseStore,
    validator: &dyn CourseValidator,
    enable_soft_autopilot: bool,
    include_save_brief: bool,
) -> SavePipelineResult {
    let mut isolated_notes = Vec::new();
    let autopilot_summary = if enable_soft_autopilot {
        Some(run_soft_autopilot(store))
    } else {
        None
    };

    let save_res = store.save_with_validator(validator);
    let errors_count = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .count();
    let warnings_count = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Warning)
        .count();

    let low_secs: Vec<String> = store
        .bundle
        .sections
        .iter()
        .filter_map(|s| {
            let m = compute_section_quality_mean(s, &store.bundle.vocab);
            if m > 0.0 && m < 0.70 {
                Some(format!("{}({:.0}%)", s.id, m * 100.0))
            } else {
                None
            }
        })
        .collect();
    let quality_hint = if !low_secs.is_empty() {
        Some(format!(
            "💛 质量提示：{} 评分低于 70%，可运行 `/campaign` 专项治理",
            low_secs.join("、")
        ))
    } else {
        None
    };

    let auto_changes = autopilot_summary
        .as_ref()
        .map(AutopilotSummary::total_changes)
        .unwrap_or(0);
    if auto_changes > 0 {
        isolated_notes.push(
            autopilot_summary
                .as_ref()
                .unwrap()
                .human_summary(),
        );
    }
    let save_brief = if include_save_brief {
        Some(build_save_brief(store, auto_changes))
    } else {
        None
    };

    SavePipelineResult {
        ok: save_res.ok,
        autopilot_summary,
        save_message: save_res.message,
        warnings_count,
        errors_count,
        quality_hint,
        save_brief,
        isolated_notes,
    }
}
