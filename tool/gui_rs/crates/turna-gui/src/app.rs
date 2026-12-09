//! Main single-shell multi-view application for Turna Course Editor (Rust).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Context, Key, Modifiers, RichText, ScrollArea, ViewportCommand};
use egui_dock::{DockArea, NodeIndex, SurfaceIndex, TabViewer};
use tokio::runtime::Runtime;
use turna_ai::AiClient;
use turna_course_core::{
    convert_apkg_to_sections, humanize_problem, init_new_course, parse_apkg, CourseCliValidator,
    CourseStore, NativeCourseValidator, NewCourseConfig, ProblemLevel,
};
use turna_experience::{
    build_publish_brief, build_save_brief, run_git_skill_summary, run_pos_skill,
    run_save_pipeline, run_soft_autopilot, run_term_conflict_skill, MemoryStore, PolicyDecision,
    RoutedIntent, SuggestionAction,
};

use crate::dialogs::ai_tools::{show_ai_tools_dialogs, AiToolsExternalAction, AiToolsState};
use crate::dialogs::audio::{show_audio_dialog, AudioDialogState};
use crate::dialogs::command_palette::{
    show_command_palette, CommandPaletteState, PaletteAction,
};
use crate::dialogs::course_plan::{show_course_plan_window, CoursePlanWindowState};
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
    CopilotOutput, CopilotState,
};
use crate::views::editor::{show_editor_panel, EditorExternalAction, EditorState};
use crate::views::git_library::GitLibraryAction;
use crate::views::overview::{show_overview_view, OverviewAction, OverviewState};
use crate::views::resources::{show_resources_view, ResourceTab, ResourcesState};
use crate::views::teacher::{show_teacher_view, TeacherAction, TeacherViewState};
use crate::views::tree::{show_course_tree, TreeExternalAction, TreeState};
use crate::views::workshop::{show_workshop_view, WorkshopState};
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
    status_message: String,
    status_is_error: bool,
    validation_selected: BTreeSet<usize>,
    toasts: ToastManager,
}

