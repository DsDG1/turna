//! OpenAI-compatible async HTTP + SSE streaming client with schema capability cache,
//! `max_retries == 0`-safe fallback, reasoning mode, non-SSE fallback, multimodal support,
//! URL scheme validation, and persistent token usage tracking.
//!
//! Mirrors `tool/gui/src/backend/ai/client.py` & `parse.py`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{json, Value};

use crate::cache::ResponseCache;
use crate::config::{
    friendly_http_error, AiConfig, AiError, ChatMessage, ContentPart, ModelRole, SchemaStrictness,
};
use crate::usage::UsageTracker;

pub struct AiClient {
    http: reqwest::Client,
    pub cache: Arc<ResponseCache>,
    pub usage: Arc<UsageTracker>,
    /// Process-local memory of `(base_url|model)` endpoints known to reject `json_schema`.
    schema_unsupported: Mutex<HashSet<String>>,
}

impl Default for AiClient {
    fn default() -> Self {
        Self::new()
    }
}

impl AiClient {
    pub fn new() -> Self {
        Self::with_tracker(Arc::new(UsageTracker::default()))
    }

    pub fn with_usage_log(log_path: PathBuf) -> Self {
        Self::with_tracker(Arc::new(UsageTracker::with_log_path(log_path)))
    }

    fn with_tracker(usage: Arc<UsageTracker>) -> Self {
        let http = reqwest::Client::builder()
            .pool_idle_timeout(Duration::from_secs(60))
            .build()
            .expect("build reqwest client");
        Self {
            http,
            cache: Arc::new(ResponseCache::default()),
            usage,
            schema_unsupported: Mutex::new(HashSet::new()),
        }
    }

    fn ensure_auth_and_url(cfg: &AiConfig) -> Result<String, AiError> {
        cfg.validate_base_url()?;
        if cfg.api_key.trim().is_empty() && !cfg.is_local_ollama() {
            return Err(AiError::MissingApiKey);
        }
        Ok(cfg.chat_completions_url())
    }

    fn schema_cap_key(cfg: &AiConfig, model: &str) -> String {
        format!("{}|{model}", cfg.base_url.trim().trim_end_matches('/'))
    }

    fn is_schema_marked_unsupported(&self, key: &str) -> bool {
        self.schema_unsupported
            .lock()
            .map(|g| g.contains(key))
            .unwrap_or(false)
    }

    fn mark_schema_unsupported(&self, key: String) {
        if let Ok(mut g) = self.schema_unsupported.lock() {
            g.insert(key);
        }
    }

