//! Main single-shell multi-view application for Turna Course Editor (Rust).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Context, Key, Modifiers, RichText, ScrollArea, ViewportCommand};
use tokio::runtime::Runtime;
use turna_ai::AiClient;
use turna_course_core::{
    init_new_course, CourseCliValidator, CourseStore, NativeCourseValidator, NewCourseConfig,
    ProblemLevel,
};
use turna_experience::{run_soft_autopilot, RoutedIntent, SuggestionAction};

use crate::dialogs::audio::{show_audio_dialog, AudioDialogState};
use crate::dialogs::command_palette::{
    show_command_palette, CommandPaletteState, PaletteAction,
};
use crate::dialogs::course_plan::{show_course_plan_window, CoursePlanWindowState};
use crate::dialogs::delivery::{show_delivery_dialog, DeliveryDialogState};
use crate::dialogs::preview::{show_preview_dialog, PreviewDialogState};
use crate::dialogs::{
    show_new_course_dialog, show_unsaved_dialog, NewCourseDialogState, PendingDirtyAction,
    UnsavedDecision,
};
use crate::settings::{
    show_settings_dialog, AppSettings, OperationLog, SettingsDialogState,
};
use crate::theme::{apply_theme, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::copilot::{
    show_copilot_dock, show_preview_host_strip, CopilotOutput, CopilotState,
};
use crate::views::editor::{show_editor_panel, EditorState};
use crate::views::overview::{show_overview_view, OverviewState};
use crate::views::resources::{show_resources_view, ResourcesState};
use crate::views::teacher::{show_teacher_view, TeacherViewState};
use crate::views::tree::{show_course_tree, TreeState};
use crate::views::workshop::{show_workshop_view, WorkshopState};
use crate::views::SelectedNode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveView {
    Editor,
    Workshop,
    Overview,
    Resources,
    Teacher,
}

pub struct TurnaEditorApp {
    rt: Runtime,
    ai_client: Arc<AiClient>,
    store: CourseStore,
    cli_validator: Option<CourseCliValidator>,
    use_cli_validator: bool,
    settings: AppSettings,
    op_log: OperationLog,
    active_view: ActiveView,
    validation_drawer_open: bool,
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
    audio_dialog: AudioDialogState,
    preview_dialog: PreviewDialogState,
    settings_dialog: SettingsDialogState,
    palette_state: CommandPaletteState,
    new_course_dialog: NewCourseDialogState,
    pending_dirty_action: Option<PendingDirtyAction>,
    allow_close: bool,
    status_message: String,
    status_is_error: bool,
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
        let ai_client = Arc::new(AiClient::new());
        let data_root = directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".turna_var"));

        let mut app = Self {
            rt,
            ai_client,
            store,
            cli_validator,
            use_cli_validator,
            settings,
            op_log: OperationLog::default(),
            active_view: ActiveView::Editor,
            validation_drawer_open: false,
            selected: SelectedNode::None,
            tree_state: TreeState::default(),
            editor_state: EditorState::default(),
            workshop_state: WorkshopState::new(data_root.join("textbooks")),
            overview_state: OverviewState::default(),
            resources_state: ResourcesState::default(),
            teacher_state: TeacherViewState::default(),
            copilot_state: CopilotState::default(),
            course_plan_state: CoursePlanWindowState::new(data_root.join("course_plans")),
            delivery_dialog: DeliveryDialogState::default(),
            audio_dialog: AudioDialogState::default(),
            preview_dialog: PreviewDialogState::default(),
            settings_dialog: SettingsDialogState::default(),
            palette_state: CommandPaletteState::default(),
            new_course_dialog: NewCourseDialogState::default(),
            pending_dirty_action: None,
            allow_close: false,
            status_message: "就绪 — 点击「打开课程目录」或「新建」开始".to_string(),
            status_is_error: false,
        };

        if let Some(dir) = initial_dir {
            app.open_course_dir_immediate(&dir);
        }
        app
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
        let auto = run_soft_autopilot(&mut self.store);
        let res = match (&self.cli_validator, self.use_cli_validator) {
            (Some(v), true) => self.store.save_with_validator(v),
            _ => self.store.save_with_validator(&NativeCourseValidator),
        };
        let ok = res.ok;
        let auto_suffix = if auto.total_changes() > 0 {
            format!("（{}）", auto.human_summary())
        } else {
            String::new()
        };
        self.status_message = format!("{}{auto_suffix}", res.message);
        self.status_is_error = !ok;
        if !ok || !res.warnings.is_empty() {
            self.validation_drawer_open = true;
        }
        self.copilot_state.refresh(&self.store);
        self.op_log.record(
            if ok { "保存成功" } else { "保存回滚" },
            self.status_message.clone(),
        );
        ok
    }

    fn do_validate(&mut self) {
        let (errs, warns) = match (&self.cli_validator, self.use_cli_validator) {
            (Some(v), true) => self.store.run_validation(v),
            _ => self.store.run_validation(&NativeCourseValidator),
        };
        self.validation_drawer_open = true;
        self.status_is_error = !errs.is_empty();
        self.status_message = format!("校验完成：{} 个错误，{} 条警告", errs.len(), warns.len());
        self.op_log
            .record("校验", format!("{} errors / {} warnings", errs.len(), warns.len()));
    }

    fn execute_palette_action(&mut self, ctx: &Context, action: PaletteAction) {
        match action {
            PaletteAction::SwitchEditor => self.active_view = ActiveView::Editor,
            PaletteAction::SwitchWorkshop => self.active_view = ActiveView::Workshop,
            PaletteAction::SwitchOverview => self.active_view = ActiveView::Overview,
            PaletteAction::SwitchResources => self.active_view = ActiveView::Resources,
            PaletteAction::SwitchTeacher => self.active_view = ActiveView::Teacher,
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
                self.copilot_state.open = !self.copilot_state.open;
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
                    self.active_view = ActiveView::Overview;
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
                self.settings.dark_mode = !self.settings.dark_mode;
                apply_theme(ctx, self.settings.theme_mode());
                self.settings.save();
            }
            PaletteAction::ToggleSidebar => {
                self.settings.sidebar_visible = !self.settings.sidebar_visible;
                self.settings.save();
            }
            PaletteAction::SelectNode(node) => {
                self.selected = node;
                self.active_view = ActiveView::Editor;
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::J) {
                self.copilot_state.open = !self.copilot_state.open;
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
            if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) {
                if self.store.redo() {
                    self.status_message = "已重做".to_string();
                }
            } else if i.consume_key(Modifiers::COMMAND, Key::Z) && self.store.undo() {
                self.status_message = "已撤销".to_string();
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num1) {
                self.active_view = ActiveView::Editor;
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num2) {
                self.active_view = ActiveView::Workshop;
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num3) {
                self.active_view = ActiveView::Overview;
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num4) {
                self.active_view = ActiveView::Resources;
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num5) {
                self.active_view = ActiveView::Teacher;
            }
            if i.consume_key(Modifiers::COMMAND, Key::B) {
                self.settings.sidebar_visible = !self.settings.sidebar_visible;
                self.settings.save();
            }
            if i.consume_key(Modifiers::COMMAND, Key::D) {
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
        // Intercept window close if dirty
        if ctx.input(|i| i.viewport().close_requested()) && self.store.is_dirty() && !self.allow_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.pending_dirty_action = Some(PendingDirtyAction::CloseApp);
        }

        self.handle_shortcuts(ctx);

        let err_count = self
            .store
            .last_problems
            .iter()
            .filter(|p| p.level == ProblemLevel::Error)
            .count();

        // Top action bar
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Turna GUI · Rust").strong().color(BRAND_TEAL));
                ui.separator();

                if ui.button("📂 打开").on_hover_text("打开本地课程目录").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.request_open_course_dir(dir);
                    }
                }

                if ui.button("✨ 新建").on_hover_text("初始化新课程目录").clicked() {
                    self.request_new_course_dialog();
                }

                if !self.settings.recent_dirs.is_empty() {
                    let recent_clone = self.settings.recent_dirs.clone();
                    ui.menu_button("🕒 最近", |ui| {
                        for dir_str in recent_clone {
                            if ui.button(&dir_str).clicked() {
                                self.request_open_course_dir(PathBuf::from(&dir_str));
                                ui.close_menu();
                            }
                        }
                    });
                }

                ui.separator();

                let dirty_mark = if self.store.is_dirty() { " *" } else { "" };
                if ui
                    .add_enabled(
                        self.store.is_loaded(),
                        egui::Button::new(format!("💾 保存{dirty_mark}")),
                    )
                    .on_hover_text("Ctrl+S：暂存 → course_cli validate → 失败自动回滚")
                    .clicked()
                {
                    self.do_save();
                }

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

                if ui
                    .add_enabled(self.store.is_loaded(), egui::Button::new("🛡 校验"))
                    .on_hover_text("运行 course_cli validate & lint")
                    .clicked()
                {
                    self.do_validate();
                }

                if ui
                    .button("🗺 规划")
                    .on_hover_text("打开整门课程规划窗口")
                    .clicked()
                {
                    self.course_plan_state.open = true;
                }

                ui.menu_button("🚀 发布", |ui| {
                    if ui
                        .add_enabled(self.store.is_loaded(), egui::Button::new("📋 定稿与媒体硬门检查"))
                        .clicked()
                    {
                        self.delivery_dialog.run_check(&self.store);
                        self.delivery_dialog.open = true;
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(self.store.is_loaded(), egui::Button::new("🔊 生成听力音频 (MiniMax TTS)"))
                        .clicked()
                    {
                        self.audio_dialog.scan(&self.store);
                        self.audio_dialog.open = true;
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(self.store.is_loaded(), egui::Button::new("🌐 网页预览与发布"))
                        .clicked()
                    {
                        self.preview_dialog.open = true;
                        ui.close_menu();
                    }
                });

                if ui
                    .button("⌘ 命令")
                    .on_hover_text("打开命令面板 (Ctrl+K)")
                    .clicked()
                {
                    self.palette_state.trigger_open();
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("⚙ 设置")
                        .on_hover_text("偏好与设置 (Ctrl+,)")
                        .clicked()
                    {
                        self.settings_dialog.open = true;
                    }
                    let theme_label = if self.settings.dark_mode {
                        "☀ 浅色"
                    } else {
                        "🌙 深色"
                    };
                    if ui.button(theme_label).clicked() {
                        self.settings.dark_mode = !self.settings.dark_mode;
                        apply_theme(ctx, self.settings.theme_mode());
                        self.settings.save();
                    }
                    if let Some(dir) = &self.store.course_dir {
                        ui.label(RichText::new(dir.display().to_string()).small().weak());
                    }
                });
            });
        });

        // Bottom status bar + optional PreviewHost strip + optional validation drawer
        let mut problem_jump: Option<SelectedNode> = None;
        let mut confirmed_action: Option<SuggestionAction> = None;
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            if let Some(act) = show_preview_host_strip(ui, &mut self.copilot_state) {
                confirmed_action = Some(act);
            }
            if self.validation_drawer_open {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "校验与 Lint 问题 ({} 条) — 点击可定位节点",
                            self.store.last_problems.len()
                        ))
                        .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("收起 ✕").clicked() {
                            self.validation_drawer_open = false;
                        }
                    });
                });
                ScrollArea::vertical()
                    .max_height(150.0)
                    .id_salt("validation_drawer_scroll")
                    .show(ui, |ui| {
                        if self.store.last_problems.is_empty() {
                            ui.colored_label(SUCCESS_GREEN, "✓ 无校验错误或警告");
                        } else {
                            for p in &self.store.last_problems {
                                let (badge, color) = match p.level {
                                    ProblemLevel::Error => ("ERROR", DANGER_RED),
                                    ProblemLevel::Warning => ("WARN", WARN_AMBER),
                                };
                                ui.horizontal(|ui| {
                                    ui.colored_label(color, format!("[{badge}]"));
                                    if !p.path.is_empty() {
                                        ui.monospace(&p.path);
                                    }
                                    let lookup = format!("{} {}", p.path, p.message);
                                    if ui
                                        .add(egui::Label::new(&p.message).sense(egui::Sense::click()))
                                        .on_hover_text("点击尝试定位到课程树")
                                        .clicked()
                                    {
                                        if let Some((sid, uid, lid)) =
                                            self.store.locate_node_by_path(&lookup)
                                        {
                                            problem_jump = Some(match (uid, lid) {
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
                                            });
                                        }
                                    }
                                });
                            }
                        }
                    });
                ui.separator();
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
                    let label = if err_count > 0 {
                        format!("⚠ 问题 ({err_count})")
                    } else {
                        format!("校验面板 ({})", self.store.last_problems.len())
                    };
                    if ui.small_button(label).clicked() {
                        self.validation_drawer_open = !self.validation_drawer_open;
                    }
                });
            });
        });

        if let Some(node) = problem_jump {
            self.selected = node;
            self.active_view = ActiveView::Editor;
        }
        if let Some(act) = confirmed_action {
            self.apply_suggestion_action(act);
        }

        // Right-side Copilot Dock (`Ctrl+J`)
        if self.copilot_state.open {
            if !ctx.wants_keyboard_input() {
                if ctx.input(|i| i.key_pressed(Key::OpenBracket)) {
                    self.copilot_state.select_prev();
                }
                if ctx.input(|i| i.key_pressed(Key::CloseBracket)) {
                    self.copilot_state.select_next();
                }
            }
            let mut dock_out = CopilotOutput::None;
            egui::SidePanel::right("copilot_dock")
                .default_width(300.0)
                .min_width(240.0)
                .show(ctx, |ui| {
                    dock_out = show_copilot_dock(ui, &self.store, &mut self.copilot_state);
                });
            match dock_out {
                CopilotOutput::Routed(intent) => self.handle_routed_intent(intent),
                CopilotOutput::None => {}
            }
        }

        // Left 54px Activity Bar
        egui::SidePanel::left("activity_bar")
            .resizable(false)
            .exact_width(54.0)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    if ui
                        .selectable_label(self.active_view == ActiveView::Editor, "📁\n编辑")
                        .on_hover_text("编辑视图 (Ctrl+1)")
                        .clicked()
                    {
                        self.active_view = ActiveView::Editor;
                    }
                    ui.add_space(8.0);
                    if ui
                        .selectable_label(self.active_view == ActiveView::Workshop, "✨\n工坊")
                        .on_hover_text("AI 课程工坊 (Ctrl+2)")
                        .clicked()
                    {
                        self.active_view = ActiveView::Workshop;
                    }
                    ui.add_space(8.0);
                    let ov_label = if err_count > 0 {
                        format!("🗺\n总览\n({err_count})")
                    } else {
                        "🗺\n总览".to_string()
                    };
                    if ui
                        .selectable_label(self.active_view == ActiveView::Overview, ov_label)
                        .on_hover_text("课程总览与体检 (Ctrl+3)")
                        .clicked()
                    {
                        self.active_view = ActiveView::Overview;
                    }
                    ui.add_space(8.0);
                    if ui
                        .selectable_label(self.active_view == ActiveView::Resources, "📚\n资源")
                        .on_hover_text("语言资源库 (Ctrl+4)")
                        .clicked()
                    {
                        self.active_view = ActiveView::Resources;
                    }
                    ui.add_space(8.0);
                    if ui
                        .selectable_label(self.active_view == ActiveView::Teacher, "🎓\n教师")
                        .on_hover_text("教师试做模式 (Ctrl+5)")
                        .clicked()
                    {
                        self.active_view = ActiveView::Teacher;
                    }
                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(6.0);
                    let copilot_label = if self.copilot_state.unread_count > 0 && !self.copilot_state.open {
                        format!("🤖\n助手\n({})", self.copilot_state.unread_count)
                    } else {
                        "🤖\n助手".to_string()
                    };
                    if ui
                        .selectable_label(self.copilot_state.open, copilot_label)
                        .on_hover_text("右侧 Copilot 建议面板 (Ctrl+J)")
                        .clicked()
                    {
                        self.copilot_state.open = !self.copilot_state.open;
                        if self.copilot_state.open {
                            self.copilot_state.refresh(&self.store);
                        }
                    }
                });
            });

        // Course tree sidebar (only in Editor view when loaded)
        if self.active_view == ActiveView::Editor
            && self.settings.sidebar_visible
            && self.store.is_loaded()
        {
            egui::SidePanel::left("course_tree_panel")
                .default_width(290.0)
                .min_width(200.0)
                .show(ctx, |ui| {
                    show_course_tree(ui, &mut self.store, &mut self.selected, &mut self.tree_state);
                });
        }

        // Main content area
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.active_view == ActiveView::Workshop {
                let ai_cfg = self.settings.to_ai_config();
                if let Some(target) = show_workshop_view(
                    ctx,
                    ui,
                    &mut self.store,
                    &mut self.workshop_state,
                    &self.ai_client,
                    &ai_cfg,
                    &self.rt,
                ) {
                    self.selected = target;
                    self.active_view = ActiveView::Editor;
                }
                return;
            }

            if !self.store.is_loaded() {
                ui.vertical_centered(|ui| {
                    ui.add_space(100.0);
                    ui.heading("欢迎使用 Turna Course Editor (Rust)");
                    ui.add_space(10.0);
                    ui.label("请选择一个本地课程目录（包含 index.json），例如 assets/courses/nouveau-turkish");
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        ui.add_space(ui.available_width() * 0.35);
                        if ui.button("📂 打开课程目录...").clicked() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                self.request_open_course_dir(dir);
                            }
                        }
                        if ui.button("✨ 新建课程目录...").clicked() {
                            self.request_new_course_dialog();
                        }
                    });
                    if !self.settings.recent_dirs.is_empty() {
                        ui.add_space(20.0);
                        ui.label(RichText::new("最近打开的仓库").strong().color(BRAND_TEAL));
                        let recent = self.settings.recent_dirs.clone();
                        for d in recent.into_iter().take(5) {
                            if ui.link(&d).clicked() {
                                self.request_open_course_dir(PathBuf::from(&d));
                            }
                        }
                    }
                });
                return;
            }

            match self.active_view {
                ActiveView::Editor => {
                    show_editor_panel(ui, &mut self.store, &mut self.selected, &mut self.editor_state);
                }
                ActiveView::Workshop => {}
                ActiveView::Overview => {
                    if let Some(target) =
                        show_overview_view(ui, &self.store, &mut self.overview_state)
                    {
                        self.selected = target;
                        self.active_view = ActiveView::Editor;
                    }
                }
                ActiveView::Resources => {
                    show_resources_view(ui, &mut self.store, &mut self.resources_state, &self.rt);
                }
                ActiveView::Teacher => {
                    show_teacher_view(
                        ui,
                        &self.store,
                        &mut self.selected,
                        &mut self.teacher_state,
                    );
                }
            }
        });

        // Modals: Delivery, Audio TTS, Web Preview, Course Plan, Settings, Command Palette, New Course, Unsaved
        show_delivery_dialog(ctx, &mut self.delivery_dialog, &self.store);
        show_audio_dialog(ctx, &mut self.audio_dialog, &self.store, &self.rt);
        show_preview_dialog(ctx, &mut self.preview_dialog, &self.store);

        let ai_cfg = self.settings.to_ai_config();
        if let Some(target) = show_course_plan_window(
            ctx,
            &mut self.course_plan_state,
            &mut self.store,
            &self.ai_client,
            &ai_cfg,
            &self.rt,
        ) {
            self.selected = target;
            self.active_view = ActiveView::Editor;
        }

        if show_settings_dialog(
            ctx,
            &mut self.settings_dialog,
            &mut self.settings,
            &mut self.op_log,
        ) {
            self.store.max_undo = self.settings.max_undo;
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
            SuggestionAction::RunSoftAutopilot => {
                let s = run_soft_autopilot(&mut self.store);
                self.status_message = s.human_summary();
                self.status_is_error = false;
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
                    self.active_view = ActiveView::Editor;
                    self.status_message = "已套用预设骨架（可 Ctrl+Z 撤销）".to_string();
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
                self.active_view = ActiveView::Editor;
            }
            SuggestionAction::OpenResourcesTab => {
                self.active_view = ActiveView::Resources;
            }
            SuggestionAction::OpenWorkshop => {
                self.active_view = ActiveView::Workshop;
            }
        }
    }

    fn handle_routed_intent(&mut self, intent: RoutedIntent) {
        match intent {
            RoutedIntent::RunSoftAutopilot => {
                self.apply_suggestion_action(SuggestionAction::RunSoftAutopilot);
            }
            RoutedIntent::RunHealthAudit => {
                if self.store.is_loaded() {
                    self.active_view = ActiveView::Overview;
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
            RoutedIntent::OpenWorkshop => self.active_view = ActiveView::Workshop,
            RoutedIntent::OpenCoursePlan => self.course_plan_state.open = true,
            RoutedIntent::OpenDelivery => {
                if self.store.is_loaded() {
                    self.delivery_dialog.run_check(&self.store);
                    self.delivery_dialog.open = true;
                }
            }
            RoutedIntent::OpenResources => self.active_view = ActiveView::Resources,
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
                self.active_view = ActiveView::Editor;
                self.copilot_state.last_feedback = Some(format!("已定位至课时：{name}"));
            }
            RoutedIntent::Unknown(raw) => {
                self.copilot_state.last_feedback =
                    Some(format!("未匹配快捷指令「{raw}」，可试「体检 / 规范化 / 工坊 / 课时名」"));
            }
        }
    }
}
