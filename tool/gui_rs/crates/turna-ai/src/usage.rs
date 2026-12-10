//! Persistent JSONL token usage & dual-currency (USD/CNY) estimated cost tracker.
//!
//! Mirrors `tool/gui/src/backend/ai_usage.py`:
//! tracks Today vs Total, success vs fail counts, CNY & USD pricing, and JSONL persistence.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::Local;
use serde::{Deserialize, Serialize};

pub const USD_TO_CNY: f64 = 7.25;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct UsageSnapshot {
    pub requests: u64,
    pub success_count: u64,
    pub fail_count: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost_usd: f64,
    pub estimated_cost_cny: f64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UsageSummary {
    pub today: UsageSnapshot,
    pub total: UsageSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
    pub currency: &'static str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UsageRecord {
    ts: String,
    date: String,
    model: String,
    prompt_tokens: u64,
    completion_tokens: u64,
    cost_usd: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost_cny: Option<f64>,
    ok: bool,
}

struct UsageInner {
    today_date: String,
    today: UsageSnapshot,
    total: UsageSnapshot,
    log_path: Option<PathBuf>,
}

pub struct UsageTracker {
    inner: Mutex<UsageInner>,
}

impl Default for UsageTracker {
    fn default() -> Self {
        Self::new_in_memory()
    }
}

impl UsageTracker {
    pub fn new_in_memory() -> Self {
        Self {
            inner: Mutex::new(UsageInner {
                today_date: current_date_str(),
                today: UsageSnapshot::default(),
                total: UsageSnapshot::default(),
                log_path: None,
            }),
        }
    }

    /// Create a persistent usage tracker backed by a JSONL file (loads existing records on init).
    pub fn with_log_path(log_path: PathBuf) -> Self {
        let today_date = current_date_str();
        let mut today = UsageSnapshot::default();
        let mut total = UsageSnapshot::default();

        if let Ok(raw) = fs::read_to_string(&log_path) {
            for line in raw.lines() {
                if let Ok(rec) = serde_json::from_str::<UsageRecord>(line) {
                    apply_record(&mut total, &rec);
                    if rec.date == today_date {
                        apply_record(&mut today, &rec);
                    }
                }
            }
        }

        Self {
            inner: Mutex::new(UsageInner {
                today_date,
                today,
                total,
                log_path: Some(log_path),
            }),
        }
    }

    pub fn log_path(&self) -> Option<PathBuf> {
        self.inner.lock().ok().and_then(|g| g.log_path.clone())
    }

    pub fn log_dir(&self) -> Option<PathBuf> {
        self.log_path()
            .and_then(|p| p.parent().map(Path::to_path_buf))
    }

    pub fn record(&self, model: &str, prompt_tokens: u64, completion_tokens: u64) {
        let (cost_usd, cost_cny) = if let Some((cny, usd)) =
            estimate_cost_cny_usd(model, prompt_tokens, completion_tokens)
        {
            (usd, Some(cny))
        } else {
            (0.0, None)
        };
        let now = Local::now();
        let rec = UsageRecord {
            ts: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            date: now.format("%Y-%m-%d").to_string(),
            model: model.to_string(),
            prompt_tokens,
            completion_tokens,
            cost_usd,
            cost_cny,
            ok: true,
        };
        self.commit_record(rec);
    }

    pub fn record_failure(&self, model: &str) {
        let now = Local::now();
        let rec = UsageRecord {
            ts: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            date: now.format("%Y-%m-%d").to_string(),
            model: model.to_string(),
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_usd: 0.0,
            cost_cny: Some(0.0),
            ok: false,
        };
        self.commit_record(rec);
    }

    fn commit_record(&self, rec: UsageRecord) {
        if let Ok(mut g) = self.inner.lock() {
            let today_now = current_date_str();
            if g.today_date != today_now {
                g.today_date = today_now;
                g.today = UsageSnapshot::default();
            }
            apply_record(&mut g.total, &rec);
            if rec.date == g.today_date {
                apply_record(&mut g.today, &rec);
            }
            if let Some(ref path) = g.log_path {
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Ok(line) = serde_json::to_string(&rec) {
                    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
                        let _ = writeln!(f, "{line}");
                    }
                }
            }
        }
    }

    pub fn snapshot(&self) -> UsageSnapshot {
        self.inner.lock().map(|g| g.total).unwrap_or_default()
    }

    pub fn summary(&self) -> UsageSummary {
        let today_now = current_date_str();
        if let Ok(mut g) = self.inner.lock() {
            if g.today_date != today_now {
                g.today_date = today_now;
                g.today = UsageSnapshot::default();
            }
            UsageSummary {
                today: g.today,
                total: g.total,
            }
        } else {
            UsageSummary::default()
        }
    }

    pub fn reset(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.today = UsageSnapshot::default();
            g.total = UsageSnapshot::default();
            if let Some(ref path) = g.log_path {
                let _ = fs::write(path, "");
            }
        }
    }
}

fn current_date_str() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

fn apply_record(snap: &mut UsageSnapshot, rec: &UsageRecord) {
    snap.requests += 1;
    if rec.ok {
        snap.success_count += 1;
    } else {
        snap.fail_count += 1;
    }
    snap.prompt_tokens += rec.prompt_tokens;
    snap.completion_tokens += rec.completion_tokens;
    snap.total_tokens += rec.prompt_tokens + rec.completion_tokens;
    snap.estimated_cost_usd += rec.cost_usd;
    snap.estimated_cost_cny += rec.cost_cny.unwrap_or(rec.cost_usd * USD_TO_CNY);
}

