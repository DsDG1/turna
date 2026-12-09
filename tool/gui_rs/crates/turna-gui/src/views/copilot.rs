//! Right-side Copilot Dock (`Ctrl+J`), 3-item Ambient Banner, floating PreviewHost strip
//! (Enter/Esc gate + expandable per-field diff + cancel), Status-bar JobTray flyout,
//! Goal Sandbox Merge modal (ConflictGuard + async AI), and Screenshot/OCR/Voice modals.
//!
//! Mirrors `tool/gui/src/widgets/{experience_dock.py, ambient_banner.py, preview_host.py, goal_merge_dialog.py, job_tray.py}`.

use std::sync::{mpsc, Arc};

use egui::{Color32, Key, RichText, ScrollArea, TextEdit, Ui};
use tokio::runtime::Runtime;
use turna_ai::{AiClient, AiConfig};
use turna_course_core::CourseStore;
use turna_experience::{
    active_suggestion_id_set, build_goal_plan, compute_proactive_suggestions_with_ctx,
    preview_soft_autopilot_items, route_user_intent_meta, run_goal_in_sandbox,
    run_goal_in_sandbox_async, run_ocr_skill, run_screenshot_skill, run_voice_skill, ContextBus,
    ExperienceMode, GoalPlan, GoalSandboxPreview, MemoryStore, PolicyEngine, Priority,
    RoutedIntent, SoftFixPreview, Suggestion, SuggestionAction, SuggestionContext, VoiceStatus,
    MAX_GOAL_STEPS, SLASH_COMMANDS,
};

