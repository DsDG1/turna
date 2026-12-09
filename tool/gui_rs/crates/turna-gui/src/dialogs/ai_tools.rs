//! Single-node AI Edit Dialog (Section / true Unit-scoped / Lesson / single Item rewrite),
//! Validation AI Fix Dialog (single & grouped batch), Quality Campaign Dialog (with empty-lesson
//! targets & <0.70 filter), and streamed AI Error Analyzer Dialog (with last 80 redacted op-logs).
//!
//! Mirrors `dialogs/ai/node_edit_dialog.py`, `dialogs/ai_fix_dialog.py`,
//! `dialogs/quality_campaign_dialog.py`, and `dialogs/ai_error_analyzer.py`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use egui::{RichText, ScrollArea, TextEdit};
use serde_json::Value;
use tokio::runtime::Runtime;
use turna_ai::{
    ai_diagnose_error_stream, ai_edit_lesson, ai_edit_section, ai_edit_unit,
    ai_fix_section_problems, ai_rewrite_item, build_quality_campaign_items_filtered,
    group_problems_for_fix, AiClient, AiConfig, QualityCampaignItem,
};
use turna_course_core::{
    diff_sections, iter_lesson_interactions, CourseStore, Lesson, Problem, Section, Unit,
};

use crate::dialogs::diff_view::{show_diff_view_dialog, DiffDialogOutcome, DiffViewState};
use crate::settings::OperationLog;
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::SelectedNode;

enum AiToolEvent {
    SectionReady {
        section_id: String,
        before: Section,
        after: Section,
        label: String,
    },
    UnitReady {
        section_id: String,
        unit_id: String,
        before: Unit,
        after: Unit,
    },
    LessonReady {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        before: Lesson,
        after: Lesson,
    },
    ItemReady {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        item_index: usize,
        before_lesson: Lesson,
        after_lesson: Lesson,
    },
    DiagnosisChunk(String),
    DiagnosisDone,
    Error(String),
}

enum PendingApply {
    Section {
        section_id: String,
        after: Section,
    },
    Unit {
        section_id: String,
        unit_id: String,
        after: Unit,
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
    pub campaign_only_low: bool,
    pub campaign_items: Vec<QualityCampaignItem>,

    // Error Analyzer modal
    pub error_analyzer_open: bool,
    pub error_raw_text: String,
    pub error_context: String,
    pub error_diagnosis: String,
    pub include_op_logs: bool,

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
            campaign_only_low: true,
            campaign_items: Vec::new(),
            error_analyzer_open: false,
            error_raw_text: String::new(),
            error_context: String::new(),
            error_diagnosis: String::new(),
            include_op_logs: true,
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
        let th = self.campaign_only_low.then_some(0.70);
        self.campaign_items =
            build_quality_campaign_items_filtered(&store.bundle, self.campaign_limit, th);
        self.campaign_open = true;
    }

    pub fn open_error_analyzer(&mut self, raw_error: String, context: String) {
        self.error_raw_text = raw_error;
        self.error_context = context;
        self.error_diagnosis.clear();
        self.error_analyzer_open = true;
    }

    /// Directly invoke `ai_rewrite_item` on a single interaction item (used by Teacher Item AI Chip)
    /// and preview the resulting Lesson in the three-color Diff modal before applying.
    #[allow(clippy::too_many_arguments)]
    pub fn start_item_rewrite(
        &mut self,
        store: &CourseStore,
        section_id: String,
        unit_id: String,
        lesson_id: String,
        item_index: usize,
        instruction: String,
        ai_client: &Arc<AiClient>,
        ai_cfg: &AiConfig,
        rt: &Runtime,
    ) {
        if self.running {
            return;
        }
        let Some(lesson) = store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == section_id)
            .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
            .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
            .cloned()
        else {
            self.status = Some((false, format!("未找到课时 {lesson_id}")));
            return;
        };
        let items = iter_lesson_interactions(&lesson);
        let Some(target_item) = items.get(item_index).cloned().cloned() else {
            self.status = Some((false, format!("未找到第 {} 题", item_index + 1)));
            return;
        };
        self.running = true;
        self.cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel_flag.clone();
        let client = ai_client.clone();
        let cfg = ai_cfg.clone();
        let lang = store.bundle.index.language.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.status = Some((true, format!("正在用 AI 改写第 {} 题...", item_index + 1)));

