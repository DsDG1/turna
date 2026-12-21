//! Virtualized course outline tree panel (sections, units, lessons).

mod actions;
mod rows;
mod toolbar;

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use egui::{Color32, Id, Key, RichText, ScrollArea, Stroke, TextEdit, Ui};
use turna_course_core::{switch_template, CourseStore, TemplateType, LESSON_PRESETS};

use crate::icons::Icon;
use crate::theme::{cefr_color, palette};
use crate::ui_kit::{
    accent_card, clamped_field_width, danger_button, ghost_button, icon_only_button, inset_panel,
    pane_header, primary_button, responsive_window, secondary_button, soft_badge,
};
use crate::views::SelectedNode;

#[derive(Debug, Clone)]
pub(super) enum DragPayload {
    Section(Arc<str>),
    Unit {
        section_id: Arc<str>,
        unit_id: Arc<str>,
    },
    Lesson {
        section_id: Arc<str>,
        unit_id: Arc<str>,
        lesson_id: Arc<str>,
    },
}

#[derive(Debug, Clone)]
pub enum PendingTreeDelete {
    Section {
        id: String,
        name: String,
        blocking_refs: Vec<String>,
    },
    Unit {
        section_id: String,
        unit_id: String,
        name: String,
        blocking_refs: Vec<String>,
    },
    Lesson {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        name: String,
        blocking_refs: Vec<String>,
    },
    BatchLessons {
        targets: Vec<(String, String, String)>,
    },
}

#[derive(Clone)]
pub(super) enum TreeRow {
    Section {
        sec_idx: usize,
        section_id: Arc<str>,
        name: String,
        display_label: String,
        count_label: String,
        level: String,
        is_open: bool,
    },
    Unit {
        unit_idx: usize,
        section_id: Arc<str>,
        unit_id: Arc<str>,
        name: String,
        display_label: String,
        count_label: String,
        is_open: bool,
    },
    Lesson {
        lesson_idx: usize,
        section_id: Arc<str>,
        unit_id: Arc<str>,
        lesson_id: Arc<str>,
        name: String,
        count_label: String,
        tpl: TemplateType,
        is_empty: bool,
    },
}

impl TreeRow {
    fn matches_selected(&self, selected: &SelectedNode) -> bool {
        match (self, selected) {
            (TreeRow::Section { section_id, .. }, SelectedNode::Section(sid)) => {
                section_id.as_ref() == sid.as_str()
            }
            (
                TreeRow::Unit {
                    section_id,
                    unit_id,
                    ..
                },
                SelectedNode::Unit {
                    section_id: s,
                    unit_id: u,
                },
            ) => section_id.as_ref() == s.as_str() && unit_id.as_ref() == u.as_str(),
            (
                TreeRow::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                    ..
                },
                SelectedNode::Lesson {
                    section_id: s,
                    unit_id: u,
                    lesson_id: l,
                },
            ) => {
                section_id.as_ref() == s.as_str()
                    && unit_id.as_ref() == u.as_str()
                    && lesson_id.as_ref() == l.as_str()
            }
            _ => false,
        }
    }

    fn to_selected(&self) -> SelectedNode {
        match self {
            TreeRow::Section { section_id, .. } => SelectedNode::Section(section_id.to_string()),
            TreeRow::Unit {
                section_id,
                unit_id,
                ..
            } => SelectedNode::Unit {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
            },
            TreeRow::Lesson {
                section_id,
                unit_id,
                lesson_id,
                ..
            } => SelectedNode::Lesson {
                section_id: section_id.to_string(),
                unit_id: unit_id.to_string(),
                lesson_id: lesson_id.to_string(),
            },
        }
    }
}

/// Fast case-insensitive substring check (`needle_lower` must already be lowercased).
/// Uses a zero-allocation ASCII fast path and falls back to Unicode `to_lowercase()` only
/// when non-ASCII characters are present.
#[inline]
fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| {
            w.iter()
                .zip(n.iter())
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
        });
    }
    haystack.to_lowercase().contains(needle_lower)
}

