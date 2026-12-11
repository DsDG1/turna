//! Main single-shell multi-view application for Turna Course Editor (Rust).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    route_user_intent_meta, run_git_skill_summary, run_pos_skill, run_save_pipeline,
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
    apply_theme_with_density, palette, ThemeMode, DANGER_RED, SUCCESS_GREEN, WARN_AMBER,
};
use crate::ui_kit::{
    elevated_card, ghost_button, icon_only_button, inset_panel, pill_badge, primary_button,
    secondary_button, soft_badge, surface_card, toolbar_group, ToastKind, ToastManager,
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
use crate::workspace::{build_dock_style, Pane, WorkspacePreset, WorkspaceState};

pub struct TurnaEditorApp {
    rt: Runtime,
    ai_client: Arc<AiClient>,
    store: CourseStore,
    cli_validator: Option<CourseCliValidator>,
    use_cli_validator: bool,
    settings: AppSettings,
    op_log: OperationLog,
    workspace: WorkspaceState,
    selected: SelectedNode,
    tree_state: TreeState,
    editor_state: EditorState,
    workshop_state: WorkshopState,
    overview_state: OverviewState,
    resources_state: ResourcesState,
    teacher_state: TeacherViewState,
    copilot_state: CopilotState,
    course_plan_state: CoursePlanWindowState,
    delivery_dialog: DeliveryDialogState,
    manifest_dialog: ManifestDialogState,
    audio_dialog: AudioDialogState,
    preview_dialog: PreviewDialogState,
    ai_tools: AiToolsState,
    settings_dialog: SettingsDialogState,
    palette_state: CommandPaletteState,
    new_course_dialog: NewCourseDialogState,
    new_lesson_dialog: NewLessonDialogState,
    pending_dirty_action: Option<PendingDirtyAction>,
    allow_close: bool,
    gallery_mode: bool,
    gallery_tab: u8,
    active_surface: &'static str,
    last_saved_hhmm: Option<String>,
    last_window_title: String,
    status_message: String,
    status_is_error: bool,
    validation_selected: BTreeSet<usize>,
    toasts: ToastManager,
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
        copilot_state.memory = MemoryStore::with_data_root(data_root);
        copilot_state.policy.config = settings.to_policy_config();

        let mut teacher_state = TeacherViewState::default();
        teacher_state.preview_fix_suggest_enabled = settings.experience_preview_fix_suggest;

        let mut app = Self {
            rt,
            ai_client,
            store,
            cli_validator,
            use_cli_validator,
            settings,
            op_log,
            workspace,
            selected: SelectedNode::None,
            tree_state: TreeState::default(),
            editor_state: EditorState::default(),
            workshop_state: WorkshopState::new(workshop_root),
            overview_state: OverviewState::default(),
            resources_state: ResourcesState::default(),
            teacher_state,
            copilot_state,
            course_plan_state: CoursePlanWindowState::new(plans_root),
            delivery_dialog: DeliveryDialogState::default(),
            manifest_dialog: ManifestDialogState::default(),
            audio_dialog: AudioDialogState::default(),
            preview_dialog: PreviewDialogState::default(),
            ai_tools: AiToolsState::default(),
            settings_dialog: SettingsDialogState::default(),
            palette_state: CommandPaletteState::default(),
            new_course_dialog: NewCourseDialogState::default(),
            new_lesson_dialog: NewLessonDialogState::default(),
            pending_dirty_action: None,
            allow_close: false,
            gallery_mode: false,
            gallery_tab: 0,
            active_surface: "editor",
            last_saved_hhmm: None,
            last_window_title: String::new(),
            status_message: "就绪 — 选择或新建本地课程开始创作".to_string(),
            status_is_error: false,
            validation_selected: BTreeSet::new(),
            toasts: ToastManager::default(),
        };

        if let Some(dir) = initial_dir {
            app.open_course_dir_immediate(&dir);
        }
        app
    }

    pub fn enable_gallery_mode(&mut self) {
        self.gallery_mode = true;
    }

    fn today_spend_usd(&self) -> f64 {
        self.ai_client.usage.snapshot().estimated_cost_usd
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

    fn update_window_title(&mut self, ctx: &Context) {
        let title = if self.gallery_mode {
            "Turna UI Kit Gallery".to_string()
        } else if self.store.is_loaded() {
            let name = self
                .store
                .bundle
                .index
                .extra
                .get("title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    self.store
                        .course_dir
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("Turna")
                        .to_string()
                });
            let dirty = if self.store.is_dirty() { "*" } else { "" };
            let saved = self
                .last_saved_hhmm
                .as_ref()
                .map(|hhmm| format!(" · 已保存 {hhmm}"))
                .unwrap_or_default();
            format!("Turna Course Editor — {name}{dirty}{saved}")
        } else {
            "Turna Course Editor".to_string()
        };
        if title != self.last_window_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.last_window_title = title;
        }
    }

    fn render_ui_kit_gallery(&mut self, ctx: &Context) {
        let p = palette(ctx);
        egui::TopBottomPanel::top("gallery_top_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.bg_chrome)
                    .stroke(egui::Stroke::new(1.0_f32, p.border))
                    .inner_margin(egui::Margin::symmetric(14, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    pill_badge(ui, "TURNA UI KIT GALLERY", p.accent, egui::Color32::WHITE);
                    ui.separator();
                    for (idx, lbl) in [
                        (0_u8, "按钮与徽章"),
                        (1_u8, "卡片与面板"),
                        (2_u8, "输入框与控制"),
                        (3_u8, "主题与图标"),
                    ] {
                        if ui.selectable_label(self.gallery_tab == idx, lbl).clicked() {
                            self.gallery_tab = idx;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let next_theme = if self.settings.theme_mode().is_dark() {
                            ThemeMode::Light
                        } else {
                            ThemeMode::Dark
                        };
                        if secondary_button(
                            ui,
                            Some(Icon::Eye),
                            if self.settings.theme_mode().is_dark() {
                                "切换浅色"
                            } else {
                                "切换深色"
                            },
                        )
                        .clicked()
                        {
                            self.settings.set_theme_mode(next_theme);
                            apply_theme_with_density(ctx, next_theme, self.settings.is_compact());
                        }
                        if ui.button("返回工作台").clicked() {
                            self.gallery_mode = false;
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg_canvas))
            .show(ctx, |ui| {
                ScrollArea::vertical().show(ui, |ui| match self.gallery_tab {
                    0 => {
                        surface_card(ui, |ui| {
                            ui.heading("Buttons & Badges");
                            ui.horizontal_wrapped(|ui| {
                                let _ = primary_button(ui, Some(Icon::Save), "Primary 保存");
                                let _ = secondary_button(ui, Some(Icon::Sparkles), "Secondary 润色");
                                let _ = ghost_button(ui, Some(Icon::FolderOpen), "Ghost 打开");
                                let _ = icon_only_button(ui, Icon::RefreshCw, 18.0, false);
                                pill_badge(ui, "P0 阻断", DANGER_RED, egui::Color32::WHITE);
                                pill_badge(ui, "P1 空课", WARN_AMBER, egui::Color32::WHITE);
                                soft_badge(ui, "CEFR A1", p.accent_text);
                            });
                        });
                    }
                    1 => {
                        elevated_card(ui, |ui| {
                            ui.heading("Elevated Card");
                            ui.weak("用于 Welcome Hero 与 Teacher 试做舞台卡片。");
                            inset_panel(ui, |ui| {
                                ui.label("Inset Panel 内部嵌套容器示例");
                            });
                        });
                    }
                    2 => {
                        surface_card(ui, |ui| {
                            ui.heading("Typography & Hierarchy Labels");
                            ui.horizontal_wrapped(|ui| {
                                for k in ["section", "unit", "lesson", "subLessons", "stages", "items"] {
                                    soft_badge(ui, crate::i18n::layer_label(k), p.accent_text);
                                }
                                for lv in ["A1", "A2", "B1", "B2", "C1"] {
                                    pill_badge(ui, crate::i18n::level_label(lv), p.accent, egui::Color32::WHITE);
                                }
                            });
                        });
                    }
                    _ => {
                        surface_card(ui, |ui| {
                            ui.heading("Icons & Palette Swatches");
                            ui.horizontal_wrapped(|ui| {
                                for ic in [
                                    Icon::FolderOpen,
                                    Icon::Plus,
                                    Icon::Save,
                                    Icon::Sparkles,
                                    Icon::BookOpen,
                                    Icon::GraduationCap,
                                    Icon::Check,
                                ] {
                                    ui.add(ic.widget(20.0, p.accent_text));
                                }
                            });
                        });
                    }
                });
            });
    }

    fn is_ai_configured(&self) -> bool {
        let cfg = self.settings.to_ai_config();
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
            self.pending_dirty_action = Some(PendingDirtyAction::OpenDir(dir));
        } else {
            self.open_course_dir_immediate(&dir);
        }
    }

    fn request_new_course_dialog(&mut self) {
        if self.new_course_dialog.target_dir.trim().is_empty()
            && !self.settings.last_init_dir.trim().is_empty()
        {
            self.new_course_dialog.target_dir = self.settings.last_init_dir.clone();
        }
        if self.store.is_dirty() {
            self.pending_dirty_action = Some(PendingDirtyAction::OpenNewCourseDialog);
        } else {
            self.new_course_dialog.open = true;
            self.new_course_dialog.error = None;
        }
    }

    fn open_course_dir_immediate(&mut self, dir: &Path) {
        crate::media_player::stop_audio();
        if self.use_cli_validator && self.cli_validator.is_none() {
            self.cli_validator = CourseCliValidator::discover(Some(dir));
        }
        match self.store.load(dir) {
            Ok(()) => {
                // Full course-switch state teardown across all views & dialogs
                self.editor_state.reset_for_course_switch();
                self.tree_state.reset_for_course_switch();
                self.resources_state.reset_for_course_switch();
                self.teacher_state.reset_for_course_switch();
                self.delivery_dialog.reset_for_course_switch();
                self.audio_dialog.reset_for_course_switch();
                self.preview_dialog.reset_for_course_switch();
                self.validation_selected.clear();
                self.last_saved_hhmm = None;
                self.copilot_state.memory.clear_session();

                self.selected = self
                    .store
                    .bundle
                    .sections
                    .first()
                    .map(|s| SelectedNode::Section(s.id.clone()))
                    .unwrap_or(SelectedNode::None);
                self.overview_state.health.scanned = false;

                // Automatic fast native validation on course open so P0 & badges are accurate immediately
                let _ = self.store.run_validation(&NativeCourseValidator);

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
                self.status_message = format!("已加载课程目录: {}", dir.display());
                self.status_is_error = false;
                self.op_log.record("打开课程", dir.display().to_string());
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

    fn do_save(&mut self) -> bool {
        self.teacher_state.flush_pending_undo(&mut self.store);
        let eff = self.copilot_state.policy.effective_flags();
        let include_brief = self.copilot_state.policy.config.flags.auto_save_brief;
        let run_auto = eff.soft_autopilot_on_save;
        let pipe = match (&self.cli_validator, self.use_cli_validator) {
            (Some(v), true) => run_save_pipeline(&mut self.store, v, run_auto, include_brief),
            _ => run_save_pipeline(
                &mut self.store,
                &NativeCourseValidator,
                run_auto,
                include_brief,
            ),
        };
        let ok = pipe.ok;
        if ok {
            self.last_saved_hhmm = Some(chrono::Local::now().format("%H:%M").to_string());
            if let Some(ref a) = pipe.autopilot_summary {
                if a.total_changes() > 0 {
                    self.copilot_state.bus.metrics.soft_runs += 1;
                }
            }
        }
        let auto_suffix = match &pipe.autopilot_summary {
            Some(a) if a.total_changes() > 0 => format!("（{}）", a.human_summary()),
            _ => String::new(),
        };
        let msg = format!("{}{auto_suffix}", pipe.save_message);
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
            if ok { "保存成功" } else { "保存回滚" },
            self.status_message.clone(),
            self.settings.telemetry_enabled,
        );
        self.flush_experience_telemetry();
        ok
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
        match parse_apkg(&path) {
            Ok(col) => {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("anki");
                let sections = convert_apkg_to_sections(&col, stem, 20);
                if sections.is_empty() {
                    self.set_status("该 .apkg 文件中未解析到可导入的卡片/牌组", true);
                    return;
                }
                let results = apply_bulk_import(&mut self.store, sections, ImportStrategy::AppendAsNew);
                if let Some((first_sid, _)) = results.first() {
                    self.selected = SelectedNode::Section(first_sid.clone());
                    self.workspace.focus_or_open(Pane::Editor);
                }
                self.copilot_state.refresh(&self.store);
                let msg = format!(
                    "已安全导入 Anki 牌组：新增 {} 个章节（含 {} 张卡片，自动去重 ID 并支持单步 Ctrl+Z 撤销）",
                    results.len(),
                    col.cards.len()
                );
                self.op_log.record_with_telemetry(
                    "导入 Anki",
                    msg.clone(),
                    self.settings.telemetry_enabled,
                );
                self.set_status(msg, false);
            }
            Err(e) => {
                self.set_status(format!("导入 .apkg 失败: {e}"), true);
            }
        }
    }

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

    fn execute_palette_action(&mut self, ctx: &Context, action: PaletteAction) {
        match action {
            PaletteAction::SwitchEditor => self.workspace.focus_or_open(Pane::Editor),
            PaletteAction::SwitchWorkshop => self.workspace.focus_or_open(Pane::Workshop),
            PaletteAction::SwitchOverview => self.workspace.focus_or_open(Pane::Overview),
            PaletteAction::SwitchResources => self.workspace.focus_or_open(Pane::Resources),
            PaletteAction::SwitchTeacher => self.workspace.focus_or_open(Pane::Teacher),
            PaletteAction::ToggleValidationPane => self.workspace.toggle_pane(Pane::Validation),
            PaletteAction::ApplyWorkspacePreset(preset) => {
                self.workspace.apply_preset(preset);
                self.set_status(format!("已切换工作区布局：{}", preset.short_label()), false);
            }
            PaletteAction::ResetWorkspaceLayout => {
                self.workspace.reset_layout();
                self.set_status("已重置当前工作区布局", false);
            }
            PaletteAction::OpenCoursePlan => self.course_plan_state.open = true,
            PaletteAction::OpenDeliveryCheck => {
                self.open_delivery_dialog();
            }
            PaletteAction::OpenAudioGenerator => {
                if self.store.is_loaded() {
                    self.audio_dialog.scan(&self.store, &self.settings);
                    self.audio_dialog.open = true;
                }
            }
            PaletteAction::OpenWebPreview => {
                if self.store.is_loaded() {
                    self.preview_dialog.open = true;
                }
            }
            PaletteAction::ToggleCopilot => {
                self.workspace.toggle_pane(Pane::Copilot);
                self.copilot_state.open = self.workspace.is_open(Pane::Copilot);
                if self.copilot_state.open {
                    self.copilot_state.refresh(&self.store);
                }
            }
            PaletteAction::RunSoftAutopilot => {
                if self.store.is_loaded() {
                    let s = run_soft_autopilot(&mut self.store);
                    self.status_message = s.human_summary();
                    self.status_is_error = false;
                    self.copilot_state.refresh(&self.store);
                }
            }
            PaletteAction::OpenCourseDir => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.request_open_course_dir(dir);
                }
            }
            PaletteAction::NewCourse => self.request_new_course_dialog(),
            PaletteAction::ImportAnkiApkg => self.do_import_anki_apkg(),
            PaletteAction::TriggerVoiceInput => {
                let dec = self
                    .copilot_state
                    .policy
                    .evaluate("voice.capture", false, false, 0.0);
                if let PolicyDecision::Deny(msg) = dec {
                    self.set_status(msg, true);
                } else {
                    let lang = self.store.bundle.index.language.clone();
                    self.copilot_state.start_voice_capture(
                        self.settings.voice_whisper_cli.clone(),
                        true,
                        lang,
                    );
                }
            }
            PaletteAction::ExecuteIntent(raw) => {
                let meta = route_user_intent_meta(&raw, &self.store);
                self.copilot_state.memory.session.push_intent(&raw);
                if raw.trim_start().starts_with('/') {
                    let base = raw.split_whitespace().next().unwrap_or(&raw);
                    self.copilot_state.memory.record_slash(
                        base,
                        self.copilot_state
                            .policy
                            .config
                            .flags
                            .persist_author_memory,
                    );
                }
                self.copilot_state.bus.metrics.commands_executed += 1;
                self.handle_routed_intent(meta.intent);
            }
            PaletteAction::SaveCourse => {
                if self.store.is_loaded() {
                    self.do_save();
                }
            }
            PaletteAction::ValidateCourse => {
                if self.store.is_loaded() {
                    self.do_validate();
                }
            }
            PaletteAction::RunHealthAudit => {
                if self.store.is_loaded() {
                    self.workspace.focus_or_open(Pane::Overview);
                    self.overview_state.show_health = true;
                    self.overview_state.health.refresh(&self.store);
                    self.op_log.record(
                        "课程体检",
                        format!("{} 项发现", self.overview_state.health.findings.len()),
                    );
                }
            }
            PaletteAction::OpenSettings => self.settings_dialog.open = true,
            PaletteAction::ToggleTheme => {
                let next = if self.settings.theme_mode().is_dark() {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                };
                self.settings.set_theme_mode(next);
                apply_theme_with_density(ctx, next, self.settings.is_compact());
                self.settings.save();
            }
            PaletteAction::ToggleSidebar => {
                self.workspace.toggle_pane(Pane::CourseTree);
            }
            PaletteAction::SelectNode(node) => {
                self.selected = node;
                self.workspace.focus_or_open(Pane::Editor);
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        let wants_kb = ctx.wants_keyboard_input();
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::J) {
                self.workspace.toggle_pane(Pane::Copilot);
                self.copilot_state.open = self.workspace.is_open(Pane::Copilot);
                if self.copilot_state.open {
                    self.copilot_state.refresh(&self.store);
                }
            }
            if i.consume_key(Modifiers::COMMAND, Key::K) {
                self.palette_state.trigger_open();
            }
            if i.consume_key(Modifiers::COMMAND, Key::Comma) {
                self.settings_dialog.open = !self.settings_dialog.open;
            }
            if i.consume_key(Modifiers::COMMAND, Key::S) && self.store.is_loaded() {
                self.do_save();
            }
            if !wants_kb {
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) {
                    if self.store.redo() {
                        self.set_status("已重做", false);
                    }
                } else if i.consume_key(Modifiers::COMMAND, Key::Z) && self.store.undo() {
                    self.set_status("已撤销", false);
                }
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num1) {
                self.workspace.focus_or_open(Pane::Editor);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num2) {
                self.workspace.focus_or_open(Pane::Workshop);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num3) {
                self.workspace.focus_or_open(Pane::Overview);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num4) {
                self.workspace.focus_or_open(Pane::Resources);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num5) {
                self.workspace.focus_or_open(Pane::Teacher);
            }
            if i.consume_key(Modifiers::COMMAND, Key::B) {
                self.workspace.toggle_pane(Pane::CourseTree);
            }
            if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::M) {
                self.workspace.toggle_pane(Pane::Validation);
            }
            if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::D) {
                let msg = self.copilot_state.policy.emergency_demote();
                self.settings.experience_mode = "copilot".to_string();
                self.settings.experience_flags.dangerous_skill_lock = true;
                self.settings.save();
                self.copilot_state.last_feedback = Some(msg.clone());
                self.copilot_state.refresh(&self.store);
                self.set_status(msg, false);
            } else if i.consume_key(Modifiers::COMMAND, Key::D) && !wants_kb {
                if !self.tree_state.multi_selected.is_empty() {
                    let targets: Vec<(String, String, String)> =
                        self.tree_state.multi_selected.iter().cloned().collect();
                    let mut cloned = 0usize;
                    let mut last_node = None;
                    for (sid, uid, lid) in targets {
                        if let Some(new_id) = self.store.clone_lesson(&sid, &uid, &lid) {
                            cloned += 1;
                            last_node = Some(SelectedNode::Lesson {
                                section_id: sid,
                                unit_id: uid,
                                lesson_id: new_id,
                            });
                        }
                    }
                    if let Some(n) = last_node {
                        self.selected = n;
                    }
                    self.set_status(format!("已批量克隆 {cloned} 节课时"), false);
                } else {
                    match self.selected.clone() {
                        SelectedNode::Lesson {
                            section_id,
                            unit_id,
                            lesson_id,
                        } => {
                            if let Some(new_id) =
                                self.store.clone_lesson(&section_id, &unit_id, &lesson_id)
                            {
                                self.selected = SelectedNode::Lesson {
                                    section_id,
                                    unit_id,
                                    lesson_id: new_id,
                                };
                                self.set_status("已克隆课时", false);
                            }
                        }
                        SelectedNode::Unit { .. } | SelectedNode::Section(_) => {
                            self.set_status(
                                "Ctrl+D 快捷克隆仅针对课时生效；可在课程树右键克隆单元或章节",
                                false,
                            );
                        }
                        SelectedNode::None => {}
                    }
                }
            }
        });
    }
}

