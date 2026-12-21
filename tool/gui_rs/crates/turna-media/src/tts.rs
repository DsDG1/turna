//! Native Rust MiniMax TTS (`t2a_v2`) audio generator.
//!
//! Mirrors `tool/generate_audio.py` & `retired-python-gui/src/backend/generate_audio_client.py`.
//! API Key is read ONLY from session memory or `MINIMAX_API_KEY` env var — never written to disk.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{json, Value};
use thiserror::Error;
use turna_course_core::{
    find_workspace_or_repo_root, is_internal_media_uri, iter_lesson_interactions,
    language_sound_dir, CourseAssetResolver, CourseBundle,
};

pub const DEFAULT_MINIMAX_URL: &str = "https://api.minimax.io/v1/t2a_v2";
pub const MAX_TTS_TEXT_CHARS: usize = 10_000;

pub const SUPPORTED_MODELS: &[&str] = &[
    "speech-2.8-hd",
    "speech-2.8-turbo",
    "speech-2.6-hd",
    "speech-2.6-turbo",
    "speech-02-hd",
    "speech-02-turbo",
    "speech-01-hd",
    "speech-01-turbo",
];

pub const TTS_VOICE_CHOICES: &[(&str, &str)] = &[
    ("female-tianmei", "甜美女声 (female-tianmei)"),
    ("English_Graceful_Lady", "优雅女声 (Graceful Lady)"),
    ("English_Persuasive_Man", "说服力男声 (Persuasive Man)"),
    ("English_Gentle-voiced_man", "温和男声 (Gentle Man)"),
    ("English_Expressive_Narrator", "表现力旁白 (Narrator)"),
    ("English_CalmWoman", "沉稳女声 (Calm Woman)"),
    ("English_magnetic_voiced_man", "磁性男声 (Magnetic Man)"),
    ("English_FriendlyPerson", "亲切人声 (Friendly)"),
    ("Turkish_calm_woman", "土耳其语女声 (Turkish Calm)"),
    ("Turkish_trustworthyman", "土耳其语男声 (Turkish Man)"),
    ("male-qn-jingying", "精英青年音色 (male-qn-jingying)"),
    ("female-yujie", "御姐音色 (female-yujie)"),
    ("male-qn-daxiong", "大雄青年音色 (male-qn-daxiong)"),
    ("female-shaonv", "少女音色 (female-shaonv)"),
    ("male-chengshu", "成熟男声 (male-chengshu)"),
];

/// Canonical MiniMax `t2a_v2` voice presets (includes Python Mandarin + English + Turkish presets).
pub const MINIMAX_VOICE_PRESETS: &[(&str, &str)] = TTS_VOICE_CHOICES;

pub const TTS_LANGUAGE_BOOSTS: &[&str] = &[
    "",
    "Turkish",
    "English",
    "Chinese",
    "Spanish",
    "French",
    "German",
    "Arabic",
    "Russian",
    "Japanese",
    "Korean",
    "Italian",
    "Portuguese",
    "Dutch",
    "Polish",
    "Swedish",
    "Hindi",
    "Indonesian",
    "Vietnamese",
    "Thai",
    "Ukrainian",
    "Greek",
    "Czech",
    "Romanian",
    "Finnish",
    "auto",
];

/// Valid MiniMax `t2a_v2` `voice_setting.emotion` enum values (no invalid `"neutral"`).
pub const TTS_EMOTIONS: &[(&str, &str)] = &[
    ("", "（由模型决定）"),
    ("calm", "平静 (calm)"),
    ("fluent", "流畅 (fluent)"),
    ("happy", "愉悦 (happy)"),
    ("sad", "悲伤 (sad)"),
    ("angry", "生气 (angry)"),
    ("fearful", "紧张 (fearful)"),
    ("disgusted", "厌恶 (disgusted)"),
    ("surprised", "惊讶 (surprised)"),
    ("whisper", "低语 (whisper)"),
];

