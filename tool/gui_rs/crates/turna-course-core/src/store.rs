//! Stateful course working copy with Undo/Redo, node CRUD, and atomic save.
//!
//! Mirrors `tool/gui/src/backend/course_adapter.py`, `error_mapper.py`, and `application/commands/`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::Local;
use regex::Regex;

use crate::io::{
    self, backup_json_files, backup_selected_json_files, clone_bundle_parallel,
    compute_dirty_files, load_course, repair_course_dir_from_snapshot,
    replace_changed_course_files, replace_course_files_with, write_changed_files_to_dir_fast,
    write_files_to_dir_fast, CourseDirtyPlan, CourseError,
};
use crate::model::{
    CourseBundle, ExpressionEntry, GrammarPoint, Lesson, Section, SectionShell, Unit, VocabEntry,
};
use crate::native_validator::NativeCourseValidator;
use crate::schema::TemplateType;
use crate::validator::{CourseValidator, Problem, ProblemLevel, ValidationResult};

/// Detect whether `validator` is the in-memory `NativeCourseValidator` (without downcasting
/// `&dyn CourseValidator`). Non-native validators return `None` immediately on an empty bundle.
fn is_native_in_memory_validator(validator: &dyn CourseValidator) -> bool {
    static EMPTY: OnceLock<CourseBundle> = OnceLock::new();
    let empty = EMPTY.get_or_init(CourseBundle::default);
    matches!(
        validator.validate_bundle_in_memory(empty),
        Some(ValidationResult { ok: true, error_count: 0, ref problems }) if problems.is_empty()
    ) && matches!(
        validator.lint_bundle_in_memory(empty, None),
        Some(ref lints) if lints.is_empty()
    )
}

fn update_saved_snapshot_incrementally(
    saved: &mut CourseBundle,
    current: &CourseBundle,
    plan: &CourseDirtyPlan,
) {
    if plan.index_changed {
        saved.index = current.index.clone();
    }
    if plan.vocab_changed {
        saved.vocab = current.vocab.clone();
        saved.vocab_version = current.vocab_version;
        saved.vocab_extra = current.vocab_extra.clone();
    }
    if plan.expressions_changed {
        saved.expressions = current.expressions.clone();
        saved.expressions_version = current.expressions_version;
        saved.expressions_extra = current.expressions_extra.clone();
    }
    if plan.grammar_changed {
        saved.grammar_points = current.grammar_points.clone();
        saved.grammar_version = current.grammar_version;
        saved.grammar_extra = current.grammar_extra.clone();
    }
    let sections_order_matches = saved.sections.len() == current.sections.len()
        && saved
            .sections
            .iter()
            .zip(current.sections.iter())
            .all(|(a, b)| a.id == b.id);
    if plan.changed_sections.is_empty() && sections_order_matches {
        return;
    }
    let changed_indices: HashSet<usize> = plan.changed_sections.iter().map(|(i, _)| *i).collect();
    if sections_order_matches {
        for idx in changed_indices {
            if let (Some(dst), Some(src)) =
                (saved.sections.get_mut(idx), current.sections.get(idx))
            {
                *dst = src.clone();
            }
        }
    } else {
        let mut old_by_id: HashMap<String, Section> = std::mem::take(&mut saved.sections)
            .into_iter()
            .map(|s| (s.id.clone(), s))
            .collect();
        let mut rebuilt = Vec::with_capacity(current.sections.len());
        for (idx, cur_sec) in current.sections.iter().enumerate() {
            if !changed_indices.contains(&idx) {
                if let Some(old_sec) = old_by_id.remove(&cur_sec.id) {
                    rebuilt.push(old_sec);
                    continue;
                }
            }
            rebuilt.push(cur_sec.clone());
        }
        saved.sections = rebuilt;
    }
}

/// Restore `target` to match `snapshot`, cloning ONLY the fields and sections that actually differ.
fn restore_bundle_incrementally(target: &mut CourseBundle, snapshot: &CourseBundle) {
    if target.index != snapshot.index {
        target.index = snapshot.index.clone();
    }
    if target.vocab != snapshot.vocab {
        target.vocab = snapshot.vocab.clone();
    }
    target.vocab_version = snapshot.vocab_version;
    if target.vocab_extra != snapshot.vocab_extra {
        target.vocab_extra = snapshot.vocab_extra.clone();
    }
    if target.expressions != snapshot.expressions {
        target.expressions = snapshot.expressions.clone();
    }
    target.expressions_version = snapshot.expressions_version;
    if target.expressions_extra != snapshot.expressions_extra {
        target.expressions_extra = snapshot.expressions_extra.clone();
    }
    if target.grammar_points != snapshot.grammar_points {
        target.grammar_points = snapshot.grammar_points.clone();
    }
    target.grammar_version = snapshot.grammar_version;
    if target.grammar_extra != snapshot.grammar_extra {
        target.grammar_extra = snapshot.grammar_extra.clone();
    }

    if target.sections.len() == snapshot.sections.len() {
        for (dst, src) in target.sections.iter_mut().zip(snapshot.sections.iter()) {
            if *dst != *src {
                *dst = src.clone();
            }
        }
    } else {
        let mut cur_by_id: HashMap<String, Section> = std::mem::take(&mut target.sections)
            .into_iter()
            .map(|s| (s.id.clone(), s))
            .collect();
        let mut rebuilt = Vec::with_capacity(snapshot.sections.len());
        for snap_sec in &snapshot.sections {
            if let Some(cur_sec) = cur_by_id.remove(&snap_sec.id) {
                if cur_sec == *snap_sec {
                    rebuilt.push(cur_sec);
                    continue;
                }
            }
            rebuilt.push(snap_sec.clone());
        }
        target.sections = rebuilt;
    }
}

fn partition_problems(all: &[Problem]) -> (Vec<Problem>, Vec<Problem>) {
    let err_cap = all
        .iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .count();
    let mut errors = Vec::with_capacity(err_cap);
    let mut warnings = Vec::with_capacity(all.len().saturating_sub(err_cap));
    for p in all {
        match p.level {
            ProblemLevel::Error => errors.push(p.clone()),
            ProblemLevel::Warning => warnings.push(p.clone()),
        }
    }
    (errors, warnings)
}

#[derive(Debug, Clone)]
pub struct SaveResult {
    pub ok: bool,
    pub errors: Vec<Problem>,
    pub warnings: Vec<Problem>,
    pub message: String,
}

#[derive(Debug, Clone)]
enum UndoPayload {
    Full(Box<CourseBundle>),
    LessonReplace {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        lesson: Box<Lesson>,
    },
    LessonRename {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        name: String,
    },
    UnitReplace {
        section_id: String,
        unit_id: String,
        unit: Box<Unit>,
    },
    UnitRename {
        section_id: String,
        unit_id: String,
        name: String,
    },
    SectionReplace {
        section_id: String,
        section: Box<Section>,
        shell: Option<Box<SectionShell>>,
    },
    SectionRename {
        section_id: String,
        name: String,
    },
    VocabRow {
        idx: usize,
        entry: Box<VocabEntry>,
    },
    ExprRow {
        idx: usize,
        entry: Box<ExpressionEntry>,
    },
    GrammarRow {
        idx: usize,
        entry: Box<GrammarPoint>,
    },
    InsertLesson {
        section_id: String,
        unit_id: String,
        idx: usize,
        lesson: Box<Lesson>,
    },
    RemoveLesson {
        section_id: String,
        unit_id: String,
        idx: usize,
    },
    MoveLesson {
        section_id: String,
        unit_id: String,
        from_idx: usize,
        to_idx: usize,
    },
    InsertUnit {
        section_id: String,
        idx: usize,
        unit: Box<Unit>,
    },
    RemoveUnit {
        section_id: String,
        idx: usize,
    },
    MoveUnit {
        section_id: String,
        from_idx: usize,
        to_idx: usize,
    },
    InsertSection {
        idx: usize,
        shell_idx: Option<usize>,
        section: Box<Section>,
        shell: Option<Box<SectionShell>>,
    },
    RemoveSection {
        idx: usize,
        shell_idx: Option<usize>,
    },
    MoveSection {
        from_idx: usize,
        to_idx: usize,
        shell_from_idx: Option<usize>,
        shell_to_idx: Option<usize>,
    },
}

#[derive(Debug, Clone)]
struct UndoRecord {
    prev_revision: u64,
    payload: UndoPayload,
}

#[derive(Debug, Clone)]
pub struct CourseStore {
    pub course_dir: Option<PathBuf>,
    pub bundle: CourseBundle,
    saved_snapshot: CourseBundle,
    undo_stack: VecDeque<UndoRecord>,
    redo_stack: VecDeque<UndoRecord>,
    pub max_undo: usize,
    pub last_problems: Vec<Problem>,
    revision: u64,
    saved_revision: u64,
    next_revision: u64,
    problems_revision: u64,
    structure_revision: u64,
    resources_revision: u64,
    content_revision: u64,
}

impl Default for CourseStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CourseStore {
    pub fn new() -> Self {
        Self {
            course_dir: None,
            bundle: CourseBundle::default(),
            saved_snapshot: CourseBundle::default(),
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            max_undo: 100,
            last_problems: Vec::new(),
            revision: 0,
            saved_revision: 0,
            next_revision: 0,
            problems_revision: 0,
            structure_revision: 0,
            resources_revision: 0,
            content_revision: 0,
        }
    }

