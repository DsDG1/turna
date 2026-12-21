//! AI client configuration, provider presets, legacy migration, dual-model routing,
//! multimodal content parts, and friendly HTTP error mapping.
//!
//! Mirrors `retired-python-gui/src/backend/ai/config.py`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SchemaStrictness {
    #[default]
    Auto,
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelRole {
    Chat,
    Json,
}

#[derive(Debug, Clone, Copy)]
pub struct AiProviderPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    pub model_chat: &'static str,
    pub model_json: &'static str,
}

pub const PROVIDER_PRESETS: &[AiProviderPreset] = &[
    AiProviderPreset {
        id: "deepseek",
        label: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        model_chat: "deepseek-v4.1-flash",
        model_json: "deepseek-v4.1-pro",
    },
    AiProviderPreset {
        id: "mimo",
        label: "Xiaomi MiMo",
        base_url: "https://api.xiaomimimo.com/v1",
        model_chat: "mimo-v2.6",
        model_json: "mimo-v2.6-pro",
    },
    AiProviderPreset {
        id: "openai",
        label: "OpenAI",
        base_url: "https://api.openai.com/v1",
        model_chat: "gpt-4o-mini",
        model_json: "gpt-4o",
    },
    AiProviderPreset {
        id: "moonshot",
        label: "Moonshot (Kimi)",
        base_url: "https://api.moonshot.cn/v1",
        model_chat: "moonshot-v1-8k",
        model_json: "moonshot-v1-32k",
    },
    AiProviderPreset {
        id: "qwen",
        label: "Qwen (DashScope)",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        model_chat: "qwen-plus",
        model_json: "qwen-max",
    },
    AiProviderPreset {
        id: "ollama",
        label: "Ollama (本地)",
        base_url: "http://127.0.0.1:11434/v1",
        model_chat: "qwen2.5:7b",
        model_json: "qwen2.5:14b",
    },
];

pub fn find_provider_preset(provider_id: &str) -> Option<&'static AiProviderPreset> {
    let lower = provider_id.trim().to_ascii_lowercase();
    let norm = match lower.as_str() {
        "kimi" => "moonshot",
        "dashscope" | "tongyi" => "qwen",
        other => other,
    };
    PROVIDER_PRESETS.iter().find(|p| p.id == norm)
}

#[derive(Debug, Clone)]
pub struct AiConfig {
    pub provider_id: String,
    pub base_url: String,
    pub api_key: String,
    pub model_chat: String,
    pub model_json: String,
    pub temperature: f32,
    pub timeout_secs: u64,
    pub max_retries: usize,
    pub schema_strictness: SchemaStrictness,
    pub cache_enabled: bool,
    pub reasoning: bool,
    pub fill_needs_review: bool,
    pub max_parallel_lessons: usize,
    pub pipeline_default_mode: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider_id: "deepseek".to_string(),
            base_url: "https://api.deepseek.com/v1".to_string(),
            api_key: String::new(),
            model_chat: "deepseek-v4.1-flash".to_string(),
            model_json: "deepseek-v4.1-pro".to_string(),
            temperature: 0.4,
            timeout_secs: 120,
            max_retries: 2,
            schema_strictness: SchemaStrictness::Auto,
            cache_enabled: true,
            reasoning: false,
            fill_needs_review: false,
            max_parallel_lessons: 3,
            pipeline_default_mode: "refine".to_string(),
        }
    }
}

/// Migrate a single deprecated DeepSeek / MiMo model alias to its current canonical ID.
/// Unknown or custom proxy model IDs are returned unchanged (trimmed).
pub fn migrate_deprecated_model(model: &str) -> String {
    match model.trim() {
        "deepseek-v4-flash" | "deepseek-chat" => "deepseek-v4.1-flash".to_string(),
        "deepseek-v4-pro" | "deepseek-reasoner" => "deepseek-v4.1-pro".to_string(),
        "mimo-v2.5-pro" | "mimo-v2-flash" => "mimo-v2.6-pro".to_string(),
        "mimo-v2.5" | "mimo-v2" => "mimo-v2.6".to_string(),
        other => other.to_string(),
    }
}

