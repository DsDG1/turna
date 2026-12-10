//! Visual Media & Audio Manifest Review/Edit Dialog.
//!
//! Mirrors `tool/gui/src/widgets/manifest_dialog.py`.

use egui::{ComboBox, RichText, ScrollArea, TextEdit, Vec2};
use turna_course_core::CourseStore;
use turna_media::{
    audit_delivery_media_gate, load_audio_manifest_doc, load_media_manifest_doc,
    save_manifests, AudioManifestDoc, MediaManifestDoc, AUDIO_REVIEW_STATUSES,
    MEDIA_REVIEW_STATUSES,
};

use crate::media_player::{show_audio_preview_bar_for_lang, show_image_preview_for_lang};
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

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
    pub media_doc: MediaManifestDoc,
    pub audio_doc: AudioManifestDoc,
    pub summary_line: String,
    pub status: Option<(bool, String)>,
}

impl ManifestDialogState {
    pub fn open_and_load(&mut self, store: &CourseStore) {
        if let Some(dir) = &store.course_dir {
            self.media_doc = load_media_manifest_doc(dir);
            self.audio_doc = load_audio_manifest_doc(dir);
            let gate = audit_delivery_media_gate(&store.bundle, dir);
            let missing_files = gate
                .blocking_issues
                .iter()
                .filter(|i| i.reason == "missing_file")
                .count();
            let unreg = gate
                .blocking_issues
                .iter()
                .filter(|i| i.reason == "unregistered")
                .count();
            let pending = gate
                .blocking_issues
                .iter()
                .filter(|i| i.reason == "not_approved")
                .count();
            self.summary_line = format!(
                "已登记 {} 图片 / {} 音频 · 缺失文件 {} · 未登记引用 {} · 待人工审校 {}",
                self.media_doc.assets.len(),
                self.audio_doc.assets.len(),
                missing_files,
                unreg,
                pending,
            );
        }
        self.status = None;
        self.open = true;
    }
}

/// Returns `true` when manifests were saved to disk so `DeliveryDialogState` can auto-refresh.
pub fn show_manifest_dialog(
    ctx: &egui::Context,
    state: &mut ManifestDialogState,
    store: &CourseStore,
) -> bool {
    if !state.open {
        return false;
    }
    let mut saved_now = false;
    let mut open = state.open;
    let course_dir = store.course_dir.clone();
    let lang = store.bundle.index.language.as_str();

    egui::Window::new("🖼 媒体与音频清单审校 (Manifest Editor)")
        .open(&mut open)
        .default_size([920.0, 600.0])
        .resizable(true)
        .show(ctx, |ui| {
            if !state.summary_line.is_empty() {
                ui.colored_label(WARN_AMBER, RichText::new(&state.summary_line).small());
            }
            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut state.tab,
                    ManifestTab::Media,
                    format!("🖼 图片清单 ({})", state.media_doc.assets.len()),
                );
                ui.selectable_value(
                    &mut state.tab,
                    ManifestTab::Audio,
                    format!("🔊 音频清单 ({})", state.audio_doc.assets.len()),
                );
                ui.separator();
                if ui
                    .button("➕ 补登记未入表引用 (暂存内存)")
                    .on_hover_text("扫描当前课程引用的图片/音频并加入草稿表，点击「保存清单」才写盘")
                    .clicked()
                {
                    let ai = state.media_doc.register_missing_in_memory(&store.bundle);
                    let aa = state.audio_doc.register_missing_in_memory(&store.bundle);
                    state.status = Some((
                        true,
                        format!(
                            "已暂存补登记 {ai} 条图片、{aa} 条音频（source=author-added, generatedBy=manual），请核对后点「保存清单」"
                        ),
                    ));
                }
                if ui.button("💾 保存清单到磁盘").clicked() {
                    if let Some(ref dir) = course_dir {
                        match save_manifests(dir, &state.media_doc, &state.audio_doc) {
                            Ok(()) => {
                                saved_now = true;
                                state.status = Some((
                                    true,
                                    "已无损保存清单（空 audio_manifest.json 不会冗余建档）"
                                        .to_string(),
                                ));
                            }
                            Err(e) => state.status = Some((false, e)),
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
                    if state.media_doc.assets.is_empty() {
                        ui.weak("暂无图片清单条目，点击「补登记未入表引用」自动扫描当前课程引用。");
                    } else {
                        ScrollArea::vertical()
                            .id_salt("manifest_media_scroll")
                            .max_height(450.0)
                            .show(ui, |ui| {
                                for (idx, entry) in state.media_doc.assets.iter_mut().enumerate() {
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
                                                    .desired_width(145.0),
                                            );
                                            ui.label("source:");
                                            ui.add(
                                                TextEdit::singleline(&mut entry.source)
                                                    .desired_width(110.0),
                                            );
                                            ui.label("generatedBy:");
                                            ui.add(
                                                TextEdit::singleline(&mut entry.generated_by)
                                                    .desired_width(110.0),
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
                    if state.audio_doc.assets.is_empty() {
                        ui.weak("暂无音频清单条目，点击「补登记未入表引用」自动扫描当前课程引用。");
                    } else {
                        ScrollArea::vertical()
                            .id_salt("manifest_audio_scroll")
                            .max_height(450.0)
                            .show(ui, |ui| {
                                for (idx, entry) in state.audio_doc.assets.iter_mut().enumerate() {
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
    saved_now
}
