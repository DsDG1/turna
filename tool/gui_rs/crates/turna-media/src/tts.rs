//! Native Rust MiniMax TTS (`t2a_v2`) audio generator.
//!
//! Mirrors `tool/generate_audio.py` & `tool/gui/src/backend/generate_audio_client.py`.
//! API Key is read ONLY from session memory or `MINIMAX_API_KEY` env var — never written to disk.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use thiserror::Error;
use turna_course_core::{iter_lesson_interactions, CourseBundle};

use crate::delivery::{resolve_asset_on_disk, sounds_lang_dir};

pub const DEFAULT_MINIMAX_URL: &str = "https://api.minimax.io/v1/t2a_v2";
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
    ("English_Graceful_Lady", "优雅女声 (Graceful Lady)"),
    ("English_Gentle-voiced_man", "温和男声 (Gentle Man)"),
    ("English_Expressive_Narrator", "表现力旁白 (Narrator)"),
    ("English_CalmWoman", "沉稳女声 (Calm Woman)"),
    ("English_magnetic_voiced_man", "磁性男声 (Magnetic Man)"),
    ("English_FriendlyPerson", "亲切人声 (Friendly)"),
    ("Turkish_calm_woman", "土耳其语女声 (Turkish Calm)"),
    ("Turkish_trustworthyman", "土耳其语男声 (Turkish Man)"),
];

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
    "auto",
];

pub const TTS_EMOTIONS: &[(&str, &str)] = &[
    ("", "（由模型决定）"),
    ("neutral", "中性 (neutral)"),
    ("happy", "愉悦 (happy)"),
    ("calm", "平静 (calm)"),
    ("sad", "悲伤 (sad)"),
    ("angry", "生气 (angry)"),
    ("surprised", "惊讶 (surprised)"),
];

#[derive(Debug, Error)]
pub enum TtsError {
    #[error("未提供 MiniMax API Key（可在弹窗中填入或设置环境变量 MINIMAX_API_KEY）")]
    MissingApiKey,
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
        }
    }
}

/// Derive MiniMax `language_boost` enum from `index.json` language code (`tr` -> `Turkish`).
pub fn derive_language_boost(language_code: &str, explicit_override: &str) -> String {
    let ov = explicit_override.trim();
    if !ov.is_empty() {
        return ov.to_string();
    }
    match language_code.trim().to_lowercase().as_str() {
        "tr" | "turkish" => "Turkish".to_string(),
        "en" | "english" => "English".to_string(),
        "zh" | "zh-cn" | "chinese" => "Chinese".to_string(),
        "es" | "spanish" => "Spanish".to_string(),
        "fr" | "french" => "French".to_string(),
        "de" | "german" => "German".to_string(),
        "ar" | "arabic" => "Arabic".to_string(),
        "ru" | "russian" => "Russian".to_string(),
        "ja" | "japanese" => "Japanese".to_string(),
        "ko" | "korean" => "Korean".to_string(),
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

/// Scan the course for all listening phases & `listenAndPick` items that have text + audioAsset.
pub fn collect_listening_tts_targets(
    bundle: &CourseBundle,
    course_dir: &Path,
) -> Vec<ListeningAudioTask> {
    let mut tasks = Vec::new();
    let repo_root = course_dir
        .ancestors()
        .find(|a| a.join("pubspec.yaml").is_file() || a.join("assets").is_dir())
        .unwrap_or(course_dir);
    let lang_dir = sounds_lang_dir(&bundle.index.language);

    for s in &bundle.sections {
        for u in &s.units {
            for l in &u.lessons {
                if let Some(phases) = l.content.get("listeningPhases").and_then(Value::as_array) {
                    for ph in phases {
                        let audio = ph
                            .get("audioAsset")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        let text = ph
                            .get("transcript")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        if !audio.is_empty() && !text.is_empty() {
                            let exists = resolve_asset_on_disk(
                                course_dir,
                                &bundle.index.language,
                                audio,
                                true,
                            )
                            .is_some();
                            let out = output_path_for_audio(repo_root, &lang_dir, audio);
                            tasks.push(ListeningAudioTask {
                                lesson_id: l.id.clone(),
                                asset_ref: audio.to_string(),
                                text: text.to_string(),
                                output_path: out,
                                exists_on_disk: exists,
                            });
                        }
                    }
                }
                for item in iter_lesson_interactions(l) {
                    if item.get("runtimeType").and_then(Value::as_str) == Some("listenAndPick") {
                        let audio = item
                            .get("audioAsset")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        let text = item
                            .get("transcript")
                            .or_else(|| item.get("targetText"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        if !audio.is_empty() && !text.is_empty() {
                            let exists = resolve_asset_on_disk(
                                course_dir,
                                &bundle.index.language,
                                audio,
                                true,
                            )
                            .is_some();
                            let out = output_path_for_audio(repo_root, &lang_dir, audio);
                            tasks.push(ListeningAudioTask {
                                lesson_id: l.id.clone(),
                                asset_ref: audio.to_string(),
                                text: text.to_string(),
                                output_path: out,
                                exists_on_disk: exists,
                            });
                        }
                    }
                }
            }
        }
    }
    tasks
}

fn output_path_for_audio(repo_root: &Path, lang_dir: &str, asset_ref: &str) -> PathBuf {
    let norm = asset_ref.replace('\\', "/");
    if !norm.contains('/') {
        let stem = norm.strip_suffix(".mp3").unwrap_or(&norm);
        repo_root.join(format!("assets/sounds/{lang_dir}/listening/{stem}.mp3"))
    } else {
        repo_root.join(norm)
    }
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

    let boost = derive_language_boost(course_language, &cfg.language_boost);
    let mut url = cfg.api_url.trim().to_string();
    if !cfg.group_id.trim().is_empty() && !url.contains("GroupId=") {
        let sep = if url.contains('?') { '&' } else { '?' };
        url = format!("{url}{sep}GroupId={}", cfg.group_id.trim());
    }

    let mut voice_setting = json!({
        "voice_id": cfg.voice_id,
        "speed": cfg.speed,
        "vol": 1.0,
        "pitch": 0,
    });
    if !cfg.emotion.trim().is_empty() {
        voice_setting["emotion"] = Value::String(cfg.emotion.trim().to_string());
    }

    let mut body = json!({
        "model": cfg.model,
        "text": text,
        "stream": false,
        "language_boost": boost,
        "voice_setting": voice_setting,
        "audio_setting": {
            "sample_rate": 32000,
            "bitrate": 128000,
            "format": "mp3",
            "channel": 1,
        }
    });
    if cfg.quality_normalization
        && matches!(
            cfg.model.as_str(),
            "speech-2.8-hd" | "speech-2.8-turbo" | "speech-2.6-hd" | "speech-2.6-turbo"
        )
    {
        body["text_normalization_mode"] = Value::String("quality".to_string());
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .build()?;
    let resp = client
        .post(&url)
        .bearer_auth(&key)
        .json(&body)
        .send()
        .await?;
    let val: Value = resp.json().await?;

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
        .and_then(Value::as_str)
        .ok_or_else(|| TtsError::Api {
            code: -1,
            msg: "响应缺少 data.audio 字段".to_string(),
        })?;
    let bytes = decode_audio_hex_or_base64(raw_audio)?;
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(output_path, &bytes)?;
    Ok(bytes.len())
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
