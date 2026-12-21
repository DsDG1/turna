//! Main single-shell multi-view application for Turna Course Editor (Rust).

mod chrome;
mod dialogs;
mod dock;
mod intents;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

use egui::{Context, Key, Modifiers, RichText, ScrollArea, ViewportCommand};
use egui_dock::{DockArea, NodeIndex, SurfaceIndex, TabViewer};
use tokio::runtime::Runtime;
use turna_ai::AiClient;
use turna_course_core::{
    apply_bulk_import, convert_apkg_to_sections, humanize_problem, init_new_course, parse_apkg,
    project_section_shells, CourseCliValidator, CourseStore, ImportStrategy,
    NativeCourseValidator, NewCourseConfig, ProblemLevel, TemplateType,
};
use turna_experience::{
    ai_balance_lesson_skill, ai_batch_polish_resources,
    ai_batch_regenerate_lessons_skill_cancellable, ai_batch_regenerate_units_skill_cancellable,
    ai_boost_distractors, ai_explain_git_diff, ai_fill_listening_gaps_skill,
    ai_fill_listening_transcript_gap_skill, ai_fill_resource_stubs_batch,
    ai_generate_commit_message, ai_generate_reading_passage_skill, ai_generate_similar_item,
    ai_regenerate_lesson_skill, ai_regenerate_unit_skill, ai_spiral_vocab_unit_skill,
    batch_set_lesson_template, build_publish_brief, build_save_brief, convert_item_to_listening,
    route_user_intent_meta, run_git_skill_summary, run_pos_skill, run_save_pipeline_with_bus,
    run_soft_autopilot, run_term_conflict_skill, CoursePatch, MemoryStore, PolicyDecision,
    RoutedIntent, SuggestionAction,
};

use crate::dialogs::ai_tools::{show_ai_tools_dialogs, AiToolsExternalAction, AiToolsState};
use crate::dialogs::audio::{show_audio_dialog, AudioDialogState};
use crate::dialogs::command_palette::{
    show_command_palette, CommandPaletteState, PaletteAction,
};
use crate::dialogs::course_plan::{
    show_course_plan_window, CoursePlanAction, CoursePlanWindowState,
};
use crate::dialogs::delivery::{
    show_delivery_dialog, DeliveryDialogAction, DeliveryDialogState,
};
use crate::dialogs::manifest::{show_manifest_dialog, ManifestDialogState};
use crate::dialogs::new_lesson::{
    show_new_lesson_dialog, NewLessonDialogState, NewLessonOutcome,
};
use crate::dialogs::preview::{show_preview_dialog, PreviewDialogAction, PreviewDialogState};
use crate::dialogs::{
    show_new_course_dialog, show_unsaved_dialog, NewCourseDialogState, PendingDirtyAction,
    UnsavedDecision,
};
use crate::icons::Icon;
use crate::settings::{
    show_settings_dialog, AppSettings, OperationLog, SettingsDialogState,
};
use crate::theme::{
    apply_theme_with_density, cefr_color, palette, ThemeMode, DANGER_RED, WARN_AMBER,
};
use crate::ui_kit::{
    accent_card, accent_subtle_button, activity_rail_item, breadcrumb_bar, danger_button,
    elevated_card, empty_state, ghost_button, icon_only_button, inset_panel, kpi_tile, pane_header,
    pill_badge, primary_button, progress_bar_styled, readable_tint_fg, responsive_action_row,
    responsive_grid_cards, secondary_button, section_eyebrow, soft_badge, stat_pill,
    step_indicator, surface_card, titled_card, toolbar_group, ToastKind, ToastManager,
};
use crate::views::copilot::{
    show_ambient_banner, show_copilot_dock, show_experience_review_modals,
    show_goal_sandbox_dialog, show_job_tray_button, show_job_tray_window, show_preview_host_strip,
    CopilotBgEvent, CopilotOutput, CopilotState, PreviewHostOutcome,
};
use crate::views::editor::{show_editor_panel, EditorExternalAction, EditorState};
use crate::views::git_library::GitLibraryAction;
use crate::views::overview::{show_overview_view, OverviewAction, OverviewState};
use crate::views::resources::{show_resources_view, ResourceTab, ResourcesState};
use crate::views::teacher::{show_teacher_view, TeacherAction, TeacherViewState};
use crate::views::tree::{show_course_tree, TreeExternalAction, TreeState};
use crate::views::workshop::{show_workshop_view, WorkshopAction, WorkshopState};
use crate::views::SelectedNode;
use crate::workspace::{CachedDockStyles, Pane, WorkspacePreset, WorkspaceState};

enum AppBgEvent {
    GitStatusDone {
        epoch: u64,
        summary: String,
    },
    AnkiImportDone {
        epoch: u64,
        result: Result<(Vec<turna_course_core::Section>, usize), String>,
    },
    CourseLoaded {
        seq: u64,
        dir: PathBuf,
        result: Result<Box<CourseStore>, String>,
    },
    SaveDone {
        seq: u64,
        open_course_seq: u64,
        base_revision: u64,
        pipe: Box<turna_experience::SavePipelineResult>,
        worker_bundle: Box<turna_course_core::CourseBundle>,
        worker_saved_snapshot: Box<turna_course_core::CourseBundle>,
        last_problems: Vec<turna_course_core::Problem>,
    },
    ValidateDone {
        seq: u64,
        open_course_seq: u64,
        base_revision: u64,
        problems: Vec<turna_course_core::Problem>,
    },
    RecoveryAutosaved {
        open_course_seq: u64,
        generation: u64,
        revision: u64,
        ok: bool,
    },
}


pub(super) enum DeferredAppAction {
    JumpToEditor(SelectedNode),
    ToggleTeacherPane,
    JumpToTeacher(SelectedNode),
    OpenWebPreviewForSection(String),
    RunOcrFile(PathBuf),
    RunValidation,
    OpenNewLessonWizard {
        section_id: String,
        unit_id: String,
    },
    RequestAiEdit(SelectedNode),
    RequestAiFixNode(SelectedNode),
    RequestAiFixCurrentSection,
    OpenValidationPane,
    ExecuteHealthStep {
        action_id: String,
        node: SelectedNode,
    },
    Toast(String, bool),
    RequestItemAiRewrite {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        item_index: usize,
        instruction: String,
    },
    RoutedIntent(RoutedIntent),
    ClosePane(Pane),
    AddPaneToLeaf {
        surface: SurfaceIndex,
        node: NodeIndex,
        pane: Pane,
    },
    PickAndOpenCourseDir,
    RequestOpenCourseDir(PathBuf),
    ReloadOpenCourseFromDisk,
}


#[derive(Clone)]
enum PendingAiFix {
    Section(String),
    Node(SelectedNode),
}

