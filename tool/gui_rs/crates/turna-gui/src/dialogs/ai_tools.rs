//! Single-node AI Edit Dialog, Validation AI Fix Dialog, Quality Campaign Dialog,
//! and AI Error Analyzer Dialog — all applying mutations through three-color Diff + Undo.
//!
//! Mirrors `dialogs/ai/node_edit_dialog.py`, `dialogs/ai_fix_dialog.py`,
//! `dialogs/quality_campaign_dialog.py`, and `dialogs/ai_error_analyzer.py`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use egui::{RichText, ScrollArea, TextEdit};
use tokio::runtime::Runtime;
use turna_ai::{
    ai_diagnose_error, ai_edit_lesson, ai_edit_section, ai_fix_section_problems,
    build_quality_campaign_items, AiClient, AiConfig, QualityCampaignItem,
};
use turna_course_core::{diff_sections, CourseStore, Lesson, Problem, Section};

use crate::dialogs::diff_view::{show_diff_view_dialog, DiffDialogOutcome, DiffViewState};
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::SelectedNode;

enum AiToolEvent {
    SectionReady {
        section_id: String,
        before: Section,
        after: Section,
        label: String,
    },
    LessonReady {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        after: Lesson,
    },
    DiagnosisReady(String),
    Error(String),
}

enum PendingApply {
    Section {
        section_id: String,
        after: Section,
    },
    Lesson {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        after: Lesson,
    },
}

pub struct AiToolsState {
    // Node AI Edit modal
    pub node_edit_open: bool,
    pub node_edit_target: SelectedNode,
    pub node_edit_prompt: String,

    // Quality Campaign modal
    pub campaign_open: bool,
    pub campaign_limit: usize,
    pub campaign_items: Vec<QualityCampaignItem>,

    // Error Analyzer modal
    pub error_analyzer_open: bool,
    pub error_raw_text: String,
    pub error_context: String,
    pub error_diagnosis: String,

    // Shared async worker & Diff confirmation
    pub running: bool,
    pub cancel_flag: Arc<AtomicBool>,
    pub status: Option<(bool, String)>,
    pub diff_state: DiffViewState,
    pending_apply: Option<PendingApply>,
    rx: Option<mpsc::Receiver<AiToolEvent>>,
}

impl Default for AiToolsState {
    fn default() -> Self {
        Self {
            node_edit_open: false,
            node_edit_target: SelectedNode::None,
            node_edit_prompt: String::new(),
            campaign_open: false,
            campaign_limit: 5,
            campaign_items: Vec::new(),
            error_analyzer_open: false,
            error_raw_text: String::new(),
            error_context: String::new(),
            error_diagnosis: String::new(),
            running: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            status: None,
            diff_state: DiffViewState::default(),
            pending_apply: None,
            rx: None,
        }
    }
}

impl AiToolsState {
    pub fn open_node_edit(&mut self, target: SelectedNode, preset_prompt: &str) {
        self.node_edit_target = target;
        self.node_edit_prompt = preset_prompt.to_string();
        self.status = None;
        self.node_edit_open = true;
    }

    pub fn open_quality_campaign(&mut self, store: &CourseStore) {
        self.campaign_items = build_quality_campaign_items(&store.bundle, self.campaign_limit);
        self.campaign_open = true;
    }

    pub fn open_error_analyzer(&mut self, raw_error: String, context: String) {
        self.error_raw_text = raw_error;
        self.error_context = context;
        self.error_diagnosis.clear();
        self.error_analyzer_open = true;
    }

