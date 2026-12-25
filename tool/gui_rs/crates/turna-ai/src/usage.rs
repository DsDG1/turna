//! Persistent JSONL token usage & dual-currency (USD/CNY) estimated cost tracker.
//!
//! Mirrors the retired Python editor:
//! tracks Today vs Total, success vs fail counts, CNY & USD pricing, and JSONL persistence.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};

pub const USD_TO_CNY: f64 = 7.25;
const CHECKPOINT_VERSION: u32 = 1;
const CHECKPOINT_FILE_NAME: &str = "ai_usage_summary.json";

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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UsageCheckpoint {
    version: u32,
    log_file_name: String,
    today_date: String,
    today: UsageSnapshot,
    total: UsageSnapshot,
    log_byte_offset: u64,
}

struct UsageInner {
    today_naive: NaiveDate,
    today_date: String,
    today: UsageSnapshot,
    total: UsageSnapshot,
    log_path: Option<PathBuf>,
}

struct UsageIoState {
    today_date: String,
    today: UsageSnapshot,
    total: UsageSnapshot,
}

pub struct UsageTracker {
    inner: Mutex<UsageInner>,
    io_state: Mutex<UsageIoState>,
    today_spend_usd_bits: AtomicU64,
    total_spend_usd_bits: AtomicU64,
}

impl Default for UsageTracker {
    fn default() -> Self {
        Self::new_in_memory()
    }
}

fn checkpoint_path_for(log_path: &Path) -> PathBuf {
    match log_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(CHECKPOINT_FILE_NAME),
        _ => PathBuf::from(CHECKPOINT_FILE_NAME),
    }
}

fn log_file_name_for(log_path: &Path) -> String {
    log_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string()
}

fn write_checkpoint_fast(log_path: &Path, cp: &UsageCheckpoint) {
    let cp_path = checkpoint_path_for(log_path);
    if let Some(parent) = cp_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp_path = cp_path.with_extension("json.tmp");
    if let Ok(bytes) = serde_json::to_vec(cp) {
        if fs::write(&tmp_path, &bytes).is_ok() {
            let _ = fs::rename(&tmp_path, &cp_path);
        }
    }
}

fn parse_jsonl_from_offset(
    log_path: &Path,
    offset: u64,
    today_date: &str,
    today: &mut UsageSnapshot,
    total: &mut UsageSnapshot,
) -> std::io::Result<u64> {
    let mut file = File::open(log_path)?;
    if offset > 0 {
        file.seek(SeekFrom::Start(offset))?;
    }
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut pos = offset;
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        pos += n as u64;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<UsageRecord>(trimmed) {
            apply_record(total, &rec);
            if rec.date == today_date {
                apply_record(today, &rec);
            }
        }
    }
    Ok(pos)
}

impl UsageTracker {
    pub fn new_in_memory() -> Self {
        let today_naive = Local::now().date_naive();
        let today_date = today_naive.format("%Y-%m-%d").to_string();
        Self {
            inner: Mutex::new(UsageInner {
                today_naive,
                today_date: today_date.clone(),
                today: UsageSnapshot::default(),
                total: UsageSnapshot::default(),
                log_path: None,
            }),
            io_state: Mutex::new(UsageIoState {
                today_date,
                today: UsageSnapshot::default(),
                total: UsageSnapshot::default(),
            }),
            today_spend_usd_bits: AtomicU64::new(0.0f64.to_bits()),
            total_spend_usd_bits: AtomicU64::new(0.0f64.to_bits()),
        }
    }

    /// Create a persistent usage tracker backed by a JSONL file (loads existing records on init,
    /// using a lightweight `ai_usage_summary.json` checkpoint to parse only newly appended bytes).
    pub fn with_log_path(log_path: PathBuf) -> Self {
        let today_naive = Local::now().date_naive();
        let today_date = today_naive.format("%Y-%m-%d").to_string();
        let mut today = UsageSnapshot::default();
        let mut total = UsageSnapshot::default();

        if let Ok(meta) = fs::metadata(&log_path) {
            let file_len = meta.len();
            let expected_name = log_file_name_for(&log_path);
            let cp_path = checkpoint_path_for(&log_path);
            let mut start_offset = 0u64;
            let mut checkpoint_valid = false;

            if let Ok(cp_raw) = fs::read_to_string(&cp_path) {
                if let Ok(cp) = serde_json::from_str::<UsageCheckpoint>(&cp_raw) {
                    if cp.version == CHECKPOINT_VERSION
                        && cp.log_file_name == expected_name
                        && cp.today_date == today_date
                        && cp.log_byte_offset <= file_len
                    {
                        today = cp.today;
                        total = cp.total;
                        start_offset = cp.log_byte_offset;
                        checkpoint_valid = true;
                    }
                }
            }

            if !checkpoint_valid || start_offset < file_len {
                if let Ok(end_offset) = parse_jsonl_from_offset(
                    &log_path,
                    start_offset,
                    &today_date,
                    &mut today,
                    &mut total,
                ) {
                    write_checkpoint_fast(
                        &log_path,
                        &UsageCheckpoint {
                            version: CHECKPOINT_VERSION,
                            log_file_name: expected_name,
                            today_date: today_date.clone(),
                            today,
                            total,
                            log_byte_offset: end_offset,
                        },
                    );
                }
            }
        }

        let today_bits = today.estimated_cost_usd.to_bits();
        let total_bits = total.estimated_cost_usd.to_bits();

        Self {
            inner: Mutex::new(UsageInner {
                today_naive,
                today_date: today_date.clone(),
                today,
                total,
                log_path: Some(log_path),
            }),
            io_state: Mutex::new(UsageIoState {
                today_date,
                today,
                total,
            }),
            today_spend_usd_bits: AtomicU64::new(today_bits),
            total_spend_usd_bits: AtomicU64::new(total_bits),
        }
    }

