//! Course Overview view: clickable KPI cards, resource coverage, 6-dim quality badges,
//! Section/Unit/Lesson search, muted empty lesson chips, Health Worklist dispatch, & Markdown export.

use egui::{Color32, RichText, ScrollArea, Stroke, Ui};
use turna_course_core::{CourseStore, InteractionType, OverviewStats, TemplateType};

use crate::icons::Icon;
use crate::theme::{cefr_color, palette, soft_tint};
use crate::ui_kit::{
    accent_card, accent_subtle_button, clamped_width, kpi_tile, pane_header, progress_bar_styled,
    readable_tint_fg, responsive_action_row, responsive_grid_cards, secondary_button, soft_badge,
    surface_card,
};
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

struct CachedOverviewLesson {
    id: String,
    name: String,
    search_low: String,
    template: TemplateType,
    is_empty: bool,
    item_count: usize,
    chip_text: String,
}

struct CachedOverviewUnit {
    id: String,
    name: String,
    search_low: String,
    lessons: Vec<CachedOverviewLesson>,
}

struct CachedOverviewSection {
    id: String,
    search_low: String,
    interaction_summary: String,
    units: Vec<CachedOverviewUnit>,
}

struct FilteredOverviewUnit {
    unit_idx: usize,
    lesson_indices: Vec<usize>,
}

struct FilteredOverviewSection {
    sec_idx: usize,
    units: Vec<FilteredOverviewUnit>,
}

#[derive(Default)]
pub struct OverviewState {
    pub search: String,
    pub filter_template: Option<String>,
    pub export_status: Option<String>,
    pub show_health: bool,
    pub health: HealthViewState,
    cached_key: Option<(u64, u64, u64)>,
    cached_stats: OverviewStats,
    cached_sections: Vec<CachedOverviewSection>,
    // Filtered hierarchy cache (zero per-frame allocations when search/filter unchanged)
    filter_cache_valid: bool,
    filter_cache_rev: (u64, u64, u64),
    filter_cache_search: String,
    filter_cache_template: Option<String>,
    filtered_sections: Vec<FilteredOverviewSection>,
    section_heights: Vec<f32>,
    last_avail_w_bucket: i32,
}

impl OverviewState {
    pub fn reset_for_course_switch(&mut self) {
        self.search.clear();
        self.filter_template = None;
        self.export_status = None;
        self.cached_key = None;
        self.cached_sections.clear();
        self.filter_cache_valid = false;
        self.filtered_sections.clear();
        self.section_heights.clear();
        self.filter_cache_search.clear();
        self.filter_cache_template = None;
        self.last_avail_w_bucket = 0;
        self.health.reset_for_course_switch();
    }

