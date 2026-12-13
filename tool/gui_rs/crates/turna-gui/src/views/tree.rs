//! Three-level course tree sidebar (Section -> Unit -> Lesson) with drag-and-drop reorder/reparent
//! (with theme accent insertion indicator), Ctrl/Shift multi-select + batch move/clone/delete/preset,
//! delete confirmation + prerequisite reference checks, Ctrl+F search focus, F2/Del/Backspace/
//! Up/Down/Ctrl+Up/Down cross-parent shortcuts, and full AI/preset context menus.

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
enum DragPayload {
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
enum TreeRow {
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
        return h
            .windows(n.len())
            .any(|w| w.iter().zip(n.iter()).all(|(a, b)| a.to_ascii_lowercase() == *b));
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

enum TreeAction {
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

    // Keyboard shortcuts (flat node lists built lazily only when navigation/shift-select fires)
    if ui.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
        state.focus_search_requested = true;
    }

    let mut nav_delta: isize = 0;
    if !ui.ctx().wants_keyboard_input() && state.pending_delete.is_none() && state.rename_target.is_none() {
        let f2 = ui.input(|i| i.key_pressed(Key::F2));
        let del = ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace));
        let ctrl_up = ui.input(|i| i.modifiers.command && i.key_pressed(Key::ArrowUp));
        let ctrl_down = ui.input(|i| i.modifiers.command && i.key_pressed(Key::ArrowDown));
        let plain_up = ui.input(|i| !i.modifiers.command && i.key_pressed(Key::ArrowUp));
        let plain_down = ui.input(|i| !i.modifiers.command && i.key_pressed(Key::ArrowDown));

