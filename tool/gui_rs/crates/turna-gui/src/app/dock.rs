//! Dockable workspace area, welcome canvas, TabViewer implementation, and deferred pane actions.

use super::*;

impl TurnaEditorApp {
    pub(super) fn render_central_workspace(
        &mut self,
        ctx: &Context,
        err_count: usize,
        warn_count: usize,
        vp_w: f32,
        vp_h: f32,
        show_welcome: bool,
    ) {
        let p = palette(ctx);
        // Main dockable multi-window workspace (or Welcome screen when no course is loaded and Workshop isn't open)
        let mut deferred_actions: Vec<DeferredAppAction> = Vec::new();

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg_canvas))
            .show(ctx, |ui| {
                if show_welcome {
                    ScrollArea::vertical().show(ui, |ui| {
                        let pad = if vp_w < 600.0 { 14.0 } else { 24.0 };
                        let max_w = (ui.available_width() - pad * 2.0).clamp(240.0, 860.0);
                        ui.vertical_centered(|ui| {
                            ui.add_space(if vp_h < 560.0 { 16.0 } else { 36.0 });
                            soft_badge(ui, "TURNA COURSE STUDIO · NATIVE RUST", p.accent);
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new("欢迎使用 Turna 课程创作工作台")
                                    .size(if vp_w < 600.0 { 20.0 } else { 24.0 })
                                    .strong()
                                    .color(p.text),
                            );
                            ui.add_space(5.0);
                            ui.allocate_ui(egui::vec2(max_w, 0.0), |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new(
                                            "零 Python 依赖 · 可停靠多窗口工作区 · 17 种互动题型 · AI 工坊与定稿交付",
                                        )
                                        .size(13.0)
                                        .color(p.text_secondary),
                                    );
                                });
                            });
                            ui.add_space(22.0);

                            // Fluid 3 -> 2 -> 1 Responsive Hero Action Cards (soft local background tint)
                            ui.allocate_ui(egui::vec2(max_w, 0.0), |ui| {
                                responsive_grid_cards(ui, 210.0, 3, 3, |ui, idx| {
                                    let (accent, icon, title, desc) = match idx {
                                        0 => (
                                            p.domain_editor,
                                            Icon::FolderOpen,
                                            "打开本地课程",
                                            "选择含 index.json 的课程目录",
                                        ),
                                        1 => (
                                            p.domain_overview,
                                            Icon::Plus,
                                            "新建课程脚手架",
                                            "一键初始化标准目录与示例课",
                                        ),
                                        _ => (
                                            p.domain_workshop,
                                            Icon::Sparkles,
                                            "AI 课程工坊",
                                            "导入教材抽取知识点并生成草稿",
                                        ),
                                    };
                                    egui::Frame::new()
                                        .fill(p.soft_surface(accent))
                                        .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                                        .corner_radius(egui::CornerRadius::same(10))
                                        .inner_margin(egui::Margin::same(15))
                                        .show(ui, |ui| {
                                            ui.set_width((ui.available_width()).max(140.0));
                                            let (med, _) = ui.allocate_exact_size(
                                                egui::Vec2::splat(34.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().rect_filled(
                                                med,
                                                egui::CornerRadius::same(8),
                                                p.soft_chip_bg(accent),
                                            );
                                            let ir = egui::Rect::from_center_size(
                                                med.center(),
                                                egui::Vec2::splat(18.0),
                                            );
                                            icon.widget(18.0, readable_tint_fg(accent, p.is_dark()))
                                                .paint_at(ui, ir);
                                            ui.add_space(8.0);
                                            ui.label(RichText::new(title).size(15.0).strong().color(p.text));
                                            ui.add_space(2.0);
                                            ui.label(
                                                RichText::new(desc)
                                                    .size(12.0)
                                                    .color(p.text_secondary),
                                            );
                                            ui.add_space(12.0);
                                            match idx {
                                                0 => {
                                                    if primary_button(
                                                        ui,
                                                        Some(Icon::FolderOpen),
                                                        "打开目录...",
                                                    )
                                                    .clicked()
                                                    {
                                                        if let Some(dir) =
                                                            rfd::FileDialog::new().pick_folder()
                                                        {
                                                            self.request_open_course_dir(dir);
                                                        }
                                                    }
                                                }
                                                1 => {
                                                    if accent_subtle_button(
                                                        ui,
                                                        Some(Icon::Plus),
                                                        "新建课程...",
                                                        accent,
                                                    )
                                                    .clicked()
                                                    {
                                                        self.request_new_course_dialog();
                                                    }
                                                }
                                                _ => {
                                                    if accent_subtle_button(
                                                        ui,
                                                        Some(Icon::Sparkles),
                                                        "进入工坊",
                                                        accent,
                                                    )
                                                    .clicked()
                                                    {
                                                        self.workspace.focus_or_open(Pane::Workshop);
                                                    }
                                                }
                                            }
                                        });
                                });
                            });

                            if !self.settings.recent_dirs.is_empty() {
                                ui.add_space(18.0);
                                let recent = self.settings.recent_dirs.clone();
                                let rec_count = format!("{} 个", recent.len().min(6));
                                ui.allocate_ui(egui::vec2(max_w, 0.0), |ui| {
                                    titled_card(
                                        ui,
                                        p.domain_tree,
                                        "最近打开的课程仓库",
                                        Some(rec_count.as_str()),
                                        |_| {},
                                        |ui| {
                                            for d in recent.into_iter().take(6) {
                                                let name = Path::new(&d)
                                                    .file_name()
                                                    .and_then(|s| s.to_str())
                                                    .unwrap_or(&d)
                                                    .to_string();
                                                let rel = self
                                                    .settings
                                                    .recent_dir_relative_time(&d);
                                                responsive_action_row(
                                                    ui,
                                                    500.0,
                                                    |ui| {
                                                        ui.add(
                                                            Icon::Folder.widget(14.5, p.domain_tree),
                                                        );
                                                        if ui
                                                            .selectable_label(
                                                                false,
                                                                RichText::new(&name).strong(),
                                                            )
                                                            .clicked()
                                                        {
                                                            self.request_open_course_dir(
                                                                PathBuf::from(&d),
                                                            );
                                                        }
                                                        if let Some(ref r) = rel {
                                                            soft_badge(ui, r, p.accent_text);
                                                        }
                                                    },
                                                    |ui| {
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&d)
                                                                    .size(11.5)
                                                                    .color(p.text_muted),
                                                            )
                                                            .truncate(),
                                                        )
                                                        .on_hover_text(&d);
                                                    },
                                                );
                                            }
                                        },
                                    );
                                });
                            }

                            ui.add_space(16.0);
                            ui.allocate_ui(egui::vec2(max_w, 0.0), |ui| {
                                inset_panel(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        soft_badge(ui, "Ctrl+K", p.accent_text);
                                        ui.label(RichText::new("命令面板").small().color(p.text_secondary));
                                        ui.add_space(8.0);
                                        soft_badge(ui, "Ctrl+S", p.accent_text);
                                        ui.label(RichText::new("原子校验保存").small().color(p.text_secondary));
                                        ui.add_space(8.0);
                                        soft_badge(ui, "Ctrl+J", p.domain_copilot);
                                        ui.label(RichText::new("智能助手").small().color(p.text_secondary));
                                        ui.add_space(8.0);
                                        soft_badge(ui, "Ctrl+B", p.domain_tree);
                                        ui.label(RichText::new("课程大纲").small().color(p.text_secondary));
                                    });
                                });
                            });
                            ui.add_space(20.0);
                        });
                    });
                    return;
                }

                self.workspace.clamp_floating_windows(ui.max_rect());
                let (dock_style, tab_overrides) = self.dock_styles.get_style_and_tab_overrides(ctx);
                let mut viewer = TurnaDockViewer {
                    ctx,
                    rt: &self.rt,
                    ai_client: &self.ai_client,
                    ai_cfg: &self.cached_ai_cfg,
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
                    validation_humanized: &mut self.cached_humanized_problems,
                    tab_overrides,
                    err_count,
                    warn_count,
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

    }

    pub(super) fn handle_deferred_action(&mut self, action: DeferredAppAction) {
        match action {
            DeferredAppAction::JumpToEditor(node) => {
                self.selected = node;
                self.workspace.focus_or_open(Pane::Editor);
            }
            DeferredAppAction::OpenNewLessonWizard {
                section_id,
                unit_id,
            } => {
                self.dialogs.new_lesson_dialog.open_for(section_id, unit_id, true);
            }
            DeferredAppAction::RequestAiEdit(node) => {
                self.selected = node.clone();
                self.dialogs.ai_tools.open_node_edit(node, "");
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
                    self.dialogs.ai_tools.start_fix_problems(
                        &self.store,
                        sid,
                        probs,
                        &self.ai_client,
                        &self.cached_ai_cfg,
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
                self.dialogs.ai_tools.start_item_rewrite(
                    &self.store,
                    section_id,
                    unit_id,
                    lesson_id,
                    item_index,
                    instruction,
                    &self.ai_client,
                    &self.cached_ai_cfg,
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
                self.dialogs.preview_dialog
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
    validation_humanized: &'a mut (u64, Vec<String>),
    tab_overrides: &'a [egui_dock::TabStyle; 8],
    err_count: usize,
    warn_count: usize,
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
        _global_style: &egui_dock::TabStyle,
    ) -> Option<egui_dock::TabStyle> {
        Some(self.tab_overrides[*tab as usize].clone())
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        match tab {
            Pane::Validation if self.err_count > 0 => {
                format!("校验问题 ({})", self.err_count).into()
            }
            Pane::Overview if self.err_count > 0 => {
                format!("课程总览 ({})", self.err_count).into()
            }
            Pane::Workshop if self.workshop_state.has_unfinished_draft() => {
                "AI 工坊 · 草稿".into()
            }
            Pane::Copilot if self.copilot_state.unread_count > 0 => {
                format!("助手 ({})", self.copilot_state.unread_count).into()
            }
            _ => tab.title().into(),
        }
    }

    fn add_popup(&mut self, ui: &mut egui::Ui, surface: SurfaceIndex, node: NodeIndex) {
        let p = palette(ui.ctx());
        ui.set_min_width(170.0);
        for pane in Pane::ALL {
            ui.horizontal(|ui| {
                ui.add(pane.icon().widget(14.0, pane.accent(&p)));
                if ui.button(pane.title()).clicked() {
                    self.deferred.push(DeferredAppAction::AddPaneToLeaf {
                        surface,
                        node,
                        pane,
                    });
                    ui.close_menu();
                }
            });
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
                let p = palette(ui.ctx());
                let warn_count = self.warn_count;
                let prob_rev = self.store.problems_revision();
                if self.validation_humanized.0 != prob_rev {
                    self.validation_humanized.1.clear();
                    self.validation_humanized
                        .1
                        .reserve(self.store.last_problems.len());
                    for prob in &self.store.last_problems {
                        self.validation_humanized.1.push(humanize_problem(prob));
                    }
                    self.validation_humanized.0 = prob_rev;
                }
                pane_header(
                    ui,
                    p.domain_validation,
                    Icon::AlertTriangle,
                    "校验与 Lint 问题",
                    Some("点击任意问题条目即可定位到课程树与编辑器"),
                    |ui| {
                        if !self.store.last_problems.is_empty() {
                            let fix_label = if self.validation_selected.is_empty() {
                                "AI 修正当前章节".to_string()
                            } else {
                                format!("AI 批量修正 ({})", self.validation_selected.len())
                            };
                            if accent_subtle_button(
                                ui,
                                Some(Icon::Sparkles),
                                &fix_label,
                                p.domain_workshop,
                            )
                            .clicked()
                            {
                                self.deferred
                                    .push(DeferredAppAction::RequestAiFixCurrentSection);
                            }
                            if !self.validation_selected.is_empty()
                                && ghost_button(ui, Some(Icon::X), "清空勾选").clicked()
                            {
                                self.validation_selected.clear();
                            }
                        }
                        stat_pill(ui, p.warn, "警告", &warn_count.to_string());
                        stat_pill(ui, p.danger, "错误", &self.err_count.to_string());
                    },
                );
                ui.add_space(8.0);
                if self.store.last_problems.is_empty() {
                    empty_state(
                        ui,
                        Icon::CheckCircle,
                        "Schema 校验与 Lint 全部通过",
                        "当前课程未发现任何结构错误或教学质量警告",
                    );
                } else {
                    let total = self.store.last_problems.len();
                    let row_h = 30.0;
                    ScrollArea::vertical()
                        .id_salt("validation_pane_scroll")
                        .auto_shrink([false, false])
                        .show_rows(ui, row_h, total, |ui, row_range| {
                            let start = row_range.start.min(total);
                            let end = row_range.end.min(total);
                            for idx in start..end {
                                let prob = &self.store.last_problems[idx];
                                let (badge, color) = match prob.level {
                                    ProblemLevel::Error => ("ERROR", p.danger),
                                    ProblemLevel::Warning => ("WARN", p.warn),
                                };
                                let friendly = self
                                    .validation_humanized
                                    .1
                                    .get(idx)
                                    .map(String::as_str)
                                    .unwrap_or(prob.message.as_str());
                                ui.push_id(idx, |ui| {
                                    let row_w = ui.available_width();
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(row_w, row_h),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            let rect = ui.max_rect();
                                            let row_bg = if self.validation_selected.contains(&idx)
                                            {
                                                p.bg_selected
                                            } else if idx % 2 == 1 {
                                                p.bg_surface
                                            } else {
                                                p.bg
                                            };
                                            ui.painter().rect_filled(
                                                rect,
                                                egui::CornerRadius::same(6),
                                                row_bg,
                                            );
                                            let stripe = egui::Rect::from_min_max(
                                                rect.left_top(),
                                                egui::pos2(rect.left() + 3.0, rect.bottom()),
                                            );
                                            ui.painter().rect_filled(
                                                stripe,
                                                egui::CornerRadius::same(2),
                                                color,
                                            );
                                            ui.add_space(6.0);
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            let mut checked =
                                                self.validation_selected.contains(&idx);
                                            if ui.checkbox(&mut checked, "").changed() {
                                                if checked {
                                                    self.validation_selected.insert(idx);
                                                } else {
                                                    self.validation_selected.remove(&idx);
                                                }
                                            }
                                            pill_badge(ui, badge, color, egui::Color32::WHITE);
                                            if !prob.path.is_empty() {
                                                let path_w =
                                                    (row_w * 0.26).clamp(72.0, 210.0);
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(path_w, row_h - 4.0),
                                                    egui::Layout::left_to_right(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&prob.path)
                                                                    .small()
                                                                    .monospace()
                                                                    .color(p.accent_text),
                                                            )
                                                            .truncate(),
                                                        );
                                                    },
                                                );
                                            }
                                            let lbl_resp = ui.add(
                                                egui::Label::new(
                                                    RichText::new(friendly)
                                                        .strong()
                                                        .color(p.text),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            );
                                            if lbl_resp.hovered() {
                                                lbl_resp.clone().on_hover_text(format!(
                                                    "{}\n路径：{}\n原始信息：{}\n点击定位到课程树与编辑器",
                                                    friendly, prob.path, prob.message
                                                ));
                                            }
                                            if lbl_resp.clicked() {
                                                let lookup =
                                                    format!("{} {}", prob.path, prob.message);
                                                if let Some((sid, uid, lid)) =
                                                    self.store.locate_node_by_path(&lookup)
                                                {
                                                    let target = match (uid, lid) {
                                                        (Some(u), Some(l)) => {
                                                            SelectedNode::Lesson {
                                                                section_id: sid,
                                                                unit_id: u,
                                                                lesson_id: l,
                                                            }
                                                        }
                                                        (Some(u), None) => SelectedNode::Unit {
                                                            section_id: sid,
                                                            unit_id: u,
                                                        },
                                                        _ => SelectedNode::Section(sid),
                                                    };
                                                    self.deferred.push(
                                                        DeferredAppAction::JumpToEditor(target),
                                                    );
                                                }
                                            }
                                        },
                                    );
                                });
                            }
                        });
                }
            }
        }
    }
}

