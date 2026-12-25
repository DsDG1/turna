//! Right-side Copilot Dock (`Ctrl+J`), 3-item Ambient Banner, floating PreviewHost strip
//! (Enter/Esc gate + expandable per-field diff + cancel), Status-bar JobTray flyout,
//! Goal Sandbox Merge modal (ConflictGuard + async AI), and Screenshot/OCR/Voice modals.
//!
//! Mirrors the retired Python editor.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use egui::{Key, RichText, ScrollArea, TextEdit, Ui};
use tokio::runtime::Runtime;
use turna_ai::{AiClient, AiConfig};
use turna_course_core::CourseStore;
use turna_experience::{
    apply_goal_subset, build_goal_plan, build_goal_plan_with_mode, classify_intent_llm,
    compute_suggestions_and_active_ids, expand_goal_with_llm, field_diff_lines,
    preview_soft_autopilot_items, route_user_intent_meta, run_goal_in_sandbox,
    run_goal_in_sandbox_async, run_ocr_on_pdf_or_image, run_screenshot_skill, run_voice_skill,
    ConflictGuard, ContextBus, CoursePatch, ExperienceMode, GoalPlan, GoalSandboxPreview,
    IntentMeta, MemoryStore, PolicyDecision, PolicyEngine, Priority, RoutedIntent, SoftFixPreview,
    Suggestion, SuggestionAction, SuggestionContext, TransactionSnapshot, VoiceStatus,
    MAX_GOAL_STEPS, SLASH_COMMANDS,
};

use crate::icons::Icon;
use crate::theme::{palette, BRAND_TEAL, DANGER_RED};
use crate::ui_kit::{
    accent_card, flexible_scroll_height, icon_only_button, inset_panel, pane_header,
    primary_button, responsive_action_row, responsive_window, secondary_button, soft_badge,
};

#[allow(clippy::large_enum_variant, clippy::enum_variant_names)]
pub enum CopilotBgEvent {
    VoiceDone {
        job_id: String,
        result: turna_experience::VoiceCaptureResult,
        for_palette: bool,
    },
    OcrDone {
        job_id: String,
        result: turna_experience::OcrResult,
    },
    ScreenshotReviewDone {
        job_id: String,
        result: Result<String, String>,
    },
    GoalSandboxDone {
        job_id: String,
        preview: GoalSandboxPreview,
    },
    GoalExpanded {
        job_id: String,
        result: Result<GoalPlan, String>,
    },
    LlmIntentDone {
        job_id: String,
        raw: String,
        result: Result<IntentMeta, String>,
    },
    SkillPatchesReady {
        job_id: String,
        skill_id: String,
        title: String,
        summary: String,
        patch: CoursePatch,
    },
    SkillTextReport {
        job_id: String,
        skill_id: String,
        title: String,
        body: String,
    },
    SkillFailed {
        job_id: String,
        skill_id: String,
        error: String,
    },
}

pub enum PreviewHostOutcome {
    None,
    ConfirmSuggestion(SuggestionAction),
    ApplyPendingPatch {
        title: String,
        skill_id: String,
        patch: Box<CoursePatch>,
        snapshot: Box<TransactionSnapshot>,
    },
}

pub struct CopilotState {
    pub open: bool,
    pub bus: ContextBus,
    pub policy: PolicyEngine,
    pub memory: MemoryStore,
    pub conflict_guard: ConflictGuard,
    pub suggestion_ctx: SuggestionContext,
    pub suggestions: Vec<Suggestion>,
    pub selected_idx: usize,
    pub unread_count: usize,
    pub intent_input: String,
    pub pending_preview: Option<Suggestion>,
    pub pending_patch: Option<(String, String, CoursePatch, TransactionSnapshot)>, // (title, skill_id, patch, snap)
    pub pending_patch_lines: Vec<String>,
    pub pending_soft_diffs: Vec<SoftFixPreview>,
    pub preview_diff_expanded: bool,
    pub preview_busy: bool,
    pub last_feedback: Option<String>,
    pub ambient_enabled: bool,
    pub clear_author_confirm: bool,

    // Real cancellation registry for JobTray
    pub job_cancels: HashMap<String, Arc<AtomicBool>>,
    // Epoch of the currently open course + epoch at which each job was launched, so late
    // results from a previous course are dropped instead of mutating the new course.
    course_epoch: u64,
    job_epochs: HashMap<String, u64>,
    job_seq: u64,

    // Voice & Screenshot & OCR peripheral state
    pub voice_status: VoiceStatus,
    pub pending_palette_voice_text: Option<String>,
    pub pending_llm_routed_intent: Option<RoutedIntent>,
    pub pending_screenshot_question: Option<String>,
    pub screenshot_cmd_sent: bool,
    pub review_modal_title: String,
    pub review_modal_body: Option<String>,

    // JobTray flyout
    pub job_tray_open: bool,

    // Goal sandbox modal
    pub goal_modal_open: bool,
    pub goal_running: bool,
    pub goal_plan: Option<GoalPlan>,
    pub goal_sandbox: Option<GoalSandboxPreview>,
    pub goal_error: Option<String>,

    // Outline modal
    pub outline_modal_open: bool,
    pub outline_text: String,

    pub bg_tx: mpsc::Sender<CopilotBgEvent>,
    bg_rx: mpsc::Receiver<CopilotBgEvent>,
    repaint_ctx: Option<egui::Context>,
    // Cached UI layout/formatting state
    cached_slash_sig: Option<(usize, u32)>,
    cached_slash_summary: String,
    suggestion_heights: Vec<f32>,
    last_sug_width_bucket: i32,
    job_heights: Vec<f32>,
    last_job_width_bucket: i32,
}

impl Default for CopilotState {
    fn default() -> Self {
        let (bg_tx, bg_rx) = mpsc::channel();
        Self {
            open: false,
            bus: ContextBus::default(),
            policy: PolicyEngine::default(),
            memory: MemoryStore::default(),
            conflict_guard: ConflictGuard::default(),
            suggestion_ctx: SuggestionContext::default(),
            suggestions: Vec::new(),
            selected_idx: 0,
            unread_count: 0,
            intent_input: String::new(),
            pending_preview: None,
            pending_patch: None,
            pending_patch_lines: Vec::new(),
            pending_soft_diffs: Vec::new(),
            preview_diff_expanded: false,
            preview_busy: false,
            last_feedback: None,
            ambient_enabled: true,
            clear_author_confirm: false,
            job_cancels: HashMap::new(),
            course_epoch: 0,
            job_epochs: HashMap::new(),
            job_seq: 0,
            voice_status: VoiceStatus::Idle,
            pending_palette_voice_text: None,
            pending_llm_routed_intent: None,
            pending_screenshot_question: None,
            screenshot_cmd_sent: false,
            review_modal_title: String::new(),
            review_modal_body: None,
            job_tray_open: false,
            goal_modal_open: false,
            goal_running: false,
            goal_plan: None,
            goal_sandbox: None,
            goal_error: None,
            outline_modal_open: false,
            outline_text: String::new(),
            bg_tx,
            bg_rx,
            repaint_ctx: None,
            cached_slash_sig: None,
            cached_slash_summary: String::new(),
            suggestion_heights: Vec::new(),
            last_sug_width_bucket: 0,
            job_heights: Vec::new(),
            last_job_width_bucket: 0,
        }
    }
}

fn throttled_busy_indicator(ui: &mut Ui, color: egui::Color32) {
    const FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
    let t = ui.ctx().input(|i| i.time);
    let idx = ((t * 8.0) as usize) % FRAMES.len();
    ui.colored_label(color, FRAMES[idx]);
    ui.ctx().request_repaint_after(Duration::from_millis(120));
}

impl CopilotState {
    pub fn refresh(&mut self, store: &CourseStore) {
        if store.is_loaded() {
            let budget = self.policy.config.daily_ai_budget_usd;
            let _ = self
                .bus
                .precog
                .refresh_from_store(store, budget <= 0.0 || budget > 0.0);
        }
        self.suggestions = compute_suggestions_and_active_ids(
            store,
            &mut self.bus,
            &self.policy,
            &self.suggestion_ctx,
        );
        if self.selected_idx >= self.suggestions.len() && !self.suggestions.is_empty() {
            self.selected_idx = self.suggestions.len() - 1;
        }
        if self.open {
            self.unread_count = 0;
        } else {
            self.unread_count = self.suggestions.len();
        }
    }

