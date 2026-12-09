//! OpenAI-compatible async HTTP + SSE streaming client with schema fallback & caching.
//!
//! Mirrors `tool/gui/src/backend/ai/client.py` & `parse.py`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{json, Value};

use crate::cache::ResponseCache;
use crate::config::{AiConfig, AiError, ChatMessage, ModelRole, SchemaStrictness};
use crate::usage::UsageTracker;

pub struct AiClient {
    http: reqwest::Client,
    pub cache: Arc<ResponseCache>,
    pub usage: Arc<UsageTracker>,
}

impl Default for AiClient {
    fn default() -> Self {
        Self::new()
    }
}

impl AiClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .pool_idle_timeout(Duration::from_secs(60))
            .build()
            .expect("build reqwest client");
        Self {
            http,
            cache: Arc::new(ResponseCache::default()),
            usage: Arc::new(UsageTracker::default()),
        }
    }

    /// Minimal 1-token connectivity probe.
    pub async fn test_connection(&self, cfg: &AiConfig) -> Result<String, AiError> {
        if cfg.api_key.trim().is_empty() {
            return Err(AiError::MissingApiKey);
        }
        let model = cfg.model_for(ModelRole::Chat);
        let body = json!({
            "model": model,
            "messages": [{"role": "user", "content": "Reply with OK"}],
            "max_tokens": 4,
            "temperature": 0.0,
        });
        let resp = self
            .http
            .post(cfg.chat_completions_url())
            .bearer_auth(cfg.api_key.trim())
            .timeout(Duration::from_secs(cfg.timeout_secs.clamp(5, 60)))
            .json(&body)
            .send()
            .await?;

        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(AiError::HttpStatus {
                status: status.as_u16(),
                body: text,
            });
        }
        let val: Value = serde_json::from_str(&text).map_err(|e| AiError::Json(e.to_string()))?;
        record_usage_from_json(&self.usage, model, &val);
        let content = extract_message_content(&val).unwrap_or_else(|| "OK".to_string());
        Ok(format!("连接成功 ({model}): {}", content.trim()))
    }

    /// Request structured JSON output with optional `json_schema` strictness fallback
    /// (`json_schema` HTTP 400 -> automatic fallback to `json_object`) and LRU caching.
    pub async fn chat_json(
        &self,
        cfg: &AiConfig,
        messages: &[ChatMessage],
        json_schema: Option<&Value>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, AiError> {
        if cfg.api_key.trim().is_empty() {
            return Err(AiError::MissingApiKey);
        }
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }

        let model = cfg.model_for(ModelRole::Json);
        let preferred_rf = build_response_format(cfg.schema_strictness, json_schema);
        let cache_key = ResponseCache::cache_key(model, messages, preferred_rf.as_ref());

        if cfg.cache_enabled {
            if let Some(hit) = self.cache.get(&cache_key) {
                if let Ok(parsed) = parse_json_obj(&hit) {
                    return Ok(parsed);
                }
            }
        }

        let mut rf = preferred_rf;
        let mut last_err: Option<AiError> = None;

        for attempt in 0..=cfg.max_retries {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(AiError::Cancelled);
            }

            let mut payload = json!({
                "model": model,
                "messages": messages,
                "temperature": cfg.temperature,
            });
            if let Some(ref format_obj) = rf {
                payload["response_format"] = format_obj.clone();
            }

            let resp = self
                .http
                .post(cfg.chat_completions_url())
                .bearer_auth(cfg.api_key.trim())
                .timeout(Duration::from_secs(cfg.timeout_secs.max(5)))
                .json(&payload)
                .send()
                .await;

            match resp {
                Ok(r) => {
                    let status = r.status();
                    let text = r.text().await?;
                    if status.as_u16() == 400
                        && cfg.schema_strictness == SchemaStrictness::Auto
                        && rf
                            .as_ref()
                            .and_then(|v| v.get("type"))
                            .and_then(Value::as_str)
                            == Some("json_schema")
                    {
                        // Auto-fallback from strict json_schema to json_object
                        rf = Some(json!({"type": "json_object"}));
                        continue;
                    }
                    if !status.is_success() {
                        last_err = Some(AiError::HttpStatus {
                            status: status.as_u16(),
                            body: text,
                        });
                        if attempt < cfg.max_retries && status.is_server_error() {
                            continue;
                        }
                        return Err(last_err.unwrap());
                    }

                    let val: Value =
                        serde_json::from_str(&text).map_err(|e| AiError::Json(e.to_string()))?;
                    record_usage_from_json(&self.usage, model, &val);
                    let raw_content = extract_message_content(&val)
                        .ok_or_else(|| AiError::Json("模型返回内容为空".to_string()))?;
                    let parsed = parse_json_obj(&raw_content)?;
                    if cfg.cache_enabled {
                        self.cache.put(cache_key, raw_content);
                    }
                    return Ok(parsed);
                }
                Err(e) => {
                    last_err = Some(AiError::Network(e));
                    if attempt >= cfg.max_retries {
                        return Err(last_err.unwrap());
                    }
                }
            }
        }

        Err(last_err.unwrap_or_else(|| AiError::Json("未知请求失败".to_string())))
    }

    /// Stream a chat completion via SSE (`stream: true`), invoking `on_chunk` for each delta.
    pub async fn chat_stream<F>(
        &self,
        cfg: &AiConfig,
        role: ModelRole,
        messages: &[ChatMessage],
        cancel: Option<&AtomicBool>,
        mut on_chunk: F,
    ) -> Result<String, AiError>
    where
        F: FnMut(&str),
    {
        if cfg.api_key.trim().is_empty() {
            return Err(AiError::MissingApiKey);
        }
        let model = cfg.model_for(role);
        let payload = json!({
            "model": model,
            "messages": messages,
            "temperature": cfg.temperature,
            "stream": true,
            "stream_options": { "include_usage": true },
        });

        let resp = self
            .http
            .post(cfg.chat_completions_url())
            .bearer_auth(cfg.api_key.trim())
            .timeout(Duration::from_secs(cfg.timeout_secs.max(5)))
            .json(&payload)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(AiError::HttpStatus {
                status: status.as_u16(),
                body,
            });
        }

        let mut stream = resp.bytes_stream();
        let mut buf = String::new();
        let mut full = String::new();

        while let Some(chunk_res) = stream.next().await {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(AiError::Cancelled);
            }
            let bytes = chunk_res?;
            buf.push_str(&String::from_utf8_lossy(&bytes));

            while let Some(pos) = buf.find('\n') {
                let line = buf[..pos].trim().to_string();
                buf.drain(..=pos);
                let Some(data) = line.strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim();
                if data.is_empty() || data == "[DONE]" {
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<Value>(data) {
                    if let Some(delta) = val
                        .pointer("/choices/0/delta/content")
                        .and_then(Value::as_str)
                    {
                        full.push_str(delta);
                        on_chunk(delta);
                    }
                    record_usage_from_json(&self.usage, model, &val);
                }
            }
        }
        Ok(full)
    }

    /// Multimodal chat completion supporting text + base64 `image_url` attachments.
    pub async fn chat_multimodal(
        &self,
        cfg: &AiConfig,
        system_prompt: &str,
        user_text: &str,
        image_data_urls: &[String],
        cancel: Option<&AtomicBool>,
    ) -> Result<String, AiError> {
        if cfg.api_key.trim().is_empty() {
            return Err(AiError::MissingApiKey);
        }
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }
        let model = cfg.model_for(ModelRole::Chat);
        let mut user_parts = vec![json!({ "type": "text", "text": user_text })];
        for url in image_data_urls {
            user_parts.push(json!({
                "type": "image_url",
                "image_url": { "url": url }
            }));
        }
        let payload = json!({
            "model": model,
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_parts }
            ],
            "temperature": cfg.temperature,
        });
        let resp = self
            .http
            .post(cfg.chat_completions_url())
            .bearer_auth(cfg.api_key.trim())
            .timeout(Duration::from_secs(cfg.timeout_secs.max(15)))
            .json(&payload)
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(AiError::HttpStatus {
                status: status.as_u16(),
                body: text,
            });
        }
        let val: Value = serde_json::from_str(&text).map_err(|e| AiError::Json(e.to_string()))?;
        record_usage_from_json(&self.usage, model, &val);
        Ok(extract_message_content(&val).unwrap_or_default())
    }
}

