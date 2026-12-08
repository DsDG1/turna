//! Persistent user preferences (TOML), session-only AI API Key, operation log,
//! and dual-pane Settings dialog (`Ctrl+,`).

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use egui::{Context, RichText, ScrollArea};
use serde::{Deserialize, Serialize};

use crate::theme::{apply_theme, ThemeMode, BRAND_TEAL};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub dark_mode: bool,
    pub ui_scale: f32,
    pub max_undo: usize,
    pub recent_dirs: Vec<String>,
    pub sidebar_visible: bool,
    // AI configuration (persisted except API key!)
    pub ai_provider: String,
    pub ai_base_url: String,
    pub ai_model_chat: String,
    pub ai_model_json: String,
    pub ai_timeout_secs: u64,
    pub ai_temperature: f32,
    /// Session-only API key — NEVER persisted to disk.
    #[serde(skip)]
    pub ai_api_key_session: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            dark_mode: true,
            ui_scale: 1.0,
            max_undo: 100,
            recent_dirs: Vec::new(),
            sidebar_visible: true,
            ai_provider: "deepseek".to_string(),
            ai_base_url: "https://api.deepseek.com/v1".to_string(),
            ai_model_chat: "deepseek-v4.1-flash".to_string(),
            ai_model_json: "deepseek-v4.1-pro".to_string(),
            ai_timeout_secs: 120,
            ai_temperature: 0.4,
            ai_api_key_session: String::new(),
        }
    }
}

impl AppSettings {
    pub fn config_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.config_dir().join("settings.toml"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        toml::from_str::<Self>(&raw).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = toml::to_string_pretty(self) {
            let _ = fs::write(path, text);
        }
    }

