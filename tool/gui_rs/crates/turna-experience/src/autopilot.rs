//! Soft Autopilot: safe, deterministic, Undo-backed hygiene normalization + SavePipeline.
//!
//! Mirrors `tool/gui/src/backend/experience/soft_autopilot.py`, `save_pipeline.py`, & `scope_format.py`:
//! - Never deletes or renames existing non-empty IDs
//! - Whitelist text cleaning on vocab/expressions/grammar/titles/item text (zero-width, trim,
//!   balanced ASCII & CJK quotes `""`/`''`/`“”`/`‘’`/`「」`/`『』` ONLY when no interior matching quotes
//!   exist, any Unicode whitespace collapse)
//! - Drops empty tags, deduplicates `prerequisiteLessonIds` and `linkedGrammarPointIds`
//! - Produces per-field `SoftFixPreview` list for expandable diff in `PreviewHost`
//! - Failure-isolated `run_save_pipeline` with full yellow post-save hint (`build_post_save_hint`)
//!   covering warnings, empty lessons, low-quality sections, `[待补]` placeholders & `needs-review` tags,
//!   plus optional `SaveBrief`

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

/// Strip matching outer wrapping quotes (ASCII or CJK pairs) ONLY when the interior contains
/// NO quote characters of the same kind — preventing corruption of strings like `"a"b"` into `a"b`.
pub fn strip_wrapping_quotes(s: &str) -> Option<String> {
    const QUOTE_PAIRS: [(char, char); 6] = [
        ('"', '"'),
        ('\'', '\''),
        ('“', '”'),
        ('‘', '’'),
        ('「', '」'),
        ('『', '』'),
    ];
    for (open_q, close_q) in QUOTE_PAIRS {
        if s.starts_with(open_q) && s.ends_with(close_q) {
            let open_len = open_q.len_utf8();
            let close_len = close_q.len_utf8();
            if s.len() > open_len + close_len {
                let inner_raw = &s[open_len..s.len() - close_len];
                // Never strip if any interior quote of the same pair exists!
                if inner_raw.contains(open_q) || inner_raw.contains(close_q) {
                    return None;
                }
                let inner = inner_raw.trim();
                if !inner.is_empty() {
                    return Some(inner.to_string());
                }
            }
        }
    }
    None
}

