//! Persistent user preferences (TOML), session-only AI API Key, rotating dual-stream JSONL
//! OperationLog (8 MB rotate / 7-day retention / secret & path redaction), and complete
//! transactional OK/Apply/Cancel 8-tab Settings dialog (`Ctrl+,`).
//!
//! Mirrors `tool/gui/src/dialogs/settings/*` (8 tabs) & `infrastructure/operations_log.py`.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, SystemTime};

use chrono::Local;
use egui::{ComboBox, Context, Key, RichText, ScrollArea, TextEdit};
use serde::{Deserialize, Serialize};
use tokio::runtime::Runtime;
use turna_ai::{
    migrate_deprecated_model, AiClient, KnowledgePromptTemplates, EXTRACTION_PROMPT_BLOCKS,
    PROVIDER_PRESETS,
};
use turna_experience::{redact_memory_text, ContextBus, ExperienceFeatureFlags, ExperienceMode};

use crate::theme::{
    apply_theme_with_density, apply_ui_scale, palette, ThemeMode, BRAND_TEAL, DANGER_RED,
    SUCCESS_GREEN, WARN_AMBER,
};
use crate::ui_kit::{
    accent_card, clamped_field_width, clamped_width, flexible_scroll_height, primary_button,
    responsive_action_row, responsive_split_sidebar, responsive_window, secondary_button,
};

const LOG_ROTATE_BYTES: u64 = 8 * 1024 * 1024;
const LOG_RETENTION_DAYS: u64 = 7;
const LOG_TAIL_READ_BYTES: u64 = 256 * 1024;