        rt.spawn(async move {
            match ai_rewrite_item(&client, &cfg, &target_item, &instruction, &lang, Some(&cancel))
                .await
            {
                Ok(rewritten) => {
                    let mut after_lesson = lesson.clone();
                    if replace_lesson_item_at(&mut after_lesson, item_index, rewritten) {
                        let _ = tx.send(AiToolEvent::ItemReady {
                            section_id,
                            unit_id,
                            lesson_id,
                            item_index,
                            before_lesson: lesson,
                            after_lesson,
                        });
                    } else {
                        let _ = tx.send(AiToolEvent::Error("回写单题位置失败".to_string()));
                    }
                }
                Err(e) => {
                    let _ = tx.send(AiToolEvent::Error(e.to_string()));
                }
            }
        });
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
        let grouped = group_problems_for_fix(&store.bundle, &problems);
        let scoped_probs = grouped
            .get(&section_id)
            .cloned()
            .filter(|v| !v.is_empty())
            .unwrap_or(problems);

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
        self.status = Some((
            true,
            format!(
                "正在使用 AI 修复 {} 的 {} 条校验问题...",
                before.name,
                scoped_probs.len()
            ),
        ));
        let client = ai_client.clone();
        let cfg = ai_cfg.clone();
        let cancel = self.cancel_flag.clone();
        let lang = store.bundle.index.language.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        rt.spawn(async move {
            match ai_fix_section_problems(
                &client,
                &cfg,
                &before,
                &scoped_probs,
                &lang,
                Some(&cancel),
            )
            .await
            {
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
        let mut clear_rx = false;
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    AiToolEvent::SectionReady {
                        section_id,
                        before,
                        after,
                        label,
                    } => {
                        self.running = false;
                        clear_rx = true;
                        let report = diff_sections(&before, &after);
                        self.diff_state.open_report(
                            label,
                            format!("目标章节：{} ({})", after.name, section_id),
                            report,
                            true,
                        );
                        self.pending_apply = Some(PendingApply::Section { section_id, after });
                        self.status =
                            Some((true, "AI 已生成修改方案，请在 Diff 弹窗中确认应用".to_string()));
                    }
                    AiToolEvent::UnitReady {
                        section_id,
                        unit_id,
                        before,
                        after,
                    } => {
                        self.running = false;
                        clear_rx = true;
                        let wrap = |u: Unit| Section {
                            id: section_id.clone(),
                            name: section_id.clone(),
                            description: String::new(),
                            level: None,
                            prerequisite_section_ids: None,
                            units: vec![u],
                            extra: Default::default(),
                        };
                        let report = diff_sections(&wrap(before), &wrap(after.clone()));
                        self.diff_state.open_report(
                            "单元 AI 局部编辑确认",
                            format!("目标单元：{} ({section_id}/{unit_id})", after.name),
                            report,
                            true,
                        );
                        self.pending_apply = Some(PendingApply::Unit {
                            section_id,
                            unit_id,
                            after,
                        });
                        self.status = Some((true, "单元 AI 编辑已就绪，请确认应用".to_string()));
                    }
                    AiToolEvent::LessonReady {
                        section_id,
                        unit_id,
                        lesson_id,
                        before,
                        after,
                    } => {
                        self.running = false;
                        clear_rx = true;
                        let report = diff_lesson_pair(&section_id, &unit_id, before, after.clone());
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
                    AiToolEvent::ItemReady {
                        section_id,
                        unit_id,
                        lesson_id,
                        item_index,
                        before_lesson,
                        after_lesson,
                    } => {
                        self.running = false;
                        clear_rx = true;
                        let report = diff_lesson_pair(
                            &section_id,
                            &unit_id,
                            before_lesson,
                            after_lesson.clone(),
                        );
                        self.diff_state.open_report(
                            format!("单题 AI 改写确认（第 {} 题）", item_index + 1),
                            format!("目标课时：{} ({lesson_id})", after_lesson.name),
                            report,
                            true,
                        );
                        self.pending_apply = Some(PendingApply::Lesson {
                            section_id,
                            unit_id,
                            lesson_id,
                            after: after_lesson,
                        });
                        self.status = Some((true, "单题 AI 改写已就绪，请确认应用".to_string()));
                    }
                    AiToolEvent::DiagnosisChunk(delta) => {
                        self.error_diagnosis.push_str(&delta);
                    }
                    AiToolEvent::DiagnosisDone => {
                        self.running = false;
                        clear_rx = true;
                        self.status = Some((true, "AI 诊断完成".to_string()));
                    }
                    AiToolEvent::Error(e) => {
                        self.running = false;
                        clear_rx = true;
                        self.status = Some((false, format!("AI 调用失败: {e}")));
                    }
                }
            }
        }
        if clear_rx {
            self.rx = None;
        }
    }
}

