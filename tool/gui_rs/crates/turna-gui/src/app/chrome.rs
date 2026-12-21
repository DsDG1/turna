//! Window chrome: shortcuts, title sync, top toolbar, status bar, domain rail, and UI gallery.

use super::*;

impl TurnaEditorApp {
    pub(super) fn update_window_title(&mut self, ctx: &Context) {
        let key = (
            self.gallery_mode,
            self.store.is_loaded(),
            self.course_load_seq,
            self.store.revision(),
            self.store.is_dirty(),
            self.saved_seq,
        );
        if self.last_title_key == Some(key) && !self.last_window_title.is_empty() {
            return;
        }
        self.last_title_key = Some(key);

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

    pub(super) fn render_ui_kit_gallery(&mut self, ctx: &Context) {
        let p = palette(ctx);
        egui::TopBottomPanel::top("gallery_top_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.bg_chrome)
                    .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                    .inner_margin(egui::Margin::symmetric(14, 8)),
            )
            .show(ctx, |ui| {
                responsive_action_row(
                    ui,
                    680.0,
                    |ui| {
                        soft_badge(ui, "TURNA UI KIT", p.accent);
                        for (idx, lbl) in [
                            (0_u8, "按钮与徽章"),
                            (1_u8, "卡片与域头"),
                            (2_u8, "步进、进度与排版"),
                            (3_u8, "主题色阶与图标"),
                        ] {
                            if ui.selectable_label(self.gallery_tab == idx, lbl).clicked() {
                                self.gallery_tab = idx;
                            }
                        }
                    },
                    |ui| {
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
                        if ghost_button(ui, None, "返回工作台").clicked() {
                            self.gallery_mode = false;
                        }
                    },
                );
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.bg_canvas)
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical().show(ui, |ui| match self.gallery_tab {
                    0 => {
                        titled_card(
                            ui,
                            p.domain_editor,
                            "Buttons & Badges",
                            Some("Design Tokens"),
                            |ui| {
                                stat_pill(ui, p.domain_editor, "变体", "6");
                            },
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let _ = primary_button(ui, Some(Icon::Save), "Primary 保存");
                                    let _ = secondary_button(
                                        ui,
                                        Some(Icon::Sparkles),
                                        "Secondary 润色",
                                    );
                                    let _ = accent_subtle_button(
                                        ui,
                                        Some(Icon::Bot),
                                        "Subtle Accent",
                                        p.domain_workshop,
                                    );
                                    let _ = danger_button(ui, Some(Icon::Trash), "Danger 删除");
                                    let _ =
                                        ghost_button(ui, Some(Icon::FolderOpen), "Ghost 打开");
                                    let _ = icon_only_button(ui, Icon::RefreshCw, 18.0, false);
                                });
                                ui.add_space(10.0);
                                ui.horizontal_wrapped(|ui| {
                                    pill_badge(ui, "P0 阻断", DANGER_RED, egui::Color32::WHITE);
                                    pill_badge(ui, "P1 空课", WARN_AMBER, egui::Color32::WHITE);
                                    soft_badge(
                                        ui,
                                        "CEFR A1",
                                        cefr_color("A1", self.settings.theme_mode().is_dark()),
                                    );
                                    stat_pill(ui, p.domain_overview, "覆盖率", "94%");
                                    stat_pill(ui, p.domain_teacher, "正确率", "88%");
                                });
                            },
                        );
                    }
                    1 => {
                        pane_header(
                            ui,
                            p.domain_workshop,
                            Icon::Sparkles,
                            "Pane Header · AI 课程工坊",
                            Some("高区分度工作域页眉条示例"),
                            |ui| {
                                stat_pill(ui, p.domain_workshop, "阶段", "3/4");
                            },
                        );
                        ui.add_space(10.0);
                        accent_card(ui, p.domain_tree, |ui| {
                            section_eyebrow(ui, "Accent Card · 左侧 3.5px 域色条", p.domain_tree);
                            ui.label("用于课程章节卡片、互动题卡、校验问题条目与建议卡片。");
                        });
                        ui.add_space(10.0);
                        elevated_card(ui, |ui| {
                            ui.heading("Elevated Card");
                            ui.weak("用于 Welcome Hero 与 Teacher 试做舞台卡片。");
                            ui.add_space(6.0);
                            inset_panel(ui, |ui| {
                                ui.label("Inset Panel 内部嵌套容器示例");
                            });
                        });
                    }
                    2 => {
                        surface_card(ui, |ui| {
                            section_eyebrow(ui, "Stepper & Progress", p.domain_workshop);
                            ui.add_space(6.0);
                            let _ = step_indicator(
                                ui,
                                1,
                                &[
                                    ("素材切章", "PDF/DOCX"),
                                    ("知识池", "词汇/语法"),
                                    ("AI 草稿", "流水线"),
                                    ("导入审阅", "合并校验"),
                                ],
                                p.domain_workshop,
                            );
                            ui.add_space(10.0);
                            progress_bar_styled(ui, 0.72, p.domain_overview, "72.0% 覆盖", 240.0);
                            ui.add_space(10.0);
                            let _ = breadcrumb_bar(
                                ui,
                                &[
                                    ("Section 1", Some(p.domain_tree)),
                                    ("Unit 2", Some(p.domain_editor)),
                                    ("Lesson 3", Some(p.domain_teacher)),
                                ],
                            );
                            ui.add_space(10.0);
                            ui.horizontal_wrapped(|ui| {
                                kpi_tile(ui, "Sections", "12", p.domain_tree, Some("6 CEFR"));
                                kpi_tile(ui, "Lessons", "96", p.domain_workshop, Some("完整覆盖"));
                            });
                            ui.add_space(10.0);
                            ui.horizontal_wrapped(|ui| {
                                for k in ["section", "unit", "lesson", "subLessons", "stages", "items"] {
                                    soft_badge(ui, crate::i18n::layer_label(k), p.accent_text);
                                }
                                for lv in ["A1", "A2", "B1", "B2", "C1"] {
                                    pill_badge(
                                        ui,
                                        crate::i18n::level_label(lv),
                                        cefr_color(lv, self.settings.theme_mode().is_dark()),
                                        egui::Color32::WHITE,
                                    );
                                }
                            });
                        });
                    }
                    _ => {
                        surface_card(ui, |ui| {
                            section_eyebrow(ui, "8 Domain Semantic Accents", p.accent_text);
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                for pane in Pane::ALL {
                                    let col = pane.accent(&p);
                                    stat_pill(ui, col, pane.title(), "●");
                                }
                            });
                            ui.add_space(12.0);
                            section_eyebrow(ui, "Lucide Vector Icon Kit", p.domain_copilot);
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                for ic in [
                                    Icon::FolderOpen,
                                    Icon::Plus,
                                    Icon::Save,
                                    Icon::Sparkles,
                                    Icon::BookOpen,
                                    Icon::GraduationCap,
                                    Icon::Check,
                                    Icon::Layers,
                                    Icon::Bot,
                                    Icon::AlertTriangle,
                                ] {
                                    ui.add(ic.widget(20.0, p.accent_text));
                                }
                            });
                        });
                    }
                });
            });
    }


    pub(super) fn handle_shortcuts(&mut self, ctx: &Context) {
        let wants_kb = ctx.wants_keyboard_input();
        let mut trigger_toggle_copilot = false;
        let mut trigger_save = false;
        let mut trigger_undo = false;
        let mut trigger_redo = false;
        let mut trigger_emergency_demote = false;
        let mut trigger_clone_lesson = false;

        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::J) {
                trigger_toggle_copilot = true;
            }
            if i.consume_key(Modifiers::COMMAND, Key::K) {
                self.dialogs.palette_state.trigger_open();
            }
            if i.consume_key(Modifiers::COMMAND, Key::Comma) {
                self.dialogs.settings_dialog.open = !self.dialogs.settings_dialog.open;
            }
            if i.consume_key(Modifiers::COMMAND, Key::S) && self.store.is_loaded() {
                trigger_save = true;
            }
            if !wants_kb {
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) {
                    trigger_redo = true;
                } else if i.consume_key(Modifiers::COMMAND, Key::Z) {
                    trigger_undo = true;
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
                trigger_emergency_demote = true;
            } else if i.consume_key(Modifiers::COMMAND, Key::D) && !wants_kb {
                trigger_clone_lesson = true;
            }
        });

        // Execute all state-mutating / I/O shortcut actions OUTSIDE `ctx.input_mut` so egui's
        // internal input write-lock is never held across validation, disk I/O, or store mutations.
        if trigger_toggle_copilot {
            self.workspace.toggle_pane(Pane::Copilot);
            self.copilot_state.open = self.workspace.is_open(Pane::Copilot);
            if self.copilot_state.open {
                self.copilot_state.refresh(&self.store);
            }
        }
        if trigger_save {
            self.do_save_async();
        }
        if trigger_redo {
            if self.store.redo() {
                self.set_status("已重做", false);
            }
        } else if trigger_undo && self.store.undo() {
            self.set_status("已撤销", false);
        }
        if trigger_emergency_demote {
            let msg = self.copilot_state.policy.emergency_demote();
            self.settings.experience_mode = "copilot".to_string();
            self.settings.experience_flags.dangerous_skill_lock = true;
            self.settings.save();
            self.copilot_state.last_feedback = Some(msg.clone());
            self.copilot_state.refresh(&self.store);
            self.set_status(msg, false);
        } else if trigger_clone_lesson {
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
    }

    pub(super) fn render_top_bar(
        &mut self,
        ctx: &Context,
        vp_w: f32,
        top_compact: bool,
        top_very_narrow: bool,
    ) {
        let p = palette(ctx);
        // Top IDE Toolbar — calm chrome surface with stepless width adaptation
        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.bg_chrome)
                    .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                    .inner_margin(egui::Margin::symmetric(if top_very_narrow { 8 } else { 12 }, 6)),
            )
            .show(ctx, |ui| {
                // Pass `&mut Self` as parameter instead of capturing `self` in sibling closures.
                let render_left_controls = |app: &mut Self, ui: &mut egui::Ui| {
                    // Calm brand mark (small accent dot + crisp title, no heavy color pill)
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (dr, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(dr.center(), 3.5, p.accent);
                        ui.label(
                            RichText::new(if top_very_narrow { "Turna" } else { "Turna Studio" })
                                .size(13.0)
                                .strong()
                                .color(p.text),
                        );
                    });

                    if app.store.is_loaded() {
                        let course_slug = app
                            .store
                            .course_dir
                            .as_ref()
                            .and_then(|d| d.file_name())
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("课程");
                        if !app
                            .cached_course_lang_upper
                            .eq_ignore_ascii_case(&app.store.bundle.index.language)
                        {
                            app.cached_course_lang_upper =
                                app.store.bundle.index.language.to_uppercase();
                        }
                        if !top_very_narrow {
                            stat_pill(
                                ui,
                                p.domain_editor,
                                course_slug,
                                &app.cached_course_lang_upper,
                            );
                        }
                        if app.store.is_dirty() {
                            soft_badge(ui, "未保存", p.warn);
                        }
                    }

                    // Group 1: File & History
                    toolbar_group(ui, |ui| {
                        if ghost_button(ui, Some(Icon::FolderOpen), "打开")
                            .on_hover_text("打开本地课程目录")
                            .clicked()
                        {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                app.request_open_course_dir(dir);
                            }
                        }

                        if ghost_button(ui, Some(Icon::Plus), "新建")
                            .on_hover_text("初始化新课程目录")
                            .clicked()
                        {
                            app.request_new_course_dialog();
                        }

                        if app.store.is_loaded()
                            && !top_very_narrow
                            && ghost_button(ui, Some(Icon::Download), "导入")
                                .on_hover_text("导入 Anki 牌组 (.apkg) 转为课程章节")
                                .clicked()
                        {
                            app.do_import_anki_apkg();
                        }

                        if !app.settings.recent_dirs.is_empty() {
                            ui.menu_button("最近 ▾", |ui| {
                                let recent_clone = app.settings.recent_dirs.clone();
                                for dir_str in recent_clone {
                                    let rel = app
                                        .settings
                                        .recent_dir_relative_time(&dir_str)
                                        .map(|r| format!(" ({r})"))
                                        .unwrap_or_default();
                                    if ui.button(format!("{dir_str}{rel}")).clicked() {
                                        app.request_open_course_dir(PathBuf::from(&dir_str));
                                        ui.close_menu();
                                    }
                                }
                            });
                        }

                        if ui
                            .add_enabled(
                                app.store.can_undo(),
                                egui::Button::new(RichText::new("↩").color(p.text_secondary))
                                    .fill(egui::Color32::TRANSPARENT)
                                    .stroke(egui::Stroke::NONE),
                            )
                            .on_hover_text("撤销 (Ctrl+Z)")
                            .clicked()
                        {
                            app.store.undo();
                        }
                        if ui
                            .add_enabled(
                                app.store.can_redo(),
                                egui::Button::new(RichText::new("↪").color(p.text_secondary))
                                    .fill(egui::Color32::TRANSPARENT)
                                    .stroke(egui::Stroke::NONE),
                            )
                            .on_hover_text("重做 (Ctrl+Shift+Z)")
                            .clicked()
                        {
                            app.store.redo();
                        }
                    });

                    // Group 2: Workspace Layout & Windows
                    toolbar_group(ui, |ui| {
                        ui.menu_button("窗口 ▾", |ui| {
                            ui.set_min_width(220.0);
                            for pane in Pane::ALL {
                                let is_open = app.workspace.is_open(pane);
                                let pane_acc = pane.accent(&p);
                                ui.horizontal(|ui| {
                                    ui.add(pane.icon().widget(14.0, pane_acc));
                                    let label = match pane.shortcut_hint() {
                                        Some(sc) => format!("{}  ({sc})", pane.title()),
                                        None => pane.title().to_string(),
                                    };
                                    let mut checked = is_open;
                                    if ui.checkbox(&mut checked, label).changed() {
                                        app.workspace.toggle_pane(pane);
                                        if pane == Pane::Copilot
                                            && app.workspace.is_open(Pane::Copilot)
                                        {
                                            app.copilot_state.refresh(&app.store);
                                        }
                                        app.workspace.save();
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .small_button("↗")
                                                .on_hover_text("以独立浮窗打开")
                                                .clicked()
                                            {
                                                app.workspace.open_floating(pane);
                                                if pane == Pane::Copilot {
                                                    app.copilot_state.refresh(&app.store);
                                                }
                                                app.workspace.save();
                                                ui.close_menu();
                                            }
                                        },
                                    );
                                });
                            }
                        });

                        let layout_btn_label = if top_very_narrow {
                            "布局 ▾"
                        } else {
                            app.workspace.active_preset.toolbar_label()
                        };
                        ui.menu_button(layout_btn_label, |ui| {
                            ui.set_min_width(240.0);
                            for preset in WorkspacePreset::ALL {
                                let selected = app.workspace.active_preset == preset;
                                if ui.selectable_label(selected, preset.label()).clicked() {
                                    app.workspace.apply_preset(preset);
                                    app.set_status(
                                        format!("已切换工作区布局：{}", preset.short_label()),
                                        false,
                                    );
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            if ui.button("重置当前布局").clicked() {
                                app.workspace.reset_layout();
                                app.set_status("已重置当前工作区布局", false);
                                ui.close_menu();
                            }
                        });
                    });

                    // Group 3: Authoring, AI & Publishing Tools
                    toolbar_group(ui, |ui| {
                        if app.store.is_loaded() {
                            let val_label = if app.validate_in_flight {
                                "校验中..."
                            } else {
                                "校验"
                            };
                            let val_clicked = ui
                                .add_enabled_ui(!app.validate_in_flight, |ui| {
                                    ghost_button(ui, Some(Icon::CheckCircle), val_label)
                                        .on_hover_text("后台运行原生 Schema 校验与 Lint")
                                })
                                .inner
                                .clicked();
                            if val_clicked {
                                app.do_validate_async();
                            }
                        }

                        if ghost_button(ui, Some(Icon::Map), "规划")
                            .on_hover_text("整门课程规划窗口")
                            .clicked()
                        {
                            app.dialogs.course_plan_state.open = true;
                        }

                        ui.menu_button("AI ▾", |ui| {
                            if ui
                                .add_enabled(
                                    app.store.is_loaded(),
                                    egui::Button::new("单节点 AI 局部编辑..."),
                                )
                                .clicked()
                            {
                                let target = app.selected.clone();
                                app.dialogs.ai_tools.open_node_edit(target, "");
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    app.store.is_loaded(),
                                    egui::Button::new("质量专项战役 (最差 N 章)"),
                                )
                                .clicked()
                            {
                                app.dialogs.ai_tools.open_quality_campaign(&app.store);
                                ui.close_menu();
                            }
                            if ui.button("AI 错误诊断分析器").clicked() {
                                let sample = app
                                    .store
                                    .last_problems
                                    .iter()
                                    .take(5)
                                    .map(|p| format!("[{}] {}", p.path, p.message))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                app.dialogs.ai_tools.open_error_analyzer(
                                    sample,
                                    "Turna 课程校验/加载诊断".to_string(),
                                );
                                ui.close_menu();
                            }
                        });

                        ui.menu_button("发布 ▾", |ui| {
                            if ui
                                .add_enabled(
                                    app.store.is_loaded(),
                                    egui::Button::new("定稿、确认与 App 交付"),
                                )
                                .clicked()
                            {
                                app.open_delivery_dialog();
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    app.store.is_loaded(),
                                    egui::Button::new("媒体与音频清单审校"),
                                )
                                .clicked()
                            {
                                app.dialogs.manifest_dialog.open_and_load(&app.store);
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    app.store.is_loaded(),
                                    egui::Button::new("生成听力音频 (MiniMax TTS)"),
                                )
                                .clicked()
                            {
                                app.dialogs.audio_dialog.scan(&app.store, &app.settings);
                                app.dialogs.audio_dialog.open = true;
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    app.store.is_loaded(),
                                    egui::Button::new("网页预览、审校留言与发布"),
                                )
                                .clicked()
                            {
                                app.dialogs.preview_dialog.refresh_feedback(&app.store);
                                app.dialogs.preview_dialog.open = true;
                                ui.close_menu();
                            }
                        });
                    });
                };

                let render_right_controls = |app: &mut Self, ui: &mut egui::Ui, rtl: bool| {
                    let next_theme = if app.settings.theme_mode().is_dark() {
                        ThemeMode::Light
                    } else {
                        ThemeMode::Dark
                    };
                    let cmd_label = if vp_w >= 1160.0 {
                        "命令面板  Ctrl+K"
                    } else {
                        "Ctrl+K"
                    };
                    let render_save = |ui: &mut egui::Ui, store: &CourseStore, saving: bool| -> bool {
                        if !store.is_loaded() {
                            return false;
                        }
                        let save_resp = ui
                            .add_enabled_ui(!saving, |ui| {
                                if saving {
                                    secondary_button(ui, Some(Icon::Save), "保存中...")
                                } else if store.is_dirty() {
                                    primary_button(ui, Some(Icon::Save), "保存 *")
                                } else {
                                    secondary_button(ui, Some(Icon::Save), "保存")
                                }
                            })
                            .inner;
                        save_resp
                            .on_hover_text("Ctrl+S：后台原子暂存 → 原生校验 → 失败不改动磁盘并保留当前编辑")
                            .clicked()
                    };
                    let render_cmd = |ui: &mut egui::Ui| -> bool {
                        let cmd_btn = egui::Button::image_and_text(
                            Icon::Search.widget(13.5, p.text_muted),
                            RichText::new(cmd_label)
                                .size(11.5)
                                .color(p.text_secondary),
                        )
                        .fill(p.bg_input)
                        .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                        .corner_radius(egui::CornerRadius::same(6));
                        ui.add(cmd_btn)
                            .on_hover_text("打开全局命令面板 (Ctrl+K)")
                            .clicked()
                    };

                    if rtl {
                        toolbar_group(ui, |ui| {
                            if icon_only_button(
                                ui,
                                Icon::Settings,
                                15.5,
                                app.dialogs.settings_dialog.open,
                            )
                            .on_hover_text("偏好与设置 (Ctrl+,)")
                            .clicked()
                            {
                                app.dialogs.settings_dialog.open = true;
                            }
                            if ghost_button(
                                ui,
                                Some(Icon::Eye),
                                if app.settings.theme_mode().is_dark() {
                                    "浅色"
                                } else {
                                    "深色"
                                },
                            )
                            .on_hover_text("快速切换深浅主题")
                            .clicked()
                            {
                                app.settings.set_theme_mode(next_theme);
                                apply_theme_with_density(
                                    ctx,
                                    next_theme,
                                    app.settings.is_compact(),
                                );
                                app.settings.save();
                            }
                        });
                        if render_cmd(ui) {
                            app.dialogs.palette_state.trigger_open();
                        }
                        if render_save(ui, &app.store, app.save_in_flight) {
                            app.do_save_async();
                        }
                    } else {
                        if render_save(ui, &app.store, app.save_in_flight) {
                            app.do_save_async();
                        }
                        if render_cmd(ui) {
                            app.dialogs.palette_state.trigger_open();
                        }
                        toolbar_group(ui, |ui| {
                            if ghost_button(
                                ui,
                                Some(Icon::Eye),
                                if app.settings.theme_mode().is_dark() {
                                    "浅色"
                                } else {
                                    "深色"
                                },
                            )
                            .on_hover_text("快速切换深浅主题")
                            .clicked()
                            {
                                app.settings.set_theme_mode(next_theme);
                                apply_theme_with_density(
                                    ctx,
                                    next_theme,
                                    app.settings.is_compact(),
                                );
                                app.settings.save();
                            }
                            if icon_only_button(
                                ui,
                                Icon::Settings,
                                15.5,
                                app.dialogs.settings_dialog.open,
                            )
                            .on_hover_text("偏好与设置 (Ctrl+,)")
                            .clicked()
                            {
                                app.dialogs.settings_dialog.open = true;
                            }
                        });
                    }
                };

                if top_compact {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                        render_left_controls(self, ui);
                        render_right_controls(self, ui, false);
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        render_left_controls(self, ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            render_right_controls(self, ui, true);
                        });
                    });
                }
            });

    }

    pub(super) fn render_status_bar(
        &mut self,
        ctx: &Context,
        err_count: usize,
        warn_count: usize,
        vp_w: f32,
        top_very_narrow: bool,
        open_mask: u16,
    ) {
        let p = palette(ctx);
        // Bottom status bar + optional PreviewHost strip on calm chrome surface
        let mut preview_outcome = PreviewHostOutcome::None;
        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.bg_chrome)
                    .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                    .inner_margin(egui::Margin::symmetric(if top_very_narrow { 8 } else { 12 }, 5)),
            )
            .show(ctx, |ui| {
            preview_outcome = show_preview_host_strip(ui, &mut self.copilot_state);

            let status_narrow = vp_w < 740.0;
            let status_medium = vp_w < 980.0;

            ui.horizontal(|ui| {
                if self.save_in_flight || self.validate_in_flight {
                    ui.add(egui::Spinner::new().size(11.0));
                } else {
                    let dot_color = if self.status_is_error {
                        p.danger
                    } else {
                        p.success
                    };
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 3.2, dot_color);
                }

                let color = if self.status_is_error {
                    p.danger
                } else {
                    p.text_secondary
                };
                let max_msg_w = (vp_w * if status_narrow { 0.42 } else { 0.36 }).clamp(110.0, 420.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(max_msg_w, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&self.status_message).size(12.0).color(color))
                                .truncate(),
                        )
                        .on_hover_text(&self.status_message);
                    },
                );

                if !status_narrow && self.store.is_loaded() && !matches!(self.selected, SelectedNode::None) {
                    if self.cached_sel_badge.0 != self.selected {
                        let sel_label = match &self.selected {
                            SelectedNode::Section(s) => s.clone(),
                            SelectedNode::Unit { section_id, unit_id } => {
                                format!("{section_id} › {unit_id}")
                            }
                            SelectedNode::Lesson {
                                section_id,
                                unit_id,
                                lesson_id,
                            } => format!("{section_id} › {unit_id} › {lesson_id}"),
                            SelectedNode::None => String::new(),
                        };
                        self.cached_sel_badge = (self.selected.clone(), sel_label);
                    }
                    if !self.cached_sel_badge.1.is_empty() {
                        soft_badge(ui, &self.cached_sel_badge.1, p.domain_editor);
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if !status_narrow {
                        if let Some(ref hhmm) = self.last_saved_hhmm {
                            ui.label(RichText::new(format!("已保存 {hhmm}")).small().color(p.text_muted));
                        }
                    }
                    if !status_medium {
                        let cli_state = if self.use_cli_validator && self.cli_validator.is_some() {
                            "course_cli"
                        } else {
                            "原生校验"
                        };
                        ui.label(RichText::new(cli_state).small().color(p.text_muted));
                        soft_badge(
                            ui,
                            self.workspace.active_preset.short_label(),
                            p.accent_text,
                        );
                    }
                    show_job_tray_button(ui, &mut self.copilot_state);
                    let val_accent = if err_count > 0 {
                        p.danger
                    } else if warn_count > 0 {
                        p.warn
                    } else {
                        p.success
                    };
                    let val_text = if err_count > 0 {
                        if status_narrow {
                            format!("{err_count} 错")
                        } else {
                            format!("{err_count} 错误 · {warn_count} 警告")
                        }
                    } else if warn_count > 0 {
                        format!("{warn_count} 警告")
                    } else {
                        "校验通过".to_string()
                    };
                    if accent_subtle_button(
                        ui,
                        Some(if err_count > 0 {
                            Icon::AlertCircle
                        } else if warn_count > 0 {
                            Icon::AlertTriangle
                        } else {
                            Icon::CheckCircle
                        }),
                        &val_text,
                        val_accent,
                    )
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
        self.copilot_state.open = (open_mask & Pane::Copilot.bit()) != 0;
        if self.copilot_state.open && !ctx.wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(Key::OpenBracket)) {
                self.copilot_state.select_prev();
            }
            if ctx.input(|i| i.key_pressed(Key::CloseBracket)) {
                self.copilot_state.select_next();
            }
        }

        // Sync ContextBus focus snapshot (zero-alloc when unchanged)
        let (fs, fu, fl) = match &self.selected {
            SelectedNode::Section(s) => (Some(s.as_str()), None, None),
            SelectedNode::Unit { section_id, unit_id } => {
                (Some(section_id.as_str()), Some(unit_id.as_str()), None)
            }
            SelectedNode::Lesson {
                section_id,
                unit_id,
                lesson_id,
            } => (
                Some(section_id.as_str()),
                Some(unit_id.as_str()),
                Some(lesson_id.as_str()),
            ),
            SelectedNode::None => (None, None, None),
        };
        self.copilot_state.ambient_enabled = self.settings.experience_ambient_enabled;
        let workshop_has_draft = self.workshop_state.has_unfinished_draft();
        self.copilot_state.suggestion_ctx.workshop_unfinished_drafts =
            usize::from(workshop_has_draft);
        self.copilot_state.suggestion_ctx.workshop_attachments =
            self.workshop_state.attachments.len();
        self.copilot_state.suggestion_ctx.workshop_image_attachments =
            self.workshop_state.image_attachment_count();
        self.copilot_state.suggestion_ctx.selected_resource_count =
            self.resources_state.selected_ids.len();
        self.active_surface = self.workspace.focused_surface_name();
        self.copilot_state.bus.update_focus_if_changed(
            self.active_surface,
            self.active_surface,
            fs,
            fu,
            fl,
            &[],
        );

    }

    pub(super) fn render_domain_rail(
        &mut self,
        ctx: &Context,
        err_count: usize,
        vp_w: f32,
        vp_h: f32,
        open_mask: u16,
        show_welcome: bool,
    ) {
        let p = palette(ctx);
        let workshop_has_draft = self.workshop_state.has_unfinished_draft();
        // Left Domain Navigation Rail (adapts width steplessly & stays scrollable on short windows)
        if !show_welcome {
            let focused_surface = self.active_surface;
            let rail_w = if vp_w < 820.0 { 46.0 } else { 56.0 };
            let short_vp = vp_h < 520.0;
            egui::SidePanel::left("domain_rail")
                .exact_width(rail_w)
                .resizable(false)
                .frame(
                    egui::Frame::new()
                        .fill(p.rail_bg)
                        .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                        .inner_margin(egui::Margin::symmetric(5, 8)),
                )
                .show(ctx, |ui| {
                    let mut render_rail_body = |ui: &mut egui::Ui| {
                        ui.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            let top_panes = [
                                (Pane::CourseTree, "tree", "大纲"),
                                (Pane::Editor, "editor", "编辑"),
                                (Pane::Teacher, "teacher", "试做"),
                                (Pane::Workshop, "workshop", "工坊"),
                                (Pane::Overview, "overview", "总览"),
                                (Pane::Resources, "resources", "资源"),
                            ];
                            for (pane, sname, short) in top_panes {
                                let open = (open_mask & pane.bit()) != 0;
                                let active = focused_surface == sname && open;
                                let badge = if pane == Pane::Workshop && workshop_has_draft {
                                    1
                                } else {
                                    0
                                };
                                let resp = activity_rail_item(
                                    ui,
                                    pane.icon(),
                                    short,
                                    pane.accent(&p),
                                    active,
                                    open,
                                    badge,
                                    pane.accent(&p),
                                    pane.rail_tooltip(),
                                );
                                if resp.clicked() {
                                    if pane == Pane::CourseTree && active {
                                        self.workspace.toggle_pane(Pane::CourseTree);
                                    } else {
                                        self.workspace.focus_or_open(pane);
                                    }
                                    self.workspace.save();
                                }
                                resp.context_menu(|ui| {
                                    if ui.button("聚焦 / 打开").clicked() {
                                        self.workspace.focus_or_open(pane);
                                        self.workspace.save();
                                        ui.close_menu();
                                    }
                                    if ui.button("以独立浮窗打开").clicked() {
                                        self.workspace.open_floating(pane);
                                        self.workspace.save();
                                        ui.close_menu();
                                    }
                                    if open && ui.button("关闭此面板").clicked() {
                                        self.workspace.toggle_pane(pane);
                                        self.workspace.save();
                                        ui.close_menu();
                                    }
                                });
                            }

                            let render_bottom_items = |app: &mut Self, ui: &mut egui::Ui, reverse: bool| {
                                let order: [u8; 3] = if reverse { [2, 1, 0] } else { [0, 1, 2] };
                                if !reverse {
                                    ui.add_space(6.0);
                                    ui.separator();
                                    ui.add_space(4.0);
                                }
                                for item_id in order {
                                    match item_id {
                                        2 => {
                                            if icon_only_button(
                                                ui,
                                                Icon::Settings,
                                                17.0,
                                                app.dialogs.settings_dialog.open,
                                            )
                                            .on_hover_text("偏好与设置 (Ctrl+,)")
                                            .clicked()
                                            {
                                                app.dialogs.settings_dialog.open = true;
                                            }
                                        }
                                        1 => {
                                            let val_open = (open_mask & Pane::Validation.bit()) != 0;
                                            let val_active = focused_surface == "validation" && val_open;
                                            let val_resp = activity_rail_item(
                                                ui,
                                                Pane::Validation.icon(),
                                                "校验",
                                                Pane::Validation.accent(&p),
                                                val_active,
                                                val_open,
                                                err_count,
                                                p.danger,
                                                Pane::Validation.rail_tooltip(),
                                            );
                                            if val_resp.clicked() {
                                                if val_active {
                                                    app.workspace.toggle_pane(Pane::Validation);
                                                } else {
                                                    app.workspace.focus_or_open(Pane::Validation);
                                                }
                                                app.workspace.save();
                                            }
                                        }
                                        _ => {
                                            let cop_open = (open_mask & Pane::Copilot.bit()) != 0;
                                            let cop_active = focused_surface == "copilot" && cop_open;
                                            let cop_resp = activity_rail_item(
                                                ui,
                                                Pane::Copilot.icon(),
                                                "助手",
                                                Pane::Copilot.accent(&p),
                                                cop_active,
                                                cop_open,
                                                app.copilot_state.unread_count,
                                                Pane::Copilot.accent(&p),
                                                Pane::Copilot.rail_tooltip(),
                                            );
                                            if cop_resp.clicked() {
                                                if cop_active {
                                                    app.workspace.toggle_pane(Pane::Copilot);
                                                } else {
                                                    app.workspace.focus_or_open(Pane::Copilot);
                                                    app.copilot_state.refresh(&app.store);
                                                }
                                                app.workspace.save();
                                            }
                                        }
                                    }
                                }
                            };

                            if short_vp {
                                render_bottom_items(self, ui, false);
                            } else {
                                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    render_bottom_items(self, ui, true);
                                });
                            }
                        });
                    };

                    if short_vp {
                        ScrollArea::vertical()
                            .id_salt("domain_rail_scroll")
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                            .show(ui, render_rail_body);
                    } else {
                        render_rail_body(ui);
                    }
                });
        }

    }
}