        if f2 {
            if !matches!(selected, SelectedNode::None) {
                ext_action = TreeExternalAction::FocusEditorName;
            }
        } else if del {
            if !state.multi_selected.is_empty() {
                state.pending_delete = Some(PendingTreeDelete::BatchLessons {
                    targets: state.multi_selected.iter().cloned().collect(),
                });
            } else {
                match selected.clone() {
                    SelectedNode::Section(sid) => {
                        state.pending_delete = build_delete_section(store, &sid);
                    }
                    SelectedNode::Unit {
                        section_id,
                        unit_id,
                    } => {
                        state.pending_delete = build_delete_unit(store, &section_id, &unit_id);
                    }
                    SelectedNode::Lesson {
                        section_id,
                        unit_id,
                        lesson_id,
                    } => {
                        state.pending_delete =
                            build_delete_lesson(store, &section_id, &unit_id, &lesson_id);
                    }
                    SelectedNode::None => {}
                }
            }
        } else if ctrl_up || ctrl_down {
            let delta = if ctrl_up { -1 } else { 1 };
            let insert_at = if delta > 0 { Some(0) } else { None };
            match selected.clone() {
                SelectedNode::Section(sid) => {
                    store.move_section(&sid, delta);
                }
                SelectedNode::Unit {
                    section_id,
                    unit_id,
                } => {
                    if !store.move_unit(&section_id, &unit_id, delta) {
                        // Cross-section movement: moving down inserts at index 0 of next Section.
                        if let Some(new_sec) = adjacent_section_id(store, &section_id, delta) {
                            if store.reparent_unit_at(&section_id, &unit_id, &new_sec, insert_at) {
                                *selected = SelectedNode::Unit {
                                    section_id: new_sec,
                                    unit_id,
                                };
                            }
                        }
                    }
                }
                SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } => {
                    if !store.move_lesson(&section_id, &unit_id, &lesson_id, delta) {
                        // Cross-unit movement: moving down inserts at index 0 of next Unit.
                        if let Some((ns, nu)) =
                            adjacent_unit_id(store, &section_id, &unit_id, delta)
                        {
                            if store.reparent_lesson_at(
                                &section_id,
                                &unit_id,
                                &lesson_id,
                                &ns,
                                &nu,
                                insert_at,
                            ) {
                                *selected = SelectedNode::Lesson {
                                    section_id: ns,
                                    unit_id: nu,
                                    lesson_id,
                                };
                            }
                        }
                    }
                }
                SelectedNode::None => {}
            }
        } else if plain_up {
            nav_delta = -1;
        } else if plain_down {
            nav_delta = 1;
        }
    }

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

    pane_header(
        ui,
        p.domain_tree,
        Icon::Layers,
        "课程大纲",
        Some(state.cached_tree_sub.as_str()),
        |ui| {
            if icon_only_button(ui, Icon::Plus, 16.0, false)
                .on_hover_text("新增 Section")
                .clicked()
            {
                let id = store.add_section("新章节", Some("A1".to_string()));
                *selected = SelectedNode::Section(id);
            }
        },
    );
    ui.add_space(6.0);

    inset_panel(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(Icon::Search.widget(14.0, p.text_muted));
            let resp = ui.add(
                TextEdit::singleline(&mut state.search)
                    .hint_text("搜索名称 / ID / 课型 (Ctrl+F)...")
                    .desired_width(f32::INFINITY),
            );
            if state.focus_search_requested {
                resp.request_focus();
                state.focus_search_requested = false;
            }
        });

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ghost_button(ui, Some(Icon::ChevronsUpDown), "展开")
                .on_hover_text("全部展开")
                .clicked()
            {
                state.force_open = Some(true);
            }
            if ghost_button(ui, Some(Icon::ChevronsDownUp), "折叠")
                .on_hover_text("全部折叠")
                .clicked()
            {
                state.force_open = Some(false);
            }
            if ui
                .selectable_label(state.multi_select_mode, "多选")
                .on_hover_text("开启多选或按住 Ctrl/Shift 点击课时进行批量移动 / 克隆 / 删 / 套预设")
                .clicked()
            {
                state.multi_select_mode = !state.multi_select_mode;
                if !state.multi_select_mode {
                    state.multi_selected.clear();
                }
            }
        });
    });
    ui.add_space(6.0);

    // Multi-select batch action bar (shows whenever multi_selected is non-empty, including Ctrl/Shift clicks)
    if !state.multi_selected.is_empty() {
        state.ensure_all_units(store);
        let selected_count = state.multi_selected.len();
        let mut clear_multi = false;
        let mut do_batch_clone = false;
        let mut do_batch_delete = false;
        let mut do_batch_preset = false;
        let mut do_batch_tpl = false;
        let mut do_batch_move: Option<(String, String)> = None;

        accent_card(ui, p.domain_tree, |ui| {
            ui.horizontal_wrapped(|ui| {
                soft_badge(ui, &format!("已选 {selected_count} 课"), p.domain_tree);
                if ui.small_button("克隆").clicked() {
                    do_batch_clone = true;
                }
                if ui.small_button("删除").clicked() {
                    do_batch_delete = true;
                }
                if ui.small_button("清空").clicked() {
                    clear_multi = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                let cw = clamped_field_width(ui, 120.0, 78.0);
                egui::ComboBox::from_id_salt("batch_preset_combo")
                    .selected_text(
                        LESSON_PRESETS
                            .iter()
                            .find(|p| p.id == state.batch_preset_id)
                            .map(|p| p.label)
                            .unwrap_or("选预设"),
                    )
                    .width(cw)
                    .show_ui(ui, |ui| {
                        for p in LESSON_PRESETS {
                            ui.selectable_value(
                                &mut state.batch_preset_id,
                                p.id.to_string(),
                                p.label,
                            );
                        }
                    });
                if ui.small_button("套预设").clicked() {
                    do_batch_preset = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                let cw = clamped_field_width(ui, 120.0, 78.0);
                egui::ComboBox::from_id_salt("batch_tpl_combo")
                    .selected_text(state.batch_template.label())
                    .width(cw)
                    .show_ui(ui, |ui| {
                        for tpl in TemplateType::ALL {
                            ui.selectable_value(&mut state.batch_template, *tpl, tpl.label());
                        }
                    });
                if ui.small_button("改模板").clicked() {
                    do_batch_tpl = true;
                }
            });
            if !state.cached_all_units.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    let cur_lbl = state
                        .batch_move_target
                        .as_ref()
                        .and_then(|(ts, tu)| {
                            state
                                .cached_all_units
                                .iter()
                                .find(|(s, u, _)| s == ts && u == tu)
                                .map(|(_, _, l)| l.as_str())
                        })
                        .unwrap_or("选择目标 Unit...");
                    let cw = clamped_field_width(ui, 145.0, 72.0);
                    let batch_move_target = &mut state.batch_move_target;
                    let cached_all_units = &state.cached_all_units;
                    egui::ComboBox::from_id_salt("batch_move_unit_combo")
                        .selected_text(cur_lbl)
                        .width(cw)
                        .show_ui(ui, |ui| {
                            for (ts, tu, lbl) in cached_all_units {
                                ui.selectable_value(
                                    batch_move_target,
                                    Some((ts.clone(), tu.clone())),
                                    lbl,
                                );
                            }
                        });
                    if ui
                        .add_enabled(
                            state.batch_move_target.is_some(),
                            egui::Button::new("移动").small(),
                        )
                        .clicked()
                    {
                        do_batch_move = state.batch_move_target.clone();
                    }
                });
            }
        });

        if do_batch_clone {
            let targets: Vec<(String, String, String)> =
                state.multi_selected.iter().cloned().collect();
            store.clone_lessons_batch(&targets);
            state.multi_selected.clear();
        } else if do_batch_delete {
            let targets: Vec<(String, String, String)> =
                state.multi_selected.iter().cloned().collect();
            state.pending_delete = Some(PendingTreeDelete::BatchLessons { targets });
        } else if do_batch_preset {
            let targets: Vec<(String, String, String)> =
                state.multi_selected.iter().cloned().collect();
            store.apply_preset_batch(&targets, &state.batch_preset_id);
            state.multi_selected.clear();
        } else if do_batch_tpl {
            let targets: Vec<(String, String, String)> =
                state.multi_selected.iter().cloned().collect();
            let changed_n = apply_batch_template_with_granular_undo(
                store,
                &targets,
                state.batch_template,
            );
            state.multi_selected.clear();
            ext_action = TreeExternalAction::Toast(
                format!(
                    "已将 {changed_n} 节课时切换为「{}」模板（支持 Undo）",
                    state.batch_template.label()
                ),
                false,
            );
        } else if let Some((ts, tu)) = do_batch_move {
            let targets: Vec<(String, String, String)> =
                state.multi_selected.iter().cloned().collect();
            let moved = store.move_lessons_batch(&targets, &ts, &tu);
            state.multi_selected.clear();
            ext_action = TreeExternalAction::Toast(
                format!("已批量移动 {moved} 节课时（支持单步 Undo）"),
                false,
            );
        } else if clear_multi {
            state.multi_selected.clear();
        }
        ui.add_space(6.0);
    }

    let mut action = TreeAction::None;
    let mut toggle_section: Option<String> = None;
    let mut toggle_unit: Option<(String, String)> = None;
    let total_rows = state.cached_rows.len();
    let is_compact = ui.spacing().interact_size.y < 25.0;
    let row_h = if is_compact { 25.0_f32 } else { 29.0_f32 };
    let v_pad: i8 = if is_compact { 2 } else { 3 };
    let inner_h = (row_h - (v_pad as f32) * 2.0).max(16.0);
    let has_multi_sections = store.bundle.sections.len() > 1;

    // Disjoint field borrows on `state` so `show_rows` reads `&cached_rows[row_idx]` with ZERO cloning!
    let cached_rows = &state.cached_rows;
    let multi_select_mode = state.multi_select_mode;
    let multi_selected = &mut state.multi_selected;
    let last_clicked_lesson = &mut state.last_clicked_lesson;
    let pending_delete = &mut state.pending_delete;

    ScrollArea::vertical()
        .id_salt("course_tree_scroll")
        .show_rows(ui, row_h, total_rows, |ui, row_range| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for row_idx in row_range {
                match &cached_rows[row_idx] {
                    TreeRow::Section {
                        sec_idx,
                        section_id,
                        name,
                        display_label,
                        count_label,
                        level,
                        is_open,
                    } => {
                        let sec_idx = *sec_idx;
                        let is_open = *is_open;
                        let sec_id_str = section_id.as_ref();
                        let sec_accent = cefr_color(level, is_dark);
                        let sec_selected =
                            matches!(selected, SelectedNode::Section(sid) if sid == sec_id_str);
                        let sec_frame = egui::Frame::new()
                            .fill(if sec_selected {
                                p.bg_selected
                            } else {
                                p.soft_surface(sec_accent)
                            })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if sec_selected {
                                    p.border_strong
                                } else {
                                    p.border_subtle
                                },
                            ))
                            .corner_radius(egui::CornerRadius::same(7))
                            .inner_margin(egui::Margin::symmetric(6, v_pad));
                        let sec_outer = sec_frame.show(ui, |ui| {
                            ui.set_min_height(inner_h);
                            ui.set_max_height(inner_h);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let arrow = if is_open { "▾" } else { "▸" };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(arrow).size(11.0).color(p.text_muted),
                                        )
                                        .frame(false)
                                        .min_size(egui::vec2(14.0, inner_h)),
                                    )
                                    .clicked()
                                {
                                    toggle_section = Some(sec_id_str.to_string());
                                }
                                let title_w = (ui.available_width() - 46.0).max(48.0);
                                let resp = ui
                                    .allocate_ui_with_layout(
                                        egui::vec2(title_w, inner_h),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.dnd_drag_source(
                                                Id::new(("sec_dnd_drag", sec_id_str)),
                                                DragPayload::Section(Arc::clone(section_id)),
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(display_label)
                                                                .strong()
                                                                .color(if sec_selected {
                                                                    sec_accent
                                                                } else {
                                                                    p.text
                                                                }),
                                                        )
                                                        .truncate()
                                                        .sense(egui::Sense::click()),
                                                    )
                                                },
                                            )
                                            .response
                                        },
                                    )
                                    .inner;
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(count_label)
                                                .size(10.5)
                                                .color(p.text_muted),
                                        );
                                    },
                                );
                                resp
                            })
                            .inner
                        });
                        let sec_resp = sec_outer.inner;
                        if let Some(payload) = sec_resp.dnd_hover_payload::<DragPayload>() {
                            if matches!(*payload, DragPayload::Section(_) | DragPayload::Unit { .. })
                            {
                                let rect = sec_outer.response.rect;
                                ui.painter().line_segment(
                                    [rect.left_bottom(), rect.right_bottom()],
                                    Stroke::new(2.0_f32, p.accent),
                                );
                            }
                        }
                        if let Some(payload) = sec_resp.dnd_release_payload::<DragPayload>() {
                            match payload.as_ref() {
                                DragPayload::Section(from_s) if from_s.as_ref() != sec_id_str => {
                                    action =
                                        TreeAction::MoveSectionToIndex(from_s.to_string(), sec_idx);
                                }
                                DragPayload::Unit {
                                    section_id: fs,
                                    unit_id: fu,
                                } if fs.as_ref() != sec_id_str => {
                                    action = TreeAction::ReparentUnit(
                                        fs.to_string(),
                                        fu.to_string(),
                                        sec_id_str.to_string(),
                                        None,
                                    );
                                }
                                _ => {}
                            }
                        }
                        if sec_resp.clicked() {
                            *selected = SelectedNode::Section(sec_id_str.to_string());
                        }
                        sec_resp.context_menu(|ui| {
                            let node = SelectedNode::Section(sec_id_str.to_string());
                            if ui.button("新增 Unit").clicked() {
                                action = TreeAction::AddUnit(sec_id_str.to_string());
                                ui.close_menu();
                            }
                            if ui.button("AI 编辑此 Section").clicked() {
                                ext_action = TreeExternalAction::RequestAiEdit(node.clone());
                                ui.close_menu();
                            }
                            if ui.button("AI 修正此 Section").clicked() {
                                ext_action = TreeExternalAction::RequestAiFix(node.clone());
                                ui.close_menu();
                            }
                            if ui.button("重命名 (F2)").clicked() {
                                action = TreeAction::StartRename(node, name.clone());
                                ui.close_menu();
                            }
                            if ui.button("克隆 Section（自动重生成下属 ID）").clicked() {
                                action = TreeAction::CloneSection(sec_id_str.to_string());
                                ui.close_menu();
                            }
                            if ui.button("上移 Section").clicked() {
                                action = TreeAction::MoveSection(sec_id_str.to_string(), -1);
                                ui.close_menu();
                            }
                            if ui.button("下移 Section").clicked() {
                                action = TreeAction::MoveSection(sec_id_str.to_string(), 1);
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("删除 Section").clicked() {
                                action = TreeAction::ConfirmDeleteSection(sec_id_str.to_string());
                                ui.close_menu();
                            }
                        });
                    }
                    TreeRow::Unit {
                        unit_idx,
                        section_id,
                        unit_id,
                        name,
                        display_label,
                        count_label,
                        is_open,
                    } => {
                        let unit_idx = *unit_idx;
                        let is_open = *is_open;
                        let sec_id_str = section_id.as_ref();
                        let unit_id_str = unit_id.as_ref();
                        let unit_selected = matches!(
                            selected,
                            SelectedNode::Unit {
                                section_id: s,
                                unit_id: u
                            } if s == sec_id_str && u == unit_id_str
                        );
                        let row_frame = egui::Frame::new()
                            .fill(if unit_selected {
                                p.bg_selected
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(Stroke::NONE)
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin {
                                left: 14,
                                right: 6,
                                top: v_pad,
                                bottom: v_pad,
                            });
                        let unit_outer = row_frame.show(ui, |ui| {
                            ui.set_min_height(inner_h);
                            ui.set_max_height(inner_h);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let arrow = if is_open { "▾" } else { "▸" };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(arrow).size(11.0).color(p.text_muted),
                                        )
                                        .frame(false)
                                        .min_size(egui::vec2(14.0, inner_h)),
                                    )
                                    .clicked()
                                {
                                    toggle_unit =
                                        Some((sec_id_str.to_string(), unit_id_str.to_string()));
                                }
                                let title_w = (ui.available_width() - 36.0).max(48.0);
                                let resp = ui
                                    .allocate_ui_with_layout(
                                        egui::vec2(title_w, inner_h),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.dnd_drag_source(
                                                Id::new(("unit_dnd_drag", sec_id_str, unit_id_str)),
                                                DragPayload::Unit {
                                                    section_id: Arc::clone(section_id),
                                                    unit_id: Arc::clone(unit_id),
                                                },
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(display_label).color(
                                                                if unit_selected {
                                                                    p.domain_tree
                                                                } else {
                                                                    p.text
                                                                },
                                                            ),
                                                        )
                                                        .truncate()
                                                        .sense(egui::Sense::click()),
                                                    )
                                                },
                                            )
                                            .response
                                        },
                                    )
                                    .inner;
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(count_label)
                                                .size(10.5)
                                                .color(p.text_muted),
                                        );
                                    },
                                );
                                resp
                            })
                            .inner
                        });
                        let unit_resp = unit_outer.inner;
                        if let Some(payload) = unit_resp.dnd_hover_payload::<DragPayload>() {
                            if matches!(
                                *payload,
                                DragPayload::Lesson { .. } | DragPayload::Unit { .. }
                            ) {
                                let rect = unit_outer.response.rect;
                                ui.painter().line_segment(
                                    [rect.left_bottom(), rect.right_bottom()],
                                    Stroke::new(2.0_f32, p.accent),
                                );
                            }
                        }
                        if let Some(payload) = unit_resp.dnd_release_payload::<DragPayload>() {
                            match payload.as_ref() {
                                DragPayload::Lesson {
                                    section_id: fs,
                                    unit_id: fu,
                                    lesson_id: fl,
                                } if fs.as_ref() != sec_id_str || fu.as_ref() != unit_id_str => {
                                    action = TreeAction::ReparentLesson(
                                        fs.to_string(),
                                        fu.to_string(),
                                        fl.to_string(),
                                        sec_id_str.to_string(),
                                        unit_id_str.to_string(),
                                        None,
                                    );
                                }
                                DragPayload::Unit {
                                    section_id: fs,
                                    unit_id: fu,
                                } if fu.as_ref() != unit_id_str => {
                                    if fs.as_ref() == sec_id_str {
                                        if let Some(sec) = store
                                            .bundle
                                            .sections
                                            .iter()
                                            .find(|s| s.id == sec_id_str)
                                        {
                                            if let (Some(fi), Some(ti)) = (
                                                sec.units.iter().position(|x| x.id == fu.as_ref()),
                                                sec.units.iter().position(|x| x.id == unit_id_str),
                                            ) {
                                                action = TreeAction::MoveUnit(
                                                    fs.to_string(),
                                                    fu.to_string(),
                                                    ti as isize - fi as isize,
                                                );
                                            }
                                        }
                                    } else {
                                        action = TreeAction::ReparentUnit(
                                            fs.to_string(),
                                            fu.to_string(),
                                            sec_id_str.to_string(),
                                            Some(unit_idx),
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }
                        if unit_resp.clicked() {
                            *selected = SelectedNode::Unit {
                                section_id: sec_id_str.to_string(),
                                unit_id: unit_id_str.to_string(),
                            };
                        }
                        unit_resp.context_menu(|ui| {
                            let node = SelectedNode::Unit {
                                section_id: sec_id_str.to_string(),
                                unit_id: unit_id_str.to_string(),
                            };
                            if ui.button("功能课向导 / 新建课时...").clicked() {
                                ext_action = TreeExternalAction::OpenNewLessonWizard {
                                    section_id: sec_id_str.to_string(),
                                    unit_id: unit_id_str.to_string(),
                                };
                                ui.close_menu();
                            }
                            ui.menu_button("快速新增课时", |ui| {
                                for tpl in TemplateType::ALL {
                                    if ui
                                        .button(format!("{} ({})", tpl.label(), tpl.as_str()))
                                        .clicked()
                                    {
                                        action = TreeAction::AddLesson(
                                            sec_id_str.to_string(),
                                            unit_id_str.to_string(),
                                            *tpl,
                                        );
                                        ui.close_menu();
                                    }
                                }
                            });
                            ui.separator();
                            if ui.button("AI 编辑此 Unit").clicked() {
                                ext_action = TreeExternalAction::RequestAiEdit(node.clone());
                                ui.close_menu();
                            }
                            if ui.button("AI 修正此 Unit").clicked() {
                                ext_action = TreeExternalAction::RequestAiFix(node.clone());
                                ui.close_menu();
                            }
                            if ui.button("重命名 (F2)").clicked() {
                                action = TreeAction::StartRename(node, name.clone());
                                ui.close_menu();
                            }
                            if ui.button("克隆 Unit（自动重生成下属 ID）").clicked() {
                                action = TreeAction::CloneUnit(
                                    sec_id_str.to_string(),
                                    unit_id_str.to_string(),
                                );
                                ui.close_menu();
                            }
                            if ui.button("上移 Unit").clicked() {
                                action = TreeAction::MoveUnit(
                                    sec_id_str.to_string(),
                                    unit_id_str.to_string(),
                                    -1,
                                );
                                ui.close_menu();
                            }
                            if ui.button("下移 Unit").clicked() {
                                action = TreeAction::MoveUnit(
                                    sec_id_str.to_string(),
                                    unit_id_str.to_string(),
                                    1,
                                );
                                ui.close_menu();
                            }
                            if has_multi_sections {
                                ui.menu_button("移动到其他 Section", |ui| {
                                    for s in &store.bundle.sections {
                                        if s.id == sec_id_str {
                                            continue;
                                        }
                                        if ui.button(&s.name).clicked() {
                                            action = TreeAction::ReparentUnit(
                                                sec_id_str.to_string(),
                                                unit_id_str.to_string(),
                                                s.id.clone(),
                                                None,
                                            );
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                            ui.separator();
                            if ui.button("删除 Unit").clicked() {
                                action = TreeAction::ConfirmDeleteUnit(
                                    sec_id_str.to_string(),
                                    unit_id_str.to_string(),
                                );
                                ui.close_menu();
                            }
                        });
                    }
                    TreeRow::Lesson {
                        lesson_idx,
                        section_id,
                        unit_id,
                        lesson_id,
                        name,
                        count_label,
                        tpl,
                        is_empty,
                    } => {
                        let lesson_idx = *lesson_idx;
                        let tpl = *tpl;
                        let is_empty = *is_empty;
                        let sec_id_str = section_id.as_ref();
                        let unit_id_str = unit_id.as_ref();
                        let lesson_id_str = lesson_id.as_ref();
                        let is_sel = matches!(
                            selected,
                            SelectedNode::Lesson { lesson_id: lid, .. } if lid == lesson_id_str
                        );
                        let [r, g, b] = tpl.badge_rgb();
                        let badge_color = Color32::from_rgb(r, g, b);
                        let is_multi = !multi_selected.is_empty()
                            && multi_selected.iter().any(|(s, u, l)| {
                                s == sec_id_str && u == unit_id_str && l == lesson_id_str
                            });
                        let row_highlighted = is_sel || is_multi;

                        let row_frame = egui::Frame::new()
                            .fill(if row_highlighted {
                                p.bg_selected
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(Stroke::NONE)
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin {
                                left: 26,
                                right: 6,
                                top: v_pad,
                                bottom: v_pad,
                            });
                        let row_outer = row_frame.show(ui, |ui| {
                            ui.set_min_height(inner_h);
                            ui.set_max_height(inner_h);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                if multi_select_mode || is_multi {
                                    let mut checked = is_multi;
                                    if ui.checkbox(&mut checked, "").changed() {
                                        let key = (
                                            sec_id_str.to_string(),
                                            unit_id_str.to_string(),
                                            lesson_id_str.to_string(),
                                        );
                                        if checked {
                                            multi_selected.insert(key);
                                        } else {
                                            multi_selected.remove(&key);
                                        }
                                    }
                                }
                                soft_badge(ui, tpl.label(), badge_color);
                                let title_rt = if row_highlighted {
                                    RichText::new(name).strong().color(p.text)
                                } else {
                                    RichText::new(name).color(p.text)
                                };
                                let title_max_w = (ui.available_width() - 36.0).max(48.0);
                                let resp = ui
                                    .allocate_ui_with_layout(
                                        egui::vec2(title_max_w, inner_h),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.dnd_drag_source(
                                                Id::new(("dnd_lesson", lesson_id_str)),
                                                DragPayload::Lesson {
                                                    section_id: Arc::clone(section_id),
                                                    unit_id: Arc::clone(unit_id),
                                                    lesson_id: Arc::clone(lesson_id),
                                                },
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(title_rt)
                                                            .truncate()
                                                            .sense(egui::Sense::click()),
                                                    )
                                                },
                                            )
                                            .response
                                        },
                                    )
                                    .inner;
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if is_empty {
                                            soft_badge(ui, "空", p.warn);
                                        } else {
                                            ui.label(
                                                RichText::new(count_label)
                                                    .size(10.5)
                                                    .color(p.text_muted),
                                            );
                                        }
                                    },
                                );
                                resp
                            })
                            .inner
                        });
                        let row_resp = row_outer.inner;

                        if let Some(payload) = row_resp.dnd_hover_payload::<DragPayload>() {
                            if matches!(*payload, DragPayload::Lesson { .. }) {
                                let rect = row_outer.response.rect;
                                ui.painter().line_segment(
                                    [rect.left_bottom(), rect.right_bottom()],
                                    Stroke::new(2.0_f32, p.accent),
                                );
                            }
                        }
                        if let Some(payload) = row_resp.dnd_release_payload::<DragPayload>() {
                            if let DragPayload::Lesson {
                                section_id: fs,
                                unit_id: fu,
                                lesson_id: fl,
                            } = payload.as_ref()
                            {
                                if fl.as_ref() != lesson_id_str {
                                    if fs.as_ref() == sec_id_str && fu.as_ref() == unit_id_str {
                                        if let Some(unit) = store
                                            .bundle
                                            .sections
                                            .iter()
                                            .find(|s| s.id == sec_id_str)
                                            .and_then(|s| s.units.iter().find(|u| u.id == unit_id_str))
                                        {
                                            if let (Some(from_i), Some(to_i)) = (
                                                unit.lessons.iter().position(|x| x.id == fl.as_ref()),
                                                unit.lessons.iter().position(|x| x.id == lesson_id_str),
                                            ) {
                                                let delta = to_i as isize - from_i as isize;
                                                action = TreeAction::MoveLesson(
                                                    fs.to_string(),
                                                    fu.to_string(),
                                                    fl.to_string(),
                                                    delta,
                                                );
                                            }
                                        }
                                    } else {
                                        action = TreeAction::ReparentLesson(
                                            fs.to_string(),
                                            fu.to_string(),
                                            fl.to_string(),
                                            sec_id_str.to_string(),
                                            unit_id_str.to_string(),
                                            Some(lesson_idx),
                                        );
                                    }
                                }
                            }
                        }

                        if row_resp.clicked() {
                            let ctrl = ui.input(|i| i.modifiers.command);
                            let shift = ui.input(|i| i.modifiers.shift);
                            let key = (
                                sec_id_str.to_string(),
                                unit_id_str.to_string(),
                                lesson_id_str.to_string(),
                            );
                            if ctrl {
                                if !multi_selected.remove(&key) {
                                    multi_selected.insert(key.clone());
                                }
                                *last_clicked_lesson = Some(key);
                            } else if shift {
                                if let Some(ref anchor) = last_clicked_lesson {
                                    let visible_lessons: Vec<(&str, &str, &str)> = cached_rows
                                        .iter()
                                        .filter_map(|r| match r {
                                            TreeRow::Lesson {
                                                section_id: s,
                                                unit_id: u,
                                                lesson_id: l,
                                                ..
                                            } => Some((s.as_ref(), u.as_ref(), l.as_ref())),
                                            _ => None,
                                        })
                                        .collect();
                                    if let (Some(a), Some(b)) = (
                                        visible_lessons.iter().position(|(s, u, l)| {
                                            *s == anchor.0 && *u == anchor.1 && *l == anchor.2
                                        }),
                                        visible_lessons.iter().position(|(s, u, l)| {
                                            *s == sec_id_str
                                                && *u == unit_id_str
                                                && *l == lesson_id_str
                                        }),
                                    ) {
                                        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                                        for (s, u, l) in &visible_lessons[lo..=hi] {
                                            multi_selected.insert((
                                                (*s).to_string(),
                                                (*u).to_string(),
                                                (*l).to_string(),
                                            ));
                                        }
                                    }
                                } else {
                                    multi_selected.insert(key.clone());
                                    *last_clicked_lesson = Some(key);
                                }
                            } else {
                                *last_clicked_lesson = Some(key);
                                *selected = SelectedNode::Lesson {
                                    section_id: sec_id_str.to_string(),
                                    unit_id: unit_id_str.to_string(),
                                    lesson_id: lesson_id_str.to_string(),
                                };
                            }
                        }

                        row_resp.context_menu(|ui| {
                            let node = SelectedNode::Lesson {
                                section_id: sec_id_str.to_string(),
                                unit_id: unit_id_str.to_string(),
                                lesson_id: lesson_id_str.to_string(),
                            };
                            if multi_selected.len() > 1 && is_multi {
                                let targets: Vec<(String, String, String)> =
                                    multi_selected.iter().cloned().collect();
                                ui.label(
                                    RichText::new(format!(
                                        "批量操作（已选 {} 课）",
                                        targets.len()
                                    ))
                                    .small()
                                    .strong(),
                                );
                                if ui.button("批量克隆已选课时").clicked() {
                                    action = TreeAction::BatchCloneLessons(targets.clone());
                                    multi_selected.clear();
                                    ui.close_menu();
                                }
                                if ui.button("批量删除已选课时...").clicked() {
                                    *pending_delete =
                                        Some(PendingTreeDelete::BatchLessons { targets });
                                    ui.close_menu();
                                }
                                ui.separator();
                            }
                            if ui.button("AI 编辑此课时").clicked() {
                                ext_action = TreeExternalAction::RequestAiEdit(node.clone());
                                ui.close_menu();
                            }
                            if ui.button("AI 修正此课时").clicked() {
                                ext_action = TreeExternalAction::RequestAiFix(node.clone());
                                ui.close_menu();
                            }
                            ui.menu_button("套用预设", |ui| {
                                for preset in LESSON_PRESETS {
                                    if ui
                                        .button(format!(
                                            "{} — {}",
                                            preset.label, preset.description
                                        ))
                                        .clicked()
                                    {
                                        action = TreeAction::ApplyPresetLesson(
                                            sec_id_str.to_string(),
                                            unit_id_str.to_string(),
                                            lesson_id_str.to_string(),
                                            preset.id.to_string(),
                                        );
                                        ui.close_menu();
                                    }
                                }
                            });
                            ui.separator();
                            if ui.button("重命名 (F2)").clicked() {
                                action = TreeAction::StartRename(node, name.clone());
                                ui.close_menu();
                            }
                            if ui.button("克隆课时").clicked() {
                                action = TreeAction::CloneLesson(
                                    sec_id_str.to_string(),
                                    unit_id_str.to_string(),
                                    lesson_id_str.to_string(),
                                );
                                ui.close_menu();
                            }
                            if ui.button("上移 (Ctrl+↑)").clicked() {
                                action = TreeAction::MoveLesson(
                                    sec_id_str.to_string(),
                                    unit_id_str.to_string(),
                                    lesson_id_str.to_string(),
                                    -1,
                                );
                                ui.close_menu();
                            }
                            if ui.button("下移 (Ctrl+↓)").clicked() {
                                action = TreeAction::MoveLesson(
                                    sec_id_str.to_string(),
                                    unit_id_str.to_string(),
                                    lesson_id_str.to_string(),
                                    1,
                                );
                                ui.close_menu();
                            }
                            ui.menu_button("移动到其他 Unit", |ui| {
                                for s in &store.bundle.sections {
                                    for u in &s.units {
                                        if s.id == sec_id_str && u.id == unit_id_str {
                                            continue;
                                        }
                                        if ui.button(format!("{} / {}", s.name, u.name)).clicked() {
                                            action = TreeAction::ReparentLesson(
                                                sec_id_str.to_string(),
                                                unit_id_str.to_string(),
                                                lesson_id_str.to_string(),
                                                s.id.clone(),
                                                u.id.clone(),
                                                None,
                                            );
                                            ui.close_menu();
                                        }
                                    }
                                }
                            });
                            ui.separator();
                            if ui.button("删除课时 (Del)").clicked() {
                                action = TreeAction::ConfirmDeleteLesson(
                                    sec_id_str.to_string(),
                                    unit_id_str.to_string(),
                                    lesson_id_str.to_string(),
                                );
                                ui.close_menu();
                            }
                        });
                    }
                }
            }
        });

    if let Some(sid) = toggle_section {
        if !state.collapsed_sections.remove(&sid) {
            state.collapsed_sections.insert(sid);
        }
        state.collapse_version = state.collapse_version.wrapping_add(1);
    }
    if let Some(unit_key) = toggle_unit {
        if !state.collapsed_units.remove(&unit_key) {
            state.collapsed_units.insert(unit_key);
        }
        state.collapse_version = state.collapse_version.wrapping_add(1);
    }

    // TreeSidebar bottom mini toolbar (Move Up/Down, contextual + Unit/Lesson, Teacher toggle)
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let can_move = !matches!(selected, SelectedNode::None);
        if ui
            .add_enabled(can_move, egui::Button::new("⬆").small())
            .on_hover_text("上移当前节点 (Ctrl+↑)")
            .clicked()
        {
            match selected.clone() {
                SelectedNode::Section(sid) => action = TreeAction::MoveSection(sid, -1),
                SelectedNode::Unit { section_id, unit_id } => {
                    action = TreeAction::MoveUnit(section_id, unit_id, -1)
                }
                SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } => action = TreeAction::MoveLesson(section_id, unit_id, lesson_id, -1),
                SelectedNode::None => {}
            }
        }
        if ui
            .add_enabled(can_move, egui::Button::new("⬇").small())
            .on_hover_text("下移当前节点 (Ctrl+↓)")
            .clicked()
        {
            match selected.clone() {
                SelectedNode::Section(sid) => action = TreeAction::MoveSection(sid, 1),
                SelectedNode::Unit { section_id, unit_id } => {
                    action = TreeAction::MoveUnit(section_id, unit_id, 1)
                }
                SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } => action = TreeAction::MoveLesson(section_id, unit_id, lesson_id, 1),
                SelectedNode::None => {}
            }
        }
        match selected.clone() {
            SelectedNode::Section(sid) => {
                if ui.small_button("+ 单元").clicked() {
                    action = TreeAction::AddUnit(sid);
                }
            }
            SelectedNode::Unit { section_id, unit_id }
            | SelectedNode::Lesson {
                section_id,
                unit_id,
                ..
            } => {
                if ui.small_button("+ 课时").clicked() {
                    ext_action = TreeExternalAction::OpenNewLessonWizard {
                        section_id,
                        unit_id,
                    };
                }
            }
            SelectedNode::None => {}
        }
        if ui
            .small_button("🎓 教师")
            .on_hover_text("切换/聚焦教师模式")
            .clicked()
        {
            ext_action = TreeExternalAction::ToggleTeacherPane;
        }
        if let Some(cur_name) = current_node_name(store, selected) {
            ui.weak(format!("当前: {cur_name}"));
        }
    });

    match action {
        TreeAction::None => {}
        TreeAction::CloneSection(sid) => {
            if let Some(new_sid) = store.clone_section(&sid) {
                *selected = SelectedNode::Section(new_sid.clone());
                ext_action =
                    TreeExternalAction::Toast(format!("已克隆章节 `{new_sid}`（支持 Undo）"), false);
            }
        }
        TreeAction::ConfirmDeleteSection(sid) => {
            state.pending_delete = build_delete_section(store, &sid);
        }
        TreeAction::MoveSection(sid, delta) => {
            store.move_section(&sid, delta);
        }
        TreeAction::MoveSectionToIndex(sid, to_idx) => {
            if let Some(from_idx) = store.bundle.sections.iter().position(|s| s.id == sid) {
                store.move_section(&sid, to_idx as isize - from_idx as isize);
            }
        }
        TreeAction::AddUnit(sid) => {
            if let Some(uid) = store.add_unit(&sid, "新单元") {
                *selected = SelectedNode::Unit {
                    section_id: sid,
                    unit_id: uid,
                };
            }
        }
        TreeAction::CloneUnit(sid, uid) => {
            if let Some(new_uid) = store.clone_unit(&sid, &uid) {
                *selected = SelectedNode::Unit {
                    section_id: sid,
                    unit_id: new_uid.clone(),
                };
                ext_action =
                    TreeExternalAction::Toast(format!("已克隆单元 `{new_uid}`（支持 Undo）"), false);
            }
        }
        TreeAction::ConfirmDeleteUnit(sid, uid) => {
            state.pending_delete = build_delete_unit(store, &sid, &uid);
        }
        TreeAction::MoveUnit(sid, uid, delta) => {
            store.move_unit(&sid, &uid, delta);
        }
        TreeAction::ReparentUnit(from_s, uid, to_s, at) => {
            if store.reparent_unit_at(&from_s, &uid, &to_s, at) {
                *selected = SelectedNode::Unit {
                    section_id: to_s,
                    unit_id: uid,
                };
            }
        }
        TreeAction::AddLesson(sid, uid, tpl) => {
            if let Some(lid) = store.add_lesson(&sid, &uid, format!("新{}", tpl.label()), tpl) {
                *selected = SelectedNode::Lesson {
                    section_id: sid,
                    unit_id: uid,
                    lesson_id: lid,
                };
            }
        }
        TreeAction::ApplyPresetLesson(sid, uid, lid, preset_id) => {
            if store.apply_preset_to_lesson(&sid, &uid, &lid, &preset_id) {
                ext_action = TreeExternalAction::Toast(
                    format!("已为课时 `{lid}` 套用预设 `{preset_id}`"),
                    false,
                );
            }
        }
        TreeAction::CloneLesson(sid, uid, lid) => {
            if let Some(new_id) = store.clone_lesson(&sid, &uid, &lid) {
                *selected = SelectedNode::Lesson {
                    section_id: sid,
                    unit_id: uid,
                    lesson_id: new_id,
                };
            }
        }
        TreeAction::BatchCloneLessons(targets) => {
            let n = store.clone_lessons_batch(&targets);
            ext_action = TreeExternalAction::Toast(format!("已批量克隆 {n} 节课时"), false);
        }
        TreeAction::ConfirmDeleteLesson(sid, uid, lid) => {
            state.pending_delete = build_delete_lesson(store, &sid, &uid, &lid);
        }
        TreeAction::MoveLesson(sid, uid, lid, delta) => {
            store.move_lesson(&sid, &uid, &lid, delta);
        }
        TreeAction::ReparentLesson(fs, fu, lid, ts, tu, at) => {
            if store.reparent_lesson_at(&fs, &fu, &lid, &ts, &tu, at) {
                *selected = SelectedNode::Lesson {
                    section_id: ts,
                    unit_id: tu,
                    lesson_id: lid,
                };
            }
        }
        TreeAction::StartRename(node, name) => {
            state.rename_target = Some(node);
            state.rename_draft = name;
        }
    }

    // Inline Rename Modal (F2, Esc closes)
    if let Some(target) = state.rename_target.clone() {
        let mut open = true;
        let mut commit = false;
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            open = false;
        }
        responsive_window("重命名节点", ui.ctx(), [340.0, 120.0])
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                let w = clamped_field_width(ui, 280.0, 16.0);
                let resp = ui.add(
                    TextEdit::singleline(&mut state.rename_draft).desired_width(w),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    commit = true;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, None, "确认").clicked() {
                        commit = true;
                    }
                    if secondary_button(ui, None, "取消").clicked() {
                        state.rename_target = None;
                    }
                });
            });
        if commit {
            let trimmed = state.rename_draft.trim().to_string();
            if !trimmed.is_empty() {
                match target {
                    SelectedNode::Section(sid) => {
                        store.rename_section(&sid, trimmed);
                    }
                    SelectedNode::Unit {
                        section_id,
                        unit_id,
                    } => {
                        store.rename_unit(&section_id, &unit_id, trimmed);
                    }
                    SelectedNode::Lesson {
                        section_id,
                        unit_id,
                        lesson_id,
                    } => {
                        store.rename_lesson(&section_id, &unit_id, &lesson_id, trimmed);
                    }
                    SelectedNode::None => {}
                }
            }
            state.rename_target = None;
        } else if !open {
            state.rename_target = None;
        }
    }

    // Destructive Delete Confirmation Modal (with prerequisite reference check & Esc dismiss)
    if let Some(pending) = state.pending_delete.clone() {
        let mut open = true;
        let mut confirmed = false;
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            open = false;
        }
        responsive_window("确认删除课程节点", ui.ctx(), [400.0, 180.0])
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| match &pending {
                PendingTreeDelete::Section {
                    id,
                    name,
                    blocking_refs,
                } => {
                    ui.strong(format!("确定要删除章节「{name}」(`{id}`) 吗？"));
                    if !blocking_refs.is_empty() {
                        ui.colored_label(
                            p.danger,
                            format!(
                                "先修依赖拦截：以下章节将 `{id}` 设为先修章节，请先解除引用：\n{}",
                                blocking_refs.join("、")
                            ),
                        );
                    } else {
                        ui.label(RichText::new("删除后可通过 Ctrl+Z 撤销。").small().color(p.text_muted));
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled_ui(blocking_refs.is_empty(), |ui| {
                                danger_button(ui, Some(Icon::Trash), "确认删除").clicked()
                            })
                            .inner
                        {
                            confirmed = true;
                        }
                        if secondary_button(ui, None, "取消").clicked() {
                            state.pending_delete = None;
                        }
                    });
                }
                PendingTreeDelete::Unit {
                    unit_id,
                    name,
                    blocking_refs,
                    ..
                } => {
                    ui.strong(format!("确定要删除单元「{name}」(`{unit_id}`) 及其下属课时吗？"));
                    if !blocking_refs.is_empty() {
                        ui.colored_label(
                            p.warn,
                            format!("注意：以下单元先修依赖了 `{unit_id}`：{}", blocking_refs.join("、")),
                        );
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if danger_button(ui, Some(Icon::Trash), "确认删除").clicked() {
                            confirmed = true;
                        }
                        if secondary_button(ui, None, "取消").clicked() {
                            state.pending_delete = None;
                        }
                    });
                }
                PendingTreeDelete::Lesson {
                    lesson_id,
                    name,
                    blocking_refs,
                    ..
                } => {
                    ui.strong(format!("确定要删除课时「{name}」(`{lesson_id}`) 吗？"));
                    if !blocking_refs.is_empty() {
                        ui.colored_label(
                            p.warn,
                            format!(
                                "注意：以下课时先修依赖了 `{lesson_id}`：{}",
                                blocking_refs.join("、")
                            ),
                        );
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if danger_button(ui, Some(Icon::Trash), "确认删除").clicked() {
                            confirmed = true;
                        }
                        if secondary_button(ui, None, "取消").clicked() {
                            state.pending_delete = None;
                        }
                    });
                }
                PendingTreeDelete::BatchLessons { targets } => {
                    ui.strong(format!("确定要批量删除选中的 {} 节课时吗？", targets.len()));
                    ui.label(RichText::new("删除后可通过 Ctrl+Z 撤销。").small().color(p.text_muted));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if danger_button(ui, Some(Icon::Trash), "确认批量删除").clicked() {
                            confirmed = true;
                        }
                        if secondary_button(ui, None, "取消").clicked() {
                            state.pending_delete = None;
                        }
                    });
                }
            });

        if confirmed {
            match pending {
                PendingTreeDelete::Section { id, .. } => {
                    match store.delete_section_checked(&id) {
                        Ok(true) => {
                            *selected = SelectedNode::None;
                            ext_action = TreeExternalAction::Toast(format!("已删除章节 `{id}`"), false);
                        }
                        Ok(false) => {}
                        Err(refs) => {
                            ext_action = TreeExternalAction::Toast(
                                format!("删除被先修引用拦截：{}", refs.join(", ")),
                                true,
                            );
                        }
                    }
                }
                PendingTreeDelete::Unit {
                    section_id,
                    unit_id,
                    ..
                } => {
                    if store.delete_unit(&section_id, &unit_id) {
                        *selected = SelectedNode::Section(section_id);
                    }
                }
                PendingTreeDelete::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                    ..
                } => {
                    if store.delete_lesson(&section_id, &unit_id, &lesson_id) {
                        *selected = SelectedNode::Unit {
                            section_id,
                            unit_id,
                        };
                    }
                }
                PendingTreeDelete::BatchLessons { targets } => {
                    store.delete_lessons_batch(&targets);
                    state.multi_selected.clear();
                    *selected = SelectedNode::None;
                }
            }
            state.pending_delete = None;
        } else if !open {
            state.pending_delete = None;
        }
    }

    ext_action
}