fn diff_lesson_pair(
    section_id: &str,
    unit_id: &str,
    before: Lesson,
    after: Lesson,
) -> turna_course_core::StructuralDiffReport {
    let wrap = |l: Lesson| Section {
        id: section_id.to_string(),
        name: section_id.to_string(),
        description: String::new(),
        level: None,
        prerequisite_section_ids: None,
        units: vec![Unit {
            id: unit_id.to_string(),
            name: unit_id.to_string(),
            description: String::new(),
            prerequisite_unit_ids: None,
            lessons: vec![l],
            extra: Default::default(),
        }],
        extra: Default::default(),
    };
    diff_sections(&wrap(before), &wrap(after))
}

/// Replace the Nth interaction item across a lesson's containers (`stages`, `subLessons`, `listeningPhases`, `questions`).
fn replace_lesson_item_at(lesson: &mut Lesson, target_idx: usize, new_item: Value) -> bool {
    let mut cursor = 0usize;
    if let Some(stages) = lesson.content.get_mut("stages").and_then(Value::as_array_mut) {
        for st in stages {
            if let Some(items) = st.get_mut("items").and_then(Value::as_array_mut) {
                for it in items.iter_mut() {
                    if cursor == target_idx {
                        *it = new_item;
                        return true;
                    }
                    cursor += 1;
                }
            }
        }
    }
    if let Some(subs) = lesson
        .content
        .get_mut("subLessons")
        .and_then(Value::as_array_mut)
    {
        for sub in subs {
            if let Some(stages) = sub.get_mut("stages").and_then(Value::as_array_mut) {
                for st in stages {
                    if let Some(items) = st.get_mut("items").and_then(Value::as_array_mut) {
                        for it in items.iter_mut() {
                            if cursor == target_idx {
                                *it = new_item;
                                return true;
                            }
                            cursor += 1;
                        }
                    }
                }
            }
        }
    }
    if let Some(phases) = lesson
        .content
        .get_mut("listeningPhases")
        .and_then(Value::as_array_mut)
    {
        for ph in phases {
            if let Some(items) = ph.get_mut("items").and_then(Value::as_array_mut) {
                for it in items.iter_mut() {
                    if cursor == target_idx {
                        *it = new_item;
                        return true;
                    }
                    cursor += 1;
                }
            }
        }
    }
    if let Some(qs) = lesson
        .content
        .get_mut("questions")
        .and_then(Value::as_array_mut)
    {
        for it in qs.iter_mut() {
            if cursor == target_idx {
                *it = new_item;
                return true;
            }
            cursor += 1;
        }
    }
    false
}

pub enum AiToolsExternalAction {
    None,
    JumpToNode(SelectedNode),
    Applied(String),
}

