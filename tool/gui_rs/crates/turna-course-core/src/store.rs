//! Stateful course working copy with Undo/Redo, node CRUD, and atomic save.
//!
//! Mirrors `tool/gui/src/backend/course_adapter.py` + `application/commands/`.

use std::path::{Path, PathBuf};

use chrono::Local;

use crate::io::{
    self, backup_json_files, load_course, replace_course_files_with, write_files_to_dir,
    CourseError,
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

    /// Push a pre-mutation snapshot if `self.bundle` actually changed compared to `before`.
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

    pub fn delete_section(&mut self, section_id: &str) -> bool {
        let Some(pos) = self.bundle.sections.iter().position(|s| s.id == section_id) else {
            return false;
        };
        self.push_undo();
        self.bundle.sections.remove(pos);
        self.bundle.index.sections.retain(|s| s.id != section_id);
        true
    }

    pub fn move_section(&mut self, section_id: &str, delta: isize) -> bool {
        let Some(pos) = self.bundle.sections.iter().position(|s| s.id == section_id) else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target as usize >= self.bundle.sections.len() {
            return false;
        }
        let target = target as usize;
        self.push_undo();
        self.bundle.sections.swap(pos, target);
        if let (Some(i1), Some(i2)) = (
            self.bundle.index.sections.iter().position(|s| s.id == section_id),
            self.bundle
                .index
                .sections
                .iter()
                .position(|s| s.id == self.bundle.sections[pos].id),
        ) {
            self.bundle.index.sections.swap(i1, i2);
        }
        true
    }

    pub fn add_unit(&mut self, section_id: &str, name: impl Into<String>) -> Option<String> {
        let sec_idx = self.bundle.sections.iter().position(|s| s.id == section_id)?;
        self.push_undo();
        let id = CourseBundle::next_short_id("u");
        self.bundle.sections[sec_idx].units.push(Unit {
            id: id.clone(),
            name: name.into(),
            description: String::new(),
            lessons: Vec::new(),
            extra: Default::default(),
        });
        Some(id)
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

    pub fn move_unit(&mut self, section_id: &str, unit_id: &str, delta: isize) -> bool {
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
        self.bundle.sections[sec_idx]
            .units
            .swap(pos, target as usize);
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
                template: Some(template.as_str().to_string()),
                prerequisite_lesson_ids: Vec::new(),
                content: template.default_content(),
                extra: Default::default(),
            });
        Some(id)
    }

    pub fn clone_lesson(&mut self, section_id: &str, unit_id: &str, lesson_id: &str) -> Option<String> {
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
        let mut cloned = self.bundle.sections[sec_idx].units[u_idx].lessons[l_idx].clone();
        let new_id = CourseBundle::next_short_id("l");
        cloned.id = new_id.clone();
        cloned.name = format!("{} (副本)", cloned.name);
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

    pub fn move_lesson(
        &mut self,
        section_id: &str,
        unit_id: &str,
        lesson_id: &str,
        delta: isize,
    ) -> bool {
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
        self.bundle.sections[sec_idx].units[u_idx]
            .lessons
            .swap(pos, target as usize);
        true
    }

    // --- Validation & Atomic Save with Rollback ---------------------------

    pub fn run_validation(&mut self, validator: &dyn CourseValidator) -> (Vec<Problem>, Vec<Problem>) {
        let Some(dir) = &self.course_dir else {
            return (Vec::new(), Vec::new());
        };
        let v = validator.validate(dir);
        let lints = validator.lint(dir);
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
    /// 4. If valid: backup existing JSON into `.backups/<timestamp>/` (keep 20), swap files atomically.
    /// 5. Run `validator.lint(course_dir)` for non-blocking warnings.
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

        io::project_section_shells(&mut self.bundle.index, &self.bundle.sections);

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
            // Rollback in-memory state to last known good snapshot!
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

        // Best-effort backup before swapping.
        let ts = Local::now().format("%Y%m%d-%H%M%S").to_string();
        let backup_dir = course_dir.join(".backups").join(ts);
        let _ = backup_json_files(&course_dir, &backup_dir, 20);

        if let Err(e) = replace_course_files_with(tmp_dir.path(), &course_dir) {
            return SaveResult {
                ok: false,
                errors: Vec::new(),
                warnings: Vec::new(),
                message: format!("替换课程文件失败: {e}"),
            };
        }

        self.saved_snapshot = self.bundle.clone();

        let lint_problems = validator.lint(&course_dir);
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
        let lesson = crate::presets::build_preset_lesson(preset_id, custom_name)?;
        let lid = lesson.id.clone();
        self.push_undo();
        if let Some(u) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
        {
            u.lessons.push(lesson);
            return Some(lid);
        }
        self.undo();
        None
    }

    /// Apply a preset's template & skeleton content onto an existing lesson (preserves ID).
    pub fn apply_preset_to_lesson(
        &mut self,
        section_id: &str,
        unit_id: &str,
        lesson_id: &str,
        preset_id: &str,
    ) -> bool {
        self.push_undo();
        if let Some(lesson) = self
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
            .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
        {
            if crate::presets::apply_preset_to_lesson(lesson, preset_id) {
                return true;
            }
        }
        self.undo();
        false
    }

    /// Batch-delete lessons by `(section_id, unit_id, lesson_id)` tuples in one Undo step.
    pub fn delete_lessons_batch(&mut self, targets: &[(String, String, String)]) -> usize {
        if targets.is_empty() {
            return 0;
        }
        self.push_undo();
        let mut removed = 0usize;
        for (sid, uid, lid) in targets {
            if let Some(u) = self
                .bundle
                .sections
                .iter_mut()
                .find(|s| s.id == *sid)
                .and_then(|s| s.units.iter_mut().find(|u| u.id == *uid))
            {
                let before = u.lessons.len();
                u.lessons.retain(|l| l.id != *lid);
                removed += before - u.lessons.len();
            }
        }
        if removed == 0 {
            self.undo();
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
                template: Some(template.as_str().to_string()),
                prerequisite_lesson_ids: Vec::new(),
                content: content_map,
                extra: Default::default(),
            });
        Some(id)
    }

    /// Move a lesson across units/sections (reparent) in one Undo step.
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
        let Some(fs) = self.bundle.sections.iter().position(|s| s.id == from_sec) else {
            return false;
        };
        let Some(fu) = self.bundle.sections[fs].units.iter().position(|u| u.id == from_unit) else {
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
        let Some(tu) = self.bundle.sections[ts].units.iter().position(|u| u.id == to_unit) else {
            return false;
        };
        self.push_undo();
        let lesson = self.bundle.sections[fs].units[fu].lessons.remove(fl);
        self.bundle.sections[ts].units[tu].lessons.push(lesson);
        true
    }

    /// Move a unit to another section (reparent) in one Undo step.
    pub fn reparent_unit(&mut self, from_sec: &str, unit_id: &str, to_sec: &str) -> bool {
        if from_sec == to_sec {
            return false;
        }
        let Some(fs) = self.bundle.sections.iter().position(|s| s.id == from_sec) else {
            return false;
        };
        let Some(fu) = self.bundle.sections[fs].units.iter().position(|u| u.id == unit_id) else {
            return false;
        };
        let Some(ts) = self.bundle.sections.iter().position(|s| s.id == to_sec) else {
            return false;
        };
        self.push_undo();
        let unit = self.bundle.sections[fs].units.remove(fu);
        self.bundle.sections[ts].units.push(unit);
        true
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
        if let Some(sh) = self.bundle.index.sections.iter_mut().find(|s| s.id == section_id) {
            sh.name = new_name;
        }
        true
    }

    pub fn rename_unit(&mut self, section_id: &str, unit_id: &str, new_name: impl Into<String>) -> bool {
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

    /// Batch-clone lessons in one Undo step.
    pub fn clone_lessons_batch(&mut self, targets: &[(String, String, String)]) -> usize {
        if targets.is_empty() {
            return 0;
        }
        self.push_undo();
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
                    let mut copy = u.lessons[pos].clone();
                    copy.id = CourseBundle::next_short_id("l");
                    copy.name = format!("{} (副本)", copy.name);
                    u.lessons.insert(pos + 1, copy);
                    cloned_count += 1;
                }
            }
        }
        if cloned_count == 0 {
            self.undo();
        }
        cloned_count
    }

    /// Batch-apply a preset to multiple lessons in one Undo step.
    pub fn apply_preset_batch(&mut self, targets: &[(String, String, String)], preset_id: &str) -> usize {
        if targets.is_empty() {
            return 0;
        }
        self.push_undo();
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
                if crate::presets::apply_preset_to_lesson(lesson, preset_id) {
                    applied += 1;
                }
            }
        }
        if applied == 0 {
            self.undo();
        }
        applied
    }

    /// Locate `(section_id, unit_id, lesson_id)` from a validation/lint path string (best-effort).
    pub fn locate_node_by_path(&self, path: &str) -> Option<(String, Option<String>, Option<String>)> {
        // Match exact lesson/unit/section IDs appearing in path or message
        for s in &self.bundle.sections {
            for u in &s.units {
                for l in &u.lessons {
                    if !l.id.is_empty() && path.contains(&l.id) {
                        return Some((s.id.clone(), Some(u.id.clone()), Some(l.id.clone())));
                    }
                }
                if !u.id.is_empty() && path.contains(&u.id) {
                    return Some((s.id.clone(), Some(u.id.clone()), None));
                }
            }
            if !s.id.is_empty() && (path.contains(&s.id) || path.contains(&format!("sections/{}.json", s.id))) {
                return Some((s.id.clone(), None, None));
            }
        }
        None
    }
}
