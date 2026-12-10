//! Node attribute & schema-driven lesson interaction editor + JSON tab.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use egui::{Color32, ComboBox, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{json, Value};
use turna_course_core::{
    iter_lesson_interactions, reject_unsafe_media_value, switch_runtime_type, switch_template,
    CourseBundle, CourseStore, FieldKind, InteractionType, Lesson, MediaKind, Section,
    TemplateType, Unit, LESSON_PRESETS,
};

use crate::dialogs::pick_course_media_file;
use crate::i18n::field_display_label;
use crate::icons::Icon;
use crate::ui_kit::{empty_state, pill_badge, secondary_button, segmented_tabs, surface_card};
use crate::views::blueprint::show_lesson_blueprint;
use crate::views::SelectedNode;

#[derive(Debug, Clone)]
pub enum EditorExternalAction {
    None,
    RequestAiEdit(SelectedNode),
    OpenNewLessonWizard { section_id: String, unit_id: String },
    Toast(String, bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LessonTab {
    Blueprint,
    Form,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeSimpleTab {
    Form,
    Json,
}

pub struct EditorState {
    pub lesson_tab: LessonTab,
    pub section_tab: NodeSimpleTab,
    pub unit_tab: NodeSimpleTab,
    pub last_opened_lesson_id: String,
    pub attr_bar_open_by_kind: HashMap<String, bool>,
    pub focus_name_requested: bool,
    pub pending_template_switch: Option<(String, TemplateType)>,
    pub add_item_type: InteractionType,
    pub new_lesson_template: TemplateType,
    pub json_draft_lesson_id: String,
    pub json_draft: String,
    pub json_error: Option<String>,
    pub node_json_key: String,
    pub node_json_draft: String,
    pub node_json_error: Option<String>,
    /// Debounced Undo coalescing state so typing text does not flood the 100-step undo stack.
    undo_pending_base: Option<CourseBundle>,
    undo_last_touch: Option<Instant>,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            lesson_tab: LessonTab::Form,
            section_tab: NodeSimpleTab::Form,
            unit_tab: NodeSimpleTab::Form,
            last_opened_lesson_id: String::new(),
            attr_bar_open_by_kind: HashMap::new(),
            focus_name_requested: false,
            pending_template_switch: None,
            add_item_type: InteractionType::MultipleChoice,
            new_lesson_template: TemplateType::Intro,
            json_draft_lesson_id: String::new(),
            json_draft: String::new(),
            json_error: None,
            node_json_key: String::new(),
            node_json_draft: String::new(),
            node_json_error: None,
            undo_pending_base: None,
            undo_last_touch: None,
        }
    }
}

impl EditorState {
    pub fn reset_for_course_switch(&mut self) {
        self.last_opened_lesson_id.clear();
        self.pending_template_switch = None;
        self.json_draft_lesson_id.clear();
        self.json_draft.clear();
        self.json_error = None;
        self.node_json_key.clear();
        self.node_json_draft.clear();
        self.node_json_error = None;
        self.undo_pending_base = None;
        self.undo_last_touch = None;
        self.focus_name_requested = false;
    }
}

pub fn show_editor_panel(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut EditorState,
) -> EditorExternalAction {
    let before = store.bundle.clone();
    let mut undo_already_pushed = false;
    let action = match selected.clone() {
        SelectedNode::None => {
            empty_state(
                ui,
                Icon::FolderOpen,
                "选择课程节点开始编辑",
                "在左侧课程树点击任意 Section / Unit / Lesson，或使用 Ctrl+K 快速跳转",
            );
            EditorExternalAction::None
        }
        SelectedNode::Section(sec_id) => {
            show_section_editor(ui, store, &sec_id, selected, state, &mut undo_already_pushed)
        }
        SelectedNode::Unit {
            section_id,
            unit_id,
        } => show_unit_editor(
            ui,
            store,
            &section_id,
            &unit_id,
            selected,
            state,
            &mut undo_already_pushed,
        ),
        SelectedNode::Lesson {
            section_id,
            unit_id,
            lesson_id,
        } => show_lesson_editor(
            ui,
            store,
            &section_id,
            &unit_id,
            &lesson_id,
            state,
            &mut undo_already_pushed,
        ),
    };
    let typing = ui.ctx().wants_keyboard_input();
    if undo_already_pushed {
        state.undo_pending_base = None;
        state.undo_last_touch = None;
    } else if store.bundle != before {
        if typing {
            if state.undo_pending_base.is_none() {
                state.undo_pending_base = Some(before);
            }
            state.undo_last_touch = Some(Instant::now());
        } else {
            let base = state.undo_pending_base.take().unwrap_or(before);
            state.undo_last_touch = None;
            store.push_undo_if_changed(base);
        }
    } else if !typing {
        // Flush coalesced text-edit undo snapshot on focus loss or >800ms idle
        if let Some(base) = state.undo_pending_base.take() {
            state.undo_last_touch = None;
            store.push_undo_if_changed(base);
        }
    } else if state
        .undo_last_touch
        .is_some_and(|t| t.elapsed() > Duration::from_millis(800))
    {
        if let Some(base) = state.undo_pending_base.take() {
            state.undo_last_touch = None;
            store.push_undo_if_changed(base);
        }
    }
    action
}

fn show_section_editor(
    ui: &mut Ui,
    store: &mut CourseStore,
    sec_id: &str,
    selected: &mut SelectedNode,
    state: &mut EditorState,
    undo_already_pushed: &mut bool,
) -> EditorExternalAction {
    let mut ext_action = EditorExternalAction::None;
    let Some(idx) = store.bundle.sections.iter().position(|s| s.id == sec_id) else {
        ui.label("未找到该 Section");
        return ext_action;
    };

    let sec_options: Vec<(String, String)> = store
        .bundle
        .sections
        .iter()
        .filter(|s| s.id != sec_id)
        .map(|s| (s.id.clone(), format!("{} ({})", s.name, s.id)))
        .collect();

    ui.horizontal(|ui| {
        ui.heading(format!("📂 Section · {}", store.bundle.sections[idx].name));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            segmented_tabs(
                ui,
                &mut state.section_tab,
                &[
                    (NodeSimpleTab::Form, Some(Icon::Pencil), "属性"),
                    (NodeSimpleTab::Json, Some(Icon::Code), "JSON"),
                ],
            );
            ui.add_space(4.0);
            if secondary_button(ui, Some(Icon::Sparkles), "AI 编辑此章节").clicked() {
                ext_action = EditorExternalAction::RequestAiEdit(SelectedNode::Section(
                    sec_id.to_string(),
                ));
            }
        });
    });
    ui.separator();

    if state.section_tab == NodeSimpleTab::Json {
        let key = format!("sec:{sec_id}");
        if state.node_json_key != key {
            state.node_json_draft =
                serde_json::to_string_pretty(&store.bundle.sections[idx]).unwrap_or_default();
            state.node_json_key = key;
            state.node_json_error = None;
        }
        let format_shortcut = ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F)
        });
        ui.horizontal(|ui| {
            if ui.button("应用 JSON 修改").clicked() {
                match serde_json::from_str::<Section>(&state.node_json_draft) {
                    Ok(mut parsed) => {
                        parsed.id = sec_id.to_string();
                        *undo_already_pushed = true;
                        store.push_undo();
                        store.bundle.sections[idx] = parsed;
                        turna_course_core::project_section_shells(
                            &mut store.bundle.index,
                            &store.bundle.sections,
                        );
                        state.node_json_error = None;
                    }
                    Err(e) => {
                        state.node_json_error = Some(format!(
                            "JSON 解析失败（第 {} 行第 {} 列）: {e}",
                            e.line(),
                            e.column()
                        ));
                    }
                }
            }
            if ui.button("格式化 JSON (Ctrl+Shift+F)").clicked() || format_shortcut {
                match serde_json::from_str::<Value>(&state.node_json_draft) {
                    Ok(v) => {
                        state.node_json_draft = serde_json::to_string_pretty(&v).unwrap_or_default();
                        state.node_json_error = None;
                    }
                    Err(e) => {
                        state.node_json_error = Some(format!(
                            "格式化失败（第 {} 行第 {} 列）: {e}",
                            e.line(),
                            e.column()
                        ));
                    }
                }
            }
            if ui.button("重新从模型同步").clicked() {
                state.node_json_draft =
                    serde_json::to_string_pretty(&store.bundle.sections[idx]).unwrap_or_default();
                state.node_json_error = None;
            }
        });
        if let Some(err) = &state.node_json_error {
            ui.colored_label(Color32::RED, err);
        }
        ScrollArea::vertical()
            .id_salt("sec_json_scroll")
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut state.node_json_draft)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(28),
                );
            });
        return ext_action;
    }

    let mut name = store.bundle.sections[idx].name.clone();
    let mut desc = store.bundle.sections[idx].description.clone();
    let mut level = store.bundle.sections[idx].level.clone().unwrap_or_default();
    let mut prereqs = store.bundle.sections[idx]
        .prerequisite_section_ids
        .clone()
        .unwrap_or_default();
    let id_ro = store.bundle.sections[idx].id.clone();

    let mut changed = false;
    surface_card(ui, |ui| {
        egui::Grid::new("sec_props_grid")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label("ID (不可变):");
                ui.monospace(&id_ro);
                ui.end_row();

                ui.label("名称:");
                let name_resp = ui.add(TextEdit::singleline(&mut name).desired_width(420.0));
                if state.focus_name_requested {
                    name_resp.request_focus();
                    state.focus_name_requested = false;
                }
                if name_resp.changed() {
                    changed = true;
                }
                ui.end_row();

                ui.label("CEFR 等级:");
                let prev_lv = level.clone();
                ComboBox::from_id_salt("sec_cefr_level_combo")
                    .selected_text(if level.is_empty() { "（未设置）" } else { &level })
                    .width(140.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut level, String::new(), "（未设置）");
                        for lv in ["A1", "A2", "B1", "B2", "C1", "C2"] {
                            ui.selectable_value(&mut level, lv.to_string(), lv);
                        }
                    });
                if level != prev_lv {
                    changed = true;
                }
                ui.end_row();

                ui.label("描述:");
                if ui
                    .add(TextEdit::multiline(&mut desc).desired_rows(3).desired_width(420.0))
                    .changed()
                {
                    changed = true;
                }
                ui.end_row();

                ui.label("先修章节 (prerequisiteSectionIds):");
                ui.vertical(|ui| {
                    if render_id_checklist(ui, &mut prereqs, &sec_options, "sec_prereq") {
                        changed = true;
                    }
                });
                ui.end_row();
            });
    });

    if changed {
        store.bundle.sections[idx].name = name;
        store.bundle.sections[idx].description = desc;
        store.bundle.sections[idx].level = if level.trim().is_empty() {
            if let Some(shell) = store
                .bundle
                .index
                .sections
                .iter_mut()
                .find(|s| s.id == sec_id)
            {
                shell.level = None;
            }
            None
        } else {
            Some(level)
        };
        store.bundle.sections[idx].prerequisite_section_ids = Some(prereqs);
    }

    ui.add_space(12.0);
    if ui.button("➕ 新增 Unit").clicked() {
        *undo_already_pushed = true;
        if let Some(uid) = store.add_unit(sec_id, "新单元") {
            *selected = SelectedNode::Unit {
                section_id: sec_id.to_string(),
                unit_id: uid,
            };
        }
    }
    ext_action
}

