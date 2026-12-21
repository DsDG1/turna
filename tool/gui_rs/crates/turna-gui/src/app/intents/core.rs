use super::super::*;

impl TurnaEditorApp {
    pub(super) fn handle_core_intent(&mut self, intent: RoutedIntent) {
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
            _ => {}
        }
    }
}