impl TurnaEditorApp {
    pub fn new(initial_dir: Option<PathBuf>, settings: AppSettings, use_cli_validator: bool) -> Self {
        let cli_validator = if use_cli_validator {
            CourseCliValidator::discover(initial_dir.as_deref())
                .or_else(|| CourseCliValidator::discover(None))
        } else {
            None
        };

        let mut store = CourseStore::new();
        store.max_undo = settings.max_undo;

        let rt = Runtime::new().expect("create tokio runtime");
        let data_root = directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".turna_var"));
        let ai_client = Arc::new(AiClient::with_usage_log(data_root.join("ai_usage.jsonl")));
        let workshop_root =
            turna_ai::default_workshop_root(initial_dir.as_deref(), data_root.join("textbooks"));
        let plans_root = turna_ai::default_course_plans_root(
            initial_dir.as_deref(),
            data_root.join("course_plans"),
        );

        let workspace = WorkspaceState::load();
        let mut copilot_state = CopilotState::default();
        copilot_state.open = workspace.is_open(Pane::Copilot);
        copilot_state
            .bus
            .attach_defer_store(data_root.join("experience_defer.json"));
        copilot_state.memory = MemoryStore::with_author_path(data_root.join("author_profile.json"));
        copilot_state.policy.config = settings.to_policy_config();

        let mut app = Self {
            rt,
            ai_client,
            store,
            cli_validator,
            use_cli_validator,
            settings,
            op_log: OperationLog::default(),
            workspace,
            selected: SelectedNode::None,
            tree_state: TreeState::default(),
            editor_state: EditorState::default(),
            workshop_state: WorkshopState::new(workshop_root),
            overview_state: OverviewState::default(),
            resources_state: ResourcesState::default(),
            teacher_state: TeacherViewState::default(),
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
        if self.store.is_dirty() {
            self.pending_dirty_action = Some(PendingDirtyAction::OpenNewCourseDialog);
        } else {
            self.new_course_dialog.open = true;
            self.new_course_dialog.error = None;
        }
    }

    fn open_course_dir_immediate(&mut self, dir: &Path) {
        if self.use_cli_validator && self.cli_validator.is_none() {
            self.cli_validator = CourseCliValidator::discover(Some(dir));
        }
        match self.store.load(dir) {
            Ok(()) => {
                self.selected = self
                    .store
                    .bundle
                    .sections
                    .first()
                    .map(|s| SelectedNode::Section(s.id.clone()))
                    .unwrap_or(SelectedNode::None);
                self.overview_state.health.scanned = false;
                let persist_proj = self
                    .copilot_state
                    .policy
                    .config
                    .flags
                    .persist_project_memory;
                self.copilot_state.memory.attach_course(dir, persist_proj);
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
        let include_brief = self.copilot_state.policy.config.flags.auto_save_brief;
        let run_auto = self.settings.experience_soft_autopilot_on_save;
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
        let auto_suffix = match &pipe.autopilot_summary {
            Some(a) if a.total_changes() > 0 => format!("（{}）", a.human_summary()),
            _ => String::new(),
        };
        let msg = format!("{}{auto_suffix}", pipe.save_message);
        self.set_status(msg, !ok);
        if !ok || pipe.warnings_count > 0 {
            self.workspace.focus_or_open(Pane::Validation);
        }
        if let Some(hint) = pipe.quality_hint {
            self.toasts.push(hint.clone(), ToastKind::Warn);
            self.copilot_state.last_feedback = Some(hint);
        } else if let Some(brief) = pipe.save_brief {
            self.copilot_state.last_feedback = Some(brief);
        }
        self.copilot_state.refresh(&self.store);
        self.op_log.record_with_telemetry(
            if ok { "保存成功" } else { "保存回滚" },
            self.status_message.clone(),
            self.settings.telemetry_enabled,
        );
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
                self.store.push_undo();
                let mut added_secs = 0usize;
                let mut first_sid = None;
                for sec in sections {
                    if first_sid.is_none() {
                        first_sid = Some(sec.id.clone());
                    }
                    let file = format!("sections/{}.json", sec.id);
                    self.store.bundle.index.sections.push(turna_course_core::SectionShell {
                        id: sec.id.clone(),
                        name: sec.name.clone(),
                        description: sec.description.clone(),
                        level: sec.level.clone(),
                        prerequisite_section_ids: sec.prerequisite_section_ids.clone(),
                        file,
                        extra: Default::default(),
                    });
                    self.store.bundle.sections.push(sec);
                    added_secs += 1;
                }
                if let Some(sid) = first_sid {
                    self.selected = SelectedNode::Section(sid);
                    self.workspace.focus_or_open(Pane::Editor);
                }
                self.copilot_state.refresh(&self.store);
                let msg = format!(
                    "已导入 Anki 牌组：新增 {added_secs} 个章节（含 {} 张卡片，支持 Ctrl+Z 撤销）",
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
                if self.store.is_loaded() {
                    self.delivery_dialog.run_check(&self.store);
                    self.delivery_dialog.open = true;
                }
            }
            PaletteAction::OpenAudioGenerator => {
                if self.store.is_loaded() {
                    self.audio_dialog.scan(&self.store);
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
                self.handle_routed_intent(RoutedIntent::RunVoiceSkill);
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
            let wants_kb = ctx.wants_keyboard_input();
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
                self.settings.experience_mode = "observer".to_string();
                self.settings.experience_flags.dangerous_skill_lock = true;
                self.settings.save();
                self.copilot_state.last_feedback = Some(msg.clone());
                self.copilot_state.refresh(&self.store);
                self.set_status(msg, false);
            } else if i.consume_key(Modifiers::COMMAND, Key::D) {
                if let SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } = self.selected.clone()
                {
                    if let Some(new_id) = self.store.clone_lesson(&section_id, &unit_id, &lesson_id)
                    {
                        self.selected = SelectedNode::Lesson {
                            section_id,
                            unit_id,
                            lesson_id: new_id,
                        };
                        self.status_message = "已克隆课时".to_string();
                    }
                }
            }
        });
    }
}

