use super::super::*;

impl TurnaEditorApp {
    pub(super) fn handle_experience_intent(&mut self, intent: RoutedIntent) {
        match intent {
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
                        self.copilot_state
                            .memory
                            .project
                            .pinned_nodes
                            .push(l.clone());
                        self.copilot_state.memory.save_project(
                            self.copilot_state
                                .policy
                                .config
                                .flags
                                .persist_project_memory,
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
            _ => {}
        }
    }
}