pub const TTS_NORMALIZATION_MODES: &[(&str, &str)] = &[
    ("quality", "quality（高质量规范化）"),
    ("basic", "basic（基础规范化）"),
    ("", "关闭（不传该字段）"),
];

#[derive(Debug, Error)]
pub enum TtsError {
    #[error("未提供 MiniMax API Key（可在弹窗中填入或设置环境变量 MINIMAX_API_KEY）")]
    MissingApiKey,
    #[error("MiniMax API URL 非法（仅支持 http:// 或 https://）：{0}")]
    InvalidUrl(String),
    #[error("合成文本无效：{0}")]
    InvalidText(String),
    #[error("网络请求失败: {0}")]
    Network(#[from] reqwest::Error),
    #[error("MiniMax API 返回错误 ({code}): {msg}")]
    Api { code: i64, msg: String },
    #[error("音频十六进制解码失败: {0}")]
    HexDecode(String),
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct TtsRequestConfig {
    pub api_url: String,
    pub api_key: String,
    pub group_id: String,
    pub model: String,
    pub voice_id: String,
    pub language_boost: String,
    pub emotion: String,
    pub speed: f32,
    pub quality_normalization: bool,
    /// `"quality"` | `"basic"` | `""` (empty means disabled; overrides `quality_normalization` when set to `"basic"`).
    pub text_normalization_mode: String,
}

impl Default for TtsRequestConfig {
    fn default() -> Self {
        Self {
            api_url: std::env::var("MINIMAX_API_URL")
                .unwrap_or_else(|_| DEFAULT_MINIMAX_URL.to_string()),
            api_key: std::env::var("MINIMAX_API_KEY").unwrap_or_default(),
            group_id: std::env::var("MINIMAX_GROUP_ID").unwrap_or_default(),
            model: "speech-2.8-hd".to_string(),
            voice_id: "English_Graceful_Lady".to_string(),
            language_boost: String::new(),
            emotion: String::new(),
            speed: 0.9,
            quality_normalization: true,
            text_normalization_mode: "quality".to_string(),
        }
    }
}

impl TtsRequestConfig {
    pub fn effective_normalization_mode(&self) -> Option<&str> {
        let mode = self.text_normalization_mode.trim();
        if mode.is_empty()
            || mode.eq_ignore_ascii_case("off")
            || mode.eq_ignore_ascii_case("none")
        {
            None
        } else if mode.eq_ignore_ascii_case("basic") {
            Some("basic")
        } else if mode.eq_ignore_ascii_case("quality") {
            if self.quality_normalization {
                Some("quality")
            } else {
                None
            }
        } else {
            Some(mode)
        }
    }
}

/// Validate API endpoint scheme (`http://` or `https://`).
pub fn validate_minimax_url(url: &str) -> Result<String, TtsError> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        Ok(trimmed.to_string())
    } else {
        Err(TtsError::InvalidUrl(trimmed.to_string()))
    }
}