use crate::icons::Icon;
use crate::theme::{palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::ui_kit::{
    icon_only_button, inset_panel, pill_badge, primary_button, secondary_button,
};

#[allow(clippy::large_enum_variant, clippy::enum_variant_names)]
pub enum CopilotBgEvent {
    VoiceDone(turna_experience::VoiceCaptureResult),
    OcrDone(turna_experience::OcrResult),
    ScreenshotReviewDone(Result<String, String>),
    GoalSandboxDone(GoalSandboxPreview),
}

pub struct CopilotState {
    pub open: bool,
    pub bus: ContextBus,
    pub policy: PolicyEngine,
    pub memory: MemoryStore,
    pub suggestion_ctx: SuggestionContext,
    pub suggestions: Vec<Suggestion>,
    pub selected_idx: usize,
    pub unread_count: usize,
    pub intent_input: String,
    pub pending_preview: Option<Suggestion>,
    pub pending_soft_diffs: Vec<SoftFixPreview>,
    pub preview_diff_expanded: bool,
    pub preview_busy: bool,
    pub last_feedback: Option<String>,
    pub ambient_enabled: bool,

    // Voice & Screenshot & OCR peripheral state
    pub voice_status: VoiceStatus,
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

    bg_tx: mpsc::Sender<CopilotBgEvent>,
    bg_rx: mpsc::Receiver<CopilotBgEvent>,
}

impl Default for CopilotState {
    fn default() -> Self {
        let (bg_tx, bg_rx) = mpsc::channel();
        Self {
            open: false,
            bus: ContextBus::default(),
            policy: PolicyEngine::default(),
            memory: MemoryStore::default(),
            suggestion_ctx: SuggestionContext::default(),
            suggestions: Vec::new(),
            selected_idx: 0,
            unread_count: 0,
            intent_input: String::new(),
            pending_preview: None,
            pending_soft_diffs: Vec::new(),
            preview_diff_expanded: false,
            preview_busy: false,
            last_feedback: None,
            ambient_enabled: true,
            voice_status: VoiceStatus::Idle,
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
        }
    }
}

impl CopilotState {
    pub fn refresh(&mut self, store: &CourseStore) {
        let active_ids = active_suggestion_id_set(store, &self.policy, &self.suggestion_ctx);
        self.bus.purge_resolved(&active_ids);
        self.suggestions =
            compute_proactive_suggestions_with_ctx(store, &self.bus, &self.policy, &self.suggestion_ctx);
        if self.selected_idx >= self.suggestions.len() && !self.suggestions.is_empty() {
            self.selected_idx = self.suggestions.len() - 1;
        }
        if self.open {
            self.unread_count = 0;
        } else {
            self.unread_count = self.suggestions.len();
        }
    }

    pub fn poll_bg_events(&mut self) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                CopilotBgEvent::VoiceDone(res) => {
                    self.voice_status = res.status;
                    self.bus.finish_job("skill.voice", res.status.label());
                    if !res.transcript.is_empty() {
                        // NEVER auto-submit Enter: place transcript into input for human confirmation
                        self.intent_input = res.transcript;
                        self.bus.record_skill_success("voice.capture");
                    } else if res.status == VoiceStatus::Error {
                        self.bus.record_skill_failure("voice.capture");
                    }
                    self.last_feedback = Some(format!("🎙 {}", res.message));
                }
                CopilotBgEvent::OcrDone(res) => {
                    if res.ok {
                        self.bus.finish_job("skill.ocr", "OCR 完成");
                        self.bus.record_skill_success("ocr.local");
                        self.review_modal_title = format!("📄 离线 OCR 识别结果 ({})", res.engine);
                        self.review_modal_body = Some(if res.text.is_empty() {
                            "（未识别出文字）".to_string()
                        } else {
                            res.text
                        });
                    } else {
                        let err = res.error.unwrap_or_else(|| "OCR 失败".to_string());
                        self.bus.fail_job("skill.ocr", &err);
                        self.bus.record_skill_failure("ocr.local");
                        self.last_feedback = Some(format!("⚠ OCR 失败：{err}"));
                    }
                }
                CopilotBgEvent::ScreenshotReviewDone(res) => {
                    self.preview_busy = false;
                    match res {
                        Ok(report) => {
                            self.bus.finish_job("skill.screenshot", "审校完成");
                            self.bus.record_skill_success("screenshot.review");
                            self.review_modal_title = "📷 界面多模态只读审校报告".to_string();
                            self.review_modal_body = Some(report);
                        }
                        Err(e) => {
                            self.bus.fail_job("skill.screenshot", &e);
                            self.bus.record_skill_failure("screenshot.review");
                            self.last_feedback = Some(format!("⚠ 截图审校失败：{e}"));
                        }
                    }
                }
                CopilotBgEvent::GoalSandboxDone(preview) => {
                    self.goal_running = false;
                    self.bus.finish_job("skill.goal", &preview.summary);
                    self.goal_sandbox = Some(preview);
                }
            }
        }
    }

    pub fn start_voice_capture(&mut self, whisper_cli: String) {
        if let Err(e) = self.bus.allow_skill_call("voice.capture") {
            self.last_feedback = Some(e);
            return;
        }
        self.voice_status = VoiceStatus::Listening;
        self.bus.register_job("skill.voice", "离线语音识别 (5s)");
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let cli = if whisper_cli.trim().is_empty() {
                None
            } else {
                Some(whisper_cli.as_str())
            };
            let res = run_voice_skill(cli, "zh");
            let _ = tx.send(CopilotBgEvent::VoiceDone(res));
        });
    }

    pub fn start_ocr_file(&mut self, path: std::path::PathBuf) {
        if let Err(e) = self.bus.allow_skill_call("ocr.local") {
            self.last_feedback = Some(e);
            return;
        }
        self.bus.register_job("skill.ocr", "本地 Tesseract OCR");
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res = run_ocr_skill(&path, "chi_sim+eng+tur");
            let _ = tx.send(CopilotBgEvent::OcrDone(res));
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
        self.bus.register_job("skill.screenshot", "多模态界面审校");
        let tx = self.bg_tx.clone();
        rt.spawn(async move {
            let res = run_screenshot_skill(&ai_client, &ai_cfg, width, height, &rgba, &question)
                .await;
            let _ = tx.send(CopilotBgEvent::ScreenshotReviewDone(res));
        });
    }

    pub fn open_soft_autopilot_preview(&mut self, store: &CourseStore) {
        let (summary, diffs) = preview_soft_autopilot_items(&store.bundle);
        self.pending_soft_diffs = diffs;
        self.preview_diff_expanded = true;
        self.pending_preview = Some(Suggestion {
            id: "preview-soft-autopilot".to_string(),
            priority: Priority::P2,
            title: format!("Soft Autopilot 卫生规范化（{} 处变更）", summary.total_changes()),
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
        self.goal_plan = Some(build_goal_plan(goal_text, store));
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
    if !state.ambient_enabled
        || state.bus.is_muted()
        || state.policy.config.mode == ExperienceMode::Observer
    {
        return;
    }
    let candidates: Vec<Suggestion> = state
        .suggestions
        .iter()
        .filter(|s| matches!(s.priority, Priority::P0 | Priority::P1 | Priority::P2))
        .take(3)
        .cloned()
        .collect();
    let Some(top) = candidates.first().cloned() else {
        return;
    };

    let p = palette(ui.ctx());
    let (bg, col) = match top.priority {
        Priority::P0 => (p.danger_subtle, p.danger),
        Priority::P1 => (p.warn_subtle, p.warn),
        _ => (p.bg_elevated, BRAND_TEAL),
    };
    let mut deferred_any = false;

    egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, col))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                pill_badge(ui, &format!("{:?}", top.priority), col, Color32::WHITE);
                ui.strong(&top.title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.menu_button("静音 ▾", |ui| {
                        if ui.button("静音 4 小时").clicked() {
                            state.bus.mute_for_hours(4);
                            ui.close_menu();
                        }
                        if ui.button("今日静音").clicked() {
                            state.bus.mute_until_end_of_day();
                            ui.close_menu();
                        }
                        if ui.button("永久静音").clicked() {
                            state.bus.mute_permanently();
                            ui.close_menu();
                        }
                    });
                    if ui
                        .small_button("✕")
                        .on_hover_text("不再提醒此项（归档）")
                        .clicked()
                    {
                        state.bus.archive_suggestion(&top.id);
                        state.memory.session.push_rejected(&top.id);
                        deferred_any = true;
                    }
                    let next_mins = match state.bus.defer_count(&top.id) {
                        0 => "15m",
                        1 => "30m",
                        2 => "60m",
                        _ => "归档",
                    };
                    if ui
                        .small_button(format!("稍后 ({next_mins})"))
                        .on_hover_text("升级退避暂缓：15m → 30m → 60m → 永久归档")
                        .clicked()
                    {
                        state.bus.defer_suggestion(&top.id);
                        deferred_any = true;
                    }
                    if secondary_button(ui, Some(Icon::Eye), "预览待应用").clicked() {
                        state.stage_suggestion_preview(top.clone(), store);
                    }
                });
            });

            // Up to 2 collapsed pills for secondary queue items
            if candidates.len() > 1 {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.weak("排队建议：");
                    for extra in candidates.iter().skip(1) {
                        if ui
                            .small_button(format!("[{:?}] {}", extra.priority, extra.title))
                            .on_hover_text(&extra.why)
                            .clicked()
                        {
                            state.stage_suggestion_preview(extra.clone(), store);
                        }
                    }
                });
            }
        });

    if deferred_any {
        state.refresh(store);
    }
    ui.add_space(6.0);
}