/// Atomically write `bytes` to `path` (same-directory temp file + rename, with a backup swap
/// on Windows where rename-over-existing fails). Prevents truncated settings/layout files on
/// crash or power loss.
pub(crate) fn atomic_write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp-{}", std::process::id()));
    {
        let mut f = File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    #[cfg(target_os = "windows")]
    {
        if path.exists() {
            let bak = path.with_file_name(format!(".{file_name}.bak"));
            let _ = fs::remove_file(&bak);
            fs::rename(path, &bak)?;
            match fs::rename(&tmp_path, path) {
                Ok(()) => {
                    let _ = fs::remove_file(&bak);
                    return Ok(());
                }
                Err(e) => {
                    let _ = fs::rename(&bak, path);
                    let _ = fs::remove_file(&tmp_path);
                    return Err(e);
                }
            }
        }
    }
    fs::rename(&tmp_path, path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        e
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub dark_mode: bool,
    pub theme_id: String,
    /// `"comfortable"` | `"compact"`
    pub ui_density: String,
    pub ui_scale: f32,
    pub telemetry_enabled: bool,

    // Editor & Window geometry
    pub max_undo: usize,
    pub auto_save_on_close: bool,
    pub recent_dirs: Vec<String>,
    pub recent_dir_timestamps: BTreeMap<String, i64>,
    pub last_init_dir: String,
    pub last_settings_page: String,
    pub sidebar_visible: bool,
    pub window_width: f32,
    pub window_height: f32,
    pub window_pos_x: Option<f32>,
    pub window_pos_y: Option<f32>,
    pub window_maximized: bool,

    // AI configuration (persisted except API key!)
    pub ai_provider: String,
    pub ai_base_url: String,
    pub ai_model_chat: String,
    pub ai_model_json: String,
    pub ai_timeout_secs: u64,
    pub ai_temperature: f32,
    pub ai_max_retries: usize,
    pub ai_reasoning: bool,
    pub ai_schema_strictness: String,
    pub ai_cache_enabled: bool,
    pub ai_fill_needs_review: bool,
    pub ai_max_parallel_lessons: usize,
    pub ai_pipeline_default_mode: String,
    /// Session-only API key — NEVER persisted to disk.
    #[serde(skip)]
    pub ai_api_key_session: String,

    // Experience OS
    pub experience_mode: String, // "observer" | "copilot" | "active" | "immersive"
    pub experience_ambient_enabled: bool,
    pub experience_soft_autopilot_on_save: bool,
    pub experience_immersive_full_auto: bool,
    pub experience_immersive_opaque: bool,
    pub experience_preview_fix_suggest: bool,
    pub experience_daily_budget_usd: f32,
    pub experience_flags: ExperienceFeatureFlags,
    pub voice_whisper_cli: String,

    // Custom extraction prompts keyed by language pair (e.g. "tr->zh")
    pub extraction_prompts: BTreeMap<String, String>,

    // Git Library defaults
    pub git_bin: String,
    pub git_clone_root: String,
    pub git_default_lang_code: String,
    pub git_timeout_secs: u64,
    pub git_assets_repo_root: String,
    pub git_default_lan_port: u16,
    pub git_lan_bind_address: String,
    pub git_lan_token: String,
    pub git_ssh_key_path: String,

    // Non-secret MiniMax TTS defaults (API key is NEVER stored here)
    pub tts_model: String,
    pub tts_voice_id: String,
    pub tts_language_boost: String,
    pub tts_emotion: String,
    pub tts_speed: f32,
    pub tts_normalization_mode: String,
    pub tts_group_id: String,
    pub tts_only_missing: bool,

    // Web Preview SSH alias
    pub preview_ssh_target: String,

    /// Optional test/sandbox config path override — NEVER persisted to disk.
    #[serde(skip)]
    pub config_path_override: Option<PathBuf>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            dark_mode: true,
            theme_id: "dark".to_string(),
            ui_density: "comfortable".to_string(),
            ui_scale: 1.0,
            telemetry_enabled: false,
            max_undo: 100,
            auto_save_on_close: false,
            recent_dirs: Vec::new(),
            recent_dir_timestamps: BTreeMap::new(),
            last_init_dir: String::new(),
            last_settings_page: "appearance".to_string(),
            sidebar_visible: true,
            window_width: 1360.0,
            window_height: 840.0,
            window_pos_x: None,
            window_pos_y: None,
            window_maximized: false,
            ai_provider: "deepseek".to_string(),
            ai_base_url: "https://api.deepseek.com/v1".to_string(),
            ai_model_chat: "deepseek-v4.1-flash".to_string(),
            ai_model_json: "deepseek-v4.1-flash".to_string(),
            ai_timeout_secs: 120,
            ai_temperature: 0.4,
            ai_max_retries: 2,
            ai_reasoning: false,
            ai_schema_strictness: "auto".to_string(),
            ai_cache_enabled: true,
            ai_fill_needs_review: false,
            ai_max_parallel_lessons: 3,
            ai_pipeline_default_mode: "refine".to_string(),
            ai_api_key_session: String::new(),
            experience_mode: "copilot".to_string(),
            experience_ambient_enabled: true,
            experience_soft_autopilot_on_save: false,
            experience_immersive_full_auto: true,
            experience_immersive_opaque: true,
            experience_preview_fix_suggest: true,
            experience_daily_budget_usd: 5.0,
            experience_flags: ExperienceFeatureFlags::default(),
            voice_whisper_cli: String::new(),
            extraction_prompts: BTreeMap::new(),
            git_bin: "git".to_string(),
            git_clone_root: String::new(),
            git_default_lang_code: "tr".to_string(),
            git_timeout_secs: 120,
            git_assets_repo_root: String::new(),
            git_default_lan_port: 8765,
            git_lan_bind_address: "127.0.0.1".to_string(),
            git_lan_token: String::new(),
            git_ssh_key_path: String::new(),
            tts_model: "speech-2.8-hd".to_string(),
            tts_voice_id: "English_Graceful_Lady".to_string(),
            tts_language_boost: String::new(),
            tts_emotion: String::new(),
            tts_speed: 0.9,
            tts_normalization_mode: "quality".to_string(),
            tts_group_id: String::new(),
            tts_only_missing: true,
            preview_ssh_target: "turna".to_string(),
            config_path_override: None,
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

    pub fn is_compact(&self) -> bool {
        self.ui_density.eq_ignore_ascii_case("compact")
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        Self::load_from_path(&path)
    }

    fn load_from_path(path: &Path) -> Self {
        let mut settings = match fs::read_to_string(path) {
            Ok(raw) => match toml::from_str::<Self>(&raw) {
                Ok(parsed) => parsed,
                Err(_) => {
                    // Preserve the unreadable file for manual recovery instead of silently
                    // overwriting it with defaults on the next save.
                    let backup = path.with_file_name(format!(
                        "settings.corrupt-{}.toml",
                        Local::now().format("%Y%m%d-%H%M%S")
                    ));
                    let _ = fs::rename(path, backup);
                    let mut migrated = Self::default();
                    migrated.try_import_legacy_qsettings();
                    migrated
                }
            },
            Err(_) => {
                let mut migrated = Self::default();
                migrated.try_import_legacy_qsettings();
                migrated
            }
        };
        settings.migrate_deprecated_fields();
        settings
    }

    pub fn migrate_deprecated_fields(&mut self) {
        if self.ai_provider.eq_ignore_ascii_case("kimi") {
            self.ai_provider = "moonshot".to_string();
        }
        let chat_mig = migrate_deprecated_model(&self.ai_model_chat);
        if chat_mig != self.ai_model_chat {
            self.ai_model_chat = chat_mig;
        }
        let json_mig = migrate_deprecated_model(&self.ai_model_json);
        if json_mig != self.ai_model_json {
            self.ai_model_json = json_mig;
        }
    }

    /// Best-effort one-time non-destructive migration of non-secret preferences from legacy
    /// Python PySide6 QSettings (`HKCU\Software\Turna\CourseEditor` on Windows or INI on Unix).
    /// API keys are NEVER imported from legacy plaintext storage.
    fn try_import_legacy_qsettings(&mut self) {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let out = std::process::Command::new("reg")
                .args(["query", r"HKCU\Software\Turna\CourseEditor", "/s"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            if let Ok(o) = out {
                if o.status.success() {
                    let stdout = String::from_utf8_lossy(&o.stdout);
                    for line in stdout.lines() {
                        let trimmed = line.trim();
                        if let Some((key, rest)) = trimmed.split_once("REG_SZ") {
                            let k = key.trim().to_ascii_lowercase();
                            let v = rest.trim();
                            if v.is_empty() || k.contains("key") || k.contains("token") {
                                continue;
                            }
                            match k.as_str() {
                                "theme" | "theme_id" => self.theme_id = v.to_string(),
                                "ai_provider" | "provider" => self.ai_provider = v.to_string(),
                                "ai_base_url" | "base_url" => self.ai_base_url = v.to_string(),
                                "ai_model_chat" | "model_chat" => self.ai_model_chat = v.to_string(),
                                "ai_model_json" | "model_json" => self.ai_model_json = v.to_string(),
                                "git_bin" => self.git_bin = v.to_string(),
                                "git_clone_root" => self.git_clone_root = v.to_string(),
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = self;
        }
    }

    pub fn save(&self) {
        let Some(path) = self.config_path_override.clone().or_else(Self::config_path) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = toml::to_string_pretty(self) {
            let _ = atomic_write_file(&path, text.as_bytes());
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
        self.recent_dirs.insert(0, s.clone());
        self.recent_dirs.truncate(10);
        self.recent_dir_timestamps
            .insert(s, chrono::Utc::now().timestamp());
        self.recent_dir_timestamps
            .retain(|k, _| self.recent_dirs.contains(k));
        self.save();
    }

    pub fn recent_dir_relative_time(&self, dir: &str) -> Option<String> {
        let ts = *self.recent_dir_timestamps.get(dir)?;
        let now = chrono::Utc::now().timestamp();
        let diff = (now - ts).max(0);
        Some(if diff < 60 {
            "刚刚".to_string()
        } else if diff < 3600 {
            format!("{} 分钟前", diff / 60)
        } else if diff < 86400 {
            format!("{} 小时前", diff / 3600)
        } else {
            format!("{} 天前", diff / 86400)
        })
    }

    pub fn apply_provider_preset(&mut self, provider: &str) {
        if let Some(p) = turna_ai::find_provider_preset(provider) {
            self.ai_provider = p.id.to_string();
            self.ai_base_url = p.base_url.to_string();
            self.ai_model_chat = p.model_chat.to_string();
            self.ai_model_json = p.model_json.to_string();
            self.ai_reasoning = matches!(p.id, "deepseek" | "mimo");
        } else {
            self.ai_provider = provider.to_string();
        }
    }

    pub fn to_ai_config(&self) -> turna_ai::AiConfig {
        let strictness = match self.ai_schema_strictness.trim().to_ascii_lowercase().as_str() {
            "on" => turna_ai::SchemaStrictness::On,
            "off" => turna_ai::SchemaStrictness::Off,
            _ => turna_ai::SchemaStrictness::Auto,
        };
        let mut cfg = turna_ai::AiConfig {
            provider_id: self.ai_provider.clone(),
            base_url: self.ai_base_url.clone(),
            api_key: self.ai_api_key_session.clone(),
            model_chat: self.ai_model_chat.clone(),
            model_json: self.ai_model_json.clone(),
            temperature: self.ai_temperature,
            timeout_secs: self.ai_timeout_secs,
            max_retries: self.ai_max_retries,
            schema_strictness: strictness,
            cache_enabled: self.ai_cache_enabled,
            reasoning: self.ai_reasoning,
            fill_needs_review: self.ai_fill_needs_review,
            max_parallel_lessons: self.ai_max_parallel_lessons.clamp(1, 8),
            pipeline_default_mode: self.ai_pipeline_default_mode.clone(),
        };
        turna_ai::migrate_legacy_ai_config(&mut cfg);
        cfg
    }

    pub fn to_policy_config(&self) -> turna_experience::PolicyConfig {
        let mut flags = self.experience_flags.clone();
        flags.ambient_banner = self.experience_ambient_enabled;
        flags.soft_autopilot_on_save = self.experience_soft_autopilot_on_save;
        flags.immersive_full_auto = self.experience_immersive_full_auto;
        flags.immersive_opaque = self.experience_immersive_opaque;
        flags.preview_fix_suggest = self.experience_preview_fix_suggest;
        turna_experience::PolicyConfig {
            mode: ExperienceMode::from_str_id(&self.experience_mode),
            daily_ai_budget_usd: self.experience_daily_budget_usd as f64,
            flags,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationLogEntry {
    pub timestamp: String,
    pub action: String,
    pub detail: String,
}

enum LogWriteCmd {
    Append {
        log_path: PathBuf,
        telemetry_path: Option<PathBuf>,
        line: String,
    },
    Clear {
        log_path: PathBuf,
    },
    PurgeExpired {
        dir: PathBuf,
    },
    Flush(mpsc::Sender<()>),
}

static LOG_WRITER: OnceLock<mpsc::Sender<LogWriteCmd>> = OnceLock::new();

fn log_writer() -> &'static mpsc::Sender<LogWriteCmd> {
    LOG_WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<LogWriteCmd>();
        let _ = std::thread::Builder::new()
            .name("turna-oplog-writer".to_string())
            .spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        LogWriteCmd::Append {
                            log_path,
                            telemetry_path,
                            line,
                        } => {
                            rotate_if_oversize(&log_path);
                            if let Ok(mut f) =
                                OpenOptions::new().create(true).append(true).open(&log_path)
                            {
                                let _ = writeln!(f, "{line}");
                            }
                            if let Some(tel_path) = telemetry_path {
                                rotate_if_oversize(&tel_path);
                                if let Ok(mut f) =
                                    OpenOptions::new().create(true).append(true).open(&tel_path)
                                {
                                    let _ = writeln!(f, "{line}");
                                }
                            }
                        }
                        LogWriteCmd::Clear { log_path } => {
                            let _ = fs::write(&log_path, "");
                        }
                        LogWriteCmd::PurgeExpired { dir } => {
                            purge_expired_logs(&dir);
                        }
                        LogWriteCmd::Flush(ack) => {
                            let _ = ack.send(());
                        }
                    }
                }
            });
        tx
    })
}

fn read_log_tail(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len <= LOG_TAIL_READ_BYTES {
        let mut buf = Vec::with_capacity(len as usize);
        file.read_to_end(&mut buf)?;
        return Ok(String::from_utf8_lossy(&buf).into_owned());
    }
    file.seek(SeekFrom::End(-(LOG_TAIL_READ_BYTES as i64)))?;
    let mut buf = Vec::with_capacity(LOG_TAIL_READ_BYTES as usize + 64);
    file.read_to_end(&mut buf)?;
    // Skip past the first newline so we never parse a partial line split by the byte seek
    let start = buf
        .iter()
        .position(|&b| b == b'\n')
        .map(|pos| pos + 1)
        .unwrap_or(0);
    Ok(String::from_utf8_lossy(&buf[start..]).into_owned())
}

#[derive(Debug)]
pub struct OperationLog {
    entries: VecDeque<OperationLogEntry>,
    log_path: PathBuf,
    telemetry_path: PathBuf,
    rev: u64,
}

impl Drop for OperationLog {
    fn drop(&mut self) {
        self.flush();
    }
}

impl Default for OperationLog {
    fn default() -> Self {
        Self::with_dir(AppSettings::log_dir())
    }
}

impl OperationLog {
    pub fn with_dir(dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&dir);
        let _ = log_writer().send(LogWriteCmd::PurgeExpired { dir: dir.clone() });
        let log_path = dir.join("operations.jsonl");
        let telemetry_path = dir.join("telemetry.jsonl");
        let mut log = Self {
            entries: VecDeque::new(),
            log_path,
            telemetry_path,
            rev: 0,
        };
        log.reload();
        log
    }

    /// Block briefly until any queued background log writes have reached disk.
    pub fn flush(&self) {
        if let Some(tx) = LOG_WRITER.get() {
            let (ack_tx, ack_rx) = mpsc::channel();
            if tx.send(LogWriteCmd::Flush(ack_tx)).is_ok() {
                let _ = ack_rx.recv_timeout(Duration::from_secs(2));
            }
        }
    }

    #[inline]
    pub fn revision(&self) -> u64 {
        self.rev
    }

    #[inline]
    pub fn get(&self, idx: usize) -> Option<&OperationLogEntry> {
        self.entries.get(idx)
    }

    pub fn reload(&mut self) {
        self.flush();
        self.entries.clear();
        if let Ok(raw) = read_log_tail(&self.log_path) {
            for line in raw.lines().rev().take(500) {
                if let Ok(entry) = serde_json::from_str::<OperationLogEntry>(line) {
                    self.entries.push_back(entry);
                } else {
                    let parts: Vec<&str> = line.splitn(3, '\t').collect();
                    if parts.len() == 3 {
                        self.entries.push_back(OperationLogEntry {
                            timestamp: parts[0].to_string(),
                            action: parts[1].to_string(),
                            detail: parts[2].to_string(),
                        });
                    }
                }
            }
        }
        self.rev = self.rev.wrapping_add(1);
    }

    pub fn record(&mut self, action: impl Into<String>, detail: impl Into<String>) {
        self.record_with_telemetry(action, detail, false);
    }

    pub fn record_with_telemetry(
        &mut self,
        action: impl Into<String>,
        detail: impl Into<String>,
        write_telemetry: bool,
    ) {
        let entry = OperationLogEntry {
            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            action: redact_memory_text(&action.into()),
            detail: redact_memory_text(&detail.into()),
        };
        if let Ok(line) = serde_json::to_string(&entry) {
            let _ = log_writer().send(LogWriteCmd::Append {
                log_path: self.log_path.clone(),
                telemetry_path: write_telemetry.then(|| self.telemetry_path.clone()),
                line,
            });
        }
        self.entries.push_front(entry);
        while self.entries.len() > 500 {
            self.entries.pop_back();
        }
        self.rev = self.rev.wrapping_add(1);
    }

    pub fn iter(&self) -> impl Iterator<Item = &OperationLogEntry> {
        self.entries.iter()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Clear ONLY `operations.jsonl` and in-memory log entries, preserving `telemetry.jsonl`.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.rev = self.rev.wrapping_add(1);
        let _ = log_writer().send(LogWriteCmd::Clear {
            log_path: self.log_path.clone(),
        });
    }

    pub fn log_dir(&self) -> PathBuf {
        self.log_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(AppSettings::log_dir)
    }
}

fn rotate_if_oversize(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() >= LOG_ROTATE_BYTES {
            let stamp = Local::now().format("%Y%m%d_%H%M%S");
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("log");
            let rotated = path.with_file_name(format!("{stem}_{stamp}.jsonl"));
            let _ = fs::rename(path, rotated);
        }
    }
}

fn purge_expired_logs(dir: &Path) {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(LOG_RETENTION_DAYS * 86400))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) == Some("jsonl") {
                if let Ok(meta) = entry.metadata() {
                    if let Ok(modified) = meta.modified() {
                        if modified < cutoff {
                            let _ = fs::remove_file(&p);
                        }
                    }
                }
            }
        }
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

