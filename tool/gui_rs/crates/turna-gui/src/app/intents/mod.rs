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
                        self.copilot_state.policy.config.flags.persist_author_memory,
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
}

mod ai_edit;
mod batch;
mod core;
mod experience;
mod git_goal;
mod misc;
mod regen;
mod skills;
mod writers_a;
mod writers_b;

impl TurnaEditorApp {
    pub(super) fn handle_routed_intent(&mut self, intent: RoutedIntent) {
        if matches!(
            &intent,
            RoutedIntent::ShowHelp(..)
                | RoutedIntent::RunSoftAutopilot
                | RoutedIntent::PreviewSoftAutopilot
                | RoutedIntent::RunHealthAudit
                | RoutedIntent::RunValidate
                | RoutedIntent::OpenWorkshop
                | RoutedIntent::OpenTeacher
                | RoutedIntent::OpenCoursePlan
                | RoutedIntent::OpenDelivery
                | RoutedIntent::OpenResources
                | RoutedIntent::OpenResourcesSubtab(..)
                | RoutedIntent::OpenGitLibrary
                | RoutedIntent::OpenAudioGenerator
                | RoutedIntent::OpenManifestEditor
                | RoutedIntent::OpenWebPreview
                | RoutedIntent::OpenQualityCampaign
                | RoutedIntent::ExplainValidationWhy(..)
        ) {
            self.handle_core_intent(intent);
        } else if matches!(
            &intent,
            RoutedIntent::TriggerAiNodeEdit(..)
                | RoutedIntent::TriggerAiUnitEdit(..)
                | RoutedIntent::TriggerAiItemRewrite(..)
                | RoutedIntent::TriggerAiFix
                | RoutedIntent::PlanGoal(..)
                | RoutedIntent::CompareSections(..)
                | RoutedIntent::ShowSaveBrief
                | RoutedIntent::ShowPublishBrief
        ) {
            self.handle_ai_edit_intent(intent);
        } else if matches!(
            &intent,
            RoutedIntent::RunGitStatusSkill
                | RoutedIntent::RunOcrSkill
                | RoutedIntent::RunScreenshotSkill(..)
                | RoutedIntent::RunVoiceSkill
                | RoutedIntent::RunPosSkill
                | RoutedIntent::RunTermConflictSkill
                | RoutedIntent::ApplyOutlineShell(..)
        ) {
            self.handle_skills_intent(intent);
        } else if matches!(
            &intent,
            RoutedIntent::PinCurrent
                | RoutedIntent::UnpinCurrent
                | RoutedIntent::MuteSuggestions(..)
                | RoutedIntent::MuteUntilEndOfDay
                | RoutedIntent::UnmuteSuggestions
                | RoutedIntent::SetExperienceMode(..)
                | RoutedIntent::EmergencyDemote
                | RoutedIntent::ClearAuthorProfile
                | RoutedIntent::ResetCircuitBreakers
        ) {
            self.handle_experience_intent(intent);
        } else if matches!(
            &intent,
            RoutedIntent::GenerateReadingPassage
                | RoutedIntent::FillEmptyLesson
                | RoutedIntent::SpiralVocabUnit
        ) {
            self.handle_writers_a_intent(intent);
        } else if matches!(
            &intent,
            RoutedIntent::FillListeningGaps
                | RoutedIntent::FillListeningTranscriptGap
                | RoutedIntent::DedupeResources
                | RoutedIntent::FillResourceStubs
                | RoutedIntent::BatchPolishResources
        ) {
            self.handle_writers_b_intent(intent);
        } else if matches!(
            &intent,
            RoutedIntent::RegenerateNode(..)
                | RoutedIntent::BatchRegenerateLessons(..)
                | RoutedIntent::BatchRegenerateUnits(..)
        ) {
            self.handle_regen_intent(intent);
        } else if matches!(
            &intent,
            RoutedIntent::BalanceLesson
                | RoutedIntent::BatchSetTemplate(..)
                | RoutedIntent::ConvertItemToListening
                | RoutedIntent::GenerateSimilarItem
                | RoutedIntent::BoostDistractors
        ) {
            self.handle_batch_intent(intent);
        } else if matches!(
            &intent,
            RoutedIntent::ExplainGitDiff
                | RoutedIntent::GenerateGitCommitMessage
                | RoutedIntent::ExpandGoalWithAi(..)
        ) {
            self.handle_git_goal_intent(intent);
        } else {
            self.handle_misc_intent(intent);
        }
    }
}
