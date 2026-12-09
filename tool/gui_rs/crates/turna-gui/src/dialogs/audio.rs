//! MiniMax TTS Audio Generation Dialog:
//! - Official voice / language_boost / emotion dropdown presets
//! - Real cancel flag (`Arc<AtomicBool>`)
//! - Pre-generation course save hook
//! - Automatic disk-existence refresh after completion + inline local playback preview
//!
//! Mirrors `tool/gui/src/dialogs/generate_audio_dialog.py` & `audio_controller.py`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use egui::{ComboBox, RichText, ScrollArea, TextEdit};
use tokio::runtime::Runtime;
use turna_course_core::{CourseStore, NativeCourseValidator};
use turna_media::{
    collect_listening_tts_targets, synthesize_minimax_mp3, ListeningAudioTask, TtsRequestConfig,
    SUPPORTED_MODELS, TTS_EMOTIONS, TTS_LANGUAGE_BOOSTS, TTS_VOICE_CHOICES,
};

use crate::media_player::show_audio_preview_bar;
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

enum AudioEvent {
    Progress(usize, usize, String),
    Finished(usize, usize, bool), // ok, fail, cancelled
}

pub struct AudioDialogState {
    pub open: bool,
    pub cfg: TtsRequestConfig,
    pub only_missing: bool,
    pub save_before_generate: bool,
    pub tasks: Vec<ListeningAudioTask>,
    pub scanned: bool,
    pub running: bool,
    pub cancel_flag: Arc<AtomicBool>,
    pub logs: Vec<String>,
    rx: Option<mpsc::Receiver<AudioEvent>>,
}

impl Default for AudioDialogState {
    fn default() -> Self {
        Self {
            open: false,
            cfg: TtsRequestConfig::default(),
            only_missing: true,
            save_before_generate: true,
            tasks: Vec::new(),
            scanned: false,
            running: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            logs: Vec::new(),
            rx: None,
        }
    }
}

impl AudioDialogState {
    pub fn scan(&mut self, store: &CourseStore) {
        if let Some(dir) = &store.course_dir {
            self.tasks = collect_listening_tts_targets(&store.bundle, dir);
            self.scanned = true;
        }
    }

    fn poll(&mut self, store: &CourseStore) {
        let mut done = false;
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    AudioEvent::Progress(cur, total, msg) => {
                        self.logs.push(format!("[{cur}/{total}] {msg}"));
                    }
                    AudioEvent::Finished(ok, fail, cancelled) => {
                        if cancelled {
                            self.logs
                                .push(format!("⏹ 已取消任务（已完成 {ok}，失败 {fail}）"));
                        } else {
                            self.logs.push(format!("✅ 批量合成结束：成功 {ok}，失败 {fail}"));
                        }
                        self.running = false;
                        done = true;
                    }
                }
            }
        }
        if done {
            self.rx = None;
            self.scan(store);
        }
    }
}