fn normalize_bundle_collecting(
    bundle: &mut CourseBundle,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
) -> AutopilotSummary {
    let mut summary = AutopilotSummary::default();

    for v in &mut bundle.vocab {
        clean_text_field(
            &mut v.term,
            &format!("vocab:{}.term", v.id),
            &mut summary,
            previews.as_deref_mut(),
        );
        clean_text_field(
            &mut v.translation,
            &format!("vocab:{}.translation", v.id),
            &mut summary,
            previews.as_deref_mut(),
        );
        if let Some(ref mut pron) = v.pronunciation {
            clean_text_field(
                pron,
                &format!("vocab:{}.pronunciation", v.id),
                &mut summary,
                previews.as_deref_mut(),
            );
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
        clean_text_field(
            &mut e.term,
            &format!("expr:{}.term", e.id),
            &mut summary,
            previews.as_deref_mut(),
        );
        clean_text_field(
            &mut e.translation,
            &format!("expr:{}.translation", e.id),
            &mut summary,
            previews.as_deref_mut(),
        );
        if let Some(ref mut pron) = e.pronunciation {
            clean_text_field(
                pron,
                &format!("expr:{}.pronunciation", e.id),
                &mut summary,
                previews.as_deref_mut(),
            );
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
        clean_text_field(
            &mut g.title,
            &format!("grammar:{}.title", g.id),
            &mut summary,
            previews.as_deref_mut(),
        );
        clean_text_field(
            &mut g.explanation,
            &format!("grammar:{}.explanation", g.id),
            &mut summary,
            previews.as_deref_mut(),
        );
    }

    for sec in &mut bundle.sections {
        let sid = sec.id.clone();
        clean_text_field(
            &mut sec.name,
            &format!("section:{sid}.name"),
            &mut summary,
            previews.as_deref_mut(),
        );
        for unit in &mut sec.units {
            let uid = unit.id.clone();
            clean_text_field(
                &mut unit.name,
                &format!("unit:{uid}.name"),
                &mut summary,
                previews.as_deref_mut(),
            );
            for lesson in &mut unit.lessons {
                let lid = lesson.id.clone();
                clean_text_field(
                    &mut lesson.name,
                    &format!("lesson:{lid}.name"),
                    &mut summary,
                    previews.as_deref_mut(),
                );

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

    // 3. Strip paired surrounding quotes ONLY when no interior quote of the same kind exists
    if let Some(unquoted) = strip_wrapping_quotes(s) {
        *s = unquoted;
        summary.stripped_quotes += 1;
        rule_applied = Some("strip_quotes");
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

// ── Post-Save Yellow Quality Hint (mirrors `scope_format.py:162-247`) ──────

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PostSaveHintSummary {
    pub has_hints: bool,
    pub warning_count: usize,
    pub empty_lesson_count: usize,
    pub weak_section_count: usize,
    pub placeholder_count: usize,
    pub needs_review_count: usize,
    pub parts: Vec<String>,
    pub message: Option<String>,
}

pub(crate) fn is_stub_tag_str(tag: &str) -> bool {
    matches!(
        tag.trim().to_ascii_lowercase().as_str(),
        "needs-review" | "needs_review" | "auto-fix"
    )
}

pub(crate) fn count_bundle_hygiene_signals(bundle: &CourseBundle) -> (usize, usize) {
    let mut placeholders = 0usize;
    let mut needs_review = 0usize;

    for v in &bundle.vocab {
        if v.tags.iter().any(|t| is_stub_tag_str(t)) {
            needs_review += 1;
        }
        if v.translation.trim().is_empty()
            || v.translation.contains("[待补]")
            || v.term.contains("[待补]")
        {
            placeholders += 1;
        }
    }
    for e in &bundle.expressions {
        if e.tags.iter().any(|t| is_stub_tag_str(t)) {
            needs_review += 1;
        }
        if e.translation.trim().is_empty()
            || e.translation.contains("[待补]")
            || e.term.contains("[待补]")
        {
            placeholders += 1;
        }
    }
    for g in &bundle.grammar_points {
        let has_tag = g
            .extra
            .get("tags")
            .and_then(Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .any(is_stub_tag_str)
            });
        if has_tag {
            needs_review += 1;
        }
        if g.explanation.trim().is_empty()
            || g.explanation.contains("[待补]")
            || g.title.contains("[待补]")
        {
            placeholders += 1;
        }
    }
    (placeholders, needs_review)
}

/// Summarize non-blocking post-save yellow hints (validation warnings, empty lessons,
/// low-quality sections, `[待补]` placeholders, and `needs-review` tags).
pub fn build_post_save_hint(store: &CourseStore) -> PostSaveHintSummary {
    let warning_count = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Warning)
        .count();

    let mut empty_lesson_count = 0usize;
    let mut weak_secs: Vec<String> = Vec::new();
    for s in &store.bundle.sections {
        let m = compute_section_quality_mean(s, &store.bundle.vocab);
        if m > 0.0 && m < 0.70 {
            weak_secs.push(format!("{}({:.0}%)", s.id, m * 100.0));
        }
        for u in &s.units {
            for l in &u.lessons {
                if l.is_empty() {
                    empty_lesson_count += 1;
                }
            }
        }
    }
    let (placeholder_count, needs_review_count) = count_bundle_hygiene_signals(&store.bundle);

    let mut parts = Vec::new();
    if warning_count > 0 {
        parts.push(format!("警告 {warning_count}"));
    }
    if empty_lesson_count > 0 {
        parts.push(format!("空课 {empty_lesson_count}"));
    }
    if !weak_secs.is_empty() {
        parts.push(format!(
            "低质节 {}（{}）",
            weak_secs.len(),
            weak_secs.join("、")
        ));
    }
    if placeholder_count > 0 {
        parts.push(format!("待补 {placeholder_count}"));
    }
    if needs_review_count > 0 {
        parts.push(format!("needs-review {needs_review_count}"));
    }

    let has_hints = !parts.is_empty();
    let message = if has_hints {
        Some(format!("💛 已保存 · 仍有可改善：{}", parts.join(" · ")))
    } else {
        None
    };

    PostSaveHintSummary {
        has_hints,
        warning_count,
        empty_lesson_count,
        weak_section_count: weak_secs.len(),
        placeholder_count,
        needs_review_count,
        parts,
        message,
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
/// 3. Post-save yellow quality hint (warnings / empty lessons / weak sections / `[待补]` / `needs-review`)
/// 4. Optional `SaveBrief` operational summary (both `save_brief` and `quality_hint` populated cleanly)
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

    let post_hint = build_post_save_hint(store);
    let quality_hint = post_hint.message;

    let auto_changes = autopilot_summary
        .as_ref()
        .map(AutopilotSummary::total_changes)
        .unwrap_or(0);
    if auto_changes > 0 {
        isolated_notes.push(autopilot_summary.as_ref().unwrap().human_summary());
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