pub struct TurnaEditorApp {
    rt: Runtime,
    ai_client: Arc<AiClient>,
    store: CourseStore,
    cli_validator: Option<CourseCliValidator>,
    use_cli_validator: bool,
    settings: AppSettings,
    cached_ai_cfg: turna_ai::AiConfig,
    op_log: OperationLog,
    workspace: WorkspaceState,
    dock_styles: CachedDockStyles,
    selected: SelectedNode,
    tree_state: TreeState,
    editor_state: EditorState,
    workshop_state: WorkshopState,
    overview_state: OverviewState,
    resources_state: ResourcesState,
    teacher_state: TeacherViewState,
    copilot_state: CopilotState,
    dialogs: dialogs::AppDialogs,
    allow_close: bool,
    gallery_mode: bool,
    gallery_tab: u8,
    active_surface: &'static str,
    last_saved_hhmm: Option<String>,
    saved_seq: u64,
    save_in_flight: bool,
    save_seq: u64,
    validate_in_flight: bool,
    validate_seq: u64,
    pending_ai_fix: Option<PendingAiFix>,
    course_load_seq: u64,
    open_course_seq: u64,
    last_title_key: Option<(bool, bool, u64, u64, bool, u64)>,
    last_window_title: String,
    cached_course_lang_upper: String,
    cached_sel_badge: (SelectedNode, String),
    status_message: String,
    status_is_error: bool,
    validation_selected: BTreeSet<usize>,
    cached_problem_counts: Option<(u64, usize, usize)>,
    cached_humanized_problems: (u64, Vec<String>),
    last_ctx: Option<Context>,
    app_bg_tx: mpsc::Sender<AppBgEvent>,
    app_bg_rx: mpsc::Receiver<AppBgEvent>,
    toasts: ToastManager,
    recovery: crate::recovery::RecoveryManager,
    perf_hud: crate::perf_hud::PerfHud,
}


