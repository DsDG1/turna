//! Reusable three-color structural Diff confirmation dialog.
//!
//! Mirrors the retired Python editor (`SectionDiffView`).

use std::collections::{BTreeMap, BTreeSet};

use egui::{RichText, ScrollArea};
use turna_course_core::{DiffKind, StructuralDiffReport};

use crate::theme::palette;
use crate::ui_kit::{
    flexible_scroll_height, primary_button, responsive_window, secondary_button, soft_badge,
};

struct DiffCategoryGroup {
    category: String,
    header: String,
    entry_indices: Vec<usize>,
}

enum DiffVisibleRow {
    CategoryHeader(usize),
    Entry(usize),
}

#[derive(Default)]
pub struct DiffViewState {
    pub open: bool,
    pub title: String,
    pub subtitle: String,
    pub report: StructuralDiffReport,
    pub require_removal_confirm: bool,
    pub removal_confirmed: bool,
    pub allow_apply: bool,
    added_count: usize,
    modified_count: usize,
    removed_count: usize,
    grouped_categories: Vec<DiffCategoryGroup>,
    collapsed_categories: BTreeSet<String>,
    visible_rows: Vec<DiffVisibleRow>,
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
        self.collapsed_categories.clear();
        self.rebuild_groups_from_report();
        self.open = true;
    }

    fn rebuild_groups_from_report(&mut self) {
        let mut added_total = 0usize;
        let mut modified_total = 0usize;
        let mut removed_total = 0usize;
        let mut grouped: BTreeMap<String, (Vec<usize>, usize, usize, usize)> = BTreeMap::new();

        for (idx, entry) in self.report.entries.iter().enumerate() {
            let bucket = grouped
                .entry(entry.category.clone())
                .or_insert_with(|| (Vec::new(), 0, 0, 0));
            bucket.0.push(idx);
            match entry.kind {
                DiffKind::Added => {
                    added_total += 1;
                    bucket.1 += 1;
                }
                DiffKind::Modified => {
                    modified_total += 1;
                    bucket.2 += 1;
                }
                DiffKind::Removed => {
                    removed_total += 1;
                    bucket.3 += 1;
                }
            }
        }

        self.added_count = added_total;
        self.modified_count = modified_total;
        self.removed_count = removed_total;
        self.grouped_categories = grouped
            .into_iter()
            .map(|(category, (entry_indices, added, modified, removed))| {
                let header = format!(
                    "{category}（共 {} 项：+{added} / ~{modified} / -{removed}）",
                    entry_indices.len()
                );
                DiffCategoryGroup {
                    category,
                    header,
                    entry_indices,
                }
            })
            .collect();
        self.rebuild_visible_rows();
    }

    fn rebuild_visible_rows(&mut self) {
        self.visible_rows.clear();
        for (g_idx, grp) in self.grouped_categories.iter().enumerate() {
            self.visible_rows
                .push(DiffVisibleRow::CategoryHeader(g_idx));
            if !self.collapsed_categories.contains(&grp.category) {
                for &entry_idx in &grp.entry_indices {
                    self.visible_rows.push(DiffVisibleRow::Entry(entry_idx));
                }
            }
        }
    }
}

pub fn show_diff_view_dialog(ctx: &egui::Context, state: &mut DiffViewState) -> DiffDialogOutcome {
    if !state.open {
        return DiffDialogOutcome::None;
    }
    // Defensive sync if `state.report` was populated directly without calling `open_report`.
    if !state.report.is_empty() && state.grouped_categories.is_empty() {
        state.rebuild_groups_from_report();
    } else if state.report.is_empty() && !state.grouped_categories.is_empty() {
        state.added_count = 0;
        state.modified_count = 0;
        state.removed_count = 0;
        state.grouped_categories.clear();
        state.visible_rows.clear();
    }

    let mut outcome = DiffDialogOutcome::None;
    let mut open = state.open;
    let mut toggle_cat: Option<String> = None;

    let p = palette(ctx);
    responsive_window(&state.title, ctx, [720.0, 520.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            if !state.subtitle.is_empty() {
                ui.label(RichText::new(&state.subtitle).color(p.text_secondary));
            }
            ui.horizontal_wrapped(|ui| {
                soft_badge(ui, &format!("+ 新增 {}", state.added_count), p.success);
                soft_badge(ui, &format!("~ 修改 {}", state.modified_count), p.warn);
                soft_badge(ui, &format!("- 删除 {}", state.removed_count), p.danger);
            });
            ui.separator();

            if state.report.is_empty() {
                ui.weak("未检测到结构或内容差异。");
            } else {
                let total_rows = state.visible_rows.len();
                ScrollArea::vertical()
                    .id_salt("structural_diff_scroll")
                    .max_height(flexible_scroll_height(ui, 76.0, 120.0))
                    .show_rows(ui, 24.0, total_rows, |ui, row_range| {
                        let start = row_range.start.min(total_rows);
                        let end = row_range.end.min(total_rows);
                        for row_idx in start..end {
                            ui.push_id(row_idx, |ui| match state.visible_rows[row_idx] {
                                DiffVisibleRow::CategoryHeader(g_idx) => {
                                    let grp = &state.grouped_categories[g_idx];
                                    let collapsed =
                                        state.collapsed_categories.contains(&grp.category);
                                    let arrow = if collapsed { "▸" } else { "▾" };
                                    ui.horizontal(|ui| {
                                        if ui
                                            .selectable_label(
                                                false,
                                                RichText::new(format!("{arrow} {}", grp.header))
                                                    .strong(),
                                            )
                                            .clicked()
                                        {
                                            toggle_cat = Some(grp.category.clone());
                                        }
                                    });
                                }
                                DiffVisibleRow::Entry(entry_idx) => {
                                    let entry = &state.report.entries[entry_idx];
                                    let (prefix, color) = match entry.kind {
                                        DiffKind::Added => ("+ 新增", p.success),
                                        DiffKind::Modified => ("~ 修改", p.warn),
                                        DiffKind::Removed => ("- 删除", p.danger),
                                    };
                                    ui.horizontal(|ui| {
                                        ui.add_space(16.0);
                                        soft_badge(ui, prefix, color);
                                        ui.strong(&entry.label);
                                        ui.label(
                                            RichText::new(&entry.id)
                                                .monospace()
                                                .color(p.text_muted),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&entry.detail)
                                                    .small()
                                                    .color(p.text_secondary),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(&entry.detail);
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
                    RichText::new("我已知晓上述删除项，确认应用此结构变更").color(p.danger),
                );
            }

            ui.horizontal_wrapped(|ui| {
                if state.allow_apply {
                    let can_apply = !state.require_removal_confirm || state.removal_confirmed;
                    if ui
                        .add_enabled_ui(can_apply, |ui| {
                            primary_button(ui, Some(crate::icons::Icon::Check), "应用修改")
                                .clicked()
                        })
                        .inner
                    {
                        outcome = DiffDialogOutcome::Applied;
                    }
                }
                if secondary_button(ui, None, "取消").clicked() {
                    outcome = DiffDialogOutcome::Cancelled;
                }
            });
        });

    if let Some(cat) = toggle_cat {
        if !state.collapsed_categories.remove(&cat) {
            state.collapsed_categories.insert(cat);
        }
        state.rebuild_visible_rows();
    }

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