fn build_response_format(strictness: SchemaStrictness, schema: Option<&Value>) -> Option<Value> {
    match strictness {
        SchemaStrictness::Off => None,
        SchemaStrictness::Auto | SchemaStrictness::On => {
            if let Some(s) = schema {
                Some(json!({
                    "type": "json_schema",
                    "json_schema": s,
                }))
            } else {
                Some(json!({ "type": "json_object" }))
            }
        }
    }
}

fn extract_message_content(val: &Value) -> Option<String> {
    val.pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn record_usage_from_json(tracker: &UsageTracker, model: &str, val: &Value) {
    if let Some(usage) = val.get("usage") {
        let prompt = usage
            .get("prompt_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let completion = usage
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if prompt > 0 || completion > 0 {
            tracker.record(model, prompt, completion);
        }
    }
}

/// Parse a JSON object/array from raw LLM output, stripping optional ```json fences.
pub fn parse_json_obj(raw: &str) -> Result<Value, AiError> {
    let trimmed = raw.trim();
    let stripped = if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .find('\n')
            .map(|i| &rest[i + 1..])
            .unwrap_or(rest);
        after_lang
            .trim_end()
            .strip_suffix("```")
            .unwrap_or(after_lang)
            .trim()
    } else {
        trimmed
    };

    if let Ok(v) = serde_json::from_str::<Value>(stripped) {
        return Ok(v);
    }
    // Best-effort brace slice fallback
    if let (Some(start), Some(end)) = (stripped.find('{'), stripped.rfind('}')) {
        if end > start {
            if let Ok(v) = serde_json::from_str::<Value>(&stripped[start..=end]) {
                return Ok(v);
            }
        }
    }
    Err(AiError::Json(format!(
        "无法解析模型 JSON 响应（前 160 字符）：{}",
        stripped.chars().take(160).collect::<String>()
    )))
}
