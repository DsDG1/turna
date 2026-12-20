//! Tree pane header, search/filter bar, collapse controls, and multi-select batch toolbar.

use super::actions::apply_batch_template_with_granular_undo;
use super::*;
use crate::theme::TurnaPalette;

pub(super) fn show_tree_toolbar(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TreeState,
    p: &TurnaPalette,
    ext_action: &mut TreeExternalAction,
) {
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
            *ext_action = TreeExternalAction::Toast(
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
            *ext_action = TreeExternalAction::Toast(
                format!("已批量移动 {moved} 节课时（支持单步 Undo）"),
                false,
            );
        } else if clear_multi {
            state.multi_selected.clear();
        }
        ui.add_space(6.0);
    }
}
