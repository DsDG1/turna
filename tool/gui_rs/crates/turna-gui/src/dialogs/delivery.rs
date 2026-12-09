//! Finalization & Delivery Dialog:
//! 1. Full 6-scope content Diff (sections/units/lessons/vocab/expressions/grammar)
//! 2. Media hard-gate check + one-click Manifest Editor launch
//! 3. Confirm Finalization (version bump + native validation gate + atomic save + rollback on failure)
//! 4. App Handoff (builtin course registration in manifest.json + standalone `.turnapack` export)
//!
//! Mirrors `tool/gui/src/widgets/publish_dialog.py` & `application/delivery_service.py`.

use egui::{RichText, ScrollArea, TextEdit};
use turna_course_core::{CourseStore, NativeCourseValidator};
use turna_media::{
    audit_delivery_media_gate, compute_content_diff, deliver_builtin_course, deliver_turnapack,
    finalize_course_with_bump, render_delivery_report_md, ContentDiffSummary, MediaGateReport,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

pub struct DeliveryDialogState {
    pub open: bool,
    pub diff: ContentDiffSummary,
    pub media_report: MediaGateReport,
    pub scanned: bool,
    pub bump_version: bool,
    pub display_name: String,
    pub pack_license: String,
    pub status_msg: Option<(bool, String)>,
}

impl Default for DeliveryDialogState {
    fn default() -> Self {
        Self {
            open: false,
            diff: ContentDiffSummary::default(),
            media_report: MediaGateReport::default(),
            scanned: false,
            bump_version: true,
            display_name: String::new(),
            pack_license: "CC-BY-SA-4.0".to_string(),
            status_msg: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryDialogAction {
    None,
    OpenManifestEditor,
}

impl DeliveryDialogState {
    pub fn run_check(&mut self, store: &CourseStore) {
        self.refresh(store);
    }

    pub fn refresh(&mut self, store: &CourseStore) {
        let Some(dir) = &store.course_dir else {
            return;
        };
        let baseline = turna_course_core::load_course(dir).unwrap_or_else(|_| store.bundle.clone());
        self.diff = compute_content_diff(&baseline, &store.bundle);
        self.media_report = audit_delivery_media_gate(&store.bundle, dir);
        if self.display_name.is_empty() {
            self.display_name = store.bundle.index.language.clone();
        }
        self.scanned = true;
    }
}

pub fn show_delivery_dialog(
    ctx: &egui::Context,
    state: &mut DeliveryDialogState,
    store: &mut CourseStore,
) -> DeliveryDialogAction {
    if !state.open {
        return DeliveryDialogAction::None;
    }
    if !state.scanned {
        state.refresh(store);
    }

    let mut action = DeliveryDialogAction::None;
    let mut open = state.open;
    egui::Window::new("📦 定稿检查、确认与交付 (Finalization & Handoff)")
        .open(&mut open)
        .default_size([740.0, 580.0])
        .resizable(true)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("🔄 重新扫描 Diff 与媒体清单").clicked() {
                    state.refresh(store);
                    state.status_msg = None;
                }
                if ui.button("🖼 编辑媒体/音频清单...").clicked() {
                    action = DeliveryDialogAction::OpenManifestEditor;
                }
                if ui.button("📄 导出 Markdown 报告").clicked() {
                    let md = render_delivery_report_md(
                        &store.bundle.index.language,
                        &state.diff,
                        &state.media_report,
                    );
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("delivery_report.md")
                        .add_filter("Markdown", &["md"])
                        .save_file()
                    {
                        match std::fs::write(&path, md) {
                            Ok(()) => {
                                state.status_msg = Some((true, format!("已导出报告：{}", path.display())));
                            }
                            Err(e) => {
                                state.status_msg = Some((false, format!("导出失败: {e}")));
                            }
                        }
                    }
                }
            });
            if let Some((ok, msg)) = &state.status_msg {
                ui.colored_label(if *ok { SUCCESS_GREEN } else { DANGER_RED }, msg);
            }
            ui.separator();

            // 1. Full 6-scope content diff
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(RichText::new("1. 全域内容 Diff（工作副本 vs 磁盘基线）").strong().color(BRAND_TEAL));
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("章节变动：{}", state.diff.sections_changed));
                    ui.separator();
                    ui.label(format!("单元变动：{}", state.diff.units_changed));
                    ui.separator();
                    ui.colored_label(SUCCESS_GREEN, format!("+ 新增课时 {}", state.diff.added_lessons.len()));
                    ui.colored_label(WARN_AMBER, format!("~ 变更课时 {}", state.diff.changed_lessons.len()));
                    ui.colored_label(DANGER_RED, format!("- 删除课时 {}", state.diff.removed_lessons.len()));
                });
                ui.weak(format!(
                    "词汇 +{} / -{} / ~{}  |  表达 +{} / -{} / ~{}  |  语法 +{} / -{} / ~{}",
                    state.diff.vocab_added,
                    state.diff.vocab_removed,
                    state.diff.vocab_changed,
                    state.diff.expressions_added,
                    state.diff.expressions_removed,
                    state.diff.expressions_changed,
                    state.diff.grammar_added,
                    state.diff.grammar_removed,
                    state.diff.grammar_changed,
                ));
            });

            ui.add_space(6.0);

            // 2. Media hard gate
            let passed = state.media_report.passed();
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("2. 媒体清单硬门").strong().color(BRAND_TEAL));
                    if passed {
                        ui.colored_label(SUCCESS_GREEN, RichText::new("✅ 通过").strong());
                    } else {
                        ui.colored_label(
                            DANGER_RED,
                            RichText::new(format!(
                                "❌ 阻断（{} 项未满足要求）",
                                state.media_report.blocking_issues.len()
                            ))
                            .strong(),
                        );
                    }
                    ui.weak(format!(
                        "（引用图片 {}，音频 {}）",
                        state.media_report.total_images, state.media_report.total_audios
                    ));
                });

                if !state.media_report.blocking_issues.is_empty() {
                    ScrollArea::vertical()
                        .id_salt("delivery_media_issues")
                        .max_height(130.0)
                        .show(ui, |ui| {
                            for iss in &state.media_report.blocking_issues {
                                ui.horizontal(|ui| {
                                    ui.colored_label(DANGER_RED, format!("[{}/{}]", iss.kind, iss.reason));
                                    ui.monospace(&iss.asset);
                                    ui.label(&iss.detail);
                                });
                            }
                        });
                }
            });

            ui.add_space(6.0);

            // 3. Confirm finalization (version bump + validate + atomic save)
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(RichText::new("3. 确认定稿与版本号 Bump").strong().color(BRAND_TEAL));
                let cur_ver = store.bundle.index.version;
                let next_ver = cur_ver.saturating_add(1);
                ui.horizontal(|ui| {
                    ui.checkbox(
                        &mut state.bump_version,
                        format!("定稿时自动递增 index.json 版本号（v{cur_ver} → v{next_ver}）"),
                    );
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(passed, egui::Button::new("✅ 确认定稿（校验并原子保存）"))
                        .on_disabled_hover_text("请先解决上方媒体硬门阻断项")
                        .clicked()
                    {
                        let validator = NativeCourseValidator;
                        let res = finalize_course_with_bump(store, &validator, state.bump_version);
                        if res.ok {
                            state.refresh(store);
                            state.status_msg = Some((
                                true,
                                format!("定稿成功！当前版本 v{}（{}）", store.bundle.index.version, res.message),
                            ));
                        } else {
                            state.status_msg = Some((
                                false,
                                format!("定稿失败，版本号与内容已回滚：{}", res.message),
                            ));
                        }
                    }
                });
            });

            ui.add_space(6.0);

            // 4. App Handoff (Builtin registration + .turnapack export)
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(RichText::new("4. 交给 App（内置课登记 / .turnapack 导出）").strong().color(BRAND_TEAL));
                ui.horizontal(|ui| {
                    ui.label("展示名:");
                    ui.add(TextEdit::singleline(&mut state.display_name).desired_width(140.0));
                    ui.label("许可证:");
                    ui.add(TextEdit::singleline(&mut state.pack_license).desired_width(140.0));
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(passed, egui::Button::new("📱 登记为内置课 (assets/courses/manifest.json)"))
                        .clicked()
                    {
                        if let Some(dir) = &store.course_dir {
                            match deliver_builtin_course(
                                dir,
                                &store.bundle.index.language,
                                &state.display_name,
                            ) {
                                Ok(msg) => state.status_msg = Some((true, msg)),
                                Err(e) => state.status_msg = Some((false, e)),
                            }
                        }
                    }
                    if ui
                        .add_enabled(passed, egui::Button::new("📦 导出 .turnapack 压缩包..."))
                        .clicked()
                    {
                        if let Some(dir) = &store.course_dir {
                            let fname = format!("{}.turnapack", store.bundle.index.language);
                            if let Some(out) = rfd::FileDialog::new()
                                .set_file_name(&fname)
                                .add_filter("Turna Course Pack", &["turnapack", "zip"])
                                .save_file()
                            {
                                match deliver_turnapack(&store.bundle, dir, &out, &state.pack_license) {
                                    Ok(msg) => state.status_msg = Some((true, msg)),
                                    Err(e) => state.status_msg = Some((false, e)),
                                }
                            }
                        }
                    }
                });
            });
        });

    state.open = open;
    action
}
