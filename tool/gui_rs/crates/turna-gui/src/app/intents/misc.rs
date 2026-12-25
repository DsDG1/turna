use super::super::*;

impl TurnaEditorApp {
    pub(super) fn handle_misc_intent(&mut self, intent: RoutedIntent) {
        match intent {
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
            _ => {}
        }
    }
}