    /// Generate a unique job id for each launch so a late result from an older job can never
    /// be mistaken for a freshly launched job with the same skill name.
    pub fn next_job_id(&mut self, base: &str) -> String {
        self.job_seq = self.job_seq.wrapping_add(1);
        format!("{base}#{}", self.job_seq)
    }

    pub fn register_cancellable_job(
        &mut self,
        job_id: &str,
        label: &str,
        target_node: Option<String>,
    ) -> Arc<AtomicBool> {
        self.bus.register_job_full(job_id, label, target_node, true);
        let flag = Arc::new(AtomicBool::new(false));
        self.job_cancels
            .insert(job_id.to_string(), Arc::clone(&flag));
        self.job_epochs
            .insert(job_id.to_string(), self.course_epoch);
        flag
    }

    /// Register a background job whose worker cannot be cooperatively cancelled (e.g. an
    /// atomic save/validate or a legacy skill call). It is not parked in `job_cancels`, so the
    /// JobTray will not show a misleading cancel button for it.
    pub fn register_non_cancellable_job(
        &mut self,
        job_id: &str,
        label: &str,
        target_node: Option<String>,
    ) {
        self.bus
            .register_job_full(job_id, label, target_node, false);
        self.job_cancels.remove(job_id);
        self.job_epochs
            .insert(job_id.to_string(), self.course_epoch);
    }

    /// Switch the active course epoch and drop UI state / cancel jobs bound to the old course.
    pub fn set_course_epoch(&mut self, epoch: u64) {
        self.course_epoch = epoch;
        self.pending_preview = None;
        self.pending_patch = None;
        self.pending_patch_lines.clear();
        self.pending_soft_diffs.clear();
        self.preview_busy = false;
        self.pending_llm_routed_intent = None;
        self.pending_palette_voice_text = None;
        self.pending_screenshot_question = None;
        self.screenshot_cmd_sent = false;
        self.voice_status = VoiceStatus::Idle;
        self.goal_running = false;
        self.goal_modal_open = false;
        self.goal_plan = None;
        self.goal_sandbox = None;
        self.goal_error = None;
        let active_ids: Vec<String> = self.job_cancels.keys().cloned().collect();
        for job_id in active_ids {
            self.cancel_job(&job_id);
        }
    }

    fn is_stale_job(&mut self, job_id: &str) -> bool {
        let Some(&epoch) = self.job_epochs.get(job_id) else {
            return false;
        };
        self.job_epochs.remove(job_id);
        if epoch != self.course_epoch {
            self.job_cancels.remove(job_id);
            self.bus.finish_job(job_id, "已因切换课程忽略");
            return true;
        }
        false
    }