pub struct TreeState {
    pub search: String,
    pub focus_search_requested: bool,
    pub multi_select_mode: bool,
    /// Selected lessons as `(section_id, unit_id, lesson_id)`.
    pub multi_selected: BTreeSet<(String, String, String)>,
    pub last_clicked_lesson: Option<(String, String, String)>,
    pub batch_preset_id: String,
    pub batch_template: TemplateType,
    pub batch_move_target: Option<(String, String)>,
    /// One-shot expand/collapse all directive (`Some(true)` = expand all, `Some(false)` = collapse all).
    pub force_open: Option<bool>,
    /// Inline rename modal state.
    pub rename_target: Option<SelectedNode>,
    pub rename_draft: String,
    /// Destructive delete confirmation modal state.
    pub pending_delete: Option<PendingTreeDelete>,
    collapsed_sections: HashSet<String>,
    collapsed_units: HashSet<(String, String)>,
    collapse_initialized: bool,
    collapse_version: u64,
    cached_rows_key: Option<(u64, u64, String, u64)>,
    cached_rows: Vec<TreeRow>,
    cached_summary_rev: Option<u64>,
    cached_tree_sub: String,
    cached_all_units_rev: Option<u64>,
    cached_all_units: Vec<(String, String, String)>,
}

impl Default for TreeState {
    fn default() -> Self {
        Self {
            search: String::new(),
            focus_search_requested: false,
            multi_select_mode: false,
            multi_selected: BTreeSet::new(),
            last_clicked_lesson: None,
            batch_preset_id: LESSON_PRESETS
                .first()
                .map(|p| p.id.to_string())
                .unwrap_or_default(),
            batch_template: TemplateType::Practice,
            batch_move_target: None,
            force_open: None,
            rename_target: None,
            rename_draft: String::new(),
            pending_delete: None,
            collapsed_sections: HashSet::new(),
            collapsed_units: HashSet::new(),
            collapse_initialized: false,
            collapse_version: 0,
            cached_rows_key: None,
            cached_rows: Vec::new(),
            cached_summary_rev: None,
            cached_tree_sub: String::new(),
            cached_all_units_rev: None,
            cached_all_units: Vec::new(),
        }
    }
}

impl TreeState {
    pub fn reset_for_course_switch(&mut self) {
        self.multi_selected.clear();
        self.last_clicked_lesson = None;
        self.batch_move_target = None;
        self.rename_target = None;
        self.rename_draft.clear();
        self.pending_delete = None;
        self.collapsed_sections.clear();
        self.collapsed_units.clear();
        self.collapse_initialized = false;
        self.collapse_version = self.collapse_version.wrapping_add(1);
        self.cached_rows_key = None;
        self.cached_rows.clear();
        self.cached_summary_rev = None;
        self.cached_tree_sub.clear();
        self.cached_all_units_rev = None;
        self.cached_all_units.clear();
    }

    fn ensure_all_units(&mut self, store: &CourseStore) {
        let s_rev = store.structure_revision();
        if self.cached_all_units_rev == Some(s_rev) {
            return;
        }
        self.cached_all_units.clear();
        for s in &store.bundle.sections {
            for u in &s.units {
                self.cached_all_units.push((
                    s.id.clone(),
                    u.id.clone(),
                    format!("{} / {}", s.name, u.name),
                ));
            }
        }
        self.cached_all_units_rev = Some(s_rev);
    }

