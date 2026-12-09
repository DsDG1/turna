//! Course Overview view: KPI cards, resource coverage, template distribution, Markdown export.

use egui::{Color32, ProgressBar, RichText, ScrollArea, Ui};
use turna_course_core::{CourseStore, InteractionType, OverviewStats, TemplateType};

use crate::icons::Icon;
use crate::theme::{palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::ui_kit::{kpi_tile, secondary_button, soft_badge, surface_card};
use crate::views::health::{show_health_panel, HealthViewState};
use crate::views::SelectedNode;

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
) -> Option<SelectedNode> {
    let mut jump: Option<SelectedNode> = None;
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
            if secondary_button(ui, Some(Icon::Download), "导出 Markdown").clicked() {
                let md = stats.to_markdown(&store.bundle.index.language);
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
        surface_card(ui, |ui| {
            if let Some(target) = show_health_panel(ui, store, &mut state.health) {
                jump = Some(target);
            }
        });
        ui.add_space(8.0);
    }

    // KPI summary cards (3px accent top bar)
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
        kpi_tile(
            ui,
            "校验错误",
            &stats.error_count.to_string(),
            if stats.error_count > 0 {
                DANGER_RED
            } else {
                SUCCESS_GREEN
            },
            None,
        );
        kpi_tile(
            ui,
            "Lint 警告",
            &stats.warning_count.to_string(),
            if stats.warning_count > 0 {
                WARN_AMBER
            } else {
                SUCCESS_GREEN
            },
            None,
        );
    });

    ui.add_space(10.0);

    // Resource coverage bars inside a sleek surface card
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

    // Template distribution filter chips + search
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
                .hint_text("按 Section 名称/ID 搜索...")
                .desired_width(220.0),
        );
    });

    ui.add_space(8.0);

    let q = state.search.trim().to_lowercase();
    ScrollArea::vertical()
        .id_salt("overview_sections_scroll")
        .show(ui, |ui| {
            for (sec_summary, section) in stats.sections.iter().zip(store.bundle.sections.iter()) {
                if !q.is_empty()
                    && !sec_summary.name.to_lowercase().contains(&q)
                    && !sec_summary.id.to_lowercase().contains(&q)
                {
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

                surface_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&sec_summary.name).strong().size(15.5));
                        ui.label(RichText::new(&sec_summary.id).monospace().size(12.0).color(p.text_muted));
                        if !sec_summary.level.is_empty() {
                            soft_badge(ui, &sec_summary.level, p.accent_text);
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

                    // Expand Units and clickable Lesson chips (matches course_overview.py)
                    ui.add_space(4.0);
                    for unit in &section.units {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .selectable_label(false, RichText::new(format!("📘 {}", unit.name)).strong().small())
                                .clicked()
                            {
                                jump = Some(SelectedNode::Unit {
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
                                let [r, g, b] = tpl.badge_rgb();
                                let empty_mark = if lesson.is_empty() { " ⚠空" } else { "" };
                                let chip_text = format!(
                                    "[{}] {}{}",
                                    tpl.label(),
                                    lesson.name,
                                    empty_mark
                                );
                                let btn = egui::Button::new(
                                    RichText::new(chip_text).small().color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(r, g, b));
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
                                    jump = Some(SelectedNode::Lesson {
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
    jump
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
