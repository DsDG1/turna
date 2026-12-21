//! Idempotent section merge planning, validation & application for Workshop / Course Plan / Anki imports.
//!
//! Mirrors the retired Python editor & `import_strategy.py`.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::Value;

use crate::model::{
    CourseBundle, ExpressionEntry, GrammarPoint, Lesson, Section, SectionShell, Unit, VocabEntry,
};
use crate::pedagogy::is_valid_cefr_level;
use crate::store::CourseStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStrategy {
    /// Always append as a brand-new section, rewriting colliding section/unit/lesson IDs
    /// using deterministic `-2`, `-3`, ... suffixes and refreshing inner structural IDs.
    AppendAsNew,
    /// Skip the entire incoming section if a section with the same ID already exists.
    SkipExisting,
    /// Merge into target section (matching ID): add new units/lessons, skip existing IDs.
    MergeSkipExisting,
    /// Merge into target section (matching ID): add new units/lessons, overwrite matching IDs.
    MergeOverwriteExisting,
    /// Replace the entire colliding section wholesale.
    ForceReplace,
}

fn collect_other_unit_lesson_ids(
    bundle: &CourseBundle,
    exclude_section_id: &str,
) -> HashSet<String> {
    let mut ids = HashSet::new();
    for s in &bundle.sections {
        if s.id == exclude_section_id {
            continue;
        }
        for u in &s.units {
            ids.insert(u.id.clone());
            for l in &u.lessons {
                ids.insert(l.id.clone());
            }
        }
    }
    ids
}

fn rewrite_colliding_lesson_ids(lessons: &mut [Lesson], used_lesson_ids: &mut HashSet<String>) {
    for l in lessons {
        if l.id.trim().is_empty() || used_lesson_ids.contains(&l.id) {
            let orig_name = l.name.clone();
            let new_lid = unique_suffixed_id(&l.id, used_lesson_ids, "l");
            let mut refreshed = l.clone_with_fresh_ids(Some(orig_name));
            refreshed.id = new_lid;
            refreshed.prerequisite_lesson_ids.clear();
            *l = refreshed;
        }
        used_lesson_ids.insert(l.id.clone());
    }
}