impl eframe::App for TurnaEditorApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.render_frame(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        crate::media_player::stop_audio();
        self.flush_experience_telemetry();
        self.settings.save();
        self.workspace.save();
    }
}

impl TurnaEditorApp {
    pub(crate) fn render_frame(&mut self, ctx: &Context) {
        // Persist latest window geometry / maximized state for clean restoration on next launch
        ctx.input(|i| {
            let vp = i.viewport();
            if let Some(max) = vp.maximized {
                self.settings.window_maximized = max;
            }
            if !self.settings.window_maximized {
                if let Some(rect) = vp.inner_rect {
                    if rect.width() >= 600.0 && rect.height() >= 400.0 {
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
                self.pending_dirty_action = Some(PendingDirtyAction::CloseApp);
            }
        }

        self.handle_shortcuts(ctx);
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
                    let ai_cfg = self.settings.to_ai_config();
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

        let err_count = self
            .store
            .last_problems
            .iter()
            .filter(|p| p.level == ProblemLevel::Error)
            .count();

        let p = palette(ctx);

        // Top IDE Toolbar — grouped into clean pill clusters on a distinct chrome bar
        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.bg_chrome)
                    .stroke(egui::Stroke::new(1.0_f32, p.border))
                    .inner_margin(egui::Margin::symmetric(14, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    pill_badge(ui, "TURNA STUDIO", p.accent, egui::Color32::WHITE);
                    if self.store.is_loaded() {
                        let lang = self.store.bundle.index.language.to_uppercase();
                        soft_badge(ui, &lang, p.accent_text);
                        if self.store.is_dirty() {
                            soft_badge(ui, "● 未保存", p.warn);
                        }
                    }

                    // Group 1: File & History
                    toolbar_group(ui, |ui| {
                        if ghost_button(ui, Some(Icon::FolderOpen), "打开")
                            .on_hover_text("打开本地课程目录")
                            .clicked()
                        {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                self.request_open_course_dir(dir);
                            }
                        }

                        if ghost_button(ui, Some(Icon::Plus), "新建")
                            .on_hover_text("初始化新课程目录")
                            .clicked()
                        {
                            self.request_new_course_dialog();
                        }

                        if self.store.is_loaded()
                            && ghost_button(ui, Some(Icon::Download), "导入 Anki")
                                .on_hover_text("导入 Anki 牌组 (.apkg) 转为课程章节")
                                .clicked()
                        {
                            self.do_import_anki_apkg();
                        }

                        if !self.settings.recent_dirs.is_empty() {
                            let recent_clone = self.settings.recent_dirs.clone();
                            ui.menu_button("最近 ▾", |ui| {
                                for dir_str in recent_clone {
                                    let rel = self
                                        .settings
                                        .recent_dir_relative_time(&dir_str)
                                        .map(|r| format!(" ({r})"))
                                        .unwrap_or_default();
                                    if ui.button(format!("{dir_str}{rel}")).clicked() {
                                        self.request_open_course_dir(PathBuf::from(&dir_str));
                                        ui.close_menu();
                                    }
                                }
                            });
                        }

                        ui.separator();

                        if ui
                            .add_enabled(self.store.can_undo(), egui::Button::new("↩"))
                            .on_hover_text("撤销 (Ctrl+Z)")
                            .clicked()
                        {
                            self.store.undo();
                        }
                        if ui
                            .add_enabled(self.store.can_redo(), egui::Button::new("↪"))
                            .on_hover_text("重做 (Ctrl+Shift+Z)")
                            .clicked()
                        {
                            self.store.redo();
                        }
                    });

                    // Group 2: Workspace Layout & Windows
                    toolbar_group(ui, |ui| {
                        ui.menu_button("窗口 ▾", |ui| {
                            ui.set_min_width(220.0);
                            for pane in Pane::ALL {
                                let is_open = self.workspace.is_open(pane);
                                ui.horizontal(|ui| {
                                    let label = match pane.shortcut_hint() {
                                        Some(sc) => format!("{}  ({})", pane.title(), sc),
                                        None => pane.title().to_string(),
                                    };
                                    let mut checked = is_open;
                                    if ui.checkbox(&mut checked, label).changed() {
                                        self.workspace.toggle_pane(pane);
                                        if pane == Pane::Copilot
                                            && self.workspace.is_open(Pane::Copilot)
                                        {
                                            self.copilot_state.refresh(&self.store);
                                        }
                                        self.workspace.save();
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .small_button("↗")
                                                .on_hover_text("以独立浮窗打开")
                                                .clicked()
                                            {
                                                self.workspace.open_floating(pane);
                                                if pane == Pane::Copilot {
                                                    self.copilot_state.refresh(&self.store);
                                                }
                                                self.workspace.save();
                                                ui.close_menu();
                                            }
                                        },
                                    );
                                });
                            }
                        });

                        ui.menu_button(
                            format!("布局: {} ▾", self.workspace.active_preset.short_label()),
                            |ui| {
                                ui.set_min_width(250.0);
                                for preset in WorkspacePreset::ALL {
                                    let selected = self.workspace.active_preset == preset;
                                    if ui.selectable_label(selected, preset.label()).clicked() {
                                        self.workspace.apply_preset(preset);
                                        self.set_status(
                                            format!("已切换工作区布局：{}", preset.short_label()),
                                            false,
                                        );
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                                if ui.button("↺ 重置当前布局").clicked() {
                                    self.workspace.reset_layout();
                                    self.set_status("已重置当前工作区布局", false);
                                    ui.close_menu();
                                }
                            },
                        );
                    });

                    // Group 3: Authoring, AI & Publishing Tools
                    toolbar_group(ui, |ui| {
                        if self.store.is_loaded()
                            && ghost_button(ui, Some(Icon::CheckCircle), "校验")
                                .on_hover_text("运行原生 Schema 校验与 Lint")
                                .clicked()
                        {
                            self.do_validate();
                        }

                        if ghost_button(ui, Some(Icon::Map), "规划")
                            .on_hover_text("整门课程规划窗口")
                            .clicked()
                        {
                            self.course_plan_state.open = true;
                        }

                        ui.menu_button("AI 工具 ▾", |ui| {
                            if ui
                                .add_enabled(
                                    self.store.is_loaded(),
                                    egui::Button::new("✏ 单节点 AI 局部编辑..."),
                                )
                                .clicked()
                            {
                                let target = self.selected.clone();
                                self.ai_tools.open_node_edit(target, "");
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    self.store.is_loaded(),
                                    egui::Button::new("🎯 质量专项战役 (最差 N 章)"),
                                )
                                .clicked()
                            {
                                self.ai_tools.open_quality_campaign(&self.store);
                                ui.close_menu();
                            }
                            if ui.button("🩺 AI 错误诊断分析器").clicked() {
                                let sample = self
                                    .store
                                    .last_problems
                                    .iter()
                                    .take(5)
                                    .map(|p| format!("[{}] {}", p.path, p.message))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                self.ai_tools.open_error_analyzer(
                                    sample,
                                    "Turna 课程校验/加载诊断".to_string(),
                                );
                                ui.close_menu();
                            }
                        });

                        ui.menu_button("发布 ▾", |ui| {
                            if ui
                                .add_enabled(
                                    self.store.is_loaded(),
                                    egui::Button::new("📋 定稿、确认与 App 交付"),
                                )
                                .clicked()
                            {
                                self.open_delivery_dialog();
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    self.store.is_loaded(),
                                    egui::Button::new("🖼 媒体与音频清单审校"),
                                )
                                .clicked()
                            {
                                self.manifest_dialog.open_and_load(&self.store);
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    self.store.is_loaded(),
                                    egui::Button::new("🔊 生成听力音频 (MiniMax TTS)"),
                                )
                                .clicked()
                            {
                                self.audio_dialog.scan(&self.store, &self.settings);
                                self.audio_dialog.open = true;
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    self.store.is_loaded(),
                                    egui::Button::new("🌐 网页预览、审校留言与发布"),
                                )
                                .clicked()
                            {
                                self.preview_dialog.refresh_feedback(&self.store);
                                self.preview_dialog.open = true;
                                ui.close_menu();
                            }
                        });
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        toolbar_group(ui, |ui| {
                            if icon_only_button(
                                ui,
                                Icon::Settings,
                                16.0,
                                self.settings_dialog.open,
                            )
                            .on_hover_text("偏好与设置 (Ctrl+,)")
                            .clicked()
                            {
                                self.settings_dialog.open = true;
                            }
                            let next_theme = if self.settings.theme_mode().is_dark() {
                                ThemeMode::Light
                            } else {
                                ThemeMode::Dark
                            };
                            if ghost_button(
                                ui,
                                Some(Icon::Eye),
                                if self.settings.theme_mode().is_dark() {
                                    "浅色"
                                } else {
                                    "深色"
                                },
                            )
                            .on_hover_text("快速切换深浅主题")
                            .clicked()
                            {
                                self.settings.set_theme_mode(next_theme);
                                apply_theme_with_density(
                                    ctx,
                                    next_theme,
                                    self.settings.is_compact(),
                                );
                                self.settings.save();
                            }
                        });

                        if secondary_button(ui, Some(Icon::Search), "命令 Ctrl+K")
                            .on_hover_text("打开命令面板 (Ctrl+K)")
                            .clicked()
                        {
                            self.palette_state.trigger_open();
                        }
                        if self.store.is_loaded() {
                            let save_resp = if self.store.is_dirty() {
                                primary_button(ui, Some(Icon::Save), "保存 *")
                            } else {
                                secondary_button(ui, Some(Icon::Save), "保存")
                            };
                            if save_resp
                                .on_hover_text("Ctrl+S：原子暂存 → 原生校验 → 失败自动回滚")
                                .clicked()
                            {
                                self.do_save();
                            }
                        }
                    });
                });
            });

        // Bottom status bar + optional PreviewHost strip on distinct chrome surface
        let mut preview_outcome = PreviewHostOutcome::None;
        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.bg_chrome)
                    .stroke(egui::Stroke::new(1.0_f32, p.border))
                    .inner_margin(egui::Margin::symmetric(14, 6)),
            )
            .show(ctx, |ui| {
            preview_outcome = show_preview_host_strip(ui, &mut self.copilot_state);

            ui.horizontal(|ui| {
                let color = if self.status_is_error {
                    DANGER_RED
                } else {
                    ui.visuals().text_color()
                };
                ui.colored_label(color, &self.status_message);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(ref hhmm) = self.last_saved_hhmm {
                        ui.label(RichText::new(format!("已保存 {hhmm}")).small().weak());
                        ui.separator();
                    }
                    let cli_state = if self.use_cli_validator && self.cli_validator.is_some() {
                        "校验引擎: course_cli (对比模式)"
                    } else {
                        "校验引擎: 原生 Rust (零 Python 依赖)"
                    };
                    ui.label(RichText::new(cli_state).small().weak());
                    ui.separator();
                    show_job_tray_button(ui, &mut self.copilot_state);
                    ui.separator();
                    let label = if err_count > 0 {
                        format!("⚠ 问题 ({err_count})")
                    } else {
                        format!("校验面板 ({})", self.store.last_problems.len())
                    };
                    if ui
                        .small_button(label)
                        .on_hover_text("打开或聚焦校验问题窗口 (Ctrl+Shift+M)")
                        .clicked()
                    {
                        self.workspace.focus_or_open(Pane::Validation);
                    }
                });
            });
        });

        match preview_outcome {
            PreviewHostOutcome::None => {}
            PreviewHostOutcome::ConfirmSuggestion(act) => {
                self.apply_suggestion_action(act);
            }
            PreviewHostOutcome::ApplyPendingPatch {
                title,
                skill_id,
                patch,
                snapshot,
            } => {
                match snapshot.apply_patch_atomic(&mut self.store, &patch) {
                    Ok(n) => {
                        project_section_shells(
                            &mut self.store.bundle.index,
                            &self.store.bundle.sections,
                        );
                        self.copilot_state.bus.push_timeline_entry(
                            &skill_id,
                            format!("应用补丁：{title}（{n} 处变更）"),
                            &skill_id,
                            "",
                            "Ctrl+Z 可撤销",
                            false,
                        );
                        let msg = format!("✅ 已应用补丁：{title}（{n} 处变更，支持 Ctrl+Z 撤销）");
                        self.set_status(msg.clone(), false);
                        self.copilot_state.last_feedback = Some(msg);
                        self.copilot_state.refresh(&self.store);
                    }
                    Err(e) => {
                        self.set_status(format!("应用补丁失败：{e}"), true);
                        self.copilot_state.last_feedback = Some(format!("⚠ 应用补丁失败：{e}"));
                    }
                }
            }
        }

        // Sync Copilot open state & handle quick `[` / `]` suggestion navigation
        self.copilot_state.open = self.workspace.is_open(Pane::Copilot);
        if self.copilot_state.open && !ctx.wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(Key::OpenBracket)) {
                self.copilot_state.select_prev();
            }
            if ctx.input(|i| i.key_pressed(Key::CloseBracket)) {
                self.copilot_state.select_next();
            }
        }

        // Sync ContextBus focus snapshot for Editor / Copilot
        let (fs, fu, fl) = match &self.selected {
            SelectedNode::Section(s) => (Some(s.clone()), None, None),
            SelectedNode::Unit { section_id, unit_id } => {
                (Some(section_id.clone()), Some(unit_id.clone()), None)
            }
            SelectedNode::Lesson {
                section_id,
                unit_id,
                lesson_id,
            } => (
                Some(section_id.clone()),
                Some(unit_id.clone()),
                Some(lesson_id.clone()),
            ),
            SelectedNode::None => (None, None, None),
        };
        self.copilot_state.ambient_enabled = self.settings.experience_ambient_enabled;
        self.copilot_state.suggestion_ctx.workshop_unfinished_drafts =
            usize::from(self.workshop_state.has_unfinished_draft());
        self.copilot_state.suggestion_ctx.workshop_attachments =
            self.workshop_state.attachments.len();
        self.copilot_state.suggestion_ctx.workshop_image_attachments =
            self.workshop_state.image_attachment_count();
        self.copilot_state.suggestion_ctx.selected_resource_count =
            self.resources_state.selected_ids.len();
        self.active_surface = self.workspace.focused_surface_name();
        self.copilot_state.bus.update_focus_full(
            self.active_surface,
            self.active_surface,
            fs,
            fu,
            fl,
            Vec::new(),
        );

        // Main dockable multi-window workspace (or Welcome screen when no course is loaded and Workshop isn't open)
        let mut deferred_actions: Vec<DeferredAppAction> = Vec::new();
        let show_welcome = !self.store.is_loaded() && !self.workspace.is_open(Pane::Workshop);

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg_canvas))
            .show(ctx, |ui| {
                if show_welcome {
                    ScrollArea::vertical().show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(48.0);
                            pill_badge(
                                ui,
                                "TURNA COURSE STUDIO · NATIVE RUST",
                                p.accent,
                                egui::Color32::WHITE,
                            );
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("欢迎使用 Turna 课程创作工作台")
                                    .size(24.0)
                                    .strong()
                                    .color(p.text),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(
                                    "零 Python 依赖 · 可停靠多窗口工作区 · 17 种互动题型 · AI 工坊与定稿交付",
                                )
                                .size(13.5)
                                .color(p.text_secondary),
                            );
                            ui.add_space(28.0);

                            // 3 Hero Action Cards
                            let max_w = ui.available_width().min(780.0);
                            ui.allocate_ui(egui::vec2(max_w, 150.0), |ui| {
                                ui.columns(3, |cols| {
                                    elevated_card(&mut cols[0], |ui| {
                                        ui.add(Icon::FolderOpen.widget(24.0, p.accent_text));
                                        ui.add_space(8.0);
                                        ui.label(RichText::new("打开本地课程").size(15.0).strong());
                                        ui.label(
                                            RichText::new("选择含 index.json 的课程目录")
                                                .size(12.0)
                                                .color(p.text_secondary),
                                        );
                                        ui.add_space(10.0);
                                        if primary_button(
                                            ui,
                                            Some(Icon::FolderOpen),
                                            "打开目录...",
                                        )
                                        .clicked()
                                        {
                                            if let Some(dir) = rfd::FileDialog::new().pick_folder()
                                            {
                                                self.request_open_course_dir(dir);
                                            }
                                        }
                                    });
                                    elevated_card(&mut cols[1], |ui| {
                                        ui.add(Icon::Plus.widget(24.0, p.accent_text));
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("新建课程脚手架").size(15.0).strong(),
                                        );
                                        ui.label(
                                            RichText::new("一键初始化标准目录与示例课")
                                                .size(12.0)
                                                .color(p.text_secondary),
                                        );
                                        ui.add_space(10.0);
                                        if secondary_button(ui, Some(Icon::Plus), "新建课程...")
                                            .clicked()
                                        {
                                            self.request_new_course_dialog();
                                        }
                                    });
                                    elevated_card(&mut cols[2], |ui| {
                                        ui.add(Icon::Sparkles.widget(24.0, p.accent_text));
                                        ui.add_space(8.0);
                                        ui.label(RichText::new("AI 课程工坊").size(15.0).strong());
                                        ui.label(
                                            RichText::new("导入教材抽取知识点并生成草稿")
                                                .size(12.0)
                                                .color(p.text_secondary),
                                        );
                                        ui.add_space(10.0);
                                        if secondary_button(ui, Some(Icon::Sparkles), "进入工坊")
                                            .clicked()
                                        {
                                            self.workspace.focus_or_open(Pane::Workshop);
                                        }
                                    });
                                });
                            });

                            if !self.settings.recent_dirs.is_empty() {
                                ui.add_space(24.0);
                                let recent = self.settings.recent_dirs.clone();
                                ui.allocate_ui(egui::vec2(max_w, 240.0), |ui| {
                                    surface_card(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.add(Icon::Clock.widget(15.0, p.accent_text));
                                            ui.label(
                                                RichText::new("最近打开的课程仓库")
                                                    .size(14.0)
                                                    .strong()
                                                    .color(p.text),
                                            );
                                        });
                                        ui.add_space(6.0);
                                        for d in recent.into_iter().take(6) {
                                            let name = Path::new(&d)
                                                .file_name()
                                                .and_then(|s| s.to_str())
                                                .unwrap_or(&d)
                                                .to_string();
                                            ui.horizontal(|ui| {
                                                ui.add(Icon::Folder.widget(14.0, p.text_muted));
                                                if ui
                                                    .selectable_label(
                                                        false,
                                                        RichText::new(&name).strong(),
                                                    )
                                                    .clicked()
                                                {
                                                    self.request_open_course_dir(PathBuf::from(&d));
                                                }
                                                let rel = self
                                                    .settings
                                                    .recent_dir_relative_time(&d)
                                                    .map(|r| format!(" ({r})"))
                                                    .unwrap_or_default();
                                                ui.label(
                                                    RichText::new(format!("{d}{rel}"))
                                                        .size(11.5)
                                                        .color(p.text_muted),
                                                );
                                            });
                                        }
                                    });
                                });
                            }
                        });
                    });
                    return;
                }

                let ai_cfg = self.settings.to_ai_config();
                let dock_style = build_dock_style(ctx);
                let mut viewer = TurnaDockViewer {
                    ctx,
                    rt: &self.rt,
                    ai_client: &self.ai_client,
                    ai_cfg: &ai_cfg,
                    settings: &self.settings,
                    store: &mut self.store,
                    selected: &mut self.selected,
                    tree_state: &mut self.tree_state,
                    editor_state: &mut self.editor_state,
                    workshop_state: &mut self.workshop_state,
                    overview_state: &mut self.overview_state,
                    resources_state: &mut self.resources_state,
                    teacher_state: &mut self.teacher_state,
                    copilot_state: &mut self.copilot_state,
                    validation_selected: &mut self.validation_selected,
                    err_count,
                    deferred: &mut deferred_actions,
                };

                DockArea::new(&mut self.workspace.dock_state)
                    .style(dock_style)
                    .draggable_tabs(true)
                    .show_close_buttons(true)
                    .show_leaf_collapse_buttons(true)
                    .show_leaf_close_all_buttons(false)
                    .show_add_buttons(true)
                    .show_add_popup(true)
                    .show_inside(ui, &mut viewer);
            });

        for action in deferred_actions {
            self.handle_deferred_action(action);
        }

        // Modals: Delivery, Audio TTS, Web Preview, Course Plan, Settings, Command Palette, New Course, New Lesson, Unsaved
        match show_new_lesson_dialog(ctx, &mut self.store, &mut self.new_lesson_dialog) {
            NewLessonOutcome::None => {}
            NewLessonOutcome::Created {
                section_id,
                unit_id,
                lesson_id,
                trigger_ai,
            } => {
                self.selected = SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                };
                self.workspace.focus_or_open(Pane::Editor);
                if trigger_ai {
                    self.ai_tools.open_node_edit(
                        self.selected.clone(),
                        "请为这节新建课时生成完整、符合 CEFR 等级规范的教学内容与互动题项",
                    );
                }
                self.set_status("已创建新课时", false);
            }
        }
        match show_delivery_dialog(ctx, &mut self.delivery_dialog, &mut self.store) {
            DeliveryDialogAction::None => {}
            DeliveryDialogAction::OpenManifestEditor => {
                self.manifest_dialog.open_and_load(&self.store);
            }
        }
        if self.delivery_dialog.pending_reload_course {
            self.delivery_dialog.pending_reload_course = false;
            if let Some(dir) = self.store.course_dir.clone() {
                let keep_open = self.delivery_dialog.open;
                let saved_msg = self.delivery_dialog.status_msg.clone();
                self.open_course_dir_immediate(&dir);
                if keep_open {
                    self.delivery_dialog.open = true;
                    self.delivery_dialog.status_msg = saved_msg;
                    self.delivery_dialog.run_check(&self.store);
                }
            }
        }
        if show_manifest_dialog(ctx, &mut self.manifest_dialog, &self.store) {
            self.delivery_dialog.refresh_async(&self.store);
        }
        show_audio_dialog(
            ctx,
            &mut self.audio_dialog,
            &mut self.store,
            &mut self.settings,
            &self.rt,
        );
        match show_preview_dialog(
            ctx,
            &mut self.preview_dialog,
            &self.store,
            &mut self.settings,
            &self.rt,
        ) {
            PreviewDialogAction::None => {}
            PreviewDialogAction::RequestAiRevisionFromFeedback {
                section_id,
                prompt,
                feedback_ids,
                expected_section_hash,
            } => {
                let fb_cnt = feedback_ids.len();
                self.selected = SelectedNode::Section(section_id.clone());
                self.ai_tools.open_feedback_revision(
                    section_id,
                    &prompt,
                    feedback_ids,
                    expected_section_hash,
                );
                self.set_status(
                    format!("已载入 {fb_cnt} 条审校批注至 AI 局部编辑器"),
                    false,
                );
            }
        }

        let ai_cfg = self.settings.to_ai_config();
        match show_ai_tools_dialogs(
            ctx,
            &mut self.ai_tools,
            &mut self.store,
            &self.op_log,
            &self.ai_client,
            &ai_cfg,
            &self.rt,
        ) {
            AiToolsExternalAction::None => {}
            AiToolsExternalAction::JumpToNode(node) => {
                self.selected = node;
                self.workspace.focus_or_open(Pane::Editor);
            }
            AiToolsExternalAction::Applied {
                message,
                section_id,
                feedback_ids,
            } => {
                self.set_status(message, false);
                self.copilot_state.refresh(&self.store);
                self.preview_dialog.on_course_updated_after_ai_apply(
                    &self.store,
                    section_id.as_deref(),
                    &feedback_ids,
                );
            }
        }
        match show_course_plan_window(
            ctx,
            &mut self.course_plan_state,
            &mut self.store,
            &self.ai_client,
            &ai_cfg,
            &self.rt,
        ) {
            CoursePlanAction::None => {}
            CoursePlanAction::JumpToNode(target) => {
                self.selected = target;
                self.workspace.focus_or_open(Pane::Editor);
            }
            CoursePlanAction::OpenWebPreview(sec_id) => {
                self.preview_dialog
                    .open_for_section(&self.store, &self.settings, &sec_id);
            }
        }

        if let Some(msg) = show_goal_sandbox_dialog(
            ctx,
            &mut self.copilot_state,
            &mut self.store,
            &self.ai_client,
            &ai_cfg,
            &self.rt,
            today_spend_usd,
        ) {
            self.set_status(msg, false);
            self.copilot_state.refresh(&self.store);
        }

        let cur_sec = match &self.selected {
            SelectedNode::Section(s)
            | SelectedNode::Unit { section_id: s, .. }
            | SelectedNode::Lesson { section_id: s, .. } => Some(s.as_str()),
            SelectedNode::None => None,
        };
        if let Some(msg) =
            show_experience_review_modals(ctx, &mut self.copilot_state, &mut self.store, cur_sec)
        {
            self.set_status(msg, false);
            self.copilot_state.refresh(&self.store);
        }
        if let Some(node_id) = show_job_tray_window(ctx, &mut self.copilot_state) {
            if let Some((sid, uid, lid)) = self.store.locate_node_by_path(&node_id) {
                self.selected = match (uid, lid) {
                    (Some(u), Some(l)) => SelectedNode::Lesson {
                        section_id: sid,
                        unit_id: u,
                        lesson_id: l,
                    },
                    (Some(u), None) => SelectedNode::Unit {
                        section_id: sid,
                        unit_id: u,
                    },
                    _ => SelectedNode::Section(sid),
                };
                self.workspace.focus_or_open(Pane::Editor);
            }
        }

        if show_settings_dialog(
            ctx,
            &mut self.settings_dialog,
            &mut self.settings,
            &mut self.op_log,
            &self.ai_client,
            &mut self.copilot_state.bus,
            &self.rt,
        ) {
            self.store.max_undo = self.settings.max_undo;
            self.teacher_state.preview_fix_suggest_enabled =
                self.settings.experience_preview_fix_suggest;
            self.copilot_state.ambient_enabled = self.settings.experience_ambient_enabled;
            self.copilot_state.policy.config = self.settings.to_policy_config();
            self.copilot_state.refresh(&self.store);
        }

        let recent_intents: Vec<String> = self
            .copilot_state
            .memory
            .session
            .recent_intents
            .iter()
            .cloned()
            .collect();
        if let Some(action) = show_command_palette(
            ctx,
            &mut self.palette_state,
            &self.store,
            self.copilot_state.policy.config.flags.allow_voice_skill,
            &recent_intents,
        ) {
            self.execute_palette_action(ctx, action);
        }

        if let Some((dir, cfg)) = show_new_course_dialog(ctx, &mut self.new_course_dialog) {
            self.create_and_open_course(dir, cfg);
        }

        if let Some(decision) = show_unsaved_dialog(ctx, self.pending_dirty_action.as_ref()) {
            let pending = self.pending_dirty_action.take();
            match decision {
                UnsavedDecision::Cancel => {}
                UnsavedDecision::SaveAndProceed => {
                    if self.do_save() {
                        if let Some(act) = pending {
                            self.apply_pending_action(ctx, act);
                        }
                    }
                }
                UnsavedDecision::DiscardAndProceed => {
                    if let Some(act) = pending {
                        self.apply_pending_action(ctx, act);
                    }
                }
            }
        }
        // Render non-blocking Toast notification overlay
        self.toasts.show(ctx);
    }
}