    pub fn cancel_job(&mut self, job_id: &str) {
        self.bus.request_cancel_job(job_id);
        if let Some(flag) = self.job_cancels.get(job_id) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn poll_bg_events(&mut self, store: &mut CourseStore, today_spend_usd: f64) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            let job_id = match &ev {
                CopilotBgEvent::VoiceDone { job_id, .. }
                | CopilotBgEvent::OcrDone { job_id, .. }
                | CopilotBgEvent::ScreenshotReviewDone { job_id, .. }
                | CopilotBgEvent::GoalSandboxDone { job_id, .. }
                | CopilotBgEvent::GoalExpanded { job_id, .. }
                | CopilotBgEvent::LlmIntentDone { job_id, .. }
                | CopilotBgEvent::SkillPatchesReady { job_id, .. }
                | CopilotBgEvent::SkillTextReport { job_id, .. }
                | CopilotBgEvent::SkillFailed { job_id, .. } => job_id.clone(),
            };
            if self.is_stale_job(&job_id) {
                continue;
            }
            match ev {
                CopilotBgEvent::VoiceDone {
                    job_id,
                    result: res,
                    for_palette,
                } => {
                    self.voice_status = res.status;
                    self.bus.finish_job(&job_id, res.status.label());
                    self.job_cancels.remove(&job_id);
                    if !res.transcript.is_empty() {
                        // NEVER auto-submit Enter: place transcript into input for human confirmation
                        if for_palette {
                            self.pending_palette_voice_text = Some(res.transcript);
                        } else {
                            self.intent_input = res.transcript;
                        }
                        self.bus.record_skill_success("voice.capture");
                    } else if res.status == VoiceStatus::Error {
                        self.bus.record_skill_failure("voice.capture");
                    }
                    self.last_feedback = Some(format!("🎙 {}", res.message));
                }
                CopilotBgEvent::OcrDone {
                    job_id,
                    result: res,
                } => {
                    self.job_cancels.remove(&job_id);
                    if res.ok {
                        self.bus.finish_job(&job_id, "OCR 完成");
                        self.bus.record_skill_success("ocr.local");
                        self.review_modal_title = format!("📄 离线 OCR 识别结果 ({})", res.engine);
                        self.review_modal_body = Some(if res.text.is_empty() {
                            "（未识别出文字）".to_string()
                        } else {
                            res.text
                        });
                    } else {
                        let err = res.error.unwrap_or_else(|| "OCR 失败".to_string());
                        self.bus.fail_job(&job_id, &err);
                        self.bus.record_skill_failure("ocr.local");
                        self.last_feedback = Some(format!("⚠ OCR 失败：{err}"));
                    }
                }
                CopilotBgEvent::ScreenshotReviewDone {
                    job_id,
                    result: res,
                } => {
                    self.preview_busy = false;
                    self.job_cancels.remove(&job_id);
                    match res {
                        Ok(report) => {
                            self.bus.finish_job(&job_id, "审校完成");
                            self.bus.record_skill_success("screenshot.review");
                            self.review_modal_title = "📷 界面多模态只读审校报告".to_string();
                            self.review_modal_body = Some(report);
                        }
                        Err(e) => {
                            self.bus.fail_job(&job_id, &e);
                            self.bus.record_skill_failure("screenshot.review");
                            self.last_feedback = Some(format!("⚠ 截图审校失败：{e}"));
                        }
                    }
                }
                CopilotBgEvent::GoalSandboxDone { job_id, preview } => {
                    self.goal_running = false;
                    self.job_cancels.remove(&job_id);
                    self.bus.finish_job(&job_id, &preview.summary);
                    self.goal_sandbox = Some(preview);
                }
                CopilotBgEvent::GoalExpanded {
                    job_id,
                    result: res,
                } => {
                    self.goal_running = false;
                    self.job_cancels.remove(&job_id);
                    match res {
                        Ok(plan) => {
                            self.bus.finish_job(&job_id, "步骤扩展完成");
                            self.bus.record_skill_success("goal.expand_llm");
                            self.goal_plan = Some(plan);
                            self.goal_sandbox = None;
                            self.goal_modal_open = true;
                        }
                        Err(e) => {
                            self.bus.fail_job(&job_id, &e);
                            self.bus.record_skill_failure("goal.expand_llm");
                            self.goal_error = Some(format!("AI 扩展目标失败：{e}"));
                        }
                    }
                }
                CopilotBgEvent::LlmIntentDone {
                    job_id,
                    raw,
                    result,
                } => {
                    self.preview_busy = false;
                    self.job_cancels.remove(&job_id);
                    match result {
                        Ok(meta) => {
                            self.bus.finish_job(&job_id, "意图识别成功");
                            self.bus.record_skill_success("intent.llm");
                            self.bus.metrics.intent_resolved += 1;
                            self.pending_llm_routed_intent = Some(meta.intent);
                        }
                        Err(e) => {
                            self.bus.fail_job(&job_id, &e);
                            self.bus.metrics.intent_fell_through += 1;
                            self.last_feedback = Some(format!(
                                "未匹配指令「{raw}」（{e}），可输入 `/help` 查看全部 {} 条命令",
                                SLASH_COMMANDS.len()
                            ));
                        }
                    }
                }
                CopilotBgEvent::SkillPatchesReady {
                    job_id,
                    skill_id,
                    title,
                    summary,
                    patch,
                } => {
                    self.preview_busy = false;
                    self.job_cancels.remove(&job_id);
                    self.bus.finish_job(&job_id, &summary);
                    self.bus.record_skill_success(&skill_id);
                    // Immersive silent drive allowlist check (single-use AutoApplyToken)
                    if self.policy.can_silent_drive(&skill_id) {
                        if let PolicyDecision::AutoApply(tok) =
                            self.policy
                                .evaluate(&skill_id, false, true, today_spend_usd)
                        {
                            if self.policy.consume_token(&tok) {
                                let snap = TransactionSnapshot::capture(&store.bundle, &title);
                                if let Ok(n) = snap.apply_patch_atomic(store, &patch) {
                                    self.bus.metrics.auto_applies += 1;
                                    self.bus.push_timeline_entry(
                                        &skill_id,
                                        format!("静默自动应用：{title}（{n} 处变更）"),
                                        &skill_id,
                                        "",
                                        "Ctrl+Z 可撤销",
                                        false,
                                    );
                                    self.last_feedback = Some(format!(
                                        "⚡ Immersive 静默应用完成：{title}（{n} 处，支持 Ctrl+Z 撤销）"
                                    ));
                                    continue;
                                }
                            }
                        }
                    }
                    let lines = field_diff_lines(&patch);
                    let snap = TransactionSnapshot::capture(&store.bundle, &title);
                    self.pending_patch_lines = lines;
                    self.pending_patch = Some((title.clone(), skill_id, patch, snap));
                    self.pending_preview = None;
                    self.preview_diff_expanded = true;
                    self.last_feedback = Some(format!(
                        "👁 补丁就绪：{title} — {summary}（按 Enter 应用 / Esc 取消）"
                    ));
                }
                CopilotBgEvent::SkillTextReport {
                    job_id,
                    skill_id,
                    title,
                    body,
                } => {
                    self.preview_busy = false;
                    self.job_cancels.remove(&job_id);
                    self.bus.finish_job(&job_id, "完成");
                    self.bus.record_skill_success(&skill_id);
                    self.review_modal_title = title;
                    self.review_modal_body = Some(body);
                }
                CopilotBgEvent::SkillFailed {
                    job_id,
                    skill_id,
                    error,
                } => {
                    self.preview_busy = false;
                    self.job_cancels.remove(&job_id);
                    self.bus.fail_job(&job_id, &error);
                    self.bus.record_skill_failure(&skill_id);
                    self.last_feedback = Some(format!("⚠ 技能 `{skill_id}` 执行失败：{error}"));
                }
            }
        }
    }

    pub fn start_voice_capture(&mut self, whisper_cli: String, for_palette: bool, lang: String) {
        if let Err(e) = self.bus.allow_skill_call("voice.capture") {
            self.last_feedback = Some(e);
            return;
        }
        self.voice_status = VoiceStatus::Listening;
        let job_id = self.next_job_id("skill.voice");
        self.register_non_cancellable_job(&job_id, "离线语音识别 (5s)", None);
        let tx = self.bg_tx.clone();
        let ctx = self.repaint_ctx.clone();
        std::thread::spawn(move || {
            let cli = if whisper_cli.trim().is_empty() {
                None
            } else {
                Some(whisper_cli.as_str())
            };
            let res = run_voice_skill(
                cli,
                if lang.trim().is_empty() {
                    "zh"
                } else {
                    lang.trim()
                },
            );
            let _ = tx.send(CopilotBgEvent::VoiceDone {
                job_id,
                result: res,
                for_palette,
            });
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    pub fn start_ocr_file(&mut self, path: std::path::PathBuf, course_lang: String) {
        if let Err(e) = self.bus.allow_skill_call("ocr.local") {
            self.last_feedback = Some(e);
            return;
        }
        let job_id = self.next_job_id("skill.ocr");
        self.register_non_cancellable_job(&job_id, "本地离线 OCR (图片/PDF)", None);
        let tx = self.bg_tx.clone();
        let ctx = self.repaint_ctx.clone();
        std::thread::spawn(move || {
            let res = run_ocr_on_pdf_or_image(&path, &course_lang);
            let _ = tx.send(CopilotBgEvent::OcrDone {
                job_id,
                result: res,
            });
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    pub fn start_llm_intent_fallback(
        &mut self,
        raw: String,
        store: &CourseStore,
        ai_client: Arc<AiClient>,
        ai_cfg: AiConfig,
        rt: &Runtime,
    ) {
        if let Err(e) = self.bus.allow_skill_call("intent.llm") {
            self.last_feedback = Some(e);
            return;
        }
        self.preview_busy = true;
        let job_id = self.next_job_id("skill.intent_llm");
        self.register_non_cancellable_job(&job_id, "LLM 辅助意图路由", None);
        let store_snap = store.snapshot_without_history();
        let tx = self.bg_tx.clone();
        let ctx = self.repaint_ctx.clone();
        rt.spawn(async move {
            let result = classify_intent_llm(&ai_client, &ai_cfg, &raw, &store_snap).await;
            let _ = tx.send(CopilotBgEvent::LlmIntentDone {
                job_id,
                raw,
                result,
            });
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    pub fn start_goal_expand_llm(
        &mut self,
        goal_text: String,
        store: &CourseStore,
        ai_client: Arc<AiClient>,
        ai_cfg: AiConfig,
        rt: &Runtime,
    ) {
        if let Err(e) = self.bus.allow_skill_call("goal.expand_llm") {
            self.last_feedback = Some(e);
            return;
        }
        self.goal_modal_open = true;
        self.goal_running = true;
        self.goal_error = None;
        let job_id = self.next_job_id("skill.goal_expand");
        self.register_non_cancellable_job(&job_id, "AI 目标规划扩展", None);
        let store_snap = store.snapshot_without_history();
        let tx = self.bg_tx.clone();
        let ctx = self.repaint_ctx.clone();
        rt.spawn(async move {
            let res = expand_goal_with_llm(&ai_client, &ai_cfg, &goal_text, &store_snap).await;
            let _ = tx.send(CopilotBgEvent::GoalExpanded {
                job_id,
                result: res,
            });
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn submit_screenshot_image(
        &mut self,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
        question: String,
        ai_client: Arc<AiClient>,
        ai_cfg: AiConfig,
        rt: &Runtime,
    ) {
        if let Err(e) = self.bus.allow_skill_call("screenshot.review") {
            self.last_feedback = Some(e);
            return;
        }
        self.preview_busy = true;
        let job_id = self.next_job_id("skill.screenshot");
        self.bus
            .register_job_full(job_id.as_str(), "多模态界面审校", None, false);
        self.job_epochs.insert(job_id.clone(), self.course_epoch);
        let tx = self.bg_tx.clone();
        let ctx = self.repaint_ctx.clone();
        rt.spawn(async move {
            let res =
                run_screenshot_skill(&ai_client, &ai_cfg, width, height, &rgba, &question).await;
            let _ = tx.send(CopilotBgEvent::ScreenshotReviewDone {
                job_id,
                result: res,
            });
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    pub fn open_soft_autopilot_preview(&mut self, store: &CourseStore) {
        let (summary, diffs) = preview_soft_autopilot_items(&store.bundle);
        self.pending_soft_diffs = diffs;
        self.preview_diff_expanded = true;
        self.pending_preview = Some(Suggestion {
            id: "preview-soft-autopilot".to_string(),
            priority: Priority::P2,
            title: format!(
                "Soft Autopilot 卫生规范化（{} 处变更）",
                summary.total_changes()
            ),
            why: summary.human_summary(),
            preview_summary: summary.human_summary(),
            action: SuggestionAction::RunSoftAutopilot,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    pub fn stage_suggestion_preview(&mut self, sug: Suggestion, store: &CourseStore) {
        if sug.action == SuggestionAction::RunSoftAutopilot {
            let (_, diffs) = preview_soft_autopilot_items(&store.bundle);
            self.pending_soft_diffs = diffs;
        } else {
            self.pending_soft_diffs.clear();
        }
        self.preview_diff_expanded = false;
        self.pending_preview = Some(sug);
    }

    pub fn select_prev(&mut self) {
        if !self.suggestions.is_empty() {
            self.selected_idx = if self.selected_idx == 0 {
                self.suggestions.len() - 1
            } else {
                self.selected_idx - 1
            };
        }
    }

    pub fn select_next(&mut self) {
        if !self.suggestions.is_empty() {
            self.selected_idx = (self.selected_idx + 1) % self.suggestions.len();
        }
    }

    pub fn open_goal_sandbox(&mut self, goal_text: &str, store: &CourseStore) {
        let prefer_ai = self.policy.config.flags.allow_goal_ai && self.suggestion_ctx.ai_configured;
        self.goal_plan = Some(build_goal_plan_with_mode(goal_text, store, prefer_ai));
        let _ = build_goal_plan;
        self.goal_sandbox = None;
        self.goal_error = None;
        self.goal_running = false;
        self.goal_modal_open = true;
    }
}

pub enum CopilotOutput {
    None,
    Close,
    Routed(RoutedIntent),
}

/// Non-modal 3-item Ambient Banner displayed at top of Editor (1 expanded + up to 2 collapsed pills).
pub fn show_ambient_banner(ui: &mut Ui, store: &CourseStore, state: &mut CopilotState) {
    state.repaint_ctx = Some(ui.ctx().clone());
    if !state.ambient_enabled
        || state.bus.is_muted()
        || state.policy.config.mode == ExperienceMode::Observer
    {
        return;
    }
    let mut cand_indices = [0usize; 3];
    let mut cand_len = 0usize;
    for (idx, s) in state.suggestions.iter().enumerate() {
        if matches!(s.priority, Priority::P0 | Priority::P1 | Priority::P2) {
            cand_indices[cand_len] = idx;
            cand_len += 1;
            if cand_len == 3 {
                break;
            }
        }
    }
    if cand_len == 0 {
        return;
    }

    enum AmbientAction {
        MuteHours(u32),
        MuteEndOfDay,
        MuteForever,
        ArchiveTop,
        DeferTop,
        StagePreview(usize),
    }
    let mut pending_act: Option<AmbientAction> = None;

    let p = palette(ui.ctx());
    {
        let top = &state.suggestions[cand_indices[0]];
        let col = match top.priority {
            Priority::P0 => p.danger,
            Priority::P1 => p.warn,
            _ => p.domain_copilot,
        };
        let next_mins = match state.bus.defer_count(&top.id) {
            0 => "15m",
            1 => "30m",
            2 => "60m",
            _ => "归档",
        };

        accent_card(ui, col, |ui| {
            responsive_action_row(
                ui,
                480.0,
                |ui| {
                    soft_badge(ui, &format!("{:?}", top.priority), col);
                    ui.strong(&top.title);
                },
                |ui| {
                    ui.menu_button("静音 ▾", |ui| {
                        if ui.button("静音 4 小时").clicked() {
                            pending_act = Some(AmbientAction::MuteHours(4));
                            ui.close();
                        }
                        if ui.button("今日静音").clicked() {
                            pending_act = Some(AmbientAction::MuteEndOfDay);
                            ui.close();
                        }
                        if ui.button("永久静音").clicked() {
                            pending_act = Some(AmbientAction::MuteForever);
                            ui.close();
                        }
                    });
                    if icon_only_button(ui, Icon::X, 13.5, false)
                        .on_hover_text("不再提醒此项（归档）")
                        .clicked()
                    {
                        pending_act = Some(AmbientAction::ArchiveTop);
                    }
                    if ui
                        .small_button(format!("稍后 ({next_mins})"))
                        .on_hover_text("升级退避暂缓：15m → 30m → 60m → 永久归档")
                        .clicked()
                    {
                        pending_act = Some(AmbientAction::DeferTop);
                    }
                    if secondary_button(ui, Some(Icon::Eye), "预览待应用").clicked() {
                        pending_act = Some(AmbientAction::StagePreview(cand_indices[0]));
                    }
                },
            );

            // Up to 2 collapsed pills for secondary queue items
            if cand_len > 1 {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.weak("排队建议：");
                    for &c_idx in &cand_indices[1..cand_len] {
                        let extra = &state.suggestions[c_idx];
                        if ui
                            .small_button(format!("[{:?}] {}", extra.priority, extra.title))
                            .on_hover_text(&extra.why)
                            .clicked()
                        {
                            pending_act = Some(AmbientAction::StagePreview(c_idx));
                        }
                    }
                });
            }
        });
    }

    if let Some(act) = pending_act {
        match act {
            AmbientAction::MuteHours(h) => state.bus.mute_for_hours(h.into()),
            AmbientAction::MuteEndOfDay => state.bus.mute_until_end_of_day(),
            AmbientAction::MuteForever => state.bus.mute_permanently(),
            AmbientAction::ArchiveTop => {
                let id = state.suggestions[cand_indices[0]].id.clone();
                state.bus.archive_suggestion(&id);
                state.memory.session.push_rejected(&id);
                state.refresh(store);
            }
            AmbientAction::DeferTop => {
                let id = state.suggestions[cand_indices[0]].id.clone();
                state.bus.defer_suggestion(&id);
                state.refresh(store);
            }
            AmbientAction::StagePreview(idx) => {
                if let Some(sug) = state.suggestions.get(idx).cloned() {
                    state.stage_suggestion_preview(sug, store);
                }
            }
        }
    }
    ui.add_space(6.0);
}

pub fn show_copilot_dock(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut CopilotState,
) -> CopilotOutput {
    state.repaint_ctx = Some(ui.ctx().clone());
    state.unread_count = 0;
    let mut output = CopilotOutput::None;

    let p = palette(ui.ctx());
    let mode = state.policy.config.mode;
    pane_header(
        ui,
        p.domain_copilot,
        Icon::Bot,
        "智能助手",
        Some(mode.short_label()),
        |ui| {
            if icon_only_button(ui, Icon::X, 15.0, false)
                .on_hover_text("收起 (Ctrl+J)")
                .clicked()
            {
                state.open = false;
                output = CopilotOutput::Close;
            }
            if icon_only_button(ui, Icon::RefreshCw, 15.0, false)
                .on_hover_text("刷新建议")
                .clicked()
            {
                state.refresh(store);
            }
            if state.bus.is_muted() {
                if ui.small_button("🔊").on_hover_text("取消静音").clicked() {
                    state.bus.unmute();
                    state.refresh(store);
                }
            } else if ui
                .small_button("🔇")
                .on_hover_text("静音建议 4 小时")
                .clicked()
            {
                state.bus.mute_for_hours(4);
                state.refresh(store);
            }
        },
    );
    ui.add_space(6.0);

    show_copilot_command_panel(ui, store, state, &mut output);

    ui.add_space(8.0);
    let sug_len = state.suggestions.len();
    responsive_action_row(
        ui,
        290.0,
        |ui| {
            ui.label(
                RichText::new(format!("主动建议 ({sug_len})"))
                    .strong()
                    .color(p.text),
            );
        },
        |ui| {
            if ui.small_button("重置暂缓").clicked() {
                state.bus.clear_deferred();
                state.refresh(store);
            }
            if ui.small_button("目标沙箱").clicked() {
                state.open_goal_sandbox("", store);
            }
            if ui
                .small_button("?")
                .on_hover_text(format!("查看全部 {} 条斜杠命令", SLASH_COMMANDS.len()))
                .clicked()
            {
                output = CopilotOutput::Routed(RoutedIntent::ShowHelp(
                    turna_experience::build_help_summary(),
                ));
            }
        },
    );
    ui.add_space(4.0);

    show_copilot_suggestions(ui, store, state);

    // Recent session timeline (with clickable replay), AuthorMemory summary & policy audit
    ui.add_space(8.0);
    show_copilot_timeline_panel(ui, store, state, &mut output);

    output
}

fn show_copilot_command_panel(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut CopilotState,
    output: &mut CopilotOutput,
) {
    let p = palette(ui.ctx());
    inset_panel(ui, |ui| {
        // Metrics + focus / pin bar + peripheral quick triggers
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!(
                "接受 {} · 暂缓 {} · 指令 {}",
                state.bus.metrics.suggestions_accepted,
                state.bus.metrics.suggestions_deferred,
                state.bus.metrics.commands_executed
            ));
            if let Some(ref pin) = state.bus.pinned_node {
                ui.colored_label(p.domain_copilot, format!("📌 {pin}"));
            }
        });
        ui.add_space(4.0);

        // Command / natural-language intent input box + Voice/Screenshot/OCR triggers
        let mut submit_clicked = false;
        let resp = ui.add(
            TextEdit::singleline(&mut state.intent_input)
                .hint_text("输入 /help /why /fix /goal /ocr 或自然语言...")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if primary_button(ui, Some(Icon::Zap), "执行").clicked() {
                submit_clicked = true;
            }
            if icon_only_button(ui, Icon::Image, 14.5, false)
                .on_hover_text("截取主界面交由多模态 AI 只读审校 (/screenshot)")
                .clicked()
            {
                *output = CopilotOutput::Routed(RoutedIntent::RunScreenshotSkill(String::new()));
            }
            if icon_only_button(ui, Icon::Mic, 14.5, false)
                .on_hover_text(format!(
                    "离线语音转写填入命令框（{}，绝不自动按 Enter）",
                    state.voice_status.label()
                ))
                .clicked()
            {
                *output = CopilotOutput::Routed(RoutedIntent::RunVoiceSkill);
            }
        });
        let submit =
            (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) || submit_clicked;
        if submit && !state.intent_input.trim().is_empty() {
            let text = std::mem::take(&mut state.intent_input);
            let meta = route_user_intent_meta(&text, store);
            state.memory.session.push_intent(&text);
            if text.trim_start().starts_with('/') {
                let base = text.split_whitespace().next().unwrap_or(&text);
                state
                    .memory
                    .record_slash(base, state.policy.config.flags.persist_author_memory);
            }
            state.bus.emit("intent", text);
            state.bus.metrics.commands_executed += 1;
            *output = CopilotOutput::Routed(meta.intent);
        }

        // Slash command autocomplete chips when typing `/`
        if state.intent_input.trim_start().starts_with('/') {
            let prefix = state.intent_input.trim().to_lowercase();
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for (cmd, desc) in SLASH_COMMANDS
                    .iter()
                    .filter(|(c, _)| c.to_lowercase().starts_with(&prefix) || prefix == "/")
                    .take(10)
                {
                    if ui.small_button(*cmd).on_hover_text(*desc).clicked() {
                        let base = cmd.split_whitespace().next().unwrap_or(cmd);
                        let meta = route_user_intent_meta(base, store);
                        state.intent_input.clear();
                        state
                            .memory
                            .record_slash(base, state.policy.config.flags.persist_author_memory);
                        state.bus.emit("slash", base);
                        state.bus.metrics.commands_executed += 1;
                        *output = CopilotOutput::Routed(meta.intent);
                    }
                }
            });
        }

        if let Some(ref fb) = state.last_feedback {
            ui.add_space(4.0);
            ui.colored_label(p.accent_text, fb);
        }
    });
}

fn show_copilot_suggestions(ui: &mut Ui, store: &CourseStore, state: &mut CopilotState) {
    let p = palette(ui.ctx());
    let mut defer_id: Option<String> = None;
    let mut preview_sug: Option<Suggestion> = None;

    let sug_max_h = flexible_scroll_height(ui, 130.0, 140.0);
    let sug_w_bucket = (ui.available_width() / 16.0).round() as i32;
    if state.last_sug_width_bucket != sug_w_bucket
        || state.suggestion_heights.len() != state.suggestions.len()
    {
        state.last_sug_width_bucket = sug_w_bucket;
        state.suggestion_heights = vec![84.0; state.suggestions.len()];
    }
    let is_observer = state.policy.config.mode == ExperienceMode::Observer;
    let is_muted = state.bus.is_muted();
    let suggestions = &state.suggestions;
    let selected_idx = &mut state.selected_idx;
    let sug_heights = &mut state.suggestion_heights;
    ScrollArea::vertical()
        .id_salt("copilot_suggestions_scroll")
        .max_height(sug_max_h)
        .show_viewport(ui, |ui, viewport| {
            if is_observer {
                ui.weak(
                    "当前为 Observer 模式（零主动打扰），可输入 `/mode copilot` 恢复主动建议。",
                );
            } else if is_muted {
                ui.weak("主动建议已静音，点击右上角静音按钮恢复。");
            } else if suggestions.is_empty() {
                ui.colored_label(p.success, "当前课程状态良好，暂无待处理建议。");
            } else {
                let content_top = ui.cursor().min.y;
                let spacing_y = ui.spacing().item_spacing.y;
                let overscan = 160.0_f32;
                let avail_w = ui.available_width().max(1.0);
                for (i, s) in suggestions.iter().enumerate() {
                    let est_h = sug_heights.get(i).copied().unwrap_or(84.0);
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
                    let is_sel = i == *selected_idx;
                    let badge_color = match s.priority {
                        Priority::P0 => p.danger,
                        Priority::P1 => p.warn,
                        Priority::P2 => p.domain_copilot,
                        Priority::P3 => p.text_muted,
                    };
                    let start_y = ui.cursor().min.y;
                    ui.push_id(i, |ui| {
                        accent_card(ui, badge_color, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                soft_badge(ui, &format!("{:?}", s.priority), badge_color);
                                let title_rt = if is_sel {
                                    RichText::new(&s.title).strong().color(p.accent_text)
                                } else {
                                    RichText::new(&s.title).strong().color(p.text)
                                };
                                if ui
                                    .add(egui::Label::new(title_rt).sense(egui::Sense::click()))
                                    .clicked()
                                {
                                    *selected_idx = i;
                                }
                            });
                            ui.label(RichText::new(&s.why).small().color(p.text_secondary));
                            ui.add_space(2.0);
                            ui.horizontal_wrapped(|ui| {
                                if secondary_button(ui, Some(Icon::Eye), "预览待应用").clicked()
                                {
                                    *selected_idx = i;
                                    preview_sug = Some(s.clone());
                                }
                                if ui.small_button("稍后").clicked() {
                                    defer_id = Some(s.id.clone());
                                }
                            });
                        });
                        ui.add_space(5.0);
                    });
                    let measured_h = (ui.cursor().min.y - start_y).max(32.0);
                    if let Some(slot) = sug_heights.get_mut(i) {
                        *slot = measured_h;
                    }
                }
            }
        });

    if let Some(id) = defer_id {
        state.bus.defer_suggestion(&id);
        state.refresh(store);
    }
    if let Some(sug) = preview_sug {
        state.stage_suggestion_preview(sug, store);
    }
}

fn show_copilot_timeline_panel(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut CopilotState,
    output: &mut CopilotOutput,
) {
    let p = palette(ui.ctx());
    inset_panel(ui, |ui| {
        egui::CollapsingHeader::new("🕒 会话时间线（可重放）、作者画像与策略审计")
            .id_salt("copilot_timeline")
            .default_open(false)
            .show(ui, |ui| {
                // AuthorMemory summary + clear button (cached sorted slash_frequency)
                let slash_sig = (
                    state.memory.author.slash_frequency.len(),
                    state
                        .memory
                        .author
                        .slash_frequency
                        .values()
                        .copied()
                        .fold(0u32, u32::wrapping_add),
                );
                if state.cached_slash_sig != Some(slash_sig) {
                    let mut pairs: Vec<(&String, &u32)> =
                        state.memory.author.slash_frequency.iter().collect();
                    pairs.sort_by(|a, b| b.1.cmp(a.1));
                    let joined = pairs
                        .into_iter()
                        .take(3)
                        .map(|(k, v)| format!("{k}({v})"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    state.cached_slash_summary = if joined.is_empty() {
                        "无".to_string()
                    } else {
                        joined
                    };
                    state.cached_slash_sig = Some(slash_sig);
                }
                ui.horizontal_wrapped(|ui| {
                    ui.weak(format!(
                        "👤 作者画像：高频 {} · 风格线索 {}",
                        state.cached_slash_summary,
                        state.memory.author.style_hints.len()
                    ));
                    if !state.clear_author_confirm {
                        if ui.small_button("清除画像...").clicked() {
                            state.clear_author_confirm = true;
                        }
                    } else {
                        if ui.small_button("确认清除").clicked() {
                            state.clear_author_confirm = false;
                            *output = CopilotOutput::Routed(RoutedIntent::ClearAuthorProfile);
                        }
                        if ui.small_button("取消").clicked() {
                            state.clear_author_confirm = false;
                        }
                    }
                });
                ui.separator();

                let events = state.bus.recent_events(8);
                if events.is_empty() {
                    ui.weak("暂无事件记录");
                } else {
                    for ev in events {
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(p.accent_text, format!("[{}]", ev.kind));
                            ui.weak(&ev.detail);
                            if ev.replayable
                                && !ev.action_id.is_empty()
                                && ui.small_button("↻ 重放").clicked()
                            {
                                let cmd = if ev.action_id.starts_with('/') {
                                    ev.action_id.clone()
                                } else {
                                    format!("/{}", ev.action_id)
                                };
                                let meta = route_user_intent_meta(&cmd, store);
                                *output = CopilotOutput::Routed(meta.intent);
                            }
                        });
                    }
                }
                let audits = state.policy.recent_audit(4);
                if !audits.is_empty() {
                    ui.separator();
                    for a in audits {
                        ui.weak(format!("[{}/{}] {}", a.mode, a.decision, a.action_id));
                    }
                }
            });
    });
}

/// Render the floating PreviewHost confirmation strip above the status bar with Enter/Esc gate
/// and expandable per-field diff for BOTH Suggestion previews and reversible CoursePatch previews.
pub fn show_preview_host_strip(ui: &mut Ui, state: &mut CopilotState) -> PreviewHostOutcome {
    state.repaint_ctx = Some(ui.ctx().clone());
    let p = palette(ui.ctx());
    if state.preview_busy && state.pending_preview.is_none() && state.pending_patch.is_none() {
        let mut cancel_clicked = false;
        accent_card(ui, p.warn, |ui| {
            ui.horizontal_wrapped(|ui| {
                throttled_busy_indicator(ui, p.warn);
                ui.colored_label(p.warn, "PreviewHost：技能执行中...");
                if secondary_button(ui, Some(Icon::X), "取消 (Esc)").clicked()
                    || (!ui.ctx().egui_wants_keyboard_input()
                        && ui.input(|i| i.key_pressed(Key::Escape)))
                {
                    cancel_clicked = true;
                }
            });
        });
        if cancel_clicked {
            state.preview_busy = false;
            let active_ids: Vec<String> = state.job_cancels.keys().cloned().collect();
            for jid in active_ids {
                state.cancel_job(&jid);
            }
            state.last_feedback = Some("已取消正在等待的预览任务".to_string());
        }
        return PreviewHostOutcome::None;
    }

    // 1. Reversible CoursePatch preview takes precedence (borrow without cloning TransactionSnapshot!)
    if state.pending_patch.is_some() {
        let mut apply_now = false;
        let mut dismiss = false;
        if !ui.ctx().egui_wants_keyboard_input() {
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                apply_now = true;
                dismiss = true;
            } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                dismiss = true;
            }
        }
        if let Some((ref title, _, ref patch, _)) = state.pending_patch {
            let summary_line = format!("— {}", patch.summary());
            let title_str = title.as_str();
            let diff_len = state.pending_patch_lines.len();
            let mut toggle_diff = false;
            accent_card(ui, p.accent, |ui| {
                responsive_action_row(
                    ui,
                    560.0,
                    |ui| {
                        soft_badge(ui, "PreviewHost 补丁", p.accent);
                        ui.strong(title_str);
                        ui.label(RichText::new(&summary_line).small().color(p.text_secondary));
                        if diff_len > 0 {
                            let lbl = if state.preview_diff_expanded {
                                format!("▾ 收起 Diff ({diff_len})")
                            } else {
                                format!("▸ 展开 Diff ({diff_len})")
                            };
                            if ui.small_button(lbl).clicked() {
                                toggle_diff = true;
                            }
                        }
                    },
                    |ui| {
                        if secondary_button(ui, Some(Icon::X), "取消 (Esc)").clicked() {
                            dismiss = true;
                        }
                        if primary_button(ui, Some(Icon::Check), "确认应用补丁 (Enter)").clicked()
                        {
                            apply_now = true;
                            dismiss = true;
                        }
                    },
                );
                if state.preview_diff_expanded && diff_len > 0 {
                    ui.add_space(4.0);
                    ui.separator();
                    ScrollArea::vertical()
                        .id_salt("preview_host_patch_diff_scroll")
                        .max_height(130.0)
                        .show(ui, |ui| {
                            for line in state.pending_patch_lines.iter().take(50) {
                                ui.monospace(line);
                            }
                        });
                }
            });
            if toggle_diff {
                state.preview_diff_expanded = !state.preview_diff_expanded;
            }
        }
        if dismiss {
            let taken = state.pending_patch.take();
            state.pending_patch_lines.clear();
            state.preview_diff_expanded = false;
            if apply_now {
                if let Some((title, skill_id, patch, snap)) = taken {
                    state.bus.metrics.suggestions_accepted += 1;
                    return PreviewHostOutcome::ApplyPendingPatch {
                        title,
                        skill_id,
                        patch: Box::new(patch),
                        snapshot: Box::new(snap),
                    };
                }
            }
            return PreviewHostOutcome::None;
        }
        return PreviewHostOutcome::None;
    }

    if state.pending_preview.is_none() {
        return PreviewHostOutcome::None;
    }
    let mut confirm_now = false;
    let mut dismiss = false;

    if !ui.ctx().egui_wants_keyboard_input() {
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            confirm_now = true;
            dismiss = true;
        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
            dismiss = true;
        }
    }

    if let Some(ref sug) = state.pending_preview {
        let mut toggle_diff = false;
        accent_card(ui, p.accent, |ui| {
            responsive_action_row(
                ui,
                560.0,
                |ui| {
                    soft_badge(ui, "PreviewHost", p.accent);
                    ui.strong(&sug.title);
                    ui.label(
                        RichText::new(&sug.preview_summary)
                            .small()
                            .color(p.text_secondary),
                    );
                    if !state.pending_soft_diffs.is_empty() {
                        let lbl = if state.preview_diff_expanded {
                            format!("▾ 收起 Diff ({})", state.pending_soft_diffs.len())
                        } else {
                            format!("▸ 展开 Diff ({})", state.pending_soft_diffs.len())
                        };
                        if ui.small_button(lbl).clicked() {
                            toggle_diff = true;
                        }
                    }
                },
                |ui| {
                    if secondary_button(ui, Some(Icon::X), "取消 (Esc)").clicked() {
                        dismiss = true;
                    }
                    if primary_button(ui, Some(Icon::Check), "确认应用 (Enter)").clicked() {
                        confirm_now = true;
                        dismiss = true;
                    }
                },
            );

            if state.preview_diff_expanded && !state.pending_soft_diffs.is_empty() {
                ui.add_space(4.0);
                ui.separator();
                ScrollArea::vertical()
                    .id_salt("preview_host_diff_scroll")
                    .max_height(120.0)
                    .show(ui, |ui| {
                        for d in state.pending_soft_diffs.iter().take(40) {
                            ui.horizontal_wrapped(|ui| {
                                ui.monospace(format!("[{}] {}", d.rule, d.location));
                                ui.colored_label(p.danger, format!("- {}", d.before));
                                ui.label("→");
                                ui.colored_label(p.success, format!("+ {}", d.after));
                            });
                        }
                    });
            }
        });
        if toggle_diff {
            state.preview_diff_expanded = !state.preview_diff_expanded;
        }
    }

    let mut confirmed = None;
    if dismiss {
        if let Some(sug) = state.pending_preview.take() {
            if confirm_now {
                confirmed = Some(sug.action);
            }
        }
        state.pending_soft_diffs.clear();
        state.preview_diff_expanded = false;
    }
    if let Some(act) = confirmed {
        state.bus.metrics.suggestions_accepted += 1;
        PreviewHostOutcome::ConfirmSuggestion(act)
    } else {
        PreviewHostOutcome::None
    }
}

/// Status-bar JobTray button + flyout window showing active/finished Experience OS jobs.
pub fn show_job_tray_button(ui: &mut Ui, state: &mut CopilotState) {
    let active = state.bus.active_jobs_count();
    let total = state.bus.jobs.len();
    let label = if active > 0 {
        format!("⚙ 任务 ({active}/{total})")
    } else if total > 0 {
        format!("⚙ 任务 ({total})")
    } else {
        "⚙ 任务".to_string()
    };
    if ui
        .small_button(label)
        .on_hover_text("查看后台任务队列、进度与协同取消")
        .clicked()
    {
        state.job_tray_open = !state.job_tray_open;
    }
}

pub fn show_job_tray_window(ctx: &egui::Context, state: &mut CopilotState) -> Option<String> {
    if !state.job_tray_open {
        return None;
    }
    let mut open = state.job_tray_open;
    let mut jump_node: Option<String> = None;
    responsive_window("后台任务托盘", ctx, [480.0, 280.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            let p = palette(ui.ctx());
            let active_jobs = state.bus.active_jobs_count();
            let total_jobs = state.bus.jobs.len();
            responsive_action_row(
                ui,
                300.0,
                |ui| {
                    ui.strong(format!("运行中 {active_jobs} · 总计 {total_jobs}"));
                },
                |ui| {
                    if ui.small_button("清空已完成").clicked() {
                        state.bus.clear_finished_jobs();
                    }
                },
            );
            ui.add_space(4.0);
            if state.bus.jobs.is_empty() {
                ui.weak("当前无后台任务。");
            } else {
                let mut cancel_id = None;
                let jw_bucket = (ui.available_width() / 16.0).round() as i32;
                if state.last_job_width_bucket != jw_bucket
                    || state.job_heights.len() != state.bus.jobs.len()
                {
                    state.last_job_width_bucket = jw_bucket;
                    state.job_heights = vec![54.0; state.bus.jobs.len()];
                }
                let jobs = &state.bus.jobs;
                let job_heights = &mut state.job_heights;
                ScrollArea::vertical()
                    .id_salt("job_tray_scroll")
                    .show_viewport(ui, |ui, viewport| {
                        let content_top = ui.cursor().min.y;
                        let spacing_y = ui.spacing().item_spacing.y;
                        let overscan = 120.0_f32;
                        let avail_w = ui.available_width().max(1.0);
                        for (j_idx, job) in jobs.iter().enumerate() {
                            let est_h = job_heights.get(j_idx).copied().unwrap_or(54.0);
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
                            let col = if job.failed {
                                p.danger
                            } else if job.done {
                                p.success
                            } else {
                                p.accent_text
                            };
                            let start_y = ui.cursor().min.y;
                            ui.push_id(j_idx, |ui| {
                                accent_card(ui, col, |ui| {
                                    responsive_action_row(
                                        ui,
                                        320.0,
                                        |ui| {
                                            ui.colored_label(
                                                col,
                                                RichText::new(&job.label).strong(),
                                            );
                                            if let Some(eta) = job.eta_hint() {
                                                ui.weak(eta);
                                            }
                                        },
                                        |ui| {
                                            if !job.done
                                                && job.cancellable
                                                && !job.cancel_requested
                                                && ui.small_button("取消").clicked()
                                            {
                                                cancel_id = Some(job.id.clone());
                                            }
                                            if let Some(ref tn) = job.target_node {
                                                if ui.small_button("定位").clicked() {
                                                    jump_node = Some(tn.clone());
                                                }
                                            }
                                            ui.weak(&job.status);
                                        },
                                    );
                                    if let Some(prog) = job.progress {
                                        ui.add(egui::ProgressBar::new(prog).desired_height(6.0));
                                    }
                                });
                                ui.add_space(4.0);
                            });
                            let measured_h = (ui.cursor().min.y - start_y).max(28.0);
                            if let Some(slot) = job_heights.get_mut(j_idx) {
                                *slot = measured_h;
                            }
                        }
                    });
                if let Some(cid) = cancel_id {
                    state.cancel_job(&cid);
                }
            }
        });
    state.job_tray_open = open;
    jump_node
}

/// Goal Sandbox Planning & Checklist Merge modal with ConflictGuard + Async AI option.
pub fn show_goal_sandbox_dialog(
    ctx: &egui::Context,
    state: &mut CopilotState,
    store: &mut CourseStore,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
    today_spend_usd: f64,
) -> Option<String> {
    if !state.goal_modal_open {
        return None;
    }
    let mut applied_msg = None;
    let mut open = state.goal_modal_open;
    let mut close_after = false;

    responsive_window("Goal 目标规划与课程沙箱预演", ctx, [680.0, 500.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            let p_goal = palette(ui.ctx());
            let mut trigger_async_sandbox = false;
            let mut trigger_expand_goal: Option<String> = None;
            if let Some(ref mut plan) = state.goal_plan {
                ui.strong(format!("目标：{}", plan.goal_text));
                ui.weak(format!(
                    "最多同时勾选 {MAX_GOAL_STEPS} 步；支持冲突指纹防并发覆盖。"
                ));
                ui.separator();
                let selected_cnt = plan.steps.iter().filter(|s| s.selected).count();
                ScrollArea::vertical()
                    .id_salt("goal_steps_scroll")
                    .max_height(flexible_scroll_height(ui, 220.0, 110.0))
                    .show(ui, |ui| {
                        for step in &mut plan.steps {
                            ui.horizontal_wrapped(|ui| {
                                let prev = step.selected;
                                ui.add_enabled(
                                    prev || selected_cnt < MAX_GOAL_STEPS,
                                    egui::Checkbox::new(&mut step.selected, &step.title),
                                );
                                soft_badge(ui, &step.badge, p_goal.accent_text);
                                if !step.depends_on.is_empty() {
                                    ui.weak(format!("依赖: {}", step.depends_on.join(", ")));
                                }
                            });
                            ui.weak(format!("   {}", step.description));
                        }
                    });
                ui.add_space(6.0);
                let allow_goal_ai = state.policy.config.flags.allow_goal_ai;
                let goal_running = state.goal_running;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!goal_running, egui::Button::new("🧪 快速确定性沙箱预演"))
                        .clicked()
                    {
                        state.goal_error = None;
                        if let Err(lock_err) =
                            state
                                .conflict_guard
                                .acquire("goal.sandbox", "goal", &store.bundle)
                        {
                            state.goal_error = Some(lock_err);
                        } else {
                            let preview = run_goal_in_sandbox(store, plan);
                            state.goal_sandbox = Some(preview);
                        }
                    }
                    if ui
                        .add_enabled(
                            !goal_running && allow_goal_ai,
                            egui::Button::new("✨ 异步沙箱预演（含 AI 生成）"),
                        )
                        .clicked()
                    {
                        trigger_async_sandbox = true;
                    }
                    if ui
                        .add_enabled(
                            !goal_running && allow_goal_ai,
                            egui::Button::new("🧭 AI 扩展步骤 (/goal-expand)"),
                        )
                        .clicked()
                    {
                        trigger_expand_goal = Some(plan.goal_text.clone());
                    }
                    if goal_running {
                        throttled_busy_indicator(ui, p_goal.accent);
                        ui.weak("沙箱推演中...");
                    }
                });
            }
            if trigger_async_sandbox {
                if let Err(lock_err) =
                    state
                        .conflict_guard
                        .acquire("goal.sandbox", "goal", &store.bundle)
                {
                    state.goal_error = Some(lock_err);
                } else if let Some(plan_clone) = state.goal_plan.clone() {
                    state.goal_error = None;
                    state.goal_running = true;
                    let job_id = state.next_job_id("skill.goal");
                    state.register_non_cancellable_job(&job_id, "Goal 异步沙箱预演", None);
                    let store_clone = store.snapshot_without_history();
                    let client = Arc::clone(ai_client);
                    let cfg = ai_cfg.clone();
                    let tx = state.bg_tx.clone();
                    let repaint = ctx.clone();
                    rt.spawn(async move {
                        let preview = run_goal_in_sandbox_async(
                            &store_clone,
                            &plan_clone,
                            Some(&client),
                            Some(&cfg),
                        )
                        .await;
                        let _ = tx.send(CopilotBgEvent::GoalSandboxDone { job_id, preview });
                        repaint.request_repaint();
                    });
                }
            } else if let Some(gtxt) = trigger_expand_goal {
                state.repaint_ctx = Some(ctx.clone());
                state.start_goal_expand_llm(gtxt, store, Arc::clone(ai_client), ai_cfg.clone(), rt);
            }

            if let Some(ref err) = state.goal_error {
                ui.colored_label(DANGER_RED, err);
            }

            if let Some(ref mut preview) = state.goal_sandbox {
                ui.separator();
                ui.colored_label(BRAND_TEAL, RichText::new(&preview.summary).strong());
                if !preview.step_outcomes.is_empty() {
                    while preview.selected_steps.len() < preview.step_outcomes.len() {
                        preview.selected_steps.push(true);
                    }
                    ui.weak("勾选要合并的步骤（支持仅合并子集，单步 Ctrl+Z 撤销）：");
                    for (idx, out) in preview.step_outcomes.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add_enabled(
                                out.applied,
                                egui::Checkbox::new(
                                    &mut preview.selected_steps[idx],
                                    format!("{} [{}]", out.title, out.badge),
                                ),
                            );
                            if !out.depends_on.is_empty() {
                                ui.weak(format!("依赖: {}", out.depends_on.join(", ")));
                            }
                        });
                    }
                }
                ScrollArea::vertical()
                    .id_salt("goal_sandbox_diff_scroll")
                    .max_height(120.0)
                    .show(ui, |ui| {
                        for e in preview.diff.entries.iter().take(40) {
                            ui.label(format!("[{}] {} — {}", e.category, e.label, e.detail));
                        }
                    });
                ui.add_space(6.0);
                let selected_ids: Vec<String> = preview
                    .step_outcomes
                    .iter()
                    .enumerate()
                    .filter(|(i, o)| {
                        o.applied && preview.selected_steps.get(*i).copied().unwrap_or(true)
                    })
                    .map(|(_, o)| o.step_id.clone())
                    .collect();
                if ui
                    .add_enabled(
                        !selected_ids.is_empty() || preview.step_outcomes.is_empty(),
                        egui::Button::new(format!(
                            "✅ 确认合并已选步骤 ({} 步，支持 Undo)",
                            selected_ids.len()
                        )),
                    )
                    .clicked()
                {
                    let gate = state
                        .policy
                        .evaluate("goal.merge", false, true, today_spend_usd);
                    let gate_res = match gate {
                        PolicyDecision::Deny(msg) => Err(msg),
                        PolicyDecision::AutoApply(tok) => {
                            let _ = state.policy.consume_token(&tok);
                            Ok(())
                        }
                        PolicyDecision::Allow | PolicyDecision::ConfirmRequired(_) => Ok(()),
                    };
                    let guard_res = gate_res.and_then(|()| {
                        state
                            .conflict_guard
                            .verify_unchanged("goal.sandbox", &store.bundle)
                    });
                    let res = guard_res.and_then(|()| {
                        if !preview.step_outcomes.is_empty() {
                            apply_goal_subset(store, preview, &selected_ids).map(|n| {
                                format!("已合并 Goal 沙箱 {n} 个步骤：{}", preview.summary)
                            })
                        } else {
                            preview.verify_no_conflict(&store.bundle).map(|()| {
                                store.push_undo();
                                store.bundle = preview.candidate_bundle.clone();
                                format!("已合并 Goal 沙箱结果：{}", preview.summary)
                            })
                        }
                    });
                    match res {
                        Ok(msg) => {
                            state.bus.push_timeline_entry(
                                "goal.merge",
                                &msg,
                                "goal.merge",
                                "",
                                "Ctrl+Z 可撤销",
                                false,
                            );
                            applied_msg = Some(msg);
                            close_after = true;
                        }
                        Err(conflict) => {
                            state.goal_error = Some(conflict);
                        }
                    }
                }
            }
        });

    if close_after || !open {
        state.conflict_guard.release("goal.sandbox", "goal");
    }
    if close_after {
        state.goal_modal_open = false;
        state.goal_sandbox = None;
    } else {
        state.goal_modal_open = open;
    }
    applied_msg
}

