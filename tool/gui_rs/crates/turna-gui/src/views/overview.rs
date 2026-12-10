//! Course Overview view: clickable KPI cards, resource coverage, 6-dim quality badges,
//! Section/Unit/Lesson search, muted empty lesson chips, Health Worklist dispatch, & Markdown export.

use egui::{Color32, ProgressBar, RichText, ScrollArea, Stroke, Ui};
use turna_course_core::{
    compute_section_quality_mean, CourseStore, InteractionType, OverviewStats, TemplateType,
};

use crate::icons::Icon;
use crate::theme::{palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::ui_kit::{kpi_tile, secondary_button, soft_badge, surface_card};
use crate::views::health::{show_health_panel, HealthPanelAction, HealthViewState};
use crate::views::SelectedNode;

#[derive(Debug, Clone)]
pub enum OverviewAction {
    None,
    JumpToNode(SelectedNode),
    OpenValidationPane,
    RunValidation,
    ExecuteHealthStep {
        action_id: String,
        node: SelectedNode,
    },
}

#[derive(Default)]
pub struct OverviewState {
    pub search: String,
    pub filter_template: Option<String>,
    pub export_status: Option<String>,
    pub show_health: bool,
    pub health: HealthViewState,
}

pub fn show_overview_view(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut OverviewState,
) -> OverviewAction {
    let mut action = OverviewAction::None;
    let stats = OverviewStats::compute(&store.bundle, &store.last_problems);

    let p = palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.add(Icon::Map.widget(20.0, p.accent_text));
        ui.heading("课程总览");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let health_btn = if state.show_health {
                "收起课程体检"
            } else {
                "课程体检"
            };
            if secondary_button(ui, Some(Icon::Zap), health_btn).clicked() {
                state.show_health = !state.show_health;
                if state.show_health && !state.health.scanned {
                    state.health.refresh(store);
                }
            }
            if secondary_button(ui, Some(Icon::RefreshCw), "刷新校验").clicked() {
                action = OverviewAction::RunValidation;
            }
            if secondary_button(ui, Some(Icon::Copy), "复制 Markdown").clicked() {
                let md = build_filtered_markdown(&stats, store, state);
                ui.ctx().copy_text(md);
                state.export_status = Some("已复制当前筛选结果 Markdown 至剪贴板".to_string());
            }
            if secondary_button(ui, Some(Icon::Download), "导出 Markdown").clicked() {
                let md = build_filtered_markdown(&stats, store, state);
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("course_overview.md")
                    .add_filter("Markdown", &["md"])
                    .save_file()
                {
                    match std::fs::write(&path, md) {
                        Ok(()) => {
                            state.export_status = Some(format!("已导出至 {}", path.display()));
                        }
                        Err(e) => {
                            state.export_status = Some(format!("导出失败: {e}"));
                        }
                    }
                }
            }
            if let Some(msg) = &state.export_status {
                ui.label(RichText::new(msg).small().color(p.text_secondary));
            }
        });
    });
    ui.add_space(6.0);

    if state.show_health {
        surface_card(ui, |ui| match show_health_panel(ui, store, &mut state.health) {
            HealthPanelAction::None => {}
            HealthPanelAction::JumpToNode(target) => {
                action = OverviewAction::JumpToNode(target);
            }
            HealthPanelAction::ExecuteRepairStep { action_id, node } => {
                action = OverviewAction::ExecuteHealthStep { action_id, node };
            }
        });
        ui.add_space(8.0);
    }

    // KPI summary cards (Validation Error & Lint Warning tiles are clickable -> Validation Pane)
    ui.horizontal_wrapped(|ui| {
        kpi_tile(ui, "Sections", &stats.section_count.to_string(), BRAND_TEAL, None);
        kpi_tile(ui, "Units", &stats.unit_count.to_string(), BRAND_TEAL, None);
        kpi_tile(ui, "Lessons", &stats.lesson_count.to_string(), BRAND_TEAL, None);
        kpi_tile(
            ui,
            "空课时",
            &stats.empty_lesson_count.to_string(),
            if stats.empty_lesson_count > 0 {
                WARN_AMBER
            } else {
                SUCCESS_GREEN
            },
            None,
        );
        kpi_tile(ui, "总题 / 页数", &stats.total_items.to_string(), BRAND_TEAL, None);

        let err_resp = ui
            .scope(|ui| {
                kpi_tile(
                    ui,
                    "校验错误 ↗",
                    &stats.error_count.to_string(),
                    if stats.error_count > 0 {
                        DANGER_RED
                    } else {
                        SUCCESS_GREEN
                    },
                    None,
                );
            })
            .response
            .interact(egui::Sense::click())
            .on_hover_text("点击打开校验与 Lint 问题面板");
        if err_resp.clicked() {
            action = OverviewAction::OpenValidationPane;
        }

        let warn_resp = ui
            .scope(|ui| {
                kpi_tile(
                    ui,
                    "Lint 警告 ↗",
                    &stats.warning_count.to_string(),
                    if stats.warning_count > 0 {
                        WARN_AMBER
                    } else {
                        SUCCESS_GREEN
                    },
                    None,
                );
            })
            .response
            .interact(egui::Sense::click())
            .on_hover_text("点击打开校验与 Lint 问题面板");
        if warn_resp.clicked() {
            action = OverviewAction::OpenValidationPane;
        }
    });

    ui.add_space(10.0);

    surface_card(ui, |ui| {
        ui.label(RichText::new("资源覆盖率").size(14.5).strong().color(p.text));
        ui.add_space(4.0);
        coverage_row(ui, "词汇 (vocab)", stats.vocab_referenced, stats.vocab_total);
        coverage_row(
            ui,
            "常用表达 (expressions)",
            stats.expression_referenced,
            stats.expression_total,
        );
        coverage_row(
            ui,
            "语法点 (grammar_points)",
            stats.grammar_referenced,
            stats.grammar_total,
        );
    });

    ui.add_space(8.0);

    ui.horizontal_wrapped(|ui| {
        ui.label("课型分布:");
        if ui
            .selectable_label(state.filter_template.is_none(), "全部")
            .clicked()
        {
            state.filter_template = None;
        }
        for (tpl_str, count) in &stats.template_counts {
            let tpl = TemplateType::from_str_lossy(tpl_str);
            let active = state.filter_template.as_deref() == Some(tpl_str.as_str());
            if ui
                .selectable_label(active, format!("{} ({})", tpl.label(), count))
                .clicked()
            {
                state.filter_template = if active {
                    None
                } else {
                    Some(tpl_str.clone())
                };
            }
        }
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut state.search)
                .hint_text("搜索 Section / Unit / Lesson 名称或 ID...")
                .desired_width(240.0),
        );
    });

    ui.add_space(8.0);

    let q = state.search.trim().to_lowercase();
    ScrollArea::vertical()
        .id_salt("overview_sections_scroll")
        .show(ui, |ui| {
            for (sec_summary, section) in stats.sections.iter().zip(store.bundle.sections.iter()) {
                let sec_match = q.is_empty()
                    || sec_summary.name.to_lowercase().contains(&q)
                    || sec_summary.id.to_lowercase().contains(&q)
                    || section.units.iter().any(|u| {
                        u.name.to_lowercase().contains(&q)
                            || u.id.to_lowercase().contains(&q)
                            || u.lessons.iter().any(|l| {
                                l.name.to_lowercase().contains(&q)
                                    || l.id.to_lowercase().contains(&q)
                            })
                    });
                if !sec_match {
                    continue;
                }
                if let Some(ref ft) = state.filter_template {
                    let has_tpl = section.units.iter().any(|u| {
                        u.lessons
                            .iter()
                            .any(|l| l.template_type().as_str() == ft.as_str())
                    });
                    if !has_tpl {
                        continue;
                    }
                }

                let quality_mean = compute_section_quality_mean(section, &store.bundle.vocab);
                let q_color = if quality_mean >= 0.80 {
                    SUCCESS_GREEN
                } else if quality_mean >= 0.65 {
                    WARN_AMBER
                } else {
                    DANGER_RED
                };

                surface_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&sec_summary.name).strong().size(15.5));
                        ui.label(
                            RichText::new(&sec_summary.id)
                                .monospace()
                                .size(12.0)
                                .color(p.text_muted),
                        );
                        if !sec_summary.level.is_empty() {
                            soft_badge(ui, &sec_summary.level, p.accent_text);
                        }
                        if quality_mean > 0.0 {
                            soft_badge(
                                ui,
                                &format!("质量 {:.0}%", quality_mean * 100.0),
                                q_color,
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} Units · {} Lessons (空 {}) · {} 题/页",
                                    sec_summary.unit_count,
                                    sec_summary.lesson_count,
                                    sec_summary.empty_lesson_count,
                                    sec_summary.item_count
                                ))
                                .size(12.0)
                                .color(p.text_secondary),
                            );
                        });
                    });

                    if !sec_summary.interaction_counts.is_empty() {
                        let summary_str: Vec<String> = sec_summary
                            .interaction_counts
                            .iter()
                            .map(|(k, v)| {
                                let label = InteractionType::from_str_opt(k)
                                    .map(|t| t.label())
                                    .unwrap_or(k.as_str());
                                format!("{label} {v}")
                            })
                            .collect();
                        ui.label(RichText::new(summary_str.join(" · ")).small().weak());
                    }

                    ui.add_space(4.0);
                    for unit in &section.units {
                        let unit_matches = q.is_empty()
                            || sec_summary.name.to_lowercase().contains(&q)
                            || sec_summary.id.to_lowercase().contains(&q)
                            || unit.name.to_lowercase().contains(&q)
                            || unit.id.to_lowercase().contains(&q);
                        let any_l = unit.lessons.iter().any(|l| {
                            l.name.to_lowercase().contains(&q) || l.id.to_lowercase().contains(&q)
                        });
                        if !unit_matches && !any_l {
                            continue;
                        }
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .selectable_label(
                                    false,
                                    RichText::new(&unit.name).strong().small(),
                                )
                                .clicked()
                            {
                                action = OverviewAction::JumpToNode(SelectedNode::Unit {
                                    section_id: section.id.clone(),
                                    unit_id: unit.id.clone(),
                                });
                            }
                            for lesson in &unit.lessons {
                                let tpl = lesson.template_type();
                                if let Some(ref ft) = state.filter_template {
                                    if tpl.as_str() != ft.as_str() {
                                        continue;
                                    }
                                }
                                if !unit_matches
                                    && !lesson.name.to_lowercase().contains(&q)
                                    && !lesson.id.to_lowercase().contains(&q)
                                {
                                    continue;
                                }
                                let is_empty = lesson.is_empty();
                                let [r, g, b] = tpl.badge_rgb();
                                let chip_text = if is_empty {
                                    format!("[{}] {} (空)", tpl.label(), lesson.name)
                                } else {
                                    format!("[{}] {}", tpl.label(), lesson.name)
                                };
                                // Empty lesson chips render muted neutral gray with subtle warning border
                                let btn = if is_empty {
                                    egui::Button::new(
                                        RichText::new(chip_text).small().color(p.text_muted),
                                    )
                                    .fill(p.bg_elevated)
                                    .stroke(Stroke::new(1.0_f32, WARN_AMBER))
                                } else {
                                    egui::Button::new(
                                        RichText::new(chip_text).small().color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(r, g, b))
                                };
                                if ui
                                    .add(btn)
                                    .on_hover_text(format!(
                                        "{} ({}) · {} 题/页 — 点击跳转编辑",
                                        lesson.name,
                                        lesson.id,
                                        lesson.item_count()
                                    ))
                                    .clicked()
                                {
                                    action = OverviewAction::JumpToNode(SelectedNode::Lesson {
                                        section_id: section.id.clone(),
                                        unit_id: unit.id.clone(),
                                        lesson_id: lesson.id.clone(),
                                    });
                                }
                            }
                        });
                    }
                });
                ui.add_space(6.0);
            }
        });
    action
}