fn show_unit_editor(
    ui: &mut Ui,
    store: &mut CourseStore,
    sec_id: &str,
    unit_id: &str,
    selected: &mut SelectedNode,
    state: &mut EditorState,
    undo_already_pushed: &mut bool,
) -> EditorExternalAction {
    let mut ext_action = EditorExternalAction::None;
    let Some(s_idx) = store.bundle.sections.iter().position(|s| s.id == sec_id) else {
        ui.label("未找到该 Section");
        return ext_action;
    };
    let Some(u_idx) = store.bundle.sections[s_idx]
        .units
        .iter()
        .position(|u| u.id == unit_id)
    else {
        ui.label("未找到该 Unit");
        return ext_action;
    };

    // Restrict prerequisiteUnitIds to sibling units within the SAME Section
    let unit_options: Vec<(String, String)> = store.bundle.sections[s_idx]
        .units
        .iter()
        .filter(|u| u.id != unit_id)
        .map(|u| (u.id.clone(), format!("{} ({})", u.name, u.id)))
        .collect();

    ui.horizontal(|ui| {
        ui.heading(format!(
            "📘 Unit · {}",
            store.bundle.sections[s_idx].units[u_idx].name
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            segmented_tabs(
                ui,
                &mut state.unit_tab,
                &[
                    (NodeSimpleTab::Form, Some(Icon::Pencil), "属性"),
                    (NodeSimpleTab::Json, Some(Icon::Code), "JSON"),
                ],
            );
            ui.add_space(4.0);
            if secondary_button(ui, Some(Icon::Sparkles), "AI 编辑此单元").clicked() {
                ext_action = EditorExternalAction::RequestAiEdit(SelectedNode::Unit {
                    section_id: sec_id.to_string(),
                    unit_id: unit_id.to_string(),
                });
            }
        });
    });
    ui.separator();

    if state.unit_tab == NodeSimpleTab::Json {
        let key = format!("unit:{sec_id}:{unit_id}");
        if state.node_json_key != key {
            state.node_json_draft =
                serde_json::to_string_pretty(&store.bundle.sections[s_idx].units[u_idx])
                    .unwrap_or_default();
            state.node_json_key = key;
            state.node_json_error = None;
        }
        let format_shortcut = ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F)
        });
        ui.horizontal(|ui| {
            if ui.button("应用 JSON 修改").clicked() {
                match serde_json::from_str::<Unit>(&state.node_json_draft) {
                    Ok(mut parsed) => {
                        parsed.id = unit_id.to_string();
                        *undo_already_pushed = true;
                        store.push_undo();
                        store.bundle.sections[s_idx].units[u_idx] = parsed;
                        state.node_json_error = None;
                    }
                    Err(e) => {
                        state.node_json_error = Some(format!(
                            "JSON 解析失败（第 {} 行第 {} 列）: {e}",
                            e.line(),
                            e.column()
                        ));
                    }
                }
            }
            if ui.button("格式化 JSON (Ctrl+Shift+F)").clicked() || format_shortcut {
                match serde_json::from_str::<Value>(&state.node_json_draft) {
                    Ok(v) => {
                        state.node_json_draft = serde_json::to_string_pretty(&v).unwrap_or_default();
                        state.node_json_error = None;
                    }
                    Err(e) => {
                        state.node_json_error = Some(format!(
                            "格式化失败（第 {} 行第 {} 列）: {e}",
                            e.line(),
                            e.column()
                        ));
                    }
                }
            }
            if ui.button("重新从模型同步").clicked() {
                state.node_json_draft =
                    serde_json::to_string_pretty(&store.bundle.sections[s_idx].units[u_idx])
                        .unwrap_or_default();
                state.node_json_error = None;
            }
        });
        if let Some(err) = &state.node_json_error {
            ui.colored_label(Color32::RED, err);
        }
        ScrollArea::vertical()
            .id_salt("unit_json_scroll")
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut state.node_json_draft)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(28),
                );
            });
        return ext_action;
    }

    let id_ro = store.bundle.sections[s_idx].units[u_idx].id.clone();
    let mut name = store.bundle.sections[s_idx].units[u_idx].name.clone();
    let mut desc = store.bundle.sections[s_idx].units[u_idx].description.clone();
    let mut prereq_units: Vec<String> = store.bundle.sections[s_idx].units[u_idx]
        .prerequisite_unit_ids
        .clone()
        .unwrap_or_default();
    let mut changed = false;

    egui::Grid::new("unit_props_grid")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            ui.label("ID (不可变):");
            ui.monospace(&id_ro);
            ui.end_row();

            ui.label("名称:");
            let name_resp = ui.add(TextEdit::singleline(&mut name).desired_width(420.0));
            if state.focus_name_requested {
                name_resp.request_focus();
                state.focus_name_requested = false;
            }
            if name_resp.changed() {
                changed = true;
            }
            ui.end_row();

            ui.label("描述:");
            if ui
                .add(TextEdit::multiline(&mut desc).desired_rows(3).desired_width(420.0))
                .changed()
            {
                changed = true;
            }
            ui.end_row();

            ui.label("先修单元 (prerequisiteUnitIds):");
            ui.vertical(|ui| {
                if render_id_checklist(ui, &mut prereq_units, &unit_options, "unit_prereq") {
                    changed = true;
                }
            });
            ui.end_row();
        });

    if changed {
        let u = &mut store.bundle.sections[s_idx].units[u_idx];
        u.name = name;
        u.description = desc;
        u.extra.remove("prerequisiteUnitIds");
        u.prerequisite_unit_ids = if prereq_units.is_empty() {
            None
        } else {
            Some(prereq_units)
        };
    }

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ComboBox::from_id_salt("new_lesson_tpl")
            .selected_text(format!(
                "{} ({})",
                state.new_lesson_template.label(),
                state.new_lesson_template.as_str()
            ))
            .show_ui(ui, |ui| {
                for tpl in TemplateType::ALL {
                    ui.selectable_value(
                        &mut state.new_lesson_template,
                        *tpl,
                        format!("{} ({})", tpl.label(), tpl.as_str()),
                    );
                }
            });
        if ui.button("➕ 快速新增课时").clicked() {
            *undo_already_pushed = true;
            let tpl = state.new_lesson_template;
            if let Some(lid) =
                store.add_lesson(sec_id, unit_id, format!("新{}", tpl.label()), tpl)
            {
                *selected = SelectedNode::Lesson {
                    section_id: sec_id.to_string(),
                    unit_id: unit_id.to_string(),
                    lesson_id: lid,
                };
            }
        }
        if ui.button("🪄 功能课三步向导").clicked() {
            ext_action = EditorExternalAction::OpenNewLessonWizard {
                section_id: sec_id.to_string(),
                unit_id: unit_id.to_string(),
            };
        }
    });
    ext_action
}