pub fn show_copilot_dock(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut CopilotState,
) -> CopilotOutput {
    state.unread_count = 0;
    let mut output = CopilotOutput::None;

    let p = palette(ui.ctx());
    inset_panel(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(Icon::Bot.widget(18.0, p.accent_text));
            ui.heading("助手");
            let mode = state.policy.config.mode;
            let mode_col = match mode {
                ExperienceMode::Observer => ui.visuals().weak_text_color(),
                ExperienceMode::Copilot => BRAND_TEAL,
                ExperienceMode::Active => SUCCESS_GREEN,
                ExperienceMode::Immersive => WARN_AMBER,
            };
            pill_badge(ui, mode.short_label(), mode_col, Color32::WHITE);

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                } else if ui.small_button("🔇").on_hover_text("静音建议 4 小时").clicked() {
                    state.bus.mute_for_hours(4);
                    state.refresh(store);
                }
            });
        });

        // Metrics + focus / pin bar + peripheral quick triggers
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!(
                "接受 {} · 暂缓 {} · 指令 {}",
                state.bus.metrics.suggestions_accepted,
                state.bus.metrics.suggestions_deferred,
                state.bus.metrics.commands_executed
            ));
            if let Some(ref pin) = state.bus.pinned_node {
                ui.colored_label(BRAND_TEAL, format!("📌 {pin}"));
            }
        });
        ui.add_space(4.0);

        // Command / natural-language intent input box + Voice/Screenshot/OCR triggers
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let btn_clicked = ui.button("执行").clicked();
                if ui
                    .small_button("📷")
                    .on_hover_text("截取主界面交由多模态 AI 只读审校 (/screenshot)")
                    .clicked()
                {
                    output = CopilotOutput::Routed(RoutedIntent::RunScreenshotSkill(String::new()));
                }
                if ui
                    .small_button("🎙")
                    .on_hover_text(format!(
                        "离线语音转写填入命令框（{}，绝不自动按 Enter）",
                        state.voice_status.label()
                    ))
                    .clicked()
                {
                    output = CopilotOutput::Routed(RoutedIntent::RunVoiceSkill);
                }
                let resp = ui.add(
                    TextEdit::singleline(&mut state.intent_input)
                        .hint_text("输入 /help /why /fix /goal /ocr 或自然语言...")
                        .desired_width(f32::INFINITY),
                );
                let submit =
                    (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) || btn_clicked;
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
                    output = CopilotOutput::Routed(meta.intent);
                }
            });
        });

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
                        output = CopilotOutput::Routed(meta.intent);
                    }
                }
            });
        }

        if let Some(ref fb) = state.last_feedback {
            ui.add_space(4.0);
            ui.colored_label(p.accent_text, fb);
        }
    });

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("主动建议 ({})", state.suggestions.len()))
                .strong()
                .color(p.accent_text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("重置暂缓").clicked() {
                state.bus.clear_deferred();
                state.refresh(store);
            }
            if ui.small_button("🎯 目标沙箱").clicked() {
                state.open_goal_sandbox("", store);
            }
            if ui.small_button("?").on_hover_text("查看全部 49 条斜杠命令").clicked() {
                output = CopilotOutput::Routed(RoutedIntent::ShowHelp(
                    turna_experience::build_help_summary(),
                ));
            }
        });
    });
    ui.add_space(4.0);

    let mut defer_id: Option<String> = None;
    let mut preview_sug: Option<Suggestion> = None;

    ScrollArea::vertical()
        .id_salt("copilot_suggestions_scroll")
        .max_height(320.0)
        .show(ui, |ui| {
            if state.policy.config.mode == ExperienceMode::Observer {
                ui.weak("👁 当前为 Observer 模式（零主动打扰），可输入 `/mode copilot` 恢复主动建议。");
            } else if state.bus.is_muted() {
                ui.weak("🔇 主动建议已静音，点击右上角 🔊 恢复。");
            } else if state.suggestions.is_empty() {
                ui.colored_label(SUCCESS_GREEN, "✨ 当前课程状态良好，暂无待处理建议！");
            } else {
                for (i, s) in state.suggestions.iter().enumerate() {
                    let is_sel = i == state.selected_idx;
                    let badge_color = match s.priority {
                        Priority::P0 => DANGER_RED,
                        Priority::P1 => WARN_AMBER,
                        Priority::P2 => BRAND_TEAL,
                        Priority::P3 => ui.visuals().weak_text_color(),
                    };
                    let frame = egui::Frame::new()
                        .fill(if is_sel { p.bg_elevated } else { p.bg_surface })
                        .stroke(egui::Stroke::new(
                            if is_sel { 1.5_f32 } else { 1.0_f32 },
                            if is_sel { p.accent } else { p.border_subtle },
                        ))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(10));
                    frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                badge_color,
                                RichText::new(format!("[{:?}]", s.priority)).strong(),
                            );
                            if ui
                                .add(
                                    egui::Label::new(RichText::new(&s.title).strong())
                                        .sense(egui::Sense::click()),
                                )
                                .clicked()
                            {
                                state.selected_idx = i;
                            }
                        });
                        ui.weak(&s.why);
                        ui.horizontal(|ui| {
                            if ui.small_button("👁 预览待应用").clicked() {
                                state.selected_idx = i;
                                preview_sug = Some(s.clone());
                            }
                            if ui.small_button("稍后").clicked() {
                                defer_id = Some(s.id.clone());
                            }
                        });
                    });
                    ui.add_space(4.0);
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

    // Recent session timeline & policy audit
    ui.add_space(8.0);
    inset_panel(ui, |ui| {
        egui::CollapsingHeader::new("🕒 最近会话与策略审计")
            .id_salt("copilot_timeline")
            .default_open(false)
            .show(ui, |ui| {
                let events = state.bus.recent_events(6);
                if events.is_empty() {
                    ui.weak("暂无事件记录");
                } else {
                    for ev in events {
                        ui.horizontal(|ui| {
                            ui.colored_label(p.accent_text, format!("[{}]", ev.kind));
                            ui.weak(&ev.detail);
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

    output
}

/// Render the floating PreviewHost confirmation strip above the status bar with Enter/Esc gate
/// and expandable per-field diff for Soft Autopilot / Patch previews.
pub fn show_preview_host_strip(ui: &mut Ui, state: &mut CopilotState) -> Option<SuggestionAction> {
    if state.preview_busy && state.pending_preview.is_none() {
        let mut cancel_clicked = false;
        egui::Frame::group(ui.style())
            .stroke(egui::Stroke::new(1.5_f32, WARN_AMBER))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.colored_label(WARN_AMBER, "⏳ PreviewHost：技能执行中...");
                    if ui.small_button("✕ 取消 (Esc)").clicked()
                        || (!ui.ctx().wants_keyboard_input()
                            && ui.input(|i| i.key_pressed(Key::Escape)))
                    {
                        cancel_clicked = true;
                    }
                });
            });
        if cancel_clicked {
            state.preview_busy = false;
            state.last_feedback = Some("已取消正在等待的预览任务".to_string());
        }
        return None;
    }

    let sug = state.pending_preview.clone()?;
    let mut confirmed = None;
    let mut dismiss = false;

    if !ui.ctx().wants_keyboard_input() {
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            confirmed = Some(sug.action.clone());
            dismiss = true;
        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
            dismiss = true;
        }
    }

    egui::Frame::group(ui.style())
        .stroke(egui::Stroke::new(1.5_f32, BRAND_TEAL))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(BRAND_TEAL, RichText::new("👁 PreviewHost 待应用：").strong());
                ui.strong(&sug.title);
                ui.weak("—");
                ui.label(&sug.preview_summary);
                if !state.pending_soft_diffs.is_empty() {
                    let lbl = if state.preview_diff_expanded {
                        format!("▾ 收起逐字段 Diff ({})", state.pending_soft_diffs.len())
                    } else {
                        format!("▸ 展开逐字段 Diff ({})", state.pending_soft_diffs.len())
                    };
                    if ui.small_button(lbl).clicked() {
                        state.preview_diff_expanded = !state.preview_diff_expanded;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("✕ 取消 (Esc)").clicked() {
                        dismiss = true;
                    }
                    if primary_button(ui, Some(Icon::Check), "确认应用 (Enter)").clicked() {
                        confirmed = Some(sug.action.clone());
                        dismiss = true;
                    }
                });
            });

            if state.preview_diff_expanded && !state.pending_soft_diffs.is_empty() {
                ui.separator();
                ScrollArea::vertical()
                    .id_salt("preview_host_diff_scroll")
                    .max_height(120.0)
                    .show(ui, |ui| {
                        for d in state.pending_soft_diffs.iter().take(40) {
                            ui.horizontal_wrapped(|ui| {
                                ui.monospace(format!("[{}] {}", d.rule, d.location));
                                ui.colored_label(DANGER_RED, format!("- {}", d.before));
                                ui.label("→");
                                ui.colored_label(SUCCESS_GREEN, format!("+ {}", d.after));
                            });
                        }
                    });
            }
        });

    if dismiss {
        state.pending_preview = None;
        state.pending_soft_diffs.clear();
        state.preview_diff_expanded = false;
    }
    if confirmed.is_some() {
        state.bus.metrics.suggestions_accepted += 1;
    }
    confirmed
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