/// Read-only modal for Screenshot AI review & OCR results.
pub fn show_experience_review_modals(
    ctx: &egui::Context,
    state: &mut CopilotState,
    store: &mut CourseStore,
    current_section_id: Option<&str>,
) -> Option<String> {
    let mut status_msg = None;

    state.repaint_ctx = Some(ctx.clone());
    let mut close_review = false;
    if let Some(ref body) = state.review_modal_body {
        let mut open = true;
        egui::Window::new(state.review_modal_title.as_str())
            .open(&mut open)
            .default_size([560.0, 380.0])
            .resizable(true)
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .id_salt("exp_review_modal_scroll")
                    .show(ui, |ui| {
                        let mut ro: &str = body.as_str();
                        ui.add(
                            TextEdit::multiline(&mut ro)
                                .desired_width(f32::INFINITY)
                                .desired_rows(16),
                        );
                    });
                ui.horizontal(|ui| {
                    if ui.button("📋 复制内容").clicked() {
                        ui.ctx().copy_text(body.clone());
                        status_msg = Some("已复制审校/OCR 内容到剪贴板".to_string());
                    }
                });
            });
        if !open {
            close_review = true;
        }
    }
    if close_review {
        state.review_modal_body = None;
    }

    if state.outline_modal_open {
        let mut open = state.outline_modal_open;
        let mut close_now = false;
        egui::Window::new("📝 粘贴大纲生成 Unit / Lesson 课壳 (零 LLM)")
            .open(&mut open)
            .default_size([520.0, 360.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.weak("示例：顶级 `- 单元名` 或 `## 单元名`，缩进 `  - 课时名` 或 `### 课时名`");
                ui.add(
                    TextEdit::multiline(&mut state.outline_text)
                        .desired_rows(10)
                        .desired_width(f32::INFINITY)
                        .hint_text("- 第一单元：问候\n  - 你好与再见\n  - 询问姓名"),
                );
                ui.horizontal(|ui| {
                    if primary_button(ui, Some(Icon::Check), "生成课壳 (支持 Undo)").clicked()
                    {
                        let target_sec = current_section_id
                            .map(str::to_string)
                            .or_else(|| store.bundle.sections.first().map(|s| s.id.clone()));
                        if let Some(sid) = target_sec {
                            match turna_experience::apply_outline_to_section(
                                store,
                                &sid,
                                &state.outline_text,
                            ) {
                                Ok((u_cnt, l_cnt)) => {
                                    status_msg = Some(format!(
                                        "已按大纲生成 {u_cnt} 个单元、{l_cnt} 节课时（支持 Undo）"
                                    ));
                                    state.outline_text.clear();
                                    close_now = true;
                                }
                                Err(e) => {
                                    state.last_feedback = Some(e);
                                }
                            }
                        } else {
                            state.last_feedback =
                                Some("当前课程暂无章节，无法应用大纲".to_string());
                        }
                    }
                    if ui.button("取消").clicked() {
                        close_now = true;
                    }
                });
            });
        state.outline_modal_open = if close_now { false } else { open };
    }

    status_msg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{apply_theme, ThemeMode};

    #[test]
    fn course_epoch_cancels_and_drops_stale_job_results() {
        let mut state = CopilotState::default();
        let old_job = state.next_job_id("skill.demo");
        let flag = state.register_cancellable_job(&old_job, "旧课程任务", None);
        state.set_course_epoch(1);
        assert!(
            flag.load(std::sync::atomic::Ordering::Relaxed),
            "old course jobs must be cancelled"
        );
        assert!(
            state.is_stale_job(&old_job),
            "late event from the old course must be dropped"
        );
        let new_job = state.next_job_id("skill.demo");
        state.register_non_cancellable_job(&new_job, "新课程任务", None);
        assert_ne!(old_job, new_job);
        assert!(
            !state.is_stale_job(&new_job),
            "fresh job in current course must be accepted"
        );
    }

    #[test]
    fn copilot_dock_width_does_not_grow_across_frames() {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        apply_theme(&ctx, ThemeMode::Dark);
        let store = CourseStore::new();
        let mut state = CopilotState {
            open: true,
            ..Default::default()
        };

        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        let mut widths = Vec::new();
        for _ in 0..15 {
            let mut panel_w = 0.0_f32;
            let mut out = ctx.run_ui(raw_input.clone(), |ui| {
                let resp = egui::Panel::right("copilot_dock_test")
                    .default_size(300.0)
                    .min_size(240.0)
                    .show(ui, |ui| {
                        let _ = show_copilot_dock(ui, &store, &mut state);
                    });
                panel_w = resp.response.rect.width();
            });
            out.textures_delta.clear();
            widths.push(panel_w);
        }

        let settled = widths[2];
        let final_w = *widths.last().unwrap();
        assert!(
            (final_w - settled).abs() < 1.0,
            "Copilot panel width drifted from {settled} to {final_w} across frames: {widths:?}"
        );
        assert!(
            final_w < 400.0,
            "Copilot panel expanded unexpectedly to {final_w}: {widths:?}"
        );
    }
}