    pub fn theme_mode(&self) -> ThemeMode {
        if self.dark_mode {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }

    pub fn record_recent_dir(&mut self, dir: &Path) {
        let s = dir.display().to_string();
        self.recent_dirs.retain(|x| x != &s);
        self.recent_dirs.insert(0, s);
        self.recent_dirs.truncate(10);
        self.save();
    }

    pub fn apply_provider_preset(&mut self, provider: &str) {
        self.ai_provider = provider.to_string();
        match provider {
            "deepseek" => {
                self.ai_base_url = "https://api.deepseek.com/v1".to_string();
                self.ai_model_chat = "deepseek-v4.1-flash".to_string();
                self.ai_model_json = "deepseek-v4.1-pro".to_string();
            }
            "mimo" => {
                self.ai_base_url = "https://api.xiaomimimo.com/v1".to_string();
                self.ai_model_chat = "mimo-v2.6".to_string();
                self.ai_model_json = "mimo-v2.6-pro".to_string();
            }
            _ => {}
        }
    }

    pub fn to_ai_config(&self) -> turna_ai::AiConfig {
        turna_ai::AiConfig {
            base_url: self.ai_base_url.clone(),
            api_key: self.ai_api_key_session.clone(),
            model_chat: self.ai_model_chat.clone(),
            model_json: self.ai_model_json.clone(),
            temperature: self.ai_temperature,
            timeout_secs: self.ai_timeout_secs,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct OperationLogEntry {
    pub timestamp: String,
    pub action: String,
    pub detail: String,
}

#[derive(Debug, Default)]
pub struct OperationLog {
    entries: VecDeque<OperationLogEntry>,
}

impl OperationLog {
    pub fn record(&mut self, action: impl Into<String>, detail: impl Into<String>) {
        self.entries.push_front(OperationLogEntry {
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            action: action.into(),
            detail: detail.into(),
        });
        while self.entries.len() > 200 {
            self.entries.pop_back();
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &OperationLogEntry> {
        self.entries.iter()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCategory {
    Appearance,
    Editor,
    Ai,
    OperationLog,
}

pub struct SettingsDialogState {
    pub open: bool,
    pub category: SettingsCategory,
}

impl Default for SettingsDialogState {
    fn default() -> Self {
        Self {
            open: false,
            category: SettingsCategory::Appearance,
        }
    }
}

/// Render the dual-pane settings modal (`Ctrl+,`). Returns `true` if settings were modified.
pub fn show_settings_dialog(
    ctx: &Context,
    state: &mut SettingsDialogState,
    settings: &mut AppSettings,
    op_log: &mut OperationLog,
) -> bool {
    if !state.open {
        return false;
    }
    let mut changed = false;
    let mut open = state.open;

    egui::Window::new("⚙ 偏好与设置")
        .open(&mut open)
        .resizable(true)
        .default_size([640.0, 440.0])
        .collapsible(false)
        .show(ctx, |ui| {
            ui.columns(2, |cols| {
                // Left category sidebar
                cols[0].set_max_width(150.0);
                cols[0].vertical(|ui| {
                    ui.label(RichText::new("设置分类").strong().color(BRAND_TEAL));
                    ui.separator();
                    ui.selectable_value(
                        &mut state.category,
                        SettingsCategory::Appearance,
                        "🎨 外观与缩放",
                    );
                    ui.selectable_value(
                        &mut state.category,
                        SettingsCategory::Editor,
                        "✏ 编辑器行为",
                    );
                    ui.selectable_value(
                        &mut state.category,
                        SettingsCategory::Ai,
                        "🤖 AI 接口配置",
                    );
                    ui.selectable_value(
                        &mut state.category,
                        SettingsCategory::OperationLog,
                        "📜 操作日志",
                    );
                });

                // Right settings form
                ScrollArea::vertical()
                    .id_salt("settings_content_scroll")
                    .show(&mut cols[1], |ui| match state.category {
                        SettingsCategory::Appearance => {
                            ui.heading("外观与缩放");
                            ui.add_space(6.0);
                            if ui
                                .checkbox(&mut settings.dark_mode, "深色主题 (Dark Mode)")
                                .changed()
                            {
                                apply_theme(ctx, settings.theme_mode());
                                changed = true;
                            }
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label("界面缩放 (80% - 150%):");
                                if ui
                                    .add(
                                        egui::Slider::new(&mut settings.ui_scale, 0.8..=1.5)
                                            .step_by(0.05)
                                            .suffix("x"),
                                    )
                                    .changed()
                                {
                                    ctx.set_pixels_per_point(settings.ui_scale);
                                    changed = true;
                                }
                            });
                            if ui.small_button("重置为 1.0x").clicked() {
                                settings.ui_scale = 1.0;
                                ctx.set_pixels_per_point(1.0);
                                changed = true;
                            }
                        }
                        SettingsCategory::Editor => {
                            ui.heading("编辑器行为");
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label("撤销历史上限 (10 - 500 步):");
                                let mut v = settings.max_undo as u32;
                                if ui
                                    .add(egui::DragValue::new(&mut v).range(10..=500))
                                    .changed()
                                {
                                    settings.max_undo = v as usize;
                                    changed = true;
                                }
                            });
                            ui.add_space(10.0);
                            ui.label(RichText::new("最近打开的课程目录").strong());
                            if settings.recent_dirs.is_empty() {
                                ui.weak("暂无记录");
                            } else {
                                for d in &settings.recent_dirs {
                                    ui.monospace(d);
                                }
                                if ui.small_button("清空最近记录").clicked() {
                                    settings.recent_dirs.clear();
                                    changed = true;
                                }
                            }
                        }
                        SettingsCategory::Ai => {
                            ui.heading("AI 接口配置 (M3 预置)");
                            ui.weak("API Key 仅存于当前会话内存，绝不写盘。");
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label("供应商预设:");
                                for (id, label) in [
                                    ("deepseek", "DeepSeek"),
                                    ("mimo", "MiMo"),
                                    ("custom", "自定义"),
                                ] {
                                    if ui
                                        .selectable_label(settings.ai_provider == id, label)
                                        .clicked()
                                    {
                                        settings.apply_provider_preset(id);
                                        changed = true;
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("Base URL:");
                                if ui.text_edit_singleline(&mut settings.ai_base_url).changed() {
                                    changed = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("Chat 模型:");
                                if ui
                                    .text_edit_singleline(&mut settings.ai_model_chat)
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("JSON 模型:");
                                if ui
                                    .text_edit_singleline(&mut settings.ai_model_json)
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("API Key (内存):");
                                ui.add(
                                    egui::TextEdit::singleline(&mut settings.ai_api_key_session)
                                        .password(true)
                                        .hint_text("仅本次会话有效"),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("超时 (秒):");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut settings.ai_timeout_secs)
                                            .range(5..=600),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                                ui.label("温度:");
                                if ui
                                    .add(
                                        egui::Slider::new(&mut settings.ai_temperature, 0.0..=2.0)
                                            .step_by(0.1),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                        }
                        SettingsCategory::OperationLog => {
                            ui.horizontal(|ui| {
                                ui.heading("操作日志");
                                if ui.small_button("清空").clicked() {
                                    op_log.clear();
                                }
                            });
                            ui.separator();
                            for entry in op_log.iter() {
                                ui.horizontal(|ui| {
                                    ui.monospace(&entry.timestamp);
                                    ui.strong(&entry.action);
                                    ui.label(&entry.detail);
                                });
                            }
                        }
                    });
            });
        });

    if changed {
        settings.save();
    }
    state.open = open;
    changed
}
