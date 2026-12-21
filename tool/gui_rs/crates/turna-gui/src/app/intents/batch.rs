use super::super::*;

impl TurnaEditorApp {
    pub(super) fn handle_batch_intent(&mut self, intent: RoutedIntent) {
        match intent {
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
                    match convert_item_to_listening(
                        &mut self.store,
                        &section_id,
                        &unit_id,
                        &lesson_id,
                        0,
                    ) {
                        Ok(patch) => {
                            let msg =
                                format!("已转为听力题（可 Ctrl+Z 撤销）：{}", patch.summary());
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
                            (
                                "skill.similar_item",
                                "item.similar",
                                "生成平行巩固题".to_string(),
                            )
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
            _ => {}
        }
    }
}