    /// Clone the live working copy & metadata WITHOUT cloning `undo_stack`, `redo_stack`, or
    /// `saved_snapshot`. Ideal for background validation, preview, or export workers.
    pub fn snapshot_without_history(&self) -> CourseStore {
        CourseStore {
            course_dir: self.course_dir.clone(),
            bundle: clone_bundle_parallel(&self.bundle),
            saved_snapshot: CourseBundle::default(),
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            max_undo: self.max_undo,
            last_problems: self.last_problems.clone(),
            revision: self.revision,
            saved_revision: self.saved_revision,
            next_revision: self.next_revision,
            problems_revision: self.problems_revision,
            structure_revision: self.structure_revision,
            resources_revision: self.resources_revision,
            content_revision: self.content_revision,
        }
    }

    /// Clone a history-free working copy PLUS `saved_snapshot` for an off-thread incremental
    /// save pipeline (`run_save_pipeline` -> `save_with_validator`).
    pub fn snapshot_for_bg_save(&self) -> CourseStore {
        let bundle = clone_bundle_parallel(&self.bundle);
        let saved_snapshot = if self.revision == self.saved_revision {
            clone_bundle_parallel(&bundle)
        } else {
            clone_bundle_parallel(&self.saved_snapshot)
        };
        CourseStore {
            course_dir: self.course_dir.clone(),
            bundle,
            saved_snapshot,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            max_undo: self.max_undo,
            last_problems: Vec::new(),
            revision: self.revision,
            saved_revision: self.saved_revision,
            next_revision: self.next_revision,
            problems_revision: self.problems_revision,
            structure_revision: self.structure_revision,
            resources_revision: self.resources_revision,
            content_revision: self.content_revision,
        }
    }

    /// Extract the post-save `(bundle, saved_snapshot, last_problems)` from a background worker
    /// store so it can be reconciled back onto the UI-thread `CourseStore`.
    pub fn into_bg_save_parts(self) -> (CourseBundle, CourseBundle, Vec<Problem>) {
        (self.bundle, self.saved_snapshot, self.last_problems)
    }

    /// Reconcile a completed background save back onto the live UI-thread store.
    ///
    /// Returns `true` if the user made additional edits while the save was in flight
    /// (`self.revision != base_revision`), in which case the newer in-memory edits are preserved
    /// and `is_dirty()` remains `true` while `saved_snapshot` still advances to what hit disk.
    pub fn apply_bg_save_result(
        &mut self,
        base_revision: u64,
        ok: bool,
        autopilot_changed: bool,
        worker_bundle: CourseBundle,
        worker_saved_snapshot: CourseBundle,
        last_problems: Vec<Problem>,
    ) -> bool {
        let had_concurrent_edits = self.revision != base_revision;
        self.last_problems = last_problems;
        self.problems_revision = self.problems_revision.wrapping_add(1);

        if ok {
            self.saved_snapshot = worker_saved_snapshot;
            if !had_concurrent_edits {
                self.bundle = worker_bundle;
                self.saved_revision = self.revision;
                if autopilot_changed {
                    self.bump_all_domain_revisions();
                }
            }
        } else if !had_concurrent_edits {
            restore_bundle_incrementally(&mut self.bundle, &self.saved_snapshot);
            self.revision = self.saved_revision;
            self.bump_all_domain_revisions();
        }
        had_concurrent_edits
    }

    /// Install problems computed by a background validation worker and return `(errors, warnings)`.
    pub fn apply_bg_validation_problems(&mut self, problems: Vec<Problem>) -> (usize, usize) {
        let mut errs = 0usize;
        let mut warns = 0usize;
        for p in &problems {
            match p.level {
                ProblemLevel::Error => errs += 1,
                ProblemLevel::Warning => warns += 1,
            }
        }
        self.last_problems = problems;
        self.problems_revision = self.problems_revision.wrapping_add(1);
        (errs, warns)
    }

    pub fn is_loaded(&self) -> bool {
        self.course_dir.is_some()
    }

    /// Monotonic revision counter bumped on every bundle mutation, undo, redo, or load.
    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Monotonic revision counter bumped whenever `last_problems` is refreshed.
    #[inline]
    pub fn problems_revision(&self) -> u64 {
        self.problems_revision
    }

    /// Monotonic revision counter bumped when sections/units/lessons structure or titles change.
    #[inline]
    pub fn structure_revision(&self) -> u64 {
        self.structure_revision
    }

    /// Monotonic revision counter bumped when vocab/expressions/grammar tables change.
    #[inline]
    pub fn resources_revision(&self) -> u64 {
        self.resources_revision
    }

    /// Monotonic revision counter bumped when lesson content or structure changes.
    #[inline]
    pub fn content_revision(&self) -> u64 {
        self.content_revision
    }

    /// Mark lesson content as mutated (bumps `revision` and `content_revision`).
    #[inline]
    pub fn mark_content_mutated(&mut self) {
        self.next_revision = self.next_revision.wrapping_add(1);
        self.revision = self.next_revision;
        self.content_revision = self.content_revision.wrapping_add(1);
    }

    /// Mark course tree structure as mutated (bumps `revision`, `structure_revision`, `content_revision`).
    #[inline]
    pub fn mark_structure_mutated(&mut self) {
        self.next_revision = self.next_revision.wrapping_add(1);
        self.revision = self.next_revision;
        self.structure_revision = self.structure_revision.wrapping_add(1);
        self.content_revision = self.content_revision.wrapping_add(1);
    }

    /// Mark resource tables (vocab/expressions/grammar) as mutated (bumps `revision` and `resources_revision`).
    #[inline]
    pub fn mark_resources_mutated(&mut self) {
        self.next_revision = self.next_revision.wrapping_add(1);
        self.revision = self.next_revision;
        self.resources_revision = self.resources_revision.wrapping_add(1);
    }

    /// Mark the bundle as mutated across all domains (O(1) revision bump for caches & dirty tracking).
    #[inline]
    pub fn mark_mutated(&mut self) {
        self.next_revision = self.next_revision.wrapping_add(1);
        self.revision = self.next_revision;
        self.structure_revision = self.structure_revision.wrapping_add(1);
        self.resources_revision = self.resources_revision.wrapping_add(1);
        self.content_revision = self.content_revision.wrapping_add(1);
    }

    #[inline]
    fn bump_all_domain_revisions(&mut self) {
        self.structure_revision = self.structure_revision.wrapping_add(1);
        self.resources_revision = self.resources_revision.wrapping_add(1);
        self.content_revision = self.content_revision.wrapping_add(1);
    }

    fn bump_domain_revisions_for_payload(&mut self, payload: &UndoPayload) {
        match payload {
            UndoPayload::Full(_) => self.bump_all_domain_revisions(),
            UndoPayload::VocabRow { .. }
            | UndoPayload::ExprRow { .. }
            | UndoPayload::GrammarRow { .. } => {
                self.resources_revision = self.resources_revision.wrapping_add(1);
            }
            UndoPayload::LessonReplace { .. }
            | UndoPayload::LessonRename { .. }
            | UndoPayload::UnitReplace { .. }
            | UndoPayload::UnitRename { .. }
            | UndoPayload::SectionReplace { .. }
            | UndoPayload::SectionRename { .. }
            | UndoPayload::InsertLesson { .. }
            | UndoPayload::RemoveLesson { .. }
            | UndoPayload::MoveLesson { .. }
            | UndoPayload::InsertUnit { .. }
            | UndoPayload::RemoveUnit { .. }
            | UndoPayload::MoveUnit { .. }
            | UndoPayload::InsertSection { .. }
            | UndoPayload::RemoveSection { .. }
            | UndoPayload::MoveSection { .. } => {
                self.structure_revision = self.structure_revision.wrapping_add(1);
                self.content_revision = self.content_revision.wrapping_add(1);
            }
        }
    }

    /// O(1) dirty check comparing current revision against the last saved/loaded revision.
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.is_loaded() && self.revision != self.saved_revision
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn load(&mut self, course_dir: impl AsRef<Path>) -> Result<(), CourseError> {
        let dir = course_dir.as_ref().to_path_buf();
        let bundle = load_course(&dir)?;
        self.saved_snapshot = clone_bundle_parallel(&bundle);
        self.bundle = bundle;
        self.course_dir = Some(dir);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_problems.clear();
        self.next_revision = self.next_revision.wrapping_add(1).max(1);
        self.revision = self.next_revision;
        self.saved_revision = self.revision;
        self.problems_revision = self.problems_revision.wrapping_add(1);
        self.bump_all_domain_revisions();
        Ok(())
    }

    fn push_record(&mut self, prev_revision: u64, payload: UndoPayload) {
        self.undo_stack.push_back(UndoRecord {
            prev_revision,
            payload,
        });
        while self.undo_stack.len() > self.max_undo {
            self.undo_stack.pop_front();
        }
        self.redo_stack.clear();
    }

    /// Record the current state onto the Undo stack before a mutation.
    pub fn push_undo(&mut self) {
        let prev_rev = self.revision;
        self.mark_mutated();
        let snap = self.bundle.clone();
        self.push_record(prev_rev, UndoPayload::Full(Box::new(snap)));
    }

    /// Push a pre-mutation snapshot only if `self.bundle` actually changed compared to `before`.
    pub fn push_undo_if_changed(&mut self, before: CourseBundle) -> bool {
        if self.bundle == before {
            return false;
        }
        let prev_rev = self.revision;
        self.mark_mutated();
        self.push_record(prev_rev, UndoPayload::Full(Box::new(before)));
        true
    }