fn show_lesson_editor(
    ui: &mut Ui,
    store: &mut CourseStore,
    sec_id: &str,
    unit_id: &str,
    lesson_id: &str,
    state: &mut EditorState,
    undo_already_pushed: &mut bool,
) -> EditorExternalAction {
    let mut ext_action = EditorExternalAction::None;
    let Some(s_idx) = store.bundle.sections.iter().position(|s| s.id == sec_id) else {
        ui.label("未找到该 Section");
        return ext_action;
    };
    let Some(u_idx) = store.bundle.sections[s_idx]
        .units
        .iter()
        .position(|u| u.id == unit_id)
    else {
        ui.label("未找到该 Unit");
        return ext_action;
    };
    let Some(l_idx) = store.bundle.sections[s_idx].units[u_idx]
        .lessons
        .iter()
        .position(|l| l.id == lesson_id)
    else {
        ui.label("未找到该 Lesson");
        return ext_action;
    };

    let course_dir = store.course_dir.clone();

    // Snapshot resource & prerequisite options.
    let vocab_opts: Vec<(String, String)> = store
        .bundle
        .vocab
        .iter()
        .map(|v| (v.id.clone(), format!("{} — {} ({})", v.term, v.translation, v.id)))
        .collect();
    let expr_opts: Vec<(String, String)> = store
        .bundle
        .expressions
        .iter()
        .map(|e| (e.id.clone(), format!("{} — {} ({})", e.term, e.translation, e.id)))
        .collect();
    let grammar_opts: Vec<(String, String)> = store
        .bundle
        .grammar_points
        .iter()
        .map(|g| (g.id.clone(), format!("{} ({})", g.title, g.id)))
        .collect();
    // Restrict prerequisiteLessonIds to sibling lessons within the SAME Unit
    let lesson_prereq_opts: Vec<(String, String)> = store.bundle.sections[s_idx].units[u_idx]
        .lessons
        .iter()
        .filter(|l| l.id != lesson_id)
        .map(|l| (l.id.clone(), format!("{} ({})", l.name, l.id)))
        .collect();

    let lesson_name = store.bundle.sections[s_idx].units[u_idx].lessons[l_idx].name.clone();
    let tpl = store.bundle.sections[s_idx].units[u_idx].lessons[l_idx].template_type();
    let [r, g, b] = tpl.badge_rgb();

    // Auto-select Blueprint tab when opening a functional template lesson (`prefers_blueprint` includes Mastery)
    if state.last_opened_lesson_id != lesson_id {
        state.last_opened_lesson_id = lesson_id.to_string();
        if tpl.prefers_blueprint() {
            state.lesson_tab = LessonTab::Blueprint;
        }
    }

    ui.horizontal(|ui| {
        pill_badge(ui, tpl.label(), Color32::from_rgb(r, g, b), Color32::WHITE);
        ui.heading(&lesson_name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            segmented_tabs(
                ui,
                &mut state.lesson_tab,
                &[
                    (LessonTab::Blueprint, Some(Icon::Layers), "蓝图"),
                    (LessonTab::Form, Some(Icon::Pencil), "高级编辑"),
                    (LessonTab::Json, Some(Icon::Code), "JSON"),
                ],
            );
            ui.add_space(4.0);
            if secondary_button(ui, Some(Icon::Sparkles), "AI 编辑").clicked() {
                ext_action = EditorExternalAction::RequestAiEdit(SelectedNode::Lesson {
                    section_id: sec_id.to_string(),
                    unit_id: unit_id.to_string(),
                    lesson_id: lesson_id.to_string(),
                });
            }
            egui::ComboBox::from_id_salt("apply_lesson_preset_combo")
                .selected_text("套用预设...")
                .width(116.0)
                .show_ui(ui, |ui| {
                    for preset in LESSON_PRESETS {
                        if ui
                            .selectable_label(false, format!("{} — {}", preset.label, preset.description))
                            .clicked()
                        {
                            *undo_already_pushed = true;
                            store.apply_preset_to_lesson(sec_id, unit_id, lesson_id, preset.id);
                            state.json_draft_lesson_id.clear();
                        }
                    }
                });
        });
    });
    ui.separator();

    // Template switch confirmation bar (calls `switch_template()` to migrate content safely)
    if let Some((ref target_lid, new_tpl)) = state.pending_template_switch.clone() {
        if target_lid == lesson_id {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        crate::theme::WARN_AMBER,
                        format!(
                            "确认将本课时模板切换为「{} ({})」？将自动迁移兼容题项并保留关联语法点（支持 Undo）。",
                            new_tpl.label(),
                            new_tpl.as_str()
                        ),
                    );
                    if ui.button("确认切换").clicked() {
                        *undo_already_pushed = true;
                        store.push_undo();
                        let lesson =
                            &mut store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
                        switch_template(lesson, new_tpl);
                        state.json_draft_lesson_id.clear();
                        if matches!(
                            new_tpl,
                            TemplateType::Listening
                                | TemplateType::Reading
                                | TemplateType::Dialogue
                                | TemplateType::Guide
                        ) {
                            state.lesson_tab = LessonTab::Blueprint;
                        }
                        state.pending_template_switch = None;
                    }
                    if ui.button("取消").clicked() {
                        state.pending_template_switch = None;
                    }
                });
            });
            ui.add_space(4.0);
        }
    }

    match state.lesson_tab {
        LessonTab::Blueprint => {
            let lesson = &mut store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
            show_lesson_attributes_bar(
                ui,
                lesson,
                &lesson_prereq_opts,
                &grammar_opts,
                state,
            );
            ui.add_space(4.0);
            if lesson.template_type() == TemplateType::Review
                || lesson.content.contains_key("reviewPolicy")
            {
                show_review_policy_editor(ui, lesson);
                ui.add_space(4.0);
            }
            let (changed, media_err) = show_lesson_blueprint(
                ui,
                lesson,
                course_dir.as_deref(),
                &mut state.add_item_type,
                &vocab_opts,
                &expr_opts,
                &grammar_opts,
            );
            if changed {
                state.json_draft_lesson_id.clear();
            }
            if let Some(err) = media_err {
                ext_action = EditorExternalAction::Toast(err, true);
            }
        }
        LessonTab::Form => {
            let mut media_err: Option<String> = None;
            ScrollArea::vertical()
                .id_salt("lesson_form_scroll")
                .show(ui, |ui| {
                    let lesson = &mut store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
                    show_lesson_attributes_bar(
                        ui,
                        lesson,
                        &lesson_prereq_opts,
                        &grammar_opts,
                        state,
                    );
                    ui.add_space(6.0);
                    if lesson.template_type() == TemplateType::Review
                        || lesson.content.contains_key("reviewPolicy")
                    {
                        show_review_policy_editor(ui, lesson);
                        ui.add_space(6.0);
                    }
                    show_lesson_content_form(
                        ui,
                        lesson,
                        &vocab_opts,
                        &expr_opts,
                        &grammar_opts,
                        &mut state.add_item_type,
                        course_dir.as_deref(),
                        &mut media_err,
                    );
                });
            if let Some(err) = media_err {
                ext_action = EditorExternalAction::Toast(err, true);
            }
        }
        LessonTab::Json => {
            if state.json_draft_lesson_id != lesson_id {
                let lesson = &store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
                state.json_draft = serde_json::to_string_pretty(lesson).unwrap_or_default();
                state.json_draft_lesson_id = lesson_id.to_string();
                state.json_error = None;
            }
            let format_shortcut = ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F)
            });
            ui.horizontal(|ui| {
                if ui.button("应用 JSON 修改").clicked() {
                    match serde_json::from_str::<Lesson>(&state.json_draft) {
                        Ok(mut parsed) => {
                            // Enforce immutable ID constraint!
                            parsed.id = lesson_id.to_string();
                            *undo_already_pushed = true;
                            store.push_undo();
                            store.bundle.sections[s_idx].units[u_idx].lessons[l_idx] = parsed;
                            state.json_error = None;
                        }
                        Err(e) => {
                            state.json_error = Some(format!(
                                "JSON 解析失败（第 {} 行第 {} 列）: {e}",
                                e.line(),
                                e.column()
                            ));
                        }
                    }
                }
                if ui.button("格式化 JSON (Ctrl+Shift+F)").clicked() || format_shortcut {
                    match serde_json::from_str::<Value>(&state.json_draft) {
                        Ok(v) => {
                            state.json_draft = serde_json::to_string_pretty(&v).unwrap_or_default();
                            state.json_error = None;
                        }
                        Err(e) => {
                            state.json_error = Some(format!(
                                "格式化失败（第 {} 行第 {} 列）: {e}",
                                e.line(),
                                e.column()
                            ));
                        }
                    }
                }
                if ui.button("重新从模型同步").clicked() {
                    let lesson = &store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
                    state.json_draft = serde_json::to_string_pretty(lesson).unwrap_or_default();
                    state.json_error = None;
                }
            });
            if let Some(err) = &state.json_error {
                ui.colored_label(Color32::RED, err);
            }
            ScrollArea::vertical()
                .id_salt("lesson_json_scroll")
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut state.json_draft)
                            .code_editor()
                            .desired_width(f32::INFINITY)
                            .desired_rows(28),
                    );
                });
        }
    }
    ext_action
}

