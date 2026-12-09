//! Context Bus, Focus Ring (`Busy > AiScope > Pin > Selection`), Persisted Escalating
//! DeferStore (`15m -> 30m -> 60m -> archived`), Mute State, Metrics, Background Job Registry,
//! and 3-state Circuit Breaker (`Closed` / `Open` / `HalfOpen` + burst throttle).
//!
//! Mirrors `tool/gui/src/backend/experience/{context_bus,focus_ring,defer_store,circuit_breaker,metrics,job_registry,proactive}.py`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use turna_course_core::write_json_atomic;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FocusSnapshot {
    pub active_view: String,
    pub surface: String,
    pub section_id: Option<String>,
    pub unit_id: Option<String>,
    pub lesson_id: Option<String>,
    pub selected_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ContextEvent {
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct ExperienceMetrics {
    pub suggestions_accepted: u64,
    pub suggestions_deferred: u64,
    pub commands_executed: u64,
    pub circuit_trips: u64,
}

#[derive(Debug, Clone)]
pub struct BackgroundJobInfo {
    pub id: String,
    pub label: String,
    pub status: String,
    pub progress: Option<f32>,
    pub node_id: Option<String>,
    pub done: bool,
    pub failed: bool,
    pub cancellable: bool,
    pub cancel_requested: bool,
}

/// Persisted escalating backoff entry for a deferred suggestion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeferEntry {
    pub suggestion_id: String,
    pub defer_count: u32,
    pub until_epoch_secs: Option<i64>,
    pub archived: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DeferStoreFile {
    entries: HashMap<String, DeferEntry>,
    mute_until_epoch_secs: Option<i64>,
    mute_forever: bool,
}

/// 3-state Circuit Breaker state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed,
    Open,
    HalfOpen,
}

impl CircuitState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Closed => "正常 (Closed)",
            Self::Open => "熔断 (Open)",
            Self::HalfOpen => "半开试探 (HalfOpen)",
        }
    }
}

#[derive(Debug, Clone)]
struct CircuitRecord {
    state: CircuitState,
    failures: u32,
    last_failure: Instant,
    opened_at: Option<Instant>,
    burst_timestamps: VecDeque<Instant>,
}

impl Default for CircuitRecord {
    fn default() -> Self {
        Self {
            state: CircuitState::Closed,
            failures: 0,
            last_failure: Instant::now(),
            opened_at: None,
            burst_timestamps: VecDeque::new(),
        }
    }
}

/// Priority-resolved active focus from `FocusRing` (`Busy > AiScope > Pin > Selection`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedFocus {
    Busy(String),
    AiScope(String),
    Pin(String),
    Selection(String),
    None,
}

pub struct ContextBus {
    pub focus: FocusSnapshot,
    pub focus_ring: VecDeque<FocusSnapshot>,
    pub busy_node: Option<String>,
    pub ai_scope_node: Option<String>,
    pub pinned_node: Option<String>,
    pub metrics: ExperienceMetrics,
    pub jobs: Vec<BackgroundJobInfo>,
    history: VecDeque<ContextEvent>,
    deferred: HashMap<String, DeferEntry>,
    defer_store_path: Option<PathBuf>,
    mute_until_epoch: Option<i64>,
    mute_forever: bool,
    circuits: HashMap<String, CircuitRecord>,
}

impl Default for ContextBus {
    fn default() -> Self {
        Self {
            focus: FocusSnapshot::default(),
            focus_ring: VecDeque::with_capacity(10),
            busy_node: None,
            ai_scope_node: None,
            pinned_node: None,
            metrics: ExperienceMetrics::default(),
            jobs: Vec::new(),
            history: VecDeque::with_capacity(100),
            deferred: HashMap::new(),
            defer_store_path: None,
            mute_until_epoch: None,
            mute_forever: false,
            circuits: HashMap::new(),
        }
    }
}

