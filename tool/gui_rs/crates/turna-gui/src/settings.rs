//! Persistent user preferences (TOML), session-only AI API Key, persistent rotating OperationLog,
//! and complete 8-tab Settings dialog (`Ctrl+,`).
//!
//! Mirrors `tool/gui/src/dialogs/settings/*` (8 tabs) & `infrastructure/operations_log.py`.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

use chrono::Local;
use egui::{ComboBox, Context, RichText, ScrollArea, TextEdit};
use serde::{Deserialize, Serialize};
use tokio::runtime::Runtime;
use turna_ai::AiClient;

use crate::theme::{apply_theme, ThemeMode, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub dark_mode: bool,
    pub theme_id: String,
    pub ui_scale: f32,
    pub telemetry_enabled: bool,

    // Editor
    pub max_undo: usize,
    pub auto_save_on_close: bool,
    pub recent_dirs: Vec<String>,
    pub sidebar_visible: bool,
    pub window_width: f32,
    pub window_height: f32,

    // AI configuration (persisted except API key!)
    pub ai_provider: String,
    pub ai_base_url: String,
    pub ai_model_chat: String,
    pub ai_model_json: String,
    pub ai_timeout_secs: u64,
    pub ai_temperature: f32,
    pub ai_max_retries: usize,
    pub ai_reasoning: bool,
    /// Session-only API key — NEVER persisted to disk.
    #[serde(skip)]
    pub ai_api_key_session: String,

    // Experience OS
    pub experience_mode: String, // "observer" | "copilot" | "active" | "immersive"
    pub experience_ambient_enabled: bool,
    pub experience_soft_autopilot_on_save: bool,
    pub experience_daily_budget_usd: f32,

    // Custom extraction prompts keyed by language pair (e.g. "tr->zh")
    pub extraction_prompts: BTreeMap<String, String>,

    // Git Library defaults
    pub git_bin: String,
    pub git_clone_root: String,
    pub git_default_lan_port: u16,
    pub git_ssh_key_path: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            dark_mode: true,
            theme_id: "dark".to_string(),
            ui_scale: 1.0,
            telemetry_enabled: false,
            max_undo: 100,
            auto_save_on_close: false,
            recent_dirs: Vec::new(),
            sidebar_visible: true,
            window_width: 1360.0,
            window_height: 840.0,
            ai_provider: "deepseek".to_string(),
            ai_base_url: "https://api.deepseek.com/v1".to_string(),
            ai_model_chat: "deepseek-v4.1-flash".to_string(),
            ai_model_json: "deepseek-v4.1-pro".to_string(),
            ai_timeout_secs: 120,
            ai_temperature: 0.4,
            ai_max_retries: 2,
            ai_reasoning: false,
            ai_api_key_session: String::new(),
            experience_mode: "copilot".to_string(),
            experience_ambient_enabled: true,
            experience_soft_autopilot_on_save: false,
            experience_daily_budget_usd: 5.0,
            extraction_prompts: BTreeMap::new(),
            git_bin: "git".to_string(),
            git_clone_root: String::new(),
            git_default_lan_port: 8765,
            git_ssh_key_path: String::new(),
        }
    }
}

