//! Finalization & Delivery Dialog:
//! 1. Full 6-scope content Diff (sections/units/lessons/vocab/expressions/grammar)
//! 2. Pre-finalize & pre-handoff course validation gate
//! 3. Media hard-gate check + unused manifest entries + one-click Manifest Editor launch
//! 4. Confirm Finalization (index + expressions version bump + atomic save + rollback on failure)
//! 5. App Handoff (builtin registration in `manifest.json` + `pubspec.yaml`, or `.turnapack` v1/v2)
//!
//! Mirrors `retired-python-gui/src/widgets/publish_dialog.py` & `application/delivery_service.py`.

use std::path::PathBuf;
use std::sync::mpsc;

use egui::{RichText, ScrollArea, TextEdit};
use turna_course_core::{
    humanize_problem, CourseStore, NativeCourseValidator, Problem, ProblemLevel,
};
use turna_media::{
    audit_delivery_media_gate, compute_content_diff, deliver_builtin_course,
    deliver_turnapack_with_options, finalize_course_delivery, render_delivery_report_md_with_meta,
    ContentDiffSummary, FinalizeDeliveryOptions, MediaGateReport, TurnapackOptions,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

#[allow(clippy::large_enum_variant)]
enum DeliveryBgEvent {
    Refreshed {
        diff: ContentDiffSummary,
        media_report: MediaGateReport,
        problems: Vec<Problem>,
        error_count: usize,
        warning_count: usize,
    },
    HandoffDone {
        reload_course: bool,
        result: Result<String, String>,
    },
    Failed(String),
}

pub struct DeliveryDialogState {
    pub open: bool,
    pub diff: ContentDiffSummary,
    pub media_report: MediaGateReport,
    pub validation_problems: Vec<Problem>,
    pub validation_errors: usize,
    pub validation_warnings: usize,
    pub scanned: bool,
    pub busy: bool,
    pub bump_version: bool,
    pub teacher_mode: bool,
    pub publish_brief: String,
    pub display_name: String,
    pub pack_license: String,
    pub status_msg: Option<(bool, String)>,
    pub pending_reload_course: bool,
    rx: Option<mpsc::Receiver<DeliveryBgEvent>>,
}

impl Default for DeliveryDialogState {
    fn default() -> Self {
        Self {
            open: false,
            diff: ContentDiffSummary::default(),
            media_report: MediaGateReport::default(),
            validation_problems: Vec::new(),
            validation_errors: 0,
            validation_warnings: 0,
            scanned: false,
            busy: false,
            // Canonical Turna policy: finalization saves without assigning OTA version by default.
            bump_version: false,
            teacher_mode: false,
            publish_brief: String::new(),
            display_name: String::new(),
            pack_license: "CC-BY-SA-4.0".to_string(),
            status_msg: None,
            pending_reload_course: false,
            rx: None,
        }
    }
}

impl DeliveryDialogState {
    pub fn reset_for_course_switch(&mut self) {
        self.scanned = false;
        self.busy = false;
        self.rx = None;
        self.display_name.clear();
        self.publish_brief.clear();
        self.status_msg = None;
        self.validation_problems.clear();
        self.validation_errors = 0;
        self.validation_warnings = 0;
        self.pending_reload_course = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryDialogAction {
    None,
    OpenManifestEditor,
}

impl DeliveryDialogState {
    pub fn run_check(&mut self, store: &CourseStore) {
        self.refresh_async(store);
    }

    pub fn refresh_async(&mut self, store: &CourseStore) {
        let Some(dir) = store.course_dir.clone() else {
            return;
        };
        if self.display_name.is_empty() {
            self.display_name = store
                .bundle
                .index
                .extra
                .get("displayName")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| store.bundle.index.language.clone());
        }
        let bundle = store.bundle.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;
        self.scanned = true;
        std::thread::spawn(move || {
            let ev = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let baseline =
                    turna_course_core::load_course(&dir).unwrap_or_else(|_| bundle.clone());
                let diff = compute_content_diff(&baseline, &bundle);
                let media_report = audit_delivery_media_gate(&bundle, &dir);
                let validator = NativeCourseValidator;
                let val_res = validator.validate_bundle(&bundle);
                let lint_probs = validator.lint_bundle_with_dir(&bundle, Some(dir.as_path()));
                let mut problems = val_res.problems;
                problems.extend(lint_probs);
                let error_count = problems
                    .iter()
                    .filter(|p| p.level == ProblemLevel::Error)
                    .count();
                let warning_count = problems
                    .iter()
                    .filter(|p| p.level == ProblemLevel::Warning)
                    .count();
                DeliveryBgEvent::Refreshed {
                    diff,
                    media_report,
                    problems,
                    error_count,
                    warning_count,
                }
            }))
            .unwrap_or_else(|_| {
                DeliveryBgEvent::Failed("定稿检查后台任务发生内部错误".to_string())
            });
            let _ = tx.send(ev);
        });
    }

    fn poll(&mut self) {
        let mut clear = false;
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(DeliveryBgEvent::Refreshed {
                        diff,
                        media_report,
                        problems,
                        error_count,
                        warning_count,
                    }) => {
                        self.diff = diff;
                        self.media_report = media_report;
                        self.validation_problems = problems;
                        self.validation_errors = error_count;
                        self.validation_warnings = warning_count;
                        self.busy = false;
                        clear = true;
                    }
                    Ok(DeliveryBgEvent::HandoffDone {
                        reload_course,
                        result,
                    }) => {
                        self.busy = false;
                        clear = true;
                        match result {
                            Ok(msg) => {
                                self.status_msg = Some((true, msg));
                                if reload_course {
                                    self.pending_reload_course = true;
                                }
                            }
                            Err(e) => self.status_msg = Some((false, e)),
                        }
                    }
                    Ok(DeliveryBgEvent::Failed(msg)) => {
                        self.busy = false;
                        clear = true;
                        self.status_msg = Some((false, msg));
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if self.busy {
                            self.busy = false;
                            self.status_msg =
                                Some((false, "定稿检查后台任务异常中断".to_string()));
                        }
                        clear = true;
                        break;
                    }
                }
            }
        }
        if clear {
            self.rx = None;
        }
    }
}

