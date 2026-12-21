//! Command palette execution, Copilot suggestion actions, and Experience OS intent routing.

use super::*;

impl TurnaEditorApp {
    pub(super) fn execute_palette_action(&mut self, ctx: &Context, action: PaletteAction) {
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
            PaletteAction::OpenCoursePlan => self.dialogs.course_plan_state.open = true,
            PaletteAction::OpenDeliveryCheck => {
                self.open_delivery_dialog();
            }
            PaletteAction::OpenAudioGenerator => {
                if self.store.is_loaded() {
                    self.dialogs.audio_dialog.scan(&self.store, &self.settings);
                    self.dialogs.audio_dialog.open = true;
                }
            }
            PaletteAction::OpenWebPreview => {
                if self.store.is_loaded() {
                    self.dialogs.preview_dialog.open = true;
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
                    self.do_save_async();
                }
            }
            PaletteAction::ValidateCourse => {
                if self.store.is_loaded() {
                    self.do_validate_async();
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
            PaletteAction::OpenSettings => self.dialogs.settings_dialog.open = true,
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


    pub(super) fn apply_suggestion_action(&mut self, action: SuggestionAction) {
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
                    self.dialogs.ai_tools.open_quality_campaign(&self.store);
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

    pub(super) fn handle_routed_intent(&mut self, intent: RoutedIntent) {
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
                    self.do_validate_async();
                }
            }
            RoutedIntent::OpenWorkshop => self.workspace.focus_or_open(Pane::Workshop),
            RoutedIntent::OpenTeacher => self.workspace.focus_or_open(Pane::Teacher),
            RoutedIntent::OpenCoursePlan => self.dialogs.course_plan_state.open = true,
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
                    self.dialogs.audio_dialog.scan(&self.store, &self.settings);
                    self.dialogs.audio_dialog.open = true;
                }
            }
            RoutedIntent::OpenManifestEditor => {
                if self.store.is_loaded() {
                    self.dialogs.manifest_dialog.open_and_load(&self.store);
                }
            }
            RoutedIntent::OpenWebPreview => {
                if self.store.is_loaded() {
                    self.dialogs.preview_dialog.refresh_feedback(&self.store);
                    self.dialogs.preview_dialog.open = true;
                }
            }
            RoutedIntent::OpenQualityCampaign => {
                if self.store.is_loaded() {
                    self.dialogs.ai_tools.open_quality_campaign(&self.store);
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
                    self.dialogs.ai_tools.open_node_edit(target, &full_instr);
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
                    self.dialogs.ai_tools.open_node_edit(target, &instr);
                }
            }
            RoutedIntent::TriggerAiItemRewrite(instr) => {
                if let SelectedNode::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                } = self.selected.clone()
                {
                    let ai_cfg = &self.cached_ai_cfg;
                    let base = if instr.is_empty() {
                        "优化题干与选项质量，使其更符合 CEFR 等级".to_string()
                    } else {
                        instr
                    };
                    let full_instr = format!("{base}{}", self.style_hint_suffix(Some(&lesson_id)));
                    self.dialogs.ai_tools.start_item_rewrite(
                        &self.store,
                        section_id,
                        unit_id,
                        lesson_id,
                        0,
                        full_instr,
                        &self.ai_client,
                        ai_cfg,
                        &self.rt,
                    );
                } else {
                    self.copilot_state.last_feedback =
                        Some("请先在课程树或教师模式选中一节课时再运行 `/item.rewrite`".to_string());
                }
            }
            RoutedIntent::TriggerAiFix => {
                if self.store.is_loaded() {
                    let sid = match &self.selected {
                        SelectedNode::Section(s)
                        | SelectedNode::Unit { section_id: s, .. }
                        | SelectedNode::Lesson { section_id: s, .. } => Some(s.clone()),
                        SelectedNode::None => self.store.bundle.sections.first().map(|s| s.id.clone()),
                    };
                    if let Some(sec_id) = sid {
                        self.pending_ai_fix = Some(PendingAiFix::Section(sec_id));
                        self.do_validate_async();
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
                    let repo_dir = dir.clone();
                    let tx = self.app_bg_tx.clone();
                    let wake_ctx = self.last_ctx.clone();
                    self.copilot_state.last_feedback =
                        Some("🔀 正在后台查询 Git 仓库状态...".to_string());
                    self.copilot_state.register_non_cancellable_job(
                        "skill.git_status",
                        "查询 Git 仓库状态",
                        None,
                    );
                    let epoch = self.open_course_seq;
                    self.rt.spawn_blocking(move || {
                        let summary = run_git_skill_summary(&repo_dir);
                        let _ = tx.send(AppBgEvent::GitStatusDone { epoch, summary });
                        if let Some(c) = wake_ctx {
                            c.request_repaint();
                        }
                    });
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
                let today_usd = self.today_spend_usd();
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
                        let cfg = self.cached_ai_cfg.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        let wake_ctx = self.last_ctx.clone();
                        self.copilot_state.preview_busy = true;
                        let job_id = self.copilot_state.next_job_id("skill.reading_gen");
                        self.copilot_state.register_non_cancellable_job(
                            &job_id,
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
                                        job_id: job_id.clone(),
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
                                        job_id: job_id.clone(),
                                        skill_id: "reading.passages_gen".to_string(),
                                        error,
                                    });
                                }
                            }
                            if let Some(c) = wake_ctx {
                                c.request_repaint();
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
                        let cfg = self.cached_ai_cfg.clone();
                        let lang = self.store.bundle.index.language.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        let wake_ctx = self.last_ctx.clone();
                        self.copilot_state.preview_busy = true;
                        let job_id = self.copilot_state.next_job_id("skill.fill_empty");
                        self.copilot_state.register_non_cancellable_job(
                            &job_id,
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
                                        job_id: job_id.clone(),
                                        skill_id: "lesson.fill_empty".to_string(),
                                        title: format!("填充空课：{}", lesson.name),
                                        summary: "已生成课时完整内容补丁".to_string(),
                                        patch,
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: job_id.clone(),
                                        skill_id: "lesson.fill_empty".to_string(),
                                        error,
                                    });
                                }
                            }
                            if let Some(c) = wake_ctx {
                                c.request_repaint();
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
                        let cfg = self.cached_ai_cfg.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        let wake_ctx = self.last_ctx.clone();
                        self.copilot_state.preview_busy = true;
                        let job_id = self.copilot_state.next_job_id("skill.spiral_vocab");
                        self.copilot_state.register_non_cancellable_job(
                            &job_id,
                            "AI 单元词汇螺旋复现",
                            Some(uid.clone()),
                        );
                        self.rt.spawn(async move {
                            match ai_spiral_vocab_unit_skill(&client, &cfg, &before, &uid, &vocab)
                                .await
                            {
                                Ok(after) => {
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: job_id.clone(),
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
                                        job_id: job_id.clone(),
                                        skill_id: "unit.spiral_vocab".to_string(),
                                        error,
                                    });
                                }
                            }
                            if let Some(c) = wake_ctx {
                                c.request_repaint();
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
                        let cfg = self.cached_ai_cfg.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        let wake_ctx = self.last_ctx.clone();
                        let (base_job_id, skill_id, title) = if is_transcript_only {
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
                        let job_id = self.copilot_state.next_job_id(base_job_id);
                        self.copilot_state.preview_busy = true;
                        self.copilot_state.register_non_cancellable_job(
                            &job_id,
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
                                        job_id: job_id.clone(),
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
                                        job_id: job_id.clone(),
                                        skill_id: skill_id.to_string(),
                                        error,
                                    });
                                }
                            }
                            if let Some(c) = wake_ctx {
                                c.request_repaint();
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
                    let cfg = self.cached_ai_cfg.clone();
                    let tx = self.copilot_state.bg_tx.clone();
                    let wake_ctx = self.last_ctx.clone();
                    self.copilot_state.preview_busy = true;
                    let job_id = self.copilot_state.next_job_id("skill.fill_stubs");
                    self.copilot_state.register_non_cancellable_job(
                        &job_id,
                        "AI 批量补全待补资源",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_fill_resource_stubs_batch(&client, &cfg, &bundle, &[]).await {
                            Ok(patches) if patches.is_empty() => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: job_id.clone(),
                                    skill_id: "resource.fill_stubs_batch".to_string(),
                                    title: "资源补全检查".to_string(),
                                    body: "未发现待补 `[待补]` 或 `needs-review` 资源条目。".to_string(),
                                });
                            }
                            Ok(patches) => {
                                let cnt = patches.len();
                                let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                    job_id: job_id.clone(),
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
                                    job_id: job_id.clone(),
                                    skill_id: "resource.fill_stubs_batch".to_string(),
                                    error,
                                });
                            }
                        }
                        if let Some(c) = wake_ctx {
                            c.request_repaint();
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
                    let cfg = self.cached_ai_cfg.clone();
                    let tx = self.copilot_state.bg_tx.clone();
                    let wake_ctx = self.last_ctx.clone();
                    self.copilot_state.preview_busy = true;
                    let job_id = self.copilot_state.next_job_id("skill.polish_resources");
                    self.copilot_state.register_non_cancellable_job(
                        &job_id,
                        "AI 批量润色资源",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_batch_polish_resources(&client, &cfg, &bundle, table, &ids).await {
                            Ok(patches) if patches.is_empty() => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: job_id.clone(),
                                    skill_id: "resource.batch_polish".to_string(),
                                    title: "资源润色结果".to_string(),
                                    body: "所选资源无需修改或未生成有效字段补丁。".to_string(),
                                });
                            }
                            Ok(patches) => {
                                let cnt = patches.len();
                                let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                    job_id: job_id.clone(),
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
                                    job_id: job_id.clone(),
                                    skill_id: "resource.batch_polish".to_string(),
                                    error,
                                });
                            }
                        }
                        if let Some(c) = wake_ctx {
                            c.request_repaint();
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
                            let cfg = self.cached_ai_cfg.clone();
                            let lang = self.store.bundle.index.language.clone();
                            let tx = self.copilot_state.bg_tx.clone();
                            let wake_ctx = self.last_ctx.clone();
                            self.copilot_state.preview_busy = true;
                            let job_id = self.copilot_state.next_job_id("skill.regen_node");
                            self.copilot_state.register_non_cancellable_job(
                                &job_id,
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
                                            job_id: job_id.clone(),
                                            skill_id: "lesson.regenerate".to_string(),
                                            title: format!("重生成课时：{lesson_id}"),
                                            summary: "已完成课时重生成".to_string(),
                                            patch,
                                        });
                                    }
                                    Err(error) => {
                                        let _ = tx.send(CopilotBgEvent::SkillFailed {
                                            job_id: job_id.clone(),
                                            skill_id: "lesson.regenerate".to_string(),
                                            error,
                                        });
                                    }
                                }
                                if let Some(c) = wake_ctx {
                                    c.request_repaint();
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
                            let cfg = self.cached_ai_cfg.clone();
                            let lang = self.store.bundle.index.language.clone();
                            let tx = self.copilot_state.bg_tx.clone();
                            let wake_ctx = self.last_ctx.clone();
                            self.copilot_state.preview_busy = true;
                            let job_id = self.copilot_state.next_job_id("skill.regen_unit");
                            self.copilot_state.register_non_cancellable_job(
                                &job_id,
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
                                            job_id: job_id.clone(),
                                            skill_id: "unit.regenerate".to_string(),
                                            title: format!("重生成单元：{unit_id}"),
                                            summary: "已完成单元重生成".to_string(),
                                            patch,
                                        });
                                    }
                                    Err(error) => {
                                        let _ = tx.send(CopilotBgEvent::SkillFailed {
                                            job_id: job_id.clone(),
                                            skill_id: "unit.regenerate".to_string(),
                                            error,
                                        });
                                    }
                                }
                                if let Some(c) = wake_ctx {
                                    c.request_repaint();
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
                        let cfg = self.cached_ai_cfg.clone();
                        let lang = self.store.bundle.index.language.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        let wake_ctx = self.last_ctx.clone();
                        self.copilot_state.preview_busy = true;
                        let job_id = self.copilot_state.next_job_id("skill.batch_regen_lessons");
                        let cancel_flag = self.copilot_state.register_cancellable_job(
                            &job_id,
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
                                        job_id: job_id.clone(),
                                        skill_id: "lesson.batch_regenerate".to_string(),
                                        title: format!("批量重生成 {} 节课时", targets.len()),
                                        summary: "批量课时补丁已就绪".to_string(),
                                        patch,
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: job_id.clone(),
                                        skill_id: "lesson.batch_regenerate".to_string(),
                                        error,
                                    });
                                }
                            }
                            if let Some(c) = wake_ctx {
                                c.request_repaint();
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
                        let cfg = self.cached_ai_cfg.clone();
                        let lang = self.store.bundle.index.language.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        let wake_ctx = self.last_ctx.clone();
                        self.copilot_state.preview_busy = true;
                        let job_id = self.copilot_state.next_job_id("skill.batch_regen_units");
                        let cancel_flag = self.copilot_state.register_cancellable_job(
                            &job_id,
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
                                        job_id: job_id.clone(),
                                        skill_id: "unit.batch_regenerate".to_string(),
                                        title: format!("批量重生成 {} 个单元", unit_ids.len()),
                                        summary: "批量单元补丁已就绪".to_string(),
                                        patch,
                                    });
                                }
                                Err(error) => {
                                    let _ = tx.send(CopilotBgEvent::SkillFailed {
                                        job_id: job_id.clone(),
                                        skill_id: "unit.batch_regenerate".to_string(),
                                        error,
                                    });
                                }
                            }
                            if let Some(c) = wake_ctx {
                                c.request_repaint();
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
                        let cfg = self.cached_ai_cfg.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        let wake_ctx = self.last_ctx.clone();
                        self.copilot_state.preview_busy = true;
                        let job_id = self.copilot_state.next_job_id("skill.balance");
                        self.copilot_state.register_non_cancellable_job(
                            &job_id,
                            "AI 平衡题型配比",
                            Some(lesson_id.clone()),
                        );
                        self.rt.spawn(async move {
                            match ai_balance_lesson_skill(&client, &cfg, &lesson, &level).await {
                                Ok(after) => {
                                    let _ = tx.send(CopilotBgEvent::SkillPatchesReady {
                                        job_id: job_id.clone(),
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
                                        job_id: job_id.clone(),
                                        skill_id: "lesson.balance".to_string(),
                                        error,
                                    });
                                }
                            }
                            if let Some(c) = wake_ctx {
                                c.request_repaint();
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
                        let cfg = self.cached_ai_cfg.clone();
                        let tx = self.copilot_state.bg_tx.clone();
                        let wake_ctx = self.last_ctx.clone();
                        let (base_job_id, skill_id, title) = if is_similar {
                            ("skill.similar_item", "item.similar", "生成平行巩固题".to_string())
                        } else {
                            (
                                "skill.boost_distractors",
                                "item.distractor_boost",
                                "强化选择题干扰项".to_string(),
                            )
                        };
                        let job_id = self.copilot_state.next_job_id(base_job_id);
                        self.copilot_state.preview_busy = true;
                        self.copilot_state.register_non_cancellable_job(
                            &job_id,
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
                                        job_id: job_id.clone(),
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
                                        job_id: job_id.clone(),
                                        skill_id: skill_id.to_string(),
                                        error,
                                    });
                                }
                            }
                            if let Some(c) = wake_ctx {
                                c.request_repaint();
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
                    let cfg = self.cached_ai_cfg.clone();
                    let tx = self.copilot_state.bg_tx.clone();
                    let wake_ctx = self.last_ctx.clone();
                    self.copilot_state.preview_busy = true;
                    let job_id = self.copilot_state.next_job_id("skill.explain_diff");
                    self.copilot_state.register_non_cancellable_job(
                        &job_id,
                        "AI 解释 Git 改动",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_explain_git_diff(&client, &cfg, &repo_dir).await {
                            Ok(body) => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: job_id.clone(),
                                    skill_id: "git.explain_diff".to_string(),
                                    title: "🔀 Git Diff 智能解释".to_string(),
                                    body,
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(CopilotBgEvent::SkillFailed {
                                    job_id: job_id.clone(),
                                    skill_id: "git.explain_diff".to_string(),
                                    error,
                                });
                            }
                        }
                        if let Some(c) = wake_ctx {
                            c.request_repaint();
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
                    let cfg = self.cached_ai_cfg.clone();
                    let tx = self.copilot_state.bg_tx.clone();
                    let wake_ctx = self.last_ctx.clone();
                    self.copilot_state.preview_busy = true;
                    let job_id = self.copilot_state.next_job_id("skill.commit_msg");
                    self.copilot_state.register_non_cancellable_job(
                        &job_id,
                        "AI 生成提交信息",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_generate_commit_message(&client, &cfg, &repo_dir).await {
                            Ok(body) => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: job_id.clone(),
                                    skill_id: "git.commit_message".to_string(),
                                    title: "📝 建议 Git Commit Message".to_string(),
                                    body,
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(CopilotBgEvent::SkillFailed {
                                    job_id: job_id.clone(),
                                    skill_id: "git.commit_message".to_string(),
                                    error,
                                });
                            }
                        }
                        if let Some(c) = wake_ctx {
                            c.request_repaint();
                        }
                    });
                } else {
                    self.copilot_state.last_feedback = Some("尚未打开本地课程目录".to_string());
                }
            }
            RoutedIntent::ExpandGoalWithAi(goal_text) => {
                if self.store.is_loaded() {
                    let ai_cfg = self.cached_ai_cfg.clone();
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
                            let ai_cfg = self.cached_ai_cfg.clone();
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

}
