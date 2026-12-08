//! Finalization & Delivery Check modal dialog (Content Diff + Media Hard Gate + Markdown report).
//!
//! Mirrors `tool/gui/src/widgets/publish_dialog.py`.

use egui::{Context, RichText, ScrollArea};
use turna_course_core::{load_course, CourseStore};
use turna_media::{
    audit_delivery_media_gate, compute_content_diff, render_delivery_report_md,
    ContentDiffSummary, MediaGateReport,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

#[derive(Default)]
pub struct DeliveryDialogState {
    pub open: bool,
    pub diff: Option<ContentDiffSummary>,
    pub media: Option<MediaGateReport>,
    pub notice: Option<String>,
}

impl DeliveryDialogState {
    pub fn run_check(&mut self, store: &CourseStore) {
        let Some(dir) = &store.course_dir else {
            self.notice = Some("未加载课程目录".to_string());
            return;
        };
        let baseline = load_course(dir).unwrap_or_default();
        self.diff = Some(compute_content_diff(&baseline, &store.bundle));
        self.media = Some(audit_delivery_media_gate(&store.bundle, dir));
        self.notice = None;
    }
}

pub fn show_delivery_dialog(
    ctx: &Context,
    state: &mut DeliveryDialogState,
    store: &CourseStore,
) {
    if !state.open {
        return;
    }
    let mut open = state.open;

    egui::Window::new("🚀 定稿与媒体硬门检查")
        .open(&mut open)
        .resizable(true)
        .default_size([680.0, 500.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("🔄 重新扫描 Diff 与媒体清单").clicked() {
                    state.run_check(store);
                }
                if let (Some(diff), Some(media)) = (&state.diff, &state.media) {
                    if ui.button("📄 导出 Markdown 定稿报告").clicked() {
                        let md = render_delivery_report_md(&store.bundle.index.language, diff, media);
                        if let Some(path) = rfd::FileDialog::new()
                            .set_file_name("delivery_report.md")
                            .add_filter("Markdown", &["md"])
                            .save_file()
                        {
                            match std::fs::write(&path, md) {
                                Ok(()) => {
                                    state.notice =
                                        Some(format!("已导出报告至 {}", path.display()));
                                }
                                Err(e) => {
                                    state.notice = Some(format!("导出失败: {e}"));
                                }
                            }
                        }
                    }
                }
            });
            if let Some(n) = &state.notice {
                ui.colored_label(BRAND_TEAL, n);
            }
            ui.separator();

            let (Some(diff), Some(media)) = (&state.diff, &state.media) else {
                ui.weak("点击上方按钮开始检查同 ID 内容 Diff 与媒体清单硬门。");
                return;
            };

            if media.passed() {
                ui.colored_label(
                    SUCCESS_GREEN,
                    RichText::new("✅ 媒体硬门通过：所有当前引用媒体均存在且已审校，可定稿 / 交给 App。")
                        .strong(),
                );
            } else {
                ui.colored_label(
                    DANGER_RED,
                    RichText::new(format!(
                        "❌ 媒体硬门阻断：{} 项引用媒体缺失、未登记或待人工审校（普通 Ctrl+S 保存不受影响）。",
                        media.blocking_issues.len()
                    ))
                    .strong(),
                );
            }

            ui.add_space(6.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(RichText::new("1. 同 ID 内容 Diff (相对磁盘基线)").strong().color(BRAND_TEAL));
                ui.label(format!(
                    "课时：新增 {} · 删除 {} · 正文变化 {} · 未变化 {}",
                    diff.added_lessons.len(),
                    diff.removed_lessons.len(),
                    diff.changed_lessons.len(),
                    diff.unchanged_lessons
                ));
                ui.label(format!(
                    "词汇：新增 {} · 删除 {} · 变化 {}",
                    diff.vocab_added, diff.vocab_removed, diff.vocab_changed
                ));
            });

            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "2. 媒体硬门明细（引用图片 {} · 引用音频 {}）",
                    media.total_images, media.total_audios
                ))
                .strong(),
            );
            ScrollArea::vertical()
                .max_height(240.0)
                .id_salt("delivery_media_scroll")
                .show(ui, |ui| {
                    if media.blocking_issues.is_empty() {
                        ui.colored_label(SUCCESS_GREEN, "✓ 无阻断项");
                    } else {
                        for iss in &media.blocking_issues {
                            ui.horizontal(|ui| {
                                ui.colored_label(DANGER_RED, format!("[{}·{}]", iss.kind, iss.reason));
                                ui.monospace(&iss.asset);
                                ui.label(&iss.detail);
                            });
                        }
                    }
                    if !media.unused_manifest_entries.is_empty() {
                        ui.add_space(6.0);
                        ui.colored_label(
                            WARN_AMBER,
                            format!(
                                "提示：{} 条未使用的旧清单条目（不阻断定稿）",
                                media.unused_manifest_entries.len()
                            ),
                        );
                    }
                });
        });

    state.open = open;
}