impl SettingsCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Editor => "editor",
            Self::Ai => "ai",
            Self::AiUsage => "ai_usage",
            Self::Experience => "experience",
            Self::ExtractionPrompt => "extraction_prompt",
            Self::GitLibrary => "git_library",
            Self::OperationLog => "operation_log",
        }
    }

    pub fn from_str_id(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "editor" => Self::Editor,
            "ai" => Self::Ai,
            "ai_usage" => Self::AiUsage,
            "experience" => Self::Experience,
            "extraction_prompt" => Self::ExtractionPrompt,
            "git_library" => Self::GitLibrary,
            "operation_log" => Self::OperationLog,
            _ => Self::Appearance,
        }
    }
}

struct OpLogFilterCache {
    rev: u64,
    prefix: String,
    cat: String,
    search: String,
    err_count: usize,
    ai_count: usize,
    filtered_indices: Vec<usize>,
}

pub struct SettingsDialogState {
    pub open: bool,
    pub category: SettingsCategory,
    /// Transactional draft settings edited inside the dialog (committed only on OK/Apply).
    draft: Option<AppSettings>,
    pub immersive_confirm_pending: bool,
    pub clear_usage_confirm: bool,
    pub clear_log_confirm: bool,
    pub conn_test_running: bool,
    pub conn_test_result: Option<(bool, String)>,
    conn_test_rx: Option<mpsc::Receiver<Result<String, String>>>,
    pub prompt_pair_key: String,
    pub prompt_templates: KnowledgePromptTemplates,
    pub prompt_loaded_pair: String,
    pub keyring_origin: String,
    pub keyring_token: String,
    pub keyring_status: Option<String>,
    pub keyring_backend_info: Option<(bool, String)>,
    keyring_probe_running: bool,
    keyring_probe_rx: Option<mpsc::Receiver<(bool, String)>>,
    keyring_op_running: bool,
    keyring_op_rx: Option<mpsc::Receiver<(bool, String)>>,
    pub saved_remotes_cache: Vec<turna_git::SavedRemote>,
    pub saved_remotes_loaded: bool,
    pub new_remote_name: String,
    pub new_remote_url: String,
    pub log_prefix_filter: String,
    pub log_filter_cat: String,
    pub log_search: String,
    op_log_cache: Option<OpLogFilterCache>,
}

impl Default for SettingsDialogState {
    fn default() -> Self {
        Self {
            open: false,
            category: SettingsCategory::Appearance,
            draft: None,
            immersive_confirm_pending: false,
            clear_usage_confirm: false,
            clear_log_confirm: false,
            conn_test_running: false,
            conn_test_result: None,
            conn_test_rx: None,
            prompt_pair_key: "tr->zh".to_string(),
            prompt_templates: KnowledgePromptTemplates::default_for_pair("tr", "zh"),
            prompt_loaded_pair: String::new(),
            keyring_origin: "https://github.com".to_string(),
            keyring_token: String::new(),
            keyring_status: None,
            keyring_backend_info: None,
            keyring_probe_running: false,
            keyring_probe_rx: None,
            keyring_op_running: false,
            keyring_op_rx: None,
            saved_remotes_cache: Vec::new(),
            saved_remotes_loaded: false,
            new_remote_name: String::new(),
            new_remote_url: String::new(),
            log_prefix_filter: "all".to_string(),
            log_filter_cat: String::new(),
            log_search: String::new(),
            op_log_cache: None,
        }
    }
}