/// Derive MiniMax `language_boost` enum from `index.json` language code (strips region suffix, e.g. `tr-TR` -> `Turkish`).
pub fn derive_language_boost(language_code: &str, explicit_override: &str) -> String {
    let ov = explicit_override.trim();
    if !ov.is_empty() {
        return ov.to_string();
    }
    let normalized = language_code.trim().to_ascii_lowercase();
    let base = normalized.split(['-', '_']).next().unwrap_or("");
    match base {
        "tr" | "turkish" => "Turkish".to_string(),
        "en" | "english" => "English".to_string(),
        "zh" | "chinese" => "Chinese".to_string(),
        "es" | "spanish" => "Spanish".to_string(),
        "fr" | "french" => "French".to_string(),
        "de" | "german" => "German".to_string(),
        "ar" | "arabic" => "Arabic".to_string(),
        "ru" | "russian" => "Russian".to_string(),
        "ja" | "japanese" => "Japanese".to_string(),
        "ko" | "korean" => "Korean".to_string(),
        "it" | "italian" => "Italian".to_string(),
        "pt" | "portuguese" => "Portuguese".to_string(),
        "nl" | "dutch" => "Dutch".to_string(),
        "pl" | "polish" => "Polish".to_string(),
        "sv" | "swedish" => "Swedish".to_string(),
        "hi" | "hindi" => "Hindi".to_string(),
        "id" | "indonesian" => "Indonesian".to_string(),
        "vi" | "vietnamese" => "Vietnamese".to_string(),
        "th" | "thai" => "Thai".to_string(),
        "uk" | "ukrainian" => "Ukrainian".to_string(),
        "el" | "greek" => "Greek".to_string(),
        "cs" | "czech" => "Czech".to_string(),
        "ro" | "romanian" => "Romanian".to_string(),
        "fi" | "finnish" => "Finnish".to_string(),
        "hu" | "hungarian" => "Hungarian".to_string(),
        "he" | "hebrew" => "Hebrew".to_string(),
        "fa" | "persian" => "Persian".to_string(),
        "ms" | "malay" => "Malay".to_string(),
        _ => "auto".to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct ListeningAudioTask {
    pub lesson_id: String,
    pub asset_ref: String,
    pub text: String,
    pub output_path: PathBuf,
    pub exists_on_disk: bool,
}

fn is_skippable_tts_asset(asset: &str, tts_ids: &BTreeSet<String>) -> bool {
    let trimmed = asset.trim();
    if trimmed.is_empty()
        || is_internal_media_uri(trimmed)
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
    {
        return true;
    }
    if !trimmed.contains('/') && !trimmed.contains('\\') {
        let stem = trimmed.strip_suffix(".mp3").unwrap_or(trimmed);
        if tts_ids.contains(trimmed) || tts_ids.contains(stem) {
            return true;
        }
    }
    false
}

/// Compute the target MP3 output path:
/// - `media/...` writes under `course_dir`
/// - bare asset IDs write under `<repo_root>/assets/sounds/<lang_dir>/listening/<stem>.mp3`
/// - other relative paths write under `repo_root`
pub fn output_path_for_audio(
    course_dir: &Path,
    repo_root: &Path,
    lang_dir: &str,
    asset_ref: &str,
) -> PathBuf {
    let norm = asset_ref.trim().replace('\\', "/");
    if norm.starts_with("media/") {
        course_dir.join(norm)
    } else if !norm.contains('/') {
        let stem = norm.strip_suffix(".mp3").unwrap_or(&norm);
        repo_root.join(format!("assets/sounds/{lang_dir}/listening/{stem}.mp3"))
    } else {
        repo_root.join(norm)
    }
}

/// Compute the target MP3 output path, honoring an optional `custom_assets_repo_root`
/// (e.g. `settings.git_assets_repo_root`) before falling back to auto-detected repo root.
pub fn output_path_for_audio_with_root(
    course_dir: &Path,
    language: &str,
    asset_ref: &str,
    custom_assets_repo_root: Option<&Path>,
) -> PathBuf {
    let repo_root = custom_assets_repo_root
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| find_workspace_or_repo_root(course_dir))
        .unwrap_or_else(|| course_dir.to_path_buf());
    let lang_dir = language_sound_dir(language);
    output_path_for_audio(course_dir, &repo_root, &lang_dir, asset_ref)
}

/// Scan the course for all listening phases & listening items (`listenAndPick`, `typeTheWord`,
/// `listenOnly`) that have text + audioAsset, skipping internal URIs & vocab/expression TTS IDs
/// and deduplicating by `asset_ref`.
pub fn collect_listening_tts_targets(
    bundle: &CourseBundle,
    course_dir: &Path,
) -> Vec<ListeningAudioTask> {
    collect_listening_tts_targets_with_root(bundle, course_dir, None)
}

/// Variant of [`collect_listening_tts_targets`] that honors an optional `custom_assets_repo_root`.
pub fn collect_listening_tts_targets_with_root(
    bundle: &CourseBundle,
    course_dir: &Path,
    custom_assets_repo_root: Option<&Path>,
) -> Vec<ListeningAudioTask> {
    let mut tasks = Vec::new();
    let mut seen_assets = BTreeSet::new();

    let mut tts_ids = BTreeSet::new();
    for w in &bundle.vocab {
        if !w.id.trim().is_empty() {
            tts_ids.insert(w.id.trim().to_string());
        }
    }
    for e in &bundle.expressions {
        if !e.id.trim().is_empty() {
            tts_ids.insert(e.id.trim().to_string());
        }
    }

    // Hoist repo root, sound language directory, and cached asset resolver outside the loop.
    let repo_root = custom_assets_repo_root
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| find_workspace_or_repo_root(course_dir))
        .unwrap_or_else(|| course_dir.to_path_buf());
    let lang_dir = language_sound_dir(&bundle.index.language);
    let mut resolver = CourseAssetResolver::new(course_dir, &bundle.index.language);

    let mut push_task = |lesson_id: &str, audio: &str, text: &str| {
        let audio = audio.trim();
        let text = text.trim();
        if text.is_empty() || is_skippable_tts_asset(audio, &tts_ids) {
            return;
        }
        let norm_key = audio.replace('\\', "/");
        if !seen_assets.insert(norm_key) {
            return;
        }
        let out = output_path_for_audio(course_dir, &repo_root, &lang_dir, audio);
        let exists = out.is_file() || resolver.resolve(audio).is_some();
        tasks.push(ListeningAudioTask {
            lesson_id: lesson_id.to_string(),
            asset_ref: audio.to_string(),
            text: text.to_string(),
            output_path: out,
            exists_on_disk: exists,
        });
    };

    for s in &bundle.sections {
        for u in &s.units {
            for l in &u.lessons {
                if let Some(phases) = l.content.get("listeningPhases").and_then(Value::as_array) {
                    for ph in phases {
                        let audio = ph.get("audioAsset").and_then(Value::as_str).unwrap_or("");
                        let text = ph.get("transcript").and_then(Value::as_str).unwrap_or("");
                        push_task(&l.id, audio, text);
                    }
                }
                for item in iter_lesson_interactions(l) {
                    let rt = item.get("runtimeType").and_then(Value::as_str).unwrap_or("");
                    if matches!(rt, "listenAndPick" | "typeTheWord" | "listenOnly") {
                        let audio = item
                            .get("audioAsset")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let text = item
                            .get("transcript")
                            .or_else(|| item.get("targetText"))
                            .or_else(|| item.get("expectedAnswer"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        push_task(&l.id, audio, text);
                    }
                }
            }
        }
    }
    tasks
}

/// Build the MiniMax `t2a_v2` JSON request body (pure & unit-testable).
pub fn build_minimax_request_body(
    cfg: &TtsRequestConfig,
    course_language: &str,
    text: &str,
) -> Result<Value, TtsError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(TtsError::InvalidText("合成文本不能为空".to_string()));
    }
    let char_count = trimmed.chars().count();
    if char_count > MAX_TTS_TEXT_CHARS {
        return Err(TtsError::InvalidText(format!(
            "文本长度 {char_count} 超过 MiniMax 上限 {MAX_TTS_TEXT_CHARS} 字符"
        )));
    }

    let boost = derive_language_boost(course_language, &cfg.language_boost);
    let mut voice_setting = json!({
        "voice_id": cfg.voice_id.trim(),
        "speed": cfg.speed,
        "vol": 1.0,
        "pitch": 0,
    });
    let em = cfg.emotion.trim();
    if !em.is_empty() && em != "neutral" {
        voice_setting["emotion"] = Value::String(em.to_string());
    }

    let mut body = json!({
        "model": cfg.model.trim(),
        "text": trimmed,
        "stream": false,
        "output_format": "hex",
        "language_boost": boost,
        "voice_setting": voice_setting,
        "audio_setting": {
            "sample_rate": 32000,
            "bitrate": 128000,
            "format": "mp3",
            "channel": 1,
        }
    });

    if let Some(norm_mode) = cfg.effective_normalization_mode() {
        if matches!(
            cfg.model.trim(),
            "speech-2.8-hd" | "speech-2.8-turbo" | "speech-2.6-hd" | "speech-2.6-turbo"
        ) {
            body["text_normalization_mode"] = Value::String(norm_mode.to_string());
        }
    }
    Ok(body)
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_file_name(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("audio"),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    let write_res = (|| -> Result<(), std::io::Error> {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn shared_tts_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .pool_idle_timeout(Duration::from_secs(60))
            .build()
            .expect("build tts reqwest client")
    })
}

/// Synthesize a single MP3 via MiniMax `t2a_v2` and write atomically to `output_path`.
pub async fn synthesize_minimax_mp3(
    cfg: &TtsRequestConfig,
    course_language: &str,
    text: &str,
    output_path: &Path,
) -> Result<usize, TtsError> {
    let key = if cfg.api_key.trim().is_empty() {
        std::env::var("MINIMAX_API_KEY").unwrap_or_default()
    } else {
        cfg.api_key.trim().to_string()
    };
    if key.is_empty() {
        return Err(TtsError::MissingApiKey);
    }

    let url = validate_minimax_url(&cfg.api_url)?;
    let body = build_minimax_request_body(cfg, course_language, text)?;

    let mut req = shared_tts_http_client()
        .post(&url)
        .timeout(Duration::from_secs(90))
        .bearer_auth(&key)
        .json(&body);
    let gid = cfg.group_id.trim();
    if !gid.is_empty() {
        req = req.header("MiniMax-Group-Id", gid);
    }

    let resp = req.send().await?;
    let http_status = resp.status();
    let resp_text = resp.text().await?;
    if !http_status.is_success() {
        let snippet: String = resp_text.chars().take(400).collect();
        return Err(TtsError::Api {
            code: http_status.as_u16() as i64,
            msg: format!("HTTP {}: {}", http_status.as_u16(), snippet.trim()),
        });
    }

    let val: Value = serde_json::from_str(&resp_text).map_err(|e| TtsError::Api {
        code: -1,
        msg: format!("响应不是有效 JSON: {e}"),
    })?;

    let status_code = val
        .pointer("/base_resp/status_code")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if status_code != 0 {
        let msg = val
            .pointer("/base_resp/status_msg")
            .and_then(Value::as_str)
            .unwrap_or("unknown MiniMax error")
            .to_string();
        return Err(TtsError::Api {
            code: status_code,
            msg,
        });
    }

    let raw_audio = val
        .pointer("/data/audio")
        .or_else(|| val.pointer("/audio"))
        .and_then(Value::as_str)
        .ok_or_else(|| TtsError::Api {
            code: -1,
            msg: "响应缺少 data.audio / audio 字段".to_string(),
        })?;
    let bytes = decode_audio_hex_or_base64(raw_audio)?;
    let len = bytes.len();
    let out_path = output_path.to_path_buf();
    tokio::task::spawn_blocking(move || write_bytes_atomic(&out_path, &bytes))
        .await
        .map_err(|e| TtsError::Io(std::io::Error::other(format!("写入任务异常: {e}"))))??;
    Ok(len)
}

/// Decode MiniMax audio payload: try hex first, fall back to base64 (matches `tool/generate_audio.py`).
pub fn decode_audio_hex_or_base64(raw: &str) -> Result<Vec<u8>, TtsError> {
    if let Ok(bytes) = decode_hex(raw) {
        return Ok(bytes);
    }
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(raw.trim())
        .map_err(|e| TtsError::HexDecode(format!("Hex 与 Base64 解码均失败: {e}")))
}

pub fn decode_hex(hex: &str) -> Result<Vec<u8>, TtsError> {
    let s = hex.trim();
    if !s.len().is_multiple_of(2) {
        return Err(TtsError::HexDecode("奇数长度十六进制字符串".to_string()));
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let raw = s.as_bytes();
    for pair in raw.chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, TtsError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(TtsError::HexDecode(format!("非法十六进制字节: {b}"))),
    }
}
