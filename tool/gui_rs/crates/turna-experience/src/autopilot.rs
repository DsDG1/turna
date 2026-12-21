//! Soft Autopilot: safe, deterministic, Undo-backed hygiene normalization + SavePipeline.
//!
//! Mirrors `retired-python-gui/src/backend/experience/soft_autopilot.py`, `save_pipeline.py`, & `scope_format.py`:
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
    build_vocab_role_map, compute_section_quality_mean_with_roles, CourseBundle, CourseStore,
    CourseValidator, Lesson, ProblemLevel,
};

use crate::context_bus::ContextBus;
use crate::skills::build_save_brief_from_counts;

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

/// Preview what Soft Autopilot would normalize without mutating or cloning `bundle`.
pub fn preview_soft_autopilot(bundle: &CourseBundle) -> AutopilotSummary {
    preview_soft_autopilot_collecting(bundle, None, 0)
}

/// Read-only preview collecting up to `limit` per-field diff items without cloning `bundle`.
pub fn preview_soft_autopilot_items_limited(
    bundle: &CourseBundle,
    limit: usize,
) -> (AutopilotSummary, Vec<SoftFixPreview>) {
    let mut previews = Vec::new();
    let summary = preview_soft_autopilot_collecting(bundle, Some(&mut previews), limit);
    (summary, previews)
}

/// Preview per-field diff items for `PreviewHost` expandable view without mutating or cloning `bundle`.
pub fn preview_soft_autopilot_items(
    bundle: &CourseBundle,
) -> (AutopilotSummary, Vec<SoftFixPreview>) {
    preview_soft_autopilot_items_limited(bundle, 120)
}

