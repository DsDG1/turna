use super::super::*;

impl TurnaEditorApp {
    pub(super) fn handle_writers_a_intent(&mut self, intent: RoutedIntent) {
        match intent {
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
            _ => {}
        }
    }
}