    /// Minimal 1-token connectivity probe.
    pub async fn test_connection(&self, cfg: &AiConfig) -> Result<String, AiError> {
        let url = Self::ensure_auth_and_url(cfg)?;
        let model = cfg.model_for(ModelRole::Chat);
        let body = json!({
            "model": model,
            "messages": [{"role": "user", "content": "Reply with OK"}],
            "max_tokens": 4,
            "temperature": 0.0,
        });
        let mut req = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(cfg.timeout_secs.clamp(5, 60)))
            .json(&body);
        if !cfg.api_key.trim().is_empty() {
            req = req.bearer_auth(cfg.api_key.trim());
        }
        let resp = req.send().await?;

        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            self.usage.record_failure(model);
            return Err(AiError::HttpStatus {
                status: status.as_u16(),
                body: friendly_http_error(status.as_u16(), &text),
            });
        }
        let val: Value = serde_json::from_str(&text).map_err(|e| AiError::Json(e.to_string()))?;
        record_usage_from_json(&self.usage, model, &val, None);
        let content = extract_message_content(&val).unwrap_or_else(|| "OK".to_string());
        Ok(format!("连接成功 ({model}): {}", content.trim()))
    }

    /// Request structured JSON output with process-local `json_schema` capability probe,
    /// `max_retries == 0`-safe fallback (`json_schema` -> `json_object` -> plain), reasoning
    /// support, and validated LRU caching.
    pub async fn chat_json(
        &self,
        cfg: &AiConfig,
        messages: &[ChatMessage],
        json_schema: Option<&Value>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, AiError> {
        let url = Self::ensure_auth_and_url(cfg)?;
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }

        let model = cfg.model_for(ModelRole::Json);
        let cap_key = Self::schema_cap_key(cfg, model);
        let effective_schema = if cfg.schema_strictness == SchemaStrictness::Auto
            && self.is_schema_marked_unsupported(&cap_key)
        {
            None
        } else {
            json_schema
        };
        let preferred_rf = build_response_format(cfg.schema_strictness, effective_schema);
        let cache_key = ResponseCache::cache_key(model, messages, preferred_rf.as_ref());

        if cfg.cache_enabled {
            if let Some(hit) = self
                .cache
                .get_validated(&cache_key, |raw| parse_json_obj(raw).is_ok())
            {
                if let Ok(parsed) = parse_json_obj(&hit) {
                    return Ok(parsed);
                }
            }
        }

        let mut rf = preferred_rf;
        let mut retry_attempt = 0usize;
        let mut fallback_steps = 0usize;

        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(AiError::Cancelled);
            }

            let mut payload = json!({
                "model": model,
                "messages": messages,
                "temperature": cfg.temperature,
            });
            apply_reasoning_payload(&mut payload, cfg, model);
            if let Some(ref format_obj) = rf {
                payload["response_format"] = format_obj.clone();
            }

            let mut req = self
                .http
                .post(&url)
                .timeout(Duration::from_secs(cfg.timeout_secs.max(5)))
                .json(&payload);
            if !cfg.api_key.trim().is_empty() {
                req = req.bearer_auth(cfg.api_key.trim());
            }

            match req.send().await {
                Ok(r) => {
                    let status = r.status();
                    let text = r.text().await?;
                    let rf_type = rf
                        .as_ref()
                        .and_then(|v| v.get("type"))
                        .and_then(Value::as_str);

                    // Schema fallback does NOT consume retry attempts (works even when max_retries == 0)
                    if status.as_u16() == 400
                        && cfg.schema_strictness == SchemaStrictness::Auto
                        && fallback_steps < 2
                        && body_suggests_format_error(&text)
                    {
                        if rf_type == Some("json_schema") {
                            self.mark_schema_unsupported(cap_key.clone());
                            rf = Some(json!({"type": "json_object"}));
                            fallback_steps += 1;
                            continue;
                        } else if rf_type == Some("json_object") {
                            rf = None;
                            fallback_steps += 1;
                            continue;
                        }
                    }

                    if !status.is_success() {
                        let friendly = friendly_http_error(status.as_u16(), &text);
                        if retry_attempt < cfg.max_retries
                            && (status.is_server_error() || status.as_u16() == 429)
                        {
                            retry_attempt += 1;
                            tokio::time::sleep(Duration::from_millis(400 * retry_attempt as u64))
                                .await;
                            continue;
                        }
                        self.usage.record_failure(model);
                        return Err(AiError::HttpStatus {
                            status: status.as_u16(),
                            body: friendly,
                        });
                    }

                    let val: Value =
                        serde_json::from_str(&text).map_err(|e| AiError::Json(e.to_string()))?;
                    let raw_content = extract_message_content(&val)
                        .ok_or_else(|| AiError::Json("模型返回内容为空".to_string()))?;
                    record_usage_from_json(
                        &self.usage,
                        model,
                        &val,
                        Some((estimate_messages_tokens(messages), estimate_str_tokens(&raw_content))),
                    );
                    let parsed = parse_json_obj(&raw_content)?;
                    if cfg.cache_enabled {
                        self.cache.put(cache_key, raw_content);
                    }
                    return Ok(parsed);
                }
                Err(e) => {
                    if retry_attempt >= cfg.max_retries {
                        self.usage.record_failure(model);
                        return Err(AiError::Network(e));
                    }
                    retry_attempt += 1;
                    tokio::time::sleep(Duration::from_millis(400 * retry_attempt as u64)).await;
                }
            }
        }
    }

    /// Stream a chat completion via SSE (`stream: true`), with non-SSE JSON fallback
    /// and token estimation fallback when the provider omits `usage`.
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
        let url = Self::ensure_auth_and_url(cfg)?;
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }
        let model = cfg.model_for(role);
        let mut payload = json!({
            "model": model,
            "messages": messages,
            "temperature": cfg.temperature,
            "stream": true,
            "stream_options": { "include_usage": true },
        });
        apply_reasoning_payload(&mut payload, cfg, model);

        let mut req = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(cfg.timeout_secs.max(5)))
            .json(&payload);
        if !cfg.api_key.trim().is_empty() {
            req = req.bearer_auth(cfg.api_key.trim());
        }
        let resp = req.send().await?;

        let status = resp.status();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            self.usage.record_failure(model);
            return Err(AiError::HttpStatus {
                status: status.as_u16(),
                body: friendly_http_error(status.as_u16(), &body),
            });
        }

        // Non-SSE JSON fallback (some proxies/local endpoints return plain JSON even when stream=true)
        if content_type.contains("application/json") && !content_type.contains("event-stream") {
            let text = resp.text().await?;
            let val: Value =
                serde_json::from_str(&text).map_err(|e| AiError::Json(e.to_string()))?;
            let content = extract_message_content(&val).unwrap_or_default();
            if !content.is_empty() {
                on_chunk(&content);
            }
            record_usage_from_json(
                &self.usage,
                model,
                &val,
                Some((estimate_messages_tokens(messages), estimate_str_tokens(&content))),
            );
            return Ok(content);
        }

        let mut stream = resp.bytes_stream();
        let mut buf = String::new();
        let mut full = String::new();
        let mut recorded_usage = false;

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
                    if record_usage_from_json(&self.usage, model, &val, None) {
                        recorded_usage = true;
                    }
                }
            }
        }

        if !recorded_usage {
            let p_est = estimate_messages_tokens(messages);
            let c_est = estimate_str_tokens(&full);
            self.usage.record(model, p_est, c_est);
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
        let mut parts = vec![ContentPart::Text {
            text: user_text.to_string(),
        }];
        for url in image_data_urls {
            parts.push(ContentPart::ImageUrl { url: url.clone() });
        }
        self.chat_multimodal_parts(cfg, system_prompt, &parts, cancel)
            .await
    }

    /// Multimodal chat completion using typed `ContentPart` segments.
    pub async fn chat_multimodal_parts(
        &self,
        cfg: &AiConfig,
        system_prompt: &str,
        parts: &[ContentPart],
        cancel: Option<&AtomicBool>,
    ) -> Result<String, AiError> {
        let url = Self::ensure_auth_and_url(cfg)?;
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }
        let model = cfg.model_for(ModelRole::Chat);
        let user_parts: Vec<Value> = parts
            .iter()
            .map(|p| match p {
                ContentPart::Text { text } => json!({ "type": "text", "text": text }),
                ContentPart::ImageUrl { url } => {
                    json!({ "type": "image_url", "image_url": { "url": url } })
                }
            })
            .collect();
        let mut payload = json!({
            "model": model,
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_parts }
            ],
            "temperature": cfg.temperature,
        });
        apply_reasoning_payload(&mut payload, cfg, model);

        let mut req = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(cfg.timeout_secs.max(15)))
            .json(&payload);
        if !cfg.api_key.trim().is_empty() {
            req = req.bearer_auth(cfg.api_key.trim());
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            self.usage.record_failure(model);
            return Err(AiError::HttpStatus {
                status: status.as_u16(),
                body: friendly_http_error(status.as_u16(), &text),
            });
        }
        let val: Value = serde_json::from_str(&text).map_err(|e| AiError::Json(e.to_string()))?;
        let content = extract_message_content(&val).unwrap_or_default();
        record_usage_from_json(
            &self.usage,
            model,
            &val,
            Some((estimate_str_tokens(system_prompt) + 256, estimate_str_tokens(&content))),
        );
        Ok(content)
    }
}

