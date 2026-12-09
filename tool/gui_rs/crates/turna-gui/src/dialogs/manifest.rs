//! Visual Media & Audio Manifest Review/Edit Dialog.
//!
//! Mirrors `tool/gui/src/widgets/manifest_dialog.py`.

use egui::{ComboBox, RichText, ScrollArea, TextEdit, Vec2};
use turna_course_core::CourseStore;
use turna_media::{
    load_audio_manifest_entries, load_media_manifest_entries, register_missing_media_entries,
    save_audio_manifest_entries, save_media_manifest_entries, AudioManifestEntry,
    MediaManifestEntry, AUDIO_REVIEW_STATUSES, MEDIA_REVIEW_STATUSES,
};

use crate::media_player::{show_audio_preview_bar_for_lang, show_image_preview_for_lang};
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ManifestTab {
    #[default]
    Media,
    Audio,
}

#[derive(Default)]
pub struct ManifestDialogState {
    pub open: bool,
    pub tab: ManifestTab,
    pub media_entries: Vec<MediaManifestEntry>,
    pub audio_entries: Vec<AudioManifestEntry>,
    pub status: Option<(bool, String)>,
}

impl ManifestDialogState {
    pub fn open_and_load(&mut self, store: &CourseStore) {
        if let Some(dir) = &store.course_dir {
            self.media_entries = load_media_manifest_entries(dir);
            self.audio_entries = load_audio_manifest_entries(dir);
        }
        self.status = None;
        self.open = true;
    }
}

pub fn show_manifest_dialog(
    ctx: &egui::Context,
    state: &mut ManifestDialogState,
    store: &CourseStore,
) {
    if !state.open {
        return;
    }
    let mut open = state.open;
    let course_dir = store.course_dir.clone();
    let lang = store.bundle.index.language.as_str();

    egui::Window::new("🖼 媒体与音频清单审校 (Manifest Editor)")
        .open(&mut open)
        .default_size([860.0, 580.0])
        .resizable(true)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut state.tab,
                    ManifestTab::Media,
                    format!("🖼 图片清单 ({})", state.media_entries.len()),
                );
                ui.selectable_value(
                    &mut state.tab,
                    ManifestTab::Audio,
                    format!("🔊 音频清单 ({})", state.audio_entries.len()),
                );
                ui.separator();
                if ui.button("➕ 补登记未入表引用").clicked() {
                    if let Some(ref dir) = course_dir {
                        match register_missing_media_entries(&store.bundle, dir) {
                            Ok((ai, aa)) => {
                                state.media_entries = load_media_manifest_entries(dir);
                                state.audio_entries = load_audio_manifest_entries(dir);
                                state.status = Some((
                                    true,
                                    format!("已补登记 {ai} 条图片、{aa} 条音频引用并写入清单"),
                                ));
                            }
                            Err(e) => state.status = Some((false, e)),
                        }
                    }
                }
                if ui.button("💾 保存清单到磁盘").clicked() {
                    if let Some(ref dir) = course_dir {
                        let r1 = save_media_manifest_entries(dir, &state.media_entries);
                        let r2 = save_audio_manifest_entries(dir, &state.audio_entries);
                        match (r1, r2) {
                            (Ok(()), Ok(())) => {
                                state.status = Some((
                                    true,
                                    "已无损保存 media_manifest.json 与 audio_manifest.json (canonical assets[])".to_string(),
                                ));
                            }
                            (Err(e), _) | (_, Err(e)) => state.status = Some((false, e)),
                        }
                    }
                }
            });

            if let Some((ok, msg)) = &state.status {
                ui.colored_label(if *ok { SUCCESS_GREEN } else { DANGER_RED }, msg);
            }
            ui.separator();

            match state.tab {
                ManifestTab::Media => {
                    if state.media_entries.is_empty() {
                        ui.weak("暂无图片清单条目，点击「补登记未入表引用」自动扫描当前课程引用。");
                    } else {
                        ScrollArea::vertical()
                            .id_salt("manifest_media_scroll")
                            .max_height(450.0)
                            .show(ui, |ui| {
                                for (idx, entry) in state.media_entries.iter_mut().enumerate() {
                                    egui::Frame::group(ui.style()).show(ui, |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.colored_label(
                                                BRAND_TEAL,
                                                RichText::new(&entry.asset).monospace().strong(),
                                            );
                                            ComboBox::from_id_salt(format!("mm_st_{idx}"))
                                                .selected_text(&entry.review_status)
                                                .width(135.0)
                                                .show_ui(ui, |ui| {
                                                    for st in MEDIA_REVIEW_STATUSES {
                                                        ui.selectable_value(
                                                            &mut entry.review_status,
                                                            (*st).to_string(),
                                                            *st,
                                                        );
                                                    }
                                                });
                                            ui.label("alt:");
                                            ui.add(
                                                TextEdit::singleline(&mut entry.alt)
                                                    .desired_width(160.0),
                                            );
                                            ui.label("source:");
                                            ui.add(
                                                TextEdit::singleline(&mut entry.source)
                                                    .desired_width(120.0),
                                            );
                                        });
                                        show_image_preview_for_lang(
                                            ui,
                                            course_dir.as_deref(),
                                            lang,
                                            &entry.asset,
                                            Vec2::new(140.0, 90.0),
                                        );
                                    });
                                    ui.add_space(4.0);
                                }
                            });
                    }
                }
                ManifestTab::Audio => {
                    if state.audio_entries.is_empty() {
                        ui.weak("暂无音频清单条目，点击「补登记未入表引用」自动扫描当前课程引用。");
                    } else {
                        ScrollArea::vertical()
                            .id_salt("manifest_audio_scroll")
                            .max_height(450.0)
                            .show(ui, |ui| {
                                for (idx, entry) in state.audio_entries.iter_mut().enumerate() {
                                    egui::Frame::group(ui.style()).show(ui, |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.colored_label(
                                                BRAND_TEAL,
                                                RichText::new(&entry.asset).monospace().strong(),
                                            );
                                            if let Some(ref lid) = entry.lesson_id {
                                                ui.weak(format!("[{lid}]"));
                                            }
                                            ComboBox::from_id_salt(format!("am_st_{idx}"))
                                                .selected_text(&entry.review_status)
                                                .width(125.0)
                                                .show_ui(ui, |ui| {
                                                    for st in AUDIO_REVIEW_STATUSES {
                                                        ui.selectable_value(
                                                            &mut entry.review_status,
                                                            (*st).to_string(),
                                                            *st,
                                                        );
                                                    }
                                                });
                                            ui.label("说话人(逗号分隔):");
                                            let mut spk_str = entry.speakers_display();
                                            if ui
                                                .add(
                                                    TextEdit::singleline(&mut spk_str)
                                                        .desired_width(130.0),
                                                )
                                                .changed()
                                            {
                                                entry.set_speakers_from_str(&spk_str);
                                            }
                                            ui.label("语速:");
                                            ui.add(
                                                egui::DragValue::new(&mut entry.speed)
                                                    .speed(0.05)
                                                    .range(0.5..=2.0),
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("文本:");
                                            ui.add(
                                                TextEdit::singleline(&mut entry.text)
                                                    .desired_width(420.0),
                                            );
                                        });
                                        show_audio_preview_bar_for_lang(
                                            ui,
                                            course_dir.as_deref(),
                                            lang,
                                            &entry.asset,
                                        );
                                    });
                                    ui.add_space(4.0);
                                }
                            });
                    }
                }
            }
        });

    state.open = open;
}
