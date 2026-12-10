//! Three-level course tree sidebar (Section -> Unit -> Lesson) with drag-and-drop reorder/reparent
//! (with theme accent insertion indicator), Ctrl/Shift multi-select + batch move/clone/delete/preset,
//! delete confirmation + prerequisite reference checks, Ctrl+F search focus, F2/Del/Backspace/
//! Up/Down/Ctrl+Up/Down cross-parent shortcuts, and full AI/preset context menus.

use std::collections::BTreeSet;

use egui::{Color32, Id, Key, RichText, ScrollArea, Stroke, TextEdit, Ui};
use turna_course_core::{switch_template, CourseStore, TemplateType, LESSON_PRESETS};

use crate::icons::Icon;
use crate::theme::{palette, DANGER_RED, WARN_AMBER};
use crate::ui_kit::{ghost_button, icon_only_button, inset_panel, pill_badge, soft_badge};
use crate::views::SelectedNode;

#[derive(Debug, Clone)]
enum DragPayload {
    Section(String),
    Unit {
        section_id: String,
        unit_id: String,
    },
    Lesson {
        section_id: String,
        unit_id: String,
        lesson_id: String,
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

    // Build flat ordered visible node list for Up/Down keyboard navigation and Shift multi-select
    let flat_nodes = collect_flat_nodes(store);
    let flat_lessons: Vec<(String, String, String)> = store
        .bundle
        .sections
        .iter()
        .flat_map(|s| {
            s.units.iter().flat_map(move |u| {
                u.lessons
                    .iter()
                    .map(move |l| (s.id.clone(), u.id.clone(), l.id.clone()))
            })
        })
        .collect();

    // Keyboard shortcuts
    if ui.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
        state.focus_search_requested = true;
    }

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
        } else if (plain_up || plain_down) && !flat_nodes.is_empty() {
            if let Some(pos) = flat_nodes.iter().position(|n| n == selected) {
                let next_pos = if plain_up {
                    pos.saturating_sub(1)
                } else {
                    (pos + 1).min(flat_nodes.len() - 1)
                };
                *selected = flat_nodes[next_pos].clone();
            } else {
                *selected = flat_nodes[0].clone();
            }
        }
    }

    let p = palette(ui.ctx());
    inset_panel(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(Icon::Search.widget(14.0, p.text_muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_only_button(ui, Icon::Plus, 15.0, false)
                    .on_hover_text("新增 Section")
                    .clicked()
                {
                    let id = store.add_section("新章节", Some("A1".to_string()));
                    *selected = SelectedNode::Section(id);
                }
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
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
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

    let all_sections: Vec<(String, String)> = store
        .bundle
        .sections
        .iter()
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();
    let all_units: Vec<(String, String, String)> = store
        .bundle
        .sections
        .iter()
        .flat_map(|s| {
            s.units
                .iter()
                .map(move |u| (s.id.clone(), u.id.clone(), format!("{} / {}", s.name, u.name)))
        })
        .collect();

    // Multi-select batch action bar (shows whenever multi_selected is non-empty, including Ctrl/Shift clicks)
    if !state.multi_selected.is_empty() {
        let targets: Vec<(String, String, String)> = state.multi_selected.iter().cloned().collect();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(format!("已选 {} 课", targets.len()));
                if ui.small_button("克隆").clicked() {
                    store.clone_lessons_batch(&targets);
                    state.multi_selected.clear();
                }
                if ui.small_button("删除").clicked() {
                    state.pending_delete = Some(PendingTreeDelete::BatchLessons {
                        targets: targets.clone(),
                    });
                }
                if ui.small_button("清空").clicked() {
                    state.multi_selected.clear();
                }
            });
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("batch_preset_combo")
                    .selected_text(
                        LESSON_PRESETS
                            .iter()
                            .find(|p| p.id == state.batch_preset_id)
                            .map(|p| p.label)
                            .unwrap_or("选预设"),
                    )
                    .width(115.0)
                    .show_ui(ui, |ui| {
                        for p in LESSON_PRESETS {
                            ui.selectable_value(
                                &mut state.batch_preset_id,
                                p.id.to_string(),
                                p.label,
                            );
                        }
                    });
                if ui.small_button("批量套预设").clicked() {
                    store.apply_preset_batch(&targets, &state.batch_preset_id);
                    state.multi_selected.clear();
                }
            });
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("batch_tpl_combo")
                    .selected_text(state.batch_template.label())
                    .width(115.0)
                    .show_ui(ui, |ui| {
                        for tpl in TemplateType::ALL {
                            ui.selectable_value(&mut state.batch_template, *tpl, tpl.label());
                        }
                    });
                if ui.small_button("批量改模板").clicked() {
                    store.push_undo();
                    let mut changed_n = 0usize;
                    for (fs, fu, lid) in &targets {
                        if let Some(lesson) = store
                            .bundle
                            .sections
                            .iter_mut()
                            .find(|s| s.id == *fs)
                            .and_then(|s| s.units.iter_mut().find(|u| u.id == *fu))
                            .and_then(|u| u.lessons.iter_mut().find(|l| l.id == *lid))
                        {
                            switch_template(lesson, state.batch_template);
                            changed_n += 1;
                        }
                    }
                    state.multi_selected.clear();
                    ext_action = TreeExternalAction::Toast(
                        format!(
                            "已将 {changed_n} 节课时切换为「{}」模板（支持 Undo）",
                            state.batch_template.label()
                        ),
                        false,
                    );
                }
            });
            if !all_units.is_empty() {
                ui.horizontal(|ui| {
                    let cur_lbl = state
                        .batch_move_target
                        .as_ref()
                        .and_then(|(ts, tu)| {
                            all_units
                                .iter()
                                .find(|(s, u, _)| s == ts && u == tu)
                                .map(|(_, _, l)| l.as_str())
                        })
                        .unwrap_or("选择目标 Unit...");
                    egui::ComboBox::from_id_salt("batch_move_unit_combo")
                        .selected_text(cur_lbl)
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            for (ts, tu, lbl) in &all_units {
                                ui.selectable_value(
                                    &mut state.batch_move_target,
                                    Some((ts.clone(), tu.clone())),
                                    lbl,
                                );
                            }
                        });
                    if ui
                        .add_enabled(
                            state.batch_move_target.is_some(),
                            egui::Button::new("批量移动").small(),
                        )
                        .clicked()
                    {
                        if let Some((ts, tu)) = state.batch_move_target.clone() {
                            // Single atomic Undo snapshot for batch move!
                            let moved = store.move_lessons_batch(&targets, &ts, &tu);
                            state.multi_selected.clear();
                            ext_action = TreeExternalAction::Toast(
                                format!("已批量移动 {moved} 节课时（支持单步 Undo）"),
                                false,
                            );
                        }
                    }
                });
            }
        });
    }

    ui.separator();

    let query = state.search.trim().to_lowercase();
    let mut action = TreeAction::None;
    let force_open = state.force_open.take();

    ScrollArea::vertical()
        .id_salt("course_tree_scroll")
        .show(ui, |ui| {
            for (sec_idx, section) in store.bundle.sections.iter().enumerate() {
                let sec_matches = query.is_empty()
                    || section.name.to_lowercase().contains(&query)
                    || section.id.to_lowercase().contains(&query);

                let any_child_matches = section.units.iter().any(|u| {
                    u.name.to_lowercase().contains(&query)
                        || u.id.to_lowercase().contains(&query)
                        || u.lessons.iter().any(|l| {
                            l.name.to_lowercase().contains(&query)
                                || l.id.to_lowercase().contains(&query)
                                || l.template_type().as_str().contains(&query)
                                || l.template_type().label().contains(&query)
                        })
                });

                if !sec_matches && !any_child_matches {
                    continue;
                }

                let mut sec_header = egui::CollapsingHeader::new(
                    RichText::new(format!("{} ({})", section.name, section.units.len())).strong(),
                )
                .id_salt(format!("sec-{}", section.id))
                .default_open(section.units.len() <= 8);
                if let Some(open_flag) = force_open {
                    sec_header = sec_header.open(Some(open_flag));
                } else if !query.is_empty() {
                    // Force expand matching ancestors even if previously collapsed in egui memory.
                    sec_header = sec_header.open(Some(true));
                }

                let sec_resp = sec_header.show(ui, |ui| {
                    for (unit_idx, unit) in section.units.iter().enumerate() {
                        let unit_matches = query.is_empty()
                            || sec_matches
                            || unit.name.to_lowercase().contains(&query)
                            || unit.id.to_lowercase().contains(&query);
                        let any_lesson_matches = unit.lessons.iter().any(|l| {
                            l.name.to_lowercase().contains(&query)
                                || l.id.to_lowercase().contains(&query)
                                || l.template_type().as_str().contains(&query)
                                || l.template_type().label().contains(&query)
                        });
                        if !unit_matches && !any_lesson_matches {
                            continue;
                        }

                        let mut unit_header = egui::CollapsingHeader::new(format!(
                            "{} ({})",
                            unit.name,
                            unit.lessons.len()
                        ))
                        .id_salt(format!("unit-{}", unit.id))
                        .default_open(unit.lessons.len() <= 10);
                        if let Some(open_flag) = force_open {
                            unit_header = unit_header.open(Some(open_flag));
                        } else if !query.is_empty() {
                            unit_header = unit_header.open(Some(true));
                        }

                        let unit_resp = unit_header.show(ui, |ui| {
                            for (lesson_idx, lesson) in unit.lessons.iter().enumerate() {
                                let lesson_matches = query.is_empty()
                                    || unit_matches
                                    || lesson.name.to_lowercase().contains(&query)
                                    || lesson.id.to_lowercase().contains(&query)
                                    || lesson.template_type().as_str().contains(&query)
                                    || lesson.template_type().label().contains(&query);
                                if !lesson_matches {
                                    continue;
                                }

                                let is_sel = matches!(
                                    selected,
                                    SelectedNode::Lesson { lesson_id, .. } if lesson_id == &lesson.id
                                );
                                let tpl = lesson.template_type();
                                let [r, g, b] = tpl.badge_rgb();
                                let badge_color = Color32::from_rgb(r, g, b);
                                let key = (section.id.clone(), unit.id.clone(), lesson.id.clone());
                                let is_multi = state.multi_selected.contains(&key);

                                let row_resp = ui
                                    .horizontal(|ui| {
                                        if state.multi_select_mode || is_multi {
                                            let mut checked = is_multi;
                                            if ui.checkbox(&mut checked, "").changed() {
                                                if checked {
                                                    state.multi_selected.insert(key.clone());
                                                } else {
                                                    state.multi_selected.remove(&key);
                                                }
                                            }
                                        }
                                        pill_badge(ui, tpl.label(), badge_color, Color32::WHITE);
                                        let resp = ui
                                            .dnd_drag_source(
                                                Id::new(("dnd_lesson", &lesson.id)),
                                                DragPayload::Lesson {
                                                    section_id: section.id.clone(),
                                                    unit_id: unit.id.clone(),
                                                    lesson_id: lesson.id.clone(),
                                                },
                                                |ui| ui.selectable_label(is_sel || is_multi, &lesson.name),
                                            )
                                            .response;
                                        if lesson.is_empty() {
                                            soft_badge(ui, "空", WARN_AMBER);
                                        }
                                        resp
                                    })
                                    .inner;

                                // Drop target on Lesson row (draws theme accent insertion line)
                                if let Some(payload) = row_resp.dnd_hover_payload::<DragPayload>() {
                                    if matches!(*payload, DragPayload::Lesson { .. }) {
                                        let rect = row_resp.rect;
                                        ui.painter().line_segment(
                                            [rect.left_bottom(), rect.right_bottom()],
                                            Stroke::new(2.0_f32, p.accent),
                                        );
                                    }
                                }
                                if let Some(payload) = row_resp.dnd_release_payload::<DragPayload>()
                                {
                                    if let DragPayload::Lesson {
                                        section_id: fs,
                                        unit_id: fu,
                                        lesson_id: fl,
                                    } = (*payload).clone()
                                    {
                                        if fl != lesson.id {
                                            if fs == section.id && fu == unit.id {
                                                if let (Some(from_i), Some(to_i)) = (
                                                    unit.lessons.iter().position(|x| x.id == fl),
                                                    unit.lessons
                                                        .iter()
                                                        .position(|x| x.id == lesson.id),
                                                ) {
                                                    let delta = to_i as isize - from_i as isize;
                                                    action =
                                                        TreeAction::MoveLesson(fs, fu, fl, delta);
                                                }
                                            } else {
                                                action = TreeAction::ReparentLesson(
                                                    fs,
                                                    fu,
                                                    fl,
                                                    section.id.clone(),
                                                    unit.id.clone(),
                                                    Some(lesson_idx),
                                                );
                                            }
                                        }
                                    }
                                }

                                if row_resp.clicked() {
                                    let ctrl = ui.input(|i| i.modifiers.command);
                                    let shift = ui.input(|i| i.modifiers.shift);
                                    if ctrl {
                                        if state.multi_selected.contains(&key) {
                                            state.multi_selected.remove(&key);
                                        } else {
                                            state.multi_selected.insert(key.clone());
                                        }
                                        state.last_clicked_lesson = Some(key.clone());
                                    } else if shift {
                                        if let Some(ref anchor) = state.last_clicked_lesson {
                                            if let (Some(a), Some(b)) = (
                                                flat_lessons.iter().position(|k| k == anchor),
                                                flat_lessons.iter().position(|k| k == &key),
                                            ) {
                                                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                                                for k in &flat_lessons[lo..=hi] {
                                                    state.multi_selected.insert(k.clone());
                                                }
                                            }
                                        } else {
                                            state.multi_selected.insert(key.clone());
                                            state.last_clicked_lesson = Some(key.clone());
                                        }
                                    } else {
                                        state.last_clicked_lesson = Some(key.clone());
                                        *selected = SelectedNode::Lesson {
                                            section_id: section.id.clone(),
                                            unit_id: unit.id.clone(),
                                            lesson_id: lesson.id.clone(),
                                        };
                                    }
                                }

                                row_resp.context_menu(|ui| {
                                    let node = SelectedNode::Lesson {
                                        section_id: section.id.clone(),
                                        unit_id: unit.id.clone(),
                                        lesson_id: lesson.id.clone(),
                                    };
                                    if state.multi_selected.len() > 1
                                        && state.multi_selected.contains(&key)
                                    {
                                        let targets: Vec<(String, String, String)> =
                                            state.multi_selected.iter().cloned().collect();
                                        ui.label(
                                            RichText::new(format!("批量操作（已选 {} 课）", targets.len()))
                                                .small()
                                                .strong(),
                                        );
                                        if ui.button("批量克隆已选课时").clicked() {
                                            action = TreeAction::BatchCloneLessons(targets.clone());
                                            state.multi_selected.clear();
                                            ui.close_menu();
                                        }
                                        if ui.button("批量删除已选课时...").clicked() {
                                            state.pending_delete =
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
                                                    section.id.clone(),
                                                    unit.id.clone(),
                                                    lesson.id.clone(),
                                                    preset.id.to_string(),
                                                );
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                    ui.separator();
                                    if ui.button("重命名 (F2)").clicked() {
                                        action = TreeAction::StartRename(node, lesson.name.clone());
                                        ui.close_menu();
                                    }
                                    if ui.button("克隆课时").clicked() {
                                        action = TreeAction::CloneLesson(
                                            section.id.clone(),
                                            unit.id.clone(),
                                            lesson.id.clone(),
                                        );
                                        ui.close_menu();
                                    }
                                    if ui.button("上移 (Ctrl+↑)").clicked() {
                                        action = TreeAction::MoveLesson(
                                            section.id.clone(),
                                            unit.id.clone(),
                                            lesson.id.clone(),
                                            -1,
                                        );
                                        ui.close_menu();
                                    }
                                    if ui.button("下移 (Ctrl+↓)").clicked() {
                                        action = TreeAction::MoveLesson(
                                            section.id.clone(),
                                            unit.id.clone(),
                                            lesson.id.clone(),
                                            1,
                                        );
                                        ui.close_menu();
                                    }
                                    ui.menu_button("移动到其他 Unit", |ui| {
                                        for (ts, tu, tlabel) in &all_units {
                                            if ts == &section.id && tu == &unit.id {
                                                continue;
                                            }
                                            if ui.button(tlabel).clicked() {
                                                action = TreeAction::ReparentLesson(
                                                    section.id.clone(),
                                                    unit.id.clone(),
                                                    lesson.id.clone(),
                                                    ts.clone(),
                                                    tu.clone(),
                                                    None,
                                                );
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                    ui.separator();
                                    if ui.button("删除课时 (Del)").clicked() {
                                        action = TreeAction::ConfirmDeleteLesson(
                                            section.id.clone(),
                                            unit.id.clone(),
                                            lesson.id.clone(),
                                        );
                                        ui.close_menu();
                                    }
                                });
                            }
                        });

                        // Unit header drag handle + drop target (CollapsingHeader header only has click sense,
                        // so register an explicit drag sense on the exact header rect).
                        let unit_drag_resp = ui.interact(
                            unit_resp.header_response.rect,
                            Id::new(("unit_dnd_drag", &section.id, &unit.id)),
                            egui::Sense::drag(),
                        );
                        if unit_drag_resp.drag_started() {
                            egui::DragAndDrop::set_payload(
                                ui.ctx(),
                                DragPayload::Unit {
                                    section_id: section.id.clone(),
                                    unit_id: unit.id.clone(),
                                },
                            );
                        }
                        if let Some(payload) = unit_resp.header_response.dnd_hover_payload::<DragPayload>()
                        {
                            if matches!(
                                *payload,
                                DragPayload::Lesson { .. } | DragPayload::Unit { .. }
                            ) {
                                let rect = unit_resp.header_response.rect;
                                ui.painter().line_segment(
                                    [rect.left_bottom(), rect.right_bottom()],
                                    Stroke::new(2.0_f32, p.accent),
                                );
                            }
                        }
                        if let Some(payload) =
                            unit_resp.header_response.dnd_release_payload::<DragPayload>()
                        {
                            match (*payload).clone() {
                                DragPayload::Lesson {
                                    section_id: fs,
                                    unit_id: fu,
                                    lesson_id: fl,
                                } if fs != section.id || fu != unit.id => {
                                    action = TreeAction::ReparentLesson(
                                        fs,
                                        fu,
                                        fl,
                                        section.id.clone(),
                                        unit.id.clone(),
                                        None,
                                    );
                                }
                                DragPayload::Unit {
                                    section_id: fs,
                                    unit_id: fu,
                                } if fu != unit.id => {
                                    if fs == section.id {
                                        if let (Some(fi), Some(ti)) = (
                                            section.units.iter().position(|x| x.id == fu),
                                            section.units.iter().position(|x| x.id == unit.id),
                                        ) {
                                            action = TreeAction::MoveUnit(
                                                fs,
                                                fu,
                                                ti as isize - fi as isize,
                                            );
                                        }
                                    } else {
                                        action = TreeAction::ReparentUnit(
                                            fs,
                                            fu,
                                            section.id.clone(),
                                            Some(unit_idx),
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }

                        if unit_resp.header_response.clicked() {
                            *selected = SelectedNode::Unit {
                                section_id: section.id.clone(),
                                unit_id: unit.id.clone(),
                            };
                        }
                        unit_resp.header_response.context_menu(|ui| {
                            let node = SelectedNode::Unit {
                                section_id: section.id.clone(),
                                unit_id: unit.id.clone(),
                            };
                            if ui.button("功能课向导 / 新建课时...").clicked() {
                                ext_action = TreeExternalAction::OpenNewLessonWizard {
                                    section_id: section.id.clone(),
                                    unit_id: unit.id.clone(),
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
                                            section.id.clone(),
                                            unit.id.clone(),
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
                                action = TreeAction::StartRename(node, unit.name.clone());
                                ui.close_menu();
                            }
                            if ui.button("克隆 Unit（自动重生成下属 ID）").clicked() {
                                action =
                                    TreeAction::CloneUnit(section.id.clone(), unit.id.clone());
                                ui.close_menu();
                            }
                            if ui.button("上移 Unit").clicked() {
                                action =
                                    TreeAction::MoveUnit(section.id.clone(), unit.id.clone(), -1);
                                ui.close_menu();
                            }
                            if ui.button("下移 Unit").clicked() {
                                action =
                                    TreeAction::MoveUnit(section.id.clone(), unit.id.clone(), 1);
                                ui.close_menu();
                            }
                            if all_sections.len() > 1 {
                                ui.menu_button("移动到其他 Section", |ui| {
                                    for (ts, tname) in &all_sections {
                                        if ts == &section.id {
                                            continue;
                                        }
                                        if ui.button(tname).clicked() {
                                            action = TreeAction::ReparentUnit(
                                                section.id.clone(),
                                                unit.id.clone(),
                                                ts.clone(),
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
                                    section.id.clone(),
                                    unit.id.clone(),
                                );
                                ui.close_menu();
                            }
                        });
                    }
                });

                // Section header drag source & drop target (explicit drag sense on header rect)
                let sec_drag_resp = ui.interact(
                    sec_resp.header_response.rect,
                    Id::new(("sec_dnd_drag", &section.id)),
                    egui::Sense::drag(),
                );
                if sec_drag_resp.drag_started() {
                    egui::DragAndDrop::set_payload(
                        ui.ctx(),
                        DragPayload::Section(section.id.clone()),
                    );
                }
                if let Some(payload) = sec_resp.header_response.dnd_hover_payload::<DragPayload>() {
                    if matches!(*payload, DragPayload::Section(_) | DragPayload::Unit { .. }) {
                        let rect = sec_resp.header_response.rect;
                        ui.painter().line_segment(
                            [rect.left_bottom(), rect.right_bottom()],
                            Stroke::new(2.0_f32, p.accent),
                        );
                    }
                }
                if let Some(payload) = sec_resp.header_response.dnd_release_payload::<DragPayload>()
                {
                    match (*payload).clone() {
                        DragPayload::Section(from_s) if from_s != section.id => {
                            action = TreeAction::MoveSectionToIndex(from_s, sec_idx);
                        }
                        DragPayload::Unit {
                            section_id: fs,
                            unit_id: fu,
                        } if fs != section.id => {
                            action = TreeAction::ReparentUnit(fs, fu, section.id.clone(), None);
                        }
                        _ => {}
                    }
                }

                if sec_resp.header_response.clicked() {
                    *selected = SelectedNode::Section(section.id.clone());
                }
                sec_resp.header_response.context_menu(|ui| {
                    let node = SelectedNode::Section(section.id.clone());
                    if ui.button("新增 Unit").clicked() {
                        action = TreeAction::AddUnit(section.id.clone());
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
                        action = TreeAction::StartRename(node, section.name.clone());
                        ui.close_menu();
                    }
                    if ui.button("克隆 Section（自动重生成下属 ID）").clicked() {
                        action = TreeAction::CloneSection(section.id.clone());
                        ui.close_menu();
                    }
                    if ui.button("上移 Section").clicked() {
                        action = TreeAction::MoveSection(section.id.clone(), -1);
                        ui.close_menu();
                    }
                    if ui.button("下移 Section").clicked() {
                        action = TreeAction::MoveSection(section.id.clone(), 1);
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("删除 Section").clicked() {
                        action = TreeAction::ConfirmDeleteSection(section.id.clone());
                        ui.close_menu();
                    }
                });
            }
        });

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
        egui::Window::new("重命名节点")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                let resp = ui.add(
                    TextEdit::singleline(&mut state.rename_draft).desired_width(280.0),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    commit = true;
                }
                ui.horizontal(|ui| {
                    if ui.button("确认").clicked() {
                        commit = true;
                    }
                    if ui.button("取消").clicked() {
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
        egui::Window::new("确认删除课程节点")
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
                            DANGER_RED,
                            format!(
                                "先修依赖拦截：以下章节将 `{id}` 设为先修章节，请先解除引用：\n{}",
                                blocking_refs.join("、")
                            ),
                        );
                    } else {
                        ui.weak("删除后可通过 Ctrl+Z 撤销。");
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(blocking_refs.is_empty(), egui::Button::new("确认删除"))
                            .clicked()
                        {
                            confirmed = true;
                        }
                        if ui.button("取消").clicked() {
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
                            WARN_AMBER,
                            format!("注意：以下单元先修依赖了 `{unit_id}`：{}", blocking_refs.join("、")),
                        );
                    }
                    ui.horizontal(|ui| {
                        if ui.button("确认删除").clicked() {
                            confirmed = true;
                        }
                        if ui.button("取消").clicked() {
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
                            WARN_AMBER,
                            format!(
                                "注意：以下课时先修依赖了 `{lesson_id}`：{}",
                                blocking_refs.join("、")
                            ),
                        );
                    }
                    ui.horizontal(|ui| {
                        if ui.button("确认删除").clicked() {
                            confirmed = true;
                        }
                        if ui.button("取消").clicked() {
                            state.pending_delete = None;
                        }
                    });
                }
                PendingTreeDelete::BatchLessons { targets } => {
                    ui.strong(format!("确定要批量删除选中的 {} 节课时吗？", targets.len()));
                    ui.weak("删除后可通过 Ctrl+Z 撤销。");
                    ui.horizontal(|ui| {
                        if ui.button("确认批量删除").clicked() {
                            confirmed = true;
                        }
                        if ui.button("取消").clicked() {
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

fn collect_flat_nodes(store: &CourseStore) -> Vec<SelectedNode> {
    let mut out = Vec::new();
    for s in &store.bundle.sections {
        out.push(SelectedNode::Section(s.id.clone()));
        for u in &s.units {
            out.push(SelectedNode::Unit {
                section_id: s.id.clone(),
                unit_id: u.id.clone(),
            });
            for l in &u.lessons {
                out.push(SelectedNode::Lesson {
                    section_id: s.id.clone(),
                    unit_id: u.id.clone(),
                    lesson_id: l.id.clone(),
                });
            }
        }
    }
    out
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

fn current_node_name(store: &CourseStore, selected: &SelectedNode) -> Option<String> {
    match selected {
        SelectedNode::None => None,
        SelectedNode::Section(sid) => store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == *sid)
            .map(|s| s.name.clone()),
        SelectedNode::Unit {
            section_id,
            unit_id,
        } => store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == *section_id)
            .and_then(|s| s.units.iter().find(|u| u.id == *unit_id))
            .map(|u| u.name.clone()),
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
            .map(|l| l.name.clone()),
    }
}