fn apply_batch_template_with_granular_undo(
    store: &mut CourseStore,
    targets: &[(String, String, String)],
    template: TemplateType,
) -> usize {
    if targets.is_empty() {
        return 0;
    }
    // Choose the narrowest granular Undo scope that covers all targets atomically.
    if targets.len() == 1 {
        let (fs, fu, lid) = &targets[0];
        let before = store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == *fs)
            .and_then(|s| s.units.iter().find(|u| u.id == *fu))
            .and_then(|u| u.lessons.iter().find(|l| l.id == *lid))
            .cloned();
        if let Some(before_lesson) = before {
            store.push_lesson_undo(fs.clone(), fu.clone(), lid.clone(), before_lesson, None);
            if let Some(lesson) = store
                .bundle
                .sections
                .iter_mut()
                .find(|s| s.id == *fs)
                .and_then(|s| s.units.iter_mut().find(|u| u.id == *fu))
                .and_then(|u| u.lessons.iter_mut().find(|l| l.id == *lid))
            {
                switch_template(lesson, template);
                store.mark_structure_mutated();
                return 1;
            }
        }
        return 0;
    }

    let first_sec = &targets[0].0;
    let first_unit = &targets[0].1;
    let same_sec = targets.iter().all(|(s, _, _)| s == first_sec);
    let same_unit = same_sec && targets.iter().all(|(_, u, _)| u == first_unit);

    if same_unit {
        if let Some(before_unit) = store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == *first_sec)
            .and_then(|s| s.units.iter().find(|u| u.id == *first_unit))
            .cloned()
        {
            store.push_unit_undo(first_sec.clone(), first_unit.clone(), before_unit, None);
        }
    } else if same_sec {
        if let Some(before_sec) = store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == *first_sec)
            .cloned()
        {
            let before_shell = store
                .bundle
                .index
                .sections
                .iter()
                .find(|s| s.id == *first_sec)
                .cloned();
            store.push_section_undo(first_sec.clone(), before_sec, before_shell, None);
        }
    } else {
        store.push_undo();
    }

    let mut changed_n = 0usize;
    for (fs, fu, lid) in targets {
        if let Some(lesson) = store
            .bundle
            .sections
            .iter_mut()
            .find(|s| s.id == *fs)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == *fu))
            .and_then(|u| u.lessons.iter_mut().find(|l| l.id == *lid))
        {
            switch_template(lesson, template);
            changed_n += 1;
        }
    }
    if changed_n > 0 {
        store.mark_structure_mutated();
    }
    changed_n
}