    pub fn start_fix_problems(
        &mut self,
        store: &CourseStore,
        section_id: String,
        problems: Vec<Problem>,
        ai_client: &Arc<AiClient>,
        ai_cfg: &AiConfig,
        rt: &Runtime,
    ) {
        let Some(before) = store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == section_id)
            .cloned()
        else {
            self.status = Some((false, format!("未找到章节 {section_id}")));
            return;
        };
        if self.running {
            return;
        }
        self.running = true;
        self.cancel_flag = Arc::new(AtomicBool::new(false));
        self.status = Some((true, format!("正在使用 AI 修复 {} 的 {} 条校验问题...", before.name, problems.len())));
        let client = ai_client.clone();
        let cfg = ai_cfg.clone();
        let cancel = self.cancel_flag.clone();
        let lang = store.bundle.index.language.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        rt.spawn(async move {
            match ai_fix_section_problems(&client, &cfg, &before, &problems, &lang, Some(&cancel)).await {
                Ok(after) => {
                    let _ = tx.send(AiToolEvent::SectionReady {
                        section_id,
                        before,
                        after,
                        label: "AI 校验错误修复对比".to_string(),
                    });
                }
                Err(e) => {
                    let _ = tx.send(AiToolEvent::Error(e.to_string()));
                }
            }
        });
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.rx {
            if let Ok(ev) = rx.try_recv() {
                self.running = false;
                self.rx = None;
                match ev {
                    AiToolEvent::SectionReady {
                        section_id,
                        before,
                        after,
                        label,
                    } => {
                        let report = diff_sections(&before, &after);
                        self.diff_state.open_report(
                            label,
                            format!("目标章节：{} ({})", after.name, section_id),
                            report,
                            true,
                        );
                        self.pending_apply = Some(PendingApply::Section { section_id, after });
                        self.status = Some((true, "AI 已生成修改方案，请在 Diff 弹窗中确认应用".to_string()));
                    }
                    AiToolEvent::LessonReady {
                        section_id,
                        unit_id,
                        lesson_id,
                        after,
                    } => {
                        let mut dummy_before = Section {
                            id: section_id.clone(),
                            name: section_id.clone(),
                            description: String::new(),
                            level: None,
                            prerequisite_section_ids: None,
                            units: Vec::new(),
                            extra: Default::default(),
                        };
                        let mut dummy_after = dummy_before.clone();
                        dummy_before.units.push(turna_course_core::Unit {
                            id: unit_id.clone(),
                            name: unit_id.clone(),
                            description: String::new(),
                            lessons: Vec::new(),
                            extra: Default::default(),
                        });
                        dummy_after.units.push(turna_course_core::Unit {
                            id: unit_id.clone(),
                            name: unit_id.clone(),
                            description: String::new(),
                            lessons: vec![after.clone()],
                            extra: Default::default(),
                        });
                        let report = diff_sections(&dummy_before, &dummy_after);
                        self.diff_state.open_report(
                            "单课 AI 编辑确认",
                            format!("目标课时：{} ({})", after.name, lesson_id),
                            report,
                            true,
                        );
                        self.pending_apply = Some(PendingApply::Lesson {
                            section_id,
                            unit_id,
                            lesson_id,
                            after,
                        });
                        self.status = Some((true, "单课 AI 编辑已就绪，请确认应用".to_string()));
                    }
                    AiToolEvent::DiagnosisReady(txt) => {
                        self.error_diagnosis = txt;
                        self.status = Some((true, "AI 诊断完成".to_string()));
                    }
                    AiToolEvent::Error(e) => {
                        self.status = Some((false, format!("AI 调用失败: {e}")));
                    }
                }
            }
        }
    }
}

pub enum AiToolsExternalAction {
    None,
    JumpToNode(SelectedNode),
    Applied(String),
}