fn rewrite_colliding_unit_and_lesson_ids(units: &mut [Unit], used_ids: &mut HashSet<String>) {
    for u in units {
        if u.id.trim().is_empty() || used_ids.contains(&u.id) {
            u.id = unique_suffixed_id(&u.id, used_ids, "u");
            u.prerequisite_unit_ids = Some(Vec::new());
        }
        used_ids.insert(u.id.clone());
        rewrite_colliding_lesson_ids(&mut u.lessons, used_ids);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeItemAction {
    Add,
    Replace,
    Skip,
}

#[derive(Debug, Clone)]
pub struct UnitMergePlan {
    pub unit_id: String,
    pub unit_name: String,
    pub action: MergeItemAction,
    pub existing: Option<Unit>,
    pub incoming: Unit,
    pub lesson_plans: Vec<LessonMergePlan>,
}

#[derive(Debug, Clone)]
pub struct LessonMergePlan {
    pub lesson_id: String,
    pub lesson_name: String,
    pub action: MergeItemAction,
    pub existing: Option<Lesson>,
    pub incoming: Lesson,
}

#[derive(Debug, Clone)]
pub struct SectionMergePlan {
    pub target_section_id: Option<String>,
    pub incoming_section: Section,
    pub unit_plans: Vec<UnitMergePlan>,
    pub words_to_add: usize,
    pub expressions_to_add: usize,
    pub grammar_to_add: usize,
}

#[derive(Debug, Clone, Default)]
pub struct MergePreviewSummary {
    pub target_section_id: String,
    pub will_create_section: bool,
    pub units_added: usize,
    pub units_replaced: usize,
    pub units_skipped: usize,
    pub lessons_added: usize,
    pub lessons_replaced: usize,
    pub lessons_skipped: usize,
    pub words_merged: usize,
    pub expressions_merged: usize,
    pub grammar_merged: usize,
}

/// Deterministic unique ID generator (`base` -> `base-2`, `base-3`, ...).
pub fn unique_suffixed_id(base: &str, existing: &HashSet<String>, fallback_prefix: &str) -> String {
    let trimmed = base.trim();
    let root = if trimmed.is_empty() {
        CourseBundle::next_short_id(fallback_prefix)
    } else {
        trimmed.to_string()
    };
    if !existing.contains(&root) {
        return root;
    }
    for n in 2..=9999 {
        let cand = format!("{root}-{n}");
        if !existing.contains(&cand) {
            return cand;
        }
    }
    CourseBundle::next_short_id(fallback_prefix)
}

/// Extract optional section-embedded resources (`words`, `expressions`, `grammarPoints`) from `section.extra`.
pub fn extract_section_resources(
    section: &Section,
) -> (Vec<VocabEntry>, Vec<ExpressionEntry>, Vec<GrammarPoint>) {
    let words = section
        .extra
        .get("words")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| VocabEntry::deserialize(v).ok())
                .filter(|w| !w.id.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    let expressions = section
        .extra
        .get("expressions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| ExpressionEntry::deserialize(v).ok())
                .filter(|e| !e.id.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    let grammar_points = section
        .extra
        .get("grammarPoints")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| GrammarPoint::deserialize(v).ok())
                .filter(|g| !g.id.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    (words, expressions, grammar_points)
}

/// Merge section-embedded resources (`words`, `expressions`, `grammarPoints`) into `bundle`
/// (idempotent by ID: adds missing entries and removes those transient keys from `section.extra`
/// so they live cleanly in the canonical resource files).
pub fn merge_section_resources_into_bundle(
    bundle: &mut CourseBundle,
    section: &mut Section,
) -> (usize, usize, usize) {
    let (words, expressions, grammar_points) = extract_section_resources(section);

    let mut existing_w: HashSet<String> = bundle.vocab.iter().map(|w| w.id.clone()).collect();
    let mut added_w = 0usize;
    for w in words {
        if existing_w.insert(w.id.clone()) {
            bundle.vocab.push(w);
            added_w += 1;
        }
    }

    let mut existing_e: HashSet<String> = bundle.expressions.iter().map(|e| e.id.clone()).collect();
    let mut added_e = 0usize;
    for e in expressions {
        if existing_e.insert(e.id.clone()) {
            bundle.expressions.push(e);
            added_e += 1;
        }
    }

    let mut existing_g: HashSet<String> =
        bundle.grammar_points.iter().map(|g| g.id.clone()).collect();
    let mut added_g = 0usize;
    for g in grammar_points {
        if existing_g.insert(g.id.clone()) {
            bundle.grammar_points.push(g);
            added_g += 1;
        }
    }

    // Strip transient draft resource arrays from section body once persisted into resource pools.
    section.extra.remove("words");
    section.extra.remove("expressions");
    section.extra.remove("grammarPoints");

    (added_w, added_e, added_g)
}

/// Pre-merge structural validation of an incoming `Section` against `bundle`.
/// Mirrors `CourseSectionMergeService.validate_section_json`.
pub fn validate_section_for_merge(
    bundle: &CourseBundle,
    incoming: &Section,
    check_existing_ids: bool,
) -> Vec<String> {
    let mut errs = Vec::new();
    if incoming.id.trim().is_empty() {
        errs.push("section id 不能为空".to_string());
    }
    if incoming.name.trim().is_empty() {
        errs.push("section name 不能为空".to_string());
    }
    if incoming.units.is_empty() {
        errs.push("section 必须包含非空的 units 数组".to_string());
    }
    if incoming.units.len() > 60 {
        errs.push(format!(
            "section 包含 {} 个单元，超过上限 60",
            incoming.units.len()
        ));
    }
    if check_existing_ids
        && (bundle.sections.iter().any(|s| s.id == incoming.id)
            || bundle.index.sections.iter().any(|s| s.id == incoming.id))
    {
        errs.push(format!("section id「{}」已存在", incoming.id));
    }

    let mut local_units: HashSet<&str> = HashSet::new();
    let mut local_lessons: HashSet<&str> = HashSet::new();
    let other_ids: HashSet<&str> = if check_existing_ids {
        let mut ids = HashSet::new();
        for s in &bundle.sections {
            if s.id == incoming.id {
                continue;
            }
            for u in &s.units {
                ids.insert(u.id.as_str());
                for l in &u.lessons {
                    ids.insert(l.id.as_str());
                }
            }
        }
        ids
    } else {
        HashSet::new()
    };
    for u in &incoming.units {
        if u.id.trim().is_empty() {
            errs.push("存在空 unit id".to_string());
        } else {
            if !local_units.insert(u.id.as_str()) {
                errs.push(format!("section 内重复 unit id「{}」", u.id));
            }
            if check_existing_ids && other_ids.contains(u.id.as_str()) {
                errs.push(format!("unit id「{}」与其他章节冲突", u.id));
            }
        }
        if u.lessons.len() > 40 {
            errs.push(format!(
                "unit「{}」包含 {} 节课，超过上限 40",
                u.id,
                u.lessons.len()
            ));
        }
        for l in &u.lessons {
            if l.id.trim().is_empty() {
                errs.push(format!("unit「{}」中存在空 lesson id", u.id));
            } else {
                if !local_lessons.insert(l.id.as_str()) {
                    errs.push(format!("section 内重复 lesson id「{}」", l.id));
                }
                if check_existing_ids && other_ids.contains(l.id.as_str()) {
                    errs.push(format!("lesson id「{}」与其他章节冲突", l.id));
                }
            }
        }
    }

    // Validate ONLY the incoming section + its newly added embedded resources via
    // `NativeCourseValidator.validate_single_section` without cloning `bundle` or
    // re-validating untouched sections.
    if errs.is_empty() {
        let (inc_words, inc_exprs, inc_gps) = extract_section_resources(incoming);

        let mut existing_vocab_ids: HashSet<&str> =
            bundle.vocab.iter().map(|w| w.id.as_str()).collect();
        let mut existing_expr_ids: HashSet<&str> =
            bundle.expressions.iter().map(|e| e.id.as_str()).collect();
        let mut existing_grammar_ids: HashSet<&str> = bundle
            .grammar_points
            .iter()
            .map(|g| g.id.as_str())
            .collect();

        let new_words: Vec<&VocabEntry> = inc_words
            .iter()
            .filter(|w| existing_vocab_ids.insert(w.id.as_str()))
            .collect();
        let new_exprs: Vec<&ExpressionEntry> = inc_exprs
            .iter()
            .filter(|e| existing_expr_ids.insert(e.id.as_str()))
            .collect();
        let new_gps: Vec<&GrammarPoint> = inc_gps
            .iter()
            .filter(|g| existing_grammar_ids.insert(g.id.as_str()))
            .collect();

        let vocab_ids = existing_vocab_ids;
        let expr_ids = existing_expr_ids;
        let grammar_ids = existing_grammar_ids;

        // Validate newly added embedded resources (level, learningGoal, introducedInLessonId, exampleExpressionIds).
        let needs_lesson_ids = new_words
            .iter()
            .any(|w| w.extra.contains_key("introducedInLessonId"))
            || new_exprs
                .iter()
                .any(|e| e.extra.contains_key("introducedInLessonId"));
        let all_lesson_ids: HashSet<&str> = if needs_lesson_ids {
            bundle
                .sections
                .iter()
                .filter(|s| s.id != incoming.id)
                .flat_map(|s| s.units.iter())
                .flat_map(|u| u.lessons.iter())
                .map(|l| l.id.as_str())
                .chain(
                    incoming
                        .units
                        .iter()
                        .flat_map(|u| u.lessons.iter())
                        .map(|l| l.id.as_str()),
                )
                .collect()
        } else {
            HashSet::new()
        };

        for (kind, id, level, extra) in new_words
            .iter()
            .map(|w| ("word", w.id.as_str(), w.level.as_deref(), &w.extra))
            .chain(
                new_exprs
                    .iter()
                    .map(|e| ("expression", e.id.as_str(), e.level.as_deref(), &e.extra)),
            )
        {
            let file = if kind == "word" {
                "vocab.json"
            } else {
                "expressions.json"
            };
            if let Some(lv) = level {
                if lv.trim() != lv || !is_valid_cefr_level(lv) {
                    errs.push(format!("[{file}] {kind} {id} has unknown level {lv:?}"));
                }
            }
            if let Some(goal_val) = extra.get("learningGoal") {
                match goal_val.as_str() {
                    Some("recognition") | Some("production") => {}
                    _ => errs.push(format!(
                        "[{file}] {kind} {id} learningGoal must be recognition or production"
                    )),
                }
            }
            if let Some(intro_val) = extra.get("introducedInLessonId") {
                if !intro_val.is_null() {
                    match intro_val.as_str() {
                        Some(intro_lid)
                            if !intro_lid.is_empty() && all_lesson_ids.contains(intro_lid) => {}
                        Some(intro_lid) => errs.push(format!(
                            "[{file}] {kind} {id} has unknown introducedInLessonId {intro_lid}"
                        )),
                        None => errs.push(format!(
                            "[{file}] {kind} {id} introducedInLessonId must be a string"
                        )),
                    }
                }
            }
        }

        for g in &new_gps {
            for eid in &g.example_expression_ids {
                if !eid.is_empty() && !expr_ids.contains(eid.as_str()) {
                    errs.push(format!(
                        "[grammar_points.json] Grammar point {} references missing expressionId {eid}",
                        g.id
                    ));
                }
            }
        }

        let existing_section_ids: HashSet<&str> = bundle
            .sections
            .iter()
            .map(|s| s.id.as_str())
            .chain(bundle.index.sections.iter().map(|s| s.id.as_str()))
            .collect();

        let problems = crate::native_validator::NativeCourseValidator.validate_single_section(
            incoming,
            &vocab_ids,
            &expr_ids,
            &grammar_ids,
            &existing_section_ids,
        );
        for p in problems
            .into_iter()
            .filter(|p| p.level == crate::validator::ProblemLevel::Error)
        {
            errs.push(format!("[{}] {}", p.path, p.message));
        }
    }
    errs
}

/// Build an interactive `SectionMergePlan` with both `existing` and `incoming` snapshots.
pub fn build_section_merge_plan(
    bundle: &CourseBundle,
    incoming: &Section,
    strategy: ImportStrategy,
) -> SectionMergePlan {
    let (words, exprs, gps) = extract_section_resources(incoming);
    let ex_w: HashSet<&str> = bundle.vocab.iter().map(|v| v.id.as_str()).collect();
    let ex_e: HashSet<&str> = bundle.expressions.iter().map(|e| e.id.as_str()).collect();
    let ex_g: HashSet<&str> = bundle
        .grammar_points
        .iter()
        .map(|g| g.id.as_str())
        .collect();
    let words_to_add = words
        .iter()
        .filter(|w| !ex_w.contains(w.id.as_str()))
        .count();
    let expressions_to_add = exprs
        .iter()
        .filter(|e| !ex_e.contains(e.id.as_str()))
        .count();
    let grammar_to_add = gps.iter().filter(|g| !ex_g.contains(g.id.as_str())).count();

    let existing_sec = bundle.sections.iter().find(|s| s.id == incoming.id);
    let ex_units_by_id: HashMap<&str, usize> = existing_sec
        .map(|s| {
            s.units
                .iter()
                .enumerate()
                .map(|(i, u)| (u.id.as_str(), i))
                .collect()
        })
        .unwrap_or_default();

    if let (ImportStrategy::SkipExisting, Some(ex_sec)) = (strategy, existing_sec) {
        let unit_plans = incoming
            .units
            .iter()
            .map(|inc_u| {
                let ex_u = ex_units_by_id
                    .get(inc_u.id.as_str())
                    .map(|&idx| &ex_sec.units[idx]);
                let ex_lessons_by_id: HashMap<&str, usize> = ex_u
                    .map(|u| {
                        u.lessons
                            .iter()
                            .enumerate()
                            .map(|(i, l)| (l.id.as_str(), i))
                            .collect()
                    })
                    .unwrap_or_default();
                let lesson_plans = inc_u
                    .lessons
                    .iter()
                    .map(|l| LessonMergePlan {
                        lesson_id: l.id.clone(),
                        lesson_name: l.name.clone(),
                        action: MergeItemAction::Skip,
                        existing: ex_u.and_then(|u| {
                            ex_lessons_by_id
                                .get(l.id.as_str())
                                .map(|&li| u.lessons[li].clone())
                        }),
                        incoming: l.clone(),
                    })
                    .collect();
                UnitMergePlan {
                    unit_id: inc_u.id.clone(),
                    unit_name: inc_u.name.clone(),
                    action: MergeItemAction::Skip,
                    existing: ex_u.cloned(),
                    incoming: inc_u.clone(),
                    lesson_plans,
                }
            })
            .collect();
        return SectionMergePlan {
            target_section_id: Some(ex_sec.id.clone()),
            incoming_section: incoming.clone(),
            unit_plans,
            words_to_add: 0,
            expressions_to_add: 0,
            grammar_to_add: 0,
        };
    }

    let target_section_id = if strategy == ImportStrategy::AppendAsNew {
        None
    } else {
        existing_sec.map(|s| s.id.clone())
    };

    let mut unit_plans = Vec::with_capacity(incoming.units.len());
    for inc_u in &incoming.units {
        let matched_ex_u = existing_sec
            .filter(|_| strategy != ImportStrategy::AppendAsNew)
            .and_then(|s| ex_units_by_id.get(inc_u.id.as_str()).map(|&i| &s.units[i]));
        if let Some(ex_u) = matched_ex_u {
            let ex_lessons: HashMap<&str, usize> = ex_u
                .lessons
                .iter()
                .enumerate()
                .map(|(i, l)| (l.id.as_str(), i))
                .collect();
            let mut lesson_plans = Vec::with_capacity(inc_u.lessons.len());
            for inc_l in &inc_u.lessons {
                if let Some(&ex_li) = ex_lessons.get(inc_l.id.as_str()) {
                    let act = match strategy {
                        ImportStrategy::MergeOverwriteExisting | ImportStrategy::ForceReplace => {
                            MergeItemAction::Replace
                        }
                        _ => MergeItemAction::Skip,
                    };
                    lesson_plans.push(LessonMergePlan {
                        lesson_id: inc_l.id.clone(),
                        lesson_name: inc_l.name.clone(),
                        action: act,
                        existing: Some(ex_u.lessons[ex_li].clone()),
                        incoming: inc_l.clone(),
                    });
                } else {
                    lesson_plans.push(LessonMergePlan {
                        lesson_id: inc_l.id.clone(),
                        lesson_name: inc_l.name.clone(),
                        action: MergeItemAction::Add,
                        existing: None,
                        incoming: inc_l.clone(),
                    });
                }
            }
            let u_act = match strategy {
                ImportStrategy::MergeOverwriteExisting | ImportStrategy::ForceReplace => {
                    MergeItemAction::Replace
                }
                _ => MergeItemAction::Skip,
            };
            unit_plans.push(UnitMergePlan {
                unit_id: inc_u.id.clone(),
                unit_name: inc_u.name.clone(),
                action: u_act,
                existing: Some(ex_u.clone()),
                incoming: inc_u.clone(),
                lesson_plans,
            });
        } else {
            let lesson_plans = inc_u
                .lessons
                .iter()
                .map(|l| LessonMergePlan {
                    lesson_id: l.id.clone(),
                    lesson_name: l.name.clone(),
                    action: MergeItemAction::Add,
                    existing: None,
                    incoming: l.clone(),
                })
                .collect();
            unit_plans.push(UnitMergePlan {
                unit_id: inc_u.id.clone(),
                unit_name: inc_u.name.clone(),
                action: MergeItemAction::Add,
                existing: None,
                incoming: inc_u.clone(),
                lesson_plans,
            });
        }
    }

    SectionMergePlan {
        target_section_id,
        incoming_section: incoming.clone(),
        unit_plans,
        words_to_add,
        expressions_to_add,
        grammar_to_add,
    }
}

fn count_new_embedded_ids(section: &Section, key: &str, existing: &HashSet<&str>) -> usize {
    section
        .extra
        .get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.get("id").and_then(Value::as_str))
                .filter(|id| !id.trim().is_empty() && !existing.contains(*id))
                .count()
        })
        .unwrap_or(0)
}

/// Preview what importing `incoming` into `bundle` under `strategy` will do without mutating `bundle`.
/// Computes counts directly by reference without constructing a full `SectionMergePlan`.
pub fn preview_section_merge(
    bundle: &CourseBundle,
    incoming: &Section,
    strategy: ImportStrategy,
) -> MergePreviewSummary {
    let existing_sec = bundle.sections.iter().find(|s| s.id == incoming.id);

    if strategy == ImportStrategy::SkipExisting {
        if let Some(ex_sec) = existing_sec {
            let lessons_skipped: usize = incoming.units.iter().map(|u| u.lessons.len()).sum();
            return MergePreviewSummary {
                target_section_id: ex_sec.id.clone(),
                will_create_section: false,
                units_skipped: incoming.units.len(),
                lessons_skipped,
                ..Default::default()
            };
        }
    }

    let words_merged = if incoming.extra.contains_key("words") {
        let ex_w: HashSet<&str> = bundle.vocab.iter().map(|v| v.id.as_str()).collect();
        count_new_embedded_ids(incoming, "words", &ex_w)
    } else {
        0
    };
    let expressions_merged = if incoming.extra.contains_key("expressions") {
        let ex_e: HashSet<&str> = bundle.expressions.iter().map(|e| e.id.as_str()).collect();
        count_new_embedded_ids(incoming, "expressions", &ex_e)
    } else {
        0
    };
    let grammar_merged = if incoming.extra.contains_key("grammarPoints") {
        let ex_g: HashSet<&str> = bundle
            .grammar_points
            .iter()
            .map(|g| g.id.as_str())
            .collect();
        count_new_embedded_ids(incoming, "grammarPoints", &ex_g)
    } else {
        0
    };

    let target_sec = if strategy == ImportStrategy::AppendAsNew {
        None
    } else {
        existing_sec
    };

    let mut summary = MergePreviewSummary {
        target_section_id: target_sec
            .map(|s| s.id.clone())
            .unwrap_or_else(|| incoming.id.clone()),
        will_create_section: target_sec.is_none(),
        words_merged,
        expressions_merged,
        grammar_merged,
        ..Default::default()
    };

    let overwrite = matches!(
        strategy,
        ImportStrategy::MergeOverwriteExisting | ImportStrategy::ForceReplace
    );

    if let Some(ex_sec) = target_sec {
        let ex_units: HashMap<&str, &Unit> =
            ex_sec.units.iter().map(|u| (u.id.as_str(), u)).collect();
        for inc_u in &incoming.units {
            if let Some(&ex_u) = ex_units.get(inc_u.id.as_str()) {
                if overwrite {
                    summary.units_replaced += 1;
                } else {
                    summary.units_skipped += 1;
                }
                let ex_lessons: HashSet<&str> =
                    ex_u.lessons.iter().map(|l| l.id.as_str()).collect();
                for inc_l in &inc_u.lessons {
                    if ex_lessons.contains(inc_l.id.as_str()) {
                        if overwrite {
                            summary.lessons_replaced += 1;
                        } else {
                            summary.lessons_skipped += 1;
                        }
                    } else {
                        summary.lessons_added += 1;
                    }
                }
            } else {
                summary.units_added += 1;
                summary.lessons_added += inc_u.lessons.len();
            }
        }
    } else {
        summary.units_added = incoming.units.len();
        summary.lessons_added = incoming.units.iter().map(|u| u.lessons.len()).sum();
    }

    summary
}

/// Apply an idempotent section import onto `store` (recorded as a single Undo step if changed).
/// Also merges any embedded `words`/`expressions`/`grammarPoints` into the course resource pools.
/// Returns `(applied_section_id, summary)`.
pub fn apply_section_merge(
    store: &mut CourseStore,
    incoming: Section,
    strategy: ImportStrategy,
) -> (String, MergePreviewSummary) {
    let before = store.bundle.clone();
    let res = apply_section_merge_inner(store, incoming, strategy);
    store.push_undo_if_changed(before);
    res
}

fn apply_section_merge_inner(
    store: &mut CourseStore,
    mut incoming: Section,
    strategy: ImportStrategy,
) -> (String, MergePreviewSummary) {
    let mut summary = preview_section_merge(&store.bundle, &incoming, strategy);

    let existing_sec_ids: HashSet<String> = store
        .bundle
        .sections
        .iter()
        .map(|s| s.id.clone())
        .chain(store.bundle.index.sections.iter().map(|s| s.id.clone()))
        .collect();

    if strategy == ImportStrategy::SkipExisting && existing_sec_ids.contains(&incoming.id) {
        return (incoming.id, summary);
    }

    let (mw, me, mg) = merge_section_resources_into_bundle(&mut store.bundle, &mut incoming);
    summary.words_merged = mw;
    summary.expressions_merged = me;
    summary.grammar_merged = mg;

    if strategy == ImportStrategy::AppendAsNew || !existing_sec_ids.contains(&incoming.id) {
        let colliding = incoming.id.trim().is_empty() || existing_sec_ids.contains(&incoming.id);
        if colliding {
            incoming.id = unique_suffixed_id(&incoming.id, &existing_sec_ids, "sec");
            incoming.prerequisite_section_ids = Some(Vec::new());
        }
        let mut used_ids = collect_other_unit_lesson_ids(&store.bundle, "");
        rewrite_colliding_unit_and_lesson_ids(&mut incoming.units, &mut used_ids);

        let sid = incoming.id.clone();
        summary.target_section_id = sid.clone();
        store.bundle.index.sections.push(SectionShell {
            id: sid.clone(),
            name: incoming.name.clone(),
            description: incoming.description.clone(),
            level: incoming.level.clone(),
            prerequisite_section_ids: incoming.prerequisite_section_ids.clone(),
            file: format!("sections/{sid}.json"),
            extra: Default::default(),
        });
        store.bundle.sections.push(incoming);
        return (sid, summary);
    }

    let sid = incoming.id.clone();
    // Collect IDs used in OTHER sections to prevent cross-section ID collisions.
    let mut other_ids = collect_other_unit_lesson_ids(&store.bundle, &sid);

    if strategy == ImportStrategy::ForceReplace {
        rewrite_colliding_unit_and_lesson_ids(&mut incoming.units, &mut other_ids);
        if let Some(pos) = store.bundle.sections.iter().position(|s| s.id == sid) {
            store.bundle.sections[pos] = incoming;
        }
        crate::io::project_section_shells(&mut store.bundle.index, &store.bundle.sections);
        return (sid, summary);
    }

    // Merge into existing section, updating section & unit metadata when overwriting.
    if let Some(target) = store.bundle.sections.iter_mut().find(|s| s.id == sid) {
        if strategy == ImportStrategy::MergeOverwriteExisting {
            if !incoming.name.trim().is_empty() {
                target.name = incoming.name;
            }
            if !incoming.description.trim().is_empty() {
                target.description = incoming.description;
            }
            if incoming.level.is_some() {
                target.level = incoming.level;
            }
            if incoming.prerequisite_section_ids.is_some() {
                target.prerequisite_section_ids = incoming.prerequisite_section_ids;
            }
        }
        let mut unit_idx_by_id: HashMap<String, usize> = target
            .units
            .iter()
            .enumerate()
            .map(|(i, u)| (u.id.clone(), i))
            .collect();
        for mut inc_u in incoming.units {
            if let Some(&u_pos) = unit_idx_by_id.get(&inc_u.id) {
                let ex_u = &mut target.units[u_pos];
                if strategy == ImportStrategy::MergeOverwriteExisting {
                    if !inc_u.name.trim().is_empty() {
                        ex_u.name = inc_u.name;
                    }
                    if !inc_u.description.trim().is_empty() {
                        ex_u.description = inc_u.description;
                    }
                }
                let mut lesson_idx_by_id: HashMap<String, usize> = ex_u
                    .lessons
                    .iter()
                    .enumerate()
                    .map(|(i, l)| (l.id.clone(), i))
                    .collect();
                for mut inc_l in inc_u.lessons {
                    if let Some(&pos) = lesson_idx_by_id.get(&inc_l.id) {
                        if strategy == ImportStrategy::MergeOverwriteExisting {
                            ex_u.lessons[pos] = inc_l;
                        }
                    } else {
                        if other_ids.contains(&inc_l.id) {
                            let new_lid = unique_suffixed_id(&inc_l.id, &other_ids, "l");
                            let name = inc_l.name.clone();
                            inc_l = inc_l.clone_with_fresh_ids(Some(name));
                            inc_l.id = new_lid;
                        }
                        other_ids.insert(inc_l.id.clone());
                        lesson_idx_by_id.insert(inc_l.id.clone(), ex_u.lessons.len());
                        ex_u.lessons.push(inc_l);
                    }
                }
            } else {
                if other_ids.contains(&inc_u.id) {
                    inc_u.id = unique_suffixed_id(&inc_u.id, &other_ids, "u");
                }
                other_ids.insert(inc_u.id.clone());
                for l in &mut inc_u.lessons {
                    if other_ids.contains(&l.id) {
                        let new_lid = unique_suffixed_id(&l.id, &other_ids, "l");
                        let name = l.name.clone();
                        *l = l.clone_with_fresh_ids(Some(name));
                        l.id = new_lid;
                    }
                    other_ids.insert(l.id.clone());
                }
                unit_idx_by_id.insert(inc_u.id.clone(), target.units.len());
                target.units.push(inc_u);
            }
        }
    }
    crate::io::project_section_shells(&mut store.bundle.index, &store.bundle.sections);

    (sid, summary)
}

/// Import incoming lessons into a specific existing `(target_section_id, target_unit_id)`
/// (mirrors `ImportTargetDialog` `into_unit` target).
pub fn apply_lessons_into_unit(
    store: &mut CourseStore,
    target_section_id: &str,
    target_unit_id: &str,
    mut incoming: Section,
    overwrite: bool,
) -> (usize, usize) {
    let before = store.bundle.clone();
    let _ = merge_section_resources_into_bundle(&mut store.bundle, &mut incoming);

    let mut used_lesson_ids: HashSet<String> = HashSet::new();
    for s in &store.bundle.sections {
        for u in &s.units {
            if s.id == target_section_id && u.id == target_unit_id {
                continue;
            }
            for l in &u.lessons {
                used_lesson_ids.insert(l.id.clone());
            }
        }
    }

    let mut added = 0usize;
    let mut replaced = 0usize;
    if let Some(unit) = store
        .bundle
        .sections
        .iter_mut()
        .find(|s| s.id == target_section_id)
        .and_then(|s| s.units.iter_mut().find(|u| u.id == target_unit_id))
    {
        let mut lesson_idx_by_id: HashMap<String, usize> = unit
            .lessons
            .iter()
            .enumerate()
            .map(|(i, l)| (l.id.clone(), i))
            .collect();
        for inc_u in incoming.units {
            for mut l in inc_u.lessons {
                if let Some(&pos) = lesson_idx_by_id.get(&l.id) {
                    if overwrite {
                        unit.lessons[pos] = l;
                        replaced += 1;
                    }
                } else {
                    if used_lesson_ids.contains(&l.id) {
                        let new_id = unique_suffixed_id(&l.id, &used_lesson_ids, "l");
                        let name = l.name.clone();
                        l = l.clone_with_fresh_ids(Some(name));
                        l.id = new_id;
                    }
                    used_lesson_ids.insert(l.id.clone());
                    lesson_idx_by_id.insert(l.id.clone(), unit.lessons.len());
                    unit.lessons.push(l);
                    added += 1;
                }
            }
        }
    }
    store.push_undo_if_changed(before);
    (added, replaced)
}

/// Import incoming units into a specific existing `target_section_id`
/// (mirrors `ImportTargetDialog` `into_section` target).
pub fn apply_units_into_section(
    store: &mut CourseStore,
    target_section_id: &str,
    mut incoming: Section,
    overwrite: bool,
) -> (usize, usize) {
    let before = store.bundle.clone();
    let _ = merge_section_resources_into_bundle(&mut store.bundle, &mut incoming);

    let mut used_unit_ids: HashSet<String> = HashSet::new();
    let mut used_lesson_ids: HashSet<String> = HashSet::new();
    for s in &store.bundle.sections {
        for u in &s.units {
            used_unit_ids.insert(u.id.clone());
            for l in &u.lessons {
                used_lesson_ids.insert(l.id.clone());
            }
        }
    }

    let mut added_units = 0usize;
    let mut replaced_units = 0usize;
    if let Some(sec) = store
        .bundle
        .sections
        .iter_mut()
        .find(|s| s.id == target_section_id)
    {
        let mut unit_idx_by_id: HashMap<String, usize> = sec
            .units
            .iter()
            .enumerate()
            .map(|(i, u)| (u.id.clone(), i))
            .collect();
        for mut inc_u in incoming.units {
            if let Some(&pos) = unit_idx_by_id.get(&inc_u.id) {
                if overwrite {
                    for ex_l in &sec.units[pos].lessons {
                        used_lesson_ids.remove(&ex_l.id);
                    }
                    rewrite_colliding_lesson_ids(&mut inc_u.lessons, &mut used_lesson_ids);
                    sec.units[pos] = inc_u;
                    replaced_units += 1;
                }
                continue;
            }
            if used_unit_ids.contains(&inc_u.id) {
                inc_u.id = unique_suffixed_id(&inc_u.id, &used_unit_ids, "u");
            }
            used_unit_ids.insert(inc_u.id.clone());
            rewrite_colliding_lesson_ids(&mut inc_u.lessons, &mut used_lesson_ids);
            unit_idx_by_id.insert(inc_u.id.clone(), sec.units.len());
            sec.units.push(inc_u);
            added_units += 1;
        }
    }
    crate::io::project_section_shells(&mut store.bundle.index, &store.bundle.sections);
    store.push_undo_if_changed(before);
    (added_units, replaced_units)
}

/// Bulk multi-section import plan item (mirrors `import_strategy.py:plan_bulk_import`).
#[derive(Debug, Clone)]
pub struct BulkImportItem {
    pub incoming_id: String,
    pub incoming_name: String,
    pub strategy: ImportStrategy,
    pub preview: MergePreviewSummary,
    pub validation_errors: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct BulkImportPlan {
    pub items: Vec<BulkImportItem>,
}

impl BulkImportPlan {
    pub fn total_errors(&self) -> usize {
        self.items.iter().map(|i| i.validation_errors.len()).sum()
    }
}

pub fn plan_bulk_import(
    bundle: &CourseBundle,
    sections: &[Section],
    strategy: ImportStrategy,
) -> BulkImportPlan {
    let mut sim_store = CourseStore::new();
    sim_store.bundle = bundle.clone();
    let mut items = Vec::with_capacity(sections.len());
    for sec in sections {
        let validation_errors = validate_section_for_merge(&sim_store.bundle, sec, false);
        let (_applied_id, preview) =
            apply_section_merge_inner(&mut sim_store, sec.clone(), strategy);
        items.push(BulkImportItem {
            incoming_id: sec.id.clone(),
            incoming_name: sec.name.clone(),
            strategy,
            preview,
            validation_errors,
        });
    }
    BulkImportPlan { items }
}

/// Atomically import multiple sections in a single Undo step (mirrors `CompositeImportCommand`).
pub fn apply_bulk_import(
    store: &mut CourseStore,
    sections: Vec<Section>,
    strategy: ImportStrategy,
) -> Vec<(String, MergePreviewSummary)> {
    if sections.is_empty() {
        return Vec::new();
    }
    let before = store.bundle.clone();
    let mut results = Vec::with_capacity(sections.len());
    for sec in sections {
        results.push(apply_section_merge_inner(store, sec, strategy));
    }
    store.push_undo_if_changed(before);
    results
}

/// Helper to parse a `serde_json::Value` draft into a `Section` for merge preview/apply.
pub fn parse_section_draft(val: &Value) -> Result<Section, String> {
    Section::deserialize(val).map_err(|e| e.to_string())
}