/// Native model pricing entry (per 1M tokens) aligned with `ai_presets.py`.
/// Returns `None` for unknown or local models so callers can render token-only displays.
pub fn pricing_for_model(model: &str) -> Option<ModelPricing> {
    let m = model.trim().to_ascii_lowercase();
    if m.is_empty() || m.contains("ollama") || m.contains(":7b") || m.contains(":14b") {
        return None;
    }
    match m.as_str() {
        "deepseek-v4.1-flash" | "deepseek-v4-flash" => Some(ModelPricing {
            input_per_million: 0.5,
            output_per_million: 2.0,
            currency: "CNY",
        }),
        "deepseek-v4.1-pro" | "deepseek-v4-pro" => Some(ModelPricing {
            input_per_million: 2.0,
            output_per_million: 8.0,
            currency: "CNY",
        }),
        "deepseek-chat" => Some(ModelPricing {
            input_per_million: 1.0,
            output_per_million: 4.0,
            currency: "CNY",
        }),
        "deepseek-reasoner" => Some(ModelPricing {
            input_per_million: 4.0,
            output_per_million: 16.0,
            currency: "CNY",
        }),
        "mimo-v2.6-pro" | "mimo-v2.5-pro" => Some(ModelPricing {
            input_per_million: 1.0,
            output_per_million: 4.0,
            currency: "CNY",
        }),
        "mimo-v2.6" | "mimo-v2.5" => Some(ModelPricing {
            input_per_million: 0.5,
            output_per_million: 2.0,
            currency: "CNY",
        }),
        "gpt-4o" => Some(ModelPricing {
            input_per_million: 2.5,
            output_per_million: 10.0,
            currency: "USD",
        }),
        "gpt-4o-mini" => Some(ModelPricing {
            input_per_million: 0.15,
            output_per_million: 0.60,
            currency: "USD",
        }),
        _ if m.starts_with("deepseek-") => Some(ModelPricing {
            input_per_million: 1.0,
            output_per_million: 4.0,
            currency: "CNY",
        }),
        _ if m.starts_with("mimo-") => Some(ModelPricing {
            input_per_million: 1.0,
            output_per_million: 4.0,
            currency: "CNY",
        }),
        _ if m.starts_with("gpt-") => Some(ModelPricing {
            input_per_million: 2.5,
            output_per_million: 10.0,
            currency: "USD",
        }),
        _ => None,
    }
}

/// Native cost estimate `(amount, currency)` for a request, returning `None` for unknown models.
pub fn estimate_cost(model: &str, prompt_tokens: u64, completion_tokens: u64) -> Option<(f64, &'static str)> {
    let p = pricing_for_model(model)?;
    let amount = (prompt_tokens as f64 / 1_000_000.0) * p.input_per_million
        + (completion_tokens as f64 / 1_000_000.0) * p.output_per_million;
    Some((amount, p.currency))
}

/// Estimated cost as `(cny, usd)` returning `None` when the model has no known pricing.
pub fn estimate_cost_cny_usd(model: &str, prompt_tokens: u64, completion_tokens: u64) -> Option<(f64, f64)> {
    let (amount, currency) = estimate_cost(model, prompt_tokens, completion_tokens)?;
    if currency == "CNY" {
        Some((amount, amount / USD_TO_CNY))
    } else {
        Some((amount * USD_TO_CNY, amount))
    }
}

/// Native CNY price per 1M tokens `(input_cny, output_cny)`.
/// Returns `None` for unknown or local models (mirroring `ai_usage.py`).
pub fn price_per_million_cny(model: &str) -> Option<(f64, f64)> {
    let p = pricing_for_model(model)?;
    if p.currency == "CNY" {
        Some((p.input_per_million, p.output_per_million))
    } else {
        Some((p.input_per_million * USD_TO_CNY, p.output_per_million * USD_TO_CNY))
    }
}

/// Token estimation heuristic matching `ai_usage.py`:
/// `ascii_chars / 4.0 + non_ascii_chars / 2.0` (returns 0 for empty string, >= 1 otherwise).
pub fn estimate_tokens_from_text(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut ascii_chars = 0usize;
    let mut non_ascii_chars = 0usize;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_chars += 1;
        } else {
            non_ascii_chars += 1;
        }
    }
    ((ascii_chars as f64 / 4.0) + (non_ascii_chars as f64 / 2.0))
        .ceil()
        .max(1.0) as u64
}

pub fn price_per_million_usd(model: &str) -> (f64, f64) {
    let m = model.to_lowercase();
    if m.contains("ollama") || m.contains(":7b") || m.contains(":14b") {
        (0.0, 0.0)
    } else if m.contains("flash") || m.contains("mini") {
        (0.14, 0.28)
    } else if m.contains("deepseek") {
        (0.27, 1.10)
    } else if m.contains("mimo") {
        (0.20, 0.60)
    } else if m.contains("qwen") {
        (0.30, 0.90)
    } else if m.contains("moonshot") || m.contains("kimi") {
        (0.35, 1.00)
    } else if m.contains("gpt-4o") {
        (2.50, 10.00)
    } else {
        (0.0, 0.0)
    }
}
