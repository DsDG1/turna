//! Visual Media & Audio Manifest Review/Edit Dialog.
//!
//! Mirrors the retired Python editor.

use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use egui::{ComboBox, RichText, ScrollArea, TextEdit, Vec2};
use turna_course_core::CourseStore;
use turna_media::{
    audit_delivery_media_gate, load_audio_manifest_doc, load_media_manifest_doc, save_manifests,
    AudioManifestDoc, MediaManifestDoc, AUDIO_REVIEW_STATUSES, MEDIA_REVIEW_STATUSES,
};

use crate::media_player::{show_audio_preview_bar_for_lang, show_image_preview_for_lang};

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
    audit_rx: Option<mpsc::Receiver<String>>,
    audit_ctx: Option<Arc<Mutex<Option<egui::Context>>>>,
}

impl ManifestDialogState {
    pub fn reset_for_course_switch(&mut self) {
        self.open = false;
        self.audit_rx = None;
        self.audit_ctx = None;
        self.status = None;
        self.summary_line.clear();
        self.media_doc = MediaManifestDoc::default();
        self.audio_doc = AudioManifestDoc::default();
    }

    pub fn open_and_load(&mut self, store: &CourseStore) {
        if let Some(dir) = &store.course_dir {
            self.media_doc = load_media_manifest_doc(dir);
            self.audio_doc = load_audio_manifest_doc(dir);
            self.summary_line = format!(
                "已登记 {} 图片 / {} 音频 · 正在后台校验缺失文件与审校状态...",
                self.media_doc.assets.len(),
                self.audio_doc.assets.len(),
            );
            self.spawn_audit(store, None);
        }
        self.status = None;
        self.open = true;
    }

    fn spawn_audit(&mut self, store: &CourseStore, ctx: Option<&egui::Context>) {
        let Some(dir) = store.course_dir.clone() else {
            return;
        };
        let bundle = store.bundle.clone();
        let media_cnt = self.media_doc.assets.len();
        let audio_cnt = self.audio_doc.assets.len();
        let (tx, rx) = mpsc::channel();
        let ctx_slot = Arc::new(Mutex::new(ctx.cloned()));
        let ctx_slot_bg = ctx_slot.clone();
        self.audit_rx = Some(rx);
        self.audit_ctx = Some(ctx_slot);
        std::thread::spawn(move || {
            let gate = audit_delivery_media_gate(&bundle, &dir);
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
            let summary = format!(
                "已登记 {media_cnt} 图片 / {audio_cnt} 音频 · 缺失文件 {missing_files} · 未登记引用 {unreg} · 待人工审校 {pending}",
            );
            let _ = tx.send(summary);
            if let Ok(guard) = ctx_slot_bg.lock() {
                if let Some(c) = guard.as_ref() {
                    c.request_repaint();
                }
            }
        });
    }

    fn poll_audit(&mut self, ctx: &egui::Context) {
        let mut finished = false;
        if let Some(rx) = &self.audit_rx {
            match rx.try_recv() {
                Ok(summary) => {
                    self.summary_line = summary;
                    finished = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.summary_line.is_empty() {
                        self.summary_line = "后台审计意外中断，请重试".to_string();
                    }
                    finished = true;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if let Some(slot) = &self.audit_ctx {
                        if let Ok(mut guard) = slot.lock() {
                            if guard.is_none() {
                                *guard = Some(ctx.clone());
                            }
                        }
                    }
                    if self.open {
                        ctx.request_repaint_after(Duration::from_millis(80));
                    }
                }
            }
        }
        if finished {
            self.audit_rx = None;
            self.audit_ctx = None;
        }
    }
}

