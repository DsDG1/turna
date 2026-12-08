//! Static Web Preview exporter & SSH publisher dialog.
//!
//! Mirrors `tool/gui/src/widgets/course_preview_dialog.py`.

use std::path::PathBuf;

use egui::{Context, TextEdit};
use turna_course_core::CourseStore;
use turna_media::{export_course_preview_site, publish_preview_via_scp};

use crate::theme::{DANGER_RED, SUCCESS_GREEN};

pub struct PreviewDialogState {
    pub open: bool,
    pub output_dir: String,
    pub ssh_target: String,
    pub status: Option<(String, bool)>,
}

impl Default for PreviewDialogState {
    fn default() -> Self {
        Self {
            open: false,
            output_dir: String::new(),
            ssh_target: "turna:/var/www/course-preview/".to_string(),
            status: None,
        }
    }
}

pub fn show_preview_dialog(
    ctx: &Context,
    state: &mut PreviewDialogState,
    store: &CourseStore,
) {
    if !state.open {
        return;
    }
    let mut open = state.open;

    egui::Window::new("🌐 网页预览与发布")
        .open(&mut open)
        .resizable(false)
        .default_width(500.0)
        .show(ctx, |ui| {
            ui.label("将当前课程渲染为静态 HTML 题目审校页，支持本地打开或经 scp 发布至预览服务器。");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("本地输出目录:");
                ui.add(TextEdit::singleline(&mut state.output_dir).desired_width(260.0));
                if ui.button("选择...").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        state.output_dir = dir.display().to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("SSH 发布目标:");
                ui.add(TextEdit::singleline(&mut state.ssh_target).desired_width(260.0));
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("📄 生成静态预览站").clicked() {
                    let out_dir = if state.output_dir.trim().is_empty() {
                        std::env::temp_dir().join("turna_course_preview")
                    } else {
                        PathBuf::from(state.output_dir.trim())
                    };
                    match export_course_preview_site(&store.bundle, &out_dir) {
                        Ok(idx) => {
                            state.output_dir = out_dir.display().to_string();
                            state.status = Some((format!("已生成预览站: {}", idx.display()), false));
                        }
                        Err(e) => {
                            state.status = Some((format!("生成失败: {e}"), true));
                        }
                    }
                }
                if ui.button("🚀 经 scp 发布至远端").clicked() {
                    let out_dir = PathBuf::from(state.output_dir.trim());
                    if !out_dir.is_dir() {
                        state.status = Some(("请先生成静态预览站".to_string(), true));
                    } else {
                        match publish_preview_via_scp(&out_dir, state.ssh_target.trim()) {
                            Ok(msg) => state.status = Some((msg, false)),
                            Err(err) => state.status = Some((err, true)),
                        }
                    }
                }
            });

            if let Some((msg, is_err)) = &state.status {
                ui.add_space(6.0);
                ui.colored_label(if *is_err { DANGER_RED } else { SUCCESS_GREEN }, msg);
            }
        });

    state.open = open;
}
