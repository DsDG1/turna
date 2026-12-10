//! Reusable three-color structural Diff confirmation dialog.
//!
//! Mirrors `tool/gui/src/widgets/diff_view.py` (`SectionDiffView`).

use egui::{Color32, RichText, ScrollArea};
use turna_course_core::{DiffKind, StructuralDiffReport};

use crate::theme::{DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

#[derive(Default)]
pub struct DiffViewState {
    pub open: bool,
    pub title: String,
    pub subtitle: String,
    pub report: StructuralDiffReport,
    pub require_removal_confirm: bool,
    pub removal_confirmed: bool,
    pub allow_apply: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffDialogOutcome {
    None,
    Applied,
    Cancelled,
}

impl DiffViewState {
    pub fn open_report(
        &mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        report: StructuralDiffReport,
        allow_apply: bool,
    ) {
        self.title = title.into();
        self.subtitle = subtitle.into();
        self.require_removal_confirm = report.has_removals();
        self.removal_confirmed = false;
        self.report = report;
        self.allow_apply = allow_apply;
        self.open = true;
    }
}

pub fn show_diff_view_dialog(ctx: &egui::Context, state: &mut DiffViewState) -> DiffDialogOutcome {
    if !state.open {
        return DiffDialogOutcome::None;
    }
    let mut outcome = DiffDialogOutcome::None;
    let mut open = state.open;

    egui::Window::new(format!("🔍 {}", state.title))
        .open(&mut open)
        .default_size([720.0, 520.0])
        .resizable(true)
        .show(ctx, |ui| {
            if !state.subtitle.is_empty() {
                ui.label(RichText::new(&state.subtitle).weak());
            }
            ui.horizontal(|ui| {
                ui.colored_label(
                    SUCCESS_GREEN,
                    RichText::new(format!("+ 新增 {}", state.report.added_count())).strong(),
                );
                ui.separator();
                ui.colored_label(
                    WARN_AMBER,
                    RichText::new(format!("~ 修改 {}", state.report.modified_count())).strong(),
                );
                ui.separator();
                ui.colored_label(
                    DANGER_RED,
                    RichText::new(format!("- 删除 {}", state.report.removed_count())).strong(),
                );
            });
            ui.separator();

            if state.report.is_empty() {
                ui.weak("未检测到结构或内容差异。");
            } else {
                // Group entries into a collapsible 2-level category tree matching `SectionDiffView`.
                let mut grouped: std::collections::BTreeMap<String, Vec<&turna_course_core::StructuralDiffEntry>> =
                    std::collections::BTreeMap::new();
                for entry in &state.report.entries {
                    grouped
                        .entry(entry.category.clone())
                        .or_default()
                        .push(entry);
                }
                ScrollArea::vertical()
                    .id_salt("structural_diff_scroll")
                    .max_height(340.0)
                    .show(ui, |ui| {
                        for (cat, entries) in grouped {
                            let added = entries.iter().filter(|e| e.kind == DiffKind::Added).count();
                            let modified = entries.iter().filter(|e| e.kind == DiffKind::Modified).count();
                            let removed = entries.iter().filter(|e| e.kind == DiffKind::Removed).count();
                            let header = format!(
                                "{cat}（共 {} 项：+{added} / ~{modified} / -{removed}）",
                                entries.len()
                            );
                            egui::CollapsingHeader::new(RichText::new(header).strong())
                                .id_salt(format!("diff_cat_{cat}"))
                                .default_open(true)
                                .show(ui, |ui| {
                                    for entry in entries {
                                        let (prefix, color) = match entry.kind {
                                            DiffKind::Added => ("+ 新增", SUCCESS_GREEN),
                                            DiffKind::Modified => ("~ 修改", WARN_AMBER),
                                            DiffKind::Removed => ("- 删除", DANGER_RED),
                                        };
                                        ui.horizontal_wrapped(|ui| {
                                            ui.colored_label(color, RichText::new(prefix).strong());
                                            ui.strong(&entry.label);
                                            ui.label(
                                                RichText::new(&entry.id)
                                                    .monospace()
                                                    .color(Color32::from_gray(150)),
                                            );
                                            ui.weak(&entry.detail);
                                        });
                                    }
                                });
                        }
                    });
            }

            ui.separator();
            if state.allow_apply && state.require_removal_confirm {
                ui.checkbox(
                    &mut state.removal_confirmed,
                    RichText::new("我已知晓上述删除项，确认应用此结构变更").color(DANGER_RED),
                );
            }

            ui.horizontal(|ui| {
                if state.allow_apply {
                    let can_apply = !state.require_removal_confirm || state.removal_confirmed;
                    if ui
                        .add_enabled(can_apply, egui::Button::new("✅ 应用修改"))
                        .clicked()
                    {
                        outcome = DiffDialogOutcome::Applied;
                    }
                }
                if ui.button("取消").clicked() {
                    outcome = DiffDialogOutcome::Cancelled;
                }
            });
        });

    if !open && outcome == DiffDialogOutcome::None {
        outcome = DiffDialogOutcome::Cancelled;
    }
    if outcome != DiffDialogOutcome::None {
        state.open = false;
    } else {
        state.open = open;
    }
    outcome
}