    fn ensure_cache(&mut self, store: &CourseStore) {
        let key = (
            store.structure_revision(),
            store.resources_revision(),
            store.problems_revision(),
        );
        if self.cached_key == Some(key) {
            return;
        }
        let stats = OverviewStats::compute(&store.bundle, &store.last_problems);
        let mut secs = Vec::with_capacity(store.bundle.sections.len());
        for (sec_summary, section) in stats.sections.iter().zip(store.bundle.sections.iter()) {
            let interaction_summary = if sec_summary.interaction_counts.is_empty() {
                String::new()
            } else {
                sec_summary
                    .interaction_counts
                    .iter()
                    .map(|(k, v)| {
                        let label = InteractionType::from_str_opt(k)
                            .map(|t| t.label())
                            .unwrap_or(k.as_str());
                        format!("{label} {v}")
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            let mut units = Vec::with_capacity(section.units.len());
            for u in &section.units {
                let mut lessons = Vec::with_capacity(u.lessons.len());
                for l in &u.lessons {
                    let tpl = l.template_type();
                    let item_count = l.item_count();
                    let is_empty = if item_count > 0 { false } else { l.is_empty() };
                    let chip_text = if is_empty {
                        format!("[{}] {} (空)", tpl.label(), l.name)
                    } else {
                        format!("[{}] {}", tpl.label(), l.name)
                    };
                    lessons.push(CachedOverviewLesson {
                        id: l.id.clone(),
                        name: l.name.clone(),
                        search_low: format!("{} {}", l.name, l.id).to_lowercase(),
                        template: tpl,
                        is_empty,
                        item_count,
                        chip_text,
                    });
                }
                units.push(CachedOverviewUnit {
                    id: u.id.clone(),
                    name: u.name.clone(),
                    search_low: format!("{} {}", u.name, u.id).to_lowercase(),
                    lessons,
                });
            }
            secs.push(CachedOverviewSection {
                id: section.id.clone(),
                search_low: format!("{} {}", sec_summary.name, sec_summary.id).to_lowercase(),
                interaction_summary,
                units,
            });
        }
        self.cached_stats = stats;
        self.cached_sections = secs;
        self.cached_key = Some(key);
        self.filter_cache_valid = false;
    }

    fn ensure_filtered_cache(&mut self) {
        let Some(rev) = self.cached_key else {
            return;
        };
        if self.filter_cache_valid
            && self.filter_cache_rev == rev
            && self.filter_cache_search == self.search
            && self.filter_cache_template == self.filter_template
        {
            return;
        }
        let q = self.search.trim().to_lowercase();
        let filter_tpl = self.filter_template.as_deref();
        let mut filtered = Vec::with_capacity(self.cached_sections.len());
        for (sec_i, (sec_summary, cached_sec)) in self
            .cached_stats
            .sections
            .iter()
            .zip(self.cached_sections.iter())
            .enumerate()
        {
            if let Some(ft) = filter_tpl {
                if !sec_summary.template_counts.contains_key(ft) {
                    continue;
                }
            }
            let sec_text_match = q.is_empty() || cached_sec.search_low.contains(&q);
            let mut units_out = Vec::new();
            for (u_i, unit) in cached_sec.units.iter().enumerate() {
                let unit_text_match = sec_text_match || unit.search_low.contains(&q);
                let mut lesson_indices = Vec::new();
                for (l_i, lesson) in unit.lessons.iter().enumerate() {
                    if let Some(ft) = filter_tpl {
                        if lesson.template.as_str() != ft {
                            continue;
                        }
                    }
                    if !unit_text_match && !lesson.search_low.contains(&q) {
                        continue;
                    }
                    lesson_indices.push(l_i);
                }
                if unit_text_match || !lesson_indices.is_empty() {
                    units_out.push(FilteredOverviewUnit {
                        unit_idx: u_i,
                        lesson_indices,
                    });
                }
            }
            let sec_match = sec_text_match || !units_out.is_empty();
            if sec_match {
                filtered.push(FilteredOverviewSection {
                    sec_idx: sec_i,
                    units: units_out,
                });
            }
        }
        self.section_heights = vec![220.0; filtered.len()];
        self.filtered_sections = filtered;
        self.filter_cache_rev = rev;
        self.filter_cache_search.clear();
        self.filter_cache_search.push_str(&self.search);
        self.filter_cache_template = self.filter_template.clone();
        self.filter_cache_valid = true;
    }
}

pub fn show_overview_view(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut OverviewState,
) -> OverviewAction {
    let mut action = OverviewAction::None;
    state.ensure_cache(store);

    let p = palette(ui.ctx());
    let is_dark = p.bg.r() < 128;
    show_overview_header(ui, store, state, &mut action);
    ui.add_space(8.0);

    if state.show_health {
        surface_card(ui, |ui| {
            match show_health_panel(ui, store, &mut state.health) {
                HealthPanelAction::None => {}
                HealthPanelAction::JumpToNode(target) => {
                    action = OverviewAction::JumpToNode(target);
                }
                HealthPanelAction::ExecuteRepairStep { action_id, node } => {
                    action = OverviewAction::ExecuteHealthStep { action_id, node };
                }
            }
        });
        ui.add_space(8.0);
    }

    // Fluid responsive KPI grid (adapts 7 -> 4 -> 3 -> 2 -> 1 columns steplessly)
    show_overview_kpi_grid(ui, state, &mut action);
    let stats = &state.cached_stats;

    ui.add_space(10.0);

    surface_card(ui, |ui| {
        ui.label(
            RichText::new("资源覆盖率")
                .size(14.5)
                .strong()
                .color(p.text),
        );
        ui.add_space(4.0);
        coverage_row(
            ui,
            "词汇 (vocab)",
            stats.vocab_referenced,
            stats.vocab_total,
        );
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
            let [r, g, b] = tpl.badge_rgb();
            let tpl_col = Color32::from_rgb(r, g, b);
            let active = state.filter_template.as_deref() == Some(tpl_str.as_str());
            let label = format!("{} ({})", tpl.label(), count);
            let clicked = if active {
                accent_subtle_button(ui, None, &label, tpl_col).clicked()
            } else {
                ui.selectable_label(
                    false,
                    RichText::new(&label).color(readable_tint_fg(tpl_col, is_dark)),
                )
                .clicked()
            };
            if clicked {
                state.filter_template = if active { None } else { Some(tpl_str.clone()) };
            }
        }
        let search_w = clamped_width(ui, 230.0, 120.0);
        ui.add(
            egui::TextEdit::singleline(&mut state.search)
                .hint_text("搜索 Section / Unit / Lesson 名称或 ID...")
                .desired_width(search_w),
        );
    });

    ui.add_space(8.0);

    state.ensure_filtered_cache();
    show_overview_sections_scroll(ui, state, &mut action);
    action
}

fn show_overview_header(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut OverviewState,
    action: &mut OverviewAction,
) {
    let p = palette(ui.ctx());
    pane_header(
        ui,
        p.domain_overview,
        Icon::Map,
        "课程总览",
        Some("结构规模、资源覆盖率、质量均值与健康体检"),
        |ui| {
            let health_btn = if state.show_health {
                "收起课程体检"
            } else {
                "课程体检"
            };
            if accent_subtle_button(ui, Some(Icon::Zap), health_btn, p.domain_overview).clicked() {
                state.show_health = !state.show_health;
                if state.show_health && !state.health.scanned {
                    state.health.refresh(store);
                }
            }
            if secondary_button(ui, Some(Icon::RefreshCw), "刷新校验").clicked() {
                *action = OverviewAction::RunValidation;
            }
            if secondary_button(ui, Some(Icon::Copy), "复制 Markdown").clicked() {
                let md = build_filtered_markdown(
                    &state.cached_stats,
                    &state.cached_sections,
                    store,
                    &state.search,
                    state.filter_template.as_deref(),
                );
                ui.ctx().copy_text(md);
                state.export_status = Some("已复制当前筛选结果 Markdown 至剪贴板".to_string());
            }
            if secondary_button(ui, Some(Icon::Download), "导出 Markdown").clicked() {
                let md = build_filtered_markdown(
                    &state.cached_stats,
                    &state.cached_sections,
                    store,
                    &state.search,
                    state.filter_template.as_deref(),
                );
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
        },
    );
}

fn show_overview_kpi_grid(ui: &mut Ui, state: &OverviewState, action: &mut OverviewAction) {
    let p = palette(ui.ctx());
    let stats = &state.cached_stats;
    responsive_grid_cards(ui, 124.0, 7, 7, |ui, idx| match idx {
        0 => kpi_tile(
            ui,
            "Sections",
            &stats.section_count.to_string(),
            p.domain_tree,
            None,
        ),
        1 => kpi_tile(
            ui,
            "Units",
            &stats.unit_count.to_string(),
            p.domain_editor,
            None,
        ),
        2 => kpi_tile(
            ui,
            "Lessons",
            &stats.lesson_count.to_string(),
            p.domain_workshop,
            None,
        ),
        3 => kpi_tile(
            ui,
            "空课时",
            &stats.empty_lesson_count.to_string(),
            if stats.empty_lesson_count > 0 {
                p.warn
            } else {
                p.success
            },
            None,
        ),
        4 => kpi_tile(
            ui,
            "总题 / 页数",
            &stats.total_items.to_string(),
            p.domain_copilot,
            None,
        ),
        5 => {
            let err_resp = ui
                .scope(|ui| {
                    kpi_tile(
                        ui,
                        "校验错误 ↗",
                        &stats.error_count.to_string(),
                        if stats.error_count > 0 {
                            p.danger
                        } else {
                            p.success
                        },
                        None,
                    );
                })
                .response
                .interact(egui::Sense::click())
                .on_hover_text("点击打开校验与 Lint 问题面板");
            if err_resp.clicked() {
                *action = OverviewAction::OpenValidationPane;
            }
        }
        _ => {
            let warn_resp = ui
                .scope(|ui| {
                    kpi_tile(
                        ui,
                        "Lint 警告 ↗",
                        &stats.warning_count.to_string(),
                        if stats.warning_count > 0 {
                            p.warn
                        } else {
                            p.success
                        },
                        None,
                    );
                })
                .response
                .interact(egui::Sense::click())
                .on_hover_text("点击打开校验与 Lint 问题面板");
            if warn_resp.clicked() {
                *action = OverviewAction::OpenValidationPane;
            }
        }
    });
}

fn show_overview_sections_scroll(
    ui: &mut Ui,
    state: &mut OverviewState,
    action: &mut OverviewAction,
) {
    let p = palette(ui.ctx());
    let is_dark = p.bg.r() < 128;
    let avail_w_bucket = (ui.available_width() / 16.0).round() as i32;
    if state.last_avail_w_bucket != avail_w_bucket
        || state.section_heights.len() != state.filtered_sections.len()
    {
        state.last_avail_w_bucket = avail_w_bucket;
        state.section_heights = vec![220.0; state.filtered_sections.len()];
    }

    let stats = &state.cached_stats;
    let cached_sections = &state.cached_sections;
    let filtered_sections = &state.filtered_sections;
    let section_heights = &mut state.section_heights;
    ScrollArea::vertical()
        .id_salt("overview_sections_scroll")
        .show_viewport(ui, |ui, viewport| {
            let content_top = ui.cursor().min.y;
            let spacing_y = ui.spacing().item_spacing.y;
            let gap = 6.0_f32;
            let overscan = 240.0_f32;
            let avail_w = ui.available_width().max(1.0);
            for (filt_i, fsec) in filtered_sections.iter().enumerate() {
                let Some(sec_summary) = stats.sections.get(fsec.sec_idx) else {
                    continue;
                };
                let Some(cached_sec) = cached_sections.get(fsec.sec_idx) else {
                    continue;
                };

                let est_h = section_heights.get(filt_i).copied().unwrap_or(220.0);
                let local_y = ui.cursor().min.y - content_top;
                if local_y + est_h < viewport.min.y - overscan
                    || local_y > viewport.max.y + overscan
                {
                    ui.allocate_exact_size(
                        egui::vec2(avail_w, (est_h - spacing_y).max(0.0)),
                        egui::Sense::hover(),
                    );
                    continue;
                }

                let quality_mean = sec_summary.quality_mean;
                let q_color = if quality_mean >= 0.80 {
                    p.success
                } else if quality_mean >= 0.65 {
                    p.warn
                } else {
                    p.danger
                };

                let start_y = ui.cursor().min.y;
                ui.push_id(fsec.sec_idx, |ui| {
                    accent_card(ui, q_color, |ui| {
                        responsive_action_row(
                            ui,
                            480.0,
                            |ui| {
                                ui.label(RichText::new(&sec_summary.name).strong().size(15.0));
                                ui.label(
                                    RichText::new(&sec_summary.id)
                                        .monospace()
                                        .size(11.5)
                                        .color(p.text_muted),
                                );
                                if !sec_summary.level.is_empty() {
                                    soft_badge(
                                        ui,
                                        &sec_summary.level,
                                        cefr_color(&sec_summary.level, is_dark),
                                    );
                                }
                                if quality_mean > 0.0 {
                                    soft_badge(
                                        ui,
                                        &format!("质量 {:.0}%", quality_mean * 100.0),
                                        q_color,
                                    );
                                }
                            },
                            |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{} Units · {} Lessons (空 {}) · {} 题/页",
                                        sec_summary.unit_count,
                                        sec_summary.lesson_count,
                                        sec_summary.empty_lesson_count,
                                        sec_summary.item_count
                                    ))
                                    .size(11.5)
                                    .color(p.text_secondary),
                                );
                            },
                        );

                        if !cached_sec.interaction_summary.is_empty() {
                            ui.label(
                                RichText::new(&cached_sec.interaction_summary)
                                    .small()
                                    .weak(),
                            );
                        }

                        ui.add_space(4.0);
                        for funit in &fsec.units {
                            let Some(unit) = cached_sec.units.get(funit.unit_idx) else {
                                continue;
                            };
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .selectable_label(
                                        false,
                                        RichText::new(&unit.name).strong().small(),
                                    )
                                    .clicked()
                                {
                                    *action = OverviewAction::JumpToNode(SelectedNode::Unit {
                                        section_id: cached_sec.id.clone(),
                                        unit_id: unit.id.clone(),
                                    });
                                }
                                for &l_i in &funit.lesson_indices {
                                    let Some(lesson) = unit.lessons.get(l_i) else {
                                        continue;
                                    };
                                    let tpl = lesson.template;
                                    let [r, g, b] = tpl.badge_rgb();
                                    let tpl_col = Color32::from_rgb(r, g, b);
                                    let btn = if lesson.is_empty {
                                        egui::Button::new(
                                            RichText::new(&lesson.chip_text)
                                                .small()
                                                .color(p.text_muted),
                                        )
                                        .fill(p.bg_surface)
                                        .stroke(Stroke::new(1.0_f32, soft_tint(p.warn, 120)))
                                    } else {
                                        egui::Button::new(
                                            RichText::new(&lesson.chip_text)
                                                .small()
                                                .color(readable_tint_fg(tpl_col, is_dark)),
                                        )
                                        .fill(p.soft_chip_bg(tpl_col))
                                        .stroke(Stroke::new(1.0_f32, p.border_subtle))
                                    };
                                    let resp = ui.add(btn);
                                    if resp.hovered() {
                                        resp.clone().on_hover_text(format!(
                                            "{} ({}) · {} 题/页 — 点击跳转编辑",
                                            lesson.name, lesson.id, lesson.item_count
                                        ));
                                    }
                                    if resp.clicked() {
                                        *action =
                                            OverviewAction::JumpToNode(SelectedNode::Lesson {
                                                section_id: cached_sec.id.clone(),
                                                unit_id: unit.id.clone(),
                                                lesson_id: lesson.id.clone(),
                                            });
                                    }
                                }
                            });
                        }
                    });
                    ui.add_space(gap);
                });
                let measured_h = (ui.cursor().min.y - start_y).max(40.0);
                if let Some(slot) = section_heights.get_mut(filt_i) {
                    *slot = measured_h;
                }
            }
        });
}

