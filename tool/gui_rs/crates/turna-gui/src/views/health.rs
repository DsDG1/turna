//! Read-only Course Health Audit & Repair Worklist panel with Experience OS action dispatch,
//! completion percentage, and estimated AI call count.
//!
//! Mirrors the retired Python editor.

use egui::{RichText, ScrollArea, Ui};
use turna_course_core::{
    action_title, audit_course_summary, is_completion_finding, CourseStore, HealthFinding,
    HealthSeverity, RepairStep,
};

use crate::icons::Icon;
use crate::theme::palette;
use crate::ui_kit::{
    accent_card, inset_panel, progress_bar_styled, responsive_two_col, secondary_button, soft_badge,
};
use crate::views::SelectedNode;

#[derive(Debug, Clone)]
pub enum HealthPanelAction {
    None,
    JumpToNode(SelectedNode),
    ExecuteRepairStep {
        action_id: String,
        node: SelectedNode,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HealthFindingGroup {
    #[default]
    All,
    Completion,
    Technical,
}

#[derive(Default)]
pub struct HealthViewState {
    pub findings: Vec<HealthFinding>,
    pub completion_findings: Vec<HealthFinding>,
    pub technical_findings: Vec<HealthFinding>,
    pub repair_steps: Vec<RepairStep>,
    pub scanned: bool,
    pub scanned_at: String,
    pub total_sections: usize,
    pub completed_sections: usize,
    pub severity_filter: Option<HealthSeverity>,
    pub group_filter: HealthFindingGroup,
    // Precomputed counts & filtered index cache
    data_rev: u64,
    cached_counts_key: Option<(u64, usize, usize)>,
    cached_err_count: usize,
    cached_warn_count: usize,
    cached_info_count: usize,
    cached_est_ai_calls: usize,
    cached_filter_key: Option<(u64, usize, HealthFindingGroup, Option<HealthSeverity>)>,
    cached_filtered_indices: Vec<usize>,
    finding_heights: Vec<f32>,
    last_findings_width_bucket: i32,
}

impl HealthViewState {
    pub fn reset_for_course_switch(&mut self) {
        self.findings.clear();
        self.completion_findings.clear();
        self.technical_findings.clear();
        self.repair_steps.clear();
        self.scanned = false;
        self.scanned_at.clear();
        self.total_sections = 0;
        self.completed_sections = 0;
        self.severity_filter = None;
        self.group_filter = HealthFindingGroup::All;
        self.data_rev = self.data_rev.wrapping_add(1);
        self.cached_counts_key = None;
        self.cached_err_count = 0;
        self.cached_warn_count = 0;
        self.cached_info_count = 0;
        self.cached_est_ai_calls = 0;
        self.cached_filter_key = None;
        self.cached_filtered_indices.clear();
        self.finding_heights.clear();
        self.last_findings_width_bucket = 0;
    }

    pub fn refresh(&mut self, store: &CourseStore) {
        let summary = audit_course_summary(&store.bundle, 400, 30);
        self.findings = summary.findings;
        self.completion_findings = summary.completion_findings;
        self.technical_findings = summary.technical_findings;
        self.repair_steps = summary.steps;
        self.scanned_at = summary.scanned_at;
        self.total_sections = summary.total_sections;
        self.completed_sections = summary.completed_sections;
        self.scanned = true;
        self.data_rev = self.data_rev.wrapping_add(1);
        self.recompute_counts();
        self.cached_filter_key = None;
        self.finding_heights.clear();
    }

    fn recompute_counts(&mut self) {
        let mut errs = 0usize;
        let mut warns = 0usize;
        let mut infos = 0usize;
        for f in &self.findings {
            match f.severity {
                HealthSeverity::Error => errs += 1,
                HealthSeverity::Warning => warns += 1,
                HealthSeverity::Info => infos += 1,
            }
        }
        self.cached_err_count = errs;
        self.cached_warn_count = warns;
        self.cached_info_count = infos;
        self.cached_est_ai_calls = self.repair_steps.iter().map(|s| s.estimated_calls).sum();
        self.cached_counts_key =
            Some((self.data_rev, self.findings.len(), self.repair_steps.len()));
    }

    fn ensure_counts(&mut self) {
        let key = (self.data_rev, self.findings.len(), self.repair_steps.len());
        if self.cached_counts_key != Some(key) {
            self.recompute_counts();
        }
    }

    fn ensure_filtered_indices(&mut self) {
        let key = (
            self.data_rev,
            self.findings.len(),
            self.group_filter,
            self.severity_filter,
        );
        if self.cached_filter_key == Some(key) {
            return;
        }
        self.cached_filtered_indices.clear();
        for (idx, f) in self.findings.iter().enumerate() {
            match self.group_filter {
                HealthFindingGroup::Completion if !is_completion_finding(&f.kind) => continue,
                HealthFindingGroup::Technical if is_completion_finding(&f.kind) => continue,
                _ => {}
            }
            if let Some(sev) = self.severity_filter {
                if f.severity != sev {
                    continue;
                }
            }
            self.cached_filtered_indices.push(idx);
        }
        self.finding_heights = vec![76.0; self.cached_filtered_indices.len()];
        self.cached_filter_key = Some(key);
    }
}

/// Render the embedded course health audit panel.
pub fn show_health_panel(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut HealthViewState,
) -> HealthPanelAction {
    let mut action = HealthPanelAction::None;

    let total_secs = if state.scanned {
        state.total_sections
    } else {
        store.bundle.sections.len()
    };
    let done_secs = if state.scanned {
        state.completed_sections
    } else {
        store
            .bundle
            .sections
            .iter()
            .filter(|s| {
                !s.units.is_empty()
                    && s.units
                        .iter()
                        .any(|u| u.lessons.iter().any(|l| !l.is_empty()))
            })
            .count()
    };
    let completion = if total_secs == 0 {
        1.0
    } else {
        done_secs as f32 / total_secs as f32
    };
    state.ensure_counts();
    let est_ai_calls = state.cached_est_ai_calls;

    let p = palette(ui.ctx());

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("课程体检工作单").strong().color(p.text));
        if secondary_button(ui, Some(Icon::RefreshCw), "立即体检扫描").clicked() {
            state.refresh(store);
        }
        progress_bar_styled(
            ui,
            completion,
            p.domain_overview,
            &format!(
                "完成度 {:.0}% ({done_secs}/{total_secs})",
                completion * 100.0
            ),
            165.0,
        );
        if state.scanned {
            if !state.scanned_at.is_empty() {
                ui.label(
                    RichText::new(format!("扫描于 {}", state.scanned_at))
                        .small()
                        .color(p.text_muted),
                );
            }
            ui.label(
                RichText::new(format!("预估 AI：~{est_ai_calls} 次"))
                    .small()
                    .color(p.text_muted),
            );
            let errs = state.cached_err_count;
            let warns = state.cached_warn_count;
            let infos = state.cached_info_count;
            ui.selectable_value(
                &mut state.group_filter,
                HealthFindingGroup::All,
                format!("全部 ({})", state.findings.len()),
            );
            ui.selectable_value(
                &mut state.group_filter,
                HealthFindingGroup::Completion,
                format!("施工进度 ({})", state.completion_findings.len()),
            );
            ui.selectable_value(
                &mut state.group_filter,
                HealthFindingGroup::Technical,
                format!("技术/质量 ({})", state.technical_findings.len()),
            );
            if ui
                .selectable_label(
                    state.severity_filter.is_none(),
                    format!("全级别 ({})", state.findings.len()),
                )
                .clicked()
            {
                state.severity_filter = None;
            }
            if ui
                .selectable_label(
                    state.severity_filter == Some(HealthSeverity::Error),
                    RichText::new(format!("错误 ({errs})")).color(p.danger),
                )
                .clicked()
            {
                state.severity_filter = Some(HealthSeverity::Error);
            }
            if ui
                .selectable_label(
                    state.severity_filter == Some(HealthSeverity::Warning),
                    RichText::new(format!("警告 ({warns})")).color(p.warn),
                )
                .clicked()
            {
                state.severity_filter = Some(HealthSeverity::Warning);
            }
            if ui
                .selectable_label(
                    state.severity_filter == Some(HealthSeverity::Info),
                    format!("提示 ({infos})"),
                )
                .clicked()
            {
                state.severity_filter = Some(HealthSeverity::Info);
            }
        }
    });
    ui.add_space(6.0);

    if !state.scanned {
        ui.label(
            RichText::new("只读扫描：零写盘、零 LLM。检测空课、词汇螺旋缺口、阅读空段、听力缺口、语法未覆盖、前置依赖环与词条冲突。")
                .small()
                .color(p.text_muted),
        );
        return action;
    }

    if state.findings.is_empty() {
        ui.colored_label(p.success, "✓ 课程体检通过，未发现结构或资源隐患。");
        return action;
    }

    state.ensure_filtered_indices();

    responsive_two_col(ui, 620.0, |ui, col| {
        if col == 0 {
            ui.label(RichText::new("发现项 (点击定位)").strong().color(p.text));
            ui.add_space(4.0);
            let width_bucket = (ui.available_width() / 16.0).round() as i32;
            if state.last_findings_width_bucket != width_bucket
                || state.finding_heights.len() != state.cached_filtered_indices.len()
            {
                state.last_findings_width_bucket = width_bucket;
                state.finding_heights = vec![76.0; state.cached_filtered_indices.len()];
            }
            let findings = &state.findings;
            let filtered = &state.cached_filtered_indices;
            let heights = &mut state.finding_heights;
            ScrollArea::vertical()
                .max_height(300.0)
                .id_salt("health_findings_scroll")
                .show_viewport(ui, |ui, viewport| {
                    let content_top = ui.cursor().min.y;
                    let spacing_y = ui.spacing().item_spacing.y;
                    let overscan = 160.0_f32;
                    let avail_w = ui.available_width().max(1.0);
                    for (row_i, &f_idx) in filtered.iter().enumerate() {
                        let est_h = heights.get(row_i).copied().unwrap_or(76.0);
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
                        let Some(f) = findings.get(f_idx) else {
                            continue;
                        };
                        let color = match f.severity {
                            HealthSeverity::Error => p.danger,
                            HealthSeverity::Warning => p.warn,
                            HealthSeverity::Info => p.accent_text,
                        };
                        let start_y = ui.cursor().min.y;
                        ui.push_id(f_idx, |ui| {
                            accent_card(ui, color, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    soft_badge(
                                        ui,
                                        &format!("{} · {}", f.severity.label(), f.kind_label),
                                        color,
                                    );
                                    ui.strong(&f.title);
                                });
                                if !f.detail.is_empty() {
                                    ui.label(
                                        RichText::new(&f.detail).small().color(p.text_secondary),
                                    );
                                }
                                if !f.section_id.is_empty()
                                    && ui.small_button("定位到课程树").clicked()
                                {
                                    action = HealthPanelAction::JumpToNode(node_from_ids(
                                        &f.section_id,
                                        &f.unit_id,
                                        &f.lesson_id,
                                    ));
                                }
                            });
                            ui.add_space(5.0);
                        });
                        let measured_h = (ui.cursor().min.y - start_y).max(28.0);
                        if let Some(slot) = heights.get_mut(row_i) {
                            *slot = measured_h;
                        }
                    }
                });
        } else {
            ui.label(
                RichText::new("建议修复工作单 (结构 → 听力 → 质量 → 资源)")
                    .strong()
                    .color(p.text),
            );
            ui.add_space(4.0);
            ScrollArea::vertical()
                .max_height(300.0)
                .id_salt("health_repair_scroll")
                .show(ui, |ui| {
                    if state.repair_steps.is_empty() {
                        ui.label(
                            RichText::new("暂无需要自动排程的修复项。")
                                .small()
                                .color(p.text_muted),
                        );
                    } else {
                        for step in &state.repair_steps {
                            inset_panel(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    soft_badge(ui, &step.step_id, p.accent_text);
                                    ui.strong(&step.title);
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(action_title(&step.action_id))
                                            .small()
                                            .color(p.accent_text),
                                    );
                                    ui.label(
                                        RichText::new(format!("({})", step.action_id))
                                            .small()
                                            .color(p.text_muted),
                                    );
                                    if step.estimated_calls > 0 {
                                        ui.label(
                                            RichText::new(format!(
                                                "· ~{} AI",
                                                step.estimated_calls
                                            ))
                                            .small()
                                            .color(p.text_muted),
                                        );
                                    }
                                    if ui.small_button("执行 →").clicked() {
                                        action = HealthPanelAction::ExecuteRepairStep {
                                            action_id: step.action_id.clone(),
                                            node: node_from_ids(
                                                &step.section_id,
                                                &step.unit_id,
                                                &step.lesson_id,
                                            ),
                                        };
                                    }
                                });
                            });
                            ui.add_space(5.0);
                        }
                    }
                });
        }
    });

    action
}

fn node_from_ids(section_id: &str, unit_id: &str, lesson_id: &str) -> SelectedNode {
    if !lesson_id.is_empty() && !unit_id.is_empty() {
        SelectedNode::Lesson {
            section_id: section_id.to_string(),
            unit_id: unit_id.to_string(),
            lesson_id: lesson_id.to_string(),
        }
    } else if !unit_id.is_empty() {
        SelectedNode::Unit {
            section_id: section_id.to_string(),
            unit_id: unit_id.to_string(),
        }
    } else if !section_id.is_empty() {
        SelectedNode::Section(section_id.to_string())
    } else {
        SelectedNode::None
    }
}
