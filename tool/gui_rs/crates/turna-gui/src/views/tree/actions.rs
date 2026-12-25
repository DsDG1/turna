//! Tree keyboard shortcuts, bottom action bar, TreeAction dispatch, delete confirmation, and helpers.

use super::*;

pub(super) fn handle_tree_keyboard(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TreeState,
    ext_action: &mut TreeExternalAction,
) -> isize {
    // Keyboard shortcuts (flat node lists built lazily only when navigation/shift-select fires)
    if ui.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
        state.focus_search_requested = true;
    }

    let mut nav_delta: isize = 0;
    if !ui.ctx().egui_wants_keyboard_input()
        && state.pending_delete.is_none()
        && state.rename_target.is_none()
    {
        let f2 = ui.input(|i| i.key_pressed(Key::F2));
        let del = ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace));
        let ctrl_up = ui.input(|i| i.modifiers.command && i.key_pressed(Key::ArrowUp));
        let ctrl_down = ui.input(|i| i.modifiers.command && i.key_pressed(Key::ArrowDown));
        let plain_up = ui.input(|i| !i.modifiers.command && i.key_pressed(Key::ArrowUp));
        let plain_down = ui.input(|i| !i.modifiers.command && i.key_pressed(Key::ArrowDown));

        if f2 {
            if !matches!(selected, SelectedNode::None) {
                *ext_action = TreeExternalAction::FocusEditorName;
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

    nav_delta
}

pub(super) fn show_bottom_toolbar_and_dispatch(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TreeState,
    action: &mut TreeAction,
    ext_action: &mut TreeExternalAction,
) {
    let p = palette(ui.ctx());
    show_bottom_toolbar(ui, &*store, selected, action, ext_action);
    apply_tree_action(action, store, selected, state, ext_action);
    show_rename_modal(ui, store, state);
    show_delete_confirmation_modal(ui, &p, store, selected, state, ext_action);
}

pub(super) fn apply_batch_template_with_granular_undo(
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
    let idx = store
        .bundle
        .sections
        .iter()
        .position(|s| s.id == cur_sec_id)?;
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

fn show_bottom_toolbar(
    ui: &mut Ui,
    store: &CourseStore,
    selected: &mut SelectedNode,
    action: &mut TreeAction,
    ext_action: &mut TreeExternalAction,
) {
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
                SelectedNode::Section(sid) => *action = TreeAction::MoveSection(sid, -1),
                SelectedNode::Unit {
                    section_id,
                    unit_id,
                } => *action = TreeAction::MoveUnit(section_id, unit_id, -1),
                SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } => *action = TreeAction::MoveLesson(section_id, unit_id, lesson_id, -1),
                SelectedNode::None => {}
            }
        }
        if ui
            .add_enabled(can_move, egui::Button::new("⬇").small())
            .on_hover_text("下移当前节点 (Ctrl+↓)")
            .clicked()
        {
            match selected.clone() {
                SelectedNode::Section(sid) => *action = TreeAction::MoveSection(sid, 1),
                SelectedNode::Unit {
                    section_id,
                    unit_id,
                } => *action = TreeAction::MoveUnit(section_id, unit_id, 1),
                SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } => *action = TreeAction::MoveLesson(section_id, unit_id, lesson_id, 1),
                SelectedNode::None => {}
            }
        }
        match selected.clone() {
            SelectedNode::Section(sid) => {
                if ui.small_button("+ 单元").clicked() {
                    *action = TreeAction::AddUnit(sid);
                }
            }
            SelectedNode::Unit {
                section_id,
                unit_id,
            }
            | SelectedNode::Lesson {
                section_id,
                unit_id,
                ..
            } => {
                if ui.small_button("+ 课时").clicked() {
                    *ext_action = TreeExternalAction::OpenNewLessonWizard {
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
            *ext_action = TreeExternalAction::ToggleTeacherPane;
        }
        if let Some(cur_name) = current_node_name(store, selected) {
            ui.weak(format!("当前: {cur_name}"));
        }
    });
}

fn apply_tree_action(
    action: &mut TreeAction,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TreeState,
    ext_action: &mut TreeExternalAction,
) {
    match std::mem::replace(action, TreeAction::None) {
        TreeAction::None => {}
        TreeAction::CloneSection(sid) => {
            if let Some(new_sid) = store.clone_section(&sid) {
                *selected = SelectedNode::Section(new_sid.clone());
                *ext_action = TreeExternalAction::Toast(
                    format!("已克隆章节 `{new_sid}`（支持 Undo）"),
                    false,
                );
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
                *ext_action = TreeExternalAction::Toast(
                    format!("已克隆单元 `{new_uid}`（支持 Undo）"),
                    false,
                );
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
                *ext_action = TreeExternalAction::Toast(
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
            *ext_action = TreeExternalAction::Toast(format!("已批量克隆 {n} 节课时"), false);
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
}

fn show_rename_modal(ui: &mut Ui, store: &mut CourseStore, state: &mut TreeState) {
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
                let resp = ui.add(TextEdit::singleline(&mut state.rename_draft).desired_width(w));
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
}

fn show_delete_confirmation_modal(
    ui: &mut Ui,
    p: &crate::theme::TurnaPalette,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TreeState,
    ext_action: &mut TreeExternalAction,
) {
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
                        ui.label(
                            RichText::new("删除后可通过 Ctrl+Z 撤销。")
                                .small()
                                .color(p.text_muted),
                        );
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
                    ui.strong(format!(
                        "确定要删除单元「{name}」(`{unit_id}`) 及其下属课时吗？"
                    ));
                    if !blocking_refs.is_empty() {
                        ui.colored_label(
                            p.warn,
                            format!(
                                "注意：以下单元先修依赖了 `{unit_id}`：{}",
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
                    ui.label(
                        RichText::new("删除后可通过 Ctrl+Z 撤销。")
                            .small()
                            .color(p.text_muted),
                    );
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
                PendingTreeDelete::Section { id, .. } => match store.delete_section_checked(&id) {
                    Ok(true) => {
                        *selected = SelectedNode::None;
                        *ext_action =
                            TreeExternalAction::Toast(format!("已删除章节 `{id}`"), false);
                    }
                    Ok(false) => {}
                    Err(refs) => {
                        *ext_action = TreeExternalAction::Toast(
                            format!("删除被先修引用拦截：{}", refs.join(", ")),
                            true,
                        );
                    }
                },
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
}