fn render_id_checklist(
    ui: &mut Ui,
    selected_ids: &mut Vec<String>,
    options: &[(String, String)],
    salt: &str,
) -> bool {
    let mut changed = false;
    // Show currently selected chips with quick remove
    if !selected_ids.is_empty() {
        let mut rm = None;
        ui.horizontal_wrapped(|ui| {
            for (idx, id) in selected_ids.iter().enumerate() {
                if ui.small_button(format!("{id} ×")).clicked() {
                    rm = Some(idx);
                }
            }
        });
        if let Some(i) = rm {
            selected_ids.remove(i);
            changed = true;
        }
    }
    ComboBox::from_id_salt(salt)
        .selected_text(format!("已选 {} 项（点击勾选）", selected_ids.len()))
        .width(340.0)
        .show_ui(ui, |ui| {
            ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                for (id, label) in options {
                    let mut checked = selected_ids.contains(id);
                    if ui.checkbox(&mut checked, label).changed() {
                        if checked {
                            if !selected_ids.contains(id) {
                                selected_ids.push(id.clone());
                            }
                        } else {
                            selected_ids.retain(|x| x != id);
                        }
                        changed = true;
                    }
                }
            });
        });
    changed
}

fn show_lesson_attributes_bar(
    ui: &mut Ui,
    lesson: &mut Lesson,
    lesson_prereq_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    state: &mut EditorState,
) {
    let kind_key = format!("lesson_{}", lesson.template_type().as_str());
    let default_open = *state.attr_bar_open_by_kind.get(&kind_key).unwrap_or(&false);
    let force_open = if state.focus_name_requested {
        Some(true)
    } else {
        None
    };
    let resp = egui::CollapsingHeader::new("属性（ID / 名称 / 描述 / 模板 / 先修依赖 / 关联语法点）")
        .id_salt(format!("lesson_attr_hdr_{kind_key}"))
        .default_open(default_open)
        .open(force_open)
        .show(ui, |ui| {
            egui::Grid::new("lesson_attr_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("ID (不可变):");
                    ui.monospace(&lesson.id);
                    ui.end_row();

                    ui.label("名称:");
                    let name_resp = ui.add(TextEdit::singleline(&mut lesson.name).desired_width(420.0));
                    if state.focus_name_requested {
                        name_resp.request_focus();
                        state.focus_name_requested = false;
                    }
                    ui.end_row();

                    ui.label("描述:");
                    ui.add(
                        TextEdit::multiline(&mut lesson.description)
                            .desired_rows(2)
                            .desired_width(420.0),
                    );
                    ui.end_row();

                    ui.label("模板:");
                    let mut cur_tpl = lesson.template_type();
                    let prev_tpl = cur_tpl;
                    ComboBox::from_id_salt("lesson_tpl_combo")
                        .selected_text(format!("{} ({})", cur_tpl.label(), cur_tpl.as_str()))
                        .show_ui(ui, |ui| {
                            for tpl in TemplateType::ALL {
                                ui.selectable_value(
                                    &mut cur_tpl,
                                    *tpl,
                                    format!("{} ({})", tpl.label(), tpl.as_str()),
                                );
                            }
                        });
                    if cur_tpl != prev_tpl {
                        state.pending_template_switch = Some((lesson.id.clone(), cur_tpl));
                    }
                    ui.end_row();

                    ui.label("先修课时 (同 Unit 兄弟):");
                    ui.vertical(|ui| {
                        render_id_checklist(
                            ui,
                            &mut lesson.prerequisite_lesson_ids,
                            lesson_prereq_opts,
                            "lesson_prereq_combo",
                        );
                    });
                    ui.end_row();

                    ui.label("关联语法点 (content.linkedGrammarPointIds):");
                    let mut linked_gp: Vec<String> = lesson
                        .content
                        .get("linkedGrammarPointIds")
                        .or_else(|| lesson.extra.get("linkedGrammarPointIds"))
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(ToString::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    ui.vertical(|ui| {
                        if render_id_checklist(
                            ui,
                            &mut linked_gp,
                            grammar_opts,
                            "lesson_grammar_combo",
                        ) {
                            // Always canonicalize into `lesson.content["linkedGrammarPointIds"]`
                            lesson.extra.remove("linkedGrammarPointIds");
                            if linked_gp.is_empty() {
                                lesson.content.remove("linkedGrammarPointIds");
                            } else {
                                lesson.content.insert(
                                    "linkedGrammarPointIds".to_string(),
                                    Value::Array(
                                        linked_gp.into_iter().map(Value::String).collect(),
                                    ),
                                );
                            }
                        }
                    });
                    ui.end_row();
                });
        });
    state
        .attr_bar_open_by_kind
        .insert(kind_key, resp.openness > 0.5);
}