fn preview_soft_autopilot_collecting(
    bundle: &CourseBundle,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
    limit: usize,
) -> AutopilotSummary {
    let mut summary = AutopilotSummary::default();
    let mut seen_refs: HashSet<&str> = HashSet::new();

    for v in &bundle.vocab {
        inspect_text_field_preview(
            &v.term,
            || format!("vocab:{}.term", v.id),
            &mut summary,
            previews.as_deref_mut(),
            limit,
        );
        inspect_text_field_preview(
            &v.translation,
            || format!("vocab:{}.translation", v.id),
            &mut summary,
            previews.as_deref_mut(),
            limit,
        );
        if let Some(ref pron) = v.pronunciation {
            inspect_text_field_preview(
                pron,
                || format!("vocab:{}.pronunciation", v.id),
                &mut summary,
                previews.as_deref_mut(),
                limit,
            );
        }
        let dropped = v.tags.iter().filter(|t| t.trim().is_empty()).count();
        if dropped > 0 {
            summary.dropped_empty_tags += dropped;
            let before_tags = v.tags.len();
            push_preview_limited(
                &mut previews,
                limit,
                "drop_empty_tag",
                || format!("vocab:{}.tags", v.id),
                || format!("{before_tags} tags"),
                || format!("{} tags", before_tags - dropped),
            );
        }
    }
    for e in &bundle.expressions {
        inspect_text_field_preview(
            &e.term,
            || format!("expr:{}.term", e.id),
            &mut summary,
            previews.as_deref_mut(),
            limit,
        );
        inspect_text_field_preview(
            &e.translation,
            || format!("expr:{}.translation", e.id),
            &mut summary,
            previews.as_deref_mut(),
            limit,
        );
        if let Some(ref pron) = e.pronunciation {
            inspect_text_field_preview(
                pron,
                || format!("expr:{}.pronunciation", e.id),
                &mut summary,
                previews.as_deref_mut(),
                limit,
            );
        }
        let dropped = e.tags.iter().filter(|t| t.trim().is_empty()).count();
        if dropped > 0 {
            summary.dropped_empty_tags += dropped;
            let before_tags = e.tags.len();
            push_preview_limited(
                &mut previews,
                limit,
                "drop_empty_tag",
                || format!("expr:{}.tags", e.id),
                || format!("{before_tags} tags"),
                || format!("{} tags", before_tags - dropped),
            );
        }
    }
    for g in &bundle.grammar_points {
        inspect_text_field_preview(
            &g.title,
            || format!("grammar:{}.title", g.id),
            &mut summary,
            previews.as_deref_mut(),
            limit,
        );
        inspect_text_field_preview(
            &g.explanation,
            || format!("grammar:{}.explanation", g.id),
            &mut summary,
            previews.as_deref_mut(),
            limit,
        );
    }
    for sec in &bundle.sections {
        let sid = sec.id.as_str();
        inspect_text_field_preview(
            &sec.name,
            || format!("section:{sid}.name"),
            &mut summary,
            previews.as_deref_mut(),
            limit,
        );
        for unit in &sec.units {
            let uid = unit.id.as_str();
            inspect_text_field_preview(
                &unit.name,
                || format!("unit:{uid}.name"),
                &mut summary,
                previews.as_deref_mut(),
                limit,
            );
            for lesson in &unit.lessons {
                let lid = lesson.id.as_str();
                inspect_text_field_preview(
                    &lesson.name,
                    || format!("lesson:{lid}.name"),
                    &mut summary,
                    previews.as_deref_mut(),
                    limit,
                );
                if !lesson.prerequisite_lesson_ids.is_empty() {
                    seen_refs.clear();
                    let mut kept = 0usize;
                    for id in &lesson.prerequisite_lesson_ids {
                        if !id.trim().is_empty() && seen_refs.insert(id.as_str()) {
                            kept += 1;
                        }
                    }
                    let diff = lesson.prerequisite_lesson_ids.len() - kept;
                    if diff > 0 {
                        summary.deduped_refs += diff;
                        let before = lesson.prerequisite_lesson_ids.len();
                        push_preview_limited(
                            &mut previews,
                            limit,
                            "dedup_prereq",
                            || format!("lesson:{lid}.prerequisiteLessonIds"),
                            || format!("{before} refs"),
                            || format!("{kept} refs"),
                        );
                    }
                }
                if let Some(arr) = lesson
                    .content
                    .get("linkedGrammarPointIds")
                    .and_then(Value::as_array)
                {
                    seen_refs.clear();
                    let mut kept = 0usize;
                    for v in arr {
                        if let Some(s) = v.as_str() {
                            if !s.trim().is_empty() && seen_refs.insert(s) {
                                kept += 1;
                            }
                        }
                    }
                    let diff_g = arr.len() - kept;
                    if diff_g > 0 {
                        summary.deduped_refs += diff_g;
                        let before = arr.len();
                        push_preview_limited(
                            &mut previews,
                            limit,
                            "dedup_grammar",
                            || format!("lesson:{lid}.linkedGrammarPointIds"),
                            || format!("{before} refs"),
                            || format!("{kept} refs"),
                        );
                    }
                }
                for key in ["stages", "subLessons", "listeningPhases"] {
                    if let Some(arr) = lesson.content.get(key).and_then(Value::as_array) {
                        for (ci, container) in arr.iter().enumerate() {
                            inspect_missing_id_preview(
                                container,
                                "st",
                                || format!("lesson:{lid}.{key}[{ci}].id"),
                                &mut summary.filled_missing_ids,
                                previews.as_deref_mut(),
                                limit,
                            );
                            if let Some(items) = container.get("items").and_then(Value::as_array) {
                                inspect_items_preview(
                                    items,
                                    lid,
                                    key,
                                    ci,
                                    None,
                                    &mut summary,
                                    previews.as_deref_mut(),
                                    limit,
                                );
                            }
                            if let Some(stages) = container.get("stages").and_then(Value::as_array) {
                                for (si, st) in stages.iter().enumerate() {
                                    inspect_missing_id_preview(
                                        st,
                                        "st",
                                        || format!("lesson:{lid}.{key}[{ci}].stages[{si}].id"),
                                        &mut summary.filled_missing_ids,
                                        previews.as_deref_mut(),
                                        limit,
                                    );
                                    if let Some(items) = st.get("items").and_then(Value::as_array) {
                                        inspect_items_preview(
                                            items,
                                            lid,
                                            key,
                                            ci,
                                            Some(si),
                                            &mut summary,
                                            previews.as_deref_mut(),
                                            limit,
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

/// Fast short-circuiting read-only check returning `true` on the FIRST field that Soft Autopilot
/// would actually modify (avoids scanning the entire bundle when dirty, and avoids `push_undo()`
/// cloning when clean).
pub(crate) fn has_any_soft_autopilot_change(bundle: &CourseBundle) -> bool {
    let mut seen_refs: HashSet<&str> = HashSet::new();
    for v in &bundle.vocab {
        if text_would_change(&v.term)
            || text_would_change(&v.translation)
            || v.pronunciation.as_deref().is_some_and(text_would_change)
            || v.tags.iter().any(|t| t.trim().is_empty())
        {
            return true;
        }
    }
    for e in &bundle.expressions {
        if text_would_change(&e.term)
            || text_would_change(&e.translation)
            || e.pronunciation.as_deref().is_some_and(text_would_change)
            || e.tags.iter().any(|t| t.trim().is_empty())
        {
            return true;
        }
    }
    for g in &bundle.grammar_points {
        if text_would_change(&g.title) || text_would_change(&g.explanation) {
            return true;
        }
    }
    for sec in &bundle.sections {
        if text_would_change(&sec.name) {
            return true;
        }
        for unit in &sec.units {
            if text_would_change(&unit.name) {
                return true;
            }
            for lesson in &unit.lessons {
                if text_would_change(&lesson.name) {
                    return true;
                }
                if !lesson.prerequisite_lesson_ids.is_empty() {
                    seen_refs.clear();
                    for id in &lesson.prerequisite_lesson_ids {
                        if id.trim().is_empty() || !seen_refs.insert(id.as_str()) {
                            return true;
                        }
                    }
                }
                if let Some(arr) = lesson
                    .content
                    .get("linkedGrammarPointIds")
                    .and_then(Value::as_array)
                {
                    seen_refs.clear();
                    for v in arr {
                        match v.as_str() {
                            Some(s) if !s.trim().is_empty() && seen_refs.insert(s) => {}
                            _ => return true,
                        }
                    }
                }
                for key in ["stages", "subLessons", "listeningPhases"] {
                    if let Some(arr) = lesson.content.get(key).and_then(Value::as_array) {
                        for container in arr {
                            if is_missing_id(container) {
                                return true;
                            }
                            if let Some(items) = container.get("items").and_then(Value::as_array) {
                                if items_have_any_change(items) {
                                    return true;
                                }
                            }
                            if let Some(stages) = container.get("stages").and_then(Value::as_array) {
                                for st in stages {
                                    if is_missing_id(st) {
                                        return true;
                                    }
                                    if let Some(items) = st.get("items").and_then(Value::as_array) {
                                        if items_have_any_change(items) {
                                            return true;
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
    false
}

/// Combined single-pass lesson inspection used by `BundleAnalysisCache`:
/// updates Soft Autopilot counts AND counts interaction items + monotonic runtimeType imbalance
/// in a single traversal (zero `Vec` / `HashSet` allocations for interaction checks).
pub(crate) fn inspect_lesson_for_analysis<'a>(
    lesson: &'a Lesson,
    summary: &mut AutopilotSummary,
    seen_refs: &mut HashSet<&'a str>,
) -> (usize, bool) {
    inspect_text_field(&lesson.name, summary);
    if !lesson.prerequisite_lesson_ids.is_empty() {
        seen_refs.clear();
        let mut kept = 0usize;
        for id in &lesson.prerequisite_lesson_ids {
            if !id.trim().is_empty() && seen_refs.insert(id.as_str()) {
                kept += 1;
            }
        }
        summary.deduped_refs += lesson.prerequisite_lesson_ids.len() - kept;
    }
    if let Some(arr) = lesson
        .content
        .get("linkedGrammarPointIds")
        .and_then(Value::as_array)
    {
        seen_refs.clear();
        let mut kept = 0usize;
        for v in arr {
            if let Some(s) = v.as_str() {
                if !s.trim().is_empty() && seen_refs.insert(s) {
                    kept += 1;
                }
            }
        }
        summary.deduped_refs += arr.len() - kept;
    }

    let mut item_count = 0usize;
    let mut first_rt: Option<&str> = None;
    let mut has_second_rt = false;

    let mut track_rt = |item: &'a Value| {
        item_count += 1;
        if !has_second_rt {
            if let Some(rt) = item.get("runtimeType").and_then(Value::as_str) {
                match first_rt {
                    None => first_rt = Some(rt),
                    Some(prev) if prev != rt => has_second_rt = true,
                    Some(_) => {}
                }
            }
        }
    };

    for key in ["stages", "subLessons", "listeningPhases"] {
        if let Some(arr) = lesson.content.get(key).and_then(Value::as_array) {
            for container in arr {
                inspect_missing_id(container, &mut summary.filled_missing_ids);
                if let Some(items) = container.get("items").and_then(Value::as_array) {
                    for item in items {
                        track_rt(item);
                        inspect_single_item(item, summary);
                    }
                }
                if let Some(stages) = container.get("stages").and_then(Value::as_array) {
                    for st in stages {
                        inspect_missing_id(st, &mut summary.filled_missing_ids);
                        if let Some(items) = st.get("items").and_then(Value::as_array) {
                            for item in items {
                                track_rt(item);
                                inspect_single_item(item, summary);
                            }
                        }
                    }
                }
            }
        }
    }

    // Also include top-level `items` & `questions` for interaction balance (matching `iter_lesson_interactions`)
    for key in ["items", "questions"] {
        if let Some(items) = lesson.content.get(key).and_then(Value::as_array) {
            for item in items {
                track_rt(item);
            }
        }
    }

    let is_imbalanced = item_count >= 4 && !has_second_rt;
    (item_count, is_imbalanced)
}

#[inline]
fn text_needs_cleaning(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    if s.trim().len() != s.len() {
        return true;
    }
    if s.is_ascii() {
        let bytes = s.as_bytes();
        if matches!(bytes[0], b'"' | b'\'') {
            return true;
        }
        let mut prev_space = false;
        for &b in bytes {
            if b == b'\t' {
                return true;
            }
            if b == b' ' {
                if prev_space {
                    return true;
                }
                prev_space = true;
            } else {
                prev_space = false;
            }
        }
        return false;
    }
    let first = s.chars().next().unwrap_or('\0');
    if matches!(first, '"' | '\'' | '“' | '‘' | '「' | '『') {
        return true;
    }
    if s.contains("  ") {
        return true;
    }
    s.chars().any(|c| {
        matches!(
            c,
            '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}' | '\t' | '\u{00A0}' | '\u{3000}'
        )
    })
}

fn text_would_change(s: &str) -> bool {
    if !text_needs_cleaning(s) {
        return false;
    }
    let mut scratch = s.to_string();
    let mut tmp = AutopilotSummary::default();
    clean_text_field_lazy(&mut scratch, String::new, &mut tmp, None, 0);
    tmp.total_changes() > 0
}

#[inline]
pub(crate) fn inspect_text_field(s: &str, summary: &mut AutopilotSummary) {
    if !text_needs_cleaning(s) {
        return;
    }
    let mut scratch = s.to_string();
    clean_text_field_lazy(&mut scratch, String::new, summary, None, 0);
}

#[inline]
fn inspect_text_field_preview<F: FnOnce() -> String>(
    s: &str,
    location: F,
    summary: &mut AutopilotSummary,
    previews: Option<&mut Vec<SoftFixPreview>>,
    limit: usize,
) {
    if !text_needs_cleaning(s) {
        return;
    }
    let mut scratch = s.to_string();
    clean_text_field_lazy(&mut scratch, location, summary, previews, limit);
}

#[inline]
fn is_missing_id(obj: &Value) -> bool {
    obj.as_object().is_some_and(|map| {
        map.get("id")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
    })
}

#[inline]
fn inspect_missing_id(obj: &Value, counter: &mut usize) {
    if is_missing_id(obj) {
        *counter += 1;
    }
}

#[inline]
fn inspect_missing_id_preview<F: FnOnce() -> String>(
    obj: &Value,
    prefix: &str,
    location: F,
    counter: &mut usize,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
    limit: usize,
) {
    if is_missing_id(obj) {
        *counter += 1;
        push_preview_limited(
            &mut previews,
            limit,
            "fill_missing_id",
            location,
            || "(空)".to_string(),
            || CourseBundle::next_short_id(prefix),
        );
    }
}

fn inspect_single_item(item: &Value, summary: &mut AutopilotSummary) {
    inspect_missing_id(item, &mut summary.filled_missing_ids);
    if let Some(map) = item.as_object() {
        for field in ["prompt", "sentence", "answer", "expected", "targetText"] {
            if let Some(Value::String(s)) = map.get(field) {
                inspect_text_field(s, summary);
            }
        }
        if let Some(opts) = map.get("options").and_then(Value::as_array) {
            for o in opts {
                if let Value::String(s) = o {
                    inspect_text_field(s, summary);
                }
            }
        }
    }
}

fn items_have_any_change(items: &[Value]) -> bool {
    for item in items {
        if is_missing_id(item) {
            return true;
        }
        if let Some(map) = item.as_object() {
            for field in ["prompt", "sentence", "answer", "expected", "targetText"] {
                if let Some(Value::String(s)) = map.get(field) {
                    if text_would_change(s) {
                        return true;
                    }
                }
            }
            if let Some(opts) = map.get("options").and_then(Value::as_array) {
                for o in opts {
                    if let Value::String(s) = o {
                        if text_would_change(s) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn inspect_items_preview(
    items: &[Value],
    lid: &str,
    key: &str,
    ci: usize,
    stage_idx: Option<usize>,
    summary: &mut AutopilotSummary,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
    limit: usize,
) {
    let fmt_prefix = |ii: usize| -> String {
        match stage_idx {
            Some(si) => format!("lesson:{lid}.{key}[{ci}].stages[{si}].items[{ii}]"),
            None => format!("lesson:{lid}.{key}[{ci}].items[{ii}]"),
        }
    };
    for (ii, item) in items.iter().enumerate() {
        inspect_missing_id_preview(
            item,
            "it",
            || format!("{}.id", fmt_prefix(ii)),
            &mut summary.filled_missing_ids,
            previews.as_deref_mut(),
            limit,
        );
        if let Some(map) = item.as_object() {
            for field in ["prompt", "sentence", "answer", "expected", "targetText"] {
                if let Some(Value::String(s)) = map.get(field) {
                    inspect_text_field_preview(
                        s,
                        || format!("{}.{field}", fmt_prefix(ii)),
                        summary,
                        previews.as_deref_mut(),
                        limit,
                    );
                }
            }
            if let Some(opts) = map.get("options").and_then(Value::as_array) {
                for (oi, o) in opts.iter().enumerate() {
                    if let Value::String(s) = o {
                        inspect_text_field_preview(
                            s,
                            || format!("{}.options[{oi}]", fmt_prefix(ii)),
                            summary,
                            previews.as_deref_mut(),
                            limit,
                        );
                    }
                }
            }
        }
    }
}

/// Apply Soft Autopilot onto `store` as a single Undo-able transaction (no-op if 0 changes).
pub fn run_soft_autopilot(store: &mut CourseStore) -> AutopilotSummary {
    if !has_any_soft_autopilot_change(&store.bundle) {
        return AutopilotSummary::default();
    }
    store.push_undo();
    normalize_bundle_in_place(&mut store.bundle)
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
    const LIMIT: usize = 120;
    let mut summary = AutopilotSummary::default();

    for v in &mut bundle.vocab {
        let vid = v.id.as_str();
        clean_text_field_lazy(
            &mut v.term,
            || format!("vocab:{vid}.term"),
            &mut summary,
            previews.as_deref_mut(),
            LIMIT,
        );
        clean_text_field_lazy(
            &mut v.translation,
            || format!("vocab:{vid}.translation"),
            &mut summary,
            previews.as_deref_mut(),
            LIMIT,
        );
        if let Some(ref mut pron) = v.pronunciation {
            clean_text_field_lazy(
                pron,
                || format!("vocab:{vid}.pronunciation"),
                &mut summary,
                previews.as_deref_mut(),
                LIMIT,
            );
        }
        let before_tags = v.tags.len();
        v.tags.retain(|t| !t.trim().is_empty());
        let dropped = before_tags.saturating_sub(v.tags.len());
        if dropped > 0 {
            summary.dropped_empty_tags += dropped;
            let after_tags = v.tags.len();
            push_preview_limited(
                &mut previews,
                LIMIT,
                "drop_empty_tag",
                || format!("vocab:{vid}.tags"),
                || format!("{before_tags} tags"),
                || format!("{after_tags} tags"),
            );
        }
    }
    for e in &mut bundle.expressions {
        let eid = e.id.as_str();
        clean_text_field_lazy(
            &mut e.term,
            || format!("expr:{eid}.term"),
            &mut summary,
            previews.as_deref_mut(),
            LIMIT,
        );
        clean_text_field_lazy(
            &mut e.translation,
            || format!("expr:{eid}.translation"),
            &mut summary,
            previews.as_deref_mut(),
            LIMIT,
        );
        if let Some(ref mut pron) = e.pronunciation {
            clean_text_field_lazy(
                pron,
                || format!("expr:{eid}.pronunciation"),
                &mut summary,
                previews.as_deref_mut(),
                LIMIT,
            );
        }
        let before_tags = e.tags.len();
        e.tags.retain(|t| !t.trim().is_empty());
        let dropped = before_tags.saturating_sub(e.tags.len());
        if dropped > 0 {
            summary.dropped_empty_tags += dropped;
            let after_tags = e.tags.len();
            push_preview_limited(
                &mut previews,
                LIMIT,
                "drop_empty_tag",
                || format!("expr:{eid}.tags"),
                || format!("{before_tags} tags"),
                || format!("{after_tags} tags"),
            );
        }
    }
    for g in &mut bundle.grammar_points {
        let gid = g.id.as_str();
        clean_text_field_lazy(
            &mut g.title,
            || format!("grammar:{gid}.title"),
            &mut summary,
            previews.as_deref_mut(),
            LIMIT,
        );
        clean_text_field_lazy(
            &mut g.explanation,
            || format!("grammar:{gid}.explanation"),
            &mut summary,
            previews.as_deref_mut(),
            LIMIT,
        );
    }

    for sec in &mut bundle.sections {
        let sid = sec.id.as_str();
        clean_text_field_lazy(
            &mut sec.name,
            || format!("section:{sid}.name"),
            &mut summary,
            previews.as_deref_mut(),
            LIMIT,
        );
        for unit in &mut sec.units {
            let uid = unit.id.as_str();
            clean_text_field_lazy(
                &mut unit.name,
                || format!("unit:{uid}.name"),
                &mut summary,
                previews.as_deref_mut(),
                LIMIT,
            );
            for lesson in &mut unit.lessons {
                let lid = lesson.id.as_str();
                clean_text_field_lazy(
                    &mut lesson.name,
                    || format!("lesson:{lid}.name"),
                    &mut summary,
                    previews.as_deref_mut(),
                    LIMIT,
                );

                // Deduplicate prerequisiteLessonIds while preserving order
                if !lesson.prerequisite_lesson_ids.is_empty() {
                    let before = lesson.prerequisite_lesson_ids.len();
                    let mut seen = HashSet::new();
                    lesson
                        .prerequisite_lesson_ids
                        .retain(|id| !id.trim().is_empty() && seen.insert(id.clone()));
                    let diff = before.saturating_sub(lesson.prerequisite_lesson_ids.len());
                    if diff > 0 {
                        summary.deduped_refs += diff;
                        let after = lesson.prerequisite_lesson_ids.len();
                        push_preview_limited(
                            &mut previews,
                            LIMIT,
                            "dedup_prereq",
                            || format!("lesson:{lid}.prerequisiteLessonIds"),
                            || format!("{before} refs"),
                            || format!("{after} refs"),
                        );
                    }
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
                        let after = arr.len();
                        push_preview_limited(
                            &mut previews,
                            LIMIT,
                            "dedup_grammar",
                            || format!("lesson:{lid}.linkedGrammarPointIds"),
                            || format!("{b} refs"),
                            || format!("{after} refs"),
                        );
                    }
                }

                // Fill missing container/item IDs and clean text fields
                for key in ["stages", "subLessons", "listeningPhases"] {
                    if let Some(arr) = lesson.content.get_mut(key).and_then(Value::as_array_mut) {
                        for (ci, container) in arr.iter_mut().enumerate() {
                            ensure_id_lazy(
                                container,
                                "st",
                                || format!("lesson:{lid}.{key}[{ci}].id"),
                                &mut summary.filled_missing_ids,
                                previews.as_deref_mut(),
                                LIMIT,
                            );
                            if let Some(items) =
                                container.get_mut("items").and_then(Value::as_array_mut)
                            {
                                normalize_items_lazy(
                                    items,
                                    lid,
                                    key,
                                    ci,
                                    None,
                                    &mut summary,
                                    previews.as_deref_mut(),
                                    LIMIT,
                                );
                            }
                            if let Some(stages) =
                                container.get_mut("stages").and_then(Value::as_array_mut)
                            {
                                for (si, st) in stages.iter_mut().enumerate() {
                                    ensure_id_lazy(
                                        st,
                                        "st",
                                        || format!("lesson:{lid}.{key}[{ci}].stages[{si}].id"),
                                        &mut summary.filled_missing_ids,
                                        previews.as_deref_mut(),
                                        LIMIT,
                                    );
                                    if let Some(items) =
                                        st.get_mut("items").and_then(Value::as_array_mut)
                                    {
                                        normalize_items_lazy(
                                            items,
                                            lid,
                                            key,
                                            ci,
                                            Some(si),
                                            &mut summary,
                                            previews.as_deref_mut(),
                                            LIMIT,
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

#[inline]
fn push_preview_limited<FL, FB, FA>(
    previews: &mut Option<&mut Vec<SoftFixPreview>>,
    limit: usize,
    rule: &'static str,
    location: FL,
    before: FB,
    after: FA,
) where
    FL: FnOnce() -> String,
    FB: FnOnce() -> String,
    FA: FnOnce() -> String,
{
    if let Some(list) = previews.as_deref_mut() {
        if list.len() < limit {
            list.push(SoftFixPreview {
                rule,
                location: location(),
                before: before(),
                after: after(),
            });
        }
    }
}

fn clean_text_field_lazy<F: FnOnce() -> String>(
    s: &mut String,
    location: F,
    summary: &mut AutopilotSummary,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
    limit: usize,
) {
    if !text_needs_cleaning(s) {
        return;
    }
    let want_preview = previews.as_deref().is_some_and(|list| list.len() < limit);
    let original = if want_preview { Some(s.clone()) } else { None };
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

    if let Some(orig) = original {
        if *s != orig {
            let after = s.clone();
            push_preview_limited(
                &mut previews,
                limit,
                rule_applied.unwrap_or("normalize"),
                location,
                || orig,
                || after,
            );
        }
    }
}

fn ensure_id_lazy<F: FnOnce() -> String>(
    obj: &mut Value,
    prefix: &str,
    location: F,
    counter: &mut usize,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
    limit: usize,
) {
    if let Some(map) = obj.as_object_mut() {
        let missing = map
            .get("id")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty());
        if missing {
            let new_id = CourseBundle::next_short_id(prefix);
            let preview_id = if previews.as_deref().is_some_and(|list| list.len() < limit) {
                Some(new_id.clone())
            } else {
                None
            };
            map.insert("id".to_string(), Value::String(new_id));
            *counter += 1;
            if let Some(pid) = preview_id {
                push_preview_limited(
                    &mut previews,
                    limit,
                    "fill_missing_id",
                    location,
                    || "(空)".to_string(),
                    || pid,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn normalize_items_lazy(
    items: &mut [Value],
    lid: &str,
    key: &str,
    ci: usize,
    stage_idx: Option<usize>,
    summary: &mut AutopilotSummary,
    mut previews: Option<&mut Vec<SoftFixPreview>>,
    limit: usize,
) {
    let fmt_prefix = |ii: usize| -> String {
        match stage_idx {
            Some(si) => format!("lesson:{lid}.{key}[{ci}].stages[{si}].items[{ii}]"),
            None => format!("lesson:{lid}.{key}[{ci}].items[{ii}]"),
        }
    };
    for (ii, item) in items.iter_mut().enumerate() {
        ensure_id_lazy(
            item,
            "it",
            || format!("{}.id", fmt_prefix(ii)),
            &mut summary.filled_missing_ids,
            previews.as_deref_mut(),
            limit,
        );
        if let Some(map) = item.as_object_mut() {
            for field in ["prompt", "sentence", "answer", "expected", "targetText"] {
                if let Some(Value::String(s)) = map.get_mut(field) {
                    clean_text_field_lazy(
                        s,
                        || format!("{}.{field}", fmt_prefix(ii)),
                        summary,
                        previews.as_deref_mut(),
                        limit,
                    );
                }
            }
            if let Some(opts) = map.get_mut("options").and_then(Value::as_array_mut) {
                for (oi, o) in opts.iter_mut().enumerate() {
                    if let Value::String(s) = o {
                        clean_text_field_lazy(
                            s,
                            || format!("{}.options[{oi}]", fmt_prefix(ii)),
                            summary,
                            previews.as_deref_mut(),
                            limit,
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

#[inline]
pub(crate) fn is_stub_tag_str(tag: &str) -> bool {
    let t = tag.trim();
    t.eq_ignore_ascii_case("needs-review")
        || t.eq_ignore_ascii_case("needs_review")
        || t.eq_ignore_ascii_case("auto-fix")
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

fn build_post_save_hint_from_counts(
    warning_count: usize,
    empty_lesson_count: usize,
    weak_secs: Vec<String>,
    placeholder_count: usize,
    needs_review_count: usize,
) -> PostSaveHintSummary {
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
    let role_map = build_vocab_role_map(&store.bundle.vocab);
    for s in &store.bundle.sections {
        let m = compute_section_quality_mean_with_roles(s, &role_map);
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

    build_post_save_hint_from_counts(
        warning_count,
        empty_lesson_count,
        weak_secs,
        placeholder_count,
        needs_review_count,
    )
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
/// 1. Optional Soft Autopilot hygiene (Undo-backed, short-circuiting single check when dirty)
/// 2. Atomic staged save + validation via `CourseStore::save_with_validator`
/// 3. Unified single-pass post-save scan feeding BOTH yellow quality hint and optional `SaveBrief`
pub fn run_save_pipeline(
    store: &mut CourseStore,
    validator: &dyn CourseValidator,
    enable_soft_autopilot: bool,
    include_save_brief: bool,
) -> SavePipelineResult {
    run_save_pipeline_with_bus(
        store,
        validator,
        enable_soft_autopilot,
        include_save_brief,
        None,
    )
}

/// Same as `run_save_pipeline`, but reuses/populates `bus.precog` so rollback hits the 2-slot
/// analysis cache in 0ms and subsequent `CopilotState::refresh` reuses the post-save analysis.
pub fn run_save_pipeline_with_bus(
    store: &mut CourseStore,
    validator: &dyn CourseValidator,
    enable_soft_autopilot: bool,
    include_save_brief: bool,
    bus: Option<&mut ContextBus>,
) -> SavePipelineResult {
    let mut isolated_notes = Vec::new();
    let autopilot_summary = if enable_soft_autopilot {
        Some(run_soft_autopilot(store))
    } else {
        None
    };

    let save_res = store.save_with_validator(validator);
    // Soft Autopilot already pushed one undo entry before normalizing. Roll just that
    // normalization back on a rejected save so the user's own pre-save edits survive.
    if !save_res.ok
        && autopilot_summary
            .as_ref()
            .is_some_and(|s| s.total_changes() > 0)
    {
        let _ = store.undo();
    }
    let mut errors_count = 0usize;
    let mut warnings_count = 0usize;
    for p in &store.last_problems {
        match p.level {
            ProblemLevel::Error => errors_count += 1,
            ProblemLevel::Warning => warnings_count += 1,
        }
    }

    let (lesson_count, empty_lesson_count, weak_secs, placeholder_count, needs_review_count) =
        if let Some(bus) = bus {
            let analysis = bus.precog.ensure_store_analysis(store);
            let mut weak_secs: Vec<String> = Vec::new();
            for (sid, m) in &analysis.section_quality_means {
                if *m > 0.0 && *m < 0.70 {
                    weak_secs.push(format!("{sid}({:.0}%)", m * 100.0));
                }
            }
            (
                analysis.total_lesson_count,
                analysis.empty_lesson_ids.len(),
                weak_secs,
                analysis.placeholder_count,
                analysis.needs_review_count,
            )
        } else {
            // Standalone path: parallelize per-section quality mean computation across CPU cores.
            let role_map = build_vocab_role_map(&store.bundle.vocab);
            let sections = store.bundle.sections.as_slice();
            let sec_count = sections.len();
            let per_sec: Vec<(f32, usize, usize)> = if sec_count >= 2 {
                let workers = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(2)
                    .clamp(2, 8)
                    .min(sec_count);
                let next_idx = std::sync::atomic::AtomicUsize::new(0);
                let next_idx_ref = &next_idx;
                let role_map_ref = &role_map;
                std::thread::scope(|scope| {
                    let mut handles = Vec::with_capacity(workers - 1);
                    for _ in 0..(workers - 1) {
                        handles.push(scope.spawn(move || {
                            let mut local = Vec::new();
                            loop {
                                let i = next_idx_ref
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                if i >= sec_count {
                                    break;
                                }
                                let s = &sections[i];
                                let m = compute_section_quality_mean_with_roles(s, role_map_ref);
                                let mut lc = 0usize;
                                let mut ec = 0usize;
                                for u in &s.units {
                                    lc += u.lessons.len();
                                    for l in &u.lessons {
                                        if l.is_empty() {
                                            ec += 1;
                                        }
                                    }
                                }
                                local.push((i, (m, lc, ec)));
                            }
                            local
                        }));
                    }
                    let mut slots: Vec<Option<(f32, usize, usize)>> = vec![None; sec_count];
                    loop {
                        let i = next_idx_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= sec_count {
                            break;
                        }
                        let s = &sections[i];
                        let m = compute_section_quality_mean_with_roles(s, role_map_ref);
                        let mut lc = 0usize;
                        let mut ec = 0usize;
                        for u in &s.units {
                            lc += u.lessons.len();
                            for l in &u.lessons {
                                if l.is_empty() {
                                    ec += 1;
                                }
                            }
                        }
                        slots[i] = Some((m, lc, ec));
                    }
                    for h in handles {
                        for (i, v) in h.join().expect("save pipeline worker panicked") {
                            slots[i] = Some(v);
                        }
                    }
                    slots.into_iter().map(|s| s.unwrap()).collect()
                })
            } else {
                sections
                    .iter()
                    .map(|s| {
                        let m = compute_section_quality_mean_with_roles(s, &role_map);
                        let mut lc = 0usize;
                        let mut ec = 0usize;
                        for u in &s.units {
                            lc += u.lessons.len();
                            for l in &u.lessons {
                                if l.is_empty() {
                                    ec += 1;
                                }
                            }
                        }
                        (m, lc, ec)
                    })
                    .collect()
            };

            let mut lesson_count = 0usize;
            let mut empty_lesson_count = 0usize;
            let mut weak_secs: Vec<String> = Vec::new();
            for (s, (m, lc, ec)) in sections.iter().zip(per_sec) {
                if m > 0.0 && m < 0.70 {
                    weak_secs.push(format!("{}({:.0}%)", s.id, m * 100.0));
                }
                lesson_count += lc;
                empty_lesson_count += ec;
            }
            let (placeholder_count, needs_review_count) =
                count_bundle_hygiene_signals(&store.bundle);
            (
                lesson_count,
                empty_lesson_count,
                weak_secs,
                placeholder_count,
                needs_review_count,
            )
        };

    let post_hint = build_post_save_hint_from_counts(
        warnings_count,
        empty_lesson_count,
        weak_secs,
        placeholder_count,
        needs_review_count,
    );
    let quality_hint = post_hint.message;

    let auto_changes = autopilot_summary
        .as_ref()
        .map(AutopilotSummary::total_changes)
        .unwrap_or(0);
    if auto_changes > 0 {
        isolated_notes.push(autopilot_summary.as_ref().unwrap().human_summary());
    }
    let save_brief = if include_save_brief {
        Some(build_save_brief_from_counts(
            store.bundle.sections.len(),
            lesson_count,
            store.bundle.vocab.len(),
            store.bundle.grammar_points.len(),
            auto_changes,
            errors_count,
            warnings_count,
            empty_lesson_count,
            placeholder_count,
        ))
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
