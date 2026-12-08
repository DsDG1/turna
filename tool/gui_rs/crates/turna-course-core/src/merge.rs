//! Idempotent section merge planning & application for Workshop / Course Plan imports.
//!
//! Mirrors `tool/gui/src/backend/course_section_merge.py` & `import_strategy.py`.

use std::collections::HashSet;

use serde_json::Value;

use crate::model::{CourseBundle, Section, SectionShell};
use crate::store::CourseStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStrategy {
    /// Always append as a brand-new section, rewriting colliding section/unit/lesson IDs.
    AppendAsNew,
    /// Merge into target section (matching ID): add new units/lessons, skip existing IDs.
    MergeSkipExisting,
    /// Merge into target section (matching ID): add new units/lessons, overwrite matching IDs.
    MergeOverwriteExisting,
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
}

/// Preview what importing `incoming` into `bundle` under `strategy` will do without mutating `bundle`.
pub fn preview_section_merge(
    bundle: &CourseBundle,
    incoming: &Section,
    strategy: ImportStrategy,
) -> MergePreviewSummary {
    let existing_sec = bundle.sections.iter().find(|s| s.id == incoming.id);
    if strategy == ImportStrategy::AppendAsNew || existing_sec.is_none() {
        let total_lessons: usize = incoming.units.iter().map(|u| u.lessons.len()).sum();
        return MergePreviewSummary {
            target_section_id: incoming.id.clone(),
            will_create_section: true,
            units_added: incoming.units.len(),
            lessons_added: total_lessons,
            ..Default::default()
        };
    }

    let target = existing_sec.unwrap();
    let mut summary = MergePreviewSummary {
        target_section_id: target.id.clone(),
        will_create_section: false,
        ..Default::default()
    };

    for inc_u in &incoming.units {
        if let Some(ex_u) = target.units.iter().find(|u| u.id == inc_u.id) {
            let ex_lesson_ids: HashSet<&str> = ex_u.lessons.iter().map(|l| l.id.as_str()).collect();
            for inc_l in &inc_u.lessons {
                if ex_lesson_ids.contains(inc_l.id.as_str()) {
                    if strategy == ImportStrategy::MergeOverwriteExisting {
                        summary.lessons_replaced += 1;
                    } else {
                        summary.lessons_skipped += 1;
                    }
                } else {
                    summary.lessons_added += 1;
                }
            }
            if strategy == ImportStrategy::MergeOverwriteExisting {
                summary.units_replaced += 1;
            } else {
                summary.units_skipped += 1;
            }
        } else {
            summary.units_added += 1;
            summary.lessons_added += inc_u.lessons.len();
        }
    }

    summary
}

/// Apply an idempotent section import onto `store` (recorded as a single Undo step).
/// Returns `(applied_section_id, summary)`.
pub fn apply_section_merge(
    store: &mut CourseStore,
    mut incoming: Section,
    strategy: ImportStrategy,
) -> (String, MergePreviewSummary) {
    let summary = preview_section_merge(&store.bundle, &incoming, strategy);
    store.push_undo();

    let existing_sec_ids: HashSet<String> =
        store.bundle.sections.iter().map(|s| s.id.clone()).collect();

    if strategy == ImportStrategy::AppendAsNew || !existing_sec_ids.contains(&incoming.id) {
        if incoming.id.trim().is_empty() || existing_sec_ids.contains(&incoming.id) {
            incoming.id = CourseBundle::next_short_id("sec");
        }
        // Ensure unique unit & lesson IDs across the whole course
        let mut used_ids: HashSet<String> = HashSet::new();
        for s in &store.bundle.sections {
            for u in &s.units {
                used_ids.insert(u.id.clone());
                for l in &u.lessons {
                    used_ids.insert(l.id.clone());
                }
            }
        }
        for u in &mut incoming.units {
            if u.id.trim().is_empty() || !used_ids.insert(u.id.clone()) {
                u.id = CourseBundle::next_short_id("u");
                used_ids.insert(u.id.clone());
            }
            for l in &mut u.lessons {
                if l.id.trim().is_empty() || !used_ids.insert(l.id.clone()) {
                    l.id = CourseBundle::next_short_id("l");
                    used_ids.insert(l.id.clone());
                }
            }
        }

        let sid = incoming.id.clone();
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

    // Merge into existing section
    let sid = incoming.id.clone();
    if let Some(target) = store.bundle.sections.iter_mut().find(|s| s.id == sid) {
        for inc_u in incoming.units {
            if let Some(ex_u) = target.units.iter_mut().find(|u| u.id == inc_u.id) {
                for inc_l in inc_u.lessons {
                    if let Some(pos) = ex_u.lessons.iter().position(|l| l.id == inc_l.id) {
                        if strategy == ImportStrategy::MergeOverwriteExisting {
                            ex_u.lessons[pos] = inc_l;
                        }
                    } else {
                        ex_u.lessons.push(inc_l);
                    }
                }
            } else {
                target.units.push(inc_u);
            }
        }
    }

    (sid, summary)
}

/// Helper to parse a `serde_json::Value` draft into a `Section` for merge preview/apply.
pub fn parse_section_draft(val: &Value) -> Result<Section, String> {
    serde_json::from_value::<Section>(val.clone()).map_err(|e| e.to_string())
}
