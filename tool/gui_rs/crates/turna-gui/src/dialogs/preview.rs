//! Course Web Preview & Reviewer Feedback Dialog:
//! - Built-in local HTTP interactive review server (open in browser / copy URL)
//! - Reviewer feedback list with checkboxes, mark-handled, and "Send to AI Revision"
//! - Static HTML export & SCP publish
//!
//! Mirrors `tool/gui/src/widgets/course_preview_dialog.py`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use egui::{RichText, ScrollArea, TextEdit};
use tokio::runtime::Runtime;
use turna_course_core::CourseStore;
use turna_media::{
    export_course_preview_site, load_preview_feedback, mark_feedback_handled,
    publish_preview_via_scp, start_local_preview_server, LocalPreviewServerHandle,
    PreviewFeedbackItem,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

pub struct PreviewDialogState {
    pub open: bool,
    pub out_dir: String,
    pub ssh_target: String,
    pub local_port: u16,
    pub server: Option<LocalPreviewServerHandle>,
    pub feedback_items: Vec<PreviewFeedbackItem>,
    pub selected_feedback_ids: BTreeSet<String>,
    pub extra_revision_note: String,
    pub status: Option<(bool, String)>,
}

impl Default for PreviewDialogState {
    fn default() -> Self {
        Self {
            open: false,
            out_dir: String::new(),
            ssh_target: "turna:/var/www/course-preview/".to_string(),
            local_port: 18420,
            server: None,
            feedback_items: Vec::new(),
            selected_feedback_ids: BTreeSet::new(),
            extra_revision_note: String::new(),
            status: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum PreviewDialogAction {
    None,
    RequestAiRevisionFromFeedback {
        section_id: String,
        prompt: String,
        feedback_ids: Vec<String>,
    },
}

impl PreviewDialogState {
    pub fn refresh_feedback(&mut self, store: &CourseStore) {
        if let Some(dir) = &store.course_dir {
            self.feedback_items = load_preview_feedback(dir);
        }
    }
}

pub fn show_preview_dialog(
    ctx: &egui::Context,
    state: &mut PreviewDialogState,
    store: &CourseStore,
    rt: &Runtime,
) -> PreviewDialogAction {
    if !state.open {
        return PreviewDialogAction::None;
    }
    if state.out_dir.is_empty() {
        if let Some(dir) = &store.course_dir {
            state.out_dir = dir.join(".preview_site").display().to_string();
        }
    }

    let mut action = PreviewDialogAction::None;
    let mut open = state.open;
    egui::Window::new("🌐 网页审校预览与反馈修订")
        .open(&mut open)
        .default_size([720.0, 540.0])
        .resizable(true)
        .show(ctx, |ui| {
            // 1. Built-in local interactive HTTP preview server
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(
                    RichText::new("1. 本地审校预览服务（支持浏览器内逐题批注留言）")
                        .strong()
                        .color(BRAND_TEAL),
                );
                ui.horizontal(|ui| {
                    ui.label("端口:");
                    ui.add(egui::DragValue::new(&mut state.local_port).range(1024..=65535));
                    if state.server.is_none() {
                        if ui.button("▶ 启动本地审校服务").clicked() {
                            if let Some(dir) = store.course_dir.clone() {
                                let bundle = store.bundle.clone();
                                let port = state.local_port;
                                match rt.block_on(start_local_preview_server(bundle, dir, port)) {
                                    Ok(handle) => {
                                        let url = handle.url.clone();
                                        state.server = Some(handle);
                                        state.status = Some((true, format!("本地审校服务已启动：{url}")));
                                    }
                                    Err(e) => state.status = Some((false, e)),
                                }
                            }
                        }
                    } else {
                        if ui.button("⏹ 停止服务").clicked() {
                            if let Some(mut s) = state.server.take() {
                                s.stop();
                            }
                            state.status = Some((true, "已停止本地审校预览服务".to_string()));
                        }
                        if let Some(ref srv) = state.server {
                            ui.hyperlink(&srv.url);
                            if ui.small_button("📋 复制链接").clicked() {
                                ui.ctx().copy_text(srv.url.clone());
                                state.status = Some((true, "已复制预览链接到剪贴板".to_string()));
                            }
                        }
                    }
                });
            });

            ui.add_space(6.0);

            // 2. Reviewer feedback list + AI revision trigger
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let pending_cnt = state.feedback_items.iter().filter(|f| !f.handled).count();
                    ui.label(
                        RichText::new(format!("2. 审校反馈留言（未处理 {pending_cnt} / 共 {}）", state.feedback_items.len()))
                            .strong()
                            .color(BRAND_TEAL),
                    );
                    if ui.small_button("🔄 刷新反馈").clicked() {
                        state.refresh_feedback(store);
                    }
                    if ui
                        .add_enabled(
                            !state.selected_feedback_ids.is_empty(),
                            egui::Button::new("✓ 标记选中已处理"),
                        )
                        .clicked()
                    {
                        if let Some(dir) = &store.course_dir {
                            let ids: Vec<String> =
                                state.selected_feedback_ids.iter().cloned().collect();
                            if let Ok(n) = mark_feedback_handled(dir, &ids) {
                                state.status = Some((true, format!("已标记 {n} 条反馈为已处理")));
                                state.selected_feedback_ids.clear();
                                state.refresh_feedback(store);
                            }
                        }
                    }
                });

                if state.feedback_items.is_empty() {
                    ui.weak("暂无审校批注。启动本地服务并在浏览器点击题目后的「💬 批注」即可提交。");
                } else {
                    ScrollArea::vertical()
                        .id_salt("preview_feedback_scroll")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for fb in &state.feedback_items {
                                ui.horizontal(|ui| {
                                    let mut checked = state.selected_feedback_ids.contains(&fb.id);
                                    if ui.checkbox(&mut checked, "").changed() {
                                        if checked {
                                            state.selected_feedback_ids.insert(fb.id.clone());
                                        } else {
                                            state.selected_feedback_ids.remove(&fb.id);
                                        }
                                    }
                                    if fb.handled {
                                        ui.colored_label(SUCCESS_GREEN, "[已处理]");
                                    } else {
                                        ui.colored_label(WARN_AMBER, "[待处理]");
                                    }
                                    ui.monospace(format!("{}/{}", fb.section_id, fb.lesson_id));
                                    ui.strong(&fb.author);
                                    ui.label(&fb.comment);
                                });
                            }
                        });
                }

                ui.horizontal(|ui| {
                    ui.label("补充要求:");
                    ui.add(
                        TextEdit::singleline(&mut state.extra_revision_note)
                            .hint_text("可选：补充给 AI 的修订说明...")
                            .desired_width(300.0),
                    );
                    if ui
                        .add_enabled(
                            !state.selected_feedback_ids.is_empty(),
                            egui::Button::new("✨ 按选中反馈发起 AI 修订"),
                        )
                        .clicked()
                    {
                        let chosen: Vec<&PreviewFeedbackItem> = state
                            .feedback_items
                            .iter()
                            .filter(|f| state.selected_feedback_ids.contains(&f.id))
                            .collect();
                        if let Some(first) = chosen.first() {
                            let mut prompt = String::from("请根据以下审校批注修订本章节内容：\n");
                            for f in &chosen {
                                prompt.push_str(&format!(
                                    "- [课时 {}] {}: {}\n",
                                    f.lesson_id, f.author, f.comment
                                ));
                            }
                            if !state.extra_revision_note.trim().is_empty() {
                                prompt.push_str(&format!(
                                    "\n补充要求：{}\n",
                                    state.extra_revision_note.trim()
                                ));
                            }
                            action = PreviewDialogAction::RequestAiRevisionFromFeedback {
                                section_id: first.section_id.clone(),
                                prompt,
                                feedback_ids: state.selected_feedback_ids.iter().cloned().collect(),
                            };
                        }
                    }
                });
            });

            ui.add_space(6.0);

            // 3. Static HTML export & SCP publish
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(RichText::new("3. 静态 HTML 导出与 SCP 发布").strong().color(BRAND_TEAL));
                ui.horizontal(|ui| {
                    ui.label("本地目录:");
                    ui.add(TextEdit::singleline(&mut state.out_dir).desired_width(340.0));
                    if ui.button("生成静态站").clicked() {
                        match export_course_preview_site(&store.bundle, PathBuf::from(&state.out_dir))
                        {
                            Ok(idx) => {
                                state.status =
                                    Some((true, format!("已生成静态预览站：{}", idx.display())));
                            }
                            Err(e) => state.status = Some((false, format!("生成失败: {e}"))),
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("SCP 目标:");
                    ui.add(TextEdit::singleline(&mut state.ssh_target).desired_width(340.0));
                    if ui.button("🚀 SCP 发布").clicked() {
                        match publish_preview_via_scp(
                            &PathBuf::from(&state.out_dir),
                            &state.ssh_target,
                        ) {
                            Ok(msg) => state.status = Some((true, msg)),
                            Err(e) => state.status = Some((false, e)),
                        }
                    }
                });
            });

            if let Some((ok, msg)) = &state.status {
                ui.add_space(4.0);
                ui.colored_label(if *ok { SUCCESS_GREEN } else { DANGER_RED }, msg);
            }
        });

    state.open = open;
    action
}
