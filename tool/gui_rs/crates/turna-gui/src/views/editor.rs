//! Node attribute & schema-driven lesson interaction editor + JSON tab.

use egui::{Color32, ComboBox, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{json, Value};
use turna_course_core::{
    CourseStore, FieldKind, InteractionType, Lesson, TemplateType, LESSON_PRESETS,
};

use crate::views::blueprint::show_lesson_blueprint;
use crate::views::SelectedNode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LessonTab {
    Blueprint,
    Form,
    Json,
}

pub struct EditorState {
    pub lesson_tab: LessonTab,
    pub add_item_type: InteractionType,
    pub new_lesson_template: TemplateType,
    pub json_draft_lesson_id: String,
    pub json_draft: String,
    pub json_error: Option<String>,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            lesson_tab: LessonTab::Form,
            add_item_type: InteractionType::MultipleChoice,
            new_lesson_template: TemplateType::Intro,
            json_draft_lesson_id: String::new(),
            json_draft: String::new(),
            json_error: None,
        }
    }
}

pub fn show_editor_panel(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut EditorState,
) {
    match selected.clone() {
        SelectedNode::None => {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("请在左侧课程树中选择 Section / Unit / Lesson 进行编辑").weak());
            });
        }
        SelectedNode::Section(sec_id) => {
            show_section_editor(ui, store, &sec_id, selected);
        }
        SelectedNode::Unit {
            section_id,
            unit_id,
        } => {
            show_unit_editor(ui, store, &section_id, &unit_id, selected, state);
        }
        SelectedNode::Lesson {
            section_id,
            unit_id,
            lesson_id,
        } => {
            show_lesson_editor(ui, store, &section_id, &unit_id, &lesson_id, state);
        }
    }
}

fn show_section_editor(
    ui: &mut Ui,
    store: &mut CourseStore,
    sec_id: &str,
    selected: &mut SelectedNode,
) {
    let Some(idx) = store.bundle.sections.iter().position(|s| s.id == sec_id) else {
        ui.label("未找到该 Section");
        return;
    };

    ui.heading(format!("📂 Section · {}", store.bundle.sections[idx].name));
    ui.separator();

    let mut name = store.bundle.sections[idx].name.clone();
    let mut desc = store.bundle.sections[idx].description.clone();
    let mut level = store.bundle.sections[idx].level.clone().unwrap_or_default();
    let id_ro = store.bundle.sections[idx].id.clone();

    let mut changed = false;
    egui::Grid::new("sec_props_grid")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            ui.label("ID (不可变):");
            ui.monospace(&id_ro);
            ui.end_row();

            ui.label("名称:");
            if ui
                .add(TextEdit::singleline(&mut name).desired_width(420.0))
                .changed()
            {
                changed = true;
            }
            ui.end_row();

            ui.label("CEFR 等级:");
            if ui
                .add(TextEdit::singleline(&mut level).hint_text("例如 A1 / A2 / B1").desired_width(140.0))
                .changed()
            {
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
        });

    if changed {
        store.bundle.sections[idx].name = name;
        store.bundle.sections[idx].description = desc;
        store.bundle.sections[idx].level = if level.trim().is_empty() {
            None
        } else {
            Some(level)
        };
    }

    ui.add_space(12.0);
    if ui.button("➕ 新增 Unit").clicked() {
        if let Some(uid) = store.add_unit(sec_id, "新单元") {
            *selected = SelectedNode::Unit {
                section_id: sec_id.to_string(),
                unit_id: uid,
            };
        }
    }
}