    pub fn log_path(&self) -> Option<PathBuf> {
        self.inner.lock().ok().and_then(|g| g.log_path.clone())
    }

    pub fn log_dir(&self) -> Option<PathBuf> {
        self.log_path()
            .and_then(|p| p.parent().map(Path::to_path_buf))
    }

    /// Lock-free fast-path read of today's estimated USD spend for GUI rendering.
    #[inline]
    pub fn today_spend_usd_fast(&self) -> f64 {
        f64::from_bits(self.today_spend_usd_bits.load(Ordering::Relaxed))
    }

    /// Lock-free fast-path read of total estimated USD spend for GUI rendering.
    #[inline]
    pub fn total_spend_usd_fast(&self) -> f64 {
        f64::from_bits(self.total_spend_usd_bits.load(Ordering::Relaxed))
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
        let today_naive = now.date_naive();
        let date = today_naive.format("%Y-%m-%d").to_string();
        let rec = UsageRecord {
            ts: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            date,
            model: model.to_string(),
            prompt_tokens,
            completion_tokens,
            cost_usd,
            cost_cny,
            ok: true,
        };
        self.commit_record(rec, today_naive);
    }

    pub fn record_failure(&self, model: &str) {
        let now = Local::now();
        let today_naive = now.date_naive();
        let date = today_naive.format("%Y-%m-%d").to_string();
        let rec = UsageRecord {
            ts: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            date,
            model: model.to_string(),
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_usd: 0.0,
            cost_cny: Some(0.0),
            ok: false,
        };
        self.commit_record(rec, today_naive);
    }

    fn commit_record(&self, rec: UsageRecord, today_naive: NaiveDate) {
        let log_path = {
            let Ok(mut g) = self.inner.lock() else {
                return;
            };
            if g.today_naive != today_naive {
                g.today_naive = today_naive;
                g.today_date = rec.date.clone();
                g.today = UsageSnapshot::default();
            }
            apply_record(&mut g.total, &rec);
            if rec.date == g.today_date {
                apply_record(&mut g.today, &rec);
            }
            self.today_spend_usd_bits
                .store(g.today.estimated_cost_usd.to_bits(), Ordering::Relaxed);
            self.total_spend_usd_bits
                .store(g.total.estimated_cost_usd.to_bits(), Ordering::Relaxed);
            g.log_path.clone()
        };

        // Perform all disk I/O outside `self.inner` so readers (`summary`/`snapshot`) never block.
        if let Some(path) = log_path {
            if let Ok(mut io_g) = self.io_state.lock() {
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Ok(line) = serde_json::to_string(&rec) {
                    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
                        if writeln!(f, "{line}").is_ok() {
                            if io_g.today_date != rec.date {
                                io_g.today_date = rec.date.clone();
                                io_g.today = UsageSnapshot::default();
                            }
                            apply_record(&mut io_g.total, &rec);
                            if rec.date == io_g.today_date {
                                apply_record(&mut io_g.today, &rec);
                            }
                            if let Ok(meta) = f.metadata() {
                                write_checkpoint_fast(
                                    &path,
                                    &UsageCheckpoint {
                                        version: CHECKPOINT_VERSION,
                                        log_file_name: log_file_name_for(&path),
                                        today_date: io_g.today_date.clone(),
                                        today: io_g.today,
                                        total: io_g.total,
                                        log_byte_offset: meta.len(),
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn snapshot(&self) -> UsageSnapshot {
        self.inner.lock().map(|g| g.total).unwrap_or_default()
    }

    pub fn summary(&self) -> UsageSummary {
        let today_naive = Local::now().date_naive();
        if let Ok(mut g) = self.inner.lock() {
            if g.today_naive != today_naive {
                g.today_naive = today_naive;
                g.today_date = today_naive.format("%Y-%m-%d").to_string();
                g.today = UsageSnapshot::default();
                self.today_spend_usd_bits
                    .store(0.0f64.to_bits(), Ordering::Relaxed);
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
        let today_naive = Local::now().date_naive();
        let (log_path, today_date) = {
            let Ok(mut g) = self.inner.lock() else {
                return;
            };
            if g.today_naive != today_naive {
                g.today_naive = today_naive;
                g.today_date = today_naive.format("%Y-%m-%d").to_string();
            }
            g.today = UsageSnapshot::default();
            g.total = UsageSnapshot::default();
            self.today_spend_usd_bits
                .store(0.0f64.to_bits(), Ordering::Relaxed);
            self.total_spend_usd_bits
                .store(0.0f64.to_bits(), Ordering::Relaxed);
            (g.log_path.clone(), g.today_date.clone())
        };

        if let Some(path) = log_path {
            if let Ok(mut io_g) = self.io_state.lock() {
                io_g.today_date = today_date;
                io_g.today = UsageSnapshot::default();
                io_g.total = UsageSnapshot::default();
                let _ = fs::write(&path, "");
                let _ = fs::remove_file(checkpoint_path_for(&path));
            }
        }
    }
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
pub fn estimate_cost(
    model: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
) -> Option<(f64, &'static str)> {
    let p = pricing_for_model(model)?;
    let amount = (prompt_tokens as f64 / 1_000_000.0) * p.input_per_million
        + (completion_tokens as f64 / 1_000_000.0) * p.output_per_million;
    Some((amount, p.currency))
}

/// Estimated cost as `(cny, usd)` returning `None` when the model has no known pricing.
pub fn estimate_cost_cny_usd(
    model: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
) -> Option<(f64, f64)> {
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
        Some((
            p.input_per_million * USD_TO_CNY,
            p.output_per_million * USD_TO_CNY,
        ))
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
