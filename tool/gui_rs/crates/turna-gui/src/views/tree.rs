//! Three-level course tree sidebar (Section -> Unit -> Lesson) with multi-select batch ops,
//! cross-parent reparenting, F2/Delete/Ctrl+Up/Down shortcuts, expand/collapse all, and AI hooks.

use std::collections::BTreeSet;

use egui::{Color32, Key, RichText, ScrollArea, TextEdit, Ui};
use turna_course_core::{CourseStore, TemplateType, LESSON_PRESETS};

use crate::icons::Icon;
use crate::theme::{palette, WARN_AMBER};
use crate::ui_kit::{ghost_button, icon_only_button, inset_panel, pill_badge, soft_badge};
use crate::views::SelectedNode;

pub struct TreeState {
    pub search: String,
    pub multi_select_mode: bool,
    /// Selected lessons as `(section_id, unit_id, lesson_id)`.
    pub multi_selected: BTreeSet<(String, String, String)>,
    pub batch_preset_id: String,
    /// One-shot expand/collapse all directive (`Some(true)` = expand all, `Some(false)` = collapse all).
    pub force_open: Option<bool>,
    /// Inline rename modal state.
    pub rename_target: Option<SelectedNode>,
    pub rename_draft: String,
}

impl Default for TreeState {
    fn default() -> Self {
        Self {
            search: String::new(),
            multi_select_mode: false,
            multi_selected: BTreeSet::new(),
            batch_preset_id: LESSON_PRESETS
                .first()
                .map(|p| p.id.to_string())
                .unwrap_or_default(),
            force_open: None,
            rename_target: None,
            rename_draft: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum TreeExternalAction {
    None,
    OpenNewLessonWizard { section_id: String, unit_id: String },
    RequestAiEdit(SelectedNode),
    RequestAiFix(SelectedNode),
}

enum TreeAction {
    None,
    DeleteSection(String),
    MoveSection(String, isize),
    AddUnit(String),
    DeleteUnit(String, String),
    MoveUnit(String, String, isize),
    ReparentUnit(String, String, String),
    AddLesson(String, String, TemplateType),
    CloneLesson(String, String, String),
    DeleteLesson(String, String, String),
    MoveLesson(String, String, String, isize),
    ReparentLesson(String, String, String, String, String),
    StartRename(SelectedNode, String),
}

pub fn show_course_tree(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TreeState,
) -> TreeExternalAction {
    let mut ext_action = TreeExternalAction::None;

    // Keyboard shortcuts (when not typing in a text box)
    if !ui.ctx().wants_keyboard_input() {
        let f2 = ui.input(|i| i.key_pressed(Key::F2));
        let del = ui.input(|i| i.key_pressed(Key::Delete));
        let ctrl_up = ui.input(|i| i.modifiers.command && i.key_pressed(Key::ArrowUp));
        let ctrl_down = ui.input(|i| i.modifiers.command && i.key_pressed(Key::ArrowDown));

        if f2 {
            if let Some(cur_name) = current_node_name(store, selected) {
                state.rename_target = Some(selected.clone());
                state.rename_draft = cur_name;
            }
        } else if del {
            match selected.clone() {
                SelectedNode::Section(sid) => {
                    if store.delete_section(&sid) {
                        *selected = SelectedNode::None;
                    }
                }
                SelectedNode::Unit { section_id, unit_id } => {
                    if store.delete_unit(&section_id, &unit_id) {
                        *selected = SelectedNode::Section(section_id);
                    }
                }
                SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } => {
                    if store.delete_lesson(&section_id, &unit_id, &lesson_id) {
                        *selected = SelectedNode::Unit { section_id, unit_id };
                    }
                }
                SelectedNode::None => {}
            }
        } else if ctrl_up || ctrl_down {
            let delta = if ctrl_up { -1 } else { 1 };
            match selected.clone() {
                SelectedNode::Section(sid) => {
                    store.move_section(&sid, delta);
                }
                SelectedNode::Unit { section_id, unit_id } => {
                    store.move_unit(&section_id, &unit_id, delta);
                }
                SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } => {
                    store.move_lesson(&section_id, &unit_id, &lesson_id, delta);
                }
                SelectedNode::None => {}
            }
        }
    }

    let p = palette(ui.ctx());
    // Search + toolbar grouped in an inset header card above the tree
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
                ui.add(
                    TextEdit::singleline(&mut state.search)
                        .hint_text("搜索名称 / ID / 课型...")
                        .desired_width(f32::INFINITY),
                );
            });
        });

        ui.add_space(4.0);
        // Tree toolbar: Expand All / Collapse All / Multi-select toggle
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
                .on_hover_text("开启多选以批量删除 / 克隆 / 套用预设")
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

    // Multi-select batch action bar
    if state.multi_select_mode && !state.multi_selected.is_empty() {
        let targets: Vec<(String, String, String)> = state.multi_selected.iter().cloned().collect();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(format!("已选 {} 课", targets.len()));
                if ui.small_button("克隆").clicked() {
                    store.clone_lessons_batch(&targets);
                    state.multi_selected.clear();
                }
                if ui.small_button("🗑 删").clicked() {
                    store.delete_lessons_batch(&targets);
                    state.multi_selected.clear();
                    *selected = SelectedNode::None;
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
                    .width(120.0)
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
        });
    }

    ui.separator();

    // Snapshot target lists for reparent submenus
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

    let query = state.search.trim().to_lowercase();
    let mut action = TreeAction::None;
    let force_open = state.force_open.take();

    ScrollArea::vertical()
        .id_salt("course_tree_scroll")
        .show(ui, |ui| {
            for section in &store.bundle.sections {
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
                    RichText::new(format!("📂 {} ({})", section.name, section.units.len())).strong(),
                )
                .id_salt(format!("sec-{}", section.id))
                .default_open(section.units.len() <= 8 || !query.is_empty());
                if let Some(open_flag) = force_open {
                    sec_header = sec_header.open(Some(open_flag));
                }

                let sec_resp = sec_header.show(ui, |ui| {
                    for unit in &section.units {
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
                            "📘 {} ({})",
                            unit.name,
                            unit.lessons.len()
                        ))
                        .id_salt(format!("unit-{}", unit.id))
                        .default_open(!query.is_empty() || unit.lessons.len() <= 10);
                        if let Some(open_flag) = force_open {
                            unit_header = unit_header.open(Some(open_flag));
                        }

                        let unit_resp = unit_header.show(ui, |ui| {
                            for lesson in &unit.lessons {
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

                                ui.horizontal(|ui| {
                                    if state.multi_select_mode {
                                        let mut checked = state.multi_selected.contains(&key);
                                        if ui.checkbox(&mut checked, "").changed() {
                                            if checked {
                                                state.multi_selected.insert(key.clone());
                                            } else {
                                                state.multi_selected.remove(&key);
                                            }
                                        }
                                    }
                                    pill_badge(ui, tpl.label(), badge_color, Color32::WHITE);
                                    let resp = ui.selectable_label(is_sel, &lesson.name);
                                    if lesson.is_empty() {
                                        soft_badge(ui, "空", WARN_AMBER);
                                    }
                                    if resp.clicked() {
                                        *selected = SelectedNode::Lesson {
                                            section_id: section.id.clone(),
                                            unit_id: unit.id.clone(),
                                            lesson_id: lesson.id.clone(),
                                        };
                                    }
                                    resp.context_menu(|ui| {
                                        let node = SelectedNode::Lesson {
                                            section_id: section.id.clone(),
                                            unit_id: unit.id.clone(),
                                            lesson_id: lesson.id.clone(),
                                        };
                                        if ui.button("✨ AI 编辑此课时").clicked() {
                                            ext_action = TreeExternalAction::RequestAiEdit(node.clone());
                                            ui.close_menu();
                                        }
                                        if ui.button("🔧 AI 修正此课时").clicked() {
                                            ext_action = TreeExternalAction::RequestAiFix(node.clone());
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui.button("✏ 重命名 (F2)").clicked() {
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
                                                    );
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                        ui.separator();
                                        if ui.button("🗑 删除课时 (Del)").clicked() {
                                            action = TreeAction::DeleteLesson(
                                                section.id.clone(),
                                                unit.id.clone(),
                                                lesson.id.clone(),
                                            );
                                            ui.close_menu();
                                        }
                                    });
                                });
                            }
                        });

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
                            if ui.button("🪄 功能课向导 / 新建课时...").clicked() {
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
                            if ui.button("✨ AI 编辑此 Unit").clicked() {
                                ext_action = TreeExternalAction::RequestAiEdit(node.clone());
                                ui.close_menu();
                            }
                            if ui.button("✏ 重命名 (F2)").clicked() {
                                action = TreeAction::StartRename(node, unit.name.clone());
                                ui.close_menu();
                            }
                            if ui.button("上移 Unit").clicked() {
                                action = TreeAction::MoveUnit(section.id.clone(), unit.id.clone(), -1);
                                ui.close_menu();
                            }
                            if ui.button("下移 Unit").clicked() {
                                action = TreeAction::MoveUnit(section.id.clone(), unit.id.clone(), 1);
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
                                            );
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                            ui.separator();
                            if ui.button("🗑 删除 Unit").clicked() {
                                action = TreeAction::DeleteUnit(section.id.clone(), unit.id.clone());
                                ui.close_menu();
                            }
                        });
                    }
                });

                if sec_resp.header_response.clicked() {
                    *selected = SelectedNode::Section(section.id.clone());
                }
                sec_resp.header_response.context_menu(|ui| {
                    let node = SelectedNode::Section(section.id.clone());
                    if ui.button("新增 Unit").clicked() {
                        action = TreeAction::AddUnit(section.id.clone());
                        ui.close_menu();
                    }
                    if ui.button("✨ AI 编辑此 Section").clicked() {
                        ext_action = TreeExternalAction::RequestAiEdit(node.clone());
                        ui.close_menu();
                    }
                    if ui.button("🔧 AI 修正此 Section").clicked() {
                        ext_action = TreeExternalAction::RequestAiFix(node.clone());
                        ui.close_menu();
                    }
                    if ui.button("✏ 重命名 (F2)").clicked() {
                        action = TreeAction::StartRename(node, section.name.clone());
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
                    if ui.button("🗑 删除 Section").clicked() {
                        action = TreeAction::DeleteSection(section.id.clone());
                        ui.close_menu();
                    }
                });
            }
        });

    match action {
        TreeAction::None => {}
        TreeAction::DeleteSection(sid) => {
            if store.delete_section(&sid) {
                *selected = SelectedNode::None;
            }
        }
        TreeAction::MoveSection(sid, delta) => {
            store.move_section(&sid, delta);
        }
        TreeAction::AddUnit(sid) => {
            if let Some(uid) = store.add_unit(&sid, "新单元") {
                *selected = SelectedNode::Unit {
                    section_id: sid,
                    unit_id: uid,
                };
            }
        }
        TreeAction::DeleteUnit(sid, uid) => {
            if store.delete_unit(&sid, &uid) {
                *selected = SelectedNode::Section(sid);
            }
        }
        TreeAction::MoveUnit(sid, uid, delta) => {
            store.move_unit(&sid, &uid, delta);
        }
        TreeAction::ReparentUnit(from_s, uid, to_s) => {
            if store.reparent_unit(&from_s, &uid, &to_s) {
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
        TreeAction::CloneLesson(sid, uid, lid) => {
            if let Some(new_id) = store.clone_lesson(&sid, &uid, &lid) {
                *selected = SelectedNode::Lesson {
                    section_id: sid,
                    unit_id: uid,
                    lesson_id: new_id,
                };
            }
        }
        TreeAction::DeleteLesson(sid, uid, lid) => {
            if store.delete_lesson(&sid, &uid, &lid) {
                *selected = SelectedNode::Unit {
                    section_id: sid,
                    unit_id: uid,
                };
            }
        }
        TreeAction::MoveLesson(sid, uid, lid, delta) => {
            store.move_lesson(&sid, &uid, &lid, delta);
        }
        TreeAction::ReparentLesson(fs, fu, lid, ts, tu) => {
            if store.reparent_lesson(&fs, &fu, &lid, &ts, &tu) {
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

    // Inline Rename Modal (F2)
    if let Some(target) = state.rename_target.clone() {
        let mut open = true;
        let mut commit = false;
        egui::Window::new("✏ 重命名节点")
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
                    SelectedNode::Unit { section_id, unit_id } => {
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

    ext_action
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
        SelectedNode::Unit { section_id, unit_id } => store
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