    /// Push a granular lesson-level undo entry (O(1 lesson) instead of cloning the full course).
    /// `prev_rev` is the store revision *before* the edit burst began (pass `None` to use current revision).
    pub fn push_lesson_undo(
        &mut self,
        section_id: String,
        unit_id: String,
        lesson_id: String,
        before: Lesson,
        prev_rev: Option<u64>,
    ) {
        let pr = prev_rev.unwrap_or(self.revision);
        if prev_rev.is_none() || self.revision == pr {
            self.mark_content_mutated();
        }
        self.push_record(
            pr,
            UndoPayload::LessonReplace {
                section_id,
                unit_id,
                lesson_id,
                lesson: Box::new(before),
            },
        );
    }

    /// Push a granular unit-level undo entry.
    pub fn push_unit_undo(
        &mut self,
        section_id: String,
        unit_id: String,
        before: Unit,
        prev_rev: Option<u64>,
    ) {
        let pr = prev_rev.unwrap_or(self.revision);
        if prev_rev.is_none() || self.revision == pr {
            self.mark_structure_mutated();
        }
        self.push_record(
            pr,
            UndoPayload::UnitReplace {
                section_id,
                unit_id,
                unit: Box::new(before),
            },
        );
    }

    /// Push a granular section-level undo entry.
    pub fn push_section_undo(
        &mut self,
        section_id: String,
        before_section: Section,
        before_shell: Option<SectionShell>,
        prev_rev: Option<u64>,
    ) {
        let pr = prev_rev.unwrap_or(self.revision);
        if prev_rev.is_none() || self.revision == pr {
            self.mark_structure_mutated();
        }
        self.push_record(
            pr,
            UndoPayload::SectionReplace {
                section_id,
                section: Box::new(before_section),
                shell: before_shell.map(Box::new),
            },
        );
    }

    /// Push a granular single-row vocab undo entry.
    pub fn push_vocab_row_undo(&mut self, idx: usize, before: VocabEntry, prev_rev: Option<u64>) {
        let pr = prev_rev.unwrap_or(self.revision);
        if prev_rev.is_none() || self.revision == pr {
            self.mark_resources_mutated();
        }
        self.push_record(
            pr,
            UndoPayload::VocabRow {
                idx,
                entry: Box::new(before),
            },
        );
    }

    /// Push a granular single-row expression undo entry.
    pub fn push_expr_row_undo(
        &mut self,
        idx: usize,
        before: ExpressionEntry,
        prev_rev: Option<u64>,
    ) {
        let pr = prev_rev.unwrap_or(self.revision);
        if prev_rev.is_none() || self.revision == pr {
            self.mark_resources_mutated();
        }
        self.push_record(
            pr,
            UndoPayload::ExprRow {
                idx,
                entry: Box::new(before),
            },
        );
    }

    /// Push a granular single-row grammar point undo entry.
    pub fn push_grammar_row_undo(
        &mut self,
        idx: usize,
        before: GrammarPoint,
        prev_rev: Option<u64>,
    ) {
        let pr = prev_rev.unwrap_or(self.revision);
        if prev_rev.is_none() || self.revision == pr {
            self.mark_resources_mutated();
        }
        self.push_record(
            pr,
            UndoPayload::GrammarRow {
                idx,
                entry: Box::new(before),
            },
        );
    }

    pub fn saved_snapshot(&self) -> &CourseBundle {
        &self.saved_snapshot
    }

