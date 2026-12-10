//! MiniMax TTS Audio Generation Dialog:
//! - Editable model, voice_id, language_boost, emotion, text_normalization_mode, group_id
//! - Persists non-secret TTS preferences to `AppSettings` (API key stays session/env-only)
//! - Real cancel flag (`Arc<AtomicBool>`)
//! - Aborts generation if pre-generation save fails
//! - Automatic disk-existence refresh after completion + inline local playback preview
//!
//! Mirrors `tool/gui/src/dialogs/generate_audio_dialog.py` & `audio_controller.py`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use egui::{ComboBox, RichText, ScrollArea, TextEdit};
use tokio::runtime::Runtime;
use turna_course_core::{CourseStore, NativeCourseValidator};
use turna_media::{
    collect_listening_tts_targets_with_root, synthesize_minimax_mp3, ListeningAudioTask,
    TtsRequestConfig, SUPPORTED_MODELS, TTS_EMOTIONS, TTS_LANGUAGE_BOOSTS, TTS_NORMALIZATION_MODES,
    TTS_VOICE_CHOICES,
};

use crate::media_player::show_audio_preview_bar_for_lang;
use crate::settings::AppSettings;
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
    pub prefs_loaded: bool,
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
            prefs_loaded: false,
            running: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            logs: Vec::new(),
            rx: None,
        }
    }
}

impl AudioDialogState {
    pub fn load_prefs(&mut self, settings: &AppSettings) {
        if self.prefs_loaded {
            return;
        }
        if !settings.tts_model.trim().is_empty() {
            self.cfg.model = settings.tts_model.clone();
        }
        if !settings.tts_voice_id.trim().is_empty() {
            self.cfg.voice_id = settings.tts_voice_id.clone();
        }
        self.cfg.language_boost = settings.tts_language_boost.clone();
        self.cfg.emotion = settings.tts_emotion.clone();
        if settings.tts_speed > 0.0 {
            self.cfg.speed = settings.tts_speed;
        }
        self.cfg.text_normalization_mode = settings.tts_normalization_mode.clone();
        self.cfg.quality_normalization = !self.cfg.text_normalization_mode.is_empty();
        if !settings.tts_group_id.trim().is_empty() && self.cfg.group_id.is_empty() {
            self.cfg.group_id = settings.tts_group_id.clone();
        }
        self.only_missing = settings.tts_only_missing;
        self.prefs_loaded = true;
    }

    pub fn save_prefs(&self, settings: &mut AppSettings) {
        settings.tts_model = self.cfg.model.clone();
        settings.tts_voice_id = self.cfg.voice_id.clone();
        settings.tts_language_boost = self.cfg.language_boost.clone();
        settings.tts_emotion = self.cfg.emotion.clone();
        settings.tts_speed = self.cfg.speed;
        settings.tts_normalization_mode = self.cfg.text_normalization_mode.clone();
        settings.tts_group_id = self.cfg.group_id.clone();
        settings.tts_only_missing = self.only_missing;
        settings.save();
    }

    pub fn reset_for_course_switch(&mut self) {
        self.tasks.clear();
        self.scanned = false;
        self.logs.clear();
    }

    pub fn scan(&mut self, store: &CourseStore, settings: &AppSettings) {
        if let Some(dir) = &store.course_dir {
            let custom_root = {
                let s = settings.git_assets_repo_root.trim();
                (!s.is_empty()).then(|| Path::new(s))
            };
            self.tasks = collect_listening_tts_targets_with_root(&store.bundle, dir, custom_root);
            self.scanned = true;
        }
    }

    fn poll(&mut self, store: &CourseStore, settings: &AppSettings) {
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
            self.scan(store, settings);
        }
    }
}