pub fn show_audio_dialog(
    ctx: &egui::Context,
    state: &mut AudioDialogState,
    store: &mut CourseStore,
    rt: &Runtime,
) {
    state.poll(store);
    if state.running {
        ctx.request_repaint();
    }
    if !state.open {
        return;
    }
    if !state.scanned {
        state.scan(store);
    }

    let course_dir = store.course_dir.clone();
    let mut open = state.open;
    egui::Window::new("🔊 生成听力音频 (MiniMax t2a_v2)")
        .open(&mut open)
        .default_size([740.0, 560.0])
        .resizable(true)
        .show(ctx, |ui| {
            egui::Grid::new("tts_cfg_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("API Key (仅驻内存 / 读环境变量):");
                    ui.add(
                        TextEdit::singleline(&mut state.cfg.api_key)
                            .password(true)
                            .hint_text("留空则读取 MINIMAX_API_KEY")
                            .desired_width(340.0),
                    );
                    ui.end_row();

                    ui.label("模型:");
                    ComboBox::from_id_salt("tts_model_combo")
                        .selected_text(&state.cfg.model)
                        .show_ui(ui, |ui| {
                            for m in SUPPORTED_MODELS {
                                ui.selectable_value(&mut state.cfg.model, (*m).to_string(), *m);
                            }
                        });
                    ui.end_row();

                    ui.label("音色 (voice_id):");
                    ui.horizontal(|ui| {
                        let cur_label = TTS_VOICE_CHOICES
                            .iter()
                            .find(|(id, _)| *id == state.cfg.voice_id.as_str())
                            .map(|(_, l)| *l)
                            .unwrap_or(state.cfg.voice_id.as_str());
                        ComboBox::from_id_salt("tts_voice_combo")
                            .selected_text(cur_label)
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                for (id, label) in TTS_VOICE_CHOICES {
                                    ui.selectable_value(
                                        &mut state.cfg.voice_id,
                                        (*id).to_string(),
                                        *label,
                                    );
                                }
                            });
                        ui.add(TextEdit::singleline(&mut state.cfg.voice_id).desired_width(160.0));
                    });
                    ui.end_row();

                    ui.label("语种增强 (language_boost):");
                    ComboBox::from_id_salt("tts_lang_boost_combo")
                        .selected_text(if state.cfg.language_boost.is_empty() {
                            "（按课程语言自动推断）"
                        } else {
                            state.cfg.language_boost.as_str()
                        })
                        .show_ui(ui, |ui| {
                            for lb in TTS_LANGUAGE_BOOSTS {
                                let label = if lb.is_empty() {
                                    "（按课程语言自动推断）"
                                } else {
                                    *lb
                                };
                                ui.selectable_value(
                                    &mut state.cfg.language_boost,
                                    (*lb).to_string(),
                                    label,
                                );
                            }
                        });
                    ui.end_row();

                    ui.label("情绪 / 语速 / 规范化:");
                    ui.horizontal(|ui| {
                        let em_label = TTS_EMOTIONS
                            .iter()
                            .find(|(k, _)| *k == state.cfg.emotion.as_str())
                            .map(|(_, l)| *l)
                            .unwrap_or(state.cfg.emotion.as_str());
                        ComboBox::from_id_salt("tts_emotion_combo")
                            .selected_text(em_label)
                            .width(140.0)
                            .show_ui(ui, |ui| {
                                for (k, l) in TTS_EMOTIONS {
                                    ui.selectable_value(
                                        &mut state.cfg.emotion,
                                        (*k).to_string(),
                                        *l,
                                    );
                                }
                            });
                        ui.add(
                            egui::DragValue::new(&mut state.cfg.speed)
                                .speed(0.05)
                                .range(0.5..=2.0)
                                .prefix("语速 "),
                        );
                        ui.checkbox(&mut state.cfg.quality_normalization, "quality 文本规范化");
                    });
                    ui.end_row();
                });

            ui.separator();
            ui.horizontal(|ui| {
                ui.checkbox(&mut state.only_missing, "仅生成磁盘缺失的音频");
                ui.checkbox(&mut state.save_before_generate, "生成前先保存课程");
                if ui.button("🔄 重新扫描").clicked() {
                    state.scan(store);
                }
                let pending: Vec<ListeningAudioTask> = state
                    .tasks
                    .iter()
                    .filter(|t| !state.only_missing || !t.exists_on_disk)
                    .cloned()
                    .collect();
                if ui
                    .add_enabled(
                        !state.running && !pending.is_empty(),
                        egui::Button::new(format!("🚀 开始合成 ({} 条)", pending.len())),
                    )
                    .clicked()
                {
                    if state.save_before_generate && store.is_dirty() {
                        let res = store.save_with_validator(&NativeCourseValidator);
                        state.logs.push(format!("💾 生成前保存：{}", res.message));
                    }
                    state.running = true;
                    state.cancel_flag = Arc::new(AtomicBool::new(false));
                    let cancel = state.cancel_flag.clone();
                    let cfg = state.cfg.clone();
                    let lang = store.bundle.index.language.clone();
                    let (tx, rx) = mpsc::channel();
                    state.rx = Some(rx);
                    rt.spawn(async move {
                        let total = pending.len();
                        let mut ok = 0usize;
                        let mut fail = 0usize;
                        let mut cancelled = false;
                        for (i, task) in pending.into_iter().enumerate() {
                            if cancel.load(Ordering::Relaxed) {
                                cancelled = true;
                                break;
                            }
                            match synthesize_minimax_mp3(&cfg, &lang, &task.text, &task.output_path)
                                .await
                            {
                                Ok(bytes) => {
                                    ok += 1;
                                    let _ = tx.send(AudioEvent::Progress(
                                        i + 1,
                                        total,
                                        format!("✓ {} ({} KB)", task.asset_ref, bytes / 1024),
                                    ));
                                }
                                Err(e) => {
                                    fail += 1;
                                    let _ = tx.send(AudioEvent::Progress(
                                        i + 1,
                                        total,
                                        format!("✕ {} — {e}", task.asset_ref),
                                    ));
                                }
                            }
                        }
                        let _ = tx.send(AudioEvent::Finished(ok, fail, cancelled));
                    });
                }
                if state.running && ui.button("⏹ 取消生成").clicked() {
                    state.cancel_flag.store(true, Ordering::Relaxed);
                }
            });

            ui.separator();
            ui.label(
                RichText::new(format!("扫描到 {} 条含文本听力素材：", state.tasks.len()))
                    .strong()
                    .color(BRAND_TEAL),
            );
            ScrollArea::vertical()
                .id_salt("tts_tasks_scroll")
                .max_height(190.0)
                .show(ui, |ui| {
                    for t in &state.tasks {
                        ui.horizontal(|ui| {
                            if t.exists_on_disk {
                                ui.colored_label(SUCCESS_GREEN, "✓ 已有");
                            } else {
                                ui.colored_label(WARN_AMBER, "⚠ 缺失");
                            }
                            ui.monospace(&t.asset_ref);
                            if t.exists_on_disk {
                                show_audio_preview_bar(
                                    ui,
                                    course_dir.as_deref(),
                                    &t.output_path.to_string_lossy(),
                                );
                            }
                            let preview: String = t.text.chars().take(36).collect();
                            ui.weak(preview);
                        });
                    }
                });

            if !state.logs.is_empty() {
                ui.separator();
                ScrollArea::vertical()
                    .id_salt("tts_logs_scroll")
                    .max_height(110.0)
                    .show(ui, |ui| {
                        for l in &state.logs {
                            let color = if l.contains('✕') {
                                DANGER_RED
                            } else if l.contains('✓') || l.contains('✅') {
                                SUCCESS_GREEN
                            } else {
                                ui.visuals().text_color()
                            };
                            ui.colored_label(color, l);
                        }
                    });
            }
        });

    state.open = open;
}