/// Canonical `reviewPolicy` editor matching Flutter `ReviewPolicy` (`minItems`, `maxItems`, `typeWeights`)
/// and `tool/gui/src/widgets/lesson_editor.py:645-750` / `lesson_blueprint.py:553-591`.
pub fn show_review_policy_editor(ui: &mut Ui, lesson: &mut Lesson) {
    let pool_len = iter_lesson_interactions(lesson).len();
    egui::CollapsingHeader::new(format!("复习抽题策略 (reviewPolicy · 题池 {pool_len} 题)"))
        .id_salt(format!("review_policy_{}", lesson.id))
        .default_open(true)
        .show(ui, |ui| {
            let has_policy = lesson.content.get("reviewPolicy").is_some_and(Value::is_object);
            if !has_policy {
                if ui.small_button("+ 启用随机复习抽题策略 (reviewPolicy)").clicked() {
                    let max_i = pool_len.clamp(1, 15);
                    let min_i = max_i.clamp(1, 10);
                    lesson.content.insert(
                        "reviewPolicy".to_string(),
                        json!({
                            "minItems": min_i,
                            "maxItems": max_i,
                            "typeWeights": {}
                        }),
                    );
                }
                return;
            }
            let mut remove_policy = false;
            if let Some(rp) = lesson
                .content
                .get_mut("reviewPolicy")
                .and_then(Value::as_object_mut)
            {
                // Clean up any legacy invented keys if present from older builds.
                for legacy_k in [
                    "mode",
                    "targetCount",
                    "recentWeight",
                    "weakWeight",
                    "includeUnitIds",
                    "includeLessonIds",
                ] {
                    rp.remove(legacy_k);
                }
                let max_cap = pool_len.max(1) as i64;
                let mut min_items = rp
                    .get("minItems")
                    .and_then(Value::as_i64)
                    .unwrap_or(max_cap.min(10))
                    .clamp(1, max_cap);
                let mut max_items = rp
                    .get("maxItems")
                    .and_then(Value::as_i64)
                    .unwrap_or(max_cap.min(15))
                    .clamp(min_items, max_cap);

                egui::Grid::new("review_policy_grid")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("最少抽题数 (minItems):");
                        if ui
                            .add(egui::DragValue::new(&mut min_items).range(1..=max_cap))
                            .changed()
                        {
                            if max_items < min_items {
                                max_items = min_items;
                            }
                            rp.insert("minItems".to_string(), json!(min_items));
                            rp.insert("maxItems".to_string(), json!(max_items));
                        }
                        ui.end_row();

                        ui.label("最多抽题数 (maxItems):");
                        if ui
                            .add(egui::DragValue::new(&mut max_items).range(min_items..=max_cap))
                            .changed()
                        {
                            rp.insert("minItems".to_string(), json!(min_items));
                            rp.insert("maxItems".to_string(), json!(max_items));
                        }
                        ui.end_row();

                        ui.label("题型抽样权重 (typeWeights):");
                        ui.vertical(|ui| {
                            let weights_obj = rp
                                .entry("typeWeights".to_string())
                                .or_insert_with(|| json!({}));
                            if let Some(wmap) = weights_obj.as_object_mut() {
                                let keys: Vec<String> = wmap.keys().cloned().collect();
                                let mut to_remove = None;
                                for k in keys {
                                    let mut w = wmap.get(&k).and_then(Value::as_f64).unwrap_or(1.0);
                                    ui.horizontal(|ui| {
                                        let label = InteractionType::from_str_opt(&k)
                                            .map(|it| format!("{} ({k})", it.label()))
                                            .unwrap_or_else(|| k.clone());
                                        ui.label(label);
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut w)
                                                    .speed(0.1)
                                                    .range(0.1..=10.0),
                                            )
                                            .changed()
                                        {
                                            wmap.insert(k.clone(), json!((w * 100.0).round() / 100.0));
                                        }
                                        if ui.small_button("✕").clicked() {
                                            to_remove = Some(k);
                                        }
                                    });
                                }
                                if let Some(rk) = to_remove {
                                    wmap.remove(&rk);
                                }
                                ui.menu_button("+ 添加题型权重", |ui| {
                                    for it in InteractionType::ALL {
                                        let k = it.as_str();
                                        if !wmap.contains_key(k)
                                            && ui
                                                .button(format!("{} ({k})", it.label()))
                                                .clicked()
                                        {
                                            wmap.insert(k.to_string(), json!(1.0));
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                        });
                        ui.end_row();
                    });
                if pool_len == 0 {
                    ui.colored_label(
                        crate::theme::WARN_AMBER,
                        "⚠ 当前题池为空，校验要求 1 <= minItems <= maxItems <= 题池数。",
                    );
                }
                if ui.small_button("移除 reviewPolicy").clicked() {
                    remove_policy = true;
                }
            }
            if remove_policy {
                lesson.content.remove("reviewPolicy");
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn show_lesson_content_form(
    ui: &mut Ui,
    lesson: &mut Lesson,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    add_item_type: &mut InteractionType,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
) {
    let container_key = if lesson.content.contains_key("subLessons") {
        "subLessons"
    } else if lesson.content.contains_key("listeningPhases") {
        "listeningPhases"
    } else if lesson.content.contains_key("pages") || lesson.template_type() == TemplateType::Guide {
        "pages"
    } else if lesson.template_type() == TemplateType::Reading
        || lesson.template_type() == TemplateType::Dialogue
        || lesson.content.contains_key("stages")
    {
        // Reading & Dialogue lessons store comprehension/dialogue items in `stages`, NEVER as a `readingPassage` array!
        "stages"
    } else {
        let pk = lesson.template_type().primary_content_key();
        if pk == "readingPassage" || pk == "dialogueScene" {
            "stages"
        } else {
            pk
        }
    };

    if container_key == "pages" {
        let count = lesson
            .content
            .get("pages")
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(0);
        ui.label(
            RichText::new(format!(
                "📖 分页导览 (guide)：共 {count} 页（可在「🎨 蓝图」中可视化编排分页，或在「JSON 视图」中编辑 blocks）"
            ))
            .strong(),
        );
        if let Some(pages) = lesson.content.get_mut("pages").and_then(Value::as_array_mut) {
            for (idx, page) in pages.iter_mut().enumerate() {
                let title = page
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("(未命名页)")
                    .to_string();
                egui::CollapsingHeader::new(format!("第 {} 页 · {}", idx + 1, title))
                    .id_salt(format!("guide_page_{idx}"))
                    .show(ui, |ui| {
                        if let Some(obj) = page.as_object_mut() {
                            edit_string_field(ui, obj, "title", "标题");
                            edit_string_field(ui, obj, "kicker", "眉标");
                            edit_string_field(ui, obj, "intro", "导语");
                        }
                    });
            }
        }
        return;
    }

    let is_mastery_capped = lesson.template_type() == TemplateType::Mastery
        && lesson
            .content
            .get("stages")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "内容容器: {} ({container_key})",
                crate::i18n::layer_label(container_key)
            ))
            .strong(),
        );
        if ui
            .add_enabled(!is_mastery_capped, egui::Button::new("➕ 新增容器分组"))
            .on_disabled_hover_text("精通课 (mastery) 规范限定为单一阶段")
            .clicked()
        {
            let entry = lesson
                .content
                .entry(container_key.to_string())
                .or_insert_with(|| json!([]));
            if let Some(arr) = entry.as_array_mut() {
                let n = arr.len() + 1;
                if container_key == "subLessons" {
                    arr.push(json!({
                        "id": CourseBundle::next_short_id("sl"),
                        "name": format!("教学环节 {n}"),
                        "stages": [{
                            "id": CourseBundle::next_short_id("st"),
                            "name": "阶段 1",
                            "items": []
                        }]
                    }));
                } else if container_key == "listeningPhases" {
                    arr.push(json!({
                        "id": CourseBundle::next_short_id("lp"),
                        "name": format!("听力阶段 {n}"),
                        "type": "dialogue",
                        "audioAsset": "",
                        "transcript": "",
                        "items": []
                    }));
                } else {
                    arr.push(json!({
                        "id": CourseBundle::next_short_id("st"),
                        "name": format!("阶段 {n}"),
                        "items": []
                    }));
                }
            }
        }
    });
    ui.add_space(4.0);

    let Some(containers) = lesson
        .content
        .get_mut(container_key)
        .and_then(Value::as_array_mut)
    else {
        ui.label("暂无内容容器，可点击「新增容器分组」创建。");
        return;
    };

    let mut delete_container_idx: Option<usize> = None;

    for (c_idx, container) in containers.iter_mut().enumerate() {
        let c_title = container
            .get("title")
            .or_else(|| container.get("name"))
            .or_else(|| container.get("phaseType"))
            .and_then(Value::as_str)
            .unwrap_or("未命名分组")
            .to_string();
        let has_nested_stages = container
            .get("stages")
            .and_then(Value::as_array)
            .is_some();
        let item_len = if let Some(sts) = container.get("stages").and_then(Value::as_array) {
            sts.iter()
                .filter_map(|s| s.get("items").and_then(Value::as_array))
                .map(Vec::len)
                .sum()
        } else {
            container
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0)
        };

        egui::CollapsingHeader::new(format!("🧩 #{c_idx} {c_title} ({item_len} 题)"))
            .id_salt(format!("container_{container_key}_{c_idx}"))
            .default_open(c_idx == 0)
            .show(ui, |ui| {
                if has_nested_stages || container_key == "subLessons" {
                    ui.horizontal(|ui| {
                        if ui.button("➕ 新增阶段 (stage)").clicked() {
                            if let Some(obj) = container.as_object_mut() {
                                let sts = obj
                                    .entry("stages".to_string())
                                    .or_insert_with(|| json!([]));
                                if let Some(arr) = sts.as_array_mut() {
                                    let sn = arr.len() + 1;
                                    arr.push(json!({
                                        "id": format!("st-{c_idx}-{sn}"),
                                        "name": format!("阶段 {sn}"),
                                        "items": []
                                    }));
                                }
                            }
                        }
                        if ui.button("🗑 删除此子课").clicked() {
                            delete_container_idx = Some(c_idx);
                        }
                    });
                    if let Some(stages) = container.get_mut("stages").and_then(Value::as_array_mut) {
                        let mut del_st: Option<usize> = None;
                        for (s_idx, st) in stages.iter_mut().enumerate() {
                            let st_name = st
                                .get("name")
                                .or_else(|| st.get("title"))
                                .and_then(Value::as_str)
                                .unwrap_or("未命名阶段")
                                .to_string();
                            let st_cnt = st
                                .get("items")
                                .and_then(Value::as_array)
                                .map(Vec::len)
                                .unwrap_or(0);
                            egui::CollapsingHeader::new(format!(
                                "▸ 阶段 {} · {} ({st_cnt} 题)",
                                s_idx + 1,
                                st_name
                            ))
                            .id_salt(format!("sub_{c_idx}_stage_{s_idx}"))
                            .default_open(s_idx == 0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ComboBox::from_id_salt(format!("add_item_{c_idx}_{s_idx}"))
                                        .selected_text(format!(
                                            "{} ({})",
                                            add_item_type.label(),
                                            add_item_type.as_str()
                                        ))
                                        .show_ui(ui, |ui| {
                                            for t in InteractionType::ALL {
                                                ui.selectable_value(
                                                    add_item_type,
                                                    *t,
                                                    format!("{} ({})", t.label(), t.as_str()),
                                                );
                                            }
                                        });
                                    if ui.button("➕ 添加题目").clicked() {
                                        if let Some(so) = st.as_object_mut() {
                                            let items = so
                                                .entry("items".to_string())
                                                .or_insert_with(|| json!([]));
                                            if let Some(arr) = items.as_array_mut() {
                                                arr.push(add_item_type.default_item_json());
                                            }
                                        }
                                    }
                                    if ui.small_button("🗑 删除阶段").clicked() {
                                        del_st = Some(s_idx);
                                    }
                                });
                                if let Some(items) =
                                    st.get_mut("items").and_then(Value::as_array_mut)
                                {
                                    render_items_list(
                                        ui,
                                        items,
                                        &format!("{c_idx}_{s_idx}"),
                                        vocab_opts,
                                        expr_opts,
                                        grammar_opts,
                                        course_dir,
                                        media_err,
                                    );
                                }
                            });
                        }
                        if let Some(i) = del_st {
                            stages.remove(i);
                        }
                    }
                    return;
                }

                ui.horizontal(|ui| {
                    ComboBox::from_id_salt(format!("add_item_type_{c_idx}"))
                        .selected_text(format!(
                            "{} ({})",
                            add_item_type.label(),
                            add_item_type.as_str()
                        ))
                        .show_ui(ui, |ui| {
                            for t in InteractionType::ALL {
                                ui.selectable_value(
                                    add_item_type,
                                    *t,
                                    format!("{} ({})", t.label(), t.as_str()),
                                );
                            }
                        });
                    if ui.button("➕ 添加题目").clicked() {
                        if let Some(obj) = container.as_object_mut() {
                            let items = obj
                                .entry("items".to_string())
                                .or_insert_with(|| json!([]));
                            if let Some(arr) = items.as_array_mut() {
                                arr.push(add_item_type.default_item_json());
                            }
                        }
                    }
                    if ui.button("🗑 删除此分组").clicked() {
                        delete_container_idx = Some(c_idx);
                    }
                });

                if let Some(items) = container.get_mut("items").and_then(Value::as_array_mut) {
                    render_items_list(
                        ui,
                        items,
                        &format!("{c_idx}"),
                        vocab_opts,
                        expr_opts,
                        grammar_opts,
                        course_dir,
                        media_err,
                    );
                }
            });
    }

    if let Some(idx) = delete_container_idx {
        containers.remove(idx);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_items_list(
    ui: &mut Ui,
    items: &mut Vec<Value>,
    salt_prefix: &str,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
) {
    let mut op: Option<(usize, ItemOp)> = None;
    for (i_idx, item) in items.iter_mut().enumerate() {
        let rt_str = item
            .get("runtimeType")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let rt_enum = InteractionType::from_str_opt(&rt_str);
        let rt_label = rt_enum.map(|t| t.label()).unwrap_or(&rt_str);

        let preview = item
            .get("prompt")
            .or_else(|| item.get("sentence"))
            .or_else(|| item.get("source"))
            .or_else(|| item.get("wordId"))
            .or_else(|| item.get("statement"))
            .or_else(|| item.get("targetText"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(40)
            .collect::<String>();

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("#{} [{}] {}", i_idx + 1, rt_label, preview)).strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("🗑").on_hover_text("删除题目").clicked() {
                        op = Some((i_idx, ItemOp::Delete));
                    }
                    if ui.small_button("⬇").on_hover_text("下移").clicked() {
                        op = Some((i_idx, ItemOp::MoveDown));
                    }
                    if ui.small_button("⬆").on_hover_text("上移").clicked() {
                        op = Some((i_idx, ItemOp::MoveUp));
                    }
                });
            });

            if let (Some(rt), Some(obj)) = (rt_enum, item.as_object_mut()) {
                egui::CollapsingHeader::new("展开编辑字段")
                    .id_salt(format!("item_{salt_prefix}_{i_idx}"))
                    .default_open(false)
                    .show(ui, |ui| {
                        for spec in rt.field_specs() {
                            edit_spec_field(
                                ui,
                                obj,
                                spec.name,
                                spec.required,
                                spec.kind,
                                vocab_opts,
                                expr_opts,
                                grammar_opts,
                                format!("f_{salt_prefix}_{i_idx}_{}", spec.name),
                                course_dir,
                                media_err,
                            );
                        }
                    });
            }
        });
        ui.add_space(4.0);
    }

    if let Some((idx, kind)) = op {
        match kind {
            ItemOp::Delete => {
                items.remove(idx);
            }
            ItemOp::MoveUp if idx > 0 => {
                items.swap(idx, idx - 1);
            }
            ItemOp::MoveDown if idx + 1 < items.len() => {
                items.swap(idx, idx + 1);
            }
            _ => {}
        }
    }
}