/// Render transactional 8-tab Settings dialog (OK / Apply / Cancel + Esc).
/// Returns `true` if settings were committed and should be re-applied to the app.
pub fn show_settings_dialog(
    ctx: &Context,
    state: &mut SettingsDialogState,
    settings: &mut AppSettings,
    op_log: &mut OperationLog,
    ai_client: &Arc<AiClient>,
    bus: &mut ContextBus,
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
    if let Some(rx) = &state.keyring_probe_rx {
        if let Ok(info) = rx.try_recv() {
            state.keyring_probe_running = false;
            state.keyring_probe_rx = None;
            state.keyring_backend_info = Some(info);
        }
    }
    if let Some(rx) = &state.keyring_op_rx {
        if let Ok((clear_token, status_msg)) = rx.try_recv() {
            state.keyring_op_running = false;
            state.keyring_op_rx = None;
            if clear_token {
                state.keyring_token.clear();
            }
            state.keyring_status = Some(status_msg);
        }
    }
    if !state.open {
        state.draft = None;
        return false;
    }
    if state.conn_test_running || state.keyring_probe_running || state.keyring_op_running {
        ctx.request_repaint_after(Duration::from_millis(120));
    }

    // Initialize transactional draft on open & restore last opened category
    if state.draft.is_none() {
        state.draft = Some(settings.clone());
        state.category = SettingsCategory::from_str_id(&settings.last_settings_page);
        state.prompt_loaded_pair.clear();
        state.saved_remotes_loaded = false;
    }

    if !ctx.wants_keyboard_input() && ctx.input(|i| i.key_pressed(Key::Escape)) {
        state.open = false;
        state.draft = None;
        return false;
    }

    let mut committed = false;
    let mut close_now = false;
    let mut cancel_now = false;
    let mut open = state.open;

    // Move draft out without cloning all 30+ Strings / BTreeMaps each frame
    let mut draft = state.draft.take().unwrap_or_else(|| settings.clone());

    responsive_window("偏好与设置", ctx, [820.0, 560.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            let p_set = palette(ui.ctx());
            let nav_items = [
                (SettingsCategory::Appearance, "外观与密度"),
                (SettingsCategory::Editor, "编辑器"),
                (SettingsCategory::Ai, "AI 接口"),
                (SettingsCategory::AiUsage, "AI 用量"),
                (SettingsCategory::Experience, "体验 OS"),
                (SettingsCategory::ExtractionPrompt, "抽取 Prompt"),
                (SettingsCategory::GitLibrary, "Git 与凭据"),
                (SettingsCategory::OperationLog, "操作日志"),
            ];
            let scroll_h = flexible_scroll_height(ui, 56.0, 150.0);
            responsive_split_sidebar(ui, 156.0, 560.0, |ui, is_sidebar| {
                if is_sidebar {
                    for (cat, label) in nav_items {
                        if ui.selectable_value(&mut state.category, cat, label).clicked() {
                            draft.last_settings_page = cat.as_str().to_string();
                            settings.last_settings_page = cat.as_str().to_string();
                        }
                    }
                    return;
                }
                ScrollArea::vertical()
                    .id_salt("settings_detail_scroll")
                    .max_height(scroll_h)
                    .show(ui, |ui| match state.category {
                        SettingsCategory::Appearance => {
                            ui.heading("外观、密度与缩放");
                            ui.separator();
                            let mut cur = draft.theme_mode();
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
                                draft.set_theme_mode(cur);
                            }

                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.label("界面密度:");
                                ui.selectable_value(
                                    &mut draft.ui_density,
                                    "comfortable".to_string(),
                                    "舒适 (comfortable)",
                                );
                                ui.selectable_value(
                                    &mut draft.ui_density,
                                    "compact".to_string(),
                                    "紧凑 (compact)",
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("界面缩放:");
                                ui.add(
                                    egui::Slider::new(&mut draft.ui_scale, 0.8..=1.5)
                                        .step_by(0.05)
                                        .suffix("x"),
                                );
                            });
                            ui.checkbox(
                                &mut draft.telemetry_enabled,
                                "开启本地脱敏遥测流（仅本地 8MB 轮转保存，不上传网络）",
                            );
                        }
                        SettingsCategory::Editor => {
                            ui.heading("编辑器与历史");
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("最大撤销步数 (Undo):");
                                ui.add(egui::DragValue::new(&mut draft.max_undo).range(20..=500));
                            });
                            ui.checkbox(
                                &mut draft.auto_save_on_close,
                                "关闭窗口时自动保存未保存修改（保存失败仍拦截关闭）",
                            );
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.strong(format!("最近打开仓库 ({} 条):", draft.recent_dirs.len()));
                                if ui.small_button("清空全部").clicked() {
                                    draft.recent_dirs.clear();
                                }
                            });
                            let mut rm_idx = None;
                            for (i, d) in draft.recent_dirs.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.monospace(d);
                                    if ui.small_button("移除").clicked() {
                                        rm_idx = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = rm_idx {
                                draft.recent_dirs.remove(i);
                            }
                        }
                        SettingsCategory::Ai => {
                            ui.heading("AI 接口与流水线配置");
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.label("供应商预设:");
                                for preset in PROVIDER_PRESETS {
                                    if ui
                                        .selectable_label(
                                            draft.ai_provider == preset.id,
                                            preset.label,
                                        )
                                        .clicked()
                                    {
                                        draft.apply_provider_preset(preset.id);
                                    }
                                }
                                if ui
                                    .selectable_label(draft.ai_provider == "custom", "自定义")
                                    .clicked()
                                {
                                    draft.ai_provider = "custom".to_string();
                                }
                            });
                            ui.add_space(6.0);
                            let ai_fw = clamped_field_width(ui, 340.0, 140.0);
                            egui::Grid::new("settings_ai_grid")
                                .num_columns(2)
                                .spacing([10.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("Base URL:");
                                    ui.add(
                                        TextEdit::singleline(&mut draft.ai_base_url)
                                            .desired_width(ai_fw),
                                    );
                                    ui.end_row();

                                    ui.label("对话模型 (Chat):");
                                    ui.add(
                                        TextEdit::singleline(&mut draft.ai_model_chat)
                                            .desired_width(ai_fw.min(260.0)),
                                    );
                                    ui.end_row();

                                    ui.label("结构化模型 (JSON):");
                                    ui.add(
                                        TextEdit::singleline(&mut draft.ai_model_json)
                                            .desired_width(ai_fw.min(260.0)),
                                    );
                                    ui.end_row();

                                    ui.label("API Key (仅驻内存):");
                                    ui.add(
                                        TextEdit::singleline(&mut draft.ai_api_key_session)
                                            .password(true)
                                            .hint_text("安全策略：绝不落盘，仅当前会话有效")
                                            .desired_width(ai_fw.min(300.0)),
                                    );
                                    ui.end_row();

                                    ui.label("超时 / 温度 / 重试:");
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::DragValue::new(&mut draft.ai_timeout_secs)
                                                .range(5..=600)
                                                .suffix("s"),
                                        );
                                        ui.add(
                                            egui::DragValue::new(&mut draft.ai_temperature)
                                                .speed(0.05)
                                                .range(0.0..=2.0)
                                                .prefix("T="),
                                        );
                                        ui.add(
                                            egui::DragValue::new(&mut draft.ai_max_retries)
                                                .range(0..=5)
                                                .prefix("重试 "),
                                        );
                                    });
                                    ui.end_row();

                                    ui.label("Schema 严格度:");
                                    ComboBox::from_id_salt("ai_strictness_combo")
                                        .selected_text(&draft.ai_schema_strictness)
                                        .show_ui(ui, |ui| {
                                            for (k, lbl) in [
                                                ("auto", "auto（自动探测并降级）"),
                                                ("on", "on（强制 json_schema）"),
                                                ("off", "off（纯文本 JSON 解析）"),
                                            ] {
                                                ui.selectable_value(
                                                    &mut draft.ai_schema_strictness,
                                                    k.to_string(),
                                                    lbl,
                                                );
                                            }
                                        });
                                    ui.end_row();

                                    ui.label("并发分课数 / 默认模式:");
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::DragValue::new(&mut draft.ai_max_parallel_lessons)
                                                .range(1..=8)
                                                .prefix("并发 "),
                                        );
                                        ComboBox::from_id_salt("ai_pipe_mode_combo")
                                            .selected_text(&draft.ai_pipeline_default_mode)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut draft.ai_pipeline_default_mode,
                                                    "refine".to_string(),
                                                    "refine（7 步精修）",
                                                );
                                                ui.selectable_value(
                                                    &mut draft.ai_pipeline_default_mode,
                                                    "fast".to_string(),
                                                    "fast（快速直出）",
                                                );
                                            });
                                    });
                                    ui.end_row();
                                });
                            ui.checkbox(&mut draft.ai_reasoning, "启用推理/思考模式 (reasoning)");
                            ui.checkbox(&mut draft.ai_cache_enabled, "启用响应 LRU 校验缓存 (cache)");
                            ui.checkbox(
                                &mut draft.ai_fill_needs_review,
                                "生成后自动补全 [待补]/needs-review 条目（第二趟）",
                            );
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(!state.conn_test_running, egui::Button::new("测试连接"))
                                    .clicked()
                                {
                                    state.conn_test_running = true;
                                    state.conn_test_result = None;
                                    let client = ai_client.clone();
                                    let cfg = draft.to_ai_config();
                                    let (tx, rx) = mpsc::channel();
                                    state.conn_test_rx = Some(rx);
                                    let wake_ctx = ctx.clone();
                                    rt.spawn(async move {
                                        let r = client
                                            .test_connection(&cfg)
                                            .await
                                            .map_err(|e| e.to_string());
                                        let _ = tx.send(r);
                                        wake_ctx.request_repaint();
                                    });
                                }
                                if state.conn_test_running {
                                    ui.spinner();
                                }
                                if let Some((ok, msg)) = &state.conn_test_result {
                                    ui.colored_label(
                                        if *ok { SUCCESS_GREEN } else { DANGER_RED },
                                        msg,
                                    );
                                }
                            });
                        }
                        SettingsCategory::AiUsage => {
                            ui.heading("AI 本地用量与双币成本统计");
                            ui.separator();
                            let sum = ai_client.usage.summary();
                            let cache_st = ai_client.cache.stats();
                            egui::Grid::new("usage_compare_grid")
                                .striped(true)
                                .num_columns(3)
                                .spacing([18.0, 6.0])
                                .show(ui, |ui| {
                                    ui.strong("指标");
                                    ui.strong("今日 (Today)");
                                    ui.strong("历史累计 (Total)");
                                    ui.end_row();

                                    ui.label("请求 (成功 / 失败)");
                                    ui.label(format!(
                                        "{} ({} / {})",
                                        sum.today.requests,
                                        sum.today.success_count,
                                        sum.today.fail_count
                                    ));
                                    ui.label(format!(
                                        "{} ({} / {})",
                                        sum.total.requests,
                                        sum.total.success_count,
                                        sum.total.fail_count
                                    ));
                                    ui.end_row();

                                    ui.label("Prompt / Completion Tokens");
                                    ui.label(format!(
                                        "{} / {}",
                                        sum.today.prompt_tokens, sum.today.completion_tokens
                                    ));
                                    ui.label(format!(
                                        "{} / {}",
                                        sum.total.prompt_tokens, sum.total.completion_tokens
                                    ));
                                    ui.end_row();

                                    ui.label("估算成本 (USD / CNY)");
                                    ui.colored_label(
                                        BRAND_TEAL,
                                        format!(
                                            "${:.4} / ¥{:.3}",
                                            sum.today.estimated_cost_usd,
                                            sum.today.estimated_cost_cny
                                        ),
                                    );
                                    ui.colored_label(
                                        BRAND_TEAL,
                                        format!(
                                            "${:.4} / ¥{:.3}",
                                            sum.total.estimated_cost_usd,
                                            sum.total.estimated_cost_cny
                                        ),
                                    );
                                    ui.end_row();
                                });
                            ui.add_space(6.0);
                            ui.weak(format!(
                                "LRU 缓存：命中 {} / 未命中 {}",
                                cache_st.hits, cache_st.misses
                            ));
                            if let Some(p) = ai_client.usage.log_path() {
                                ui.weak(format!("用量日志：{}", p.display()));
                            }
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if !state.clear_usage_confirm {
                                    if ui.button("清空用量统计...").clicked() {
                                        state.clear_usage_confirm = true;
                                    }
                                } else {
                                    ui.colored_label(WARN_AMBER, "确认清空全部用量记录？");
                                    if ui.button("确认清空").clicked() {
                                        ai_client.usage.reset();
                                        state.clear_usage_confirm = false;
                                    }
                                    if ui.button("取消").clicked() {
                                        state.clear_usage_confirm = false;
                                    }
                                }
                                if let Some(dir) =
                                    ai_client.usage.log_path().and_then(|p| p.parent().map(Path::to_path_buf))
                                {
                                    if ui.button("打开日志目录").clicked() {
                                        open_folder_in_os(&dir);
                                    }
                                }
                            });
                        }
                        SettingsCategory::Experience => {
                            ui.heading("Experience OS 模式、17 项能力开关与熔断器");
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.label("自主模式:");
                                let cur_mode = ExperienceMode::from_str_id(&draft.experience_mode);
                                let cw = clamped_width(ui, 320.0, 140.0);
                                ComboBox::from_id_salt("exp_mode_combo")
                                    .selected_text(cur_mode.label())
                                    .width(cw)
                                    .show_ui(ui, |ui| {
                                        for m in ExperienceMode::ALL {
                                            if ui
                                                .selectable_label(cur_mode == m, m.label())
                                                .clicked()
                                            {
                                                if m == ExperienceMode::Immersive
                                                    && cur_mode != ExperienceMode::Immersive
                                                {
                                                    state.immersive_confirm_pending = true;
                                                } else {
                                                    draft.experience_mode = m.as_str().to_string();
                                                    state.immersive_confirm_pending = false;
                                                }
                                            }
                                        }
                                    });
                            });
                            if state.immersive_confirm_pending {
                                accent_card(ui, p_set.warn, |ui| {
                                    ui.colored_label(
                                        p_set.warn,
                                        "风险提示：Immersive 模式将自动应用非危险可逆补丁（Set C 危险操作仍需确认；可随时按 Ctrl+Shift+D 紧急降级）。",
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        if primary_button(ui, None, "确认启用 Immersive").clicked() {
                                            draft.experience_mode = "immersive".to_string();
                                            state.immersive_confirm_pending = false;
                                        }
                                        if secondary_button(ui, None, "取消").clicked() {
                                            state.immersive_confirm_pending = false;
                                        }
                                    });
                                });
                            }

                            ui.horizontal_wrapped(|ui| {
                                ui.label("每日 AI 预算上限 ($ USD，0=不限):");
                                ui.add(
                                    egui::DragValue::new(&mut draft.experience_daily_budget_usd)
                                        .speed(0.5)
                                        .range(0.0..=200.0),
                                );
                            });

                            ui.separator();
                            ui.strong("17 项细粒度功能开关:");
                            ui.checkbox(
                                &mut draft.experience_ambient_enabled,
                                "1. 编辑器顶部伴随建议条 (Ambient Banner)",
                            );
                            ui.checkbox(
                                &mut draft.experience_soft_autopilot_on_save,
                                "2. 保存前自动执行 Soft Autopilot 卫生规范化",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.proactive_suggestions,
                                "3. P0–P3 主动建议引擎",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.auto_save_brief,
                                "4. 保存后生成 SaveBrief 状态简报",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.auto_publish_brief,
                                "5. 发布前生成 PublishBrief 就绪简报",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.allow_llm_intent,
                                "6. 允许 LLM 辅助意图路由（受预算门控）",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.allow_goal_ai,
                                "7. 允许 Goal 沙箱异步调用 AI 填充空课",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.allow_ocr_skill,
                                "8. 本地离线 Tesseract OCR 技能",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.allow_screenshot_skill,
                                "9. 帧缓冲截图多模态只读审校技能",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.allow_voice_skill,
                                "10. 离线语音命令转写（默认关闭；绝不自动按 Enter）",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.allow_git_ai_skill,
                                "11. Git 状态与提交信息辅助技能",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.persist_author_memory,
                                "12. 持久化跨项目作者偏好画像 (AuthorMemory)",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.persist_project_memory,
                                "13. 持久化课程级项目记忆 (.experience_memory.json)",
                            );
                            ui.checkbox(
                                &mut draft.experience_flags.dangerous_skill_lock,
                                "14. 危险操作锁 (Set C 强制确认)",
                            );
                            ui.checkbox(
                                &mut draft.experience_immersive_full_auto,
                                "15. Immersive 静默白名单全自动应用 (immersive_full_auto)",
                            );
                            ui.checkbox(
                                &mut draft.experience_immersive_opaque,
                                "16. Immersive 后台状态条不透明显示 (immersive_opaque)",
                            );
                            ui.checkbox(
                                &mut draft.experience_preview_fix_suggest,
                                "17. 教师试做答错时显示 AI 修改建议按钮 (preview_fix_suggest)",
                            );

                            ui.horizontal(|ui| {
                                ui.label("本地 whisper-cli 路径 (可选):");
                                ui.add(
                                    TextEdit::singleline(&mut draft.voice_whisper_cli)
                                        .hint_text("留空则使用 Windows 内置离线语音引擎")
                                        .desired_width(280.0),
                                );
                            });

                            ui.separator();
                            let open_cbs = bus.open_circuits();
                            ui.horizontal(|ui| {
                                ui.strong(format!("技能熔断器状态（异常 {} 个）", open_cbs.len()));
                                if ui.button("手动重置全部熔断器").clicked() {
                                    bus.reset_all_circuits();
                                }
                            });
                            for (sid, st, fails) in open_cbs {
                                ui.weak(format!("• {sid}: {} (连续失败 {fails} 次)", st.label()));
                            }
                        }
                        SettingsCategory::ExtractionPrompt => {
                            ui.heading("教材知识点抽取 7 块 Prompt 模板覆写");
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("语言对键:");
                                ui.add(
                                    TextEdit::singleline(&mut state.prompt_pair_key)
                                        .hint_text("如 tr->zh")
                                        .desired_width(110.0),
                                );
                                if ui.small_button("载入").clicked()
                                    || state.prompt_loaded_pair != state.prompt_pair_key
                                {
                                    state.prompt_loaded_pair = state.prompt_pair_key.clone();
                                    let parts: Vec<&str> =
                                        state.prompt_pair_key.split("->").collect();
                                    let src = parts.first().copied().unwrap_or("tr").trim();
                                    let dst = parts.get(1).copied().unwrap_or("zh").trim();
                                    let base = KnowledgePromptTemplates::default_for_pair(src, dst);
                                    if let Some(raw) =
                                        draft.extraction_prompts.get(state.prompt_pair_key.trim())
                                    {
                                        state.prompt_templates =
                                            match serde_json::from_str::<serde_json::Value>(raw) {
                                                Ok(val) => {
                                                    KnowledgePromptTemplates::from_json_compat(
                                                        &val, src, dst,
                                                    )
                                                }
                                                Err(_) => KnowledgePromptTemplates {
                                                    system_role: raw.clone(),
                                                    ..base
                                                },
                                            };
                                    } else {
                                        state.prompt_templates = base;
                                    }
                                }
                                if ui.small_button("恢复默认").clicked() {
                                    draft.extraction_prompts.remove(state.prompt_pair_key.trim());
                                    state.prompt_loaded_pair.clear();
                                }
                            });
                            ui.weak(format!(
                                "编辑后自动实时同步至草稿（含 {} 块标准键），点击底部「应用/确定」即生效。",
                                EXTRACTION_PROMPT_BLOCKS.len()
                            ));
                            let mut prompt_changed = false;
                            for (lbl, buf) in [
                                ("1. 系统角色与输出契约 (system_role)", &mut state.prompt_templates.system_role),
                                ("2. 词汇抽取规则 (vocab_rules)", &mut state.prompt_templates.vocab_rules),
                                ("3. 常用表达抽取规则 (expression_rules)", &mut state.prompt_templates.expression_rules),
                                ("4. 语法点抽取规则 (grammar_rules)", &mut state.prompt_templates.grammar_rules),
                                ("5. 对话书专项补充 (dialogue_rules)", &mut state.prompt_templates.dialogue_rules),
                                ("6. 阅读材料专项补充 (reading_rules)", &mut state.prompt_templates.reading_rules),
                                ("7. 教学大纲专项补充 (syllabus_rules)", &mut state.prompt_templates.syllabus_rules),
                            ] {
                                ui.label(RichText::new(lbl).small().strong());
                                if ui
                                    .add(
                                        TextEdit::multiline(buf)
                                            .desired_rows(2)
                                            .desired_width(f32::INFINITY),
                                    )
                                    .changed()
                                {
                                    prompt_changed = true;
                                }
                            }
                            if prompt_changed {
                                let k = state.prompt_pair_key.trim().to_string();
                                if !k.is_empty() {
                                    if let Ok(json_str) =
                                        serde_json::to_string_pretty(&state.prompt_templates)
                                    {
                                        draft.extraction_prompts.insert(k, json_str);
                                    }
                                }
                            }
                        }
                        SettingsCategory::GitLibrary => {
                            ui.heading("Git 资源库、LAN 共享与 OS Keyring 凭据");
                            ui.separator();
                            let git_fw = clamped_field_width(ui, 240.0, 150.0);
                            egui::Grid::new("settings_git_grid")
                                .num_columns(2)
                                .spacing([10.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("Git 可执行路径:");
                                    ui.add(TextEdit::singleline(&mut draft.git_bin).desired_width(git_fw));
                                    ui.end_row();

                                    ui.label("默认克隆根目录:");
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add(
                                            TextEdit::singleline(&mut draft.git_clone_root)
                                                .desired_width(git_fw),
                                        );
                                        if ui.small_button("浏览...").clicked() {
                                            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                                draft.git_clone_root = d.display().to_string();
                                            }
                                        }
                                    });
                                    ui.end_row();

                                    ui.label("默认语种代码 / 超时:");
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            TextEdit::singleline(&mut draft.git_default_lang_code)
                                                .desired_width(60.0),
                                        );
                                        ui.add(
                                            egui::DragValue::new(&mut draft.git_timeout_secs)
                                                .range(15..=600)
                                                .suffix("s"),
                                        );
                                    });
                                    ui.end_row();

                                    ui.label("Turna Assets 仓库根:");
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add(
                                            TextEdit::singleline(&mut draft.git_assets_repo_root)
                                                .desired_width(git_fw),
                                        );
                                        if ui.small_button("浏览...").clicked() {
                                            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                                draft.git_assets_repo_root = d.display().to_string();
                                            }
                                        }
                                    });
                                    ui.end_row();

                                    ui.label("LAN 绑定地址 / 端口:");
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            TextEdit::singleline(&mut draft.git_lan_bind_address)
                                                .desired_width(120.0),
                                        );
                                        ui.add(
                                            egui::DragValue::new(&mut draft.git_default_lan_port)
                                                .range(1024..=65535),
                                        );
                                    });
                                    ui.end_row();

                                    ui.label("LAN 默认共享口令:");
                                    ui.add(
                                        TextEdit::singleline(&mut draft.git_lan_token)
                                            .password(true)
                                            .desired_width(git_fw),
                                    );
                                    ui.end_row();

                                    ui.label("SSH 私钥路径:");
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add(
                                            TextEdit::singleline(&mut draft.git_ssh_key_path)
                                                .desired_width(git_fw),
                                        );
                                        if ui.small_button("选文件...").clicked() {
                                            if let Some(f) = rfd::FileDialog::new().pick_file() {
                                                draft.git_ssh_key_path = f.display().to_string();
                                            }
                                        }
                                    });
                                    ui.end_row();
                                });

                            ui.separator();
                            if state.keyring_backend_info.is_none() && !state.keyring_probe_running {
                                state.keyring_probe_running = true;
                                let (tx, rx) = mpsc::channel();
                                state.keyring_probe_rx = Some(rx);
                                let wake_ctx = ctx.clone();
                                rt.spawn_blocking(move || {
                                    let info = turna_git::keyring_backend_status();
                                    let _ = tx.send(info);
                                    wake_ctx.request_repaint();
                                });
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.strong("OS Keyring HTTPS Token 管理（安全存储于系统凭据库）");
                                if let Some((avail, desc)) = &state.keyring_backend_info {
                                    ui.colored_label(
                                        if *avail { p_set.success } else { p_set.warn },
                                        format!("· {desc}"),
                                    );
                                } else if state.keyring_probe_running {
                                    ui.weak("· 检测凭据库中...");
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.add(
                                    TextEdit::singleline(&mut state.keyring_origin)
                                        .hint_text("https://github.com")
                                        .desired_width(clamped_width(ui, 180.0, 120.0)),
                                );
                                ui.add(
                                    TextEdit::singleline(&mut state.keyring_token)
                                        .password(true)
                                        .hint_text("Personal Access Token")
                                        .desired_width(clamped_width(ui, 180.0, 120.0)),
                                );
                                if ui
                                    .add_enabled(
                                        !state.keyring_op_running,
                                        egui::Button::new("存入 Keyring").small(),
                                    )
                                    .clicked()
                                {
                                    state.keyring_op_running = true;
                                    state.keyring_status = Some("正在写入 OS Keyring...".to_string());
                                    let origin = state.keyring_origin.clone();
                                    let token = state.keyring_token.clone();
                                    let (tx, rx) = mpsc::channel();
                                    state.keyring_op_rx = Some(rx);
                                    let wake_ctx = ctx.clone();
                                    rt.spawn_blocking(move || {
                                        let res = match turna_git::store_https_token(&origin, &token)
                                        {
                                            Ok(()) => (true, "已安全存入 OS Keyring".to_string()),
                                            Err(e) => (false, format!("存储失败: {e}")),
                                        };
                                        let _ = tx.send(res);
                                        wake_ctx.request_repaint();
                                    });
                                }
                                if ui
                                    .add_enabled(
                                        !state.keyring_op_running,
                                        egui::Button::new("删除").small(),
                                    )
                                    .clicked()
                                {
                                    state.keyring_op_running = true;
                                    state.keyring_status = Some("正在从 Keyring 删除...".to_string());
                                    let origin = state.keyring_origin.clone();
                                    let (tx, rx) = mpsc::channel();
                                    state.keyring_op_rx = Some(rx);
                                    let wake_ctx = ctx.clone();
                                    rt.spawn_blocking(move || {
                                        let _ = turna_git::delete_https_token(&origin);
                                        let _ = tx.send((false, "已从 Keyring 删除".to_string()));
                                        wake_ctx.request_repaint();
                                    });
                                }
                            });
                            if let Some(ref st) = state.keyring_status {
                                ui.weak(st);
                            }

                            ui.separator();
                            let remotes_path = directories::ProjectDirs::from(
                                "com",
                                "turna",
                                "TurnaCourseEditor",
                            )
                            .map(|d| d.data_local_dir().join("git_remotes.json"))
                            .unwrap_or_else(|| PathBuf::from(".turna_var/git_remotes.json"));
                            if !state.saved_remotes_loaded {
                                state.saved_remotes_cache =
                                    turna_git::load_saved_remotes(&remotes_path);
                                state.saved_remotes_loaded = true;
                            }
                            ui.strong(format!(
                                "已保存的 Git 远程目录 ({} 项)",
                                state.saved_remotes_cache.len()
                            ));
                            ui.horizontal_wrapped(|ui| {
                                ui.add(
                                    TextEdit::singleline(&mut state.new_remote_name)
                                        .hint_text("名称")
                                        .desired_width(110.0),
                                );
                                ui.add(
                                    TextEdit::singleline(&mut state.new_remote_url)
                                        .hint_text("https://... / http://...")
                                        .desired_width(clamped_width(ui, 220.0, 120.0)),
                                );
                                if ui.small_button("+ 添加远程").clicked()
                                    && !state.new_remote_url.trim().is_empty()
                                {
                                    let name = if state.new_remote_name.trim().is_empty() {
                                        format!("remote-{}", state.saved_remotes_cache.len() + 1)
                                    } else {
                                        state.new_remote_name.trim().to_string()
                                    };
                                    state.saved_remotes_cache.push(turna_git::SavedRemote {
                                        name,
                                        url: turna_git::redact_url_secrets(
                                            state.new_remote_url.trim(),
                                        ),
                                        local_dir: String::new(),
                                        language: draft.git_default_lang_code.clone(),
                                        last_synced_at: String::new(),
                                    });
                                    let _ = turna_git::save_saved_remotes(
                                        &remotes_path,
                                        &state.saved_remotes_cache,
                                    );
                                    state.new_remote_name.clear();
                                    state.new_remote_url.clear();
                                }
                            });
                            let mut rm_remote = None;
                            for (ri, r) in state.saved_remotes_cache.iter().enumerate() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.strong(&r.name);
                                    ui.monospace(turna_git::redact_url_secrets(&r.url));
                                    if ui.small_button("移除").clicked() {
                                        rm_remote = Some(ri);
                                    }
                                });
                            }
                            if let Some(ri) = rm_remote {
                                state.saved_remotes_cache.remove(ri);
                                let _ = turna_git::save_saved_remotes(
                                    &remotes_path,
                                    &state.saved_remotes_cache,
                                );
                            }
                        }
                        SettingsCategory::OperationLog => {
                            ui.horizontal_wrapped(|ui| {
                                ui.heading("操作日志与脱敏遥测");
                                ui.weak(format!("共 {} 条 · 8MB 轮转 / 7天保留", op_log.len()));
                                if ui.small_button("刷新").clicked() {
                                    op_log.reload();
                                }
                                if ui.small_button("打开目录").clicked() {
                                    open_folder_in_os(&op_log.log_dir());
                                }
                                if !state.clear_log_confirm {
                                    if ui.small_button("清空...").clicked() {
                                        state.clear_log_confirm = true;
                                    }
                                } else {
                                    if ui.small_button("确认清空").clicked() {
                                        op_log.clear();
                                        state.clear_log_confirm = false;
                                    }
                                    if ui.small_button("取消").clicked() {
                                        state.clear_log_confirm = false;
                                    }
                                }
                            });
                            // Cached summary counts & filtered indices (recomputed only when op_log or filters change)
                            let op_rev = op_log.revision();
                            let cache_stale = match &state.op_log_cache {
                                Some(c) => {
                                    c.rev != op_rev
                                        || c.prefix != state.log_prefix_filter
                                        || c.cat != state.log_filter_cat
                                        || c.search != state.log_search
                                }
                                None => true,
                            };
                            if cache_stale {
                                let pf = state.log_prefix_filter.trim().to_lowercase();
                                let fc = state.log_filter_cat.trim().to_lowercase();
                                let sq = state.log_search.trim().to_lowercase();
                                let mut err_count = 0usize;
                                let mut ai_count = 0usize;
                                let mut filtered_indices = Vec::with_capacity(op_log.len());
                                for (idx, e) in op_log.iter().enumerate() {
                                    if e.action.contains("失败")
                                        || e.action.contains("回滚")
                                        || e.action.starts_with("app.error")
                                    {
                                        err_count += 1;
                                    }
                                    if e.action.starts_with("ai.")
                                        || e.action.to_ascii_lowercase().contains("ai")
                                    {
                                        ai_count += 1;
                                    }
                                    let act_lower = if (pf != "all" && !pf.is_empty())
                                        || !fc.is_empty()
                                        || !sq.is_empty()
                                    {
                                        Some(e.action.to_lowercase())
                                    } else {
                                        None
                                    };
                                    if pf != "all"
                                        && !pf.is_empty()
                                        && !act_lower.as_deref().unwrap_or("").starts_with(&pf)
                                    {
                                        continue;
                                    }
                                    if !fc.is_empty()
                                        && !act_lower.as_deref().unwrap_or("").contains(&fc)
                                    {
                                        continue;
                                    }
                                    if !sq.is_empty()
                                        && !act_lower.as_deref().unwrap_or("").contains(&sq)
                                        && !e.detail.to_lowercase().contains(&sq)
                                    {
                                        continue;
                                    }
                                    filtered_indices.push(idx);
                                }
                                state.op_log_cache = Some(OpLogFilterCache {
                                    rev: op_rev,
                                    prefix: state.log_prefix_filter.clone(),
                                    cat: state.log_filter_cat.clone(),
                                    search: state.log_search.clone(),
                                    err_count,
                                    ai_count,
                                    filtered_indices,
                                });
                            }
                            let (err_entries, ai_entries, filtered_len) = state
                                .op_log_cache
                                .as_ref()
                                .map(|c| (c.err_count, c.ai_count, c.filtered_indices.len()))
                                .unwrap_or((0, 0, 0));
                            ui.weak(format!(
                                "摘要：总事件 {}（匹配 {}）· AI 相关 {} · 告警/失败 {} · 清空仅清除 operations.jsonl（保留 telemetry.jsonl）",
                                op_log.len(),
                                filtered_len,
                                ai_entries,
                                err_entries
                            ));
                            ui.horizontal_wrapped(|ui| {
                                ui.label("事件前缀:");
                                ComboBox::from_id_salt("log_prefix_combo")
                                    .selected_text(&state.log_prefix_filter)
                                    .width(96.0)
                                    .show_ui(ui, |ui| {
                                        for pref in [
                                            "all",
                                            "ui.click",
                                            "ui.input",
                                            "window.",
                                            "ai.",
                                            "app.error",
                                            "app.start",
                                        ] {
                                            ui.selectable_value(
                                                &mut state.log_prefix_filter,
                                                pref.to_string(),
                                                pref,
                                            );
                                        }
                                    });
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
                                        .desired_width(150.0),
                                );
                            });
                            ui.separator();
                            let row_h = 22.0;
                            let list_h = (scroll_h - 140.0).max(140.0);
                            if let Some(cache) = &state.op_log_cache {
                                ScrollArea::vertical()
                                    .id_salt("op_log_rows_scroll")
                                    .max_height(list_h)
                                    .auto_shrink([false, false])
                                    .show_rows(ui, row_h, cache.filtered_indices.len(), |ui, range| {
                                        for row_i in range {
                                            let Some(&entry_idx) = cache.filtered_indices.get(row_i)
                                            else {
                                                continue;
                                            };
                                            let Some(entry) = op_log.get(entry_idx) else {
                                                continue;
                                            };
                                            ui.push_id(entry_idx, |ui| {
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(ui.available_width(), row_h),
                                                    egui::Layout::left_to_right(egui::Align::Center),
                                                    |ui| {
                                                        ui.weak(&entry.timestamp);
                                                        ui.colored_label(
                                                            BRAND_TEAL,
                                                            format!("[{}]", entry.action),
                                                        );
                                                        let resp = ui.add(
                                                            egui::Label::new(&entry.detail)
                                                                .truncate(),
                                                        );
                                                        if resp.hovered() {
                                                            resp.on_hover_text(format!(
                                                                "{} [{}]\n{}",
                                                                entry.timestamp,
                                                                entry.action,
                                                                entry.detail
                                                            ));
                                                        }
                                                    },
                                                );
                                            });
                                        }
                                    });
                            }
                        }
                    });
            });

            ui.separator();
            // Transactional footer: OK / Apply / Cancel
            responsive_action_row(
                ui,
                480.0,
                |ui| {
                    ui.label(
                        RichText::new("更改仅在点击「确定」或「应用」后生效；API Key 绝不写入磁盘。")
                            .small()
                            .color(p_set.text_muted),
                    );
                },
                |ui| {
                    if secondary_button(ui, None, "取消").clicked() {
                        cancel_now = true;
                    }
                    if secondary_button(ui, None, "应用").clicked() {
                        committed = true;
                    }
                    if primary_button(ui, None, "确定").clicked() {
                        committed = true;
                        close_now = true;
                    }
                },
            );
        });

    if cancel_now || !open {
        state.open = false;
        state.draft = None;
        state.immersive_confirm_pending = false;
        return false;
    }

    if committed {
        if close_now {
            *settings = draft;
            state.open = false;
            state.draft = None;
        } else {
            *settings = draft.clone();
            state.draft = Some(draft);
        }
        apply_theme_with_density(ctx, settings.theme_mode(), settings.is_compact());
        apply_ui_scale(ctx, settings.ui_scale);
        settings.save();
    } else if close_now {
        state.open = false;
        state.draft = None;
    } else {
        state.draft = Some(draft);
    }

    committed
}