    fn ensure_rows(&mut self, store: &CourseStore, query: &str) {
        if !self.collapse_initialized && !store.bundle.sections.is_empty() {
            for sec in &store.bundle.sections {
                if sec.units.len() > 8 {
                    self.collapsed_sections.insert(sec.id.clone());
                }
                for u in &sec.units {
                    if u.lessons.len() > 10 {
                        self.collapsed_units.insert((sec.id.clone(), u.id.clone()));
                    }
                }
            }
            self.collapse_initialized = true;
        }

        let s_rev = store.structure_revision();
        let p_rev = store.problems_revision();
        if self.cached_summary_rev != Some(s_rev) {
            let total_secs = store.bundle.sections.len();
            let total_units: usize = store.bundle.sections.iter().map(|s| s.units.len()).sum();
            let total_lessons: usize = store
                .bundle
                .sections
                .iter()
                .flat_map(|s| &s.units)
                .map(|u| u.lessons.len())
                .sum();
            self.cached_tree_sub =
                format!("{total_secs} 章 · {total_units} 单元 · {total_lessons} 课");
            self.cached_summary_rev = Some(s_rev);
        }

        if let Some((c_srev, c_prev, ref c_q, c_cv)) = self.cached_rows_key {
            if c_srev == s_rev && c_prev == p_rev && c_q == query && c_cv == self.collapse_version {
                return;
            }
        }

        self.cached_rows.clear();
        let has_q = !query.is_empty();
        let has_collapsed_units = !self.collapsed_units.is_empty();

        for (sec_idx, section) in store.bundle.sections.iter().enumerate() {
            let sec_matches = !has_q
                || contains_ignore_case(&section.name, query)
                || contains_ignore_case(&section.id, query);
            let sec_id_arc: Arc<str> = Arc::from(section.id.as_str());
            let level_str = section.level.as_deref().unwrap_or("");
            let sec_open = has_q || !self.collapsed_sections.contains(&section.id);

            let sec_row_pos = self.cached_rows.len();
            let display_label = if level_str.is_empty() {
                section.name.clone()
            } else {
                format!("[{level_str}] {}", section.name)
            };
            self.cached_rows.push(TreeRow::Section {
                sec_idx,
                section_id: Arc::clone(&sec_id_arc),
                name: section.name.clone(),
                display_label,
                count_label: format!("{}单元", section.units.len()),
                level: level_str.to_string(),
                is_open: sec_open,
            });

            if !sec_open && !has_q {
                continue;
            }

            let mut any_unit_kept = false;
            for (unit_idx, unit) in section.units.iter().enumerate() {
                let unit_matches = !has_q
                    || sec_matches
                    || contains_ignore_case(&unit.name, query)
                    || contains_ignore_case(&unit.id, query);
                let unit_id_arc: Arc<str> = Arc::from(unit.id.as_str());
                let unit_open = has_q
                    || !has_collapsed_units
                    || !self
                        .collapsed_units
                        .iter()
                        .any(|(s, u)| s == &section.id && u == &unit.id);

                let unit_row_pos = self.cached_rows.len();
                self.cached_rows.push(TreeRow::Unit {
                    unit_idx,
                    section_id: Arc::clone(&sec_id_arc),
                    unit_id: Arc::clone(&unit_id_arc),
                    name: unit.name.clone(),
                    display_label: format!("📁 {}", unit.name),
                    count_label: format!("({})", unit.lessons.len()),
                    is_open: unit_open,
                });

                if !unit_open && !has_q {
                    any_unit_kept = true;
                    continue;
                }

                let mut any_lesson_kept = false;
                for (lesson_idx, lesson) in unit.lessons.iter().enumerate() {
                    let tpl = lesson.template_type();
                    if has_q && !unit_matches {
                        let lesson_matches = contains_ignore_case(&lesson.name, query)
                            || contains_ignore_case(&lesson.id, query)
                            || contains_ignore_case(tpl.as_str(), query)
                            || contains_ignore_case(tpl.label(), query);
                        if !lesson_matches {
                            continue;
                        }
                    }
                    let item_count = lesson.item_count();
                    let is_empty = lesson.is_empty_with_item_count(item_count);
                    self.cached_rows.push(TreeRow::Lesson {
                        lesson_idx,
                        section_id: Arc::clone(&sec_id_arc),
                        unit_id: Arc::clone(&unit_id_arc),
                        lesson_id: Arc::from(lesson.id.as_str()),
                        name: lesson.name.clone(),
                        count_label: format!("{item_count}题"),
                        tpl,
                        is_empty,
                    });
                    any_lesson_kept = true;
                }

                if has_q && !unit_matches && !any_lesson_kept {
                    self.cached_rows.truncate(unit_row_pos);
                } else {
                    any_unit_kept = true;
                }
            }

            if has_q && !sec_matches && !any_unit_kept {
                self.cached_rows.truncate(sec_row_pos);
            }
        }
        self.cached_rows_key = Some((s_rev, p_rev, query.to_string(), self.collapse_version));
    }
}