impl ContextBus {
    /// Attach a disk persistence path for the escalating DeferStore & mute state.
    pub fn attach_defer_store(&mut self, path: PathBuf) {
        self.defer_store_path = Some(path.clone());
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(parsed) = serde_json::from_str::<DeferStoreFile>(&raw) {
                self.deferred = parsed.entries;
                self.mute_until_epoch = parsed.mute_until_epoch_secs;
                self.mute_forever = parsed.mute_forever;
            }
        }
    }

    fn persist_defer_store(&self) {
        if let Some(ref p) = self.defer_store_path {
            let doc = DeferStoreFile {
                entries: self.deferred.clone(),
                mute_until_epoch_secs: self.mute_until_epoch,
                mute_forever: self.mute_forever,
            };
            let _ = write_json_atomic(p, &doc);
        }
    }

    pub fn emit(&mut self, kind: impl Into<String>, detail: impl Into<String>) {
        self.history.push_front(ContextEvent {
            kind: kind.into(),
            detail: detail.into(),
        });
        while self.history.len() > 100 {
            self.history.pop_back();
        }
    }

    pub fn update_focus(
        &mut self,
        active_view: impl Into<String>,
        section_id: Option<String>,
        unit_id: Option<String>,
        lesson_id: Option<String>,
    ) {
        let view = active_view.into();
        let selected_ids = self.focus.selected_ids.clone();
        self.update_focus_full(view.clone(), view, section_id, unit_id, lesson_id, selected_ids);
    }

    pub fn update_focus_full(
        &mut self,
        active_view: impl Into<String>,
        surface: impl Into<String>,
        section_id: Option<String>,
        unit_id: Option<String>,
        lesson_id: Option<String>,
        selected_ids: Vec<String>,
    ) {
        let next = FocusSnapshot {
            active_view: active_view.into(),
            surface: surface.into(),
            section_id,
            unit_id,
            lesson_id,
            selected_ids,
        };
        if next != self.focus {
            self.focus_ring.push_front(self.focus.clone());
            while self.focus_ring.len() > 10 {
                self.focus_ring.pop_back();
            }
            self.focus = next;
        }
    }

    /// Resolve highest-priority working focus: `Busy > AiScope > Pin > Selection`.
    pub fn resolve_focus_priority(&self) -> ResolvedFocus {
        if let Some(ref b) = self.busy_node {
            return ResolvedFocus::Busy(b.clone());
        }
        if let Some(ref a) = self.ai_scope_node {
            return ResolvedFocus::AiScope(a.clone());
        }
        if let Some(ref p) = self.pinned_node {
            return ResolvedFocus::Pin(p.clone());
        }
        if let Some(ref l) = self.focus.lesson_id {
            return ResolvedFocus::Selection(l.clone());
        }
        if let Some(ref u) = self.focus.unit_id {
            return ResolvedFocus::Selection(u.clone());
        }
        if let Some(ref s) = self.focus.section_id {
            return ResolvedFocus::Selection(s.clone());
        }
        ResolvedFocus::None
    }

    pub fn recent_events(&self, limit: usize) -> Vec<&ContextEvent> {
        self.history.iter().take(limit).collect()
    }

    /// Escalating defer backoff: 1st = 15m, 2nd = 30m, 3rd = 60m, 4th+ = archived permanently.
    pub fn defer_suggestion(&mut self, suggestion_id: &str) {
        let now = Utc::now().timestamp();
        let entry = self
            .deferred
            .entry(suggestion_id.to_string())
            .or_insert_with(|| DeferEntry {
                suggestion_id: suggestion_id.to_string(),
                defer_count: 0,
                until_epoch_secs: None,
                archived: false,
            });
        entry.defer_count += 1;
        match entry.defer_count {
            1 => {
                entry.until_epoch_secs = Some(now + 15 * 60);
                entry.archived = false;
            }
            2 => {
                entry.until_epoch_secs = Some(now + 30 * 60);
                entry.archived = false;
            }
            3 => {
                entry.until_epoch_secs = Some(now + 60 * 60);
                entry.archived = false;
            }
            _ => {
                entry.until_epoch_secs = None;
                entry.archived = true;
            }
        }
        self.metrics.suggestions_deferred += 1;
        self.persist_defer_store();
    }

    pub fn defer_suggestion_for(&mut self, suggestion_id: &str, minutes: u64) {
        let now = Utc::now().timestamp();
        let entry = self
            .deferred
            .entry(suggestion_id.to_string())
            .or_insert_with(|| DeferEntry {
                suggestion_id: suggestion_id.to_string(),
                defer_count: 0,
                until_epoch_secs: None,
                archived: false,
            });
        entry.defer_count += 1;
        entry.until_epoch_secs = Some(now + (minutes as i64) * 60);
        entry.archived = false;
        self.metrics.suggestions_deferred += 1;
        self.persist_defer_store();
    }

    pub fn archive_suggestion(&mut self, suggestion_id: &str) {
        let entry = self
            .deferred
            .entry(suggestion_id.to_string())
            .or_insert_with(|| DeferEntry {
                suggestion_id: suggestion_id.to_string(),
                defer_count: 4,
                until_epoch_secs: None,
                archived: true,
            });
        entry.archived = true;
        entry.until_epoch_secs = None;
        self.metrics.suggestions_deferred += 1;
        self.persist_defer_store();
    }

    pub fn defer_count(&self, suggestion_id: &str) -> u32 {
        self.deferred
            .get(suggestion_id)
            .map(|e| e.defer_count)
            .unwrap_or(0)
    }

    pub fn is_deferred(&self, suggestion_id: &str) -> bool {
        let Some(entry) = self.deferred.get(suggestion_id) else {
            return false;
        };
        if entry.archived {
            return true;
        }
        match entry.until_epoch_secs {
            None => true,
            Some(until) => Utc::now().timestamp() < until,
        }
    }

    /// Return suggestion IDs whose defer cooldown has elapsed (non-archived).
    pub fn resurface_candidates(&self) -> Vec<String> {
        let now = Utc::now().timestamp();
        self.deferred
            .values()
            .filter(|e| !e.archived && e.until_epoch_secs.is_some_and(|u| now >= u))
            .map(|e| e.suggestion_id.clone())
            .collect()
    }

    /// Purge deferred entries whose underlying findings are no longer present in `active_ids`.
    pub fn purge_resolved(&mut self, active_ids: &HashSet<String>) -> usize {
        let before = self.deferred.len();
        self.deferred.retain(|id, _| active_ids.contains(id));
        let removed = before.saturating_sub(self.deferred.len());
        if removed > 0 {
            self.persist_defer_store();
        }
        removed
    }

    pub fn clear_deferred(&mut self) {
        self.deferred.clear();
        self.persist_defer_store();
    }

    pub fn mute_for_hours(&mut self, hours: u64) {
        self.mute_forever = false;
        self.mute_until_epoch = Some(Utc::now().timestamp() + (hours as i64) * 3600);
        self.emit("mute", format!("已静音主动建议 {hours} 小时"));
        self.persist_defer_store();
    }

    pub fn mute_until_end_of_day(&mut self) {
        self.mute_forever = false;
        let now_local = Local::now();
        let eod = now_local
            .date_naive()
            .and_hms_opt(23, 59, 59)
            .and_then(|dt| Local.from_local_datetime(&dt).single())
            .map(|dt| dt.timestamp())
            .unwrap_or_else(|| Utc::now().timestamp() + 12 * 3600);
        self.mute_until_epoch = Some(eod);
        self.emit("mute", "已静音主动建议至今日结束");
        self.persist_defer_store();
    }

    pub fn mute_permanently(&mut self) {
        self.mute_forever = true;
        self.mute_until_epoch = None;
        self.emit("mute", "已永久静音主动建议");
        self.persist_defer_store();
    }

    pub fn unmute(&mut self) {
        self.mute_forever = false;
        self.mute_until_epoch = None;
        self.emit("mute", "已恢复主动建议");
        self.persist_defer_store();
    }

    pub fn is_muted(&self) -> bool {
        if self.mute_forever {
            return true;
        }
        self.mute_until_epoch
            .is_some_and(|u| Utc::now().timestamp() < u)
    }

    // ── Background Job Registry (for JobTray flyout) ───────────────────────

    pub fn register_job(&mut self, id: impl Into<String>, label: impl Into<String>) {
        self.register_job_full(id, label, None, true);
    }

    pub fn register_job_full(
        &mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        node_id: Option<String>,
        cancellable: bool,
    ) {
        let id = id.into();
        self.jobs.retain(|j| j.id != id);
        if let Some(ref n) = node_id {
            self.busy_node = Some(n.clone());
        }
        self.jobs.push(BackgroundJobInfo {
            id,
            label: label.into(),
            status: "运行中".to_string(),
            progress: Some(0.0),
            node_id,
            done: false,
            failed: false,
            cancellable,
            cancel_requested: false,
        });
    }

    pub fn update_job_progress(&mut self, id: &str, progress: f32, status: impl Into<String>) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.progress = Some(progress.clamp(0.0, 1.0));
            j.status = status.into();
        }
    }

    pub fn finish_job(&mut self, id: &str, status: impl Into<String>) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.status = status.into();
            j.progress = Some(1.0);
            j.done = true;
            j.failed = false;
        }
        if !self.jobs.iter().any(|j| !j.done) {
            self.busy_node = None;
        }
    }

    pub fn fail_job(&mut self, id: &str, err: impl Into<String>) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.status = err.into();
            j.done = true;
            j.failed = true;
        }
        if !self.jobs.iter().any(|j| !j.done) {
            self.busy_node = None;
        }
    }

    pub fn request_cancel_job(&mut self, id: &str) -> bool {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id && !j.done && j.cancellable) {
            j.cancel_requested = true;
            j.status = "正在取消...".to_string();
            return true;
        }
        false
    }

    pub fn is_cancel_requested(&self, id: &str) -> bool {
        self.jobs
            .iter()
            .find(|j| j.id == id)
            .is_some_and(|j| j.cancel_requested)
    }

    pub fn active_jobs_count(&self) -> usize {
        self.jobs.iter().filter(|j| !j.done).count()
    }

    pub fn clear_finished_jobs(&mut self) {
        self.jobs.retain(|j| !j.done);
    }

    // ── 3-State Circuit Breaker (`Closed` / `Open` / `HalfOpen`) + Burst Throttle ──

    const OPEN_COOLDOWN_SECS: u64 = 300;
    const BURST_WINDOW_SECS: u64 = 10;
    const BURST_MAX_CALLS: usize = 6;

    /// Check whether `skill_id` may execute right now (respects Open/HalfOpen & burst throttle).
    pub fn allow_skill_call(&mut self, skill_id: &str) -> Result<(), String> {
        let now = Instant::now();
        let rec = self.circuits.entry(skill_id.to_string()).or_default();

        // Transition Open -> HalfOpen after cooldown
        if rec.state == CircuitState::Open {
            if let Some(opened) = rec.opened_at {
                if opened.elapsed() >= Duration::from_secs(Self::OPEN_COOLDOWN_SECS) {
                    rec.state = CircuitState::HalfOpen;
                } else {
                    let rem = Self::OPEN_COOLDOWN_SECS.saturating_sub(opened.elapsed().as_secs());
                    return Err(format!(
                        "技能 `{skill_id}` 已熔断（连续失败 ≥3 次），剩余冷却 {rem}s，可在设置中手动重置"
                    ));
                }
            }
        }

        // Burst rate limit
        while rec
            .burst_timestamps
            .front()
            .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(Self::BURST_WINDOW_SECS))
        {
            rec.burst_timestamps.pop_front();
        }
        if rec.burst_timestamps.len() >= Self::BURST_MAX_CALLS {
            return Err(format!(
                "技能 `{skill_id}` 触发突发限流（{}s 内超过 {} 次），请稍后再试",
                Self::BURST_WINDOW_SECS,
                Self::BURST_MAX_CALLS
            ));
        }
        rec.burst_timestamps.push_back(now);
        Ok(())
    }

    /// Circuit breaker: trips to `Open` after 3 consecutive failures within 5 minutes,
    /// or immediately back to `Open` if a `HalfOpen` probe fails.
    pub fn record_skill_failure(&mut self, skill_id: &str) {
        let now = Instant::now();
        let rec = self.circuits.entry(skill_id.to_string()).or_default();
        if rec.state == CircuitState::HalfOpen {
            rec.state = CircuitState::Open;
            rec.opened_at = Some(now);
            rec.failures += 1;
            rec.last_failure = now;
            self.metrics.circuit_trips += 1;
            return;
        }
        if rec.last_failure.elapsed() > Duration::from_secs(Self::OPEN_COOLDOWN_SECS) {
            rec.failures = 1;
        } else {
            rec.failures += 1;
        }
        rec.last_failure = now;
        if rec.failures >= 3 {
            rec.state = CircuitState::Open;
            rec.opened_at = Some(now);
            self.metrics.circuit_trips += 1;
        }
    }

    pub fn record_skill_success(&mut self, skill_id: &str) {
        self.circuits.remove(skill_id);
    }

    pub fn circuit_state(&self, skill_id: &str) -> CircuitState {
        let Some(rec) = self.circuits.get(skill_id) else {
            return CircuitState::Closed;
        };
        if rec.state == CircuitState::Open {
            if let Some(opened) = rec.opened_at {
                if opened.elapsed() >= Duration::from_secs(Self::OPEN_COOLDOWN_SECS) {
                    return CircuitState::HalfOpen;
                }
            }
        }
        rec.state
    }

    /// Force a circuit into `HalfOpen` (useful for tests or manual probe).
    pub fn force_half_open(&mut self, skill_id: &str) {
        if let Some(rec) = self.circuits.get_mut(skill_id) {
            rec.state = CircuitState::HalfOpen;
            rec.opened_at = None;
        }
    }

    pub fn is_circuit_open(&self, skill_id: &str) -> bool {
        self.circuit_state(skill_id) == CircuitState::Open
    }

    pub fn reset_circuit(&mut self, skill_id: &str) {
        self.circuits.remove(skill_id);
        self.emit("circuit", format!("已重置技能熔断器: {skill_id}"));
    }

    pub fn reset_all_circuits(&mut self) {
        let n = self.circuits.len();
        self.circuits.clear();
        self.emit("circuit", format!("已重置全部熔断器 ({n})"));
    }

    pub fn open_circuits(&self) -> Vec<(String, CircuitState, u32)> {
        self.circuits
            .iter()
            .filter_map(|(k, rec)| {
                let st = self.circuit_state(k);
                if st != CircuitState::Closed {
                    Some((k.clone(), st, rec.failures))
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn defer_store_path(&self) -> Option<&Path> {
        self.defer_store_path.as_deref()
    }
}