fn show_unit_editor(
    ui: &mut Ui,
    store: &mut CourseStore,
    sec_id: &str,
    unit_id: &str,
    selected: &mut SelectedNode,
    state: &mut EditorState,
) {
    let Some(s_idx) = store.bundle.sections.iter().position(|s| s.id == sec_id) else {
        ui.label("未找到该 Section");
        return;
    };
    let Some(u_idx) = store.bundle.sections[s_idx]
        .units
        .iter()
        .position(|u| u.id == unit_id)
    else {
        ui.label("未找到该 Unit");
        return;
    };

    ui.heading(format!(
        "📘 Unit · {}",
        store.bundle.sections[s_idx].units[u_idx].name
    ));
    ui.separator();

    let id_ro = store.bundle.sections[s_idx].units[u_idx].id.clone();
    let mut name = store.bundle.sections[s_idx].units[u_idx].name.clone();
    let mut desc = store.bundle.sections[s_idx].units[u_idx].description.clone();
    let mut changed = false;

    egui::Grid::new("unit_props_grid")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            ui.label("ID (不可变):");
            ui.monospace(&id_ro);
            ui.end_row();

            ui.label("名称:");
            if ui
                .add(TextEdit::singleline(&mut name).desired_width(420.0))
                .changed()
            {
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
        });

    if changed {
        store.bundle.sections[s_idx].units[u_idx].name = name;
        store.bundle.sections[s_idx].units[u_idx].description = desc;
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
        if ui.button("➕ 新增课时").clicked() {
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
    });
}