impl TurnaEditorApp {
    pub fn new(initial_dir: Option<PathBuf>, settings: AppSettings, use_cli_validator: bool) -> Self {
        let data_root = directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".turna_var"));
        let workshop_root =
            turna_ai::default_workshop_root(initial_dir.as_deref(), data_root.join("textbooks"));
        let plans_root = turna_ai::default_course_plans_root(
            initial_dir.as_deref(),
            data_root.join("course_plans"),
        );
        let workspace = WorkspaceState::load();
        let op_log = OperationLog::default();
        Self::build_with_roots(
            initial_dir,
            settings,
            use_cli_validator,
            data_root,
            workshop_root,
            plans_root,
            workspace,
            op_log,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(
        initial_dir: Option<PathBuf>,
        data_root: PathBuf,
        mut settings: AppSettings,
    ) -> Self {
        settings.config_path_override = Some(data_root.join("settings.toml"));
        let workshop_root = data_root.join("textbooks");
        let plans_root = data_root.join("course_plans");
        let workspace = WorkspaceState::with_layout_path(data_root.join("workspace_layout.json"));
        let op_log = OperationLog::with_dir(data_root.join("logs"));
        Self::build_with_roots(
            initial_dir,
            settings,
            false,
            data_root,
            workshop_root,
            plans_root,
            workspace,
            op_log,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_with_roots(
        initial_dir: Option<PathBuf>,
        settings: AppSettings,
        use_cli_validator: bool,
        data_root: PathBuf,
        workshop_root: PathBuf,
        plans_root: PathBuf,
        workspace: WorkspaceState,
        op_log: OperationLog,
    ) -> Self {
        let cli_validator = if use_cli_validator {
            CourseCliValidator::discover(initial_dir.as_deref())
                .or_else(|| CourseCliValidator::discover(None))
        } else {
            None
        };

        let mut store = CourseStore::new();
        store.max_undo = settings.max_undo;

        let rt = Runtime::new().expect("create tokio runtime");
        let ai_client = Arc::new(
            AiClient::with_usage_log(data_root.join("ai_usage.jsonl"))
                .with_cache_dir(data_root.join("ai_cache")),
        );

        let mut copilot_state = CopilotState::default();
        copilot_state.open = workspace.is_open(Pane::Copilot);
        copilot_state
            .bus
            .attach_defer_store(data_root.join("experience_defer.json"));
        let recovery = crate::recovery::RecoveryManager::new(&data_root);
        let perf_hud = crate::perf_hud::PerfHud::new(false, Some(data_root.join("app.log")));
        copilot_state.memory = MemoryStore::with_data_root(data_root);
        copilot_state.policy.config = settings.to_policy_config();

        let mut teacher_state = TeacherViewState::default();
        teacher_state.preview_fix_suggest_enabled = settings.experience_preview_fix_suggest;

        let cached_ai_cfg = settings.to_ai_config();
        let (app_bg_tx, app_bg_rx) = mpsc::channel();

        let mut app = Self {
            rt,
            ai_client,
            store,
            cli_validator,
            use_cli_validator,
            settings,
            cached_ai_cfg,
            op_log,
            workspace,
            dock_styles: CachedDockStyles::default(),
            selected: SelectedNode::None,
            tree_state: TreeState::default(),
            editor_state: EditorState::default(),
            workshop_state: WorkshopState::new(workshop_root),
            overview_state: OverviewState::default(),
            resources_state: ResourcesState::default(),
            teacher_state,
            copilot_state,
            dialogs: dialogs::AppDialogs::new(plans_root),
            allow_close: false,
            gallery_mode: false,
            gallery_tab: 0,
            active_surface: "editor",
            last_saved_hhmm: None,
            saved_seq: 0,
            save_in_flight: false,
            save_seq: 0,
            validate_in_flight: false,
            validate_seq: 0,
            pending_ai_fix: None,
            course_load_seq: 0,
            open_course_seq: 0,
            last_title_key: None,
            last_window_title: String::new(),
            cached_course_lang_upper: String::new(),
            cached_sel_badge: (SelectedNode::None, String::new()),
            status_message: "就绪 — 选择或新建本地课程开始创作".to_string(),
            status_is_error: false,
            validation_selected: BTreeSet::new(),
            cached_problem_counts: None,
            cached_humanized_problems: (u64::MAX, Vec::new()),
            last_ctx: None,
            app_bg_tx,
            app_bg_rx,
            toasts: ToastManager::default(),
            recovery,
            perf_hud,
        };

        if let Some(dir) = initial_dir {
            app.open_course_dir_immediate(&dir);
        }
        app
    }

    pub fn enable_gallery_mode(&mut self) {
        self.gallery_mode = true;
    }

    pub fn enable_perf_hud(&mut self) {
        self.perf_hud.enabled = true;
    }

    #[inline]
    fn refresh_cached_ai_cfg(&mut self) {
        self.cached_ai_cfg = self.settings.to_ai_config();
    }

    #[inline]
    fn today_spend_usd(&self) -> f64 {
        self.ai_client.usage.today_spend_usd_fast()
    }

    fn flush_experience_telemetry(&mut self) {
        if self.settings.telemetry_enabled {
            let payload = self.copilot_state.bus.metrics.to_telemetry_json();
            self.op_log.record_with_telemetry(
                "experience_telemetry",
                payload.to_string(),
                true,
            );
        }
    }

    fn style_hint_suffix(&self, lesson_id: Option<&str>) -> String {
        let mut hints: Vec<String> = self.copilot_state.memory.author.style_hints.clone();
        if let Some(lid) = lesson_id {
            for h in self.copilot_state.memory.get_lesson_style_hints(lid) {
                if !hints.contains(&h) {
                    hints.push(h);
                }
            }
        }
        if hints.is_empty() {
            String::new()
        } else {
            format!("\n[作者与课程风格偏好]: {}", hints.join("；"))
        }
    }


    fn is_ai_configured(&self) -> bool {
        let cfg = &self.cached_ai_cfg;
        !cfg.api_key.trim().is_empty()
            || cfg.is_local_ollama()
            || std::env::var("DEEPSEEK_API_KEY").is_ok()
            || std::env::var("OPENAI_API_KEY").is_ok()
            || std::env::var("TURNA_AI_API_KEY").is_ok()
    }

    fn set_status(&mut self, msg: impl Into<String>, is_err: bool) {
        let s = msg.into();
        self.toasts.push(
            s.clone(),
            if is_err { ToastKind::Error } else { ToastKind::Success },
        );
        self.status_message = s;
        self.status_is_error = is_err;
    }

    fn request_open_course_dir(&mut self, dir: PathBuf) {
        if self.store.is_dirty() {
            self.dialogs.pending_dirty_action = Some(PendingDirtyAction::OpenDir(dir));
        } else if self.last_ctx.is_some() {
            self.start_open_course_async(dir);
        } else {
            self.open_course_dir_immediate(&dir);
        }
    }

    fn start_open_course_async(&mut self, dir: PathBuf) {
        crate::media_player::stop_audio();
        self.open_course_seq = self.open_course_seq.wrapping_add(1);
        let seq = self.open_course_seq;
        let max_undo = self.settings.max_undo;
        let tx = self.app_bg_tx.clone();
        let wake_ctx = self.last_ctx.clone();
        self.status_message = format!("正在后台加载课程目录：{}...", dir.display());
        self.status_is_error = false;
        self.rt.spawn_blocking(move || {
            let mut new_store = CourseStore::new();
            new_store.max_undo = max_undo;
            let result = match new_store.load(&dir) {
                Ok(()) => {
                    let _ = new_store.run_validation(&NativeCourseValidator);
                    Ok(Box::new(new_store))
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(AppBgEvent::CourseLoaded { seq, dir, result });
            if let Some(c) = wake_ctx {
                c.request_repaint();
            }
        });
    }

    fn finish_open_course(&mut self, dir: &Path) {
        crate::media_player::invalidate_asset_cache();
        if self.use_cli_validator && self.cli_validator.is_none() {
            self.cli_validator = CourseCliValidator::discover(Some(dir));
        }
        // Full course-switch state teardown across all views & dialogs
        self.editor_state.reset_for_course_switch();
        self.tree_state.reset_for_course_switch();
        self.resources_state.reset_for_course_switch();
        self.teacher_state.reset_for_course_switch();
        self.overview_state.reset_for_course_switch();
        self.dialogs.delivery_dialog.reset_for_course_switch();
        self.dialogs.audio_dialog.reset_for_course_switch();
        self.dialogs.preview_dialog.reset_for_course_switch();
        self.dialogs.ai_tools.reset_for_course_switch();
        self.dialogs.manifest_dialog.reset_for_course_switch();
        self.validation_selected.clear();
        self.last_saved_hhmm = None;
        self.saved_seq = self.saved_seq.wrapping_add(1);
        self.save_in_flight = false;
        self.save_seq = self.save_seq.wrapping_add(1);
        self.validate_in_flight = false;
        self.validate_seq = self.validate_seq.wrapping_add(1);
        self.pending_ai_fix = None;
        self.course_load_seq = self.course_load_seq.wrapping_add(1);
        self.last_title_key = None;
        self.cached_problem_counts = None;
        self.cached_humanized_problems.0 = u64::MAX;
        self.cached_course_lang_upper = self.store.bundle.index.language.to_uppercase();
        self.copilot_state.memory.clear_session();
        self.copilot_state.set_course_epoch(self.open_course_seq);

        self.selected = self
            .store
            .bundle
            .sections
            .first()
            .map(|s| SelectedNode::Section(s.id.clone()))
            .unwrap_or(SelectedNode::None);

        let persist_proj = self
            .copilot_state
            .policy
            .config
            .flags
            .persist_project_memory;
        self.copilot_state.memory.attach_course(dir, persist_proj);
        self.copilot_state.suggestion_ctx.ai_configured = self.is_ai_configured();
        self.copilot_state.refresh(&self.store);
        self.settings.record_recent_dir(dir);
        self.recovery.check_for_course(dir);
        self.status_message = format!("已加载课程目录: {}", dir.display());
        self.status_is_error = false;
        self.op_log.record("打开课程", dir.display().to_string());
    }

    fn poll_app_bg_events(&mut self) {
        while let Ok(ev) = self.app_bg_rx.try_recv() {
            match ev {
                AppBgEvent::GitStatusDone { epoch, summary } => {
                    self.copilot_state.job_cancels.remove("skill.git_status");
                    if epoch != self.open_course_seq {
                        self.copilot_state
                            .bus
                            .finish_job("skill.git_status", "已因切换课程忽略");
                        continue;
                    }
                    self.copilot_state
                        .bus
                        .finish_job("skill.git_status", "Git 状态已更新");
                    self.copilot_state.last_feedback = Some(summary);
                }
                AppBgEvent::AnkiImportDone { epoch, result } => {
                    self.copilot_state.job_cancels.remove("app.anki_import");
                    if epoch != self.open_course_seq {
                        self.copilot_state
                            .bus
                            .finish_job("app.anki_import", "已因切换课程忽略");
                        continue;
                    }
                    match result {
                        Ok((sections, card_count)) => {
                            if sections.is_empty() {
                                self.copilot_state
                                    .bus
                                    .finish_job("app.anki_import", "未解析到卡片");
                                self.set_status("该 .apkg 文件中未解析到可导入的卡片/牌组", true);
                            } else {
                                let results = apply_bulk_import(
                                    &mut self.store,
                                    sections,
                                    ImportStrategy::AppendAsNew,
                                );
                                if let Some((first_sid, _)) = results.first() {
                                    self.selected = SelectedNode::Section(first_sid.clone());
                                    self.workspace.focus_or_open(Pane::Editor);
                                }
                                self.copilot_state.refresh(&self.store);
                                let msg = format!(
                                    "已安全导入 Anki 牌组：新增 {} 个章节（含 {} 张卡片，自动去重 ID 并支持单步 Ctrl+Z 撤销）",
                                    results.len(),
                                    card_count
                                );
                                self.copilot_state
                                    .bus
                                    .finish_job("app.anki_import", "导入完成");
                                self.op_log.record_with_telemetry(
                                    "导入 Anki",
                                    msg.clone(),
                                    self.settings.telemetry_enabled,
                                );
                                self.set_status(msg, false);
                            }
                        }
                        Err(e) => {
                            self.copilot_state.bus.fail_job("app.anki_import", &e);
                            self.set_status(format!("导入 .apkg 失败: {e}"), true);
                        }
                    }
                }
                AppBgEvent::CourseLoaded { seq, dir, result } => {
                    if seq != self.open_course_seq {
                        continue;
                    }
                    match result {
                        Ok(loaded_store) => {
                            self.store = *loaded_store;
                            self.finish_open_course(&dir);
                        }
                        Err(e) => {
                            self.status_message = format!("加载失败: {e}");
                            self.status_is_error = true;
                            self.op_log.record("加载失败", e);
                        }
                    }
                }
                AppBgEvent::SaveDone {
                    seq,
                    open_course_seq,
                    base_revision,
                    pipe,
                    worker_bundle,
                    worker_saved_snapshot,
                    last_problems,
                } => {
                    self.copilot_state.job_cancels.remove("app.save");
                    if seq != self.save_seq || open_course_seq != self.open_course_seq {
                        continue;
                    }
                    self.save_in_flight = false;
                    let autopilot_changed = pipe
                        .autopilot_summary
                        .as_ref()
                        .is_some_and(|a| a.total_changes() > 0);
                    let had_concurrent_edits = self.store.apply_bg_save_result(
                        base_revision,
                        pipe.ok,
                        autopilot_changed,
                        *worker_bundle,
                        *worker_saved_snapshot,
                        last_problems,
                    );
                    if pipe.ok {
                        self.copilot_state.bus.finish_job("app.save", "保存完成");
                    } else {
                        self.copilot_state
                            .bus
                            .fail_job("app.save", &pipe.save_message);
                    }
                    self.finalize_save_pipeline_ui(&pipe, had_concurrent_edits);
                }
                AppBgEvent::ValidateDone {
                    seq,
                    open_course_seq,
                    base_revision,
                    problems,
                } => {
                    self.copilot_state.job_cancels.remove("app.validate");
                    if seq != self.validate_seq || open_course_seq != self.open_course_seq {
                        continue;
                    }
                    self.validate_in_flight = false;
                    if base_revision != self.store.revision() {
                        self.copilot_state
                            .bus
                            .finish_job("app.validate", "课程已有新修改，过期结果已忽略");
                        self.status_is_error = false;
                        self.status_message =
                            "课程在校验期间已修改，已忽略过期校验结果".to_string();
                        if self.pending_ai_fix.is_some() {
                            self.do_validate_async();
                        }
                        continue;
                    }
                    let (err_cnt, warn_cnt) = self.store.apply_bg_validation_problems(problems);
                    self.copilot_state
                        .bus
                        .finish_job("app.validate", format!("{err_cnt} 错误 / {warn_cnt} 警告"));
                    self.workspace.focus_or_open(Pane::Validation);
                    self.status_is_error = err_cnt > 0;
                    self.status_message =
                        format!("校验完成：{err_cnt} 个错误，{warn_cnt} 条警告");
                    self.op_log.record(
                        "校验",
                        format!("{err_cnt} errors / {warn_cnt} warnings"),
                    );
                    self.consume_pending_ai_fix();
                }
                AppBgEvent::RecoveryAutosaved {
                    open_course_seq,
                    generation,
                    revision,
                    ok,
                } => {
                    if open_course_seq != self.open_course_seq {
                        continue;
                    }
                    let fresh = generation == self.recovery.current_generation();
                    self.recovery.mark_autosave_finished(revision, ok && fresh);
                }
            }
        }
    }

    fn maybe_trigger_recovery_autosave(&mut self) {
        let now = std::time::Instant::now();
        if !self.recovery.should_trigger_autosave(&self.store, now) {
            return;
        }
        let Some(course_dir) = self.store.course_dir.clone() else {
            return;
        };
        let slot_dir = self.recovery.slot_dir_for(&course_dir);
        let revision = self.store.revision();
        let open_course_seq = self.open_course_seq;
        let guard = self.recovery.snapshot_guard();
        let generation = guard.expected_generation();
        let bundle = turna_course_core::clone_bundle_parallel(&self.store.bundle);
        let tx = self.app_bg_tx.clone();
        self.recovery.mark_autosave_started(now, revision);

        self.rt.spawn_blocking(move || {
            let ok = crate::recovery::RecoveryManager::write_recovery_snapshot_guarded(
                &slot_dir,
                &course_dir,
                &bundle,
                revision,
                &guard,
            )
            .is_ok();
            let _ = tx.send(AppBgEvent::RecoveryAutosaved {
                open_course_seq,
                generation,
                revision,
                ok,
            });
        });
    }

    fn request_new_course_dialog(&mut self) {
        if self.dialogs.new_course_dialog.target_dir.trim().is_empty()
            && !self.settings.last_init_dir.trim().is_empty()
        {
            self.dialogs.new_course_dialog.target_dir = self.settings.last_init_dir.clone();
        }
        if self.store.is_dirty() {
            self.dialogs.pending_dirty_action = Some(PendingDirtyAction::OpenNewCourseDialog);
        } else {
            self.dialogs.new_course_dialog.open = true;
            self.dialogs.new_course_dialog.error = None;
        }
    }

    fn open_course_dir_immediate(&mut self, dir: &Path) {
        crate::media_player::stop_audio();
        self.open_course_seq = self.open_course_seq.wrapping_add(1);
        if self.use_cli_validator && self.cli_validator.is_none() {
            self.cli_validator = CourseCliValidator::discover(Some(dir));
        }
        match self.store.load(dir) {
            Ok(()) => {
                // Automatic fast native validation on course open so P0 & badges are accurate immediately
                let _ = self.store.run_validation(&NativeCourseValidator);
                self.finish_open_course(dir);
            }
            Err(e) => {
                self.status_message = format!("加载失败: {e}");
                self.status_is_error = true;
                self.op_log.record("加载失败", e.to_string());
            }
        }
    }

    fn create_and_open_course(&mut self, dir: PathBuf, cfg: NewCourseConfig) {
        match init_new_course(&dir, &cfg) {
            Ok(_) => {
                if let Some(parent) = dir.parent() {
                    self.settings.last_init_dir = parent.display().to_string();
                    self.settings.save();
                }
                self.op_log.record("新建课程", dir.display().to_string());
                self.open_course_dir_immediate(&dir);
            }
            Err(e) => {
                self.status_message = format!("新建课程失败: {e}");
                self.status_is_error = true;
                self.op_log.record("新建失败", e.to_string());
            }
        }
    }

    fn finalize_save_pipeline_ui(
        &mut self,
        pipe: &turna_experience::SavePipelineResult,
        had_concurrent_edits: bool,
    ) {
        let ok = pipe.ok;
        if ok {
            crate::media_player::invalidate_asset_cache();
            if !had_concurrent_edits {
                if let Some(dir) = self.store.course_dir.clone() {
                    self.recovery.clear_for_course(&dir);
                }
            }
            self.last_saved_hhmm = Some(chrono::Local::now().format("%H:%M").to_string());
            self.saved_seq = self.saved_seq.wrapping_add(1);
            if let Some(ref a) = pipe.autopilot_summary {
                if a.total_changes() > 0 {
                    self.copilot_state.bus.metrics.soft_runs += 1;
                }
            }
        }
        let auto_suffix = match &pipe.autopilot_summary {
            Some(a) if ok && a.total_changes() > 0 => format!("（{}）", a.human_summary()),
            _ => String::new(),
        };
        let concurrent_suffix = if had_concurrent_edits {
            if ok {
                "（保存期间有新编辑，请再次保存）"
            } else {
                "（已保留保存期间的新编辑）"
            }
        } else {
            ""
        };
        let msg = format!("{}{auto_suffix}{concurrent_suffix}", pipe.save_message);
        self.set_status(msg, !ok);
        if !ok || pipe.warnings_count > 0 {
            self.workspace.focus_or_open(Pane::Validation);
        }
        match (&pipe.save_brief, &pipe.quality_hint) {
            (Some(brief), Some(hint)) => {
                self.toasts.push(hint.clone(), ToastKind::Warn);
                self.copilot_state.last_feedback = Some(format!("{brief}\n{hint}"));
            }
            (None, Some(hint)) => {
                self.toasts.push(hint.clone(), ToastKind::Warn);
                self.copilot_state.last_feedback = Some(hint.clone());
            }
            (Some(brief), None) => {
                self.copilot_state.last_feedback = Some(brief.clone());
            }
            (None, None) => {}
        }
        self.copilot_state.refresh(&self.store);
        self.op_log.record_with_telemetry(
            if ok { "保存成功" } else { "保存失败" },
            self.status_message.clone(),
            self.settings.telemetry_enabled,
        );
        self.flush_experience_telemetry();
    }

    fn do_save(&mut self) -> bool {
        self.teacher_state.flush_pending_undo(&mut self.store);
        let eff = self.copilot_state.policy.effective_flags();
        let include_brief = self.copilot_state.policy.config.flags.auto_save_brief;
        let run_auto = eff.soft_autopilot_on_save;
        let pipe = match (&self.cli_validator, self.use_cli_validator) {
            (Some(v), true) => run_save_pipeline_with_bus(
                &mut self.store,
                v,
                run_auto,
                include_brief,
                Some(&mut self.copilot_state.bus),
            ),
            _ => run_save_pipeline_with_bus(
                &mut self.store,
                &NativeCourseValidator,
                run_auto,
                include_brief,
                Some(&mut self.copilot_state.bus),
            ),
        };
        let ok = pipe.ok;
        self.finalize_save_pipeline_ui(&pipe, false);
        ok
    }

    fn do_save_async(&mut self) {
        if !self.store.is_loaded() || self.save_in_flight {
            return;
        }
        self.teacher_state.flush_pending_undo(&mut self.store);
        let eff = self.copilot_state.policy.effective_flags();
        let include_brief = self.copilot_state.policy.config.flags.auto_save_brief;
        let run_auto = eff.soft_autopilot_on_save;
        let cli_validator = if self.use_cli_validator {
            self.cli_validator.clone()
        } else {
            None
        };

        self.save_in_flight = true;
        self.save_seq = self.save_seq.wrapping_add(1);
        let seq = self.save_seq;
        let open_course_seq = self.open_course_seq;
        let base_revision = self.store.revision();
        let mut worker_store = self.store.snapshot_for_bg_save();
        let tx = self.app_bg_tx.clone();
        let wake_ctx = self.last_ctx.clone();

        self.set_status("正在后台保存并校验课程...", false);
        self
            .copilot_state
            .register_non_cancellable_job("app.save", "后台保存与校验课程", None);

        self.rt.spawn_blocking(move || {
            let pipe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match &cli_validator {
                    Some(v) => turna_experience::run_save_pipeline(
                        &mut worker_store,
                        v,
                        run_auto,
                        include_brief,
                    ),
                    None => turna_experience::run_save_pipeline(
                        &mut worker_store,
                        &NativeCourseValidator,
                        run_auto,
                        include_brief,
                    ),
                }
            }))
            .unwrap_or_else(|_| turna_experience::SavePipelineResult {
                ok: false,
                autopilot_summary: None,
                save_message: "后台保存任务发生内部错误，已取消保存（当前编辑未受影响）"
                    .to_string(),
                warnings_count: 0,
                errors_count: 0,
                quality_hint: None,
                save_brief: None,
                isolated_notes: Vec::new(),
            });
            let (worker_bundle, worker_saved_snapshot, last_problems) =
                worker_store.into_bg_save_parts();
            let _ = tx.send(AppBgEvent::SaveDone {
                seq,
                open_course_seq,
                base_revision,
                pipe: Box::new(pipe),
                worker_bundle: Box::new(worker_bundle),
                worker_saved_snapshot: Box::new(worker_saved_snapshot),
                last_problems,
            });
            if let Some(c) = wake_ctx {
                c.request_repaint();
            }
        });
    }

    fn do_import_anki_apkg(&mut self) {
        if !self.store.is_loaded() {
            self.set_status("请先打开或新建一门课程，再导入 Anki 牌组 (.apkg)", true);
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Anki 牌组 (.apkg)", &["apkg"])
            .pick_file()
        else {
            return;
        };
        let tx = self.app_bg_tx.clone();
        let wake_ctx = self.last_ctx.clone();
        let epoch = self.open_course_seq;
        self.set_status(
            format!("正在后台解析 Anki 牌组：{}...", path.display()),
            false,
        );
        self.copilot_state.register_non_cancellable_job(
            "app.anki_import",
            "解析并导入 Anki 牌组",
            None,
        );
        self.rt.spawn_blocking(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                parse_apkg(&path)
                    .map(|col| {
                        let card_count = col.cards.len();
                        let stem = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("anki");
                        let sections = convert_apkg_to_sections(&col, stem, 20);
                        (sections, card_count)
                    })
                    .map_err(|e| e.to_string())
            }))
            .unwrap_or_else(|_| Err("Anki 导入任务发生内部错误".to_string()));
            let _ = tx.send(AppBgEvent::AnkiImportDone { epoch, result: res });
            if let Some(c) = wake_ctx {
                c.request_repaint();
            }
        });
    }

    #[cfg(test)]
    fn do_validate(&mut self) {
        let (errs, warns) = match (&self.cli_validator, self.use_cli_validator) {
            (Some(v), true) => self.store.run_validation(v),
            _ => self.store.run_validation(&NativeCourseValidator),
        };
        self.workspace.focus_or_open(Pane::Validation);
        self.status_is_error = !errs.is_empty();
        self.status_message = format!("校验完成：{} 个错误，{} 条警告", errs.len(), warns.len());
        self.op_log
            .record("校验", format!("{} errors / {} warnings", errs.len(), warns.len()));
    }

    fn do_validate_async(&mut self) {
        if !self.store.is_loaded() || self.validate_in_flight {
            return;
        }
        self.teacher_state.flush_pending_undo(&mut self.store);
        self.validate_in_flight = true;
        self.validate_seq = self.validate_seq.wrapping_add(1);
        let seq = self.validate_seq;
        let open_course_seq = self.open_course_seq;
        let base_revision = self.store.revision();
        let mut worker_store = self.store.snapshot_without_history();
        let cli_validator = if self.use_cli_validator {
            self.cli_validator.clone()
        } else {
            None
        };
        let tx = self.app_bg_tx.clone();
        let wake_ctx = self.last_ctx.clone();

        self.set_status("正在后台校验课程...", false);
        self
            .copilot_state
            .register_non_cancellable_job("app.validate", "后台校验课程", None);

        self.rt.spawn_blocking(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match &cli_validator {
                    Some(v) => {
                        let _ = worker_store.run_validation(v);
                    }
                    None => {
                        let _ = worker_store.run_validation(&NativeCourseValidator);
                    }
                };
            }));
            let _ = tx.send(AppBgEvent::ValidateDone {
                seq,
                open_course_seq,
                base_revision,
                problems: worker_store.last_problems,
            });
            if let Some(c) = wake_ctx {
                c.request_repaint();
            }
        });
    }

    fn start_ai_fix_for_section(&mut self, sec_id: String) {
        let probs = self.store.last_problems.clone();
        self.dialogs.ai_tools.start_fix_problems(
            &self.store,
            sec_id,
            probs,
            &self.ai_client,
            &self.cached_ai_cfg,
            &self.rt,
        );
    }

    fn start_ai_fix_for_node(&mut self, node: SelectedNode) {
        let sid = match &node {
            SelectedNode::Section(s)
            | SelectedNode::Unit { section_id: s, .. }
            | SelectedNode::Lesson { section_id: s, .. } => Some(s.clone()),
            SelectedNode::None => None,
        };
        if let Some(sec_id) = sid {
            let probs: Vec<_> = self
                .store
                .last_problems
                .iter()
                .filter(|p| p.path.contains(&sec_id))
                .cloned()
                .collect();
            if probs.is_empty() {
                self.dialogs.ai_tools.open_node_edit(
                    node,
                    "检查并修复当前节点潜在的校验或内容规范问题",
                );
            } else {
                self.dialogs.ai_tools.start_fix_problems(
                    &self.store,
                    sec_id,
                    probs,
                    &self.ai_client,
                    &self.cached_ai_cfg,
                    &self.rt,
                );
            }
        }
    }

    fn consume_pending_ai_fix(&mut self) {
        let Some(pending) = self.pending_ai_fix.take() else {
            return;
        };
        match pending {
            PendingAiFix::Section(sec_id) => self.start_ai_fix_for_section(sec_id),
            PendingAiFix::Node(node) => self.start_ai_fix_for_node(node),
        }
    }

}