pub fn show_audio_dialog(
    ctx: &egui::Context,
    state: &mut AudioDialogState,
    store: &mut CourseStore,
    settings: &mut AppSettings,
    rt: &Runtime,
) {
    state.poll(store, settings);
    if state.running {
        ctx.request_repaint();
    }
    if !state.open {
        return;
    }
    state.load_prefs(settings);
    if !state.scanned {
        state.scan(store, settings);
    }

    let course_dir = store.course_dir.clone();
    let lang = store.bundle.index.language.clone();
    let mut prefs_dirty = false;
    let mut open = state.open;
    egui::Window::new("🔊 生成听力音频 (MiniMax t2a_v2)")
        .open(&mut open)
        .default_size([760.0, 580.0])
        .resizable(true)
        .show(ctx, |ui| {
            egui::Grid::new("tts_cfg_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("API Key (仅驻内存 / 读环境变量):");
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut state.cfg.api_key)
                                .password(true)
                                .hint_text("留空则读取 MINIMAX_API_KEY")
                                .desired_width(240.0),
                        );
                        ui.label("Group ID:");
                        if ui
                            .add(
                                TextEdit::singleline(&mut state.cfg.group_id)
                                    .hint_text("可选 Header")
                                    .desired_width(120.0),
                            )
                            .changed()
                        {
                            prefs_dirty = true;
                        }
                    });
                    ui.end_row();

                    ui.label("模型 (支持自定义):");
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt("tts_model_combo")
                            .selected_text(&state.cfg.model)
                            .width(170.0)
                            .show_ui(ui, |ui| {
                                for m in SUPPORTED_MODELS {
                                    if ui
                                        .selectable_value(&mut state.cfg.model, (*m).to_string(), *m)
                                        .changed()
                                    {
                                        prefs_dirty = true;
                                    }
                                }
                            });
                        if ui
                            .add(TextEdit::singleline(&mut state.cfg.model).desired_width(180.0))
                            .changed()
                        {
                            prefs_dirty = true;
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
                                    if ui
                                        .selectable_value(
                                            &mut state.cfg.voice_id,
                                            (*id).to_string(),
                                            *label,
                                        )
                                        .changed()
                                    {
                                        prefs_dirty = true;
                                    }
                                }
                            });
                        if ui
                            .add(TextEdit::singleline(&mut state.cfg.voice_id).desired_width(180.0))
                            .changed()
                        {
                            prefs_dirty = true;
                        }
                    });
                    ui.end_row();

                    ui.label("语种增强 (language_boost):");
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt("tts_lang_boost_combo")
                            .selected_text(if state.cfg.language_boost.is_empty() {
                                "（按课程语言自动推断）"
                            } else {
                                state.cfg.language_boost.as_str()
                            })
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                for lb in TTS_LANGUAGE_BOOSTS {
                                    let label = if lb.is_empty() {
                                        "（按课程语言自动推断）"
                                    } else {
                                        *lb
                                    };
                                    if ui
                                        .selectable_value(
                                            &mut state.cfg.language_boost,
                                            (*lb).to_string(),
                                            label,
                                        )
                                        .changed()
                                    {
                                        prefs_dirty = true;
                                    }
                                }
                            });
                        if ui
                            .add(
                                TextEdit::singleline(&mut state.cfg.language_boost)
                                    .hint_text("自定义如 Turkish / auto")
                                    .desired_width(180.0),
                            )
                            .changed()
                        {
                            prefs_dirty = true;
                        }
                    });
                    ui.end_row();

                    ui.label("情绪 / 语速 / 规范化:");
                    ui.horizontal_wrapped(|ui| {
                        let em_label = TTS_EMOTIONS
                            .iter()
                            .find(|(k, _)| *k == state.cfg.emotion.as_str())
                            .map(|(_, l)| *l)
                            .unwrap_or(state.cfg.emotion.as_str());
                        ComboBox::from_id_salt("tts_emotion_combo")
                            .selected_text(em_label)
                            .width(130.0)
                            .show_ui(ui, |ui| {
                                for (k, l) in TTS_EMOTIONS {
                                    if ui
                                        .selectable_value(
                                            &mut state.cfg.emotion,
                                            (*k).to_string(),
                                            *l,
                                        )
                                        .changed()
                                    {
                                        prefs_dirty = true;
                                    }
                                }
                            });
                        if ui
                            .add(
                                egui::DragValue::new(&mut state.cfg.speed)
                                    .speed(0.05)
                                    .range(0.5..=2.0)
                                    .prefix("语速 "),
                            )
                            .changed()
                        {
                            prefs_dirty = true;
                        }
                        let norm_label = TTS_NORMALIZATION_MODES
                            .iter()
                            .find(|(k, _)| *k == state.cfg.text_normalization_mode.as_str())
                            .map(|(_, l)| *l)
                            .unwrap_or(state.cfg.text_normalization_mode.as_str());
                        ComboBox::from_id_salt("tts_norm_combo")
                            .selected_text(norm_label)
                            .width(165.0)
                            .show_ui(ui, |ui| {
                                for (k, l) in TTS_NORMALIZATION_MODES {
                                    if ui
                                        .selectable_value(
                                            &mut state.cfg.text_normalization_mode,
                                            (*k).to_string(),
                                            *l,
                                        )
                                        .changed()
                                    {
                                        state.cfg.quality_normalization = !k.is_empty();
                                        prefs_dirty = true;
                                    }
                                }
                            });
                    });
                    ui.end_row();
                });

            if prefs_dirty {
                state.save_prefs(settings);
            }

            ui.separator();
            ui.horizontal(|ui| {
                if ui.checkbox(&mut state.only_missing, "仅生成磁盘缺失的音频").changed() {
                    state.save_prefs(settings);
                }
                ui.checkbox(&mut state.save_before_generate, "生成前先保存课程");
                if ui.button("🔄 重新扫描").clicked() {
                    state.scan(store, settings);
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
                    let mut can_start = true;
                    if state.save_before_generate && store.is_dirty() {
                        let res = store.save_with_validator(&NativeCourseValidator);
                        if res.ok {
                            state.logs.push(format!("💾 生成前保存成功：{}", res.message));
                        } else {
                            state.logs.push(format!(
                                "✕ 生成前保存失败，已中止合成：{}",
                                res.message
                            ));
                            can_start = false;
                        }
                    }
                    if can_start {
                        state.save_prefs(settings);
                        state.running = true;
                        state.cancel_flag = Arc::new(AtomicBool::new(false));
                        let cancel = state.cancel_flag.clone();
                        let cfg = state.cfg.clone();
                        let lang_clone = lang.clone();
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
                                match synthesize_minimax_mp3(
                                    &cfg,
                                    &lang_clone,
                                    &task.text,
                                    &task.output_path,
                                )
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
                }
                if state.running && ui.button("⏹ 取消生成").clicked() {
                    state.cancel_flag.store(true, Ordering::Relaxed);
                }
            });

            ui.separator();
            ui.label(
                RichText::new(format!("扫描到 {} 条去重含文本听力素材：", state.tasks.len()))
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
                                show_audio_preview_bar_for_lang(
                                    ui,
                                    course_dir.as_deref(),
                                    &lang,
                                    &t.asset_ref,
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
