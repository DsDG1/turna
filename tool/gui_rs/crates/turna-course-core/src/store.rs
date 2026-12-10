//! Stateful course working copy with Undo/Redo, node CRUD, and atomic save.
//!
//! Mirrors `tool/gui/src/backend/course_adapter.py`, `error_mapper.py`, and `application/commands/`.

use std::path::{Path, PathBuf};

use chrono::Local;
use regex::Regex;

use crate::io::{
    self, backup_json_files, load_course, repair_course_dir_from_snapshot,
    replace_course_files_with, write_files_to_dir, CourseError,
};
use crate::model::{CourseBundle, Lesson, Section, SectionShell, Unit};
use crate::schema::TemplateType;
use crate::validator::{CourseValidator, Problem, ProblemLevel};

#[derive(Debug, Clone)]
pub struct SaveResult {
    pub ok: bool,
    pub errors: Vec<Problem>,
    pub warnings: Vec<Problem>,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct CourseStore {
    pub course_dir: Option<PathBuf>,
    pub bundle: CourseBundle,
    saved_snapshot: CourseBundle,
    undo_stack: Vec<CourseBundle>,
    redo_stack: Vec<CourseBundle>,
    pub max_undo: usize,
    pub last_problems: Vec<Problem>,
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
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_undo: 100,
            last_problems: Vec::new(),
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.course_dir.is_some()
    }

    pub fn is_dirty(&self) -> bool {
        self.is_loaded() && self.bundle != self.saved_snapshot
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
        self.saved_snapshot = bundle.clone();
        self.bundle = bundle;
        self.course_dir = Some(dir);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_problems.clear();
        Ok(())
    }

    /// Record the current state onto the Undo stack before a mutation.
    pub fn push_undo(&mut self) {
        self.undo_stack.push(self.bundle.clone());
        if self.undo_stack.len() > self.max_undo {
            let overflow = self.undo_stack.len() - self.max_undo;
            self.undo_stack.drain(0..overflow);
        }
        self.redo_stack.clear();
    }

    /// Push a pre-mutation snapshot only if `self.bundle` actually changed compared to `before`.
    pub fn push_undo_if_changed(&mut self, before: CourseBundle) -> bool {
        if self.bundle == before {
            return false;
        }
        self.undo_stack.push(before);
        if self.undo_stack.len() > self.max_undo {
            let overflow = self.undo_stack.len() - self.max_undo;
            self.undo_stack.drain(0..overflow);
        }
        self.redo_stack.clear();
        true
    }

    pub fn saved_snapshot(&self) -> &CourseBundle {
        &self.saved_snapshot
    }

    pub fn undo(&mut self) -> bool {
        if let Some(prev) = self.undo_stack.pop() {
            self.redo_stack.push(self.bundle.clone());
            self.bundle = prev;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack.push(self.bundle.clone());
            self.bundle = next;
            true
        } else {
            false
        }
    }

    // --- Section / Unit / Lesson CRUD -------------------------------------