fn build_filtered_markdown(
    stats: &OverviewStats,
    store: &CourseStore,
    state: &OverviewState,
) -> String {
    let q = state.search.trim().to_lowercase();
    if q.is_empty() && state.filter_template.is_none() {
        return stats.to_markdown_with_hierarchy(
            &store.bundle,
            &state.search,
            state.filter_template.as_deref(),
        );
    }
    let mut out = stats.to_markdown(&store.bundle.index.language);
    out.push_str("\n## 筛选后的课程层级\n");
    for sec in &store.bundle.sections {
        let mut matched_units = Vec::new();
        for unit in &sec.units {
            let mut matched_lessons = Vec::new();
            for l in &unit.lessons {
                if let Some(ref ft) = state.filter_template {
                    if l.template_type().as_str() != ft.as_str() {
                        continue;
                    }
                }
                if !q.is_empty()
                    && !l.name.to_lowercase().contains(&q)
                    && !l.id.to_lowercase().contains(&q)
                    && !unit.name.to_lowercase().contains(&q)
                    && !sec.name.to_lowercase().contains(&q)
                {
                    continue;
                }
                matched_lessons.push(format!(
                    "    - `{}` {} [{}] ({} 题)",
                    l.id,
                    l.name,
                    l.template_type().as_str(),
                    l.item_count()
                ));
            }
            if !matched_lessons.is_empty() {
                matched_units.push(format!(
                    "  - **{}** (`{}`)\n{}",
                    unit.name,
                    unit.id,
                    matched_lessons.join("\n")
                ));
            }
        }
        if !matched_units.is_empty() {
            out.push_str(&format!(
                "- **{}** (`{}`)\n{}\n",
                sec.name,
                sec.id,
                matched_units.join("\n")
            ));
        }
    }
    out
}

fn coverage_row(ui: &mut Ui, label: &str, used: usize, total: usize) {
    let pct = OverviewStats::coverage_pct(used, total);
    ui.horizontal(|ui| {
        ui.set_min_width(160.0);
        ui.label(label);
        ui.add(
            ProgressBar::new(if total == 0 { 0.0 } else { pct / 100.0 })
                .text(format!("{used}/{total} ({pct:.1}%)"))
                .desired_width(260.0),
        );
    });
}
