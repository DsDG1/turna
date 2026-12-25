use super::super::*;

impl TurnaEditorApp {
    pub(super) fn handle_regen_intent(&mut self, intent: RoutedIntent) {
        match intent {
            RoutedIntent::RegenerateNode(instr) => match self.selected.clone() {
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
            },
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
                    if let Some(sec) = self
                        .store
                        .bundle
                        .sections
                        .iter()
                        .find(|s| s.id == sid)
                        .cloned()
                    {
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
                        let unit_ids: Vec<String> =
                            sec.units.iter().map(|u| u.id.clone()).collect();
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
            _ => {}
        }
    }
}
