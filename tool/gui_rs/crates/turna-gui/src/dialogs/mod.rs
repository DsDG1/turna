//! Modal dialogs: Command Palette, New Course scaffold wizard, and Unsaved Changes guard.

pub mod ai_tools;
pub mod audio;
pub mod command_palette;
pub mod course_plan;
pub mod delivery;
pub mod diff_view;
pub mod manifest;
pub mod new_lesson;
pub mod preview;

use std::path::{Path, PathBuf};

use egui::Context;
use turna_course_core::{copy_into_course_media, MediaKind, NewCourseConfig};

/// Open a native file dialog, copy the chosen file into `<course_dir>/media/<subdir>/`,
/// and return the validated relative path (`media/...`).
pub fn pick_course_media_file(
    course_dir: Option<&Path>,
    kind: MediaKind,
    subdir: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(dir) = course_dir else {
        return Err("请先打开课程目录后再选择媒体文件".to_string());
    };
    let exts = kind.allowed_extensions();
    let label = match kind {
        MediaKind::Image => "图片文件",
        MediaKind::Audio => "音频文件",
        MediaKind::Any => "媒体文件",
    };
    let Some(src) = rfd::FileDialog::new()
        .add_filter(label, &exts)
        .pick_file()
    else {
        return Ok(None);
    };
    copy_into_course_media(dir, &src, kind, subdir).map(Some)
}

#[derive(Default)]
pub struct NewCourseDialogState {
    pub open: bool,
    pub target_dir: String,
    pub create_subfolder: bool,
    pub config: NewCourseConfig,
    pub error: Option<String>,
}

/// Returns `Some((dir, config))` when the user confirms creating a new course.
pub fn show_new_course_dialog(
    ctx: &Context,
    state: &mut NewCourseDialogState,
) -> Option<(PathBuf, NewCourseConfig)> {
    if !state.open {
        return None;
    }
    let mut open = state.open;
    let mut confirmed = None;

    egui::Window::new("✨ 新建课程目录")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(480.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(if state.create_subfolder {
                    "父目录:"
                } else {
                    "目标空目录:"
                });
                ui.text_edit_singleline(&mut state.target_dir);
                if ui.button("浏览...").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        state.target_dir = dir.display().to_string();
                        state.error = None;
                    }
                }
            });
            ui.checkbox(
                &mut state.create_subfolder,
                "在所选父目录下按课程名自动创建子文件夹",
            );
            ui.horizontal(|ui| {
                ui.label("课程名称:");
                ui.text_edit_singleline(&mut state.config.display_name);
            });
            ui.horizontal(|ui| {
                ui.label("目标语言码 (如 tr/en):");
                ui.text_edit_singleline(&mut state.config.language);
            });
            ui.horizontal(|ui| {
                ui.label("源语言 (如 Chinese):");
                ui.text_edit_singleline(&mut state.config.source_language);
            });
            ui.horizontal(|ui| {
                ui.label("章节数:");
                let mut sc = state.config.section_count as u32;
                if ui.add(egui::DragValue::new(&mut sc).range(1..=8)).changed() {
                    state.config.section_count = sc as usize;
                }
                ui.label("每单元课时数:");
                let mut lpu = state.config.lessons_per_unit as u32;
                if ui.add(egui::DragValue::new(&mut lpu).range(1..=10)).changed() {
                    state.config.lessons_per_unit = lpu as usize;
                }
            });

            // Resolve final destination path and show non-empty folder warning upfront.
            let resolved_target = if state.target_dir.trim().is_empty() {
                None
            } else {
                let base = PathBuf::from(state.target_dir.trim());
                if state.create_subfolder {
                    let sub = turna_course_core::slugify(&state.config.display_name);
                    let folder = if sub.is_empty() {
                        state.config.language.trim().to_string()
                    } else {
                        sub
                    };
                    Some(base.join(if folder.is_empty() { "new-course" } else { &folder }))
                } else {
                    Some(base)
                }
            };
            let is_non_empty = resolved_target.as_ref().is_some_and(|p| {
                p.is_dir()
                    && std::fs::read_dir(p)
                        .map(|mut it| it.next().is_some())
                        .unwrap_or(false)
            });
            if let Some(ref p) = resolved_target {
                ui.label(egui::RichText::new(format!("最终路径：{}", p.display())).small().weak());
            }
            if is_non_empty {
                ui.colored_label(
                    crate::theme::WARN_AMBER,
                    "⚠ 目标目录非空，建议选择空目录或勾选自动创建子文件夹。",
                );
            }

            if let Some(err) = &state.error {
                ui.colored_label(crate::theme::DANGER_RED, err);
            }

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("创建并打开").clicked() {
                    match resolved_target {
                        None => {
                            state.error = Some("请先选择目录".to_string());
                        }
                        Some(p) if is_non_empty => {
                            state.error = Some(format!(
                                "目标目录非空（{}），请更换空目录或勾选自动建子文件夹",
                                p.display()
                            ));
                        }
                        Some(p) => {
                            confirmed = Some((p, state.config.clone()));
                            state.open = false;
                        }
                    }
                }
                if ui.button("取消").clicked() {
                    state.open = false;
                }
            });
        });

    if confirmed.is_none() {
        state.open = open;
    }
    confirmed
}

#[derive(Debug, Clone)]
pub enum PendingDirtyAction {
    OpenDir(PathBuf),
    OpenNewCourseDialog,
    CloseApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsavedDecision {
    SaveAndProceed,
    DiscardAndProceed,
    Cancel,
}

pub fn show_unsaved_dialog(ctx: &Context, pending: Option<&PendingDirtyAction>) -> Option<UnsavedDecision> {
    let action = pending?;
    let action_desc = match action {
        PendingDirtyAction::OpenDir(_) => "切换课程目录",
        PendingDirtyAction::OpenNewCourseDialog => "新建课程目录",
        PendingDirtyAction::CloseApp => "关闭应用",
    };

    let mut decision = None;
    egui::Window::new("⚠ 有未保存的更改")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(format!("当前课程有未保存的更改，是否先保存再{action_desc}？"));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("💾 保存并继续").clicked() {
                    decision = Some(UnsavedDecision::SaveAndProceed);
                }
                if ui.button("丢弃更改").clicked() {
                    decision = Some(UnsavedDecision::DiscardAndProceed);
                }
                if ui.button("取消").clicked() {
                    decision = Some(UnsavedDecision::Cancel);
                }
            });
        });
    decision
}