impl TurnaEditorApp {
    fn open_delivery_dialog(&mut self) {
        if !self.store.is_loaded() {
            return;
        }
        self.delivery_dialog.teacher_mode = self.workspace.is_open(Pane::Teacher);
        self.delivery_dialog.publish_brief =
            if self.copilot_state.policy.config.flags.auto_publish_brief {
                build_publish_brief(&self.store)
            } else {
                String::new()
            };
        self.delivery_dialog.run_check(&self.store);
        self.delivery_dialog.open = true;
    }
    fn apply_pending_action(&mut self, ctx: &Context, act: PendingDirtyAction) {
        match act {
            PendingDirtyAction::OpenDir(dir) => self.open_course_dir_immediate(&dir),
            PendingDirtyAction::OpenNewCourseDialog => {
                if self.new_course_dialog.target_dir.trim().is_empty()
                    && !self.settings.last_init_dir.trim().is_empty()
                {
                    self.new_course_dialog.target_dir = self.settings.last_init_dir.clone();
                }
                self.new_course_dialog.open = true;
                self.new_course_dialog.error = None;
            }
            PendingDirtyAction::CloseApp => {
                self.allow_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn apply_suggestion_action(&mut self, action: SuggestionAction) {
        match action {
            SuggestionAction::OpenValidationAndFix => {
                self.workspace.focus_or_open(Pane::Validation);
                self.handle_routed_intent(RoutedIntent::TriggerAiFix);
            }
            SuggestionAction::RunSoftAutopilot => {
                let s = run_soft_autopilot(&mut self.store);
                self.set_status(s.human_summary(), false);
                self.copilot_state.last_feedback = Some(self.status_message.clone());
                self.copilot_state.refresh(&self.store);
            }
            SuggestionAction::ApplyPreset {
                section_id,
                unit_id,
                lesson_id,
                preset_id,
            } => {
                if self
                    .store
                    .apply_preset_to_lesson(&section_id, &unit_id, &lesson_id, &preset_id)
                {
                    self.selected = SelectedNode::Lesson {
                        section_id,
                        unit_id,
                        lesson_id,
                    };
                    self.workspace.focus_or_open(Pane::Editor);
                    self.set_status("已套用预设骨架（可 Ctrl+Z 撤销）", false);
                    self.copilot_state.last_feedback = Some(self.status_message.clone());
                    self.copilot_state.refresh(&self.store);
                }
            }
            SuggestionAction::JumpToNode {
                section_id,
                unit_id,
                lesson_id,
            } => {
                self.selected = match (unit_id, lesson_id) {
                    (Some(u), Some(l)) => SelectedNode::Lesson {
                        section_id,
                        unit_id: u,
                        lesson_id: l,
                    },
                    (Some(u), None) => SelectedNode::Unit {
                        section_id,
                        unit_id: u,
                    },
                    _ => SelectedNode::Section(section_id),
                };
                self.workspace.focus_or_open(Pane::Editor);
            }
            SuggestionAction::OpenResourcesTab => {
                self.workspace.focus_or_open(Pane::Resources);
            }
            SuggestionAction::OpenWorkshop => {
                self.workspace.focus_or_open(Pane::Workshop);
            }
            SuggestionAction::OpenQualityCampaign => {
                if self.store.is_loaded() {
                    self.ai_tools.open_quality_campaign(&self.store);
                }
            }
            SuggestionAction::RunOcrWorkshop => {
                self.handle_routed_intent(RoutedIntent::RunOcrSkill);
            }
            SuggestionAction::OpenPosReview => {
                self.handle_routed_intent(RoutedIntent::RunPosSkill);
            }
            SuggestionAction::OpenTermConflicts => {
                self.handle_routed_intent(RoutedIntent::RunTermConflictSkill);
            }
            SuggestionAction::FillEmptyLessonAi {
                section_id,
                unit_id,
                lesson_id,
            } => {
                self.selected = SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                };
                self.handle_routed_intent(RoutedIntent::FillEmptyLesson);
            }
            SuggestionAction::FillResourceStubs => {
                self.handle_routed_intent(RoutedIntent::FillResourceStubs);
            }
            SuggestionAction::BatchPolishResources => {
                self.handle_routed_intent(RoutedIntent::BatchPolishResources);
            }
            SuggestionAction::FillListeningGaps { section_id } => {
                self.selected = SelectedNode::Section(section_id);
                self.handle_routed_intent(RoutedIntent::FillListeningGaps);
            }
            SuggestionAction::GenerateReadingPassage {
                section_id,
                unit_id,
                lesson_id,
            } => {
                self.selected = SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                };
                self.handle_routed_intent(RoutedIntent::GenerateReadingPassage);
            }
            SuggestionAction::SpiralVocabUnit {
                section_id,
                unit_id,
            } => {
                self.selected = SelectedNode::Unit {
                    section_id,
                    unit_id,
                };
                self.handle_routed_intent(RoutedIntent::SpiralVocabUnit);
            }
            SuggestionAction::BalanceLesson {
                section_id,
                unit_id,
                lesson_id,
            } => {
                self.selected = SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                };
                self.handle_routed_intent(RoutedIntent::BalanceLesson);
            }
            SuggestionAction::EditFocusedNode { kind, node_id } => {
                if let Some((sid, uid, lid)) = self.store.locate_node_by_path(&node_id) {
                    self.selected = match (kind.as_str(), uid, lid) {
                        ("lesson", Some(u), Some(l)) => SelectedNode::Lesson {
                            section_id: sid,
                            unit_id: u,
                            lesson_id: l,
                        },
                        ("unit", Some(u), _) => SelectedNode::Unit {
                            section_id: sid,
                            unit_id: u,
                        },
                        _ => SelectedNode::Section(sid),
                    };
                }
                self.handle_routed_intent(RoutedIntent::TriggerAiNodeEdit(String::new()));
            }
        }
    }