#[derive(Debug, Clone)]
pub enum TreeExternalAction {
    None,
    OpenNewLessonWizard { section_id: String, unit_id: String },
    RequestAiEdit(SelectedNode),
    RequestAiFix(SelectedNode),
    FocusEditorName,
    ToggleTeacherPane,
    Toast(String, bool),
}

pub(super) enum TreeAction {
    None,
    CloneSection(String),
    ConfirmDeleteSection(String),
    MoveSection(String, isize),
    MoveSectionToIndex(String, usize),
    AddUnit(String),
    CloneUnit(String, String),
    ConfirmDeleteUnit(String, String),
    MoveUnit(String, String, isize),
    ReparentUnit(String, String, String, Option<usize>),
    AddLesson(String, String, TemplateType),
    ApplyPresetLesson(String, String, String, String),
    CloneLesson(String, String, String),
    BatchCloneLessons(Vec<(String, String, String)>),
    ConfirmDeleteLesson(String, String, String),
    MoveLesson(String, String, String, isize),
    ReparentLesson(String, String, String, String, String, Option<usize>),
    StartRename(SelectedNode, String),
}

pub fn show_course_tree(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TreeState,
) -> TreeExternalAction {
    let mut ext_action = TreeExternalAction::None;
    let nav_delta = actions::handle_tree_keyboard(ui, store, selected, state, &mut ext_action);

    let p = palette(ui.ctx());
    let is_dark = p.bg.r() < 128;
    let query = state.search.trim().to_lowercase();
    if let Some(open_flag) = state.force_open.take() {
        if open_flag {
            state.collapsed_sections.clear();
            state.collapsed_units.clear();
        } else {
            state.collapsed_sections.clear();
            state.collapsed_units.clear();
            for s in &store.bundle.sections {
                state.collapsed_sections.insert(s.id.clone());
                for u in &s.units {
                    state.collapsed_units.insert((s.id.clone(), u.id.clone()));
                }
            }
        }
        state.collapse_initialized = true;
        state.collapse_version = state.collapse_version.wrapping_add(1);
    }
    state.ensure_rows(store, &query);

    // Step ArrowUp/ArrowDown directly over visible cached_rows (zero full-tree clone!)
    if nav_delta != 0 && !state.cached_rows.is_empty() {
        if let Some(pos) = state
            .cached_rows
            .iter()
            .position(|row| row.matches_selected(selected))
        {
            let next_pos = if nav_delta < 0 {
                pos.saturating_sub(1)
            } else {
                (pos + 1).min(state.cached_rows.len() - 1)
            };
            *selected = state.cached_rows[next_pos].to_selected();
        } else {
            *selected = state.cached_rows[0].to_selected();
        }
    }

    toolbar::show_tree_toolbar(ui, store, selected, state, &p, &mut ext_action);
    let mut action = rows::show_tree_rows(ui, store, selected, state, &p, is_dark, &mut ext_action);
    actions::show_bottom_toolbar_and_dispatch(
        ui,
        store,
        selected,
        state,
        &mut action,
        &mut ext_action,
    );
    ext_action
}