fn open_folder_in_os(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_cleanly_and_corrupt_settings_are_backed_up() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        atomic_write_file(&path, b"ui_density = \"comfortable\"\n").unwrap();
        atomic_write_file(&path, b"ui_density = \"compact\"\n").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "ui_density = \"compact\"\n"
        );
        let leftovers: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left behind: {leftovers:?}");

        let corrupt = tmp.path().join("corrupt.toml");
        fs::write(&corrupt, "ai_temperature = [not a float").unwrap();
        let loaded = AppSettings::load_from_path(&corrupt);
        assert!(loaded.ai_api_key_session.is_empty());
        assert!(!corrupt.exists(), "corrupt settings file should be moved aside");
        let backups: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("settings.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "expected corrupt backup, got {backups:?}");
    }

    #[test]
    fn settings_toml_never_persists_session_api_key() {
        let s = AppSettings {
            ai_api_key_session: "sk-super-secret-do-not-write".to_string(),
            ui_density: "compact".to_string(),
            auto_save_on_close: true,
            ..Default::default()
        };
        let toml_text = toml::to_string_pretty(&s).unwrap();
        assert!(!toml_text.contains("sk-super-secret-do-not-write"));
        assert!(toml_text.contains("compact"));
        let decoded: AppSettings = toml::from_str(&toml_text).unwrap();
        assert!(decoded.ai_api_key_session.is_empty());
        assert!(decoded.is_compact());
        assert!(decoded.auto_save_on_close);
    }

    #[test]
    fn settings_to_policy_and_ai_config_wire_all_controls() {
        let mut s = AppSettings {
            experience_mode: "active".to_string(),
            ai_reasoning: true,
            ai_schema_strictness: "on".to_string(),
            ai_max_parallel_lessons: 6,
            ..AppSettings::default()
        };
        s.experience_flags.allow_voice_skill = true;

        let pc = s.to_policy_config();
        assert_eq!(pc.mode, ExperienceMode::Active);
        assert!(pc.flags.allow_voice_skill);

        let ac = s.to_ai_config();
        assert!(ac.reasoning);
        assert_eq!(ac.schema_strictness, turna_ai::SchemaStrictness::On);
        assert_eq!(ac.max_parallel_lessons, 6);
    }

    #[test]
    fn operation_log_redacts_secrets_and_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = OperationLog {
            entries: VecDeque::new(),
            log_path: tmp.path().join("ops.jsonl"),
            telemetry_path: tmp.path().join("tel.jsonl"),
            rev: 0,
        };
        log.record_with_telemetry(
            "AI测试",
            "Bearer sk-1234567890abcdef in C:\\Users\\Alice\\repo",
            true,
        );
        log.flush();
        let first = log.iter().next().unwrap();
        assert!(!first.detail.contains("sk-1234567890abcdef"));
        assert!(!first.detail.contains("Alice"));
        assert!(tmp.path().join("tel.jsonl").exists());

        log.reload();
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn gui_rs_has_zero_compile_time_references_to_python_gui() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let gui_rs_root = manifest_dir
            .parent()
            .and_then(|p| p.parent())
            .expect("tool/gui_rs root");
        fn walk(dir: &Path, hits: &mut Vec<String>) {
            if let Ok(rd) = fs::read_dir(dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        if p.file_name().and_then(|s| s.to_str()) == Some("target") {
                            continue;
                        }
                        walk(&p, hits);
                    } else if matches!(
                        p.extension().and_then(|s| s.to_str()),
                        Some("rs") | Some("toml")
                    ) {
                        if let Ok(text) = fs::read_to_string(&p) {
                            let forbidden = concat!("../../", "../../gui");
                            if text.contains(forbidden) {
                                hits.push(p.display().to_string());
                            }
                        }
                    }
                }
            }
        }
        let mut hits = Vec::new();
        walk(gui_rs_root, &mut hits);
        assert!(
            hits.is_empty(),
            "tool/gui_rs must be 100% independent of tool/gui/, found references in: {hits:?}"
        );
    }
}