pub fn apply_reasoning_payload(payload: &mut Value, cfg: &AiConfig, model: &str) {
    if !cfg.reasoning {
        return;
    }
    let prov = cfg.provider_id.to_ascii_lowercase();
    let m = model.to_ascii_lowercase();
    if prov.contains("mimo") || m.contains("mimo") {
        payload["thinking"] = json!({ "type": "enabled" });
    } else {
        payload["reasoning_effort"] = Value::String("medium".to_string());
    }
}

fn body_suggests_format_error(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("response_format")
        || lower.contains("json_schema")
        || lower.contains("structured")
        || lower.contains("schema")
        || lower.contains("unsupported")
        || lower.is_empty()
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

fn estimate_str_tokens(s: &str) -> u64 {
    ((s.chars().count() as f64) / 3.5).ceil().max(1.0) as u64
}

fn estimate_messages_tokens(msgs: &[ChatMessage]) -> u64 {
    msgs.iter()
        .map(|m| estimate_str_tokens(&m.content) + 6)
        .sum()
}

fn record_usage_from_json(
    tracker: &UsageTracker,
    model: &str,
    val: &Value,
    fallback_estimate: Option<(u64, u64)>,
) -> bool {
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
            return true;
        }
    }
    if let Some((p, c)) = fallback_estimate {
        tracker.record(model, p, c);
        return true;
    }
    false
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