#[allow(clippy::too_many_arguments)]
pub fn show_ai_tools_dialogs(
    ctx: &egui::Context,
    state: &mut AiToolsState,
    store: &mut CourseStore,
    op_log: &OperationLog,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) -> AiToolsExternalAction {
    state.poll();
    if state.running {
        ctx.request_repaint();
    }

    let mut ext = AiToolsExternalAction::None;

    // 1. Structural Diff confirmation modal (shared by Node AI Edit, Item Rewrite & AI Fix)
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
                    PendingApply::Unit {
                        section_id,
                        unit_id,
                        after,
                    } => {
                        let exists = store
                            .bundle
                            .sections
                            .iter()
                            .find(|s| s.id == section_id)
                            .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
                            .is_some();
                        if exists {
                            store.push_undo();
                            if let Some(u) = store
                                .bundle
                                .sections
                                .iter_mut()
                                .find(|s| s.id == section_id)
                                .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
                            {
                                *u = after;
                            }
                            ext = AiToolsExternalAction::Applied(format!(
                                "已应用 AI 修改至单元 {unit_id}（支持 Ctrl+Z 撤销）"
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

    // 2. Single-node AI Edit Dialog (Section / Unit / Lesson)
    if state.node_edit_open {
        let mut open = state.node_edit_open;
        egui::Window::new("✨ 单节点 AI 局部编辑")
            .open(&mut open)
            .default_size([560.0, 340.0])
            .resizable(true)
            .show(ctx, |ui| {
                let target_desc = match &state.node_edit_target {
                    SelectedNode::Section(sid) => format!("Section: {sid}"),
                    SelectedNode::Unit {
                        section_id,
                        unit_id,
                    } => format!("Unit: {section_id} / {unit_id}（仅修改本单元）"),
                    SelectedNode::Lesson {
                        section_id,
                        unit_id,
                        lesson_id,
                    } => {
                        format!("Lesson: {section_id} / {unit_id} / {lesson_id}")
                    }
                    SelectedNode::None => "未选中节点".to_string(),
                };
                ui.colored_label(
                    BRAND_TEAL,
                    RichText::new(format!("编辑目标：{target_desc}")).strong(),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.weak("快捷指令:");
                    for (lbl, txt) in [
                        ("补全空课", "为当前节点中所有空课时补充 4 道多样化互动练习题"),
                        ("平衡题型", "调整题型配比，增加填空、语序排列和翻译题"),
                        ("优化干扰项", "优化所有选择题干扰项，避免歧义与重复"),
                        ("补全听力原文", "补全听力阶段的完整目标语原文与配套听力题"),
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
                                        match ai_edit_lesson(
                                            &client,
                                            &cfg,
                                            &lesson,
                                            &instr,
                                            &lang,
                                            Some(&cancel),
                                        )
                                        .await
                                        {
                                            Ok(after) => {
                                                let _ = tx.send(AiToolEvent::LessonReady {
                                                    section_id,
                                                    unit_id,
                                                    lesson_id,
                                                    before: lesson,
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
                            SelectedNode::Unit {
                                section_id,
                                unit_id,
                            } => {
                                if let Some(unit) = store
                                    .bundle
                                    .sections
                                    .iter()
                                    .find(|s| s.id == section_id)
                                    .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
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
                                        match ai_edit_unit(
                                            &client,
                                            &cfg,
                                            &unit,
                                            &instr,
                                            &lang,
                                            Some(&cancel),
                                        )
                                        .await
                                        {
                                            Ok(after) => {
                                                let _ = tx.send(AiToolEvent::UnitReady {
                                                    section_id,
                                                    unit_id,
                                                    before: unit,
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
                            SelectedNode::Section(section_id) => {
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
                                        match ai_edit_section(
                                            &client,
                                            &cfg,
                                            &before,
                                            &instr,
                                            &lang,
                                            Some(&cancel),
                                        )
                                        .await
                                        {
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
                                state.status =
                                    Some((false, "请先在课程树中选择一个节点".to_string()));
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

    // 3. Quality Campaign Dialog (worst-N sections + empty-lesson targets + <0.70 filter)
    if state.campaign_open {
        let mut open = state.campaign_open;
        let mut trigger_ai_target: Option<(SelectedNode, String)> = None;
        egui::Window::new("🎯 质量专项战役 (最差 N 章节治理队列)")
            .open(&mut open)
            .default_size([700.0, 460.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("显示最差前 N 章:");
                    ui.add(egui::DragValue::new(&mut state.campaign_limit).range(1..=20));
                    let changed = ui
                        .checkbox(&mut state.campaign_only_low, "仅显示 < 70% 或含空课章节")
                        .changed();
                    if changed || ui.button("🔄 重新评估排序").clicked() {
                        let th = state.campaign_only_low.then_some(0.70);
                        state.campaign_items = build_quality_campaign_items_filtered(
                            &store.bundle,
                            state.campaign_limit,
                            th,
                        );
                    }
                });
                ui.separator();
                ScrollArea::vertical()
                    .id_salt("quality_campaign_scroll")
                    .show(ui, |ui| {
                        if state.campaign_items.is_empty() {
                            ui.colored_label(
                                SUCCESS_GREEN,
                                "✅ 所有章节均达到 ≥70% 且无空课时！",
                            );
                        }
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
                                    ui.colored_label(
                                        col,
                                        RichText::new(format!("{pct}%")).strong(),
                                    );
                                    ui.strong(&item.section_name);
                                    ui.monospace(&item.section_id);
                                    ui.weak(format!(
                                        "({} 课，空 {})",
                                        item.lesson_count, item.empty_lessons
                                    ));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("✨ AI 定向精修").clicked() {
                                                let hint = if item.top_issues.is_empty() {
                                                    "提升整体题型多样性与教学质量".to_string()
                                                } else {
                                                    format!(
                                                        "重点修复以下质量短板：{}",
                                                        item.top_issues.join("；")
                                                    )
                                                };
                                                trigger_ai_target = Some((
                                                    SelectedNode::Section(item.section_id.clone()),
                                                    hint,
                                                ));
                                            }
                                            if ui.small_button("定位").clicked() {
                                                ext = AiToolsExternalAction::JumpToNode(
                                                    SelectedNode::Section(item.section_id.clone()),
                                                );
                                            }
                                        },
                                    );
                                });
                                if !item.empty_lesson_ids.is_empty() {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.colored_label(WARN_AMBER, "空课目标:");
                                        for lid in item.empty_lesson_ids.iter().take(6) {
                                            if ui.small_button(format!("补全 {lid}")).clicked() {
                                                if let Some((uid, _)) = store
                                                    .bundle
                                                    .sections
                                                    .iter()
                                                    .find(|s| s.id == item.section_id)
                                                    .and_then(|s| {
                                                        s.units.iter().find_map(|u| {
                                                            u.lessons
                                                                .iter()
                                                                .find(|l| &l.id == lid)
                                                                .map(|_| (u.id.clone(), lid.clone()))
                                                        })
                                                    })
                                                {
                                                    trigger_ai_target = Some((
                                                        SelectedNode::Lesson {
                                                            section_id: item.section_id.clone(),
                                                            unit_id: uid,
                                                            lesson_id: lid.clone(),
                                                        },
                                                        "为该空课时补全 4-5 道多样化互动练习题"
                                                            .to_string(),
                                                    ));
                                                }
                                            }
                                        }
                                    });
                                }
                                if !item.top_issues.is_empty() {
                                    ui.weak(item.top_issues.join(" · "));
                                }
                            });
                            ui.add_space(4.0);
                        }
                    });
            });
        state.campaign_open = open;
        if let Some((target, hint)) = trigger_ai_target {
            state.open_node_edit(target, &hint);
        }
    }

    // 4. Streamed AI Error Analyzer Dialog (with last 80 redacted op-log lines)
    if state.error_analyzer_open {
        let mut open = state.error_analyzer_open;
        egui::Window::new("🩺 AI 错误诊断分析器（自动脱敏 + 附带操作日志）")
            .open(&mut open)
            .default_size([580.0, 420.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.label("原始报错信息:");
                ui.add(
                    TextEdit::multiline(&mut state.error_raw_text)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal(|ui| {
                    ui.checkbox(&mut state.include_op_logs, "附带最近 80 条脱敏操作日志");
                    if ui
                        .add_enabled(
                            !state.running && !state.error_raw_text.trim().is_empty(),
                            egui::Button::new("✨ 开始流式 AI 诊断"),
                        )
                        .clicked()
                    {
                        state.error_diagnosis.clear();
                        state.running = true;
                        state.cancel_flag = Arc::new(AtomicBool::new(false));
                        let cancel = state.cancel_flag.clone();
                        let client = ai_client.clone();
                        let cfg = ai_cfg.clone();
                        let raw = state.error_raw_text.clone();
                        let ctx_note = state.error_context.clone();
                        let recent_logs: Vec<String> = if state.include_op_logs {
                            op_log
                                .iter()
                                .take(80)
                                .map(|e| format!("{} [{}] {}", e.timestamp, e.action, e.detail))
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let (tx, rx) = mpsc::channel();
                        state.rx = Some(rx);
                        let ctx_c = ctx.clone();
                        rt.spawn(async move {
                            let tx_delta = tx.clone();
                            let ctx_delta = ctx_c.clone();
                            let res = ai_diagnose_error_stream(
                                &client,
                                &cfg,
                                &raw,
                                &ctx_note,
                                &recent_logs,
                                Some(&cancel),
                                |chunk| {
                                    let _ = tx_delta
                                        .send(AiToolEvent::DiagnosisChunk(chunk.to_string()));
                                    ctx_delta.request_repaint();
                                },
                            )
                            .await;
                            match res {
                                Ok(_) => {
                                    let _ = tx.send(AiToolEvent::DiagnosisDone);
                                }
                                Err(e) => {
                                    let _ = tx.send(AiToolEvent::Error(e.to_string()));
                                }
                            }
                            ctx_c.request_repaint();
                        });
                    }
                    if state.running {
                        ui.spinner();
                        if ui.small_button("⏹ 停止").clicked() {
                            state.cancel_flag.store(true, Ordering::Relaxed);
                        }
                    }
                });
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| {
                    if state.error_diagnosis.is_empty() {
                        ui.weak("点击上方「开始流式 AI 诊断」，将自动脱敏本地路径与密钥并实时流式输出修复建议。");
                    } else {
                        ui.label(&state.error_diagnosis);
                    }
                });
            });
        state.error_analyzer_open = open;
    }

    ext
}
