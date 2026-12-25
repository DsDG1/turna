use super::super::*;

impl TurnaEditorApp {
    #[allow(clippy::collapsible_match)]
    pub(super) fn handle_writers_b_intent(&mut self, intent: RoutedIntent) {
        match intent {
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
                                    body: "未发现待补 `[待补]` 或 `needs-review` 资源条目。"
                                        .to_string(),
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
            _ => {}
        }
    }
}
