//! Three-level course tree sidebar (Section -> Unit -> Lesson).

use egui::{Color32, RichText, ScrollArea, Ui};
use turna_course_core::{CourseStore, TemplateType};

use crate::views::SelectedNode;

pub struct TreeState {
    pub search: String,
    #[allow(dead_code)]
    pub new_lesson_template: TemplateType,
}

impl Default for TreeState {
    fn default() -> Self {
        Self {
            search: String::new(),
            new_lesson_template: TemplateType::Intro,
        }
    }
}

pub enum TreeAction {
    None,
    #[allow(dead_code)]
    AddSection,
    DeleteSection(String),
    MoveSection(String, isize),
    AddUnit(String),
    DeleteUnit(String, String),
    MoveUnit(String, String, isize),
    AddLesson(String, String, TemplateType),
    CloneLesson(String, String, String),
    DeleteLesson(String, String, String),
    MoveLesson(String, String, String, isize),
}

pub fn show_course_tree(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TreeState,
) {
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(
            egui::TextEdit::singleline(&mut state.search)
                .hint_text("搜索名称 / ID / 课型...")
                .desired_width(ui.available_width() - 54.0),
        );
        if ui.small_button("+章").on_hover_text("新增 Section").clicked() {
            let id = store.add_section("新章节", Some("A1".to_string()));
            *selected = SelectedNode::Section(id);
        }
    });
    ui.separator();

    let query = state.search.trim().to_lowercase();
    let mut action = TreeAction::None;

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

                let is_sec_selected = matches!(selected, SelectedNode::Section(id) if id == &section.id);
                let sec_header = egui::CollapsingHeader::new(
                    RichText::new(format!("📂 {} ({})", section.name, section.units.len())).strong(),
                )
                .id_salt(format!("sec-{}", section.id))
                .default_open(section.units.len() <= 8 || !query.is_empty());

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

                        let unit_header = egui::CollapsingHeader::new(format!(
                            "📘 {} ({})",
                            unit.name,
                            unit.lessons.len()
                        ))
                        .id_salt(format!("unit-{}", unit.id))
                        .default_open(!query.is_empty() || unit.lessons.len() <= 10);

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

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("[{}]", tpl.label()))
                                            .size(11.0)
                                            .color(Color32::WHITE)
                                            .background_color(badge_color),
                                    );
                                    let empty_tag = if lesson.is_empty() { " (空)" } else { "" };
                                    let label = format!("{}{}", lesson.name, empty_tag);
                                    let resp = ui.selectable_label(is_sel, label);
                                    if resp.clicked() {
                                        *selected = SelectedNode::Lesson {
                                            section_id: section.id.clone(),
                                            unit_id: unit.id.clone(),
                                            lesson_id: lesson.id.clone(),
                                        };
                                    }
                                    resp.context_menu(|ui| {
                                        if ui.button("克隆课时 (Ctrl+D)").clicked() {
                                            action = TreeAction::CloneLesson(
                                                section.id.clone(),
                                                unit.id.clone(),
                                                lesson.id.clone(),
                                            );
                                            ui.close_menu();
                                        }
                                        if ui.button("上移").clicked() {
                                            action = TreeAction::MoveLesson(
                                                section.id.clone(),
                                                unit.id.clone(),
                                                lesson.id.clone(),
                                                -1,
                                            );
                                            ui.close_menu();
                                        }
                                        if ui.button("下移").clicked() {
                                            action = TreeAction::MoveLesson(
                                                section.id.clone(),
                                                unit.id.clone(),
                                                lesson.id.clone(),
                                                1,
                                            );
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui.button("🗑 删除课时").clicked() {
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
                            ui.menu_button("新增课时", |ui| {
                                for tpl in TemplateType::ALL {
                                    if ui.button(format!("{} ({})", tpl.label(), tpl.as_str())).clicked() {
                                        action = TreeAction::AddLesson(
                                            section.id.clone(),
                                            unit.id.clone(),
                                            *tpl,
                                        );
                                        ui.close_menu();
                                    }
                                }
                            });
                            if ui.button("上移 Unit").clicked() {
                                action = TreeAction::MoveUnit(section.id.clone(), unit.id.clone(), -1);
                                ui.close_menu();
                            }
                            if ui.button("下移 Unit").clicked() {
                                action = TreeAction::MoveUnit(section.id.clone(), unit.id.clone(), 1);
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("🗑 删除 Unit").clicked() {
                                action = TreeAction::DeleteUnit(section.id.clone(), unit.id.clone());
                                ui.close_menu();
                            }
                        });
                    }
                });

                if sec_resp.header_response.clicked() || is_sec_selected && false {
                    *selected = SelectedNode::Section(section.id.clone());
                }
                sec_resp.header_response.context_menu(|ui| {
                    if ui.button("新增 Unit").clicked() {
                        action = TreeAction::AddUnit(section.id.clone());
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
        TreeAction::AddSection => {
            let id = store.add_section("新章节", Some("A1".to_string()));
            *selected = SelectedNode::Section(id);
        }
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
    }
}
