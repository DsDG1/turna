//! Token usage & estimated cost tracker.
//!
//! Mirrors `tool/gui/src/backend/ai_usage.py`.

use std::sync::Mutex;

#[derive(Debug, Clone, Copy, Default)]
pub struct UsageSnapshot {
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost_usd: f64,
}

#[derive(Default)]
pub struct UsageTracker {
    inner: Mutex<UsageSnapshot>,
}

impl UsageTracker {
    pub fn record(&self, model: &str, prompt_tokens: u64, completion_tokens: u64) {
        let (in_per_m, out_per_m) = price_per_million_usd(model);
        let cost = (prompt_tokens as f64 / 1_000_000.0) * in_per_m
            + (completion_tokens as f64 / 1_000_000.0) * out_per_m;
        if let Ok(mut g) = self.inner.lock() {
            g.requests += 1;
            g.prompt_tokens += prompt_tokens;
            g.completion_tokens += completion_tokens;
            g.total_tokens += prompt_tokens + completion_tokens;
            g.estimated_cost_usd += cost;
        }
    }

    pub fn snapshot(&self) -> UsageSnapshot {
        self.inner.lock().map(|g| *g).unwrap_or_default()
    }

    pub fn reset(&self) {
        if let Ok(mut g) = self.inner.lock() {
            *g = UsageSnapshot::default();
        }
    }
}

fn price_per_million_usd(model: &str) -> (f64, f64) {
    let m = model.to_lowercase();
    if m.contains("flash") {
        (0.14, 0.28)
    } else if m.contains("deepseek") {
        (0.27, 1.10)
    } else if m.contains("mimo") {
        (0.20, 0.60)
    } else {
        (0.50, 1.50)
    }
}
