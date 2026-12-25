use super::super::*;

impl TurnaEditorApp {
    pub(super) fn handle_skills_intent(&mut self, intent: RoutedIntent) {
        match intent {
            RoutedIntent::RunGitStatusSkill => {
                if let Some(ref dir) = self.store.course_dir {
                    let repo_dir = dir.clone();
                    let tx = self.app_bg_tx.clone();
                    let wake_ctx = self.last_ctx.clone();
                    self.copilot_state.last_feedback =
                        Some("🔀 正在后台查询 Git 仓库状态...".to_string());
                    self.copilot_state.register_non_cancellable_job(
                        "skill.git_status",
                        "查询 Git 仓库状态",
                        None,
                    );
                    let epoch = self.open_course_seq;
                    self.rt.spawn_blocking(move || {
                        let summary = run_git_skill_summary(&repo_dir);
                        let _ = tx.send(AppBgEvent::GitStatusDone { epoch, summary });
                        if let Some(c) = wake_ctx {
                            c.request_repaint();
                        }
                    });
                } else {
                    self.copilot_state.last_feedback = Some("尚未打开本地课程目录".to_string());
                }
            }
            RoutedIntent::RunOcrSkill => {
                let dec = self
                    .copilot_state
                    .policy
                    .evaluate("ocr.local", false, false, 0.0);
                if let PolicyDecision::Deny(msg) = dec {
                    self.copilot_state.last_feedback = Some(msg);
                    return;
                }
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter(
                        "图片或 PDF",
                        &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff", "pdf"],
                    )
                    .pick_file()
                {
                    let lang = self.store.bundle.index.language.clone();
                    self.copilot_state.start_ocr_file(path, lang);
                }
            }
            RoutedIntent::RunScreenshotSkill(question) => {
                let today_usd = self.today_spend_usd();
                let dec =
                    self.copilot_state
                        .policy
                        .evaluate("screenshot.review", true, false, today_usd);
                if let PolicyDecision::Deny(msg) = dec {
                    self.copilot_state.last_feedback = Some(msg);
                    return;
                }
                self.copilot_state.pending_screenshot_question = Some(question);
                self.copilot_state.screenshot_cmd_sent = false;
                self.copilot_state.last_feedback =
                    Some("📷 正在捕获窗口帧缓冲并提交多模态只读审校...".to_string());
            }
            RoutedIntent::RunVoiceSkill => {
                let dec = self
                    .copilot_state
                    .policy
                    .evaluate("voice.capture", false, false, 0.0);
                if let PolicyDecision::Deny(msg) = dec {
                    self.copilot_state.last_feedback = Some(msg);
                    return;
                }
                let lang = self.store.bundle.index.language.clone();
                self.copilot_state.start_voice_capture(
                    self.settings.voice_whisper_cli.clone(),
                    false,
                    lang,
                );
            }
            RoutedIntent::RunPosSkill => {
                if self.store.is_loaded() {
                    let sugs = run_pos_skill(&self.store.bundle);
                    if sugs.is_empty() {
                        self.copilot_state.last_feedback =
                            Some("✅ 全部词汇均已具备规范 POS 词性标签。".to_string());
                    } else {
                        let preview: Vec<String> = sugs
                            .iter()
                            .take(6)
                            .map(|s| {
                                format!(
                                    "• {} ({}) → {} [{}]",
                                    s.term, s.word_id, s.suggested_pos, s.reason
                                )
                            })
                            .collect();
                        self.copilot_state.last_feedback = Some(format!(
                            "🏷 POS 词性对齐建议（共 {} 条，可在 `/goal 规范词性` 中一键应用）：\n{}",
                            sugs.len(),
                            preview.join("\n")
                        ));
                    }
                }
            }
            RoutedIntent::RunTermConflictSkill => {
                if self.store.is_loaded() {
                    let props = run_term_conflict_skill(&self.store.bundle);
                    if props.is_empty() {
                        self.copilot_state.last_feedback =
                            Some("✅ 未检测到词表与表达表的同词异译冲突。".to_string());
                    } else {
                        let lines: Vec<String> = props
                            .iter()
                            .take(5)
                            .map(|p| format!("• {}：{}", p.term, p.recommendation))
                            .collect();
                        self.copilot_state.last_feedback = Some(format!(
                            "⚖ 同词异译仲裁建议（共 {} 组）：\n{}",
                            props.len(),
                            lines.join("\n")
                        ));
                        self.workspace.focus_or_open(Pane::Resources);
                    }
                }
            }
            RoutedIntent::ApplyOutlineShell(text) => {
                if text.trim().is_empty() {
                    self.copilot_state.outline_modal_open = true;
                } else {
                    let target_sec = match &self.selected {
                        SelectedNode::Section(s)
                        | SelectedNode::Unit { section_id: s, .. }
                        | SelectedNode::Lesson { section_id: s, .. } => Some(s.clone()),
                        SelectedNode::None => {
                            self.store.bundle.sections.first().map(|s| s.id.clone())
                        }
                    };
                    if let Some(sid) = target_sec {
                        match turna_experience::apply_outline_to_section(
                            &mut self.store,
                            &sid,
                            &text,
                        ) {
                            Ok((u, l)) => {
                                let msg =
                                    format!("已按大纲生成 {u} 个单元、{l} 节课时（支持 Undo）");
                                self.copilot_state.last_feedback = Some(msg.clone());
                                self.set_status(msg, false);
                            }
                            Err(e) => {
                                self.copilot_state.last_feedback = Some(e);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