fn adjacent_section_id(store: &CourseStore, cur_sec_id: &str, delta: isize) -> Option<String> {
    let idx = store.bundle.sections.iter().position(|s| s.id == cur_sec_id)?;
    let target = idx as isize + delta;
    if target < 0 || target as usize >= store.bundle.sections.len() {
        return None;
    }
    Some(store.bundle.sections[target as usize].id.clone())
}

fn adjacent_unit_id(
    store: &CourseStore,
    cur_sec_id: &str,
    cur_unit_id: &str,
    delta: isize,
) -> Option<(String, String)> {
    let all: Vec<(String, String)> = store
        .bundle
        .sections
        .iter()
        .flat_map(|s| s.units.iter().map(move |u| (s.id.clone(), u.id.clone())))
        .collect();
    let idx = all
        .iter()
        .position(|(s, u)| s == cur_sec_id && u == cur_unit_id)?;
    let target = idx as isize + delta;
    if target < 0 || target as usize >= all.len() {
        return None;
    }
    Some(all[target as usize].clone())
}

fn build_delete_section(store: &CourseStore, sid: &str) -> Option<PendingTreeDelete> {
    let sec = store.bundle.sections.iter().find(|s| s.id == sid)?;
    let blocking_refs: Vec<String> = store
        .bundle
        .sections
        .iter()
        .filter(|s| {
            s.id != sid
                && s.prerequisite_section_ids
                    .as_ref()
                    .is_some_and(|ids| ids.iter().any(|x| x == sid))
        })
        .map(|s| format!("{} ({})", s.name, s.id))
        .collect();
    Some(PendingTreeDelete::Section {
        id: sec.id.clone(),
        name: sec.name.clone(),
        blocking_refs,
    })
}