/// Migrate legacy provider IDs (`kimi` -> `moonshot`) and deprecated DeepSeek/MiMo model IDs.
pub fn migrate_legacy_ai_config(cfg: &mut AiConfig) -> bool {
    let mut changed = false;
    let norm_prov = cfg.provider_id.trim().to_ascii_lowercase();
    if norm_prov == "kimi" {
        cfg.provider_id = "moonshot".to_string();
        changed = true;
    } else if norm_prov == "dashscope" || norm_prov == "tongyi" {
        cfg.provider_id = "qwen".to_string();
        changed = true;
    }

    let migrate_model = |m: &mut String, is_json: bool| -> bool {
        match m.trim() {
            "deepseek-v4-flash" => {
                *m = "deepseek-v4.1-flash".to_string();
                true
            }
            "deepseek-v4-pro" => {
                *m = "deepseek-v4.1-pro".to_string();
                true
            }
            "deepseek-chat" => {
                *m = if is_json {
                    "deepseek-v4.1-pro".to_string()
                } else {
                    "deepseek-v4.1-flash".to_string()
                };
                true
            }
            "deepseek-reasoner" => {
                *m = "deepseek-v4.1-pro".to_string();
                true
            }
            "mimo-v2.5-pro" => {
                *m = "mimo-v2.6-pro".to_string();
                true
            }
            "mimo-v2.5" => {
                *m = "mimo-v2.6".to_string();
                true
            }
            "mimo-v2-flash" | "mimo-v2" => {
                *m = if is_json {
                    "mimo-v2.6-pro".to_string()
                } else {
                    "mimo-v2.6".to_string()
                };
                true
            }
            _ => false,
        }
    };

    if migrate_model(&mut cfg.model_chat, false) {
        changed = true;
    }
    if migrate_model(&mut cfg.model_json, true) {
        changed = true;
    }
    if cfg.max_parallel_lessons == 0 {
        cfg.max_parallel_lessons = 3;
        changed = true;
    }
    changed
}

impl AiConfig {
    pub fn model_for(&self, role: ModelRole) -> &str {
        match role {
            ModelRole::Chat => {
                if self.model_chat.trim().is_empty() {
                    self.model_json.trim()
                } else {
                    self.model_chat.trim()
                }
            }
            ModelRole::Json => {
                if self.model_json.trim().is_empty() {
                    self.model_chat.trim()
                } else {
                    self.model_json.trim()
                }
            }
        }
    }

    pub fn validate_base_url(&self) -> Result<String, AiError> {
        let base = self.base_url.trim().trim_end_matches('/');
        if !(base.starts_with("https://") || base.starts_with("http://")) {
            return Err(AiError::InvalidUrl(base.to_string()));
        }
        Ok(base.to_string())
    }

    pub fn chat_completions_url(&self) -> String {
        let base = self.base_url.trim().trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }

    pub fn is_local_ollama(&self) -> bool {
        let base = self.base_url.trim().to_ascii_lowercase();
        self.provider_id.eq_ignore_ascii_case("ollama")
            || base.starts_with("http://127.0.0.1")
            || base.starts_with("http://localhost")
    }

    /// Migrate legacy provider IDs and deprecated model aliases on `self` in place.
    pub fn migrate_legacy(&mut self) -> bool {
        migrate_legacy_ai_config(self)
    }

    /// True when `base_url` points at `api.deepseek.com` or any `*.deepseek.com` host.
    pub fn is_deepseek_host(&self) -> bool {
        let raw = self.base_url.trim().to_ascii_lowercase();
        let after_scheme = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .unwrap_or(&raw);
        let authority = after_scheme.split('/').next().unwrap_or("");
        let host_port = authority.rsplit('@').next().unwrap_or("");
        let host = host_port.split(':').next().unwrap_or("");
        host == "api.deepseek.com" || host.ends_with(".deepseek.com")
    }

