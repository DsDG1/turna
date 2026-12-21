use super::super::*;

impl TurnaEditorApp {
    #[allow(clippy::collapsible_match)]
    pub(super) fn handle_git_goal_intent(&mut self, intent: RoutedIntent) {
        match intent {
            RoutedIntent::ExplainGitDiff => {
                if let Some(ref dir) = self.store.course_dir {
                    let repo_dir = dir.clone();
                    let client = Arc::clone(&self.ai_client);
                    let cfg = self.cached_ai_cfg.clone();
                    let tx = self.copilot_state.bg_tx.clone();
                    let wake_ctx = self.last_ctx.clone();
                    self.copilot_state.preview_busy = true;
                    let job_id = self.copilot_state.next_job_id("skill.explain_diff");
                    self.copilot_state.register_non_cancellable_job(
                        &job_id,
                        "AI 解释 Git 改动",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_explain_git_diff(&client, &cfg, &repo_dir).await {
                            Ok(body) => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: job_id.clone(),
                                    skill_id: "git.explain_diff".to_string(),
                                    title: "🔀 Git Diff 智能解释".to_string(),
                                    body,
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(CopilotBgEvent::SkillFailed {
                                    job_id: job_id.clone(),
                                    skill_id: "git.explain_diff".to_string(),
                                    error,
                                });
                            }
                        }
                        if let Some(c) = wake_ctx {
                            c.request_repaint();
                        }
                    });
                } else {
                    self.copilot_state.last_feedback = Some("尚未打开本地课程目录".to_string());
                }
            }
            RoutedIntent::GenerateGitCommitMessage => {
                if let Some(ref dir) = self.store.course_dir {
                    let repo_dir = dir.clone();
                    let client = Arc::clone(&self.ai_client);
                    let cfg = self.cached_ai_cfg.clone();
                    let tx = self.copilot_state.bg_tx.clone();
                    let wake_ctx = self.last_ctx.clone();
                    self.copilot_state.preview_busy = true;
                    let job_id = self.copilot_state.next_job_id("skill.commit_msg");
                    self.copilot_state.register_non_cancellable_job(
                        &job_id,
                        "AI 生成提交信息",
                        None,
                    );
                    self.rt.spawn(async move {
                        match ai_generate_commit_message(&client, &cfg, &repo_dir).await {
                            Ok(body) => {
                                let _ = tx.send(CopilotBgEvent::SkillTextReport {
                                    job_id: job_id.clone(),
                                    skill_id: "git.commit_message".to_string(),
                                    title: "📝 建议 Git Commit Message".to_string(),
                                    body,
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(CopilotBgEvent::SkillFailed {
                                    job_id: job_id.clone(),
                                    skill_id: "git.commit_message".to_string(),
                                    error,
                                });
                            }
                        }
                        if let Some(c) = wake_ctx {
                            c.request_repaint();
                        }
                    });
                } else {
                    self.copilot_state.last_feedback = Some("尚未打开本地课程目录".to_string());
                }
            }
            RoutedIntent::ExpandGoalWithAi(goal_text) => {
                if self.store.is_loaded() {
                    let ai_cfg = self.cached_ai_cfg.clone();
                    self.copilot_state.start_goal_expand_llm(
                        goal_text,
                        &self.store,
                        Arc::clone(&self.ai_client),
                        ai_cfg,
                        &self.rt,
                    );
                }
            }
            _ => {}
        }
    }
}