impl eframe::App for TurnaEditorApp {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if self.perf_hud.enabled {
            let t0 = std::time::Instant::now();
            self.render_frame(ctx);
            let update_ms = t0.elapsed().as_secs_f32() * 1000.0;
            let eframe_cpu_ms = frame.info().cpu_usage.map(|s| s * 1000.0);
            let (tex_count, tex_bytes) = {
                let mgr = ctx.tex_manager();
                let guard = mgr.read();
                guard.allocated().fold((0usize, 0usize), |(c, b), (_, meta)| {
                    (c + 1, b + meta.bytes_used())
                })
            };
            self.perf_hud
                .record_frame(update_ms, eframe_cpu_ms, tex_count, tex_bytes);
            self.perf_hud.show_overlay(ctx);
        } else {
            self.render_frame(ctx);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if !self.store.is_dirty() {
            if let Some(dir) = self.store.course_dir.clone() {
                self.recovery.clear_for_course(&dir);
            }
        }
        crate::media_player::stop_audio();
        self.dialogs.preview_dialog.stop_server();
        self.resources_state.git_state.stop_lan();
        self.flush_experience_telemetry();
        self.op_log.flush();
        self.settings.save();
        self.workspace.flush_writes();
        self.workspace.save_sync();
    }
}


impl TurnaEditorApp {
    pub(crate) fn render_frame(&mut self, ctx: &Context) {
        if self.last_ctx.is_none() {
            self.last_ctx = Some(ctx.clone());
        }
        // Persist latest window geometry / maximized state for clean restoration on next launch
        ctx.input(|i| {
            let vp = i.viewport();
            if let Some(max) = vp.maximized {
                self.settings.window_maximized = max;
            }
            if !self.settings.window_maximized {
                if let Some(rect) = vp.inner_rect {
                    if rect.width() >= 480.0 && rect.height() >= 360.0 {
                        self.settings.window_width = rect.width();
                        self.settings.window_height = rect.height();
                    }
                }
                if let Some(outer) = vp.outer_rect {
                    self.settings.window_pos_x = Some(outer.min.x);
                    self.settings.window_pos_y = Some(outer.min.y);
                }
            }
        });

        // Intercept window close if dirty (honoring `auto_save_on_close`!)
        if ctx.input(|i| i.viewport().close_requested()) && self.store.is_dirty() && !self.allow_close {
            if self.settings.auto_save_on_close && self.do_save() {
                self.allow_close = true;
            } else {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.dialogs.pending_dirty_action = Some(PendingDirtyAction::CloseApp);
            }
        }

        self.handle_shortcuts(ctx);
        self.poll_app_bg_events();
        self.maybe_trigger_recovery_autosave();
        let today_spend_usd = self.today_spend_usd();
        self.copilot_state
            .poll_bg_events(&mut self.store, today_spend_usd);
        if let Some(routed_from_llm) = self.copilot_state.pending_llm_routed_intent.take() {
            self.handle_routed_intent(routed_from_llm);
        }
        self.update_window_title(ctx);
        if self.gallery_mode {
            self.render_ui_kit_gallery(ctx);
            return;
        }

        // Capture completed viewport screenshot for Experience OS `screenshot_skill`
        if self.copilot_state.pending_screenshot_question.is_some() {
            if !self.copilot_state.screenshot_cmd_sent {
                self.copilot_state.screenshot_cmd_sent = true;
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
            }
            let captured = ctx.input(|i| {
                i.events.iter().find_map(|ev| match ev {
                    egui::Event::Screenshot { image, .. } => Some(Arc::clone(image)),
                    _ => None,
                })
            });
            if let Some(img) = captured {
                self.copilot_state.screenshot_cmd_sent = false;
                if let Some(question) = self.copilot_state.pending_screenshot_question.take() {
                    let [w, h] = img.size;
                    let mut rgba = Vec::with_capacity(w * h * 4);
                    for px in &img.pixels {
                        rgba.extend_from_slice(&px.to_array());
                    }
                    let ai_cfg = self.cached_ai_cfg.clone();
                    self.copilot_state.submit_screenshot_image(
                        w,
                        h,
                        rgba,
                        question,
                        Arc::clone(&self.ai_client),
                        ai_cfg,
                        &self.rt,
                    );
                }
            }
        }

        let prob_rev = self.store.problems_revision();
        let (err_count, warn_count) = match self.cached_problem_counts {
            Some((r, e, w)) if r == prob_rev => (e, w),
            _ => {
                let mut e = 0usize;
                let mut w = 0usize;
                for prob in &self.store.last_problems {
                    match prob.level {
                        ProblemLevel::Error => e += 1,
                        ProblemLevel::Warning => w += 1,
                    }
                }
                self.cached_problem_counts = Some((prob_rev, e, w));
                (e, w)
            }
        };

        let vp_w = ctx.screen_rect().width();
        let vp_h = ctx.screen_rect().height();
        let top_compact = vp_w < 920.0;
        let top_very_narrow = vp_w < 680.0;
        let open_mask = self.workspace.open_panes_mask();
        let show_welcome = !self.store.is_loaded() && (open_mask & Pane::Workshop.bit()) == 0;

        self.render_top_bar(ctx, vp_w, top_compact, top_very_narrow);
        self.render_status_bar(
            ctx,
            err_count,
            warn_count,
            vp_w,
            top_very_narrow,
            open_mask,
        );
        self.render_domain_rail(ctx, err_count, vp_w, vp_h, open_mask, show_welcome);
        self.render_central_workspace(ctx, err_count, warn_count, vp_w, vp_h, show_welcome);
        self.render_dialogs(ctx, today_spend_usd);
    }
}