enum ItemOp {
    Delete,
    MoveUp,
    MoveDown,
}

fn edit_string_field(
    ui: &mut Ui,
    obj: &mut serde_json::Map<String, Value>,
    key: &str,
    label: &str,
) {
    let mut val = obj
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    ui.horizontal(|ui| {
        ui.label(format!("{label}:"));
        if ui
            .add(TextEdit::singleline(&mut val).desired_width(380.0))
            .changed()
        {
            obj.insert(key.to_string(), Value::String(val));
        }
    });
}

/// Reusable full 17-type schema interaction item editor (shared across Lesson Form,
/// Blueprint inline cards, Teacher authoring cards, and Resource Grammar Practice popup).
#[allow(clippy::too_many_arguments)]
pub fn show_interaction_item_editor(
    ui: &mut Ui,
    item: &mut Value,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    salt_prefix: &str,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
) -> bool {
    show_interaction_item_editor_simplified(
        ui,
        item,
        vocab_opts,
        expr_opts,
        grammar_opts,
        salt_prefix,
        course_dir,
        media_err,
        false,
    )
}

/// Same editor as `show_interaction_item_editor`, optionally hiding optional technical fields
/// via `crate::i18n::is_teacher_hidden_field` in simplified Teacher authoring mode.
#[allow(clippy::too_many_arguments)]
pub fn show_interaction_item_editor_simplified(
    ui: &mut Ui,
    item: &mut Value,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    salt_prefix: &str,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
    hide_technical_fields: bool,
) -> bool {
    let before = item.clone();
    let rt_str = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("multipleChoice")
        .to_string();
    let mut cur_it = InteractionType::from_str_opt(&rt_str).unwrap_or(InteractionType::MultipleChoice);
    let prev_it = cur_it;

    ui.horizontal(|ui| {
        ui.label("题型:");
        ComboBox::from_id_salt(format!("{salt_prefix}_rt"))
            .selected_text(format!("{} ({})", cur_it.label(), cur_it.as_str()))
            .show_ui(ui, |ui| {
                for cand in InteractionType::ALL {
                    ui.selectable_value(
                        &mut cur_it,
                        *cand,
                        format!("{} ({})", cand.label(), cand.as_str()),
                    );
                }
            });
    });
    if cur_it != prev_it {
        *item = switch_runtime_type(item, cur_it);
    }

    if let Some(obj) = item.as_object_mut() {
        let active_rt = cur_it.as_str();
        for spec in cur_it.field_specs() {
            if hide_technical_fields
                && !spec.required
                && crate::i18n::is_teacher_hidden_field(spec.name)
            {
                continue;
            }
            edit_spec_field_with_rt(
                ui,
                obj,
                active_rt,
                spec.name,
                spec.required,
                spec.kind,
                vocab_opts,
                expr_opts,
                grammar_opts,
                format!("shared_{salt_prefix}_{}", spec.name),
                course_dir,
                media_err,
            );
        }
    }
    *item != before
}