/// Returns `true` when manifests were saved to disk so `DeliveryDialogState` can auto-refresh.
pub fn show_manifest_dialog(
    ctx: &egui::Context,
    state: &mut ManifestDialogState,
    store: &CourseStore,
) -> bool {
    state.poll_audit(ctx);
    if !state.open {
        return false;
    }
    let mut saved_now = false;
    let mut open = state.open;
    let course_dir = store.course_dir.clone();
    let lang = store.bundle.index.language.as_str();

    let p = crate::theme::palette(ctx);
    crate::ui_kit::responsive_window("媒体与音频清单审校", ctx, [920.0, 600.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            if !state.summary_line.is_empty() {
                ui.horizontal(|ui| {
                    if state.audit_rx.is_some() {
                        ui.spinner();
                    }
                    ui.colored_label(p.warn, RichText::new(&state.summary_line).small());
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut state.tab,
                    ManifestTab::Media,
                    format!("图片清单 ({})", state.media_doc.assets.len()),
                );
                ui.selectable_value(
                    &mut state.tab,
                    ManifestTab::Audio,
                    format!("音频清单 ({})", state.audio_doc.assets.len()),
                );
                if crate::ui_kit::secondary_button(
                    ui,
                    Some(crate::icons::Icon::Plus),
                    "补登记未入表引用",
                )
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
                if crate::ui_kit::primary_button(
                    ui,
                    Some(crate::icons::Icon::Save),
                    "保存清单到磁盘",
                )
                .clicked()
                {
                    if let Some(ref dir) = course_dir {
                        match save_manifests(dir, &state.media_doc, &state.audio_doc) {
                            Ok(()) => {
                                saved_now = true;
                                state.status = Some((
                                    true,
                                    "已无损保存清单（空 audio_manifest.json 不会冗余建档）"
                                        .to_string(),
                                ));
                                state.spawn_audit(store, Some(ctx));
                            }
                            Err(e) => state.status = Some((false, e)),
                        }
                    }
                }
            });

            if let Some((ok, msg)) = &state.status {
                ui.colored_label(if *ok { p.success } else { p.danger }, msg);
            }
            ui.separator();

            let list_h = crate::ui_kit::flexible_scroll_height(ui, 16.0, 140.0);
            match state.tab {
                ManifestTab::Media => {
                    if state.media_doc.assets.is_empty() {
                        ui.weak("暂无图片清单条目，点击「补登记未入表引用」自动扫描当前课程引用。");
                    } else {
                        let row_h = 136.0;
                        let total = state.media_doc.assets.len();
                        ScrollArea::vertical()
                            .id_salt("manifest_media_scroll")
                            .max_height(list_h)
                            .show_rows(ui, row_h, total, |ui, row_range| {
                                let start = row_range.start.min(total);
                                let end = row_range.end.min(total);
                                for (idx, entry) in state
                                    .media_doc
                                    .assets
                                    .iter_mut()
                                    .enumerate()
                                    .skip(start)
                                    .take(end.saturating_sub(start))
                                {
                                    ui.push_id(idx, |ui| {
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(ui.available_width(), row_h),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                crate::ui_kit::inset_panel(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.colored_label(
                                                            p.accent_text,
                                                            RichText::new(&entry.asset)
                                                                .monospace()
                                                                .strong(),
                                                        );
                                                        ComboBox::from_id_salt(("mm_st", idx))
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
                                                            TextEdit::singleline(
                                                                &mut entry.generated_by,
                                                            )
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
                                            },
                                        );
                                    });
                                }
                            });
                    }
                }
                ManifestTab::Audio => {
                    if state.audio_doc.assets.is_empty() {
                        ui.weak("暂无音频清单条目，点击「补登记未入表引用」自动扫描当前课程引用。");
                    } else {
                        let row_h = 100.0;
                        let total = state.audio_doc.assets.len();
                        ScrollArea::vertical()
                            .id_salt("manifest_audio_scroll")
                            .max_height(list_h)
                            .show_rows(ui, row_h, total, |ui, row_range| {
                                let start = row_range.start.min(total);
                                let end = row_range.end.min(total);
                                for (idx, entry) in state
                                    .audio_doc
                                    .assets
                                    .iter_mut()
                                    .enumerate()
                                    .skip(start)
                                    .take(end.saturating_sub(start))
                                {
                                    ui.push_id(idx, |ui| {
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(ui.available_width(), row_h),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                crate::ui_kit::inset_panel(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.colored_label(
                                                            p.accent_text,
                                                            RichText::new(&entry.asset)
                                                                .monospace()
                                                                .strong(),
                                                        );
                                                        if let Some(ref lid) = entry.lesson_id {
                                                            ui.weak(format!("[{lid}]"));
                                                        }
                                                        ComboBox::from_id_salt(("am_st", idx))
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
                                                        let tw = crate::ui_kit::clamped_field_width(
                                                            ui, 420.0, 24.0,
                                                        );
                                                        ui.add(
                                                            TextEdit::singleline(&mut entry.text)
                                                                .desired_width(tw),
                                                        );
                                                    });
                                                    show_audio_preview_bar_for_lang(
                                                        ui,
                                                        course_dir.as_deref(),
                                                        lang,
                                                        &entry.asset,
                                                    );
                                                });
                                            },
                                        );
                                    });
                                }
                            });
                    }
                }
            }
        });

    state.open = open;
    saved_now
}