    fn handle_routed_intent(&mut self, intent: RoutedIntent) {
        match intent {
            RoutedIntent::ShowHelp(msg) => {
                self.copilot_state.last_feedback = Some(msg);
            }
            RoutedIntent::RunSoftAutopilot => {
                self.apply_suggestion_action(SuggestionAction::RunSoftAutopilot);
            }
            RoutedIntent::PreviewSoftAutopilot => {
                if self.store.is_loaded() {
                    self.copilot_state.open_soft_autopilot_preview(&self.store);
                }
            }
            RoutedIntent::RunHealthAudit => {
                if self.store.is_loaded() {
                    self.workspace.focus_or_open(Pane::Overview);
                    self.overview_state.show_health = true;
                    self.overview_state.health.refresh(&self.store);
                    self.copilot_state.last_feedback = Some("已展开课程体检工作单".to_string());
                }
            }
            RoutedIntent::RunValidate => {
                if self.store.is_loaded() {
                    self.do_validate();
                }
            }
            RoutedIntent::OpenWorkshop => self.workspace.focus_or_open(Pane::Workshop),
            RoutedIntent::OpenTeacher => self.workspace.focus_or_open(Pane::Teacher),
            RoutedIntent::OpenCoursePlan => self.course_plan_state.open = true,
            RoutedIntent::OpenDelivery => {
                self.open_delivery_dialog();
            }
            RoutedIntent::OpenResources => self.workspace.focus_or_open(Pane::Resources),
            RoutedIntent::OpenResourcesSubtab(sub) => {
                self.resources_state.tab = match sub.as_str() {
                    "expressions" => ResourceTab::Expressions,
                    "grammar" => ResourceTab::Grammar,
                    "git" => ResourceTab::GitLibrary,
                    _ => ResourceTab::Vocab,
                };
                self.workspace.focus_or_open(Pane::Resources);
            }
            RoutedIntent::OpenGitLibrary => {
                self.resources_state.tab = ResourceTab::GitLibrary;
                self.workspace.focus_or_open(Pane::Resources);
            }
            RoutedIntent::OpenAudioGenerator => {
                if self.store.is_loaded() {
                    self.audio_dialog.scan(&self.store, &self.settings);
                    self.audio_dialog.open = true;
                }
            }
            RoutedIntent::OpenManifestEditor => {
                if self.store.is_loaded() {
                    self.manifest_dialog.open_and_load(&self.store);
                }
            }
            RoutedIntent::OpenWebPreview => {
                if self.store.is_loaded() {
                    self.preview_dialog.refresh_feedback(&self.store);
                    self.preview_dialog.open = true;
                }
            }
            RoutedIntent::OpenQualityCampaign => {
                if self.store.is_loaded() {
                    self.ai_tools.open_quality_campaign(&self.store);
                }
            }
            RoutedIntent::ExplainValidationWhy(msg) => {
                self.copilot_state.last_feedback = Some(msg);
            }
            RoutedIntent::TriggerAiNodeEdit(instr) => {
                if self.store.is_loaded() {
                    let target = if matches!(self.selected, SelectedNode::None) {
                        self.store
                            .bundle
                            .sections
                            .first()
                            .map(|s| SelectedNode::Section(s.id.clone()))
                            .unwrap_or(SelectedNode::None)
                    } else {
                        self.selected.clone()
                    };
                    let lid = match &target {
                        SelectedNode::Lesson { lesson_id, .. } => Some(lesson_id.as_str()),
                        _ => None,
                    };
                    let suffix = self.style_hint_suffix(lid);
                    let full_instr = if suffix.is_empty() {
                        instr
                    } else {
                        format!("{instr}{suffix}")
                    };
                    self.ai_tools.open_node_edit(target, &full_instr);
                }
            }
            RoutedIntent::TriggerAiUnitEdit(instr) => {
                if self.store.is_loaded() {
                    let target = match &self.selected {
                        SelectedNode::Unit { .. } => self.selected.clone(),
                        SelectedNode::Lesson {
                            section_id,
                            unit_id,
                            ..
                        } => SelectedNode::Unit {
                            section_id: section_id.clone(),
                            unit_id: unit_id.clone(),
                        },
                        SelectedNode::Section(sid) => self
                            .store
                            .bundle
                            .sections
                            .iter()
                            .find(|s| s.id == *sid)
                            .and_then(|s| s.units.first())
                            .map(|u| SelectedNode::Unit {
                                section_id: sid.clone(),
                                unit_id: u.id.clone(),
                            })
                            .unwrap_or_else(|| self.selected.clone()),
                        SelectedNode::None => SelectedNode::None,
                    };
                    self.ai_tools.open_node_edit(target, &instr);
                }
            }
            RoutedIntent::TriggerAiItemRewrite(instr) => {
                if let SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } = self.selected.clone()
                {
                    let ai_cfg = self.settings.to_ai_config();
                    let base = if instr.is_empty() {
                        "优化题干与选项质量，使其更符合 CEFR 等级".to_string()
                    } else {
                        instr
                    };
                    let full_instr = format!("{base}{}", self.style_hint_suffix(Some(&lesson_id)));
                    self.ai_tools.start_item_rewrite(
                        &self.store,
                        section_id,
                        unit_id,
                        lesson_id,
                        0,
                        full_instr,
                        &self.ai_client,
                        &ai_cfg,
                        &self.rt,
                    );
                } else {
                    self.copilot_state.last_feedback =
                        Some("请先在课程树或教师模式选中一节课时再运行 `/item.rewrite`".to_string());
                }
            }
            RoutedIntent::TriggerAiFix => {
                if self.store.is_loaded() {
                    self.do_validate();
                    let sid = match &self.selected {
                        SelectedNode::Section(s)
                        | SelectedNode::Unit { section_id: s, .. }
                        | SelectedNode::Lesson { section_id: s, .. } => Some(s.clone()),
                        SelectedNode::None => self.store.bundle.sections.first().map(|s| s.id.clone()),
                    };
                    if let Some(sec_id) = sid {
                        let probs = self.store.last_problems.clone();
                        let ai_cfg = self.settings.to_ai_config();
                        self.ai_tools.start_fix_problems(
                            &self.store,
                            sec_id,
                            probs,
                            &self.ai_client,
                            &ai_cfg,
                            &self.rt,
                        );
                    }
                }
            }
            RoutedIntent::PlanGoal(goal) => {
                if self.store.is_loaded() {
                    self.copilot_state.open_goal_sandbox(&goal, &self.store);
                }
            }
            RoutedIntent::CompareSections(summary) => {
                self.copilot_state.last_feedback = Some(summary);
            }
            RoutedIntent::ShowSaveBrief => {
                if self.store.is_loaded() {
                    self.copilot_state.last_feedback = Some(build_save_brief(&self.store, 0));
                }
            }
            RoutedIntent::ShowPublishBrief => {
                if self.store.is_loaded() {
                    self.copilot_state.last_feedback = Some(build_publish_brief(&self.store));
                }
            }
            RoutedIntent::RunGitStatusSkill => {
                if let Some(ref dir) = self.store.course_dir {
                    self.copilot_state.last_feedback = Some(run_git_skill_summary(dir));
                } else {
                    self.copilot_state.last_feedback = Some("尚未打开本地课程目录".to_string());
                }
            }
            RoutedIntent::RunOcrSkill => {
                let dec = self
                    .copilot_state
                    .policy
                    .evaluate("ocr.local", false, false, 0.0);
                if let PolicyDecision::Deny(msg) = dec {
                    self.copilot_state.last_feedback = Some(msg);
                    return;
                }
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter(
                        "图片或 PDF",
                        &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff", "pdf"],
                    )
                    .pick_file()
                {
                    let lang = self.store.bundle.index.language.clone();
                    self.copilot_state.start_ocr_file(path, lang);
                }
            }
            RoutedIntent::RunScreenshotSkill(question) => {
                let today_usd = self.ai_client.usage.summary().today.estimated_cost_usd;
                let dec = self
                    .copilot_state
                    .policy
                    .evaluate("screenshot.review", true, false, today_usd);
                if let PolicyDecision::Deny(msg) = dec {
                    self.copilot_state.last_feedback = Some(msg);
                    return;
                }
                self.copilot_state.pending_screenshot_question = Some(question);
                self.copilot_state.screenshot_cmd_sent = false;
                self.copilot_state.last_feedback =
                    Some("📷 正在捕获窗口帧缓冲并提交多模态只读审校...".to_string());
            }
            RoutedIntent::RunVoiceSkill => {
                let dec = self
                    .copilot_state
                    .policy
                    .evaluate("voice.capture", false, false, 0.0);
                if let PolicyDecision::Deny(msg) = dec {
                    self.copilot_state.last_feedback = Some(msg);
                    return;
                }
                let lang = self.store.bundle.index.language.clone();
                self.copilot_state.start_voice_capture(
                    self.settings.voice_whisper_cli.clone(),
                    false,
                    lang,
                );
            }
            RoutedIntent::RunPosSkill => {
                if self.store.is_loaded() {
                    let sugs = run_pos_skill(&self.store.bundle);
                    if sugs.is_empty() {
                        self.copilot_state.last_feedback =
                            Some("✅ 全部词汇均已具备规范 POS 词性标签。".to_string());
                    } else {
                        let preview: Vec<String> = sugs
                            .iter()
                            .take(6)
                            .map(|s| format!("• {} ({}) → {} [{}]", s.term, s.word_id, s.suggested_pos, s.reason))
                            .collect();
                        self.copilot_state.last_feedback = Some(format!(
                            "🏷 POS 词性对齐建议（共 {} 条，可在 `/goal 规范词性` 中一键应用）：\n{}",
                            sugs.len(),
                            preview.join("\n")
                        ));
                    }
                }
            }
            RoutedIntent::RunTermConflictSkill => {
                if self.store.is_loaded() {
                    let props = run_term_conflict_skill(&self.store.bundle);
                    if props.is_empty() {
                        self.copilot_state.last_feedback =
                            Some("✅ 未检测到词表与表达表的同词异译冲突。".to_string());
                    } else {
                        let lines: Vec<String> = props
                            .iter()
                            .take(5)
                            .map(|p| format!("• {}：{}", p.term, p.recommendation))
                            .collect();
                        self.copilot_state.last_feedback = Some(format!(
                            "⚖ 同词异译仲裁建议（共 {} 组）：\n{}",
                            props.len(),
                            lines.join("\n")
                        ));
                        self.workspace.focus_or_open(Pane::Resources);
                    }
                }
            }
            RoutedIntent::ApplyOutlineShell(text) => {
                if text.trim().is_empty() {
                    self.copilot_state.outline_modal_open = true;
                } else {
                    let target_sec = match &self.selected {
                        SelectedNode::Section(s)
                        | SelectedNode::Unit { section_id: s, .. }
                        | SelectedNode::Lesson { section_id: s, .. } => Some(s.clone()),
                        SelectedNode::None => self.store.bundle.sections.first().map(|s| s.id.clone()),
                    };
                    if let Some(sid) = target_sec {
                        match turna_experience::apply_outline_to_section(&mut self.store, &sid, &text)
                        {
                            Ok((u, l)) => {
                                let msg = format!("已按大纲生成 {u} 个单元、{l} 节课时（支持 Undo）");
                                self.copilot_state.last_feedback = Some(msg.clone());
                                self.set_status(msg, false);
                            }
                            Err(e) => {
                                self.copilot_state.last_feedback = Some(e);
                            }
                        }
                    }
                }
            }
            RoutedIntent::PinCurrent => {
                let label = match &self.selected {
                    SelectedNode::Section(s) => Some(s.clone()),
                    SelectedNode::Unit { unit_id, .. } => Some(unit_id.clone()),
                    SelectedNode::Lesson { lesson_id, .. } => Some(lesson_id.clone()),
                    SelectedNode::None => None,
                };
                self.copilot_state.bus.pinned_node = label.clone();
                if let Some(ref l) = label {
                    if !self.copilot_state.memory.project.pinned_nodes.contains(l) {
                        self.copilot_state.memory.project.pinned_nodes.push(l.clone());
                        self.copilot_state.memory.save_project(
                            self.copilot_state.policy.config.flags.persist_project_memory,
                        );
                    }
                }
                self.copilot_state.last_feedback = Some(match label {
                    Some(l) => format!("📌 已钉住节点 {l}"),
                    None => "当前未选中节点，无法钉住".to_string(),
                });
            }
            RoutedIntent::UnpinCurrent => {
                self.copilot_state.bus.pinned_node = None;
                self.copilot_state.last_feedback = Some("已取消钉住".to_string());
            }
            RoutedIntent::MuteSuggestions(hours) => {
                self.copilot_state.bus.mute_for_hours(hours);
                self.copilot_state.refresh(&self.store);
                self.copilot_state.last_feedback = Some(format!("🔇 已静音主动建议 {hours} 小时"));
            }
            RoutedIntent::MuteUntilEndOfDay => {
                self.copilot_state.bus.mute_until_end_of_day();
                self.copilot_state.refresh(&self.store);
                self.copilot_state.last_feedback = Some("🔇 已静音主动建议至今日结束".to_string());
            }
            RoutedIntent::UnmuteSuggestions => {
                self.copilot_state.bus.unmute();
                self.copilot_state.bus.clear_deferred();
                self.copilot_state.refresh(&self.store);
                self.copilot_state.last_feedback =
                    Some("🔊 已恢复主动建议并清空暂缓列表".to_string());
            }
            RoutedIntent::SetExperienceMode(mode) => {
                self.copilot_state.policy.config.mode = mode;
                self.settings.experience_mode = mode.as_str().to_string();
                self.settings.save();
                self.copilot_state.refresh(&self.store);
                let msg = format!("已切换 Experience OS 模式为 {}", mode.label());
                self.copilot_state.last_feedback = Some(msg.clone());
                self.set_status(msg, false);
            }
            RoutedIntent::EmergencyDemote => {
                let msg = self.copilot_state.policy.emergency_demote();
                self.settings.experience_mode = "observer".to_string();
                self.settings.experience_flags.dangerous_skill_lock = true;
                self.settings.save();
                self.copilot_state.refresh(&self.store);
                self.copilot_state.last_feedback = Some(msg.clone());
                self.set_status(msg, false);
            }
            RoutedIntent::ClearAuthorProfile => {
                match self.copilot_state.memory.clear_author_profile() {
                    Ok(()) => {
                        let msg = "已清除跨项目作者偏好画像 (AuthorMemory)".to_string();
                        self.copilot_state.last_feedback = Some(msg.clone());
                        self.set_status(msg, false);
                    }
                    Err(e) => {
                        self.copilot_state.last_feedback = Some(e);
                    }
                }
            }
            RoutedIntent::ResetCircuitBreakers => {
                self.copilot_state.bus.reset_all_circuits();
                self.copilot_state.last_feedback = Some("⚡ 已重置全部技能熔断器".to_string());
            }
            RoutedIntent::GenerateReadingPassage => {
                if let SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } = self.selected.clone()
                {
                    if let Some((sec, lesson)) = self
                        .store
                        .bundle
                        .sections
                        .iter()
                        .find(|s| s.id == section_id)
                        .and_then(|s| {
                            s.units
                                .iter()
                                .find(|u| u.id == unit_id)
                                .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
                                .map(|l| (s, l.clone()))
                        })
                    {
                        let level = sec.level.clone().unwrap_or_else(|| "A1".to_string());
                        let vocab = self.store.bundle.vocab.clone();
                        let client = Arc::clone(&self.ai_client);
                        let cfg = self.settings.to_ai_config();
                        let tx = self.copilot_state.bg_tx.clone();
                        self.copilot_state.preview_busy = true;
                        let _ = self.copilot_state.register_cancellable_job(
                            "skill.reading_gen",
                            "AI 生成阅读篇章",
                            Some(lesson_id.clone()),
                        );
                        self.rt.spawn(async move {
                            match ai_generate_reading_passage_skill(
                                &client, &cfg, &lesson, &level, &vocab,
                            )
                            .await
                            {
                                Ok(after) => {
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: "skill.reading_gen".to_string(),
                                        skill_id: "reading.passages_gen".to_string(),
                                        title: format!("生成阅读篇章：{}", lesson.name),
                                        summary: "已生成 readingPassage 与阅读理解题".to_string(),
                                        patch: CoursePatch::LessonPatch {
                                            section_id,
                                            unit_id,
                                            lesson_id,
                                            before: lesson,
                                            after,
                                        },
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: "skill.reading_gen".to_string(),
                                        skill_id: "reading.passages_gen".to_string(),
                                        error,
                                    });
                                }
                            }
                        });
                    }
                } else {
                    self.copilot_state.last_feedback =
                        Some("请先在课程树中选中一节阅读课时再执行 `/reading-gen`".to_string());
                }
            }
            RoutedIntent::FillEmptyLesson => {
                if let SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } = self.selected.clone()
                {
                    if let Some((sec, lesson)) = self
                        .store
                        .bundle
                        .sections
                        .iter()
                        .find(|s| s.id == section_id)
                        .and_then(|s| {
                            s.units
                                .iter()
                                .find(|u| u.id == unit_id)
                                .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
                                .map(|l| (s.clone(), l.clone()))
                        })
                    {
                        let client = Arc::clone(&self.ai_client);
                        let cfg = self.settings.to_ai_config();
                        let lang = self.store.bundle.index.language.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        self.copilot_state.preview_busy = true;
                        let _ = self.copilot_state.register_cancellable_job(
                            "skill.fill_empty",
                            "AI 填充空课时",
                            Some(lesson_id.clone()),
                        );
                        self.rt.spawn(async move {
                            match ai_regenerate_lesson_skill(
                                &client,
                                &cfg,
                                &sec,
                                &unit_id,
                                &lesson_id,
                                "为空课时补齐完整教学阶段、互动题型与词库引用",
                                &lang,
                            )
                            .await
                            {
                                Ok(patch) => {
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: "skill.fill_empty".to_string(),
                                        skill_id: "lesson.fill_empty".to_string(),
                                        title: format!("填充空课：{}", lesson.name),
                                        summary: "已生成课时完整内容补丁".to_string(),
                                        patch,
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: "skill.fill_empty".to_string(),
                                        skill_id: "lesson.fill_empty".to_string(),
                                        error,
                                    });
                                }
                            }
                        });
                    }
                } else {
                    self.copilot_state.last_feedback =
                        Some("请先在课程树选中一节空课时再执行 `/lesson.fill_empty`".to_string());
                }
            }
            RoutedIntent::SpiralVocabUnit => {
                let target = match &self.selected {
                    SelectedNode::Unit {
                        section_id,
                        unit_id,
                    }
                    | SelectedNode::Lesson {
                        section_id,
                        unit_id,
                        ..
                    } => Some((section_id.clone(), unit_id.clone())),
                    SelectedNode::Section(sid) => self
                        .store
                        .bundle
                        .sections
                        .iter()
                        .find(|s| s.id == *sid)
                        .and_then(|s| s.units.first())
                        .map(|u| (sid.clone(), u.id.clone())),
                    SelectedNode::None => None,
                };
                if let Some((sid, uid)) = target {
                    if let Some(before) = self
                        .store
                        .bundle
                        .sections
                        .iter()
                        .find(|s| s.id == sid)
                        .cloned()
                    {
                        let vocab = self.store.bundle.vocab.clone();
                        let client = Arc::clone(&self.ai_client);
                        let cfg = self.settings.to_ai_config();
                        let tx = self.copilot_state.bg_tx.clone();
                        self.copilot_state.preview_busy = true;
                        let _ = self.copilot_state.register_cancellable_job(
                            "skill.spiral_vocab",
                            "AI 单元词汇螺旋复现",
                            Some(uid.clone()),
                        );
                        self.rt.spawn(async move {
                            match ai_spiral_vocab_unit_skill(&client, &cfg, &before, &uid, &vocab)
                                .await
                            {
                                Ok(after) => {
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: "skill.spiral_vocab".to_string(),
                                        skill_id: "unit.spiral_vocab".to_string(),
                                        title: format!("单元词汇螺旋复现：{uid}"),
                                        summary: "已为单元后续课时织入新授词汇巩固练习".to_string(),
                                        patch: CoursePatch::SectionPatch {
                                            section_id: sid,
                                            before,
                                            after,
                                        },
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: "skill.spiral_vocab".to_string(),
                                        skill_id: "unit.spiral_vocab".to_string(),
                                        error,
                                    });
                                }
                            }
                        });
                    }
                } else {
                    self.copilot_state.last_feedback =
                        Some("请先选中一个单元再执行 `/spiral`".to_string());
                }
            }
            RoutedIntent::FillListeningGaps | RoutedIntent::FillListeningTranscriptGap => {
                let is_transcript_only = matches!(intent, RoutedIntent::FillListeningTranscriptGap);
                let sid = match &self.selected {
                    SelectedNode::Section(s)
                    | SelectedNode::Unit { section_id: s, .. }
                    | SelectedNode::Lesson { section_id: s, .. } => Some(s.clone()),
                    SelectedNode::None => self.store.bundle.sections.first().map(|s| s.id.clone()),
                };
                if let Some(section_id) = sid {
                    if let Some(before) = self
                        .store
                        .bundle
                        .sections
                        .iter()
                        .find(|s| s.id == section_id)
                        .cloned()
                    {
                        let client = Arc::clone(&self.ai_client);
                        let cfg = self.settings.to_ai_config();
                        let tx = self.copilot_state.bg_tx.clone();
                        let (job_id, skill_id, title) = if is_transcript_only {
                            (
                                "skill.listening_transcript",
                                "listening.transcript_gap",
                                format!("补全听力原文：{section_id}"),
                            )
                        } else {
                            (
                                "skill.listening_gaps",
                                "listening.fill_gaps",
                                format!("补全听力音频与练习：{section_id}"),
                            )
                        };
                        self.copilot_state.preview_busy = true;
                        let _ = self.copilot_state.register_cancellable_job(
                            job_id,
                            &title,
                            Some(section_id.clone()),
                        );
                        self.rt.spawn(async move {
                            let res = if is_transcript_only {
                                ai_fill_listening_transcript_gap_skill(&client, &cfg, &before).await
                            } else {
                                ai_fill_listening_gaps_skill(&client, &cfg, &before).await
                            };
                            match res {
                                Ok(after) => {
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: job_id.to_string(),
                                        skill_id: skill_id.to_string(),
                                        title,
                                        summary: "已补全听力阶段内容".to_string(),
                                        patch: CoursePatch::SectionPatch {
                                            section_id,
                                            before,
                                            after,
                                        },
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: job_id.to_string(),
                                        skill_id: skill_id.to_string(),
                                        error,
                                    });
                                }
                            }
                        });
                    }
                }
            }
            RoutedIntent::DedupeResources => {
                if self.store.is_loaded() {
                    self.resources_state.last_duplicates =
                        turna_course_core::detect_duplicates(&self.store.bundle);
                    self.resources_state.last_conflicts =
                        turna_course_core::detect_term_conflicts(&self.store.bundle);
                    self.resources_state.audit_modal_open = true;
                    self.workspace.focus_or_open(Pane::Resources);
                    self.copilot_state.last_feedback =
                        Some("已打开资源库重复项检查与合并弹窗".to_string());
                }
            }
            RoutedIntent::FillResourceStubs => {
                if self.store.is_loaded() {
                    let bundle = self.store.bundle.clone();
                    let client = Arc::clone(&self.ai_client);
                    let cfg = self.settings.to_ai_config();
                    let tx = self.copilot_state.bg_tx.clone();
                    self.copilot_state.preview_busy = true;
                    let _ = self.copilot_state.register_cancellable_job(
                        "skill.fill_stubs",
                        "AI 批量补全待补资源",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_fill_resource_stubs_batch(&client, &cfg, &bundle, &[]).await {
                            Ok(patches) if patches.is_empty() => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: "skill.fill_stubs".to_string(),
                                    skill_id: "resource.fill_stubs_batch".to_string(),
                                    title: "资源补全检查".to_string(),
                                    body: "未发现待补 `[待补]` 或 `needs-review` 资源条目。".to_string(),
                                });
                            }
                            Ok(patches) => {
                                let cnt = patches.len();
                                let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                    job_id: "skill.fill_stubs".to_string(),
                                    skill_id: "resource.fill_stubs_batch".to_string(),
                                    title: format!("批量补全 {cnt} 条待补资源"),
                                    summary: format!("将更新 {cnt} 个字段并清理 needs-review 标签"),
                                    patch: CoursePatch::BatchPatch {
                                        label: "批量补全资源".to_string(),
                                        patches,
                                    },
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(CopilotBgEvent::SkillFailed {
                                    job_id: "skill.fill_stubs".to_string(),
                                    skill_id: "resource.fill_stubs_batch".to_string(),
                                    error,
                                });
                            }
                        }
                    });
                }
            }
            RoutedIntent::BatchPolishResources => {
                if self.store.is_loaded() {
                    let ids: Vec<String> =
                        self.resources_state.selected_ids.iter().cloned().collect();
                    let table = match self.resources_state.tab {
                        ResourceTab::Expressions => "expressions",
                        ResourceTab::Grammar => "grammar",
                        _ => "vocab",
                    };
                    let bundle = self.store.bundle.clone();
                    let client = Arc::clone(&self.ai_client);
                    let cfg = self.settings.to_ai_config();
                    let tx = self.copilot_state.bg_tx.clone();
                    self.copilot_state.preview_busy = true;
                    let _ = self.copilot_state.register_cancellable_job(
                        "skill.polish_resources",
                        "AI 批量润色资源",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_batch_polish_resources(&client, &cfg, &bundle, table, &ids).await {
                            Ok(patches) if patches.is_empty() => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: "skill.polish_resources".to_string(),
                                    skill_id: "resource.batch_polish".to_string(),
                                    title: "资源润色结果".to_string(),
                                    body: "所选资源无需修改或未生成有效字段补丁。".to_string(),
                                });
                            }
                            Ok(patches) => {
                                let cnt = patches.len();
                                let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                    job_id: "skill.polish_resources".to_string(),
                                    skill_id: "resource.batch_polish".to_string(),
                                    title: format!("批量润色资源（{cnt} 处修改）"),
                                    summary: format!("表 `{table}` 润色补丁已就绪"),
                                    patch: CoursePatch::BatchPatch {
                                        label: "批量润色资源".to_string(),
                                        patches,
                                    },
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(CopilotBgEvent::SkillFailed {
                                    job_id: "skill.polish_resources".to_string(),
                                    skill_id: "resource.batch_polish".to_string(),
                                    error,
                                });
                            }
                        }
                    });
                }
            }
            RoutedIntent::RegenerateNode(instr) => {
                match self.selected.clone() {
                    SelectedNode::Lesson {
                        section_id,
                        unit_id,
                        lesson_id,
                    } => {
                        if let Some(sec) = self
                            .store
                            .bundle
                            .sections
                            .iter()
                            .find(|s| s.id == section_id)
                            .cloned()
                        {
                            let client = Arc::clone(&self.ai_client);
                            let cfg = self.settings.to_ai_config();
                            let lang = self.store.bundle.index.language.clone();
                            let tx = self.copilot_state.bg_tx.clone();
                            self.copilot_state.preview_busy = true;
                            let _ = self.copilot_state.register_cancellable_job(
                                "skill.regen_node",
                                "AI 重生成课时",
                                Some(lesson_id.clone()),
                            );
                            self.rt.spawn(async move {
                                match ai_regenerate_lesson_skill(
                                    &client, &cfg, &sec, &unit_id, &lesson_id, &instr, &lang,
                                )
                                .await
                                {
                                    Ok(patch) => {
                                        let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                            job_id: "skill.regen_node".to_string(),
                                            skill_id: "lesson.regenerate".to_string(),
                                            title: format!("重生成课时：{lesson_id}"),
                                            summary: "已完成课时重生成".to_string(),
                                            patch,
                                        });
                                    }
                                    Err(error) => {
                                        let _ = tx.send(CopilotBgEvent::SkillFailed {
                                            job_id: "skill.regen_node".to_string(),
                                            skill_id: "lesson.regenerate".to_string(),
                                            error,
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
                        if let Some(sec) = self
                            .store
                            .bundle
                            .sections
                            .iter()
                            .find(|s| s.id == section_id)
                            .cloned()
                        {
                            let client = Arc::clone(&self.ai_client);
                            let cfg = self.settings.to_ai_config();
                            let lang = self.store.bundle.index.language.clone();
                            let tx = self.copilot_state.bg_tx.clone();
                            self.copilot_state.preview_busy = true;
                            let _ = self.copilot_state.register_cancellable_job(
                                "skill.regen_unit",
                                "AI 重生成单元",
                                Some(unit_id.clone()),
                            );
                            self.rt.spawn(async move {
                                match ai_regenerate_unit_skill(
                                    &client, &cfg, &sec, &unit_id, &instr, &lang,
                                )
                                .await
                                {
                                    Ok(patch) => {
                                        let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                            job_id: "skill.regen_unit".to_string(),
                                            skill_id: "unit.regenerate".to_string(),
                                            title: format!("重生成单元：{unit_id}"),
                                            summary: "已完成单元重生成".to_string(),
                                            patch,
                                        });
                                    }
                                    Err(error) => {
                                        let _ = tx.send(CopilotBgEvent::SkillFailed {
                                            job_id: "skill.regen_unit".to_string(),
                                            skill_id: "unit.regenerate".to_string(),
                                            error,
                                        });
                                    }
                                }
                            });
                        }
                    }
                    SelectedNode::Section(_) => {
                        self.handle_routed_intent(RoutedIntent::TriggerAiNodeEdit(instr));
                    }
                    SelectedNode::None => {
                        self.copilot_state.last_feedback =
                            Some("请先选中一个章节/单元/课时再执行 `/regenerate`".to_string());
                    }
                }
            }
            RoutedIntent::BatchRegenerateLessons(instr) => {
                let mut by_sec: std::collections::BTreeMap<String, Vec<(String, String)>> =
                    Default::default();
                for (sid, uid, lid) in &self.tree_state.multi_selected {
                    by_sec
                        .entry(sid.clone())
                        .or_default()
                        .push((uid.clone(), lid.clone()));
                }
                if let Some((sid, targets)) = by_sec.into_iter().next() {
                    if let Some(sec) = self.store.bundle.sections.iter().find(|s| s.id == sid).cloned() {
                        let client = Arc::clone(&self.ai_client);
                        let cfg = self.settings.to_ai_config();
                        let lang = self.store.bundle.index.language.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        self.copilot_state.preview_busy = true;
                        let cancel_flag = self.copilot_state.register_cancellable_job(
                            "skill.batch_regen_lessons",
                            "AI 批量重生成课时",
                            Some(sid),
                        );
                        self.rt.spawn(async move {
                            match ai_batch_regenerate_lessons_skill_cancellable(
                                &client,
                                &cfg,
                                &sec,
                                &targets,
                                &instr,
                                &lang,
                                Some(&cancel_flag),
                            )
                            .await
                            {
                                Ok(patch) => {
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: "skill.batch_regen_lessons".to_string(),
                                        skill_id: "lesson.batch_regenerate".to_string(),
                                        title: format!("批量重生成 {} 节课时", targets.len()),
                                        summary: "批量课时补丁已就绪".to_string(),
                                        patch,
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: "skill.batch_regen_lessons".to_string(),
                                        skill_id: "lesson.batch_regenerate".to_string(),
                                        error,
                                    });
                                }
                            }
                        });
                    }
                } else {
                    self.copilot_state.last_feedback =
                        Some("请在课程树多选课时后再执行 `/batch-regen`".to_string());
                }
            }
            RoutedIntent::BatchRegenerateUnits(instr) => {
                let sid = match &self.selected {
                    SelectedNode::Section(s)
                    | SelectedNode::Unit { section_id: s, .. }
                    | SelectedNode::Lesson { section_id: s, .. } => Some(s.clone()),
                    SelectedNode::None => self.store.bundle.sections.first().map(|s| s.id.clone()),
                };
                if let Some(section_id) = sid {
                    if let Some(sec) = self
                        .store
                        .bundle
                        .sections
                        .iter()
                        .find(|s| s.id == section_id)
                        .cloned()
                    {
                        let unit_ids: Vec<String> = sec.units.iter().map(|u| u.id.clone()).collect();
                        let client = Arc::clone(&self.ai_client);
                        let cfg = self.settings.to_ai_config();
                        let lang = self.store.bundle.index.language.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        self.copilot_state.preview_busy = true;
                        let cancel_flag = self.copilot_state.register_cancellable_job(
                            "skill.batch_regen_units",
                            "AI 批量重生成单元",
                            Some(section_id),
                        );
                        self.rt.spawn(async move {
                            match ai_batch_regenerate_units_skill_cancellable(
                                &client,
                                &cfg,
                                &sec,
                                &unit_ids,
                                &instr,
                                &lang,
                                Some(&cancel_flag),
                            )
                            .await
                            {
                                Ok(patch) => {
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: "skill.batch_regen_units".to_string(),
                                        skill_id: "unit.batch_regenerate".to_string(),
                                        title: format!("批量重生成 {} 个单元", unit_ids.len()),
                                        summary: "批量单元补丁已就绪".to_string(),
                                        patch,
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: "skill.batch_regen_units".to_string(),
                                        skill_id: "unit.batch_regenerate".to_string(),
                                        error,
                                    });
                                }
                            }
                        });
                    }
                }
            }
            RoutedIntent::BalanceLesson => {
                if let SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } = self.selected.clone()
                {
                    if let Some((sec, lesson)) = self
                        .store
                        .bundle
                        .sections
                        .iter()
                        .find(|s| s.id == section_id)
                        .and_then(|s| {
                            s.units
                                .iter()
                                .find(|u| u.id == unit_id)
                                .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
                                .map(|l| (s, l.clone()))
                        })
                    {
                        let level = sec.level.clone().unwrap_or_else(|| "A1".to_string());
                        let client = Arc::clone(&self.ai_client);
                        let cfg = self.settings.to_ai_config();
                        let tx = self.copilot_state.bg_tx.clone();
                        self.copilot_state.preview_busy = true;
                        let _ = self.copilot_state.register_cancellable_job(
                            "skill.balance",
                            "AI 平衡题型配比",
                            Some(lesson_id.clone()),
                        );
                        self.rt.spawn(async move {
                            match ai_balance_lesson_skill(&client, &cfg, &lesson, &level).await {
                                Ok(after) => {
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: "skill.balance".to_string(),
                                        skill_id: "lesson.balance".to_string(),
                                        title: format!("平衡题型配比：{}", lesson.name),
                                        summary: "已优化本课互动题型梯度".to_string(),
                                        patch: CoursePatch::LessonPatch {
                                            section_id,
                                            unit_id,
                                            lesson_id,
                                            before: lesson,
                                            after,
                                        },
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: "skill.balance".to_string(),
                                        skill_id: "lesson.balance".to_string(),
                                        error,
                                    });
                                }
                            }
                        });
                    }
                } else {
                    self.copilot_state.last_feedback =
                        Some("请先在课程树选中一节课时再执行 `/balance`".to_string());
                }
            }
            RoutedIntent::BatchSetTemplate(tpl_str) => {
                let tpl = TemplateType::from_str_lossy(&tpl_str);
                let mut targets: Vec<(String, String, String)> =
                    self.tree_state.multi_selected.iter().cloned().collect();
                if targets.is_empty() {
                    if let SelectedNode::Lesson {
                        section_id,
                        unit_id,
                        lesson_id,
                    } = self.selected.clone()
                    {
                        targets.push((section_id, unit_id, lesson_id));
                    }
                }
                if targets.is_empty() {
                    self.copilot_state.last_feedback =
                        Some("请先选中或勾选课时再执行 `/batch-template`".to_string());
                } else {
                    match batch_set_lesson_template(&mut self.store, &targets, tpl) {
                        Ok(n) => {
                            let msg = format!("已批量切换 {n} 节课时课型为 {}", tpl.label());
                            self.set_status(msg.clone(), false);
                            self.copilot_state.last_feedback = Some(msg);
                            self.copilot_state.refresh(&self.store);
                        }
                        Err(e) => self.copilot_state.last_feedback = Some(e),
                    }
                }
            }
            RoutedIntent::ConvertItemToListening => {
                if let SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } = self.selected.clone()
                {
                    match convert_item_to_listening(&mut self.store, &section_id, &unit_id, &lesson_id, 0) {
                        Ok(patch) => {
                            let msg = format!("已转为听力题（可 Ctrl+Z 撤销）：{}", patch.summary());
                            self.set_status(msg.clone(), false);
                            self.copilot_state.last_feedback = Some(msg);
                        }
                        Err(e) => self.copilot_state.last_feedback = Some(e),
                    }
                } else {
                    self.copilot_state.last_feedback =
                        Some("请先选中一节课时再执行 `/to-listening`".to_string());
                }
            }
            RoutedIntent::GenerateSimilarItem | RoutedIntent::BoostDistractors => {
                let is_similar = matches!(intent, RoutedIntent::GenerateSimilarItem);
                if let SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } = self.selected.clone()
                {
                    let info = self
                        .store
                        .bundle
                        .sections
                        .iter()
                        .find(|s| s.id == section_id)
                        .and_then(|s| {
                            s.units
                                .iter()
                                .find(|u| u.id == unit_id)
                                .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
                                .and_then(|l| {
                                    turna_course_core::iter_lesson_interactions(l)
                                        .into_iter()
                                        .next()
                                        .cloned()
                                        .map(|it| {
                                            (
                                                s.level.clone().unwrap_or_else(|| "A1".to_string()),
                                                it,
                                            )
                                        })
                                })
                        });
                    if let Some((level, before)) = info {
                        let client = Arc::clone(&self.ai_client);
                        let cfg = self.settings.to_ai_config();
                        let tx = self.copilot_state.bg_tx.clone();
                        let (job_id, skill_id, title) = if is_similar {
                            ("skill.similar_item", "item.similar", "生成平行巩固题".to_string())
                        } else {
                            (
                                "skill.boost_distractors",
                                "item.distractor_boost",
                                "强化选择题干扰项".to_string(),
                            )
                        };
                        self.copilot_state.preview_busy = true;
                        let _ = self.copilot_state.register_cancellable_job(
                            job_id,
                            &title,
                            Some(lesson_id.clone()),
                        );
                        self.rt.spawn(async move {
                            let res = if is_similar {
                                ai_generate_similar_item(&client, &cfg, &before, &level).await
                            } else {
                                ai_boost_distractors(&client, &cfg, &before, &level).await
                            };
                            match res {
                                Ok(after) => {
                                    let item_id = before
                                        .get("id")
                                        .and_then(serde_json::Value::as_str)
                                        .map(ToString::to_string);
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: job_id.to_string(),
                                        skill_id: skill_id.to_string(),
                                        title,
                                        summary: "单题 AI 补丁已就绪".to_string(),
                                        patch: CoursePatch::ItemPatch {
                                            section_id,
                                            unit_id,
                                            lesson_id,
                                            item_index: 0,
                                            item_id,
                                            before,
                                            after,
                                        },
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: job_id.to_string(),
                                        skill_id: skill_id.to_string(),
                                        error,
                                    });
                                }
                            }
                        });
                    } else {
                        self.copilot_state.last_feedback =
                            Some("当前课时暂无可处理的互动题项".to_string());
                    }
                } else {
                    self.copilot_state.last_feedback =
                        Some("请先选中一节课时再执行单题 AI 技能".to_string());
                }
            }
            RoutedIntent::ExplainGitDiff => {
                if let Some(ref dir) = self.store.course_dir {
                    let repo_dir = dir.clone();
                    let client = Arc::clone(&self.ai_client);
                    let cfg = self.settings.to_ai_config();
                    let tx = self.copilot_state.bg_tx.clone();
                    self.copilot_state.preview_busy = true;
                    let _ = self.copilot_state.register_cancellable_job(
                        "skill.explain_diff",
                        "AI 解释 Git 改动",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_explain_git_diff(&client, &cfg, &repo_dir).await {
                            Ok(body) => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: "skill.explain_diff".to_string(),
                                    skill_id: "git.explain_diff".to_string(),
                                    title: "🔀 Git Diff 智能解释".to_string(),
                                    body,
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(CopilotBgEvent::SkillFailed {
                                    job_id: "skill.explain_diff".to_string(),
                                    skill_id: "git.explain_diff".to_string(),
                                    error,
                                });
                            }
                        }
                    });
                } else {
                    self.copilot_state.last_feedback = Some("尚未打开本地课程目录".to_string());
                }
            }
            RoutedIntent::GenerateGitCommitMessage => {
                if let Some(ref dir) = self.store.course_dir {
                    let repo_dir = dir.clone();
                    let client = Arc::clone(&self.ai_client);
                    let cfg = self.settings.to_ai_config();
                    let tx = self.copilot_state.bg_tx.clone();
                    self.copilot_state.preview_busy = true;
                    let _ = self.copilot_state.register_cancellable_job(
                        "skill.commit_msg",
                        "AI 生成提交信息",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_generate_commit_message(&client, &cfg, &repo_dir).await {
                            Ok(body) => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: "skill.commit_msg".to_string(),
                                    skill_id: "git.commit_message".to_string(),
                                    title: "📝 建议 Git Commit Message".to_string(),
                                    body,
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(CopilotBgEvent::SkillFailed {
                                    job_id: "skill.commit_msg".to_string(),
                                    skill_id: "git.commit_message".to_string(),
                                    error,
                                });
                            }
                        }
                    });
                } else {
                    self.copilot_state.last_feedback = Some("尚未打开本地课程目录".to_string());
                }
            }
            RoutedIntent::ExpandGoalWithAi(goal_text) => {
                if self.store.is_loaded() {
                    let ai_cfg = self.settings.to_ai_config();
                    self.copilot_state.start_goal_expand_llm(
                        goal_text,
                        &self.store,
                        Arc::clone(&self.ai_client),
                        ai_cfg,
                        &self.rt,
                    );
                }
            }
            RoutedIntent::ImportWorkshopDraft | RoutedIntent::RunGroundedFill(_) => {
                self.workspace.focus_or_open(Pane::Workshop);
                self.copilot_state.last_feedback = Some(
                    "已打开 AI 课程工坊：可在「④ 导入与审阅」导入或运行基于词汇池的定稿补全"
                        .to_string(),
                );
            }
            RoutedIntent::JumpToLesson {
                section_id,
                unit_id,
                lesson_id,
                name,
            } => {
                self.selected = SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                };
                self.workspace.focus_or_open(Pane::Editor);
                self.copilot_state.last_feedback = Some(format!("已定位至课时：{name}"));
            }
            RoutedIntent::Unknown(raw) => {
                let allow_llm = self.copilot_state.policy.effective_flags().allow_llm_intent;
                if allow_llm && self.is_ai_configured() {
                    let spend = self.today_spend_usd();
                    match self
                        .copilot_state
                        .policy
                        .evaluate("intent.llm", true, false, spend)
                    {
                        PolicyDecision::Allow | PolicyDecision::AutoApply(_) => {
                            let ai_cfg = self.settings.to_ai_config();
                            self.copilot_state.start_llm_intent_fallback(
                                raw,
                                &self.store,
                                Arc::clone(&self.ai_client),
                                ai_cfg,
                                &self.rt,
                            );
                        }
                        PolicyDecision::Deny(msg) | PolicyDecision::ConfirmRequired(msg) => {
                            self.copilot_state.last_feedback = Some(msg);
                        }
                    }
                } else {
                    self.copilot_state.last_feedback = Some(format!(
                        "未匹配指令「{raw}」，可输入 `/help` 查看全部 {} 条斜杠命令",
                        turna_experience::SLASH_COMMANDS.len()
                    ));
                }
            }
        }
    }

    fn handle_deferred_action(&mut self, action: DeferredAppAction) {
        match action {
            DeferredAppAction::JumpToEditor(node) => {
                self.selected = node;
                self.workspace.focus_or_open(Pane::Editor);
            }
            DeferredAppAction::OpenNewLessonWizard {
                section_id,
                unit_id,
            } => {
                self.new_lesson_dialog.open_for(section_id, unit_id, true);
            }
            DeferredAppAction::RequestAiEdit(node) => {
                self.selected = node.clone();
                self.ai_tools.open_node_edit(node, "");
            }
            DeferredAppAction::RequestAiFixNode(node) => {
                self.selected = node.clone();
                self.do_validate();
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
                    let ai_cfg = self.settings.to_ai_config();
                    if probs.is_empty() {
                        self.ai_tools.open_node_edit(
                            node,
                            "检查并修复当前节点潜在的校验或内容规范问题",
                        );
                    } else {
                        self.ai_tools.start_fix_problems(
                            &self.store,
                            sec_id,
                            probs,
                            &self.ai_client,
                            &ai_cfg,
                            &self.rt,
                        );
                    }
                }
            }
            DeferredAppAction::RequestAiFixCurrentSection => {
                let sec_id = match &self.selected {
                    SelectedNode::Section(s)
                    | SelectedNode::Unit { section_id: s, .. }
                    | SelectedNode::Lesson { section_id: s, .. } => Some(s.clone()),
                    SelectedNode::None => {
                        self.store.bundle.sections.first().map(|s| s.id.clone())
                    }
                };
                if let Some(sid) = sec_id {
                    let probs: Vec<_> = if self.validation_selected.is_empty() {
                        self.store.last_problems.clone()
                    } else {
                        self.store
                            .last_problems
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| self.validation_selected.contains(i))
                            .map(|(_, p)| p.clone())
                            .collect()
                    };
                    let ai_cfg = self.settings.to_ai_config();
                    self.ai_tools.start_fix_problems(
                        &self.store,
                        sid,
                        probs,
                        &self.ai_client,
                        &ai_cfg,
                        &self.rt,
                    );
                    self.validation_selected.clear();
                }
            }
            DeferredAppAction::OpenValidationPane => {
                self.workspace.focus_or_open(Pane::Validation);
            }
            DeferredAppAction::ExecuteHealthStep { action_id, node } => {
                if !matches!(node, SelectedNode::None) {
                    self.selected = node;
                }
                let cmd = if action_id.starts_with('/') {
                    action_id
                } else {
                    format!("/{action_id}")
                };
                let routed = turna_experience::route_user_intent(&cmd, &self.store);
                if matches!(routed, RoutedIntent::Unknown(_)) {
                    if !matches!(self.selected, SelectedNode::None) {
                        self.workspace.focus_or_open(Pane::Editor);
                    } else {
                        self.workspace.focus_or_open(Pane::Resources);
                    }
                } else {
                    self.handle_routed_intent(routed);
                }
            }
            DeferredAppAction::Toast(msg, is_err) => {
                self.set_status(msg, is_err);
            }
            DeferredAppAction::RequestItemAiRewrite {
                section_id,
                unit_id,
                lesson_id,
                item_index,
                instruction,
            } => {
                self.selected = SelectedNode::Lesson {
                    section_id: section_id.clone(),
                    unit_id: unit_id.clone(),
                    lesson_id: lesson_id.clone(),
                };
                let ai_cfg = self.settings.to_ai_config();
                self.ai_tools.start_item_rewrite(
                    &self.store,
                    section_id,
                    unit_id,
                    lesson_id,
                    item_index,
                    instruction,
                    &self.ai_client,
                    &ai_cfg,
                    &self.rt,
                );
                self.set_status(
                    format!("正在调用 AI 改写第 {} 题，完成后经三色 Diff 确认...", item_index + 1),
                    false,
                );
            }
            DeferredAppAction::RoutedIntent(intent) => {
                self.handle_routed_intent(intent);
            }
            DeferredAppAction::ClosePane(pane) => {
                if self.workspace.is_open(pane) {
                    self.workspace.toggle_pane(pane);
                    if pane == Pane::Copilot {
                        self.copilot_state.open = false;
                    }
                    self.workspace.save();
                }
            }
            DeferredAppAction::AddPaneToLeaf {
                surface,
                node,
                pane,
            } => {
                self.workspace.add_pane_to_leaf(surface, node, pane);
                if pane == Pane::Copilot {
                    self.copilot_state.refresh(&self.store);
                }
                self.workspace.save();
            }
            DeferredAppAction::PickAndOpenCourseDir => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.request_open_course_dir(dir);
                }
            }
            DeferredAppAction::RequestOpenCourseDir(dir) => {
                self.request_open_course_dir(dir);
            }
            DeferredAppAction::ReloadOpenCourseFromDisk => {
                if let Some(dir) = self.store.course_dir.clone() {
                    self.open_course_dir_immediate(&dir);
                    self.set_status("Git 变更后已自动重载当前课程", false);
                }
            }
            DeferredAppAction::ToggleTeacherPane => {
                self.workspace.toggle_pane(Pane::Teacher);
            }
            DeferredAppAction::JumpToTeacher(target) => {
                self.selected = target;
                self.workspace.focus_or_open(Pane::Teacher);
            }
            DeferredAppAction::OpenWebPreviewForSection(sec_id) => {
                self.preview_dialog
                    .open_for_section(&self.store, &self.settings, &sec_id);
            }
            DeferredAppAction::RunOcrFile(path) => {
                let lang = self.store.bundle.index.language.clone();
                self.copilot_state.start_ocr_file(path, lang);
            }
            DeferredAppAction::RunValidation => {
                if self.store.is_loaded() {
                    self.do_validate();
                }
            }
        }
    }
}

