//! MiniMax TTS Audio Generation Dialog:
//! - Editable model, voice_id, language_boost, emotion, text_normalization_mode, group_id
//! - Persists non-secret TTS preferences to `AppSettings` (API key stays session/env-only)
//! - Real cancel flag (`Arc<AtomicBool>`)
//! - Aborts generation if pre-generation save fails
//! - Automatic disk-existence refresh after completion + inline local playback preview
//!
//! Mirrors `retired-python-gui/src/dialogs/generate_audio_dialog.py` & `audio_controller.py`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};

use egui::{ComboBox, RichText, ScrollArea, TextEdit};
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use turna_course_core::{CourseStore, NativeCourseValidator};
use turna_media::{
    collect_listening_tts_targets_with_root, synthesize_minimax_mp3, ListeningAudioTask,
    TtsRequestConfig, SUPPORTED_MODELS, TTS_EMOTIONS, TTS_LANGUAGE_BOOSTS, TTS_NORMALIZATION_MODES,
    TTS_VOICE_CHOICES,
};

use crate::media_player::show_audio_preview_bar_for_lang;
use crate::settings::AppSettings;
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

const TTS_MAX_CONCURRENCY: usize = 3;

fn preview_slice(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}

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
    prefs_dirty: bool,
    scanning: bool,
    scan_rx: Option<mpsc::Receiver<Vec<ListeningAudioTask>>>,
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
            prefs_dirty: false,
            scanning: false,
            scan_rx: None,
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
        self.cancel_flag.store(true, Ordering::Relaxed);
        self.running = false;
        self.rx = None;
        self.tasks.clear();
        self.scanned = false;
        self.scanning = false;
        self.scan_rx = None;
        self.logs.clear();
    }

    pub fn scan(&mut self, store: &CourseStore, settings: &AppSettings) {
        self.scan_async(store, settings, None);
    }

    fn scan_async(
        &mut self,
        store: &CourseStore,
        settings: &AppSettings,
        ctx: Option<egui::Context>,
    ) {
        let Some(dir) = store.course_dir.clone() else {
            return;
        };
        let custom_root = {
            let s = settings.git_assets_repo_root.trim();
            (!s.is_empty()).then(|| PathBuf::from(s))
        };
        let bundle = store.bundle.clone();
        let (tx, rx) = mpsc::channel();
        self.scan_rx = Some(rx);
        self.scanned = true;
        self.scanning = true;
        std::thread::spawn(move || {
            let tasks = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                collect_listening_tts_targets_with_root(&bundle, &dir, custom_root.as_deref())
            }))
            .unwrap_or_default();
            let _ = tx.send(tasks);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    fn poll(&mut self, store: &CourseStore, settings: &AppSettings, ctx: &egui::Context) {
        let mut scan_done = false;
        if let Some(srx) = &self.scan_rx {
            match srx.try_recv() {
                Ok(tasks) => {
                    self.tasks = tasks;
                    self.scanning = false;
                    scan_done = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scanning = false;
                    scan_done = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if scan_done {
            self.scan_rx = None;
        }

        let mut done = false;
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(AudioEvent::Progress(cur, total, msg)) => {
                        self.logs.push(format!("[{cur}/{total}] {msg}"));
                    }
                    Ok(AudioEvent::Finished(ok, fail, cancelled)) => {
                        if cancelled {
                            self.logs
                                .push(format!("⏹ 已取消任务（已完成 {ok}，失败 {fail}）"));
                        } else {
                            self.logs.push(format!("✅ 批量合成结束：成功 {ok}，失败 {fail}"));
                        }
                        self.running = false;
                        done = true;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if self.running {
                            self.running = false;
                            self.logs
                                .push("✕ 音频合成后台任务异常中断，已停止等待".to_string());
                        }
                        done = true;
                        break;
                    }
                }
            }
        }
        if done {
            self.rx = None;
            self.scan_async(store, settings, Some(ctx.clone()));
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
    state.poll(store, settings, ctx);
    if state.running || state.scanning {
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
    }
    if !state.open {
        return;
    }
    state.load_prefs(settings);
    if !state.scanned {
        state.scan_async(store, settings, Some(ctx.clone()));
    }

    let course_dir = store.course_dir.clone();
    let lang = store.bundle.index.language.clone();
    let mut commit_prefs_now = false;
    let mut open = state.open;
    crate::ui_kit::responsive_window("生成听力音频 (MiniMax t2a_v2)", ctx, [760.0, 580.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            ScrollArea::vertical()
                .id_salt("audio_dialog_outer_scroll")
                .show(ui, |ui| {
            let fw = crate::ui_kit::clamped_field_width(ui, 220.0, 160.0);
            egui::Grid::new("tts_cfg_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("API Key (仅驻内存):");
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut state.cfg.api_key)
                                .password(true)
                                .hint_text("留空则读取 MINIMAX_API_KEY")
                                .desired_width(fw),
                        );
                        ui.label("Group ID:");
                        let gid_resp = ui.add(
                            TextEdit::singleline(&mut state.cfg.group_id)
                                .hint_text("可选 Header")
                                .desired_width(115.0),
                        );
                        if gid_resp.changed() {
                            state.prefs_dirty = true;
                        }
                        if gid_resp.lost_focus() && state.prefs_dirty {
                            commit_prefs_now = true;
                        }
                    });
                    ui.end_row();

                    ui.label("模型:");
                    ui.horizontal_wrapped(|ui| {
                        ComboBox::from_id_salt("tts_model_combo")
                            .selected_text(&state.cfg.model)
                            .width(fw.min(170.0))
                            .show_ui(ui, |ui| {
                                for m in SUPPORTED_MODELS {
                                    if ui
                                        .selectable_value(&mut state.cfg.model, (*m).to_string(), *m)
                                        .changed()
                                    {
                                        commit_prefs_now = true;
                                    }
                                }
                            });
                        let model_resp = ui.add(
                            TextEdit::singleline(&mut state.cfg.model).desired_width(fw.min(170.0)),
                        );
                        if model_resp.changed() {
                            state.prefs_dirty = true;
                        }
                        if model_resp.lost_focus() && state.prefs_dirty {
                            commit_prefs_now = true;
                        }
                    });
                    ui.end_row();

                    ui.label("音色 (voice_id):");
                    ui.horizontal_wrapped(|ui| {
                        let cur_label = TTS_VOICE_CHOICES
                            .iter()
                            .find(|(id, _)| *id == state.cfg.voice_id.as_str())
                            .map(|(_, l)| *l)
                            .unwrap_or(state.cfg.voice_id.as_str());
                        ComboBox::from_id_salt("tts_voice_combo")
                            .selected_text(cur_label)
                            .width(fw.min(190.0))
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
                                        commit_prefs_now = true;
                                    }
                                }
                            });
                        let voice_resp = ui.add(
                            TextEdit::singleline(&mut state.cfg.voice_id)
                                .desired_width(fw.min(170.0)),
                        );
                        if voice_resp.changed() {
                            state.prefs_dirty = true;
                        }
                        if voice_resp.lost_focus() && state.prefs_dirty {
                            commit_prefs_now = true;
                        }
                    });
                    ui.end_row();

                    ui.label("语种增强:");
                    ui.horizontal_wrapped(|ui| {
                        ComboBox::from_id_salt("tts_lang_boost_combo")
                            .selected_text(if state.cfg.language_boost.is_empty() {
                                "（按课程语言自动推断）"
                            } else {
                                state.cfg.language_boost.as_str()
                            })
                            .width(fw.min(190.0))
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
                                        commit_prefs_now = true;
                                    }
                                }
                            });
                        let lb_resp = ui.add(
                            TextEdit::singleline(&mut state.cfg.language_boost)
                                .hint_text("自定义如 Turkish / auto")
                                .desired_width(fw.min(170.0)),
                        );
                        if lb_resp.changed() {
                            state.prefs_dirty = true;
                        }
                        if lb_resp.lost_focus() && state.prefs_dirty {
                            commit_prefs_now = true;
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
                                        commit_prefs_now = true;
                                    }
                                }
                            });
                        let speed_resp = ui.add(
                            egui::DragValue::new(&mut state.cfg.speed)
                                .speed(0.05)
                                .range(0.5..=2.0)
                                .prefix("语速 "),
                        );
                        if speed_resp.changed() {
                            state.prefs_dirty = true;
                        }
                        if (speed_resp.drag_stopped() || speed_resp.lost_focus())
                            && state.prefs_dirty
                        {
                            commit_prefs_now = true;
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
                                        commit_prefs_now = true;
                                    }
                                }
                            });
                    });
                    ui.end_row();
                });

            if commit_prefs_now {
                state.save_prefs(settings);
                state.prefs_dirty = false;
            }

            ui.separator();
            ui.horizontal(|ui| {
                if ui.checkbox(&mut state.only_missing, "仅生成磁盘缺失的音频").changed() {
                    state.save_prefs(settings);
                    state.prefs_dirty = false;
                }
                ui.checkbox(&mut state.save_before_generate, "生成前先保存课程");
                if ui
                    .add_enabled(!state.scanning, egui::Button::new("🔄 重新扫描"))
                    .clicked()
                {
                    state.scan_async(store, settings, Some(ctx.clone()));
                }
                let pending_count = state
                    .tasks
                    .iter()
                    .filter(|t| !state.only_missing || !t.exists_on_disk)
                    .count();
                if ui
                    .add_enabled(
                        !state.running && !state.scanning && pending_count > 0,
                        egui::Button::new(format!("🚀 开始合成 ({pending_count} 条)")),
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
                        state.prefs_dirty = false;
                        let pending: Vec<ListeningAudioTask> = state
                            .tasks
                            .iter()
                            .filter(|t| !state.only_missing || !t.exists_on_disk)
                            .cloned()
                            .collect();
                        state.running = true;
                        state.cancel_flag = Arc::new(AtomicBool::new(false));
                        let cancel = state.cancel_flag.clone();
                        let cfg = Arc::new(state.cfg.clone());
                        let lang_arc = Arc::new(lang.clone());
                        let (tx, rx) = mpsc::channel();
                        state.rx = Some(rx);
                        let ctx_c = ctx.clone();
                        rt.spawn(async move {
                            let total = pending.len();
                            let sem = Arc::new(Semaphore::new(TTS_MAX_CONCURRENCY));
                            let ok_cnt = Arc::new(AtomicUsize::new(0));
                            let fail_cnt = Arc::new(AtomicUsize::new(0));
                            let done_cnt = Arc::new(AtomicUsize::new(0));
                            let mut handles = Vec::with_capacity(total);
                            for task in pending {
                                if cancel.load(Ordering::Relaxed) {
                                    break;
                                }
                                let Ok(permit) = sem.clone().acquire_owned().await else {
                                    break;
                                };
                                if cancel.load(Ordering::Relaxed) {
                                    drop(permit);
                                    break;
                                }
                                let cancel_t = cancel.clone();
                                let cfg_t = cfg.clone();
                                let lang_t = lang_arc.clone();
                                let tx_t = tx.clone();
                                let ok_t = ok_cnt.clone();
                                let fail_t = fail_cnt.clone();
                                let done_t = done_cnt.clone();
                                let ctx_t = ctx_c.clone();
                                handles.push(tokio::spawn(async move {
                                    let _permit = permit;
                                    if cancel_t.load(Ordering::Relaxed) {
                                        return;
                                    }
                                    match synthesize_minimax_mp3(
                                        &cfg_t,
                                        lang_t.as_str(),
                                        &task.text,
                                        &task.output_path,
                                    )
                                    .await
                                    {
                                        Ok(bytes) => {
                                            ok_t.fetch_add(1, Ordering::Relaxed);
                                            let cur = done_t.fetch_add(1, Ordering::Relaxed) + 1;
                                            let _ = tx_t.send(AudioEvent::Progress(
                                                cur,
                                                total,
                                                format!(
                                                    "✓ {} ({} KB)",
                                                    task.asset_ref,
                                                    bytes / 1024
                                                ),
                                            ));
                                        }
                                        Err(e) => {
                                            fail_t.fetch_add(1, Ordering::Relaxed);
                                            let cur = done_t.fetch_add(1, Ordering::Relaxed) + 1;
                                            let _ = tx_t.send(AudioEvent::Progress(
                                                cur,
                                                total,
                                                format!("✕ {} — {e}", task.asset_ref),
                                            ));
                                        }
                                    }
                                    ctx_t.request_repaint();
                                }));
                            }
                            for h in handles {
                                let _ = h.await;
                            }
                            let ok = ok_cnt.load(Ordering::Relaxed);
                            let fail = fail_cnt.load(Ordering::Relaxed);
                            let cancelled = cancel.load(Ordering::Relaxed);
                            let _ = tx.send(AudioEvent::Finished(ok, fail, cancelled));
                            ctx_c.request_repaint();
                        });
                    }
                }
                if state.running && ui.button("⏹ 取消生成").clicked() {
                    state.cancel_flag.store(true, Ordering::Relaxed);
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("扫描到 {} 条去重含文本听力素材：", state.tasks.len()))
                        .strong()
                        .color(BRAND_TEAL),
                );
                if state.scanning {
                    ui.spinner();
                    ui.weak("后台扫描中...");
                }
            });
            let total_tasks = state.tasks.len();
            ScrollArea::vertical()
                .id_salt("tts_tasks_scroll")
                .max_height(190.0)
                .show_rows(ui, 26.0, total_tasks, |ui, row_range| {
                    let start = row_range.start.min(total_tasks);
                    let end = row_range.end.min(total_tasks);
                    for idx in start..end {
                        let t = &state.tasks[idx];
                        ui.push_id(idx, |ui| {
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
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(preview_slice(&t.text, 36)).weak(),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                    }
                });

            if !state.logs.is_empty() {
                ui.separator();
                let total_logs = state.logs.len();
                ScrollArea::vertical()
                    .id_salt("tts_logs_scroll")
                    .max_height(110.0)
                    .show_rows(ui, 20.0, total_logs, |ui, row_range| {
                        let start = row_range.start.min(total_logs);
                        let end = row_range.end.min(total_logs);
                        for idx in start..end {
                            let l = &state.logs[idx];
                            ui.push_id(idx, |ui| {
                                let color = if l.contains('✕') {
                                    DANGER_RED
                                } else if l.contains('✓') || l.contains('✅') {
                                    SUCCESS_GREEN
                                } else {
                                    ui.visuals().text_color()
                                };
                                ui.add(egui::Label::new(RichText::new(l).color(color)).truncate());
                            });
                        }
                    });
            }
                });
        });

    if !open && state.prefs_dirty {
        state.save_prefs(settings);
        state.prefs_dirty = false;
    }
    state.open = open;
}