    pub fn add_section(&mut self, name: impl Into<String>, level: Option<String>) -> String {
        self.push_undo();
        let id = CourseBundle::next_short_id("sec");
        let name = name.into();
        let file = format!("sections/{id}.json");
        self.bundle.index.sections.push(SectionShell {
            id: id.clone(),
            name: name.clone(),
            description: String::new(),
            level: level.clone(),
            prerequisite_section_ids: Some(Vec::new()),
            file,
            extra: Default::default(),
        });
        self.bundle.sections.push(Section {
            id: id.clone(),
            name,
            description: String::new(),
            level,
            prerequisite_section_ids: Some(Vec::new()),
            units: Vec::new(),
            extra: Default::default(),
        });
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
        self.push_undo();
        self.bundle.sections.remove(pos);
        self.bundle.index.sections.retain(|s| s.id != section_id);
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
        self.push_undo();
        let sec = self.bundle.sections.remove(pos);
        self.bundle.sections.insert(target, sec);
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
        }
        true
    }

    /// Deep-clone a section with a fresh section ID, unit IDs, and lesson IDs.
    pub fn clone_section(&mut self, section_id: &str) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        self.push_undo();
        let orig = self.bundle.sections[sec_idx].clone();
        let new_id = CourseBundle::next_short_id("sec");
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
        self.bundle.sections.insert(sec_idx + 1, cloned);
        let shell = SectionShell {
            id: new_id.clone(),
            name: new_name,
            description: orig.description,
            level: orig.level,
            prerequisite_section_ids: Some(Vec::new()),
            file: format!("sections/{new_id}.json"),
            extra: Default::default(),
        };
        if let Some(sh_pos) = self
            .bundle
            .index
            .sections
            .iter()
            .position(|s| s.id == section_id)
        {
            self.bundle.index.sections.insert(sh_pos + 1, shell);
        } else {
            self.bundle.index.sections.push(shell);
        }
        Some(new_id)
    }

    pub fn add_unit(&mut self, section_id: &str, name: impl Into<String>) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        self.push_undo();
        let id = CourseBundle::next_short_id("u");
        self.bundle.sections[sec_idx].units.push(Unit {
            id: id.clone(),
            name: name.into(),
            description: String::new(),
            prerequisite_unit_ids: Some(Vec::new()),
            lessons: Vec::new(),
            extra: Default::default(),
        });
        Some(id)
    }

    /// Deep-clone a unit with fresh unit and lesson structural IDs and cleared prerequisites.
    pub fn clone_unit(&mut self, section_id: &str, unit_id: &str) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        let u_idx = self.bundle.sections[sec_idx]
            .units
            .iter()
            .position(|u| u.id == unit_id)?;
        self.push_undo();
        let orig = &self.bundle.sections[sec_idx].units[u_idx];
        let cloned = orig.clone_with_fresh_ids(Some(format!("{} (副本)", orig.name)));
        let new_id = cloned.id.clone();
        self.bundle.sections[sec_idx].units.insert(u_idx + 1, cloned);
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
        self.push_undo();
        self.bundle.sections[sec_idx].units.remove(u_idx);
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
        self.push_undo();
        let unit = self.bundle.sections[sec_idx].units.remove(pos);
        self.bundle.sections[sec_idx]
            .units
            .insert(target as usize, unit);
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
        self.push_undo();
        let id = CourseBundle::next_short_id("l");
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
        self.push_undo();
        let orig = &self.bundle.sections[sec_idx].units[u_idx].lessons[l_idx];
        let cloned = orig.clone_with_fresh_ids(Some(format!("{} (副本)", orig.name)));
        let new_id = cloned.id.clone();
        self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .insert(l_idx + 1, cloned);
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
        self.push_undo();
        self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .remove(l_idx);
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
        self.push_undo();
        let lesson = self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .remove(pos);
        self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .insert(target as usize, lesson);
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
        let before = self.bundle.clone();
        self.bundle.sections[pos] = updated;
        io::project_section_shells(&mut self.bundle.index, &self.bundle.sections);
        self.push_undo_if_changed(before);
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
        let before = self.bundle.clone();
        let Some(unit) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
        else {
            return Ok(false);
        };
        *unit = updated;
        self.push_undo_if_changed(before);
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
        let before = self.bundle.clone();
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
        *lesson = updated;
        self.push_undo_if_changed(before);
        Ok(true)
    }

    // --- Validation & Atomic Save with Rollback ---------------------------

    pub fn run_validation(
        &mut self,
        validator: &dyn CourseValidator,
    ) -> (Vec<Problem>, Vec<Problem>) {
        if let (Some(v), Some(lints)) = (
            validator.validate_bundle_in_memory(&self.bundle),
            validator.lint_bundle_in_memory(&self.bundle, self.course_dir.as_deref()),
        ) {
            let mut all = v.problems;
            all.extend(lints);
            let errors: Vec<Problem> = all
                .iter()
                .filter(|p| p.level == ProblemLevel::Error)
                .cloned()
                .collect();
            let warnings: Vec<Problem> = all
                .iter()
                .filter(|p| p.level == ProblemLevel::Warning)
                .cloned()
                .collect();
            self.last_problems = all;
            return (errors, warnings);
        }
        let Some(dir) = &self.course_dir else {
            return (Vec::new(), Vec::new());
        };
        let (v, lints) = if let Ok(tmp) = tempfile::Builder::new().prefix(".turna-val-").tempdir() {
            if write_files_to_dir(&self.bundle, tmp.path()).is_ok() {
                (validator.validate(tmp.path()), validator.lint(tmp.path()))
            } else {
                (validator.validate(dir), validator.lint(dir))
            }
        } else {
            (validator.validate(dir), validator.lint(dir))
        };
        let mut all = v.problems;
        all.extend(lints);
        let errors: Vec<Problem> = all
            .iter()
            .filter(|p| p.level == ProblemLevel::Error)
            .cloned()
            .collect();
        let warnings: Vec<Problem> = all
            .iter()
            .filter(|p| p.level == ProblemLevel::Warning)
            .cloned()
            .collect();
        self.last_problems = all;
        (errors, warnings)
    }

    /// Persist the in-memory course atomically with validation & rollback:
    /// 1. Stage all JSON files into a same-volume temp dir (`.turna-save-*`).
    /// 2. Run `validator.validate(tmp_dir)`.
    /// 3. If invalid: restore `self.bundle` from `saved_snapshot`, clean up temp dir, return errors.
    /// 4. If valid: backup existing JSON into `.turna-backup/<timestamp-us>/` (keep 20), swap atomically.
    /// 5. If mid-swap fails: attempt repair from `saved_snapshot`.
    /// 6. Run `validator.lint(course_dir)` for non-blocking warnings.
    pub fn save_with_validator(&mut self, validator: &dyn CourseValidator) -> SaveResult {
        let Some(course_dir) = self.course_dir.clone() else {
            return SaveResult {
                ok: false,
                errors: Vec::new(),
                warnings: Vec::new(),
                message: "未加载课程目录".to_string(),
            };
        };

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

        if let Err(e) = write_files_to_dir(&self.bundle, tmp_dir.path()) {
            return SaveResult {
                ok: false,
                errors: Vec::new(),
                warnings: Vec::new(),
                message: format!("写入暂存文件失败: {e}"),
            };
        }

        let validate = validator.validate(tmp_dir.path());
        if !validate.ok {
            self.bundle = self.saved_snapshot.clone();
            let errors: Vec<Problem> = validate
                .problems
                .into_iter()
                .filter(|p| p.level == ProblemLevel::Error)
                .collect();
            self.last_problems = errors.clone();
            let msg = format!("校验失败，已回滚（{} 个错误）", errors.len());
            return SaveResult {
                ok: false,
                errors,
                warnings: Vec::new(),
                message: msg,
            };
        }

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

        io::project_section_shells(&mut self.bundle.index, &self.bundle.sections);
        self.saved_snapshot = self.bundle.clone();

        let lint_problems = validator
            .lint_bundle_in_memory(&self.bundle, Some(&course_dir))
            .unwrap_or_else(|| validator.lint(&course_dir));
        let warnings: Vec<Problem> = lint_problems
            .iter()
            .filter(|p| p.level == ProblemLevel::Warning)
            .cloned()
            .collect();
        self.last_problems = lint_problems;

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
        let first_word_id = self.bundle.vocab.first().map(|v| (v.id.as_str(), v.term.as_str(), v.translation.as_str()));
        let lesson = crate::presets::build_preset_lesson_with_vocab(preset_id, custom_name, first_word_id)?;
        let lid = lesson.id.clone();
        let before = self.bundle.clone();
        let u = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))?;
        u.lessons.push(lesson);
        self.push_undo_if_changed(before);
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
        let before = self.bundle.clone();
        let applied = if let Some(lesson) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
            .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
        {
            crate::presets::apply_preset_to_lesson_with_vocab(
                lesson,
                preset_id,
                first_word
                    .as_ref()
                    .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str())),
            )
        } else {
            false
        };
        if applied {
            self.push_undo_if_changed(before);
        }
        applied
    }

    /// Batch-delete lessons by `(section_id, unit_id, lesson_id)` tuples in one Undo step.
    pub fn delete_lessons_batch(&mut self, targets: &[(String, String, String)]) -> usize {
        if targets.is_empty() {
            return 0;
        }
        let before = self.bundle.clone();
        let mut removed = 0usize;
        for (sid, uid, lid) in targets {
            if let Some(u) = self
                .bundle
                .sections
                .iter_mut()
                .find(|s| s.id == *sid)
                .and_then(|s| s.units.iter_mut().find(|u| u.id == *uid))
            {
                let before_len = u.lessons.len();
                u.lessons.retain(|l| l.id != *lid);
                removed += before_len - u.lessons.len();
            }
        }
        if removed > 0 {
            self.push_undo_if_changed(before);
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
        self.push_undo();
        let id = CourseBundle::next_short_id("l");
        let content_map = content
            .as_object()
            .cloned()
            .unwrap_or_else(|| template.default_content());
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
        let target_exists = self
            .bundle
            .sections
            .iter()
            .find(|s| s.id == to_sec)
            .and_then(|s| s.units.iter().find(|u| u.id == to_unit))
            .is_some();
        if !target_exists {
            return 0;
        }
        let before = self.bundle.clone();
        let mut extracted = Vec::new();
        for (sid, uid, lid) in targets {
            if sid == to_sec && uid == to_unit {
                continue;
            }
            if let Some(u) = self
                .bundle
                .sections
                .iter_mut()
                .find(|s| s.id == *sid)
                .and_then(|s| s.units.iter_mut().find(|u| u.id == *uid))
            {
                if let Some(pos) = u.lessons.iter().position(|l| l.id == *lid) {
                    extracted.push(u.lessons.remove(pos));
                }
            }
        }
        let moved = extracted.len();
        if moved > 0 {
            if let Some(dest) = self
                .bundle
                .sections
                .iter_mut()
                .find(|s| s.id == to_sec)
                .and_then(|s| s.units.iter_mut().find(|u| u.id == to_unit))
            {
                dest.lessons.extend(extracted);
            }
            self.push_undo_if_changed(before);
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
        self.push_undo();
        if let Some(sec) = self.bundle.sections.iter_mut().find(|s| s.id == section_id) {
            sec.name = new_name.clone();
        }
        if let Some(sh) = self
            .bundle
            .index
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
        {
            sh.name = new_name;
        }
        true
    }

    pub fn rename_unit(
        &mut self,
        section_id: &str,
        unit_id: &str,
        new_name: impl Into<String>,
    ) -> bool {
        let new_name = new_name.into();
        let exists = self
            .bundle
            .sections
            .iter()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
            .map(|u| u.name != new_name)
            .unwrap_or(false);
        if !exists {
            return false;
        }
        self.push_undo();
        if let Some(u) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
        {
            u.name = new_name;
            return true;
        }
        false
    }

    pub fn rename_lesson(
        &mut self,
        section_id: &str,
        unit_id: &str,
        lesson_id: &str,
        new_name: impl Into<String>,
    ) -> bool {
        let new_name = new_name.into();
        let exists = self
            .bundle
            .sections
            .iter()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
            .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
            .map(|l| l.name != new_name)
            .unwrap_or(false);
        if !exists {
            return false;
        }
        self.push_undo();
        if let Some(l) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
            .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
        {
            l.name = new_name;
            return true;
        }
        false
    }

    /// Batch-clone lessons with deep ID regeneration in one Undo step.
    pub fn clone_lessons_batch(&mut self, targets: &[(String, String, String)]) -> usize {
        if targets.is_empty() {
            return 0;
        }
        let before = self.bundle.clone();
        let mut cloned_count = 0usize;
        for (sid, uid, lid) in targets {
            if let Some(u) = self
                .bundle
                .sections
                .iter_mut()
                .find(|s| s.id == *sid)
                .and_then(|s| s.units.iter_mut().find(|u| u.id == *uid))
            {
                if let Some(pos) = u.lessons.iter().position(|l| l.id == *lid) {
                    let orig = &u.lessons[pos];
                    let copy = orig.clone_with_fresh_ids(Some(format!("{} (副本)", orig.name)));
                    u.lessons.insert(pos + 1, copy);
                    cloned_count += 1;
                }
            }
        }
        if cloned_count > 0 {
            self.push_undo_if_changed(before);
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
        let first_word = self
            .bundle
            .vocab
            .first()
            .map(|v| (v.id.clone(), v.term.clone(), v.translation.clone()));
        let before = self.bundle.clone();
        let mut applied = 0usize;
        for (sid, uid, lid) in targets {
            if let Some(lesson) = self
                .bundle
                .sections
                .iter_mut()
                .find(|s| s.id == *sid)
                .and_then(|s| s.units.iter_mut().find(|u| u.id == *uid))
                .and_then(|u| u.lessons.iter_mut().find(|l| l.id == *lid))
            {
                if crate::presets::apply_preset_to_lesson_with_vocab(
                    lesson,
                    preset_id,
                    first_word
                        .as_ref()
                        .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str())),
                ) {
                    applied += 1;
                }
            }
        }
        if applied > 0 {
            self.push_undo_if_changed(before);
        }
        applied
    }

    /// Locate `(section_id, unit_id, lesson_id)` from a validation/lint path string using
    /// structured path parsing (`section:<id>/unit:<id>/lesson:<id>`) first, then exact token match.
    pub fn locate_node_by_path(
        &self,
        path: &str,
    ) -> Option<(String, Option<String>, Option<String>)> {
        let re = Regex::new(
            r"section:(?P<section>[^\s/]+)(?:/unit:(?P<unit>[^\s/]+))?(?:/lesson:(?P<lesson>[^\s/]+))?",
        )
        .ok();
        if let Some(caps) = re.and_then(|r| r.captures(path)) {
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
        let tokens: Vec<&str> = path
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .filter(|t| !t.is_empty())
            .collect();

        for s in &self.bundle.sections {
            for u in &s.units {
                for l in &u.lessons {
                    if !l.id.is_empty() && tokens.contains(&l.id.as_str()) {
                        return Some((s.id.clone(), Some(u.id.clone()), Some(l.id.clone())));
                    }
                }
                if !u.id.is_empty() && tokens.contains(&u.id.as_str()) {
                    return Some((s.id.clone(), Some(u.id.clone()), None));
                }
            }
            if !s.id.is_empty()
                && (tokens.contains(&s.id.as_str())
                    || path.contains(&format!("sections/{}.json", s.id)))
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