fn build_filtered_markdown(
    stats: &OverviewStats,
    cached_sections: &[CachedOverviewSection],
    store: &CourseStore,
    search: &str,
    filter_template: Option<&str>,
) -> String {
    let q = search.trim().to_lowercase();
    if q.is_empty() && filter_template.is_none() {
        return stats.to_markdown_with_hierarchy(&store.bundle, search, filter_template);
    }
    let mut out = stats.to_markdown(&store.bundle.index.language);
    out.push_str("\n## 筛选后的课程层级\n");
    for (sec_summary, cached_sec) in stats.sections.iter().zip(cached_sections.iter()) {
        let sec_text_match = q.is_empty() || cached_sec.search_low.contains(&q);
        let mut matched_units = Vec::new();
        for unit in &cached_sec.units {
            let unit_text_match = sec_text_match || unit.search_low.contains(&q);
            let mut matched_lessons = Vec::new();
            for l in &unit.lessons {
                if let Some(ft) = filter_template {
                    if l.template.as_str() != ft {
                        continue;
                    }
                }
                if !unit_text_match && !l.search_low.contains(&q) {
                    continue;
                }
                matched_lessons.push(format!(
                    "    - `{}` {} [{}] ({} 题)",
                    l.id,
                    l.name,
                    l.template.as_str(),
                    l.item_count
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
                sec_summary.name,
                sec_summary.id,
                matched_units.join("\n")
            ));
        }
    }
    out
}

fn coverage_row(ui: &mut Ui, label: &str, used: usize, total: usize) {
    let p = palette(ui.ctx());
    let pct = OverviewStats::coverage_pct(used, total);
    let bar_col = if total == 0 {
        p.text_muted
    } else if pct >= 80.0 {
        p.success
    } else if pct >= 40.0 {
        p.warn
    } else {
        p.danger
    };
    responsive_action_row(
        ui,
        420.0,
        |ui| {
            ui.label(RichText::new(label).color(p.text_secondary));
        },
        |ui| {
            progress_bar_styled(
                ui,
                if total == 0 { 0.0 } else { pct / 100.0 },
                bar_col,
                &format!("{used}/{total} ({pct:.1}%)"),
                240.0,
            );
        },
    );
}
