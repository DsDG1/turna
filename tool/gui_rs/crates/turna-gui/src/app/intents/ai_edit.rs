use super::super::*;

impl TurnaEditorApp {
    #[allow(clippy::collapsible_match)]
    pub(super) fn handle_ai_edit_intent(&mut self, intent: RoutedIntent) {
        match intent {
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
                    self.copilot_state.last_feedback = Some(
                        "请先在课程树或教师模式选中一节课时再运行 `/item.rewrite`".to_string(),
                    );
                }
            }
            RoutedIntent::TriggerAiFix => {
                if self.store.is_loaded() {
                    let sid = match &self.selected {
                        SelectedNode::Section(s)
                        | SelectedNode::Unit { section_id: s, .. }
                        | SelectedNode::Lesson { section_id: s, .. } => Some(s.clone()),
                        SelectedNode::None => {
                            self.store.bundle.sections.first().map(|s| s.id.clone())
                        }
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
            _ => {}
        }
    }
}