fn show_lesson_editor(
    ui: &mut Ui,
    store: &mut CourseStore,
    sec_id: &str,
    unit_id: &str,
    lesson_id: &str,
    state: &mut EditorState,
) {
    let Some(s_idx) = store.bundle.sections.iter().position(|s| s.id == sec_id) else {
        ui.label("未找到该 Section");
        return;
    };
    let Some(u_idx) = store.bundle.sections[s_idx]
        .units
        .iter()
        .position(|u| u.id == unit_id)
    else {
        ui.label("未找到该 Unit");
        return;
    };
    let Some(l_idx) = store.bundle.sections[s_idx].units[u_idx]
        .lessons
        .iter()
        .position(|l| l.id == lesson_id)
    else {
        ui.label("未找到该 Lesson");
        return;
    };

    // Snapshot resource options for reference dropdowns.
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

    let lesson_name = store.bundle.sections[s_idx].units[u_idx].lessons[l_idx].name.clone();
    let tpl = store.bundle.sections[s_idx].units[u_idx].lessons[l_idx].template_type();
    let [r, g, b] = tpl.badge_rgb();

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(" {} ", tpl.label()))
                .color(Color32::WHITE)
                .background_color(Color32::from_rgb(r, g, b)),
        );
        ui.heading(&lesson_name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.selectable_value(&mut state.lesson_tab, LessonTab::Json, "JSON 视图");
            ui.selectable_value(&mut state.lesson_tab, LessonTab::Form, "高级编辑");
            ui.selectable_value(&mut state.lesson_tab, LessonTab::Blueprint, "🎨 蓝图");
            ui.separator();
            egui::ComboBox::from_id_salt("apply_lesson_preset_combo")
                .selected_text("套用预设...")
                .width(120.0)
                .show_ui(ui, |ui| {
                    for preset in LESSON_PRESETS {
                        if ui
                            .selectable_label(false, format!("{} — {}", preset.label, preset.description))
                            .clicked()
                        {
                            store.apply_preset_to_lesson(sec_id, unit_id, lesson_id, preset.id);
                            state.json_draft_lesson_id.clear();
                        }
                    }
                });
        });
    });
    ui.separator();

    match state.lesson_tab {
        LessonTab::Blueprint => {
            let lesson = &mut store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
            if show_lesson_blueprint(ui, lesson) {
                state.json_draft_lesson_id.clear();
            }
        }
        LessonTab::Form => {
            ScrollArea::vertical()
                .id_salt("lesson_form_scroll")
                .show(ui, |ui| {
                    let lesson = &mut store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
                    show_lesson_attributes_bar(ui, lesson);
                    ui.add_space(8.0);
                    show_lesson_content_form(
                        ui,
                        lesson,
                        &vocab_opts,
                        &expr_opts,
                        &grammar_opts,
                        &mut state.add_item_type,
                    );
                });
        }
        LessonTab::Json => {
            if state.json_draft_lesson_id != lesson_id {
                let lesson = &store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
                state.json_draft = serde_json::to_string_pretty(lesson).unwrap_or_default();
                state.json_draft_lesson_id = lesson_id.to_string();
                state.json_error = None;
            }
            ui.horizontal(|ui| {
                if ui.button("应用 JSON 修改").clicked() {
                    match serde_json::from_str::<Lesson>(&state.json_draft) {
                        Ok(mut parsed) => {
                            // Enforce immutable ID constraint!
                            parsed.id = lesson_id.to_string();
                            store.push_undo();
                            store.bundle.sections[s_idx].units[u_idx].lessons[l_idx] = parsed;
                            state.json_error = None;
                        }
                        Err(e) => {
                            state.json_error = Some(format!("JSON 解析失败: {e}"));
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
}

fn show_lesson_attributes_bar(ui: &mut Ui, lesson: &mut Lesson) {
    egui::CollapsingHeader::new("属性（ID / 名称 / 描述 / 模板）")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("lesson_attr_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("ID (不可变):");
                    ui.monospace(&lesson.id);
                    ui.end_row();

                    ui.label("名称:");
                    ui.add(TextEdit::singleline(&mut lesson.name).desired_width(420.0));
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
                        lesson.template = Some(cur_tpl.as_str().to_string());
                    }
                    ui.end_row();
                });
        });
}

fn show_lesson_content_form(
    ui: &mut Ui,
    lesson: &mut Lesson,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    add_item_type: &mut InteractionType,
) {
    let container_key = if lesson.content.contains_key("subLessons") {
        "subLessons"
    } else if lesson.content.contains_key("listeningPhases") {
        "listeningPhases"
    } else if lesson.content.contains_key("stages") {
        "stages"
    } else if lesson.content.contains_key("pages") {
        "pages"
    } else {
        lesson.template_type().primary_content_key()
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

    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("内容容器: {container_key}")).strong());
        if ui.button("➕ 新增容器分组").clicked() {
            let entry = lesson
                .content
                .entry(container_key.to_string())
                .or_insert_with(|| json!([]));
            if let Some(arr) = entry.as_array_mut() {
                let n = arr.len() + 1;
                if container_key == "subLessons" {
                    arr.push(json!({
                        "id": format!("sl-{n}"),
                        "name": format!("子课 {n}"),
                        "stages": [{
                            "id": format!("st-{n}-1"),
                            "name": "阶段 1",
                            "items": []
                        }]
                    }));
                } else {
                    arr.push(json!({
                        "id": format!("grp-{n}"),
                        "name": format!("分组 {n}"),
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
                    );
                }
            });
    }

    if let Some(idx) = delete_container_idx {
        containers.remove(idx);
    }
}

fn render_items_list(
    ui: &mut Ui,
    items: &mut Vec<Value>,
    salt_prefix: &str,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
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
) {
    let label = if required {
        format!("{name} *")
    } else {
        name.to_string()
    };

    ui.horizontal(|ui| {
        ui.label(RichText::new(label).monospace());
        match kind {
            FieldKind::String => {
                let mut s = obj
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if ui
                    .add(TextEdit::singleline(&mut s).desired_width(360.0))
                    .changed()
                {
                    if s.is_empty() && !required {
                        obj.remove(name);
                    } else {
                        obj.insert(name.to_string(), Value::String(s));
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
                let lines: Vec<String> = obj
                    .get(name)
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let mut joined = lines.join("\n");
                if ui
                    .add(
                        TextEdit::multiline(&mut joined)
                            .desired_rows(2)
                            .desired_width(360.0)
                            .hint_text("每行一项"),
                    )
                    .changed()
                {
                    let vec: Vec<Value> = joined
                        .lines()
                        .map(|l| l.trim())
                        .filter(|l| !l.is_empty())
                        .map(|l| Value::String(l.to_string()))
                        .collect();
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