impl AppSettings {
    pub fn config_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.config_dir().join("settings.toml"))
    }

    pub fn log_dir() -> PathBuf {
        directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.data_local_dir().join("logs"))
            .unwrap_or_else(|| PathBuf::from(".turna_logs"))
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
        if !self.theme_id.is_empty() {
            ThemeMode::from_id(&self.theme_id)
        } else if self.dark_mode {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.theme_id = mode.as_id().to_string();
        self.dark_mode = matches!(mode, ThemeMode::Dark | ThemeMode::HighContrastDark);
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
            max_retries: self.ai_max_retries,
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

#[derive(Debug)]
pub struct OperationLog {
    entries: VecDeque<OperationLogEntry>,
    log_path: PathBuf,
}

impl Default for OperationLog {
    fn default() -> Self {
        let dir = AppSettings::log_dir();
        let _ = fs::create_dir_all(&dir);
        let log_path = dir.join("operations.log");
        let mut entries = VecDeque::new();
        if let Ok(raw) = fs::read_to_string(&log_path) {
            for line in raw.lines().rev().take(500) {
                let parts: Vec<&str> = line.splitn(3, '\t').collect();
                if parts.len() == 3 {
                    entries.push_back(OperationLogEntry {
                        timestamp: parts[0].to_string(),
                        action: parts[1].to_string(),
                        detail: parts[2].to_string(),
                    });
                }
            }
        }
        Self { entries, log_path }
    }
}

impl OperationLog {
    pub fn record(&mut self, action: impl Into<String>, detail: impl Into<String>) {
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let act = action.into();
        let det = detail.into();
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.log_path) {
            let _ = writeln!(f, "{ts}\t{act}\t{det}");
        }
        self.entries.push_front(OperationLogEntry {
            timestamp: ts,
            action: act,
            detail: det,
        });
        while self.entries.len() > 500 {
            self.entries.pop_back();
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &OperationLogEntry> {
        self.entries.iter()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        let _ = fs::write(&self.log_path, "");
    }

    pub fn log_dir(&self) -> PathBuf {
        self.log_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(AppSettings::log_dir)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCategory {
    Appearance,
    Editor,
    Ai,
    AiUsage,
    Experience,
    ExtractionPrompt,
    GitLibrary,
    OperationLog,
}

pub struct SettingsDialogState {
    pub open: bool,
    pub category: SettingsCategory,
    pub conn_test_running: bool,
    pub conn_test_result: Option<(bool, String)>,
    conn_test_rx: Option<mpsc::Receiver<Result<String, String>>>,
    pub prompt_pair_key: String,
    pub prompt_draft: String,
    pub log_filter_cat: String,
    pub log_search: String,
}

impl Default for SettingsDialogState {
    fn default() -> Self {
        Self {
            open: false,
            category: SettingsCategory::Appearance,
            conn_test_running: false,
            conn_test_result: None,
            conn_test_rx: None,
            prompt_pair_key: "tr->zh".to_string(),
            prompt_draft: String::new(),
            log_filter_cat: String::new(),
            log_search: String::new(),
        }
    }
}

/// Returns `true` if settings were modified and should be re-applied.
pub fn show_settings_dialog(
    ctx: &Context,
    state: &mut SettingsDialogState,
    settings: &mut AppSettings,
    op_log: &mut OperationLog,
    ai_client: &Arc<AiClient>,
    rt: &Runtime,
) -> bool {
    if let Some(rx) = &state.conn_test_rx {
        if let Ok(res) = rx.try_recv() {
            state.conn_test_running = false;
            state.conn_test_rx = None;
            state.conn_test_result = Some(match res {
                Ok(m) => (true, m),
                Err(e) => (false, e),
            });
        }
    }
    if state.conn_test_running {
        ctx.request_repaint();
    }
    if !state.open {
        return false;
    }

    let mut changed = false;
    let mut open = state.open;

    egui::Window::new("⚙ 偏好与设置 (8-Tab 完整版)")
        .open(&mut open)
        .resizable(true)
        .default_size([740.0, 500.0])
        .show(ctx, |ui| {
            ui.columns(2, |cols| {
                // Left category navigation (all 8 tabs)
                cols[0].set_max_width(155.0);
                for (cat, label) in [
                    (SettingsCategory::Appearance, "🎨 外观"),
                    (SettingsCategory::Editor, "✏ 编辑器"),
                    (SettingsCategory::Ai, "🤖 AI 接口"),
                    (SettingsCategory::AiUsage, "📊 AI 用量"),
                    (SettingsCategory::Experience, "🧠 体验 OS"),
                    (SettingsCategory::ExtractionPrompt, "📝 抽取 Prompt"),
                    (SettingsCategory::GitLibrary, "🔗 Git 资源库"),
                    (SettingsCategory::OperationLog, "📜 操作日志"),
                ] {
                    cols[0].selectable_value(&mut state.category, cat, label);
                }

                // Right settings detail pane
                let ui = &mut cols[1];
                ScrollArea::vertical()
                    .id_salt("settings_detail_scroll")
                    .show(ui, |ui| match state.category {
                        SettingsCategory::Appearance => {
                            ui.heading("🎨 外观与主题");
                            ui.separator();
                            let mut cur = settings.theme_mode();
                            let prev = cur;
                            for mode in [
                                ThemeMode::Dark,
                                ThemeMode::Light,
                                ThemeMode::HighContrastDark,
                                ThemeMode::HighContrastLight,
                            ] {
                                ui.radio_value(&mut cur, mode, mode.label());
                            }
                            if cur != prev {
                                settings.set_theme_mode(cur);
                                apply_theme(ctx, cur);
                                settings.save();
                                changed = true;
                            }

                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.label("界面缩放:");
                                if ui
                                    .add(
                                        egui::Slider::new(&mut settings.ui_scale, 0.8..=1.5)
                                            .step_by(0.05)
                                            .suffix("x"),
                                    )
                                    .changed()
                                {
                                    ctx.set_pixels_per_point(settings.ui_scale);
                                    settings.save();
                                    changed = true;
                                }
                            });
                            if ui
                                .checkbox(
                                    &mut settings.telemetry_enabled,
                                    "开启本地脱敏遥测日志（仅本地保存，不上传网络）",
                                )
                                .changed()
                            {
                                settings.save();
                                changed = true;
                            }
                        }
                        SettingsCategory::Editor => {
                            ui.heading("✏ 编辑器与历史");
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("最大撤销步数 (Undo):");
                                if ui
                                    .add(egui::DragValue::new(&mut settings.max_undo).range(20..=500))
                                    .changed()
                                {
                                    settings.save();
                                    changed = true;
                                }
                            });
                            if ui
                                .checkbox(&mut settings.auto_save_on_close, "关闭窗口时自动保存未保存修改")
                                .changed()
                            {
                                settings.save();
                                changed = true;
                            }
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.strong(format!("最近打开仓库 ({} 条):", settings.recent_dirs.len()));
                                if ui.small_button("清空全部").clicked() {
                                    settings.recent_dirs.clear();
                                    settings.save();
                                    changed = true;
                                }
                            });
                            let mut rm_idx = None;
                            for (i, d) in settings.recent_dirs.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.monospace(d);
                                    if ui.small_button("✕").on_hover_text("移除此条记录").clicked() {
                                        rm_idx = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = rm_idx {
                                settings.recent_dirs.remove(i);
                                settings.save();
                                changed = true;
                            }
                        }
                        SettingsCategory::Ai => {
                            ui.heading("🤖 AI 接口配置");
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("供应商预设:");
                                for (id, label) in [
                                    ("deepseek", "DeepSeek"),
                                    ("mimo", "MiMo"),
                                    ("custom", "自定义 OpenAI 兼容"),
                                ] {
                                    if ui.selectable_label(settings.ai_provider == id, label).clicked() {
                                        settings.apply_provider_preset(id);
                                        settings.save();
                                        changed = true;
                                    }
                                }
                            });
                            ui.add_space(6.0);
                            egui::Grid::new("settings_ai_grid")
                                .num_columns(2)
                                .spacing([10.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("Base URL:");
                                    if ui.add(TextEdit::singleline(&mut settings.ai_base_url).desired_width(300.0)).changed() {
                                        settings.save();
                                        changed = true;
                                    }
                                    ui.end_row();

                                    ui.label("对话模型 (Chat):");
                                    if ui.add(TextEdit::singleline(&mut settings.ai_model_chat).desired_width(240.0)).changed() {
                                        settings.save();
                                        changed = true;
                                    }
                                    ui.end_row();

                                    ui.label("结构化模型 (JSON):");
                                    if ui.add(TextEdit::singleline(&mut settings.ai_model_json).desired_width(240.0)).changed() {
                                        settings.save();
                                        changed = true;
                                    }
                                    ui.end_row();

                                    ui.label("API Key (仅驻内存):");
                                    ui.add(
                                        TextEdit::singleline(&mut settings.ai_api_key_session)
                                            .password(true)
                                            .hint_text("安全策略：不落盘，仅当前会话有效")
                                            .desired_width(280.0),
                                    );
                                    ui.end_row();

                                    ui.label("超时 (秒) / 温度 / 重试:");
                                    ui.horizontal(|ui| {
                                        if ui.add(egui::DragValue::new(&mut settings.ai_timeout_secs).range(15..=600)).changed() {
                                            settings.save();
                                            changed = true;
                                        }
                                        if ui.add(egui::DragValue::new(&mut settings.ai_temperature).speed(0.05).range(0.0..=1.5)).changed() {
                                            settings.save();
                                            changed = true;
                                        }
                                        if ui.add(egui::DragValue::new(&mut settings.ai_max_retries).range(0..=5).prefix("重试 ")).changed() {
                                            settings.save();
                                            changed = true;
                                        }
                                    });
                                    ui.end_row();
                                });
                            if ui.checkbox(&mut settings.ai_reasoning, "启用推理/思考模式 (reasoning)").changed() {
                                settings.save();
                                changed = true;
                            }
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(!state.conn_test_running, egui::Button::new("🔌 测试连接"))
                                    .clicked()
                                {
                                    state.conn_test_running = true;
                                    state.conn_test_result = None;
                                    let client = ai_client.clone();
                                    let cfg = settings.to_ai_config();
                                    let (tx, rx) = mpsc::channel();
                                    state.conn_test_rx = Some(rx);
                                    rt.spawn(async move {
                                        let r = client
                                            .test_connection(&cfg)
                                            .await
                                            .map_err(|e| e.to_string());
                                        let _ = tx.send(r);
                                    });
                                }
                                if state.conn_test_running {
                                    ui.spinner();
                                }
                                if let Some((ok, msg)) = &state.conn_test_result {
                                    ui.colored_label(if *ok { SUCCESS_GREEN } else { DANGER_RED }, msg);
                                }
                            });
                        }
                        SettingsCategory::AiUsage => {
                            ui.heading("📊 AI 本地用量与费用统计");
                            ui.separator();
                            let snap = ai_client.usage.snapshot();
                            let cache_st = ai_client.cache.stats();
                            ui.label(format!("本次会话请求次数：{}", snap.requests));
                            ui.label(format!("Prompt Tokens：{}", snap.prompt_tokens));
                            ui.label(format!("Completion Tokens：{}", snap.completion_tokens));
                            ui.colored_label(
                                BRAND_TEAL,
                                RichText::new(format!("估算费用：${:.4} USD", snap.estimated_cost_usd)).strong(),
                            );
                            ui.separator();
                            ui.weak(format!(
                                "LRU 响应缓存：命中 {} 次 / 未命中 {} 次",
                                cache_st.hits, cache_st.misses
                            ));
                        }
                        SettingsCategory::Experience => {
                            ui.heading("🧠 Experience OS 侵入度与预算");
                            ui.separator();
                            ui.label("交互模式:");
                            let modes = [
                                ("observer", "Observer（仅观察，不主动弹出）"),
                                ("copilot", "Copilot（右侧助手 + 伴随建议，人工确认）"),
                                ("active", "Active（主动预演待应用卡片）"),
                                ("immersive", "Immersive（自动应用低风险规范化）"),
                            ];
                            ComboBox::from_id_salt("exp_mode_combo")
                                .selected_text(
                                    modes
                                        .iter()
                                        .find(|(k, _)| *k == settings.experience_mode.as_str())
                                        .map(|(_, l)| *l)
                                        .unwrap_or(&settings.experience_mode),
                                )
                                .width(340.0)
                                .show_ui(ui, |ui| {
                                    for (k, l) in modes {
                                        if ui
                                            .selectable_value(
                                                &mut settings.experience_mode,
                                                k.to_string(),
                                                l,
                                            )
                                            .changed()
                                        {
                                            settings.save();
                                            changed = true;
                                        }
                                    }
                                });
                            if ui
                                .checkbox(
                                    &mut settings.experience_ambient_enabled,
                                    "编辑器顶部显示非模态伴随建议条 (Ambient Banner)",
                                )
                                .changed()
                            {
                                settings.save();
                                changed = true;
                            }
                            if ui
                                .checkbox(
                                    &mut settings.experience_soft_autopilot_on_save,
                                    "保存前自动运行 Soft Autopilot 卫生规范化",
                                )
                                .changed()
                            {
                                settings.save();
                                changed = true;
                            }
                            ui.horizontal(|ui| {
                                ui.label("每日 AI 预算上限 ($ USD):");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut settings.experience_daily_budget_usd)
                                            .speed(0.5)
                                            .range(0.0..=100.0),
                                    )
                                    .changed()
                                {
                                    settings.save();
                                    changed = true;
                                }
                            });
                        }
                        SettingsCategory::ExtractionPrompt => {
                            ui.heading("📝 教材知识点抽取 Prompt 覆写");
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("语言对键:");
                                ui.add(
                                    TextEdit::singleline(&mut state.prompt_pair_key)
                                        .hint_text("如 tr->zh")
                                        .desired_width(120.0),
                                );
                                if ui.small_button("载入").clicked() {
                                    state.prompt_draft = settings
                                        .extraction_prompts
                                        .get(&state.prompt_pair_key)
                                        .cloned()
                                        .unwrap_or_default();
                                }
                                if ui.small_button("💾 保存覆写").clicked() {
                                    let k = state.prompt_pair_key.trim().to_string();
                                    if !k.is_empty() {
                                        settings
                                            .extraction_prompts
                                            .insert(k, state.prompt_draft.clone());
                                        settings.save();
                                        changed = true;
                                    }
                                }
                                if ui.small_button("🗑 删除覆写").clicked() {
                                    settings.extraction_prompts.remove(state.prompt_pair_key.trim());
                                    state.prompt_draft.clear();
                                    settings.save();
                                    changed = true;
                                }
                            });
                            ui.add(
                                TextEdit::multiline(&mut state.prompt_draft)
                                    .hint_text("留空则使用默认内置抽取 Prompt...")
                                    .desired_rows(8)
                                    .desired_width(f32::INFINITY),
                            );
                            if !settings.extraction_prompts.is_empty() {
                                ui.weak(format!(
                                    "已自定义语言对：{}",
                                    settings
                                        .extraction_prompts
                                        .keys()
                                        .cloned()
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                            }
                        }
                        SettingsCategory::GitLibrary => {
                            ui.heading("🔗 Git 资源库与局域网协作默认配置");
                            ui.separator();
                            egui::Grid::new("settings_git_grid")
                                .num_columns(2)
                                .spacing([10.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("Git 可执行路径:");
                                    if ui.add(TextEdit::singleline(&mut settings.git_bin).desired_width(240.0)).changed() {
                                        settings.save();
                                        changed = true;
                                    }
                                    ui.end_row();
                                    ui.label("默认克隆根目录:");
                                    if ui.add(TextEdit::singleline(&mut settings.git_clone_root).desired_width(280.0)).changed() {
                                        settings.save();
                                        changed = true;
                                    }
                                    ui.end_row();
                                    ui.label("LAN 共享默认端口:");
                                    if ui.add(egui::DragValue::new(&mut settings.git_default_lan_port).range(1024..=65535)).changed() {
                                        settings.save();
                                        changed = true;
                                    }
                                    ui.end_row();
                                    ui.label("SSH 密钥路径 (可选):");
                                    if ui.add(TextEdit::singleline(&mut settings.git_ssh_key_path).desired_width(280.0)).changed() {
                                        settings.save();
                                        changed = true;
                                    }
                                    ui.end_row();
                                });
                        }
                        SettingsCategory::OperationLog => {
                            ui.horizontal(|ui| {
                                ui.heading("📜 持久化操作日志");
                                if ui.small_button("清空").clicked() {
                                    op_log.clear();
                                }
                                ui.weak(format!("目录：{}", op_log.log_dir().display()));
                            });
                            ui.horizontal(|ui| {
                                ui.label("类别:");
                                ui.add(
                                    TextEdit::singleline(&mut state.log_filter_cat)
                                        .hint_text("如 保存 / 打开 / 校验")
                                        .desired_width(110.0),
                                );
                                ui.label("搜索:");
                                ui.add(
                                    TextEdit::singleline(&mut state.log_search)
                                        .hint_text("关键词...")
                                        .desired_width(160.0),
                                );
                            });
                            ui.separator();
                            let fc = state.log_filter_cat.trim().to_lowercase();
                            let sq = state.log_search.trim().to_lowercase();
                            for entry in op_log.iter() {
                                if !fc.is_empty() && !entry.action.to_lowercase().contains(&fc) {
                                    continue;
                                }
                                if !sq.is_empty()
                                    && !entry.detail.to_lowercase().contains(&sq)
                                    && !entry.action.to_lowercase().contains(&sq)
                                {
                                    continue;
                                }
                                ui.horizontal(|ui| {
                                    ui.weak(&entry.timestamp);
                                    ui.colored_label(BRAND_TEAL, RichText::new(&entry.action).strong());
                                    ui.label(&entry.detail);
                                });
                            }
                        }
                    });
            });
        });

    state.open = open;
    changed
}