pub fn show_job_tray_window(ctx: &egui::Context, state: &mut CopilotState) {
    if !state.job_tray_open {
        return;
    }
    let mut open = state.job_tray_open;
    egui::Window::new("⚙ 后台任务托盘 (JobTray)")
        .open(&mut open)
        .default_size([440.0, 260.0])
        .resizable(true)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong(format!(
                    "运行中 {} · 总计 {}",
                    state.bus.active_jobs_count(),
                    state.bus.jobs.len()
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("清空已完成").clicked() {
                        state.bus.clear_finished_jobs();
                    }
                });
            });
            ui.separator();
            if state.bus.jobs.is_empty() {
                ui.weak("当前无后台任务。");
            } else {
                let mut cancel_id = None;
                ScrollArea::vertical()
                    .id_salt("job_tray_scroll")
                    .show(ui, |ui| {
                        for job in &state.bus.jobs {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let col = if job.failed {
                                        DANGER_RED
                                    } else if job.done {
                                        SUCCESS_GREEN
                                    } else {
                                        BRAND_TEAL
                                    };
                                    ui.colored_label(col, RichText::new(&job.label).strong());
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if !job.done
                                                && job.cancellable
                                                && !job.cancel_requested
                                                && ui.small_button("取消").clicked()
                                            {
                                                cancel_id = Some(job.id.clone());
                                            }
                                            ui.weak(&job.status);
                                        },
                                    );
                                });
                                if let Some(prog) = job.progress {
                                    ui.add(egui::ProgressBar::new(prog).desired_height(6.0));
                                }
                            });
                            ui.add_space(4.0);
                        }
                    });
                if let Some(cid) = cancel_id {
                    state.bus.request_cancel_job(&cid);
                }
            }
        });
    state.job_tray_open = open;
}