#[allow(clippy::too_many_arguments)]
fn edit_spec_field(
    ui: &mut Ui,
    obj: &mut serde_json::Map<String, Value>,
    name: &str,
    required: bool,
    kind: FieldKind,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    salt: String,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
) {
    let rt = obj
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    edit_spec_field_with_rt(
        ui,
        obj,
        &rt,
        name,
        required,
        kind,
        vocab_opts,
        expr_opts,
        grammar_opts,
        salt,
        course_dir,
        media_err,
    );
}

#[allow(clippy::too_many_arguments)]
fn edit_spec_field_with_rt(
    ui: &mut Ui,
    obj: &mut serde_json::Map<String, Value>,
    runtime_type: &str,
    name: &str,
    required: bool,
    kind: FieldKind,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    salt: String,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
) {
    let display_zh = field_display_label(runtime_type, name);
    let label = if required {
        format!("{display_zh} *")
    } else {
        display_zh
    };

    ui.horizontal(|ui| {
        ui.label(RichText::new(label))
            .on_hover_text(format!("JSON 字段: {name}"));
        match kind {
            FieldKind::String => {
                let mut s = obj
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let is_multiline_code = matches!(name, "frontHtml" | "backHtml" | "css" | "transcript");
                let changed = if is_multiline_code {
                    ui.add(
                        TextEdit::multiline(&mut s)
                            .code_editor()
                            .desired_rows(3)
                            .desired_width(420.0),
                    )
                    .changed()
                } else {
                    ui.add(TextEdit::singleline(&mut s).desired_width(340.0))
                        .changed()
                };
                if changed {
                    let is_media_field =
                        name.eq_ignore_ascii_case("audioAsset") || name.eq_ignore_ascii_case("imageAsset");
                    if is_media_field && !s.trim().is_empty() {
                        if let Err(err) = reject_unsafe_media_value(&s) {
                            *media_err = Some(err);
                            return;
                        }
                    }
                    if s.is_empty() && !required {
                        obj.remove(name);
                    } else {
                        obj.insert(name.to_string(), Value::String(s));
                    }
                }
                // Media picker buttons for audioAsset / imageAsset
                if name.eq_ignore_ascii_case("audioAsset") {
                    if ui
                        .small_button("选音频")
                        .on_hover_text("选择本地音频并安全拷入 media/audio/")
                        .clicked()
                    {
                        match pick_course_media_file(course_dir, MediaKind::Audio, Some("audio")) {
                            Ok(Some(rel)) => {
                                obj.insert(name.to_string(), Value::String(rel));
                            }
                            Ok(None) => {}
                            Err(e) => *media_err = Some(format!("音频导入失败: {e}")),
                        }
                    }
                } else if name.eq_ignore_ascii_case("imageAsset")
                    && ui
                        .small_button("选图片")
                        .on_hover_text("选择本地图片并安全拷入 media/images/")
                        .clicked()
                {
                    match pick_course_media_file(course_dir, MediaKind::Image, Some("images")) {
                        Ok(Some(rel)) => {
                            obj.insert(name.to_string(), Value::String(rel));
                        }
                        Ok(None) => {}
                        Err(e) => *media_err = Some(format!("图片导入失败: {e}")),
                    }
                }
            }
            FieldKind::Int => {
                let mut v = obj.get(name).and_then(Value::as_i64).unwrap_or(0);
                if ui.add(egui::DragValue::new(&mut v)).changed() {
                    obj.insert(name.to_string(), json!(v));
                }
            }
            FieldKind::Bool => {
                let mut b = obj.get(name).and_then(Value::as_bool).unwrap_or(false);
                if ui.checkbox(&mut b, "").changed() {
                    obj.insert(name.to_string(), Value::Bool(b));
                }
            }
            FieldKind::StringList => {
                let mut items_vec: Vec<String> = obj
                    .get(name)
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let mut list_changed = false;
                let mut swap_pair = None;
                let mut rm_idx = None;
                let len = items_vec.len();
                let is_audio_list = matches!(
                    name,
                    "audioAssets" | "frontAudioAssets" | "backAudioAssets"
                );
                let is_image_list = matches!(
                    name,
                    "imageAssets" | "frontImageAssets" | "backImageAssets"
                );
                let is_media_list = is_audio_list || is_image_list;
                ui.vertical(|ui| {
                    for (idx, val) in items_vec.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            let prev_val = val.clone();
                            if ui
                                .add(TextEdit::singleline(val).desired_width(280.0))
                                .changed()
                            {
                                if is_media_list && !val.trim().is_empty() {
                                    if let Err(err) = reject_unsafe_media_value(val) {
                                        *val = prev_val;
                                        *media_err = Some(err);
                                    } else {
                                        list_changed = true;
                                    }
                                } else {
                                    list_changed = true;
                                }
                            }
                            if is_media_list && ui.small_button("📁").clicked() {
                                let (mk, sub) = if is_audio_list {
                                    (MediaKind::Audio, "audio")
                                } else {
                                    (MediaKind::Image, "images")
                                };
                                match pick_course_media_file(course_dir, mk, Some(sub)) {
                                    Ok(Some(rel)) => {
                                        *val = rel;
                                        list_changed = true;
                                    }
                                    Ok(None) => {}
                                    Err(e) => *media_err = Some(format!("媒体导入失败: {e}")),
                                }
                            }
                            if idx > 0 && ui.small_button("⬆").clicked() {
                                swap_pair = Some((idx - 1, idx));
                            }
                            if idx + 1 < len && ui.small_button("⬇").clicked() {
                                swap_pair = Some((idx, idx + 1));
                            }
                            if ui.small_button("🗑").clicked() {
                                rm_idx = Some(idx);
                            }
                        });
                    }
                    if ui.small_button("+ 添加项").clicked() {
                        items_vec.push(String::new());
                        list_changed = true;
                    }
                });
                if let Some((a, b)) = swap_pair {
                    items_vec.swap(a, b);
                    list_changed = true;
                } else if let Some(i) = rm_idx {
                    items_vec.remove(i);
                    list_changed = true;
                }
                if list_changed {
                    let vec: Vec<Value> = items_vec.into_iter().map(Value::String).collect();
                    obj.insert(name.to_string(), Value::Array(vec));
                }
            }
            FieldKind::IntList => {
                let nums: Vec<String> = obj
                    .get(name)
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_i64)
                            .map(|n| n.to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                let mut joined = nums.join(", ");
                if ui
                    .add(
                        TextEdit::singleline(&mut joined)
                            .desired_width(220.0)
                            .hint_text("逗号分隔整数，如 0, 2"),
                    )
                    .changed()
                {
                    let vec: Vec<Value> = joined
                        .split(',')
                        .filter_map(|p| p.trim().parse::<i64>().ok())
                        .map(|n| json!(n))
                        .collect();
                    obj.insert(name.to_string(), Value::Array(vec));
                }
            }
            FieldKind::RefWord | FieldKind::RefExpression | FieldKind::RefGrammar => {
                let opts = match kind {
                    FieldKind::RefWord => vocab_opts,
                    FieldKind::RefExpression => expr_opts,
                    FieldKind::RefGrammar => grammar_opts,
                    _ => &[],
                };
                let mut cur = obj
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let prev = cur.clone();
                let display = opts
                    .iter()
                    .find(|(id, _)| id == &cur)
                    .map(|(_, label)| label.as_str())
                    .unwrap_or(if cur.is_empty() { "(无)" } else { cur.as_str() });
                ComboBox::from_id_salt(salt)
                    .selected_text(display)
                    .width(320.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut cur, String::new(), "(无)");
                        for (id, label) in opts {
                            ui.selectable_value(&mut cur, id.clone(), label);
                        }
                    });
                if cur != prev {
                    if cur.is_empty() && !required {
                        obj.remove(name);
                    } else {
                        obj.insert(name.to_string(), Value::String(cur));
                    }
                }
            }
        }
    });
}