pub fn show_delivery_dialog(
    ctx: &egui::Context,
    state: &mut DeliveryDialogState,
    store: &mut CourseStore,
) -> DeliveryDialogAction {
    state.poll();
    if state.busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    if !state.open {
        return DeliveryDialogAction::None;
    }
    if !state.scanned {
        state.refresh_async(store);
    }

    let mut action = DeliveryDialogAction::None;
    let mut open = state.open;
    crate::ui_kit::responsive_window("定稿检查、确认与交付", ctx, [780.0, 640.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !state.busy,
                        egui::Button::new("重新扫描 Diff、校验与媒体清单"),
                    )
                    .clicked()
                {
                    state.status_msg = None;
                    state.refresh_async(store);
                }
                if crate::ui_kit::secondary_button(
                    ui,
                    Some(crate::icons::Icon::Image),
                    "编辑媒体/音频清单...",
                )
                .clicked()
                {
                    action = DeliveryDialogAction::OpenManifestEditor;
                }
                if crate::ui_kit::secondary_button(
                    ui,
                    Some(crate::icons::Icon::Download),
                    "导出 Markdown 报告",
                )
                .clicked()
                {
                    let md = render_delivery_report_md_with_meta(
                        &store.bundle.index.language,
                        Some(store.bundle.index.version),
                        Some((state.validation_errors, state.validation_warnings)),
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
                                state.status_msg =
                                    Some((true, format!("已导出报告：{}", path.display())));
                            }
                            Err(e) => {
                                state.status_msg = Some((false, format!("导出失败: {e}")));
                            }
                        }
                    }
                }
                if state.busy {
                    ui.spinner();
                    ui.weak("后台处理中...");
                }
            });
            if let Some((ok, msg)) = &state.status_msg {
                ui.colored_label(if *ok { SUCCESS_GREEN } else { DANGER_RED }, msg);
            }
            ui.separator();

            ScrollArea::vertical()
                .id_salt("delivery_main_scroll")
                .show(ui, |ui| {
                    // 1. Full 6-scope content diff
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.label(
                            RichText::new("1. 全域内容 Diff（工作副本 vs 磁盘基线）")
                                .strong()
                                .color(BRAND_TEAL),
                        );
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!(
                                "章节 +{} / -{} / ~{}",
                                state.diff.sections_added,
                                state.diff.sections_removed,
                                state.diff.sections_changed
                            ));
                            ui.separator();
                            ui.label(format!(
                                "单元 +{} / -{} / ~{}",
                                state.diff.units_added,
                                state.diff.units_removed,
                                state.diff.units_changed
                            ));
                            ui.separator();
                            ui.colored_label(
                                SUCCESS_GREEN,
                                format!("+ 新增课时 {}", state.diff.added_lessons.len()),
                            );
                            ui.colored_label(
                                WARN_AMBER,
                                format!("~ 变更课时 {}", state.diff.changed_lessons.len()),
                            );
                            ui.colored_label(
                                DANGER_RED,
                                format!("- 删除课时 {}", state.diff.removed_lessons.len()),
                            );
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

                    // 2. Course Validation Gate
                    let val_ok = state.validation_errors == 0;
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("2. 课程校验门禁").strong().color(BRAND_TEAL));
                            if val_ok {
                                ui.colored_label(
                                    SUCCESS_GREEN,
                                    RichText::new(format!(
                                        "✅ 0 错误（{} 条警告）",
                                        state.validation_warnings
                                    ))
                                    .strong(),
                                );
                            } else {
                                ui.colored_label(
                                    DANGER_RED,
                                    RichText::new(format!(
                                        "❌ 阻断：{} 个错误，{} 条警告",
                                        state.validation_errors, state.validation_warnings
                                    ))
                                    .strong(),
                                );
                            }
                        });
                        if !val_ok {
                            for prob in state
                                .validation_problems
                                .iter()
                                .filter(|p| p.level == ProblemLevel::Error)
                                .take(8)
                            {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(DANGER_RED, "•");
                                    ui.monospace(&prob.path);
                                    ui.label(&prob.message);
                                });
                            }
                        }
                    });

                    ui.add_space(6.0);

                    // 3. Media hard gate
                    let media_passed = state.media_report.passed();
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("3. 媒体清单硬门").strong().color(BRAND_TEAL));
                            if media_passed {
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
                            let total_issues = state.media_report.blocking_issues.len();
                            ScrollArea::vertical()
                                .id_salt("delivery_media_issues")
                                .max_height(120.0)
                                .show_rows(ui, 22.0, total_issues, |ui, row_range| {
                                    let start = row_range.start.min(total_issues);
                                    let end = row_range.end.min(total_issues);
                                    for idx in start..end {
                                        let iss = &state.media_report.blocking_issues[idx];
                                        ui.push_id(idx, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.colored_label(
                                                    DANGER_RED,
                                                    format!("[{}/{}]", iss.kind, iss.reason),
                                                );
                                                ui.monospace(&iss.asset);
                                                ui.add(egui::Label::new(&iss.detail).truncate())
                                                    .on_hover_text(&iss.detail);
                                            });
                                        });
                                    }
                                });
                        }
                        if !state.media_report.unused_manifest_entries.is_empty() {
                            egui::CollapsingHeader::new(format!(
                                "未使用清单条目（{} 条，仅提醒不阻断）",
                                state.media_report.unused_manifest_entries.len()
                            ))
                            .id_salt("delivery_unused_manifest")
                            .show(ui, |ui| {
                                for u in state.media_report.unused_manifest_entries.iter().take(20) {
                                    ui.monospace(u);
                                }
                            });
                        }
                    });

                    ui.add_space(6.0);

                    // 4. Confirm finalization
                    let gate_passed = media_passed && val_ok && !state.busy;
                    if !state.publish_brief.is_empty() {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.label(RichText::new("📋 定稿摘要 (PublishBrief)").strong().color(BRAND_TEAL));
                            ui.label(RichText::new(&state.publish_brief).small());
                        });
                        ui.add_space(6.0);
                    }
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut state.teacher_mode, "🎓 教师友好视图（人话错误提示）");
                    });
                    if state.teacher_mode && !state.validation_problems.is_empty() {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.label(RichText::new("通俗化校验提示:").strong());
                            for p in state.validation_problems.iter().take(12) {
                                ui.label(format!("• {}", humanize_problem(p)));
                            }
                        });
                        ui.add_space(4.0);
                    }
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.label(
                            RichText::new("4. 确认定稿（默认不分配 OTA 版本）")
                                .strong()
                                .color(BRAND_TEAL),
                        );
                        let cur_ver = store.bundle.index.version;
                        let next_ver = cur_ver.saturating_add(1);
                        let expr_note = if state.diff.vocab_or_expressions_changed() {
                            format!(
                                "，并同步递增 expressionsVersion (v{} → v{})",
                                store.bundle.expressions_version,
                                store.bundle.expressions_version.saturating_add(1)
                            )
                        } else {
                            String::new()
                        };
                        ui.checkbox(
                            &mut state.bump_version,
                            format!("额外递增本地 index.json 版本号（v{cur_ver} → v{next_ver}，对外版本通常由发布工具分配）{expr_note}"),
                        );
                        if ui
                            .add_enabled(
                                gate_passed,
                                egui::Button::new("✅ 确认定稿（校验并原子保存）"),
                            )
                            .on_disabled_hover_text("请先解决上方课程校验错误或媒体硬门阻断项")
                            .clicked()
                        {
                            let validator = NativeCourseValidator;
                            let opts = FinalizeDeliveryOptions {
                                bump_version: state.bump_version,
                            };
                            let res = finalize_course_delivery(store, &validator, &opts);
                            if res.ok {
                                state.status_msg = Some((
                                    true,
                                    format!(
                                        "定稿成功！当前版本 v{}（{}）",
                                        store.bundle.index.version, res.message
                                    ),
                                ));
                                state.refresh_async(store);
                            } else {
                                state.status_msg = Some((
                                    false,
                                    format!("定稿失败，版本号已还原且当前编辑已保留：{}", res.message),
                                ));
                            }
                        }
                    });

                    ui.add_space(6.0);

                    // 5. App Handoff (Builtin registration + .turnapack v1/v2 export)
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.label(
                            RichText::new("5. 交给 App（内置课登记 / .turnapack v1/v2 导出）")
                                .strong()
                                .color(BRAND_TEAL),
                        );
                        ui.horizontal(|ui| {
                            ui.label("展示名:");
                            ui.add(
                                TextEdit::singleline(&mut state.display_name).desired_width(150.0),
                            );
                            ui.label("许可证:");
                            ui.add(
                                TextEdit::singleline(&mut state.pack_license).desired_width(150.0),
                            );
                        });
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    gate_passed,
                                    egui::Button::new(
                                        "📱 登记为内置课 (manifest.json + pubspec.yaml)",
                                    ),
                                )
                                .clicked()
                            {
                                // Save in-memory changes (including displayName) BEFORE builtin registration!
                                if !state.display_name.trim().is_empty() {
                                    store.bundle.index.extra.insert(
                                        "displayName".to_string(),
                                        serde_json::Value::String(state.display_name.trim().to_string()),
                                    );
                                }
                                let save_res = store.save_with_validator(&NativeCourseValidator);
                                if !save_res.ok {
                                    state.status_msg = Some((
                                        false,
                                        format!("登记前保存失败，已中止：{}", save_res.message),
                                    ));
                                } else if let Some(dir) = store.course_dir.clone() {
                                    let lang = store.bundle.index.language.clone();
                                    let name = state.display_name.clone();
                                    let (tx, rx) = mpsc::channel();
                                    state.rx = Some(rx);
                                    state.busy = true;
                                    std::thread::spawn(move || {
                                        let result = std::panic::catch_unwind(
                                            std::panic::AssertUnwindSafe(|| {
                                                deliver_builtin_course(&dir, &lang, &name)
                                            }),
                                        )
                                        .unwrap_or_else(|_| {
                                            Err("登记内置课后台任务发生内部错误".to_string())
                                        });
                                        let _ = tx.send(DeliveryBgEvent::HandoffDone {
                                            reload_course: true,
                                            result,
                                        });
                                    });
                                }
                            }
                            if ui
                                .add_enabled(
                                    gate_passed,
                                    egui::Button::new("📦 导出 .turnapack 课程包..."),
                                )
                                .clicked()
                            {
                                if let Some(dir) = store.course_dir.clone() {
                                    let fname =
                                        format!("{}.turnapack", store.bundle.index.language);
                                    if let Some(out) = rfd::FileDialog::new()
                                        .set_file_name(&fname)
                                        .add_filter("Turna Course Pack", &["turnapack"])
                                        .save_file()
                                    {
                                        let bundle = store.bundle.clone();
                                        let lic = state.pack_license.clone();
                                        let dname = state.display_name.trim().to_string();
                                        let out_path: PathBuf = out;
                                        let (tx, rx) = mpsc::channel();
                                        state.rx = Some(rx);
                                        state.busy = true;
                                        std::thread::spawn(move || {
                                            let result = std::panic::catch_unwind(
                                                std::panic::AssertUnwindSafe(|| {
                                                    let mut opts =
                                                        TurnapackOptions::for_course(&dir);
                                                    let lic_trimmed = lic.trim();
                                                    opts.license = if lic_trimmed.is_empty() {
                                                        None
                                                    } else {
                                                        Some(lic_trimmed.to_string())
                                                    };
                                                    opts.display_name = if dname.is_empty() {
                                                        None
                                                    } else {
                                                        Some(dname)
                                                    };
                                                    deliver_turnapack_with_options(
                                                        &bundle,
                                                        &dir,
                                                        &out_path,
                                                        &opts,
                                                    )
                                                }),
                                            )
                                            .unwrap_or_else(|_| {
                                                Err("导出课程包后台任务发生内部错误".to_string())
                                            });
                                            let _ = tx.send(DeliveryBgEvent::HandoffDone {
                                                reload_course: false,
                                                result,
                                            });
                                        });
                                    }
                                }
                            }
                        });
                    });
                });
        });

    state.open = open;
    action
}