    fn swap_payload(&mut self, payload: UndoPayload) -> UndoPayload {
        match payload {
            UndoPayload::Full(mut other) => {
                std::mem::swap(&mut self.bundle, other.as_mut());
                UndoPayload::Full(other)
            }
            UndoPayload::LessonReplace {
                section_id,
                unit_id,
                lesson_id,
                mut lesson,
            } => {
                if let Some(target) = self
                    .bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == section_id)
                    .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
                    .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
                {
                    std::mem::swap(target, lesson.as_mut());
                }
                UndoPayload::LessonReplace {
                    section_id,
                    unit_id,
                    lesson_id,
                    lesson,
                }
            }
            UndoPayload::LessonRename {
                section_id,
                unit_id,
                lesson_id,
                mut name,
            } => {
                if let Some(target) = self
                    .bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == section_id)
                    .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
                    .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
                {
                    std::mem::swap(&mut target.name, &mut name);
                }
                UndoPayload::LessonRename {
                    section_id,
                    unit_id,
                    lesson_id,
                    name,
                }
            }
            UndoPayload::UnitReplace {
                section_id,
                unit_id,
                mut unit,
            } => {
                if let Some(target) = self
                    .bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == section_id)
                    .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
                {
                    std::mem::swap(target, unit.as_mut());
                }
                UndoPayload::UnitReplace {
                    section_id,
                    unit_id,
                    unit,
                }
            }
            UndoPayload::UnitRename {
                section_id,
                unit_id,
                mut name,
            } => {
                if let Some(target) = self
                    .bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == section_id)
                    .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
                {
                    std::mem::swap(&mut target.name, &mut name);
                }
                UndoPayload::UnitRename {
                    section_id,
                    unit_id,
                    name,
                }
            }
            UndoPayload::SectionReplace {
                section_id,
                mut section,
                mut shell,
            } => {
                if let Some(target) = self.bundle.sections.iter_mut().find(|s| s.id == section_id) {
                    std::mem::swap(target, section.as_mut());
                }
                if let (Some(sh_box), Some(target_sh)) = (
                    shell.as_mut(),
                    self.bundle
                        .index
                        .sections
                        .iter_mut()
                        .find(|s| s.id == section_id),
                ) {
                    std::mem::swap(target_sh, sh_box.as_mut());
                }
                UndoPayload::SectionReplace {
                    section_id,
                    section,
                    shell,
                }
            }
            UndoPayload::SectionRename {
                section_id,
                mut name,
            } => {
                if let Some(target) = self.bundle.sections.iter_mut().find(|s| s.id == section_id) {
                    std::mem::swap(&mut target.name, &mut name);
                }
                if let Some(sh) = self
                    .bundle
                    .index
                    .sections
                    .iter_mut()
                    .find(|s| s.id == section_id)
                {
                    if let Some(sec) = self.bundle.sections.iter().find(|s| s.id == section_id) {
                        sh.name = sec.name.clone();
                    }
                }
                UndoPayload::SectionRename { section_id, name }
            }
            UndoPayload::VocabRow { idx, mut entry } => {
                if let Some(target) = self.bundle.vocab.get_mut(idx) {
                    std::mem::swap(target, entry.as_mut());
                }
                UndoPayload::VocabRow { idx, entry }
            }
            UndoPayload::ExprRow { idx, mut entry } => {
                if let Some(target) = self.bundle.expressions.get_mut(idx) {
                    std::mem::swap(target, entry.as_mut());
                }
                UndoPayload::ExprRow { idx, entry }
            }
            UndoPayload::GrammarRow { idx, mut entry } => {
                if let Some(target) = self.bundle.grammar_points.get_mut(idx) {
                    std::mem::swap(target, entry.as_mut());
                }
                UndoPayload::GrammarRow { idx, entry }
            }
            UndoPayload::InsertLesson {
                section_id,
                unit_id,
                idx,
                lesson,
            } => {
                let mut actual_idx = idx;
                if let Some(u) = self
                    .bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == section_id)
                    .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
                {
                    actual_idx = idx.min(u.lessons.len());
                    u.lessons.insert(actual_idx, *lesson);
                }
                UndoPayload::RemoveLesson {
                    section_id,
                    unit_id,
                    idx: actual_idx,
                }
            }
            UndoPayload::RemoveLesson {
                section_id,
                unit_id,
                idx,
            } => {
                let removed = self
                    .bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == section_id)
                    .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
                    .and_then(|u| {
                        if idx < u.lessons.len() {
                            Some(u.lessons.remove(idx))
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default();
                UndoPayload::InsertLesson {
                    section_id,
                    unit_id,
                    idx,
                    lesson: Box::new(removed),
                }
            }
            UndoPayload::MoveLesson {
                section_id,
                unit_id,
                from_idx,
                to_idx,
            } => {
                if let Some(u) = self
                    .bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == section_id)
                    .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
                {
                    if from_idx < u.lessons.len() {
                        let lesson = u.lessons.remove(from_idx);
                        let dst = to_idx.min(u.lessons.len());
                        u.lessons.insert(dst, lesson);
                    }
                }
                UndoPayload::MoveLesson {
                    section_id,
                    unit_id,
                    from_idx: to_idx,
                    to_idx: from_idx,
                }
            }
            UndoPayload::InsertUnit {
                section_id,
                idx,
                unit,
            } => {
                let mut actual_idx = idx;
                if let Some(s) = self.bundle.sections.iter_mut().find(|s| s.id == section_id) {
                    actual_idx = idx.min(s.units.len());
                    s.units.insert(actual_idx, *unit);
                }
                UndoPayload::RemoveUnit {
                    section_id,
                    idx: actual_idx,
                }
            }
            UndoPayload::RemoveUnit { section_id, idx } => {
                let removed = self
                    .bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == section_id)
                    .and_then(|s| {
                        if idx < s.units.len() {
                            Some(s.units.remove(idx))
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default();
                UndoPayload::InsertUnit {
                    section_id,
                    idx,
                    unit: Box::new(removed),
                }
            }
            UndoPayload::MoveUnit {
                section_id,
                from_idx,
                to_idx,
            } => {
                if let Some(s) = self.bundle.sections.iter_mut().find(|s| s.id == section_id) {
                    if from_idx < s.units.len() {
                        let unit = s.units.remove(from_idx);
                        let dst = to_idx.min(s.units.len());
                        s.units.insert(dst, unit);
                    }
                }
                UndoPayload::MoveUnit {
                    section_id,
                    from_idx: to_idx,
                    to_idx: from_idx,
                }
            }
            UndoPayload::InsertSection {
                idx,
                shell_idx,
                section,
                shell,
            } => {
                let ins_idx = idx.min(self.bundle.sections.len());
                self.bundle.sections.insert(ins_idx, *section);
                let ins_sh_idx = if let Some(sh) = shell {
                    let si = shell_idx
                        .unwrap_or(ins_idx)
                        .min(self.bundle.index.sections.len());
                    self.bundle.index.sections.insert(si, *sh);
                    Some(si)
                } else {
                    None
                };
                UndoPayload::RemoveSection {
                    idx: ins_idx,
                    shell_idx: ins_sh_idx,
                }
            }
            UndoPayload::RemoveSection { idx, shell_idx } => {
                let removed_sec = if idx < self.bundle.sections.len() {
                    self.bundle.sections.remove(idx)
                } else {
                    Section::default()
                };
                let removed_shell = shell_idx.and_then(|si| {
                    if si < self.bundle.index.sections.len() {
                        Some(Box::new(self.bundle.index.sections.remove(si)))
                    } else {
                        None
                    }
                });
                UndoPayload::InsertSection {
                    idx,
                    shell_idx,
                    section: Box::new(removed_sec),
                    shell: removed_shell,
                }
            }
            UndoPayload::MoveSection {
                from_idx,
                to_idx,
                shell_from_idx,
                shell_to_idx,
            } => {
                if from_idx < self.bundle.sections.len() {
                    let sec = self.bundle.sections.remove(from_idx);
                    let dst = to_idx.min(self.bundle.sections.len());
                    self.bundle.sections.insert(dst, sec);
                }
                if let (Some(sf), Some(st)) = (shell_from_idx, shell_to_idx) {
                    if sf < self.bundle.index.sections.len() {
                        let sh = self.bundle.index.sections.remove(sf);
                        let dst = st.min(self.bundle.index.sections.len());
                        self.bundle.index.sections.insert(dst, sh);
                    }
                }
                UndoPayload::MoveSection {
                    from_idx: to_idx,
                    to_idx: from_idx,
                    shell_from_idx: shell_to_idx,
                    shell_to_idx: shell_from_idx,
                }
            }
        }
    }

    pub fn undo(&mut self) -> bool {
        if let Some(rec) = self.undo_stack.pop_back() {
            let cur_rev = self.revision;
            self.bump_domain_revisions_for_payload(&rec.payload);
            let inverse = self.swap_payload(rec.payload);
            self.revision = rec.prev_revision;
            self.redo_stack.push_back(UndoRecord {
                prev_revision: cur_rev,
                payload: inverse,
            });
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(rec) = self.redo_stack.pop_back() {
            let cur_rev = self.revision;
            self.bump_domain_revisions_for_payload(&rec.payload);
            let inverse = self.swap_payload(rec.payload);
            self.revision = rec.prev_revision;
            self.undo_stack.push_back(UndoRecord {
                prev_revision: cur_rev,
                payload: inverse,
            });
            true
        } else {
            false
        }
    }

    // --- Section / Unit / Lesson CRUD -------------------------------------

    pub fn add_section(&mut self, name: impl Into<String>, level: Option<String>) -> String {
        let prev_rev = self.revision;
        let id = CourseBundle::next_short_id("sec");
        let name = name.into();
        let file = format!("sections/{id}.json");
        let shell_idx = self.bundle.index.sections.len();
        self.bundle.index.sections.push(SectionShell {
            id: id.clone(),
            name: name.clone(),
            description: String::new(),
            level: level.clone(),
            prerequisite_section_ids: Some(Vec::new()),
            file,
            extra: Default::default(),
        });
        let idx = self.bundle.sections.len();
        self.bundle.sections.push(Section {
            id: id.clone(),
            name,
            description: String::new(),
            level,
            prerequisite_section_ids: Some(Vec::new()),
            units: Vec::new(),
            extra: Default::default(),
        });
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::RemoveSection {
                idx,
                shell_idx: Some(shell_idx),
            },
        );
        id
    }

    /// Return sections referencing `section_id` via `prerequisiteSectionIds`.
    pub fn section_dependents(&self, section_id: &str) -> Vec<String> {
        self.bundle.sections_referencing(section_id)
    }

    /// Delete a section if it is not referenced by another section's `prerequisiteSectionIds`.
    /// Returns `Err(referencing_section_ids)` if blocked by references, or `Ok(deleted)`.
    pub fn delete_section_checked(&mut self, section_id: &str) -> Result<bool, Vec<String>> {
        let refs = self.bundle.sections_referencing(section_id);
        if !refs.is_empty() {
            return Err(refs);
        }
        Ok(self.delete_section(section_id))
    }

    pub fn delete_section(&mut self, section_id: &str) -> bool {
        let Some(pos) = self.bundle.sections.iter().position(|s| s.id == section_id) else {
            return false;
        };
        let prev_rev = self.revision;
        let removed_sec = self.bundle.sections.remove(pos);
        let sh_pos = self
            .bundle
            .index
            .sections
            .iter()
            .position(|s| s.id == section_id);
        let removed_shell = sh_pos.map(|i| Box::new(self.bundle.index.sections.remove(i)));
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::InsertSection {
                idx: pos,
                shell_idx: sh_pos,
                section: Box::new(removed_sec),
                shell: removed_shell,
            },
        );
        true
    }

    /// Shift a section by `delta` (true remove+insert shift, works for any `|delta| >= 1`).
    pub fn move_section(&mut self, section_id: &str, delta: isize) -> bool {
        if delta == 0 {
            return false;
        }
        let Some(pos) = self.bundle.sections.iter().position(|s| s.id == section_id) else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target as usize >= self.bundle.sections.len() {
            return false;
        }
        let target = target as usize;
        let prev_rev = self.revision;
        let sec = self.bundle.sections.remove(pos);
        self.bundle.sections.insert(target, sec);
        let mut sh_moved = None;
        if let Some(sh_pos) = self
            .bundle
            .index
            .sections
            .iter()
            .position(|s| s.id == section_id)
        {
            let sh = self.bundle.index.sections.remove(sh_pos);
            let sh_target = target.min(self.bundle.index.sections.len());
            self.bundle.index.sections.insert(sh_target, sh);
            sh_moved = Some((sh_pos, sh_target));
        }
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::MoveSection {
                from_idx: target,
                to_idx: pos,
                shell_from_idx: sh_moved.map(|(_, st)| st),
                shell_to_idx: sh_moved.map(|(sf, _)| sf),
            },
        );
        true
    }

    /// Deep-clone a section with a fresh section ID, unit IDs, and lesson IDs.
    pub fn clone_section(&mut self, section_id: &str) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        let prev_rev = self.revision;
        let new_id = CourseBundle::next_short_id("sec");
        let (cloned, shell) = {
            let orig = &self.bundle.sections[sec_idx];
            let new_name = format!("{} (副本)", orig.name);
            let cloned_units = orig
                .units
                .iter()
                .map(|u| u.clone_with_fresh_ids(None))
                .collect();
            let cloned = Section {
                id: new_id.clone(),
                name: new_name.clone(),
                description: orig.description.clone(),
                level: orig.level.clone(),
                prerequisite_section_ids: Some(Vec::new()),
                units: cloned_units,
                extra: orig.extra.clone(),
            };
            let shell = SectionShell {
                id: new_id.clone(),
                name: new_name,
                description: orig.description.clone(),
                level: orig.level.clone(),
                prerequisite_section_ids: Some(Vec::new()),
                file: format!("sections/{new_id}.json"),
                extra: Default::default(),
            };
            (cloned, shell)
        };
        let ins_idx = sec_idx + 1;
        self.bundle.sections.insert(ins_idx, cloned);
        let sh_ins_idx = if let Some(sh_pos) = self
            .bundle
            .index
            .sections
            .iter()
            .position(|s| s.id == section_id)
        {
            self.bundle.index.sections.insert(sh_pos + 1, shell);
            sh_pos + 1
        } else {
            let end = self.bundle.index.sections.len();
            self.bundle.index.sections.push(shell);
            end
        };
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::RemoveSection {
                idx: ins_idx,
                shell_idx: Some(sh_ins_idx),
            },
        );
        Some(new_id)
    }

    pub fn add_unit(&mut self, section_id: &str, name: impl Into<String>) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        let prev_rev = self.revision;
        let id = CourseBundle::next_short_id("u");
        let idx = self.bundle.sections[sec_idx].units.len();
        self.bundle.sections[sec_idx].units.push(Unit {
            id: id.clone(),
            name: name.into(),
            description: String::new(),
            prerequisite_unit_ids: Some(Vec::new()),
            lessons: Vec::new(),
            extra: Default::default(),
        });
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::RemoveUnit {
                section_id: section_id.to_string(),
                idx,
            },
        );
        Some(id)
    }

    /// Deep-clone a unit with fresh unit and lesson structural IDs and cleared prerequisites.
    pub fn clone_unit(&mut self, section_id: &str, unit_id: &str) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        let u_idx = self.bundle.sections[sec_idx]
            .units
            .iter()
            .position(|u| u.id == unit_id)?;
        let prev_rev = self.revision;
        let orig = &self.bundle.sections[sec_idx].units[u_idx];
        let cloned = orig.clone_with_fresh_ids(Some(format!("{} (副本)", orig.name)));
        let new_id = cloned.id.clone();
        let ins_idx = u_idx + 1;
        self.bundle.sections[sec_idx].units.insert(ins_idx, cloned);
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::RemoveUnit {
                section_id: section_id.to_string(),
                idx: ins_idx,
            },
        );
        Some(new_id)
    }

    pub fn delete_unit(&mut self, section_id: &str, unit_id: &str) -> bool {
        let Some(sec_idx) = self.bundle.sections.iter().position(|s| s.id == section_id) else {
            return false;
        };
        let Some(u_idx) = self.bundle.sections[sec_idx]
            .units
            .iter()
            .position(|u| u.id == unit_id)
        else {
            return false;
        };
        let prev_rev = self.revision;
        let removed = self.bundle.sections[sec_idx].units.remove(u_idx);
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::InsertUnit {
                section_id: section_id.to_string(),
                idx: u_idx,
                unit: Box::new(removed),
            },
        );
        true
    }

    /// Shift a unit within its section by `delta` (true remove+insert shift).
    pub fn move_unit(&mut self, section_id: &str, unit_id: &str, delta: isize) -> bool {
        if delta == 0 {
            return false;
        }
        let Some(sec_idx) = self.bundle.sections.iter().position(|s| s.id == section_id) else {
            return false;
        };
        let Some(pos) = self.bundle.sections[sec_idx]
            .units
            .iter()
            .position(|u| u.id == unit_id)
        else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target as usize >= self.bundle.sections[sec_idx].units.len() {
            return false;
        }
        let target = target as usize;
        let prev_rev = self.revision;
        let unit = self.bundle.sections[sec_idx].units.remove(pos);
        self.bundle.sections[sec_idx].units.insert(target, unit);
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::MoveUnit {
                section_id: section_id.to_string(),
                from_idx: target,
                to_idx: pos,
            },
        );
        true
    }

    pub fn add_lesson(
        &mut self,
        section_id: &str,
        unit_id: &str,
        name: impl Into<String>,
        template: TemplateType,
    ) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        let u_idx = self.bundle.sections[sec_idx]
            .units
            .iter()
            .position(|u| u.id == unit_id)?;
        let prev_rev = self.revision;
        let id = CourseBundle::next_short_id("l");
        let idx = self.bundle.sections[sec_idx].units[u_idx].lessons.len();
        self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .push(Lesson {
                id: id.clone(),
                name: name.into(),
                description: String::new(),
                lesson_type: Some(template.default_lesson_type().to_string()),
                template: Some(template.as_str().to_string()),
                prerequisite_lesson_ids: Vec::new(),
                content: template.default_content(),
                extra: Default::default(),
            });
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::RemoveLesson {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
                idx,
            },
        );
        Some(id)
    }

    /// Deep-clone a lesson regenerating ALL inner structural IDs (subLessons, stages, items,
    /// listeningPhases, dialogueScene/turns, guide pages/blocks) and remapping internal refs.
    pub fn clone_lesson(
        &mut self,
        section_id: &str,
        unit_id: &str,
        lesson_id: &str,
    ) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        let u_idx = self.bundle.sections[sec_idx]
            .units
            .iter()
            .position(|u| u.id == unit_id)?;
        let l_idx = self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .iter()
            .position(|l| l.id == lesson_id)?;
        let prev_rev = self.revision;
        let orig = &self.bundle.sections[sec_idx].units[u_idx].lessons[l_idx];
        let cloned = orig.clone_with_fresh_ids(Some(format!("{} (副本)", orig.name)));
        let new_id = cloned.id.clone();
        let ins_idx = l_idx + 1;
        self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .insert(ins_idx, cloned);
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::RemoveLesson {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
                idx: ins_idx,
            },
        );
        Some(new_id)
    }

    pub fn delete_lesson(&mut self, section_id: &str, unit_id: &str, lesson_id: &str) -> bool {
        let Some(sec_idx) = self.bundle.sections.iter().position(|s| s.id == section_id) else {
            return false;
        };
        let Some(u_idx) = self.bundle.sections[sec_idx]
            .units
            .iter()
            .position(|u| u.id == unit_id)
        else {
            return false;
        };
        let Some(l_idx) = self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .iter()
            .position(|l| l.id == lesson_id)
        else {
            return false;
        };
        let prev_rev = self.revision;
        let removed = self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .remove(l_idx);
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::InsertLesson {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
                idx: l_idx,
                lesson: Box::new(removed),
            },
        );
        true
    }

    /// Shift a lesson within its unit by `delta` (true remove+insert shift).
    pub fn move_lesson(
        &mut self,
        section_id: &str,
        unit_id: &str,
        lesson_id: &str,
        delta: isize,
    ) -> bool {
        if delta == 0 {
            return false;
        }
        let Some(sec_idx) = self.bundle.sections.iter().position(|s| s.id == section_id) else {
            return false;
        };
        let Some(u_idx) = self.bundle.sections[sec_idx]
            .units
            .iter()
            .position(|u| u.id == unit_id)
        else {
            return false;
        };
        let Some(pos) = self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .iter()
            .position(|l| l.id == lesson_id)
        else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0
            || target as usize >= self.bundle.sections[sec_idx].units[u_idx].lessons.len()
        {
            return false;
        }
        let target = target as usize;
        let prev_rev = self.revision;
        let lesson = self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .remove(pos);
        self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .insert(target, lesson);
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::MoveLesson {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
                from_idx: target,
                to_idx: pos,
            },
        );
        true
    }

    /// Replace a section body while strictly enforcing ID immutability.
    pub fn replace_section_preserving_id(&mut self, section_id: &str, mut updated: Section) -> Result<bool, String> {
        if !updated.id.is_empty() && updated.id != section_id {
            return Err(format!("禁止修改已有章节 ID（{} → {}）", section_id, updated.id));
        }
        updated.id = section_id.to_string();
        let Some(pos) = self.bundle.sections.iter().position(|s| s.id == section_id) else {
            return Ok(false);
        };
        if self.bundle.sections[pos] == updated {
            return Ok(true);
        }
        let prev_shell = self
            .bundle
            .index
            .sections
            .iter()
            .find(|s| s.id == section_id)
            .cloned();
        let prev_sec = std::mem::replace(&mut self.bundle.sections[pos], updated);
        io::project_section_shells(&mut self.bundle.index, &self.bundle.sections);
        self.push_section_undo(section_id.to_string(), prev_sec, prev_shell, None);
        Ok(true)
    }

    /// Replace a unit while strictly enforcing ID immutability.
    pub fn replace_unit_preserving_id(
        &mut self,
        section_id: &str,
        unit_id: &str,
        mut updated: Unit,
    ) -> Result<bool, String> {
        if !updated.id.is_empty() && updated.id != unit_id {
            return Err(format!("禁止修改已有单元 ID（{} → {}）", unit_id, updated.id));
        }
        updated.id = unit_id.to_string();
        let Some(unit) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
        else {
            return Ok(false);
        };
        if *unit == updated {
            return Ok(true);
        }
        let prev_unit = std::mem::replace(unit, updated);
        self.push_unit_undo(section_id.to_string(), unit_id.to_string(), prev_unit, None);
        Ok(true)
    }

    /// Replace a lesson while strictly enforcing ID immutability.
    pub fn replace_lesson_preserving_id(
        &mut self,
        section_id: &str,
        unit_id: &str,
        lesson_id: &str,
        mut updated: Lesson,
    ) -> Result<bool, String> {
        if !updated.id.is_empty() && updated.id != lesson_id {
            return Err(format!("禁止修改已有课时 ID（{} → {}）", lesson_id, updated.id));
        }
        updated.id = lesson_id.to_string();
        let Some(lesson) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
            .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
        else {
            return Ok(false);
        };
        if *lesson == updated {
            return Ok(true);
        }
        let prev_lesson = std::mem::replace(lesson, updated);
        self.push_lesson_undo(
            section_id.to_string(),
            unit_id.to_string(),
            lesson_id.to_string(),
            prev_lesson,
            None,
        );
        Ok(true)
    }

    // --- Validation & Atomic Save with Rollback ---------------------------

    pub fn run_validation(
        &mut self,
        validator: &dyn CourseValidator,
    ) -> (Vec<Problem>, Vec<Problem>) {
        if is_native_in_memory_validator(validator) {
            let res = NativeCourseValidator
                .validate_and_lint_bundle(&self.bundle, self.course_dir.as_deref());
            let (errors, warnings) = partition_problems(&res.problems);
            self.last_problems = res.problems;
            self.problems_revision = self.problems_revision.wrapping_add(1);
            return (errors, warnings);
        }
        if let (Some(v), Some(lints)) = (
            validator.validate_bundle_in_memory(&self.bundle),
            validator.lint_bundle_in_memory(&self.bundle, self.course_dir.as_deref()),
        ) {
            let mut all = v.problems;
            all.extend(lints);
            let (errors, warnings) = partition_problems(&all);
            self.last_problems = all;
            self.problems_revision = self.problems_revision.wrapping_add(1);
            return (errors, warnings);
        }
        let Some(dir) = &self.course_dir else {
            return (Vec::new(), Vec::new());
        };
        let (v, lints) = if let Ok(tmp) = tempfile::Builder::new().prefix(".turna-val-").tempdir() {
            if write_files_to_dir_fast(&self.bundle, tmp.path()).is_ok() {
                (validator.validate(tmp.path()), validator.lint(tmp.path()))
            } else {
                (validator.validate(dir), validator.lint(dir))
            }
        } else {
            (validator.validate(dir), validator.lint(dir))
        };
        let mut all = v.problems;
        all.extend(lints);
        let (errors, warnings) = partition_problems(&all);
        self.last_problems = all;
        self.problems_revision = self.problems_revision.wrapping_add(1);
        (errors, warnings)
    }

    /// Persist the in-memory course atomically with validation & rollback:
    /// 1. Fast-path in-memory validation (+ lint on native path) BEFORE writing anything to disk.
    /// 2. Stage changed JSON files (incremental on native path, full dir on CLI/custom path) into
    ///    a same-volume temp dir (`.turna-save-*`).
    /// 3. Run `validator.validate(tmp_dir)` if not validated in-memory.
    /// 4. If invalid: restore `self.bundle` from `saved_snapshot`, clean up temp dir, return errors.
    /// 5. If valid: backup overwritten/removed JSON into `.turna-backup/<timestamp-us>/` (keep 20),
    ///    swap atomically, and update `saved_snapshot` incrementally.
    /// 6. If mid-swap fails: attempt repair from `saved_snapshot`.
    pub fn save_with_validator(&mut self, validator: &dyn CourseValidator) -> SaveResult {
        let Some(course_dir) = self.course_dir.clone() else {
            return SaveResult {
                ok: false,
                errors: Vec::new(),
                warnings: Vec::new(),
                message: "未加载课程目录".to_string(),
            };
        };

        // Project section shells once before validation & dirty diffing (avoids double projection/clone).
        io::project_section_shells(&mut self.bundle.index, &self.bundle.sections);

        // Native fast-path: validate first and only run lint (sharing ID sets) if validation
        // succeeds, followed by incremental dirty-file backup, staging, swap, and snapshot update.
        if is_native_in_memory_validator(validator) {
            let (val, lint_problems) =
                NativeCourseValidator.validate_then_lint_if_ok(&self.bundle, Some(&course_dir));
            if !val.ok {
                restore_bundle_incrementally(&mut self.bundle, &self.saved_snapshot);
                self.revision = self.saved_revision;
                self.bump_all_domain_revisions();
                let errors: Vec<Problem> = val
                    .problems
                    .into_iter()
                    .filter(|p| p.level == ProblemLevel::Error)
                    .collect();
                self.last_problems = errors.clone();
                self.problems_revision = self.problems_revision.wrapping_add(1);
                let msg = format!("校验失败，已回滚（{} 个错误）", errors.len());
                return SaveResult {
                    ok: false,
                    errors,
                    warnings: Vec::new(),
                    message: msg,
                };
            }

            let dirty_plan = compute_dirty_files(&self.saved_snapshot, &self.bundle, &course_dir);
            if !dirty_plan.is_empty() {
                let tmp_dir = match tempfile::Builder::new()
                    .prefix(".turna-save-")
                    .tempdir_in(&course_dir)
                    .or_else(|_| tempfile::Builder::new().prefix(".turna-save-").tempdir())
                {
                    Ok(d) => d,
                    Err(e) => {
                        return SaveResult {
                            ok: false,
                            errors: Vec::new(),
                            warnings: Vec::new(),
                            message: format!("创建暂存目录失败: {e}"),
                        };
                    }
                };

                if let Err(e) =
                    write_changed_files_to_dir_fast(&self.bundle, &dirty_plan, tmp_dir.path())
                {
                    return SaveResult {
                        ok: false,
                        errors: Vec::new(),
                        warnings: Vec::new(),
                        message: format!("写入暂存文件失败: {e}"),
                    };
                }

                let ts = Local::now().format("%Y%m%d-%H%M%S-%6f").to_string();
                let backup_dir = course_dir.join(".turna-backup").join(ts);
                let backup_rels = dirty_plan.backup_rel_paths();
                if let Err(e) =
                    backup_selected_json_files(&course_dir, &backup_dir, &backup_rels, 20)
                {
                    return SaveResult {
                        ok: false,
                        errors: Vec::new(),
                        warnings: Vec::new(),
                        message: format!("创建保存前备份失败，已中止写盘: {e}"),
                    };
                }

                if let Err(e) = replace_changed_course_files(
                    tmp_dir.path(),
                    &course_dir,
                    &dirty_plan.removed_files,
                ) {
                    let _ = repair_course_dir_from_snapshot(&self.saved_snapshot, &course_dir);
                    return SaveResult {
                        ok: false,
                        errors: Vec::new(),
                        warnings: Vec::new(),
                        message: format!("替换课程文件失败（已尝试从快照恢复）: {e}"),
                    };
                }

                update_saved_snapshot_incrementally(
                    &mut self.saved_snapshot,
                    &self.bundle,
                    &dirty_plan,
                );
            }
            self.saved_revision = self.revision;

            let mut all_problems = val.problems;
            all_problems.extend(lint_problems);
            let warnings: Vec<Problem> = all_problems
                .iter()
                .filter(|p| p.level == ProblemLevel::Warning)
                .cloned()
                .collect();
            self.last_problems = all_problems;
            self.problems_revision = self.problems_revision.wrapping_add(1);

            let msg = if warnings.is_empty() {
                "保存成功，校验通过".to_string()
            } else {
                format!("保存成功（{} 条 lint 提示）", warnings.len())
            };

            return SaveResult {
                ok: true,
                errors: Vec::new(),
                warnings,
                message: msg,
            };
        }

        // Non-native path (e.g. CourseCliValidator / custom validator): full staging so external
        // disk validators see a complete course directory.
        let in_mem_val = validator.validate_bundle_in_memory(&self.bundle);
        if let Some(ref validate) = in_mem_val {
            if !validate.ok {
                restore_bundle_incrementally(&mut self.bundle, &self.saved_snapshot);
                self.revision = self.saved_revision;
                self.bump_all_domain_revisions();
                let errors: Vec<Problem> = validate
                    .problems
                    .iter()
                    .filter(|p| p.level == ProblemLevel::Error)
                    .cloned()
                    .collect();
                self.last_problems = errors.clone();
                self.problems_revision = self.problems_revision.wrapping_add(1);
                let msg = format!("校验失败，已回滚（{} 个错误）", errors.len());
                return SaveResult {
                    ok: false,
                    errors,
                    warnings: Vec::new(),
                    message: msg,
                };
            }
        }

        let tmp_dir = match tempfile::Builder::new()
            .prefix(".turna-save-")
            .tempdir_in(&course_dir)
            .or_else(|_| tempfile::Builder::new().prefix(".turna-save-").tempdir())
        {
            Ok(d) => d,
            Err(e) => {
                return SaveResult {
                    ok: false,
                    errors: Vec::new(),
                    warnings: Vec::new(),
                    message: format!("创建暂存目录失败: {e}"),
                };
            }
        };

        if let Err(e) = write_files_to_dir_fast(&self.bundle, tmp_dir.path()) {
            return SaveResult {
                ok: false,
                errors: Vec::new(),
                warnings: Vec::new(),
                message: format!("写入暂存文件失败: {e}"),
            };
        }

        if in_mem_val.is_none() {
            let validate = validator.validate(tmp_dir.path());
            if !validate.ok {
                restore_bundle_incrementally(&mut self.bundle, &self.saved_snapshot);
                self.revision = self.saved_revision;
                self.bump_all_domain_revisions();
                let errors: Vec<Problem> = validate
                    .problems
                    .into_iter()
                    .filter(|p| p.level == ProblemLevel::Error)
                    .collect();
                self.last_problems = errors.clone();
                self.problems_revision = self.problems_revision.wrapping_add(1);
                let msg = format!("校验失败，已回滚（{} 个错误）", errors.len());
                return SaveResult {
                    ok: false,
                    errors,
                    warnings: Vec::new(),
                    message: msg,
                };
            }
        }

        let dirty_plan = compute_dirty_files(&self.saved_snapshot, &self.bundle, &course_dir);
        if !dirty_plan.is_empty() {
            // Mandatory backup before swapping (microsecond precision prevents same-second overwrite).
            // Mirrors `course_io.py:264`: abort swap if backup fails so existing disk state stays safe.
            let ts = Local::now().format("%Y%m%d-%H%M%S-%6f").to_string();
            let backup_dir = course_dir.join(".turna-backup").join(ts);
            if let Err(e) = backup_json_files(&course_dir, &backup_dir, 20) {
                return SaveResult {
                    ok: false,
                    errors: Vec::new(),
                    warnings: Vec::new(),
                    message: format!("创建保存前备份失败，已中止写盘: {e}"),
                };
            }

            if let Err(e) = replace_course_files_with(tmp_dir.path(), &course_dir) {
                let _ = repair_course_dir_from_snapshot(&self.saved_snapshot, &course_dir);
                return SaveResult {
                    ok: false,
                    errors: Vec::new(),
                    warnings: Vec::new(),
                    message: format!("替换课程文件失败（已尝试从快照恢复）: {e}"),
                };
            }

            update_saved_snapshot_incrementally(
                &mut self.saved_snapshot,
                &self.bundle,
                &dirty_plan,
            );
        }
        self.saved_revision = self.revision;

        let lint_problems = validator
            .lint_bundle_in_memory(&self.bundle, Some(&course_dir))
            .unwrap_or_else(|| validator.lint(&course_dir));
        let warnings: Vec<Problem> = lint_problems
            .iter()
            .filter(|p| p.level == ProblemLevel::Warning)
            .cloned()
            .collect();
        self.last_problems = lint_problems;
        self.problems_revision = self.problems_revision.wrapping_add(1);

        let msg = if warnings.is_empty() {
            "保存成功，校验通过".to_string()
        } else {
            format!("保存成功（{} 条 lint 提示）", warnings.len())
        };

        SaveResult {
            ok: true,
            errors: Vec::new(),
            warnings,
            message: msg,
        }
    }

    /// Add a new lesson initialized from a preset id into the target unit.
    pub fn add_lesson_from_preset(
        &mut self,
        section_id: &str,
        unit_id: &str,
        preset_id: &str,
        custom_name: Option<&str>,
    ) -> Option<String> {
        let first_word_id = self
            .bundle
            .vocab
            .first()
            .map(|v| (v.id.as_str(), v.term.as_str(), v.translation.as_str()));
        let lesson =
            crate::presets::build_preset_lesson_with_vocab(preset_id, custom_name, first_word_id)?;
        let lid = lesson.id.clone();
        let prev_rev = self.revision;
        let u = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))?;
        let idx = u.lessons.len();
        u.lessons.push(lesson);
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::RemoveLesson {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
                idx,
            },
        );
        Some(lid)
    }

    /// Apply a preset's template & skeleton content onto an existing lesson (preserves ID).
    pub fn apply_preset_to_lesson(
        &mut self,
        section_id: &str,
        unit_id: &str,
        lesson_id: &str,
        preset_id: &str,
    ) -> bool {
        let first_word = self
            .bundle
            .vocab
            .first()
            .map(|v| (v.id.clone(), v.term.clone(), v.translation.clone()));
        let Some(lesson) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
            .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
        else {
            return false;
        };
        let before_lesson = lesson.clone();
        let applied = crate::presets::apply_preset_to_lesson_with_vocab(
            lesson,
            preset_id,
            first_word
                .as_ref()
                .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str())),
        );
        if applied {
            let prev_rev = self.revision;
            self.mark_structure_mutated();
            self.push_record(
                prev_rev,
                UndoPayload::LessonReplace {
                    section_id: section_id.to_string(),
                    unit_id: unit_id.to_string(),
                    lesson_id: lesson_id.to_string(),
                    lesson: Box::new(before_lesson),
                },
            );
        }
        applied
    }

    /// Batch-delete lessons by `(section_id, unit_id, lesson_id)` tuples in one Undo step.
    pub fn delete_lessons_batch(&mut self, targets: &[(String, String, String)]) -> usize {
        if targets.is_empty() {
            return 0;
        }
        let mut grouped: HashMap<(&str, &str), HashSet<&str>> = HashMap::new();
        for (sid, uid, lid) in targets {
            grouped
                .entry((sid.as_str(), uid.as_str()))
                .or_default()
                .insert(lid.as_str());
        }
        let before = self.bundle.clone();
        let mut removed = 0usize;
        for sec in &mut self.bundle.sections {
            for unit in &mut sec.units {
                if let Some(lids) = grouped.get(&(sec.id.as_str(), unit.id.as_str())) {
                    let before_len = unit.lessons.len();
                    unit.lessons.retain(|l| !lids.contains(l.id.as_str()));
                    removed += before_len - unit.lessons.len();
                }
            }
        }
        if removed > 0 {
            let prev_rev = self.revision;
            self.mark_structure_mutated();
            self.push_record(prev_rev, UndoPayload::Full(Box::new(before)));
        }
        removed
    }

    /// Add a new lesson with custom initial content JSON (used by FunctionalLessonWizard / NewLessonDialog).
    pub fn add_lesson_with_content(
        &mut self,
        section_id: &str,
        unit_id: &str,
        name: impl Into<String>,
        template: TemplateType,
        content: serde_json::Value,
    ) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        let u_idx = self.bundle.sections[sec_idx]
            .units
            .iter()
            .position(|u| u.id == unit_id)?;
        let prev_rev = self.revision;
        let id = CourseBundle::next_short_id("l");
        let content_map = match content {
            serde_json::Value::Object(m) => m,
            _ => template.default_content(),
        };
        let idx = self.bundle.sections[sec_idx].units[u_idx].lessons.len();
        self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .push(Lesson {
                id: id.clone(),
                name: name.into(),
                description: String::new(),
                lesson_type: Some(template.default_lesson_type().to_string()),
                template: Some(template.as_str().to_string()),
                prerequisite_lesson_ids: Vec::new(),
                content: content_map,
                extra: Default::default(),
            });
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::RemoveLesson {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
                idx,
            },
        );
        Some(id)
    }

    /// Move a lesson across units/sections (or reposition inside same unit) at optional `target_index`.
    pub fn reparent_lesson_at(
        &mut self,
        from_sec: &str,
        from_unit: &str,
        lesson_id: &str,
        to_sec: &str,
        to_unit: &str,
        target_index: Option<usize>,
    ) -> bool {
        let Some(fs) = self.bundle.sections.iter().position(|s| s.id == from_sec) else {
            return false;
        };
        let Some(fu) = self.bundle.sections[fs]
            .units
            .iter()
            .position(|u| u.id == from_unit)
        else {
            return false;
        };
        let Some(fl) = self.bundle.sections[fs].units[fu]
            .lessons
            .iter()
            .position(|l| l.id == lesson_id)
        else {
            return false;
        };
        let Some(ts) = self.bundle.sections.iter().position(|s| s.id == to_sec) else {
            return false;
        };
        let Some(tu) = self.bundle.sections[ts]
            .units
            .iter()
            .position(|u| u.id == to_unit)
        else {
            return false;
        };
        if fs == ts && fu == tu {
            let Some(mut idx) = target_index else {
                return false;
            };
            let len = self.bundle.sections[fs].units[fu].lessons.len();
            idx = idx.min(len.saturating_sub(1));
            if idx == fl {
                return false;
            }
            self.push_undo();
            let lesson = self.bundle.sections[fs].units[fu].lessons.remove(fl);
            self.bundle.sections[fs].units[fu].lessons.insert(idx, lesson);
            return true;
        }
        self.push_undo();
        let lesson = self.bundle.sections[fs].units[fu].lessons.remove(fl);
        let target_lessons = &mut self.bundle.sections[ts].units[tu].lessons;
        let idx = target_index.map(|i| i.min(target_lessons.len())).unwrap_or(target_lessons.len());
        target_lessons.insert(idx, lesson);
        true
    }

    /// Move a lesson across units/sections (reparent to end) in one Undo step.
    pub fn reparent_lesson(
        &mut self,
        from_sec: &str,
        from_unit: &str,
        lesson_id: &str,
        to_sec: &str,
        to_unit: &str,
    ) -> bool {
        if from_sec == to_sec && from_unit == to_unit {
            return false;
        }
        self.reparent_lesson_at(from_sec, from_unit, lesson_id, to_sec, to_unit, None)
    }

    /// Batch-move multiple lessons into `(to_sec, to_unit)` in one Undo step.
    pub fn move_lessons_batch(
        &mut self,
        targets: &[(String, String, String)],
        to_sec: &str,
        to_unit: &str,
    ) -> usize {
        if targets.is_empty() {
            return 0;
        }
        let Some((dest_s, dest_u)) = self
            .bundle
            .sections
            .iter()
            .enumerate()
            .find_map(|(si, s)| {
                (s.id == to_sec).then(|| {
                    s.units
                        .iter()
                        .position(|u| u.id == to_unit)
                        .map(|ui| (si, ui))
                })?
            })
        else {
            return 0;
        };
        let mut grouped: HashMap<(&str, &str), Vec<(usize, &str)>> = HashMap::new();
        for (order, (sid, uid, lid)) in targets.iter().enumerate() {
            if sid == to_sec && uid == to_unit {
                continue;
            }
            grouped
                .entry((sid.as_str(), uid.as_str()))
                .or_default()
                .push((order, lid.as_str()));
        }
        if grouped.is_empty() {
            return 0;
        }
        let before = self.bundle.clone();
        let mut extracted: Vec<(usize, Lesson)> = Vec::new();
        for sec in &mut self.bundle.sections {
            for unit in &mut sec.units {
                if let Some(items) = grouped.get(&(sec.id.as_str(), unit.id.as_str())) {
                    let mut order_by_lid: HashMap<&str, usize> =
                        HashMap::with_capacity(items.len());
                    for &(ord, lid) in items {
                        order_by_lid.entry(lid).or_insert(ord);
                    }
                    let mut kept = Vec::with_capacity(unit.lessons.len());
                    for lesson in unit.lessons.drain(..) {
                        if let Some(&ord) = order_by_lid.get(lesson.id.as_str()) {
                            extracted.push((ord, lesson));
                        } else {
                            kept.push(lesson);
                        }
                    }
                    unit.lessons = kept;
                }
            }
        }
        let moved = extracted.len();
        if moved > 0 {
            extracted.sort_by_key(|(ord, _)| *ord);
            self.bundle.sections[dest_s].units[dest_u]
                .lessons
                .extend(extracted.into_iter().map(|(_, l)| l));
            let prev_rev = self.revision;
            self.mark_structure_mutated();
            self.push_record(prev_rev, UndoPayload::Full(Box::new(before)));
        }
        moved
    }

    /// Move a unit to another section (or reposition within same section) at optional `target_index`.
    pub fn reparent_unit_at(
        &mut self,
        from_sec: &str,
        unit_id: &str,
        to_sec: &str,
        target_index: Option<usize>,
    ) -> bool {
        let Some(fs) = self.bundle.sections.iter().position(|s| s.id == from_sec) else {
            return false;
        };
        let Some(fu) = self.bundle.sections[fs]
            .units
            .iter()
            .position(|u| u.id == unit_id)
        else {
            return false;
        };
        let Some(ts) = self.bundle.sections.iter().position(|s| s.id == to_sec) else {
            return false;
        };
        if fs == ts {
            let Some(mut idx) = target_index else {
                return false;
            };
            let len = self.bundle.sections[fs].units.len();
            idx = idx.min(len.saturating_sub(1));
            if idx == fu {
                return false;
            }
            self.push_undo();
            let unit = self.bundle.sections[fs].units.remove(fu);
            self.bundle.sections[fs].units.insert(idx, unit);
            return true;
        }
        self.push_undo();
        let unit = self.bundle.sections[fs].units.remove(fu);
        let target_units = &mut self.bundle.sections[ts].units;
        let idx = target_index.map(|i| i.min(target_units.len())).unwrap_or(target_units.len());
        target_units.insert(idx, unit);
        true
    }

    /// Move a unit to another section (reparent to end) in one Undo step.
    pub fn reparent_unit(&mut self, from_sec: &str, unit_id: &str, to_sec: &str) -> bool {
        if from_sec == to_sec {
            return false;
        }
        self.reparent_unit_at(from_sec, unit_id, to_sec, None)
    }

    pub fn rename_section(&mut self, section_id: &str, new_name: impl Into<String>) -> bool {
        let new_name = new_name.into();
        let Some(sec) = self.bundle.sections.iter_mut().find(|s| s.id == section_id) else {
            return false;
        };
        if sec.name == new_name {
            return false;
        }
        let prev_name = std::mem::replace(&mut sec.name, new_name.clone());
        if let Some(sh) = self
            .bundle
            .index
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
        {
            sh.name = new_name;
        }
        let prev_rev = self.revision;
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::SectionRename {
                section_id: section_id.to_string(),
                name: prev_name,
            },
        );
        true
    }

    pub fn rename_unit(
        &mut self,
        section_id: &str,
        unit_id: &str,
        new_name: impl Into<String>,
    ) -> bool {
        let new_name = new_name.into();
        let Some(u) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
        else {
            return false;
        };
        if u.name == new_name {
            return false;
        }
        let prev_name = std::mem::replace(&mut u.name, new_name);
        let prev_rev = self.revision;
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::UnitRename {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
                name: prev_name,
            },
        );
        true
    }

    pub fn rename_lesson(
        &mut self,
        section_id: &str,
        unit_id: &str,
        lesson_id: &str,
        new_name: impl Into<String>,
    ) -> bool {
        let new_name = new_name.into();
        let Some(l) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
            .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
        else {
            return false;
        };
        if l.name == new_name {
            return false;
        }
        let prev_name = std::mem::replace(&mut l.name, new_name);
        let prev_rev = self.revision;
        self.mark_structure_mutated();
        self.push_record(
            prev_rev,
            UndoPayload::LessonRename {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
                lesson_id: lesson_id.to_string(),
                name: prev_name,
            },
        );
        true
    }

    /// Batch-clone lessons with deep ID regeneration in one Undo step.
    pub fn clone_lessons_batch(&mut self, targets: &[(String, String, String)]) -> usize {
        if targets.is_empty() {
            return 0;
        }
        let mut grouped: HashMap<(&str, &str), Vec<&str>> = HashMap::new();
        for (sid, uid, lid) in targets {
            grouped
                .entry((sid.as_str(), uid.as_str()))
                .or_default()
                .push(lid.as_str());
        }
        let before = self.bundle.clone();
        let mut cloned_count = 0usize;
        for sec in &mut self.bundle.sections {
            for unit in &mut sec.units {
                if let Some(lids) = grouped.get(&(sec.id.as_str(), unit.id.as_str())) {
                    for lid in lids {
                        if let Some(pos) = unit.lessons.iter().position(|l| l.id == *lid) {
                            let orig = &unit.lessons[pos];
                            let copy =
                                orig.clone_with_fresh_ids(Some(format!("{} (副本)", orig.name)));
                            unit.lessons.insert(pos + 1, copy);
                            cloned_count += 1;
                        }
                    }
                }
            }
        }
        if cloned_count > 0 {
            let prev_rev = self.revision;
            self.mark_structure_mutated();
            self.push_record(prev_rev, UndoPayload::Full(Box::new(before)));
        }
        cloned_count
    }

    /// Batch-apply a preset to multiple lessons in one Undo step.
    pub fn apply_preset_batch(
        &mut self,
        targets: &[(String, String, String)],
        preset_id: &str,
    ) -> usize {
        if targets.is_empty() {
            return 0;
        }
        let mut grouped: HashMap<(&str, &str), HashSet<&str>> = HashMap::new();
        for (sid, uid, lid) in targets {
            grouped
                .entry((sid.as_str(), uid.as_str()))
                .or_default()
                .insert(lid.as_str());
        }
        let first_word = self
            .bundle
            .vocab
            .first()
            .map(|v| (v.id.clone(), v.term.clone(), v.translation.clone()));
        let first_word_ref = first_word
            .as_ref()
            .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()));
        let before = self.bundle.clone();
        let mut applied = 0usize;
        for sec in &mut self.bundle.sections {
            for unit in &mut sec.units {
                if let Some(lids) = grouped.get(&(sec.id.as_str(), unit.id.as_str())) {
                    for lesson in &mut unit.lessons {
                        if lids.contains(lesson.id.as_str())
                            && crate::presets::apply_preset_to_lesson_with_vocab(
                                lesson,
                                preset_id,
                                first_word_ref,
                            )
                        {
                            applied += 1;
                        }
                    }
                }
            }
        }
        if applied > 0 {
            let prev_rev = self.revision;
            self.mark_structure_mutated();
            self.push_record(prev_rev, UndoPayload::Full(Box::new(before)));
        }
        applied
    }

    /// Locate `(section_id, unit_id, lesson_id)` from a validation/lint path string using
    /// structured path parsing (`section:<id>/unit:<id>/lesson:<id>`) first, then exact token match.
    pub fn locate_node_by_path(
        &self,
        path: &str,
    ) -> Option<(String, Option<String>, Option<String>)> {
        static LOCATE_RE: OnceLock<Regex> = OnceLock::new();
        let re = LOCATE_RE.get_or_init(|| {
            Regex::new(
                r"section:(?P<section>[^\s/]+)(?:/unit:(?P<unit>[^\s/]+))?(?:/lesson:(?P<lesson>[^\s/]+))?",
            )
            .expect("valid locate regex")
        });
        if let Some(caps) = re.captures(path) {
            let sid = caps.name("section").map(|m| m.as_str().to_string());
            let uid = caps.name("unit").map(|m| m.as_str().to_string());
            let lid = caps.name("lesson").map(|m| m.as_str().to_string());
            if let Some(sec_id) = sid {
                if self.bundle.sections.iter().any(|s| s.id == sec_id) {
                    return Some((sec_id, uid, lid));
                }
            }
        }

        // Token-bounded exact ID matching (avoids `l1` falsely matching `l10`).
        let tokens: HashSet<&str> = path
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .filter(|t| !t.is_empty())
            .collect();
        let sec_file_stem = path
            .find("sections/")
            .and_then(|pos| path[pos + "sections/".len()..].split(".json").next())
            .filter(|s| !s.is_empty());

        for s in &self.bundle.sections {
            for u in &s.units {
                for l in &u.lessons {
                    if !l.id.is_empty() && tokens.contains(l.id.as_str()) {
                        return Some((s.id.clone(), Some(u.id.clone()), Some(l.id.clone())));
                    }
                }
                if !u.id.is_empty() && tokens.contains(u.id.as_str()) {
                    return Some((s.id.clone(), Some(u.id.clone()), None));
                }
            }
            if !s.id.is_empty()
                && (tokens.contains(s.id.as_str()) || sec_file_stem == Some(s.id.as_str()))
            {
                return Some((s.id.clone(), None, None));
            }
        }
        None
    }
}

/// Convert engineering validation/lint messages into teacher-friendly Chinese sentences.
/// Mirrors `tool/gui/src/backend/error_mapper.py:humanize_problem`.
pub fn humanize_problem(problem: &Problem) -> String {
    let low = problem.message.to_lowercase();
    if low.contains("duplicate lesson id") {
        return "有两节课用了相同的编号，请删掉重复的那节重新新增。".to_string();
    }
    if low.contains("duplicate") && low.contains("id") {
        return "有重复的编号，请检查是否有两节课/词用了相同的编号。".to_string();
    }
    if low.contains("missing expressionid") {
        return "这道题引用了不存在的表达，请重新选择。".to_string();
    }
    if low.contains("dangling") || low.contains("missing wordid") || low.contains("references missing") {
        return "这道题引用了不存在的词或资源，请从资源库重新选择。".to_string();
    }
    if low.contains("listening") && low.contains("audioasset") {
        return "听力课的这道题还没有音频文件。".to_string();
    }
    if low.contains("scale") || low.contains("too many") || low.contains("exceeds max") {
        return "数量超出上限，一个单元最多 40 节课，一个章节最多 60 个单元。".to_string();
    }
    problem.message.clone()
}
