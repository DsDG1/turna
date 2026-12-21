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
    ai_fix_node_problems_with_hint, ai_rewrite_item, build_quality_campaign_items_filtered,
    format_scope_resolution, group_problems_by_node, resolve_edit_scope_in_section,
    validate_section_with_native, AiClient, AiConfig, NodeProblemGroup, QualityCampaignItem,
};
use turna_course_core::{
    diff_sections, iter_lesson_interactions, merge_section_resources_into_bundle,
    project_section_shells, CourseStore, Lesson, Problem, Section, Unit,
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
        validation_notes: Vec<String>,
        feedback_ids: Vec<String>,
        expected_section_hash: Option<String>,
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
    BatchGroupProgress(String),
    BatchSectionsReady {
        updated_sections: Vec<(String, Section)>,
        summary: String,
        validation_notes: Vec<String>,
    },
    DiagnosisChunk(String),
    DiagnosisDone,
    Error {
        message: String,
        context: String,
    },
}

enum PendingApply {
    Section {
        section_id: String,
        after: Section,
        feedback_ids: Vec<String>,
        expected_section_hash: Option<String>,
    },
    BatchSections {
        updated_sections: Vec<(String, Section)>,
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

type ScopeSummaryCache = (String, u64, String, Option<(String, bool)>);

pub struct AiToolsState {
    // Node AI Edit modal
    pub node_edit_open: bool,
    pub node_edit_target: SelectedNode,
    pub node_edit_prompt: String,
    pub pending_feedback_ids: Vec<String>,
    pub pending_expected_hash: Option<String>,

    // Batch Validation AI Fix modal (multi-section & node-granular)
    pub batch_fix_open: bool,
    pub batch_fix_groups: Vec<NodeProblemGroup>,
    pub batch_fix_selected: Vec<bool>,
    pub batch_fix_hint: String,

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
    pub last_error_context: Option<(String, String)>,
    pub diff_state: DiffViewState,
    /// Cached scope-resolution summary keyed by `(section_id, store_rev, node_edit_prompt)`.
    cached_scope_summary: Option<ScopeSummaryCache>,
    pending_apply: Option<PendingApply>,
    rx: Option<mpsc::Receiver<AiToolEvent>>,
}

impl Default for AiToolsState {
    fn default() -> Self {
        Self {
            node_edit_open: false,
            node_edit_target: SelectedNode::None,
            node_edit_prompt: String::new(),
            pending_feedback_ids: Vec::new(),
            pending_expected_hash: None,
            batch_fix_open: false,
            batch_fix_groups: Vec::new(),
            batch_fix_selected: Vec::new(),
            batch_fix_hint: String::new(),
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
            last_error_context: None,
            diff_state: DiffViewState::default(),
            cached_scope_summary: None,
            pending_apply: None,
            rx: None,
        }
    }
}

impl AiToolsState {
    pub fn reset_for_course_switch(&mut self) {
        self.cancel_flag.store(true, Ordering::Relaxed);
        self.running = false;
        self.rx = None;
        self.pending_apply = None;
        self.node_edit_open = false;
        self.batch_fix_open = false;
        self.campaign_open = false;
        self.error_analyzer_open = false;
        self.status = None;
        self.last_error_context = None;
        self.error_diagnosis.clear();
        self.cached_scope_summary = None;
        self.diff_state = DiffViewState::default();
    }

    pub fn open_node_edit(&mut self, target: SelectedNode, preset_prompt: &str) {
        self.node_edit_target = target;
        self.node_edit_prompt = preset_prompt.to_string();
        self.pending_feedback_ids.clear();
        self.pending_expected_hash = None;
        self.status = None;
        self.last_error_context = None;
        self.node_edit_open = true;
    }

    pub fn open_feedback_revision(
        &mut self,
        section_id: String,
        prompt: &str,
        feedback_ids: Vec<String>,
        expected_section_hash: String,
    ) {
        self.node_edit_target = SelectedNode::Section(section_id);
        self.node_edit_prompt = prompt.to_string();
        self.pending_feedback_ids = feedback_ids;
        self.pending_expected_hash = Some(expected_section_hash);
        self.status = None;
        self.last_error_context = None;
        self.node_edit_open = true;
    }

    pub fn open_batch_fix_dialog(&mut self, store: &CourseStore, problems: &[Problem]) {
        let groups = group_problems_by_node(&store.bundle, problems);
        self.batch_fix_selected = vec![true; groups.len()];
        self.batch_fix_groups = groups;
        self.status = None;
        self.last_error_context = None;
        self.batch_fix_open = true;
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
                        let _ = tx.send(AiToolEvent::Error {
                            message: "回写单题位置失败".to_string(),
                            context: format!("单题改写 {lesson_id} #{item_index}"),
                        });
                    }
                }
                Err(e) => {
                    let _ = tx.send(AiToolEvent::Error {
                        message: e.to_string(),
                        context: format!("单题 AI 改写 {lesson_id} #{item_index}"),
                    });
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
        let groups = group_problems_by_node(&store.bundle, &problems);
        let distinct_sections: std::collections::BTreeSet<&str> = groups
            .iter()
            .filter(|g| !g.section_id.is_empty())
            .map(|g| g.section_id.as_str())
            .collect();
        if distinct_sections.len() > 1 || groups.len() > 1 {
            self.open_batch_fix_dialog(store, &problems);
            return;
        }
        let target_group = groups.into_iter().next();
        let target_sid = target_group
            .as_ref()
            .filter(|g| !g.section_id.is_empty())
            .map(|g| g.section_id.clone())
            .unwrap_or(section_id);
        let unit_opt = target_group
            .as_ref()
            .filter(|g| !g.unit_id.is_empty())
            .map(|g| g.unit_id.clone());
        let lesson_opt = target_group
            .as_ref()
            .filter(|g| !g.lesson_id.is_empty())
            .map(|g| g.lesson_id.clone());
        let scoped_probs = target_group.map(|g| g.problems).unwrap_or(problems);

        let Some(before) = store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == target_sid)
            .cloned()
        else {
            self.status = Some((false, format!("未找到章节 {target_sid}")));
            return;
        };
        if self.running {
            return;
        }
        self.running = true;
        self.cancel_flag = Arc::new(AtomicBool::new(false));
        self.last_error_context = None;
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
        let hint = (!self.batch_fix_hint.trim().is_empty()).then(|| self.batch_fix_hint.clone());
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        rt.spawn(async move {
            match ai_fix_node_problems_with_hint(
                &client,
                &cfg,
                &before,
                unit_opt.as_deref(),
                lesson_opt.as_deref(),
                &scoped_probs,
                hint.as_deref(),
                &lang,
                Some(&cancel),
            )
            .await
            {
                Ok(mut after) => {
                    after.id = target_sid.clone();
                    let validation_notes = validate_section_with_native(&after, &lang);
                    let _ = tx.send(AiToolEvent::SectionReady {
                        section_id: target_sid,
                        before,
                        after,
                        label: "AI 校验错误修复对比".to_string(),
                        validation_notes,
                        feedback_ids: Vec::new(),
                        expected_section_hash: None,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AiToolEvent::Error {
                        message: e.to_string(),
                        context: format!("AI 校验修复章节 {target_sid}"),
                    });
                }
            }
        });
    }

    fn poll(&mut self, store: &CourseStore) {
        let mut clear_rx = false;
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    AiToolEvent::SectionReady {
                        section_id,
                        before,
                        after,
                        label,
                        validation_notes,
                        feedback_ids,
                        expected_section_hash,
                    } => {
                        self.running = false;
                        clear_rx = true;
                        let report = diff_sections(&before, &after);
                        let mut sub = format!("目标章节：{} ({})", after.name, section_id);
                        if !validation_notes.is_empty() {
                            sub.push_str(&format!(
                                " · ⚠ 原生校验仍有 {} 条提示（{}）",
                                validation_notes.len(),
                                validation_notes[0]
                            ));
                        }
                        self.diff_state.open_report(label, sub, report, true);
                        self.pending_apply = Some(PendingApply::Section {
                            section_id,
                            after,
                            feedback_ids,
                            expected_section_hash,
                        });
                        self.status = Some((
                            validation_notes.is_empty(),
                            if validation_notes.is_empty() {
                                "AI 已生成修改方案并通过原生校验，请在 Diff 弹窗中确认应用".to_string()
                            } else {
                                format!(
                                    "AI 已生成修改方案（原生校验仍有 {} 条告警），请在 Diff 弹窗审阅后决定是否应用",
                                    validation_notes.len()
                                )
                            },
                        ));
                    }
                    AiToolEvent::BatchGroupProgress(msg) => {
                        self.status = Some((true, msg));
                    }
                    AiToolEvent::BatchSectionsReady {
                        updated_sections,
                        summary,
                        validation_notes,
                    } => {
                        self.running = false;
                        clear_rx = true;
                        let mut combined = turna_course_core::StructuralDiffReport::default();
                        for (sid, after_sec) in &updated_sections {
                            if let Some(before_sec) =
                                store.bundle.sections.iter().find(|s| s.id == *sid)
                            {
                                let rep = diff_sections(before_sec, after_sec);
                                combined.entries.extend(rep.entries);
                            }
                        }
                        let mut sub = summary.clone();
                        if !validation_notes.is_empty() {
                            sub.push_str(&format!(" · 剩余校验提示 {} 条", validation_notes.len()));
                        }
                        self.diff_state.open_report(
                            "批量 AI 校验修复对比",
                            sub,
                            combined,
                            true,
                        );
                        self.pending_apply = Some(PendingApply::BatchSections { updated_sections });
                        self.status = Some((true, format!("{summary} — 请在 Diff 弹窗确认应用")));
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
                    AiToolEvent::Error { message, context } => {
                        self.running = false;
                        clear_rx = true;
                        self.last_error_context = Some((message.clone(), context));
                        self.status = Some((false, format!("AI 调用失败: {message}")));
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

/// Replace the Nth interaction item across a lesson's containers matching `iter_lesson_interactions` order:
/// `subLessons` -> `stages` -> `listeningPhases` -> `items` -> `questions`.
fn replace_lesson_item_at(lesson: &mut Lesson, target_idx: usize, new_item: Value) -> bool {
    let mut cursor = 0usize;
    if let Some(subs) = lesson
        .content
        .get_mut("subLessons")
        .and_then(Value::as_array_mut)
    {
        for sub in subs {
            if let Some(items) = sub.get_mut("items").and_then(Value::as_array_mut) {
                for it in items.iter_mut() {
                    if cursor == target_idx {
                        *it = new_item;
                        return true;
                    }
                    cursor += 1;
                }
            }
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
    if let Some(items) = lesson.content.get_mut("items").and_then(Value::as_array_mut) {
        for it in items.iter_mut() {
            if cursor == target_idx {
                *it = new_item;
                return true;
            }
            cursor += 1;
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
    Applied {
        message: String,
        section_id: Option<String>,
        feedback_ids: Vec<String>,
    },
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
    state.poll(store);
    if state.running {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    let mut ext = AiToolsExternalAction::None;

    // 1. Structural Diff confirmation modal (shared by Node AI Edit, Item Rewrite & AI Fix)
    match show_diff_view_dialog(ctx, &mut state.diff_state) {
        DiffDialogOutcome::Applied => {
            if let Some(pending) = state.pending_apply.take() {
                match pending {
                    PendingApply::Section {
                        section_id,
                        mut after,
                        feedback_ids,
                        expected_section_hash,
                    } => {
                        if let Some(existing) =
                            store.bundle.sections.iter().find(|s| s.id == section_id)
                        {
                            if let Some(ref expected) = expected_section_hash {
                                let actual = turna_media::section_content_hash(existing);
                                if &actual != expected {
                                    state.status = Some((
                                        false,
                                        format!(
                                            "章节 {section_id} 在 AI 修订期间已被外部修改，为防覆盖已中止应用；请重新发起修订。"
                                        ),
                                    ));
                                    return ext;
                                }
                            }
                            after.id = section_id.clone();
                            store.push_undo();
                            let (va, ea, ga) =
                                merge_section_resources_into_bundle(&mut store.bundle, &mut after);
                            if let Some(sec) =
                                store.bundle.sections.iter_mut().find(|s| s.id == section_id)
                            {
                                *sec = after;
                            }
                            project_section_shells(
                                &mut store.bundle.index,
                                &store.bundle.sections,
                            );
                            let res_note = if va + ea + ga > 0 {
                                format!("（并合入资源 词+{va}/表+{ea}/语+{ga}）")
                            } else {
                                String::new()
                            };
                            ext = AiToolsExternalAction::Applied {
                                message: format!(
                                    "已应用 AI 修改至章节 {section_id}{res_note}（支持 Ctrl+Z 撤销）"
                                ),
                                section_id: Some(section_id),
                                feedback_ids,
                            };
                        }
                    }
                    PendingApply::BatchSections { updated_sections } => {
                        store.push_undo();
                        let mut applied_cnt = 0usize;
                        for (sid, mut after) in updated_sections {
                            after.id = sid.clone();
                            let _ =
                                merge_section_resources_into_bundle(&mut store.bundle, &mut after);
                            if let Some(sec) =
                                store.bundle.sections.iter_mut().find(|s| s.id == sid)
                            {
                                *sec = after;
                                applied_cnt += 1;
                            }
                        }
                        project_section_shells(
                            &mut store.bundle.index,
                            &store.bundle.sections,
                        );
                        ext = AiToolsExternalAction::Applied {
                            message: format!(
                                "已批量应用 AI 修复至 {applied_cnt} 个章节（支持 Ctrl+Z 撤销）"
                            ),
                            section_id: None,
                            feedback_ids: Vec::new(),
                        };
                    }
                    PendingApply::Unit {
                        section_id,
                        unit_id,
                        mut after,
                    } => {
                        let exists = store
                            .bundle
                            .sections
                            .iter()
                            .find(|s| s.id == section_id)
                            .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
                            .is_some();
                        if exists {
                            after.id = unit_id.clone();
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
                            ext = AiToolsExternalAction::Applied {
                                message: format!(
                                    "已应用 AI 修改至单元 {unit_id}（支持 Ctrl+Z 撤销）"
                                ),
                                section_id: Some(section_id),
                                feedback_ids: Vec::new(),
                            };
                        }
                    }
                    PendingApply::Lesson {
                        section_id,
                        unit_id,
                        lesson_id,
                        mut after,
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
                            after.id = lesson_id.clone();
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
                            ext = AiToolsExternalAction::Applied {
                                message: format!(
                                    "已应用 AI 修改至课时 {lesson_id}（支持 Ctrl+Z 撤销）"
                                ),
                                section_id: Some(section_id),
                                feedback_ids: Vec::new(),
                            };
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
        crate::ui_kit::responsive_window("单节点 AI 局部编辑", ctx, [560.0, 340.0])
            .open(&mut open)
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
                        ("补全空课", "为当前节点中所有空课时补充 4-6 道符合 CEFR 规范的多样化互动练习题"),
                        ("平衡题型", "调整题型配比，增加填空、语序排列和翻译题"),
                        ("优化干扰项", "优化所有选择题干扰项，避免歧义、重复与长度异常"),
                        ("补全听力原文", "补全听力阶段的完整目标语原文与配套听力题"),
                        ("降低难度", "简化句长与生词密度，使题目更符合当前 CEFR 阶段"),
                        ("情景对话化", "将练习融入真实生活情景对话并补充清晰中文语境提示"),
                        ("增加螺旋复现", "利用前序已学核心词增加 2-3 道螺旋复现巩固题"),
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
                if let SelectedNode::Section(ref sid) = state.node_edit_target {
                    if !state.node_edit_prompt.trim().is_empty() {
                        let rev = store.revision();
                        let hit = state.cached_scope_summary.as_ref().is_some_and(
                            |(c_sid, c_rev, c_prompt, _)| {
                                c_sid == sid && *c_rev == rev && c_prompt == &state.node_edit_prompt
                            },
                        );
                        if !hit {
                            let computed = store
                                .bundle
                                .sections
                                .iter()
                                .find(|s| s.id == *sid)
                                .and_then(|sec| {
                                    let scope =
                                        resolve_edit_scope_in_section(&state.node_edit_prompt, sec);
                                    if scope.targets.is_empty() {
                                        None
                                    } else {
                                        Some((
                                            format_scope_resolution(&scope),
                                            scope.needs_confirm,
                                        ))
                                    }
                                });
                            state.cached_scope_summary = Some((
                                sid.clone(),
                                rev,
                                state.node_edit_prompt.clone(),
                                computed,
                            ));
                        }
                        if let Some((_, _, _, Some((summary, needs_confirm)))) =
                            state.cached_scope_summary.as_ref()
                        {
                            let color = if *needs_confirm { WARN_AMBER } else { BRAND_TEAL };
                            ui.colored_label(color, RichText::new(summary).small());
                        }
                    }
                }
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
                                                let _ = tx.send(AiToolEvent::Error {
                                                    message: e.to_string(),
                                                    context: format!("单课 AI 编辑 {lesson_id}"),
                                                });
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
                                                let _ = tx.send(AiToolEvent::Error {
                                                    message: e.to_string(),
                                                    context: format!("单元 AI 编辑 {unit_id}"),
                                                });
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
                                    let fb_ids = state.pending_feedback_ids.clone();
                                    let exp_hash = state.pending_expected_hash.clone();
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
                                            Ok(mut after) => {
                                                after.id = section_id.clone();
                                                let validation_notes =
                                                    validate_section_with_native(&after, &lang);
                                                let _ = tx.send(AiToolEvent::SectionReady {
                                                    section_id,
                                                    before,
                                                    after,
                                                    label: "章节 AI 局部编辑对比".to_string(),
                                                    validation_notes,
                                                    feedback_ids: fb_ids,
                                                    expected_section_hash: exp_hash,
                                                });
                                            }
                                            Err(e) => {
                                                let _ = tx.send(AiToolEvent::Error {
                                                    message: e.to_string(),
                                                    context: format!("章节 AI 编辑 {section_id}"),
                                                });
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
                if let Some((ok, msg)) = state.status.clone() {
                    let err_ctx = state.last_error_context.clone();
                    let mut open_diag = None;
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(if ok { SUCCESS_GREEN } else { DANGER_RED }, &msg);
                        if !ok {
                            if let Some((raw, ctx_note)) = err_ctx {
                                if ui.small_button("🩺 AI 分析原因").clicked() {
                                    open_diag = Some((raw, ctx_note));
                                }
                            }
                        }
                    });
                    if let Some((raw, ctx_note)) = open_diag {
                        state.open_error_analyzer(raw, ctx_note);
                    }
                }
            });
        state.node_edit_open = open;
    }

    // 2b. Batch Validation AI Fix Dialog (node-granular multi-section checklist + custom hint)
    if state.batch_fix_open {
        let mut open = state.batch_fix_open;
        let mut run_selected = false;
        crate::ui_kit::responsive_window("批量 AI 校验错误修复（按节点分组）", ctx, [660.0, 460.0])
            .open(&mut open)
            .resizable(true)
            .show(ctx, |ui| {
                ui.weak(format!(
                    "已按课时 / 单元 / 章节归类为 {} 个待修复节点组（支持跨章节批量修复后统一三色 Diff 审阅）。",
                    state.batch_fix_groups.len()
                ));
                ui.horizontal_wrapped(|ui| {
                    ui.label("高优先级修复指引 (可选):");
                    ui.add(
                        TextEdit::singleline(&mut state.batch_fix_hint)
                            .hint_text("例如：保留现有词表 ID，优先补齐缺失释义与听力原文...")
                            .desired_width(crate::ui_kit::clamped_width(ui, 420.0, 140.0)),
                    );
                });
                ui.separator();
                state
                    .batch_fix_selected
                    .resize(state.batch_fix_groups.len(), true);
                let total_groups = state.batch_fix_groups.len();
                let group_row_h = 132.0;
                ScrollArea::vertical()
                    .id_salt("batch_fix_groups_scroll")
                    .max_height(crate::ui_kit::flexible_scroll_height(ui, 80.0, 120.0))
                    .show_rows(ui, group_row_h, total_groups, |ui, row_range| {
                        let start = row_range.start.min(total_groups);
                        let end = row_range.end.min(total_groups);
                        for idx in start..end {
                            let grp = &state.batch_fix_groups[idx];
                            ui.push_id(idx, |ui| {
                                ui.allocate_ui_with_layout(
                                    egui::Vec2::new(ui.available_width(), group_row_h),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        crate::ui_kit::inset_panel(ui, |ui| {
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            ui.horizontal(|ui| {
                                                let can_fix = !grp.section_id.is_empty();
                                                ui.add_enabled(
                                                    can_fix,
                                                    egui::Checkbox::new(
                                                        &mut state.batch_fix_selected[idx],
                                                        format!(
                                                            "[{}] {} ({} 条问题)",
                                                            grp.kind,
                                                            grp.node_id,
                                                            grp.problems.len()
                                                        ),
                                                    ),
                                                );
                                                if !can_fix {
                                                    ui.weak("（全局资源问题请到资源库处理）");
                                                }
                                            });
                                            for p in grp.problems.iter().take(4) {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!(
                                                            "  • [{}] {}",
                                                            p.path, p.message
                                                        ))
                                                        .weak(),
                                                    )
                                                    .truncate(),
                                                );
                                            }
                                            if grp.problems.len() > 4 {
                                                ui.weak(format!(
                                                    "  … 另有 {} 条问题",
                                                    grp.problems.len() - 4
                                                ));
                                            }
                                        });
                                    },
                                );
                            });
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    let sel_cnt = state
                        .batch_fix_groups
                        .iter()
                        .enumerate()
                        .filter(|(i, g)| {
                            !g.section_id.is_empty()
                                && state.batch_fix_selected.get(*i).copied().unwrap_or(false)
                        })
                        .count();
                    if ui
                        .add_enabled(
                            !state.running && sel_cnt > 0,
                            egui::Button::new(format!("🚀 开始批量 AI 修复 ({sel_cnt} 组)")),
                        )
                        .clicked()
                    {
                        run_selected = true;
                    }
                    if state.running {
                        ui.spinner();
                        if ui.button("⏹ 取消").clicked() {
                            state.cancel_flag.store(true, Ordering::Relaxed);
                        }
                    }
                });
                if let Some((ok, msg)) = state.status.clone() {
                    let err_ctx = state.last_error_context.clone();
                    let mut open_diag = None;
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(if ok { SUCCESS_GREEN } else { DANGER_RED }, &msg);
                        if !ok {
                            if let Some((raw, ctx_note)) = err_ctx {
                                if ui.small_button("🩺 AI 分析原因").clicked() {
                                    open_diag = Some((raw, ctx_note));
                                }
                            }
                        }
                    });
                    if let Some((raw, ctx_note)) = open_diag {
                        state.open_error_analyzer(raw, ctx_note);
                    }
                }
            });
        state.batch_fix_open = open;

        if run_selected {
            let chosen: Vec<NodeProblemGroup> = state
                .batch_fix_groups
                .iter()
                .enumerate()
                .filter(|(i, g)| {
                    !g.section_id.is_empty()
                        && state.batch_fix_selected.get(*i).copied().unwrap_or(false)
                })
                .map(|(_, g)| g.clone())
                .collect();
            let needed_sids: std::collections::BTreeSet<&str> =
                chosen.iter().map(|g| g.section_id.as_str()).collect();
            let mut section_map: std::collections::BTreeMap<String, Section> = store
                .bundle
                .sections
                .iter()
                .filter(|s| needed_sids.contains(s.id.as_str()))
                .map(|s| (s.id.clone(), s.clone()))
                .collect();
            let lang = store.bundle.index.language.clone();
            let hint =
                (!state.batch_fix_hint.trim().is_empty()).then(|| state.batch_fix_hint.clone());
            state.running = true;
            state.cancel_flag = Arc::new(AtomicBool::new(false));
            state.last_error_context = None;
            let cancel = state.cancel_flag.clone();
            let client = ai_client.clone();
            let cfg = ai_cfg.clone();
            let (tx, rx) = mpsc::channel();
            state.rx = Some(rx);
            rt.spawn(async move {
                let total = chosen.len();
                let mut ok_groups = 0usize;
                let mut touched_sids = std::collections::BTreeSet::new();
                for (i, grp) in chosen.into_iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        let _ = tx.send(AiToolEvent::Error {
                            message: "批量修复已取消".to_string(),
                            context: "批量 AI 校验修复".to_string(),
                        });
                        return;
                    }
                    let Some(cur_sec) = section_map.get(&grp.section_id).cloned() else {
                        continue;
                    };
                    let _ = tx.send(AiToolEvent::BatchGroupProgress(format!(
                        "正在批量修复 [{}/{}] {}...",
                        i + 1,
                        total,
                        grp.node_id
                    )));
                    let u_opt = (!grp.unit_id.is_empty()).then_some(grp.unit_id.as_str());
                    let l_opt = (!grp.lesson_id.is_empty()).then_some(grp.lesson_id.as_str());
                    match ai_fix_node_problems_with_hint(
                        &client,
                        &cfg,
                        &cur_sec,
                        u_opt,
                        l_opt,
                        &grp.problems,
                        hint.as_deref(),
                        &lang,
                        Some(&cancel),
                    )
                    .await
                    {
                        Ok(mut updated) => {
                            updated.id = grp.section_id.clone();
                            section_map.insert(grp.section_id.clone(), updated);
                            touched_sids.insert(grp.section_id.clone());
                            ok_groups += 1;
                        }
                        Err(e) => {
                            let _ = tx.send(AiToolEvent::Error {
                                message: format!("节点 {} 修复失败: {e}", grp.node_id),
                                context: format!("批量校验修复 {}", grp.node_id),
                            });
                            return;
                        }
                    }
                }
                let mut updated_sections = Vec::new();
                let mut validation_notes = Vec::new();
                for sid in touched_sids {
                    if let Some(sec) = section_map.remove(&sid) {
                        validation_notes.extend(validate_section_with_native(&sec, &lang));
                        updated_sections.push((sid, sec));
                    }
                }
                let _ = tx.send(AiToolEvent::BatchSectionsReady {
                    summary: format!(
                        "已完成 {ok_groups}/{total} 组节点修复（涉及 {} 个章节）",
                        updated_sections.len()
                    ),
                    updated_sections,
                    validation_notes,
                });
            });
        }
    }

    // 3. Quality Campaign Dialog (worst-N sections + empty-lesson targets + <0.70 filter)
    if state.campaign_open {
        let mut open = state.campaign_open;
        let mut trigger_ai_target: Option<(SelectedNode, String)> = None;
        crate::ui_kit::responsive_window("质量专项战役 (最差 N 章节治理队列)", ctx, [700.0, 460.0])
            .open(&mut open)
            .resizable(true)
            .show(ctx, |ui| {
                let p_qc = crate::theme::palette(ui.ctx());
                ui.horizontal_wrapped(|ui| {
                    ui.label("显示最差前 N 章:");
                    ui.add(egui::DragValue::new(&mut state.campaign_limit).range(1..=20));
                    let changed = ui
                        .checkbox(&mut state.campaign_only_low, "仅显示 < 70% 或含空课章节")
                        .changed();
                    if changed || crate::ui_kit::secondary_button(ui, Some(crate::icons::Icon::RefreshCw), "重新评估排序").clicked() {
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
                                p_qc.success,
                                "所有章节均达到 ≥70% 且无空课时。",
                            );
                        }
                        for item in &state.campaign_items {
                            let pct = (item.score * 100.0).round() as i32;
                            let col = if pct < 60 {
                                p_qc.danger
                            } else if pct < 80 {
                                p_qc.warn
                            } else {
                                p_qc.success
                            };
                            crate::ui_kit::accent_card(ui, col, |ui| {
                                crate::ui_kit::responsive_action_row(
                                    ui,
                                    460.0,
                                    |ui| {
                                        crate::ui_kit::soft_badge(ui, &format!("{pct}%"), col);
                                        ui.strong(&item.section_name);
                                        ui.monospace(&item.section_id);
                                        ui.weak(format!(
                                            "({} 课，空 {})",
                                            item.lesson_count, item.empty_lessons
                                        ));
                                    },
                                    |ui| {
                                        if ui.small_button("AI 定向精修").clicked() {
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
        crate::ui_kit::responsive_window("AI 错误诊断分析器（自动脱敏 + 操作日志）", ctx, [580.0, 420.0])
            .open(&mut open)
            .resizable(true)
            .show(ctx, |ui| {
                ui.label("原始报错信息:");
                ui.add(
                    TextEdit::multiline(&mut state.error_raw_text)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal_wrapped(|ui| {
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
                                    let _ = tx.send(AiToolEvent::Error {
                                        message: e.to_string(),
                                        context: "流式 AI 错误诊断".to_string(),
                                    });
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