    /// Whether reasoning controls should be sent: true when `self.reasoning` is enabled
    /// or auto-inferred on `*.deepseek.com` hosts (mirroring `AiApiConfig.reasoning_enabled`).
    pub fn should_send_reasoning(&self) -> bool {
        self.reasoning || self.is_deepseek_host()
    }

    /// Resolve reasoning with an optional explicit override (`None` = auto-infer).
    pub fn should_send_reasoning_with_override(&self, explicit: Option<bool>) -> bool {
        match explicit {
            Some(v) => v,
            None => self.should_send_reasoning(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<Vec<ContentPart>>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: content.into(),
            parts: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
            parts: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.into(),
            parts: None,
        }
    }

    /// Construct a multimodal user message carrying text and/or image `ContentPart` segments.
    /// `content` stores a plain-text summary of all text parts for display and fallback.
    pub fn user_multimodal(parts: Vec<ContentPart>) -> Self {
        let fallback_text = parts
            .iter()
            .filter_map(|p| match p {
                ContentPart::Text { text } => Some(text.as_str()),
                ContentPart::ImageUrl { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            role: "user".to_string(),
            content: fallback_text,
            parts: Some(parts),
        }
    }

    /// Convert to an OpenAI Chat Completions wire-format JSON message object,
    /// using an array of content parts when `parts` is populated.
    pub fn to_api_value(&self) -> serde_json::Value {
        if let Some(ref parts) = self.parts {
            if !parts.is_empty() {
                let arr: Vec<serde_json::Value> = parts
                    .iter()
                    .map(|p| match p {
                        ContentPart::Text { text } => {
                            serde_json::json!({ "type": "text", "text": text })
                        }
                        ContentPart::ImageUrl { url } => {
                            serde_json::json!({ "type": "image_url", "image_url": { "url": url } })
                        }
                    })
                    .collect();
                return serde_json::json!({
                    "role": self.role,
                    "content": arr,
                });
            }
        }
        serde_json::json!({
            "role": self.role,
            "content": self.content,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text { text: String },
    ImageUrl { url: String },
}

/// Map raw HTTP status + provider error payload into a concise, actionable Chinese error message.
pub fn friendly_http_error(status: u16, body: &str) -> String {
    let extracted = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("message"))
                .and_then(serde_json::Value::as_str)
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| body.trim().chars().take(240).collect());

    let hint = match status {
        401 => "API Key 无效或已过期，请在「设置 → AI 接口」检查会话 Key",
        402 => "账户余额不足或额度已用尽",
        403 => "接口拒绝访问（权限不足或地区限制）",
        404 => "接口地址或模型名称不存在，请检查 Base URL 与模型名",
        429 => "请求过于频繁（触发限流），请稍后重试或降低并发数",
        500 | 502 | 503 | 504 => "AI 服务端暂时不可用或超时，请稍后重试",
        _ => "AI 接口返回错误",
    };
    if extracted.is_empty() {
        format!("{hint} (HTTP {status})")
    } else {
        format!("{hint} (HTTP {status}): {extracted}")
    }
}

#[derive(Debug, Error)]
pub enum AiError {
    #[error("未配置 AI API Key（请在「设置 → AI 接口配置」中填入会话 Key）")]
    MissingApiKey,
    #[error("AI 接口地址无效（必须以 http:// 或 https:// 开头）：{0}")]
    InvalidUrl(String),
    #[error("请求已取消")]
    Cancelled,
    #[error("已达到 Token 预算上限（{used} / {budget}）")]
    BudgetExceeded { used: u64, budget: u64 },
    #[error("{body}")]
    HttpStatus { status: u16, body: String },
    #[error("网络错误: {0}")]
    Network(#[from] reqwest::Error),
    #[error("JSON 解析失败: {0}")]
    Json(String),
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
}