fn build_delete_unit(store: &CourseStore, sid: &str, uid: &str) -> Option<PendingTreeDelete> {
    let sec = store.bundle.sections.iter().find(|s| s.id == sid)?;
    let unit = sec.units.iter().find(|u| u.id == uid)?;
    let blocking_refs: Vec<String> = sec
        .units
        .iter()
        .filter(|u| {
            u.id != uid
                && u.prerequisite_unit_ids
                    .as_ref()
                    .is_some_and(|ids| ids.iter().any(|x| x == uid))
        })
        .map(|u| format!("{} ({})", u.name, u.id))
        .collect();
    Some(PendingTreeDelete::Unit {
        section_id: sid.to_string(),
        unit_id: uid.to_string(),
        name: unit.name.clone(),
        blocking_refs,
    })
}

fn build_delete_lesson(
    store: &CourseStore,
    sid: &str,
    uid: &str,
    lid: &str,
) -> Option<PendingTreeDelete> {
    let unit = store
        .bundle
        .sections
        .iter()
        .find(|s| s.id == sid)?
        .units
        .iter()
        .find(|u| u.id == uid)?;
    let lesson = unit.lessons.iter().find(|l| l.id == lid)?;
    let blocking_refs: Vec<String> = unit
        .lessons
        .iter()
        .filter(|l| l.id != lid && l.prerequisite_lesson_ids.iter().any(|x| x == lid))
        .map(|l| format!("{} ({})", l.name, l.id))
        .collect();
    Some(PendingTreeDelete::Lesson {
        section_id: sid.to_string(),
        unit_id: uid.to_string(),
        lesson_id: lid.to_string(),
        name: lesson.name.clone(),
        blocking_refs,
    })
}

fn current_node_name<'a>(store: &'a CourseStore, selected: &SelectedNode) -> Option<&'a str> {
    match selected {
        SelectedNode::None => None,
        SelectedNode::Section(sid) => store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == *sid)
            .map(|s| s.name.as_str()),
        SelectedNode::Unit {
            section_id,
            unit_id,
        } => store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == *section_id)
            .and_then(|s| s.units.iter().find(|u| u.id == *unit_id))
            .map(|u| u.name.as_str()),
        SelectedNode::Lesson {
            section_id,
            unit_id,
            lesson_id,
        } => store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == *section_id)
            .and_then(|s| s.units.iter().find(|u| u.id == *unit_id))
            .and_then(|u| u.lessons.iter().find(|l| l.id == *lesson_id))
            .map(|l| l.name.as_str()),
    }
}
