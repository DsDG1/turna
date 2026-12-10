//! Read-only Course Health Audit & Repair Worklist panel with Experience OS action dispatch,
//! completion percentage, and estimated AI call count.
//!
//! Mirrors `tool/gui/src/widgets/course_health_panel.py`.

use egui::{ProgressBar, RichText, ScrollArea, Ui};
use turna_course_core::{
    action_title, audit_course_summary, is_completion_finding, CourseStore, HealthFinding,
    HealthSeverity, RepairStep,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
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
}

impl HealthViewState {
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
                    && s.units.iter().any(|u| u.lessons.iter().any(|l| !l.is_empty()))
            })
            .count()
    };
    let completion = if total_secs == 0 {
        1.0
    } else {
        done_secs as f32 / total_secs as f32
    };
    let est_ai_calls: usize = state.repair_steps.iter().map(|s| s.estimated_calls).sum();

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("课程体检工作单").strong().color(BRAND_TEAL));
        if ui.button("立即体检扫描").clicked() {
            state.refresh(store);
        }
        ui.add(
            ProgressBar::new(completion)
                .text(format!(
                    "章节完成度 {:.0}% ({done_secs}/{total_secs})",
                    completion * 100.0
                ))
                .desired_width(185.0),
        );
        if state.scanned {
            if !state.scanned_at.is_empty() {
                ui.weak(format!("扫描于 {}", state.scanned_at));
            }
            ui.weak(format!("预估 AI 调用：~{est_ai_calls} 次"));
            let errs = state
                .findings
                .iter()
                .filter(|f| f.severity == HealthSeverity::Error)
                .count();
            let warns = state
                .findings
                .iter()
                .filter(|f| f.severity == HealthSeverity::Warning)
                .count();
            let infos = state
                .findings
                .iter()
                .filter(|f| f.severity == HealthSeverity::Info)
                .count();
            ui.separator();
            ui.selectable_value(
                &mut state.group_filter,
                HealthFindingGroup::All,
                format!("全部分组 ({})", state.findings.len()),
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
            ui.separator();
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
                    RichText::new(format!("错误 ({errs})")).color(DANGER_RED),
                )
                .clicked()
            {
                state.severity_filter = Some(HealthSeverity::Error);
            }
            if ui
                .selectable_label(
                    state.severity_filter == Some(HealthSeverity::Warning),
                    RichText::new(format!("警告 ({warns})")).color(WARN_AMBER),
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
    ui.separator();

    if !state.scanned {
        ui.weak("只读扫描：零写盘、零 LLM。检测空课、词汇螺旋缺口、阅读空段、听力缺口、语法未覆盖、前置依赖环与词条冲突。");
        return action;
    }

    if state.findings.is_empty() {
        ui.colored_label(SUCCESS_GREEN, "✓ 课程体检全绿，未发现结构或资源隐患！");
        return action;
    }

    ui.columns(2, |cols| {
        // Left: findings list
        cols[0].label(RichText::new("发现项 (点击定位)").strong());
        ScrollArea::vertical()
            .max_height(320.0)
            .id_salt("health_findings_scroll")
            .show(&mut cols[0], |ui| {
                for f in &state.findings {
                    match state.group_filter {
                        HealthFindingGroup::Completion if !is_completion_finding(&f.kind) => {
                            continue;
                        }
                        HealthFindingGroup::Technical if is_completion_finding(&f.kind) => {
                            continue;
                        }
                        _ => {}
                    }
                    if let Some(sev) = state.severity_filter {
                        if f.severity != sev {
                            continue;
                        }
                    }
                    let color = match f.severity {
                        HealthSeverity::Error => DANGER_RED,
                        HealthSeverity::Warning => WARN_AMBER,
                        HealthSeverity::Info => ui.visuals().text_color(),
                    };
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                color,
                                RichText::new(format!("[{}·{}]", f.severity.label(), f.kind_label))
                                    .small()
                                    .strong(),
                            );
                            ui.strong(&f.title);
                        });
                        if !f.detail.is_empty() {
                            ui.label(RichText::new(&f.detail).small().weak());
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
                    ui.add_space(4.0);
                }
            });

        // Right: ordered repair worklist dispatching `step.action_id` through Experience OS
        cols[1].label(RichText::new("建议修复工作单 (结构 → 听力 → 质量 → 资源)").strong());
        ScrollArea::vertical()
            .max_height(320.0)
            .id_salt("health_repair_scroll")
            .show(&mut cols[1], |ui| {
                if state.repair_steps.is_empty() {
                    ui.weak("暂无需要自动排程的修复项。");
                } else {
                    for step in &state.repair_steps {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(BRAND_TEAL, RichText::new(&step.step_id).strong());
                                ui.strong(&step.title);
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(action_title(&step.action_id))
                                        .small()
                                        .color(BRAND_TEAL),
                                );
                                ui.weak(format!("({})", step.action_id));
                                if step.estimated_calls > 0 {
                                    ui.weak(format!("· ~{} AI", step.estimated_calls));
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
                        ui.add_space(4.0);
                    }
                }
            });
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