enum DeferredAppAction {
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

struct TurnaDockViewer<'a> {
    ctx: &'a Context,
    rt: &'a Runtime,
    ai_client: &'a Arc<AiClient>,
    ai_cfg: &'a turna_ai::AiConfig,
    settings: &'a AppSettings,
    store: &'a mut CourseStore,
    selected: &'a mut SelectedNode,
    tree_state: &'a mut TreeState,
    editor_state: &'a mut EditorState,
    workshop_state: &'a mut WorkshopState,
    overview_state: &'a mut OverviewState,
    resources_state: &'a mut ResourcesState,
    teacher_state: &'a mut TeacherViewState,
    copilot_state: &'a mut CopilotState,
    validation_selected: &'a mut BTreeSet<usize>,
    err_count: usize,
    deferred: &'a mut Vec<DeferredAppAction>,
}

impl<'a> TabViewer for TurnaDockViewer<'a> {
    type Tab = Pane;

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        tab.id()
    }

    fn scroll_bars(&self, _tab: &Self::Tab) -> [bool; 2] {
        [false, true]
    }

    fn tab_style_override(
        &self,
        tab: &Self::Tab,
        global_style: &egui_dock::TabStyle,
    ) -> Option<egui_dock::TabStyle> {
        let p = palette(self.ctx);
        let fill = tab.body_fill(&p);
        let mut style = global_style.clone();
        style.tab_body.bg_fill = fill;
        style.active.bg_fill = fill;
        Some(style)
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        match tab {
            Pane::Validation if self.err_count > 0 => {
                format!("校验问题 ({})", self.err_count).into()
            }
            Pane::Overview if self.err_count > 0 => {
                format!("课程总览 (⚠{})", self.err_count).into()
            }
            Pane::Workshop if self.workshop_state.has_unfinished_draft() => {
                "AI 工坊 (●)".into()
            }
            Pane::Copilot if self.copilot_state.unread_count > 0 => {
                format!("助手 ({})", self.copilot_state.unread_count).into()
            }
            _ => tab.title().into(),
        }
    }

    fn add_popup(&mut self, ui: &mut egui::Ui, surface: SurfaceIndex, node: NodeIndex) {
        ui.set_min_width(150.0);
        for pane in Pane::ALL {
            if ui.button(pane.title()).clicked() {
                self.deferred.push(DeferredAppAction::AddPaneToLeaf {
                    surface,
                    node,
                    pane,
                });
                ui.close_menu();
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab) {
        if tab.requires_loaded_course() && !self.store.is_loaded() {
            let p = palette(ui.ctx());
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.label(
                        RichText::new(format!("「{}」需要先打开本地课程目录", tab.title()))
                            .size(14.0)
                            .color(p.text_secondary),
                    );
                    ui.add_space(10.0);
                    if primary_button(ui, Some(Icon::FolderOpen), "打开课程目录...").clicked() {
                        self.deferred.push(DeferredAppAction::PickAndOpenCourseDir);
                    }
                });
            });
            return;
        }

        match tab {
            Pane::CourseTree => {
                match show_course_tree(ui, self.store, self.selected, self.tree_state) {
                    TreeExternalAction::None => {}
                    TreeExternalAction::OpenNewLessonWizard {
                        section_id,
                        unit_id,
                    } => {
                        self.deferred.push(DeferredAppAction::OpenNewLessonWizard {
                            section_id,
                            unit_id,
                        });
                    }
                    TreeExternalAction::RequestAiEdit(node) => {
                        self.deferred.push(DeferredAppAction::RequestAiEdit(node));
                    }
                    TreeExternalAction::RequestAiFix(node) => {
                        self.deferred
                            .push(DeferredAppAction::RequestAiFixNode(node));
                    }
                    TreeExternalAction::Toast(msg, is_err) => {
                        self.deferred.push(DeferredAppAction::Toast(msg, is_err));
                    }
                    TreeExternalAction::FocusEditorName => {
                        self.editor_state.focus_name_requested = true;
                        self.deferred
                            .push(DeferredAppAction::JumpToEditor(self.selected.clone()));
                    }
                    TreeExternalAction::ToggleTeacherPane => {
                        self.deferred.push(DeferredAppAction::ToggleTeacherPane);
                    }
                }
            }
            Pane::Editor => {
                show_ambient_banner(ui, self.store, self.copilot_state);
                match show_editor_panel(ui, self.store, self.selected, self.editor_state) {
                    EditorExternalAction::None => {}
                    EditorExternalAction::RequestAiEdit(node) => {
                        self.deferred.push(DeferredAppAction::RequestAiEdit(node));
                    }
                    EditorExternalAction::OpenNewLessonWizard {
                        section_id,
                        unit_id,
                    } => {
                        self.deferred.push(DeferredAppAction::OpenNewLessonWizard {
                            section_id,
                            unit_id,
                        });
                    }
                    EditorExternalAction::Toast(msg, is_err) => {
                        self.deferred.push(DeferredAppAction::Toast(msg, is_err));
                    }
                }
            }
            Pane::Workshop => {
                match show_workshop_view(
                    self.ctx,
                    ui,
                    self.store,
                    self.workshop_state,
                    self.settings,
                    self.ai_client,
                    self.ai_cfg,
                    self.rt,
                ) {
                    WorkshopAction::None => {}
                    WorkshopAction::JumpToEditor(target) => {
                        self.deferred.push(DeferredAppAction::JumpToEditor(target));
                    }
                    WorkshopAction::JumpToTeacher(target) => {
                        self.deferred.push(DeferredAppAction::JumpToTeacher(target));
                    }
                    WorkshopAction::OpenWebPreview(sec_id) => {
                        self.deferred
                            .push(DeferredAppAction::OpenWebPreviewForSection(sec_id));
                    }
                    WorkshopAction::TriggerOcrFile(path) => {
                        self.deferred.push(DeferredAppAction::RunOcrFile(path));
                    }
                }
            }
            Pane::Overview => match show_overview_view(ui, self.store, self.overview_state) {
                OverviewAction::None => {}
                OverviewAction::JumpToNode(target) => {
                    self.deferred.push(DeferredAppAction::JumpToEditor(target));
                }
                OverviewAction::OpenValidationPane => {
                    self.deferred.push(DeferredAppAction::OpenValidationPane);
                }
                OverviewAction::RunValidation => {
                    self.deferred.push(DeferredAppAction::RunValidation);
                }
                OverviewAction::ExecuteHealthStep { action_id, node } => {
                    self.deferred
                        .push(DeferredAppAction::ExecuteHealthStep { action_id, node });
                }
            },
            Pane::Resources => {
                match show_resources_view(
                    ui,
                    self.store,
                    self.resources_state,
                    self.settings,
                    self.rt,
                ) {
                    GitLibraryAction::None => {}
                    GitLibraryAction::RequestOpenCourse(dir) => {
                        self.deferred
                            .push(DeferredAppAction::RequestOpenCourseDir(dir));
                    }
                    GitLibraryAction::ReloadOpenCourse => {
                        self.deferred
                            .push(DeferredAppAction::ReloadOpenCourseFromDisk);
                    }
                }
            }
            Pane::Teacher => {
                match show_teacher_view(ui, self.store, self.selected, self.teacher_state) {
                    TeacherAction::None => {}
                    TeacherAction::RequestItemAiRewrite {
                        section_id,
                        unit_id,
                        lesson_id,
                        item_index,
                        instruction,
                    } => {
                        self.deferred.push(DeferredAppAction::RequestItemAiRewrite {
                            section_id,
                            unit_id,
                            lesson_id,
                            item_index,
                            instruction,
                        });
                    }
                }
            }
            Pane::Copilot => match show_copilot_dock(ui, self.store, self.copilot_state) {
                CopilotOutput::None => {}
                CopilotOutput::Close => {
                    self.deferred.push(DeferredAppAction::ClosePane(Pane::Copilot));
                }
                CopilotOutput::Routed(intent) => {
                    self.deferred.push(DeferredAppAction::RoutedIntent(intent));
                }
            },
            Pane::Validation => {
                inset_panel(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "校验与 Lint 问题 ({} 条) — 点击可定位节点",
                                self.store.last_problems.len()
                            ))
                            .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !self.store.last_problems.is_empty() {
                                let fix_label = if self.validation_selected.is_empty() {
                                    "AI 自动修正当前章节全部问题".to_string()
                                } else {
                                    format!(
                                        "AI 批量修正已选 ({}) 项",
                                        self.validation_selected.len()
                                    )
                                };
                                if ui.small_button(fix_label).clicked() {
                                    self.deferred
                                        .push(DeferredAppAction::RequestAiFixCurrentSection);
                                }
                                if !self.validation_selected.is_empty()
                                    && ui.small_button("清空勾选").clicked()
                                {
                                    self.validation_selected.clear();
                                }
                            }
                        });
                    });
                });
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("validation_pane_scroll")
                    .show(ui, |ui| {
                        if self.store.last_problems.is_empty() {
                            ui.colored_label(SUCCESS_GREEN, "✓ 无校验错误或警告");
                        } else {
                            for (idx, p) in self.store.last_problems.iter().enumerate() {
                                let (badge, color) = match p.level {
                                    ProblemLevel::Error => ("ERROR", DANGER_RED),
                                    ProblemLevel::Warning => ("WARN", WARN_AMBER),
                                };
                                let friendly = humanize_problem(p);
                                ui.horizontal_wrapped(|ui| {
                                    let mut checked = self.validation_selected.contains(&idx);
                                    if ui.checkbox(&mut checked, "").changed() {
                                        if checked {
                                            self.validation_selected.insert(idx);
                                        } else {
                                            self.validation_selected.remove(&idx);
                                        }
                                    }
                                    ui.colored_label(color, format!("[{badge}]"));
                                    if !p.path.is_empty() {
                                        ui.monospace(&p.path);
                                    }
                                    let lookup = format!("{} {}", p.path, p.message);
                                    if ui
                                        .add(
                                            egui::Label::new(&friendly)
                                                .sense(egui::Sense::click()),
                                        )
                                        .on_hover_text(format!(
                                            "原始信息：{}\n点击定位到课程树与编辑器",
                                            p.message
                                        ))
                                        .clicked()
                                    {
                                        if let Some((sid, uid, lid)) =
                                            self.store.locate_node_by_path(&lookup)
                                        {
                                            let target = match (uid, lid) {
                                                (Some(u), Some(l)) => SelectedNode::Lesson {
                                                    section_id: sid,
                                                    unit_id: u,
                                                    lesson_id: l,
                                                },
                                                (Some(u), None) => SelectedNode::Unit {
                                                    section_id: sid,
                                                    unit_id: u,
                                                },
                                                _ => SelectedNode::Section(sid),
                                            };
                                            self.deferred
                                                .push(DeferredAppAction::JumpToEditor(target));
                                        }
                                    }
                                });
                            }
                        }
                    });
            }
        }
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
        app.settings_dialog.open = true;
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
            app.settings_dialog.category = cat;
            step_frames(&ctx, &mut app, 1);
        }
        app.settings_dialog.open = false;

        // Command palette
        app.palette_state.trigger_open();
        step_frames(&ctx, &mut app, 2);
        app.palette_state.open = false;

        // New course dialog
        app.new_course_dialog.open = true;
        step_frames(&ctx, &mut app, 2);
        app.new_course_dialog.open = false;

        // New lesson wizard dialog
        if let Some(sec) = app.store.bundle.sections.first() {
            if let Some(unit) = sec.units.first() {
                app.new_lesson_dialog.section_id = sec.id.clone();
                app.new_lesson_dialog.unit_id = unit.id.clone();
                app.new_lesson_dialog.open = true;
                step_frames(&ctx, &mut app, 2);
                app.new_lesson_dialog.open = false;
            }
        }

        // Course plan window
        app.course_plan_state.open = true;
        step_frames(&ctx, &mut app, 2);
        app.course_plan_state.open = false;

        // Delivery dialog + Manifest dialog
        app.open_delivery_dialog();
        step_frames(&ctx, &mut app, 2);
        app.delivery_dialog.open = false;

        app.manifest_dialog.open_and_load(&app.store);
        step_frames(&ctx, &mut app, 2);
        app.manifest_dialog.open = false;

        // Audio TTS & Web Preview dialogs
        app.audio_dialog.scan(&app.store, &app.settings);
        app.audio_dialog.open = true;
        step_frames(&ctx, &mut app, 2);
        app.audio_dialog.open = false;

        app.preview_dialog.open = true;
        step_frames(&ctx, &mut app, 2);
        app.preview_dialog.open = false;

        // AI tools modals (Node Edit, Batch Fix, Quality Campaign, Error Analyzer)
        let target = app.selected.clone();
        app.ai_tools.open_node_edit(target, "润色教学示例");
        step_frames(&ctx, &mut app, 1);
        app.ai_tools.node_edit_open = false;

        app.ai_tools.batch_fix_open = true;
        step_frames(&ctx, &mut app, 1);
        app.ai_tools.batch_fix_open = false;

        app.ai_tools.campaign_open = true;
        step_frames(&ctx, &mut app, 1);
        app.ai_tools.campaign_open = false;

        app.ai_tools.error_analyzer_open = true;
        step_frames(&ctx, &mut app, 1);
        app.ai_tools.error_analyzer_open = false;

        // Unsaved changes guard modal
        app.pending_dirty_action = Some(PendingDirtyAction::CloseApp);
        step_frames(&ctx, &mut app, 1);
        app.pending_dirty_action = None;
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
}
