//! Aggregated modal/dialog state and per-frame modal rendering.

use super::*;

pub(super) struct AppDialogs {
    pub(super) course_plan_state: CoursePlanWindowState,
    pub(super) delivery_dialog: DeliveryDialogState,
    pub(super) manifest_dialog: ManifestDialogState,
    pub(super) audio_dialog: AudioDialogState,
    pub(super) preview_dialog: PreviewDialogState,
    pub(super) ai_tools: AiToolsState,
    pub(super) settings_dialog: SettingsDialogState,
    pub(super) palette_state: CommandPaletteState,
    pub(super) new_course_dialog: NewCourseDialogState,
    pub(super) new_lesson_dialog: NewLessonDialogState,
    pub(super) pending_dirty_action: Option<PendingDirtyAction>,
}

impl AppDialogs {
    pub(super) fn new(plans_root: PathBuf) -> Self {
        Self {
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
        }
    }
}

impl TurnaEditorApp {
    pub(super) fn open_delivery_dialog(&mut self) {
        if !self.store.is_loaded() {
            return;
        }
        self.dialogs.delivery_dialog.teacher_mode = self.workspace.is_open(Pane::Teacher);
        self.dialogs.delivery_dialog.publish_brief =
            if self.copilot_state.policy.config.flags.auto_publish_brief {
                build_publish_brief(&self.store)
            } else {
                String::new()
            };
        self.dialogs.delivery_dialog.run_check(&self.store);
        self.dialogs.delivery_dialog.open = true;
    }
    fn apply_pending_action(&mut self, ctx: &Context, act: PendingDirtyAction) {
        match act {
            PendingDirtyAction::OpenDir(dir) => {
                if self.last_ctx.is_some() {
                    self.start_open_course_async(dir);
                } else {
                    self.open_course_dir_immediate(&dir);
                }
            }
            PendingDirtyAction::OpenNewCourseDialog => {
                if self.dialogs.new_course_dialog.target_dir.trim().is_empty()
                    && !self.settings.last_init_dir.trim().is_empty()
                {
                    self.dialogs.new_course_dialog.target_dir = self.settings.last_init_dir.clone();
                }
                self.dialogs.new_course_dialog.open = true;
                self.dialogs.new_course_dialog.error = None;
            }
            PendingDirtyAction::CloseApp => {
                self.allow_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }


    pub(super) fn render_dialogs(&mut self, ctx: &Context, today_spend_usd: f64) {
        // Modals: Delivery, Audio TTS, Web Preview, Course Plan, Settings, Command Palette, New Course, New Lesson, Unsaved
        match show_new_lesson_dialog(ctx, &mut self.store, &mut self.dialogs.new_lesson_dialog) {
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
                    self.dialogs.ai_tools.open_node_edit(
                        self.selected.clone(),
                        "请为这节新建课时生成完整、符合 CEFR 等级规范的教学内容与互动题项",
                    );
                }
                self.set_status("已创建新课时", false);
            }
        }
        match show_delivery_dialog(ctx, &mut self.dialogs.delivery_dialog, &mut self.store) {
            DeliveryDialogAction::None => {}
            DeliveryDialogAction::OpenManifestEditor => {
                self.dialogs.manifest_dialog.open_and_load(&self.store);
            }
        }
        if self.dialogs.delivery_dialog.pending_reload_course {
            self.dialogs.delivery_dialog.pending_reload_course = false;
            if let Some(dir) = self.store.course_dir.clone() {
                let keep_open = self.dialogs.delivery_dialog.open;
                let saved_msg = self.dialogs.delivery_dialog.status_msg.clone();
                self.open_course_dir_immediate(&dir);
                if keep_open {
                    self.dialogs.delivery_dialog.open = true;
                    self.dialogs.delivery_dialog.status_msg = saved_msg;
                    self.dialogs.delivery_dialog.run_check(&self.store);
                }
            }
        }
        if show_manifest_dialog(ctx, &mut self.dialogs.manifest_dialog, &self.store) {
            self.dialogs.delivery_dialog.refresh_async(&self.store);
        }
        show_audio_dialog(
            ctx,
            &mut self.dialogs.audio_dialog,
            &mut self.store,
            &mut self.settings,
            &self.rt,
        );
        match show_preview_dialog(
            ctx,
            &mut self.dialogs.preview_dialog,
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
                self.dialogs.ai_tools.open_feedback_revision(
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

        match show_ai_tools_dialogs(
            ctx,
            &mut self.dialogs.ai_tools,
            &mut self.store,
            &self.op_log,
            &self.ai_client,
            &self.cached_ai_cfg,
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
                self.dialogs.preview_dialog.on_course_updated_after_ai_apply(
                    &self.store,
                    section_id.as_deref(),
                    &feedback_ids,
                );
            }
        }
        match show_course_plan_window(
            ctx,
            &mut self.dialogs.course_plan_state,
            &mut self.store,
            &self.ai_client,
            &self.cached_ai_cfg,
            &self.rt,
        ) {
            CoursePlanAction::None => {}
            CoursePlanAction::JumpToNode(target) => {
                self.selected = target;
                self.workspace.focus_or_open(Pane::Editor);
            }
            CoursePlanAction::OpenWebPreview(sec_id) => {
                self.dialogs.preview_dialog
                    .open_for_section(&self.store, &self.settings, &sec_id);
            }
        }

        if let Some(msg) = show_goal_sandbox_dialog(
            ctx,
            &mut self.copilot_state,
            &mut self.store,
            &self.ai_client,
            &self.cached_ai_cfg,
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
            &mut self.dialogs.settings_dialog,
            &mut self.settings,
            &mut self.op_log,
            &self.ai_client,
            &mut self.copilot_state.bus,
            &self.rt,
        ) {
            self.refresh_cached_ai_cfg();
            self.store.max_undo = self.settings.max_undo;
            self.teacher_state.preview_fix_suggest_enabled =
                self.settings.experience_preview_fix_suggest;
            self.copilot_state.ambient_enabled = self.settings.experience_ambient_enabled;
            self.copilot_state.policy.config = self.settings.to_policy_config();
            self.copilot_state.suggestion_ctx.ai_configured = self.is_ai_configured();
            self.copilot_state.refresh(&self.store);
        }

        if self.dialogs.palette_state.open {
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
                &mut self.dialogs.palette_state,
                &self.store,
                self.copilot_state.policy.config.flags.allow_voice_skill,
                &recent_intents,
            ) {
                self.execute_palette_action(ctx, action);
            }
        }

        if let Some((dir, cfg)) = show_new_course_dialog(ctx, &mut self.dialogs.new_course_dialog) {
            self.create_and_open_course(dir, cfg);
        }

        if let Some(rec_action) = self.recovery.show_recovery_modal(ctx) {
            match rec_action {
                crate::recovery::RecoveryAction::Restore(prompt) => {
                    match crate::recovery::RecoveryManager::load_recovery_bundle(&prompt) {
                        Ok(bundle) => {
                            self.store.bundle = bundle;
                            self.store.mark_structure_mutated();
                            self.recovery.discard_prompt();
                            self.copilot_state.refresh(&self.store);
                            self.set_status(
                                "已恢复未保存草稿，请检查内容后按 Ctrl+S 正式保存",
                                false,
                            );
                            self.op_log
                                .record("恢复草稿", prompt.meta.saved_at.clone());
                        }
                        Err(e) => {
                            self.recovery.discard_prompt();
                            self.set_status(e, true);
                        }
                    }
                }
                crate::recovery::RecoveryAction::Discard => {
                    self.recovery.discard_prompt();
                    self.set_status("已丢弃上次未保存草稿", false);
                }
            }
        }

        if let Some(decision) = show_unsaved_dialog(ctx, self.dialogs.pending_dirty_action.as_ref()) {
            let pending = self.dialogs.pending_dirty_action.take();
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