pub fn show_ai_tools_dialogs(
    ctx: &egui::Context,
    state: &mut AiToolsState,
    store: &mut CourseStore,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) -> AiToolsExternalAction {
    state.poll();
    if state.running {
        ctx.request_repaint();
    }

    let mut ext = AiToolsExternalAction::None;

    // 1. Structural Diff confirmation modal (shared by Node AI Edit & AI Fix)
    match show_diff_view_dialog(ctx, &mut state.diff_state) {
        DiffDialogOutcome::Applied => {
            if let Some(pending) = state.pending_apply.take() {
                match pending {
                    PendingApply::Section { section_id, after } => {
                        if store.bundle.sections.iter().any(|s| s.id == section_id) {
                            store.push_undo();
                            if let Some(sec) =
                                store.bundle.sections.iter_mut().find(|s| s.id == section_id)
                            {
                                *sec = after;
                            }
                            ext = AiToolsExternalAction::Applied(format!(
                                "已应用 AI 修改至章节 {section_id}（支持 Ctrl+Z 撤销）"
                            ));
                        }
                    }
                    PendingApply::Lesson {
                        section_id,
                        unit_id,
                        lesson_id,
                        after,
                    } => {
                        let exists = store
                            .bundle
                            .sections
                            .iter()
                            .find(|s| s.id == section_id)
                            .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
                            .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
                            .is_some();
                        if exists {
                            store.push_undo();
                            if let Some(l) = store
                                .bundle
                                .sections
                                .iter_mut()
                                .find(|s| s.id == section_id)
                                .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
                                .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
                            {
                                *l = after;
                            }
                            ext = AiToolsExternalAction::Applied(format!(
                                "已应用 AI 修改至课时 {lesson_id}（支持 Ctrl+Z 撤销）"
                            ));
                        }
                    }
                }
            }
        }
        DiffDialogOutcome::Cancelled => {
            state.pending_apply = None;
        }
        DiffDialogOutcome::None => {}
    }

    // 2. Single-node AI Edit Dialog
    if state.node_edit_open {
        let mut open = state.node_edit_open;
        egui::Window::new("✨ 单节点 AI 局部编辑")
            .open(&mut open)
            .default_size([560.0, 340.0])
            .resizable(true)
            .show(ctx, |ui| {
                let target_desc = match &state.node_edit_target {
                    SelectedNode::Section(sid) => format!("Section: {sid}"),
                    SelectedNode::Unit { section_id, unit_id } => format!("Unit: {section_id} / {unit_id}"),
                    SelectedNode::Lesson { section_id, unit_id, lesson_id } => {
                        format!("Lesson: {section_id} / {unit_id} / {lesson_id}")
                    }
                    SelectedNode::None => "未选中节点".to_string(),
                };
                ui.colored_label(BRAND_TEAL, RichText::new(format!("编辑目标：{target_desc}")).strong());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.weak("快捷指令:");
                    for (lbl, txt) in [
                        ("补全空课", "为当前节点中所有空课时补充 4 道多样化互动练习题"),
                        ("平衡题型", "调整题型配比，增加填空、语序排列和翻译题"),
                        ("优化干扰项", "优化所有选择题干扰项，避免歧义与重复"),
                        ("补全听力原文", "补全听力阶段的完整土耳其语原文与配套听力题"),
                    ] {
                        if ui.small_button(lbl).clicked() {
                            state.node_edit_prompt = txt.to_string();
                        }
                    }
                });
                ui.add(
                    TextEdit::multiline(&mut state.node_edit_prompt)
                        .hint_text("输入自然语言修改要求（严格保留原 ID，修改后经三色 Diff 确认）...")
                        .desired_rows(5)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !state.running && !state.node_edit_prompt.trim().is_empty(),
                            egui::Button::new("🚀 生成修改方案并预览 Diff"),
                        )
                        .clicked()
                    {
                        let instr = state.node_edit_prompt.trim().to_string();
                        let lang = store.bundle.index.language.clone();
                        match state.node_edit_target.clone() {
                            SelectedNode::Lesson {
                                section_id,
                                unit_id,
                                lesson_id,
                            } => {
                                if let Some(lesson) = store
                                    .bundle
                                    .sections
                                    .iter()
                                    .find(|s| s.id == section_id)
                                    .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
                                    .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
                                    .cloned()
                                {
                                    state.running = true;
                                    state.cancel_flag = Arc::new(AtomicBool::new(false));
                                    let cancel = state.cancel_flag.clone();
                                    let client = ai_client.clone();
                                    let cfg = ai_cfg.clone();
                                    let (tx, rx) = mpsc::channel();
                                    state.rx = Some(rx);
                                    rt.spawn(async move {
                                        match ai_edit_lesson(&client, &cfg, &lesson, &instr, &lang, Some(&cancel)).await {
                                            Ok(after) => {
                                                let _ = tx.send(AiToolEvent::LessonReady {
                                                    section_id,
                                                    unit_id,
                                                    lesson_id,
                                                    after,
                                                });
                                            }
                                            Err(e) => {
                                                let _ = tx.send(AiToolEvent::Error(e.to_string()));
                                            }
                                        }
                                    });
                                }
                            }
                            SelectedNode::Section(section_id)
                            | SelectedNode::Unit { section_id, .. } => {
                                if let Some(before) = store
                                    .bundle
                                    .sections
                                    .iter()
                                    .find(|s| s.id == section_id)
                                    .cloned()
                                {
                                    state.running = true;
                                    state.cancel_flag = Arc::new(AtomicBool::new(false));
                                    let cancel = state.cancel_flag.clone();
                                    let client = ai_client.clone();
                                    let cfg = ai_cfg.clone();
                                    let (tx, rx) = mpsc::channel();
                                    state.rx = Some(rx);
                                    rt.spawn(async move {
                                        match ai_edit_section(&client, &cfg, &before, &instr, &lang, Some(&cancel)).await {
                                            Ok(after) => {
                                                let _ = tx.send(AiToolEvent::SectionReady {
                                                    section_id,
                                                    before,
                                                    after,
                                                    label: "章节 AI 局部编辑对比".to_string(),
                                                });
                                            }
                                            Err(e) => {
                                                let _ = tx.send(AiToolEvent::Error(e.to_string()));
                                            }
                                        }
                                    });
                                }
                            }
                            SelectedNode::None => {
                                state.status = Some((false, "请先在课程树中选择一个节点".to_string()));
                            }
                        }
                    }
                    if state.running && ui.button("⏹ 取消").clicked() {
                        state.cancel_flag.store(true, Ordering::Relaxed);
                    }
                });
                if let Some((ok, msg)) = &state.status {
                    ui.colored_label(if *ok { SUCCESS_GREEN } else { DANGER_RED }, msg);
                }
            });
        state.node_edit_open = open;
    }

    // 3. Quality Campaign Dialog (worst-N sections)
    if state.campaign_open {
        let mut open = state.campaign_open;
        let mut trigger_ai_sec: Option<(String, String)> = None;
        egui::Window::new("🎯 质量专项战役 (最差 N 章节治理队列)")
            .open(&mut open)
            .default_size([660.0, 440.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("显示最差前 N 章:");
                    ui.add(egui::DragValue::new(&mut state.campaign_limit).range(1..=20));
                    if ui.button("🔄 重新评估排序").clicked() {
                        state.campaign_items =
                            build_quality_campaign_items(&store.bundle, state.campaign_limit);
                    }
                });
                ui.separator();
                ScrollArea::vertical()
                    .id_salt("quality_campaign_scroll")
                    .show(ui, |ui| {
                        for item in &state.campaign_items {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let pct = (item.score * 100.0).round() as i32;
                                    let col = if pct < 60 {
                                        DANGER_RED
                                    } else if pct < 80 {
                                        WARN_AMBER
                                    } else {
                                        SUCCESS_GREEN
                                    };
                                    ui.colored_label(col, RichText::new(format!("{pct}%")).strong());
                                    ui.strong(&item.section_name);
                                    ui.monospace(&item.section_id);
                                    ui.weak(format!("({} 课，空 {})", item.lesson_count, item.empty_lessons));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("✨ AI 定向精修").clicked() {
                                            let hint = if item.top_issues.is_empty() {
                                                "提升整体题型多样性与教学质量".to_string()
                                            } else {
                                                format!("重点修复以下质量短板：{}", item.top_issues.join("；"))
                                            };
                                            trigger_ai_sec = Some((item.section_id.clone(), hint));
                                        }
                                        if ui.small_button("定位").clicked() {
                                            ext = AiToolsExternalAction::JumpToNode(
                                                SelectedNode::Section(item.section_id.clone()),
                                            );
                                        }
                                    });
                                });
                                if !item.top_issues.is_empty() {
                                    ui.weak(item.top_issues.join(" · "));
                                }
                            });
                            ui.add_space(4.0);
                        }
                    });
            });
        state.campaign_open = open;
        if let Some((sid, hint)) = trigger_ai_sec {
            state.open_node_edit(SelectedNode::Section(sid), &hint);
        }
    }

    // 4. AI Error Analyzer Dialog
    if state.error_analyzer_open {
        let mut open = state.error_analyzer_open;
        egui::Window::new("🩺 AI 错误诊断分析器（自动路径脱敏）")
            .open(&mut open)
            .default_size([560.0, 380.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.label("原始报错信息:");
                ui.add(
                    TextEdit::multiline(&mut state.error_raw_text)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!state.running && !state.error_raw_text.trim().is_empty(), egui::Button::new("✨ 开始 AI 诊断"))
                        .clicked()
                    {
                        state.running = true;
                        state.cancel_flag = Arc::new(AtomicBool::new(false));
                        let cancel = state.cancel_flag.clone();
                        let client = ai_client.clone();
                        let cfg = ai_cfg.clone();
                        let raw = state.error_raw_text.clone();
                        let ctx_note = state.error_context.clone();
                        let (tx, rx) = mpsc::channel();
                        state.rx = Some(rx);
                        rt.spawn(async move {
                            match ai_diagnose_error(&client, &cfg, &raw, &ctx_note, Some(&cancel)).await {
                                Ok(txt) => {
                                    let _ = tx.send(AiToolEvent::DiagnosisReady(txt));
                                }
                                Err(e) => {
                                    let _ = tx.send(AiToolEvent::Error(e.to_string()));
                                }
                            }
                        });
                    }
                    if state.running {
                        ui.spinner();
                    }
                });
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| {
                    if state.error_diagnosis.is_empty() {
                        ui.weak("点击上方「开始 AI 诊断」，将自动脱敏本地路径并输出修复建议。");
                    } else {
                        ui.label(&state.error_diagnosis);
                    }
                });
            });
        state.error_analyzer_open = open;
    }

    ext
}
