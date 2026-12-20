//! Virtualized section/unit/lesson row rendering, drag-and-drop, and context menus.

use super::*;
use crate::theme::TurnaPalette;

pub(super) fn show_tree_rows(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TreeState,
    p: &TurnaPalette,
    is_dark: bool,
    ext_action: &mut TreeExternalAction,
) -> TreeAction {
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
                                *ext_action = TreeExternalAction::RequestAiEdit(node.clone());
                                ui.close_menu();
                            }
                            if ui.button("AI 修正此 Section").clicked() {
                                *ext_action = TreeExternalAction::RequestAiFix(node.clone());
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
                                *ext_action = TreeExternalAction::OpenNewLessonWizard {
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
                                *ext_action = TreeExternalAction::RequestAiEdit(node.clone());
                                ui.close_menu();
                            }
                            if ui.button("AI 修正此 Unit").clicked() {
                                *ext_action = TreeExternalAction::RequestAiFix(node.clone());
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
                                *ext_action = TreeExternalAction::RequestAiEdit(node.clone());
                                ui.close_menu();
                            }
                            if ui.button("AI 修正此课时").clicked() {
                                *ext_action = TreeExternalAction::RequestAiFix(node.clone());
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

    action
}
