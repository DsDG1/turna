//! MiniMax TTS (`t2a_v2`) Listening Audio Generator modal dialog.
//!
//! Mirrors `tool/gui/src/dialogs/generate_audio_dialog.py`.

use std::sync::mpsc;

use egui::{Context, RichText, ScrollArea, TextEdit};
use tokio::runtime::Runtime;
use turna_course_core::CourseStore;
use turna_media::{
    collect_listening_tts_targets, derive_language_boost, synthesize_minimax_mp3,
    ListeningAudioTask, TtsRequestConfig, SUPPORTED_MODELS,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

enum AudioEvent {
    Progress(String),
    Done { ok: usize, fail: usize },
}

pub struct AudioDialogState {
    pub open: bool,
    pub cfg: TtsRequestConfig,
    pub tasks: Vec<ListeningAudioTask>,
    pub only_missing: bool,
    pub busy: bool,
    pub log_lines: Vec<String>,
    rx: mpsc::Receiver<AudioEvent>,
    tx: mpsc::Sender<AudioEvent>,
}

impl Default for AudioDialogState {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            open: false,
            cfg: TtsRequestConfig::default(),
            tasks: Vec::new(),
            only_missing: true,
            busy: false,
            log_lines: Vec::new(),
            rx,
            tx,
        }
    }
}

impl AudioDialogState {
    pub fn scan(&mut self, store: &CourseStore) {
        if let Some(dir) = &store.course_dir {
            self.tasks = collect_listening_tts_targets(&store.bundle, dir);
        }
    }

    fn poll(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                AudioEvent::Progress(line) => self.log_lines.push(line),
                AudioEvent::Done { ok, fail } => {
                    self.busy = false;
                    self.log_lines
                        .push(format!("批量生成结束：成功 {ok}，失败 {fail}"));
                }
            }
        }
    }
}

pub fn show_audio_dialog(
    ctx: &Context,
    state: &mut AudioDialogState,
    store: &CourseStore,
    rt: &Runtime,
) {
    if !state.open {
        return;
    }
    state.poll();

    let mut open = state.open;
    let lang = store.bundle.index.language.clone();
    let effective_boost = derive_language_boost(&lang, &state.cfg.language_boost);

    egui::Window::new("🔊 生成听力音频 (MiniMax t2a_v2)")
        .open(&mut open)
        .resizable(true)
        .default_size([660.0, 500.0])
        .show(ctx, |ui| {
            ui.weak("API Key 仅存于内存或环境变量 MINIMAX_API_KEY，绝不写盘。");
            ui.add_space(4.0);

            egui::Grid::new("minimax_tts_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("模型:");
                    egui::ComboBox::from_id_salt("tts_model_combo")
                        .selected_text(&state.cfg.model)
                        .show_ui(ui, |ui| {
                            for m in SUPPORTED_MODELS {
                                ui.selectable_value(&mut state.cfg.model, (*m).to_string(), *m);
                            }
                        });
                    ui.end_row();

                    ui.label("音色 (voice_id):");
                    ui.add(TextEdit::singleline(&mut state.cfg.voice_id).desired_width(240.0));
                    ui.end_row();

                    ui.label(format!("发音语言 Boost (当前推导: {effective_boost}):"));
                    ui.add(
                        TextEdit::singleline(&mut state.cfg.language_boost)
                            .hint_text("留空按课程语言自动推导")
                            .desired_width(200.0),
                    );
                    ui.end_row();

                    ui.label("语速 / 情绪:");
                    ui.horizontal(|ui| {
                        ui.add(egui::Slider::new(&mut state.cfg.speed, 0.5..=2.0).step_by(0.05));
                        ui.add(TextEdit::singleline(&mut state.cfg.emotion).desired_width(100.0));
                    });
                    ui.end_row();

                    ui.label("MiniMax API Key:");
                    ui.add(
                        TextEdit::singleline(&mut state.cfg.api_key)
                            .password(true)
                            .hint_text("留空则读取环境变量 MINIMAX_API_KEY")
                            .desired_width(280.0),
                    );
                    ui.end_row();
                });

            ui.horizontal(|ui| {
                ui.checkbox(&mut state.cfg.quality_normalization, "高质量文本规范化 (quality)");
                ui.checkbox(&mut state.only_missing, "仅生成磁盘缺失的音频");
            });

            ui.separator();
            let pending_count = state
                .tasks
                .iter()
                .filter(|t| !state.only_missing || !t.exists_on_disk)
                .count();

            ui.horizontal(|ui| {
                if ui.button("🔄 扫描课程听力音频").clicked() {
                    state.scan(store);
                }
                ui.label(format!(
                    "共 {} 条带原文音频，待生成 {} 条",
                    state.tasks.len(),
                    pending_count
                ));
                if ui
                    .add_enabled(!state.busy && pending_count > 0, egui::Button::new("▶ 开始合成 MP3"))
                    .clicked()
                {
                    let targets: Vec<ListeningAudioTask> = state
                        .tasks
                        .iter()
                        .filter(|t| !state.only_missing || !t.exists_on_disk)
                        .cloned()
                        .collect();
                    let cfg = state.cfg.clone();
                    let lang_c = lang.clone();
                    let tx = state.tx.clone();
                    let ctx_c = ctx.clone();
                    state.busy = true;
                    state.log_lines.clear();
                    rt.spawn(async move {
                        let mut ok = 0usize;
                        let mut fail = 0usize;
                        for task in targets {
                            match synthesize_minimax_mp3(&cfg, &lang_c, &task.text, &task.output_path).await {
                                Ok(bytes) => {
                                    ok += 1;
                                    let _ = tx.send(AudioEvent::Progress(format!(
                                        "✓ {} -> {} ({bytes} B)",
                                        task.asset_ref,
                                        task.output_path.display()
                                    )));
                                }
                                Err(e) => {
                                    fail += 1;
                                    let _ = tx.send(AudioEvent::Progress(format!(
                                        "✕ {} 失败: {e}",
                                        task.asset_ref
                                    )));
                                }
                            }
                            ctx_c.request_repaint();
                        }
                        let _ = tx.send(AudioEvent::Done { ok, fail });
                        ctx_c.request_repaint();
                    });
                }
                if state.busy {
                    ui.spinner();
                }
            });

            ui.separator();
            ScrollArea::vertical()
                .max_height(190.0)
                .id_salt("tts_log_scroll")
                .show(ui, |ui| {
                    if state.log_lines.is_empty() {
                        for t in &state.tasks {
                            let (badge, color) = if t.exists_on_disk {
                                ("已有", SUCCESS_GREEN)
                            } else {
                                ("缺失", WARN_AMBER)
                            };
                            ui.horizontal(|ui| {
                                ui.colored_label(color, format!("[{badge}]"));
                                ui.monospace(&t.asset_ref);
                                ui.weak(t.text.chars().take(50).collect::<String>());
                            });
                        }
                    } else {
                        for line in &state.log_lines {
                            let color = if line.starts_with('✕') {
                                DANGER_RED
                            } else if line.starts_with('✓') {
                                SUCCESS_GREEN
                            } else {
                                BRAND_TEAL
                            };
                            ui.colored_label(color, RichText::new(line).small());
                        }
                    }
                });
        });

    state.open = open;
}
