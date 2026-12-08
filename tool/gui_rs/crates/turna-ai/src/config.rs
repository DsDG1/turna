//! AI client configuration, dual-model routing, and error types.
//!
//! Mirrors `tool/gui/src/backend/ai/config.py`.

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

#[derive(Debug, Clone)]
pub struct AiConfig {
    pub base_url: String,
    pub api_key: String,
    pub model_chat: String,
    pub model_json: String,
    pub temperature: f32,
    pub timeout_secs: u64,
    pub max_retries: usize,
    pub schema_strictness: SchemaStrictness,
    pub cache_enabled: bool,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.deepseek.com/v1".to_string(),
            api_key: String::new(),
            model_chat: "deepseek-v4.1-flash".to_string(),
            model_json: "deepseek-v4.1-pro".to_string(),
            temperature: 0.4,
            timeout_secs: 120,
            max_retries: 2,
            schema_strictness: SchemaStrictness::Auto,
            cache_enabled: true,
        }
    }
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

    pub fn chat_completions_url(&self) -> String {
        let base = self.base_url.trim().trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.into(),
        }
    }
}

#[derive(Debug, Error)]
pub enum AiError {
    #[error("未配置 AI API Key（请在「设置 → AI 接口配置」中填入会话 Key）")]
    MissingApiKey,
    #[error("请求已取消")]
    Cancelled,
    #[error("HTTP 请求失败 ({status}): {body}")]
    HttpStatus { status: u16, body: String },
    #[error("网络错误: {0}")]
    Network(#[from] reqwest::Error),
    #[error("JSON 解析失败: {0}")]
    Json(String),
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
}