/// Goal Sandbox Planning & Checklist Merge modal with ConflictGuard + Async AI option.
pub fn show_goal_sandbox_dialog(
    ctx: &egui::Context,
    state: &mut CopilotState,
    store: &mut CourseStore,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) -> Option<String> {
    if !state.goal_modal_open {
        return None;
    }
    let mut applied_msg = None;
    let mut open = state.goal_modal_open;
    let mut close_after = false;

    egui::Window::new("🎯 Goal 目标规划与课程沙箱预演")
        .open(&mut open)
        .default_size([680.0, 500.0])
        .resizable(true)
        .show(ctx, |ui| {
            if let Some(ref mut plan) = state.goal_plan {
                ui.strong(format!("目标：{}", plan.goal_text));
                ui.weak(format!("最多同时勾选 {MAX_GOAL_STEPS} 步；支持冲突指纹防并发覆盖。"));
                ui.separator();
                let selected_cnt = plan.steps.iter().filter(|s| s.selected).count();
                ScrollArea::vertical()
                    .id_salt("goal_steps_scroll")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for step in &mut plan.steps {
                            ui.horizontal(|ui| {
                                let prev = step.selected;
                                ui.add_enabled(
                                    prev || selected_cnt < MAX_GOAL_STEPS,
                                    egui::Checkbox::new(&mut step.selected, &step.title),
                                );
                                pill_badge(ui, &step.badge, BRAND_TEAL, Color32::WHITE);
                            });
                            ui.weak(format!("   {}", step.description));
                        }
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!state.goal_running, egui::Button::new("🧪 快速确定性沙箱预演"))
                        .clicked()
                    {
                        state.goal_error = None;
                        let preview = run_goal_in_sandbox(store, plan);
                        state.goal_sandbox = Some(preview);
                    }
                    if ui
                        .add_enabled(
                            !state.goal_running && state.policy.config.flags.allow_goal_ai,
                            egui::Button::new("✨ 异步沙箱预演（含 AI 生成）"),
                        )
                        .clicked()
                    {
                        state.goal_error = None;
                        state.goal_running = true;
                        state.bus.register_job("skill.goal", "Goal 异步沙箱预演");
                        let store_clone = store.clone();
                        let plan_clone = plan.clone();
                        let client = Arc::clone(ai_client);
                        let cfg = ai_cfg.clone();
                        let tx = state.bg_tx.clone();
                        rt.spawn(async move {
                            let preview = run_goal_in_sandbox_async(
                                &store_clone,
                                &plan_clone,
                                Some(&client),
                                Some(&cfg),
                            )
                            .await;
                            let _ = tx.send(CopilotBgEvent::GoalSandboxDone(preview));
                        });
                    }
                    if state.goal_running {
                        ui.spinner();
                        ui.weak("沙箱推演中...");
                    }
                });
            }

            if let Some(ref err) = state.goal_error {
                ui.colored_label(DANGER_RED, err);
            }

            if let Some(ref preview) = state.goal_sandbox {
                ui.separator();
                ui.colored_label(BRAND_TEAL, RichText::new(&preview.summary).strong());
                if !preview.step_badges.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for (title, badge) in &preview.step_badges {
                            ui.weak(format!("[{badge}] {title}"));
                        }
                    });
                }
                ScrollArea::vertical()
                    .id_salt("goal_sandbox_diff_scroll")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        for e in preview.diff.entries.iter().take(40) {
                            ui.label(format!("[{}] {} — {}", e.category, e.label, e.detail));
                        }
                    });
                ui.add_space(6.0);
                if ui.button("✅ 确认合并沙箱结果至当前课程 (支持 Undo)").clicked() {
                    match preview.verify_no_conflict(&store.bundle) {
                        Ok(()) => {
                            store.push_undo();
                            store.bundle = preview.candidate_bundle.clone();
                            applied_msg = Some(format!("已合并 Goal 沙箱结果：{}", preview.summary));
                            close_after = true;
                        }
                        Err(conflict) => {
                            state.goal_error = Some(conflict);
                        }
                    }
                }
            }
        });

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

    if state.review_modal_body.is_some() {
        let mut open = true;
        let title = state.review_modal_title.clone();
        let body = state.review_modal_body.clone().unwrap_or_default();
        egui::Window::new(title)
            .open(&mut open)
            .default_size([560.0, 380.0])
            .resizable(true)
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .id_salt("exp_review_modal_scroll")
                    .show(ui, |ui| {
                        let mut ro = body.clone();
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
            state.review_modal_body = None;
        }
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
                    if primary_button(ui, Some(Icon::Check), "生成课壳 (支持 Undo)").clicked() {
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
                            state.last_feedback = Some("当前课程暂无章节，无法应用大纲".to_string());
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
            let _ = ctx.run(raw_input.clone(), |ctx| {
                let resp = egui::SidePanel::right("copilot_dock_test")
                    .default_width(300.0)
                    .min_width(240.0)
                    .show(ctx, |ui| {
                        let _ = show_copilot_dock(ui, &store, &mut state);
                    });
                panel_w = resp.response.rect.width();
            });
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