#[cfg(test)]
mod headless_ui_tests {
    use super::*;
    use crate::settings::SettingsCategory;
    use crate::views::editor::LessonTab;

    fn make_headless_ctx() -> Context {
        let ctx = Context::default();
        egui_extras::install_image_loaders(&ctx);
        apply_theme_with_density(&ctx, ThemeMode::Dark, false);
        ctx
    }

    fn step_frames(ctx: &Context, app: &mut TurnaEditorApp, frames: usize) {
        for _ in 0..frames {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                ..Default::default()
            };
            let out = ctx.run(raw, |ctx| {
                app.render_frame(ctx);
            });
            assert!(
                !out.shapes.is_empty(),
                "headless frame must produce non-empty paint shapes"
            );
        }
    }

    fn scaffold_temp_course(root: &Path) -> PathBuf {
        let course_dir = root.join("sample-course");
        let cfg = NewCourseConfig {
            display_name: "Sample Turkish".to_string(),
            language: "tr".to_string(),
            source_language: "zh-CN".to_string(),
            ..Default::default()
        };
        init_new_course(&course_dir, &cfg).expect("init_new_course");
        course_dir
    }

    #[test]
    fn headless_empty_shell_and_ui_kit_gallery_all_themes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_root = tmp.path().join("appdata");
        let mut app = TurnaEditorApp::new_for_test(None, data_root, AppSettings::default());
        let ctx = make_headless_ctx();

        // Empty shell (no course loaded)
        step_frames(&ctx, &mut app, 2);
        assert!(!app.store.is_loaded());

        // UI Kit Gallery across all 4 tabs and all 4 themes
        app.enable_gallery_mode();
        for theme in [
            ThemeMode::Dark,
            ThemeMode::Light,
            ThemeMode::HighContrastDark,
            ThemeMode::HighContrastLight,
        ] {
            apply_theme_with_density(&ctx, theme, false);
            for tab in 0..=3u8 {
                app.gallery_tab = tab;
                step_frames(&ctx, &mut app, 1);
                assert_eq!(app.last_window_title, "Turna UI Kit Gallery");
            }
        }
    }

    #[test]
    fn headless_all_presets_panes_editor_modes_and_resource_tabs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let course_dir = scaffold_temp_course(tmp.path());
        let data_root = tmp.path().join("appdata");
        let mut app =
            TurnaEditorApp::new_for_test(Some(course_dir), data_root, AppSettings::default());
        assert!(app.store.is_loaded());
        let ctx = make_headless_ctx();

        // Cycle all 4 workspace presets
        for preset in WorkspacePreset::ALL {
            app.workspace.apply_preset(preset);
            step_frames(&ctx, &mut app, 2);
        }

        // Select Section / Unit / Lesson and render Editor across Blueprint / Form / Json
        let sec = app.store.bundle.sections.first().expect("section");
        let sid = sec.id.clone();
        let unit = sec.units.first().expect("unit");
        let uid = unit.id.clone();
        let lid = unit.lessons.first().expect("lesson").id.clone();

        for node in [
            SelectedNode::Section(sid.clone()),
            SelectedNode::Unit {
                section_id: sid.clone(),
                unit_id: uid.clone(),
            },
            SelectedNode::Lesson {
                section_id: sid,
                unit_id: uid,
                lesson_id: lid,
            },
        ] {
            app.selected = node;
            app.workspace.focus_or_open(Pane::Editor);
            for tab in [LessonTab::Blueprint, LessonTab::Form, LessonTab::Json] {
                app.editor_state.lesson_tab = tab;
                step_frames(&ctx, &mut app, 1);
            }
        }

        // Focus every first-class Pane
        for pane in Pane::ALL {
            app.workspace.focus_or_open(pane);
            step_frames(&ctx, &mut app, 2);
        }

        // Cycle all 4 Resource tabs (including GitLibrary)
        app.workspace.focus_or_open(Pane::Resources);
        for tab in [
            ResourceTab::Vocab,
            ResourceTab::Expressions,
            ResourceTab::Grammar,
            ResourceTab::GitLibrary,
        ] {
            app.resources_state.tab = tab;
            step_frames(&ctx, &mut app, 2);
        }
    }

    #[test]
    fn headless_all_major_dialogs_render_cleanly() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let course_dir = scaffold_temp_course(tmp.path());
        let data_root = tmp.path().join("appdata");
        let mut app =
            TurnaEditorApp::new_for_test(Some(course_dir), data_root, AppSettings::default());
        let ctx = make_headless_ctx();
        step_frames(&ctx, &mut app, 1);

        // Settings dialog across all 8 tabs
        app.dialogs.settings_dialog.open = true;
        for cat in [
            SettingsCategory::Appearance,
            SettingsCategory::Editor,
            SettingsCategory::Ai,
            SettingsCategory::AiUsage,
            SettingsCategory::Experience,
            SettingsCategory::ExtractionPrompt,
            SettingsCategory::GitLibrary,
            SettingsCategory::OperationLog,
        ] {
            app.dialogs.settings_dialog.category = cat;
            step_frames(&ctx, &mut app, 1);
        }
        app.dialogs.settings_dialog.open = false;

        // Command palette
        app.dialogs.palette_state.trigger_open();
        step_frames(&ctx, &mut app, 2);
        app.dialogs.palette_state.open = false;

        // New course dialog
        app.dialogs.new_course_dialog.open = true;
        step_frames(&ctx, &mut app, 2);
        app.dialogs.new_course_dialog.open = false;

        // New lesson wizard dialog
        if let Some(sec) = app.store.bundle.sections.first() {
            if let Some(unit) = sec.units.first() {
                app.dialogs.new_lesson_dialog.section_id = sec.id.clone();
                app.dialogs.new_lesson_dialog.unit_id = unit.id.clone();
                app.dialogs.new_lesson_dialog.open = true;
                step_frames(&ctx, &mut app, 2);
                app.dialogs.new_lesson_dialog.open = false;
            }
        }

        // Course plan window
        app.dialogs.course_plan_state.open = true;
        step_frames(&ctx, &mut app, 2);
        app.dialogs.course_plan_state.open = false;

        // Delivery dialog + Manifest dialog
        app.open_delivery_dialog();
        step_frames(&ctx, &mut app, 2);
        app.dialogs.delivery_dialog.open = false;

        app.dialogs.manifest_dialog.open_and_load(&app.store);
        step_frames(&ctx, &mut app, 2);
        app.dialogs.manifest_dialog.open = false;

        // Audio TTS & Web Preview dialogs
        app.dialogs.audio_dialog.scan(&app.store, &app.settings);
        app.dialogs.audio_dialog.open = true;
        step_frames(&ctx, &mut app, 2);
        app.dialogs.audio_dialog.open = false;

        app.dialogs.preview_dialog.open = true;
        step_frames(&ctx, &mut app, 2);
        app.dialogs.preview_dialog.open = false;

        // AI tools modals (Node Edit, Batch Fix, Quality Campaign, Error Analyzer)
        let target = app.selected.clone();
        app.dialogs.ai_tools.open_node_edit(target, "润色教学示例");
        step_frames(&ctx, &mut app, 1);
        app.dialogs.ai_tools.node_edit_open = false;

        app.dialogs.ai_tools.batch_fix_open = true;
        step_frames(&ctx, &mut app, 1);
        app.dialogs.ai_tools.batch_fix_open = false;

        app.dialogs.ai_tools.campaign_open = true;
        step_frames(&ctx, &mut app, 1);
        app.dialogs.ai_tools.campaign_open = false;

        app.dialogs.ai_tools.error_analyzer_open = true;
        step_frames(&ctx, &mut app, 1);
        app.dialogs.ai_tools.error_analyzer_open = false;

        // Unsaved changes guard modal
        app.dialogs.pending_dirty_action = Some(PendingDirtyAction::CloseApp);
        step_frames(&ctx, &mut app, 1);
        app.dialogs.pending_dirty_action = None;
        step_frames(&ctx, &mut app, 1);
    }

    #[test]
    fn headless_edit_save_undo_redo_validate_and_experience_intents() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let course_dir = scaffold_temp_course(tmp.path());
        let data_root = tmp.path().join("appdata");
        let mut app = TurnaEditorApp::new_for_test(
            Some(course_dir),
            data_root.clone(),
            AppSettings::default(),
        );
        let ctx = make_headless_ctx();

        // Edit via store with Undo tracking
        let original_name = app.store.bundle.sections[0].name.clone();
        app.store.push_undo();
        app.store.bundle.sections[0].name = "Updated Section Title".to_string();
        assert!(app.store.is_dirty());
        step_frames(&ctx, &mut app, 1);
        assert!(
            app.last_window_title.contains('*'),
            "dirty window title should include `*`: {}",
            app.last_window_title
        );

        // Save cleanly & verify persistence isolation into data_root
        assert!(app.do_save(), "do_save should succeed: {}", app.status_message);
        assert!(!app.store.is_dirty());
        assert!(app.last_saved_hhmm.is_some());
        app.settings.save();
        app.workspace.save();
        assert!(data_root.join("settings.toml").is_file());
        assert!(data_root.join("workspace_layout.json").is_file());
        step_frames(&ctx, &mut app, 1);

        // Undo / Redo & Validate
        assert!(app.store.undo());
        assert_eq!(app.store.bundle.sections[0].name, original_name);
        assert!(app.store.redo());
        assert_eq!(app.store.bundle.sections[0].name, "Updated Section Title");
        app.do_validate();
        step_frames(&ctx, &mut app, 1);

        // Deterministic Experience OS slash commands
        for cmd in [
            "/help",
            "/outline",
            "/save.brief",
            "/publish.brief",
            "/autopilot.preview",
        ] {
            let meta = route_user_intent_meta(cmd, &app.store);
            app.handle_routed_intent(meta.intent);
            step_frames(&ctx, &mut app, 1);
        }
    }

    #[test]
    fn headless_real_nouveau_turkish_course_smoke() {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("..")
            .join("assets")
            .join("courses")
            .join("nouveau-turkish");
        if !repo_root.join("index.json").is_file() {
            return;
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_root = tmp.path().join("appdata");
        let mut app =
            TurnaEditorApp::new_for_test(Some(repo_root), data_root, AppSettings::default());
        assert!(app.store.is_loaded());
        let ctx = make_headless_ctx();

        // Select first Section / Unit / Lesson (strictly read-only: NEVER call do_save)
        if let Some(sec) = app.store.bundle.sections.first() {
            let sid = sec.id.clone();
            let uid = sec.units.first().map(|u| u.id.clone());
            let lid = sec
                .units
                .first()
                .and_then(|u| u.lessons.first())
                .map(|l| l.id.clone());
            if let (Some(u), Some(l)) = (uid, lid) {
                app.selected = SelectedNode::Lesson {
                    section_id: sid,
                    unit_id: u,
                    lesson_id: l,
                };
            } else {
                app.selected = SelectedNode::Section(sid);
            }
        }

        // Render Editor, Overview (+ Health audit), Resources, Teacher, Copilot
        app.workspace.focus_or_open(Pane::Editor);
        step_frames(&ctx, &mut app, 2);

        app.workspace.focus_or_open(Pane::Overview);
        app.overview_state.show_health = true;
        app.overview_state.health.refresh(&app.store);
        step_frames(&ctx, &mut app, 2);

        for pane in [Pane::Resources, Pane::Teacher, Pane::Copilot] {
            app.workspace.focus_or_open(pane);
            step_frames(&ctx, &mut app, 2);
        }
        assert!(!app.store.is_dirty());
    }

    #[test]
    fn headless_stepless_window_resize_all_views_and_dialogs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let course_dir = scaffold_temp_course(tmp.path());
        let data_root = tmp.path().join("appdata");
        let ctx = make_headless_ctx();

        let step_at_size = |ctx: &Context, app: &mut TurnaEditorApp, w: f32, h: f32| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(w, h),
                )),
                ..Default::default()
            };
            let out = ctx.run(raw, |ctx| {
                app.render_frame(ctx);
            });
            assert!(
                !out.shapes.is_empty(),
                "frame at {w}x{h} must produce non-empty paint shapes"
            );
        };

        // 1. Welcome screen across stepless widths/heights
        let mut empty_app = TurnaEditorApp::new_for_test(None, data_root.join("empty"), AppSettings::default());
        for (w, h) in [
            (480.0, 360.0),
            (620.0, 460.0),
            (840.0, 580.0),
            (1180.0, 760.0),
            (1920.0, 1080.0),
        ] {
            step_at_size(&ctx, &mut empty_app, w, h);
        }

        // 2. Loaded workspace across narrow -> ultra-wide + all panes + dialogs
        let mut app = TurnaEditorApp::new_for_test(
            Some(course_dir),
            data_root.join("loaded"),
            AppSettings::default(),
        );
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            apply_theme_with_density(&ctx, mode, false);
            for (w, h) in [(480.0, 360.0), (680.0, 480.0), (960.0, 640.0), (1440.0, 900.0)] {
                for pane in [
                    Pane::CourseTree,
                    Pane::Editor,
                    Pane::Overview,
                    Pane::Teacher,
                    Pane::Resources,
                    Pane::Workshop,
                    Pane::Copilot,
                    Pane::Validation,
                ] {
                    app.workspace.focus_or_open(pane);
                    step_at_size(&ctx, &mut app, w, h);
                }
            }
        }

        // 3. Responsive Settings & Command Palette on very narrow viewport (480x360)
        app.dialogs.settings_dialog.open = true;
        step_at_size(&ctx, &mut app, 480.0, 360.0);
        step_at_size(&ctx, &mut app, 900.0, 620.0);
        app.dialogs.settings_dialog.open = false;

        app.dialogs.palette_state.trigger_open();
        step_at_size(&ctx, &mut app, 480.0, 360.0);
        app.dialogs.palette_state.open = false;
    }

    #[test]
    fn headless_async_save_validate_and_concurrent_edit_reconciliation() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let course_dir = scaffold_temp_course(tmp.path());
        let ctx = make_headless_ctx();
        let mut app = TurnaEditorApp::new_for_test(
            Some(course_dir.clone()),
            tmp.path().join("appdata"),
            AppSettings::default(),
        );
        step_frames(&ctx, &mut app, 1);

        let sid = app.store.bundle.sections[0].id.clone();
        let uid = app.store.bundle.sections[0].units[0].id.clone();
        let lid = app.store.bundle.sections[0].units[0].lessons[0].id.clone();
        app.store
            .rename_lesson(&sid, &uid, &lid, "Async Saved Lesson".to_string());
        assert!(app.store.is_dirty());

        // 1. Trigger background save and render frames until completion
        app.do_save_async();
        assert!(app.save_in_flight);
        for _ in 0..200 {
            step_frames(&ctx, &mut app, 1);
            if !app.save_in_flight {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!app.save_in_flight, "async save did not complete in time");
        assert!(!app.store.is_dirty(), "store should be clean after async save");

        // Verify disk contents match
        let mut reloaded = CourseStore::new();
        reloaded.load(&course_dir).expect("reload after async save");
        assert_eq!(
            reloaded.bundle.sections[0].units[0].lessons[0].name,
            "Async Saved Lesson"
        );

        // 2. Concurrent edit during async save must NOT be clobbered
        app.store
            .rename_lesson(&sid, &uid, &lid, "Saved Version A".to_string());
        app.do_save_async();
        app.store
            .rename_lesson(&sid, &uid, &lid, "Typed While Saving B".to_string());
        for _ in 0..200 {
            step_frames(&ctx, &mut app, 1);
            if !app.save_in_flight {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!app.save_in_flight);
        assert_eq!(
            app.store.bundle.sections[0].units[0].lessons[0].name,
            "Typed While Saving B"
        );
        assert!(
            app.store.is_dirty(),
            "concurrent post-save edit must stay dirty"
        );

        // 3. Background validation completes and opens Validation pane
        app.do_validate_async();
        assert!(app.validate_in_flight);
        for _ in 0..200 {
            step_frames(&ctx, &mut app, 1);
            if !app.validate_in_flight {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!app.validate_in_flight);
        assert!(app.workspace.is_open(Pane::Validation));
    }

    #[test]
    fn headless_stale_background_events_are_dropped() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let course_dir = scaffold_temp_course(tmp.path());
        let mut app = TurnaEditorApp::new_for_test(
            Some(course_dir),
            tmp.path().join("appdata"),
            AppSettings::default(),
        );
        let before_len = app.store.bundle.sections.len();

        // Anki result tagged with another course epoch must not append into the open course.
        let extra_section = app.store.bundle.sections[0].clone();
        app.app_bg_tx
            .send(AppBgEvent::AnkiImportDone {
                epoch: app.open_course_seq.wrapping_add(1),
                result: Ok((vec![extra_section], 1)),
            })
            .expect("send stale anki event");
        app.poll_app_bg_events();
        assert_eq!(app.store.bundle.sections.len(), before_len);

        // Validation result computed against an older store revision must be ignored.
        app.app_bg_tx
            .send(AppBgEvent::ValidateDone {
                seq: app.validate_seq,
                open_course_seq: app.open_course_seq,
                base_revision: app.store.revision().wrapping_add(1),
                problems: Vec::new(),
            })
            .expect("send stale validate event");
        app.poll_app_bg_events();
        assert!(
            app.status_message.contains("过期校验结果"),
            "stale validate should report ignored result, got: {}",
            app.status_message
        );
    }
}

#[cfg(test)]
#[path = "../perf_bench.rs"]
mod perf_bench;