impl eframe::App for TurnaEditorApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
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
        self.copilot_state.poll_bg_events();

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
                                    if ui.button(&dir_str).clicked() {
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
                                self.delivery_dialog.run_check(&self.store);
                                self.delivery_dialog.open = true;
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
                                self.audio_dialog.scan(&self.store);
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
        let mut confirmed_action: Option<SuggestionAction> = None;
        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.bg_chrome)
                    .stroke(egui::Stroke::new(1.0_f32, p.border))
                    .inner_margin(egui::Margin::symmetric(14, 6)),
            )
            .show(ctx, |ui| {
            if let Some(act) = show_preview_host_strip(ui, &mut self.copilot_state) {
                confirmed_action = Some(act);
            }

            ui.horizontal(|ui| {
                let color = if self.status_is_error {
                    DANGER_RED
                } else {
                    ui.visuals().text_color()
                };
                ui.colored_label(color, &self.status_message);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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

        if let Some(act) = confirmed_action {
            self.apply_suggestion_action(act);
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
        self.copilot_state.suggestion_ctx.selected_resource_count =
            self.resources_state.selected_ids.len();
        self.copilot_state.bus.update_focus("editor", fs, fu, fl);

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
                                                ui.label(
                                                    RichText::new(&d)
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
        show_manifest_dialog(ctx, &mut self.manifest_dialog, &self.store);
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
            } => {
                self.selected = SelectedNode::Section(section_id.clone());
                self.ai_tools
                    .open_node_edit(SelectedNode::Section(section_id), &prompt);
                self.set_status(
                    format!("已载入 {} 条审校批注至 AI 局部编辑器", feedback_ids.len()),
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
            AiToolsExternalAction::Applied(msg) => {
                self.set_status(msg, false);
                self.copilot_state.refresh(&self.store);
                self.preview_dialog
                    .on_course_updated_after_ai_apply(&self.store);
            }
        }
        if let Some(target) = show_course_plan_window(
            ctx,
            &mut self.course_plan_state,
            &mut self.store,
            &self.ai_client,
            &ai_cfg,
            &self.rt,
        ) {
            self.selected = target;
            self.workspace.focus_or_open(Pane::Editor);
        }

        if let Some(msg) = show_goal_sandbox_dialog(
            ctx,
            &mut self.copilot_state,
            &mut self.store,
            &self.ai_client,
            &ai_cfg,
            &self.rt,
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
        show_job_tray_window(ctx, &mut self.copilot_state);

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
            self.copilot_state.ambient_enabled = self.settings.experience_ambient_enabled;
            self.copilot_state.policy.config = self.settings.to_policy_config();
            self.copilot_state.refresh(&self.store);
        }

        if let Some(action) = show_command_palette(ctx, &mut self.palette_state, &self.store) {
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

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.settings.save();
        self.workspace.save();
    }
}

impl TurnaEditorApp {
    fn apply_pending_action(&mut self, ctx: &Context, act: PendingDirtyAction) {
        match act {
            PendingDirtyAction::OpenDir(dir) => self.open_course_dir_immediate(&dir),
            PendingDirtyAction::OpenNewCourseDialog => {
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
                if self.store.is_loaded() {
                    self.delivery_dialog.run_check(&self.store);
                    self.delivery_dialog.open = true;
                }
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
                    self.audio_dialog.scan(&self.store);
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
                    self.ai_tools.open_node_edit(target, &instr);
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
                    self.ai_tools.start_item_rewrite(
                        &self.store,
                        section_id,
                        unit_id,
                        lesson_id,
                        0,
                        if instr.is_empty() {
                            "优化题干与选项质量，使其更符合 CEFR 等级".to_string()
                        } else {
                            instr
                        },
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
                    .add_filter("图片", &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"])
                    .pick_file()
                {
                    self.copilot_state.start_ocr_file(path);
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
                self.copilot_state
                    .start_voice_capture(self.settings.voice_whisper_cli.clone());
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
                self.copilot_state.last_feedback = Some(format!(
                    "未匹配指令「{raw}」，可输入 `/help` 查看全部 {} 条斜杠命令",
                    turna_experience::SLASH_COMMANDS.len()
                ));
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
        }
    }
}

enum DeferredAppAction {
    JumpToEditor(SelectedNode),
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
                if let Some(target) = show_workshop_view(
                    self.ctx,
                    ui,
                    self.store,
                    self.workshop_state,
                    self.settings,
                    self.ai_client,
                    self.ai_cfg,
                    self.rt,
                ) {
                    self.deferred.push(DeferredAppAction::JumpToEditor(target));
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
