//! Context Bus, Focus Ring (`Busy > AiScope > Pin > Selection`), Persisted Escalating
//! DeferStore (`15m -> 30m -> 60m -> archived`), Mute State, 7-Group ExperienceMetrics,
//! Timeline Entries, Background Job Registry (with target_node & ETA), PrecogCache,
//! and 3-state Circuit Breaker (`Closed` / `Open` / `HalfOpen` with single-probe lock + burst throttle).
//!
//! Mirrors `tool/gui/src/backend/experience/{context_bus,focus_ring,defer_store,circuit_breaker,metrics,job_registry,timeline,precognition,proactive}.py`.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use turna_course_core::{compute_section_quality_mean, write_json_atomic, CourseBundle};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FocusSnapshot {
    pub active_view: String,
    pub surface: String,
    pub section_id: Option<String>,
    pub unit_id: Option<String>,
    pub lesson_id: Option<String>,
    pub selected_ids: Vec<String>,
}

/// Timeline event entry in `ContextBus` (also aliased as `TimelineEntry`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextEvent {
    pub kind: String,
    pub detail: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub action_id: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub undo_hint: String,
    #[serde(default)]
    pub replayable: bool,
}

/// Alias matching Python `timeline.py` terminology.
pub type TimelineEntry = ContextEvent;

/// In-process Experience OS telemetry counters covering Python's 7 counter groups
/// while keeping the original 4 fields intact for backward compatibility.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExperienceMetrics {
    // Original 4 fields (kept intact for compatibility)
    pub suggestions_accepted: u64,
    pub suggestions_deferred: u64,
    pub commands_executed: u64,
    pub circuit_trips: u64,

    // Group 1: Intent routing (M-09 interception rate)
    pub intent_resolved: u64,
    pub intent_fell_through: u64,

    // Group 2: Per-action suggestion lifecycle (`shown` / `accepted` / `applied` / `rejected`)
    pub suggestion_by_action: BTreeMap<String, BTreeMap<String, u64>>,

    // Group 3: Ambient banner lifecycle
    pub ambient_shown: u64,
    pub ambient_accepted: u64,
    pub ambient_muted: u64,
    pub ambient_dismissed: u64,
    pub ambient_deferred: u64,
    pub ambient_resurfaced: u64,

    // Group 4: ConflictGuard blocks
    pub guard_blocks: u64,

    // Group 5: Background job lifecycle
    pub job_started: u64,
    pub job_completed: u64,
    pub job_failed: u64,
    pub job_cancelled: u64,

    // Group 6: Soft Autopilot runs
    pub soft_runs: u64,

    // Group 7: Immersive auto-applies
    pub auto_applies: u64,
}

impl ExperienceMetrics {
    pub fn inc_intent_resolved(&mut self) {
        self.intent_resolved += 1;
    }

    pub fn inc_intent_fell_through(&mut self) {
        self.intent_fell_through += 1;
    }

    /// Record a per-action suggestion stage (`shown` | `accepted` | `applied` | `rejected`).
    pub fn inc_suggestion(&mut self, action_id: &str, stage: &str) {
        let st = stage.trim();
        if !matches!(st, "shown" | "accepted" | "applied" | "rejected") {
            return;
        }
        let key = {
            let k = action_id.trim();
            if k.is_empty() {
                "unknown".to_string()
            } else {
                k.to_string()
            }
        };
        *self
            .suggestion_by_action
            .entry(key)
            .or_default()
            .entry(st.to_string())
            .or_insert(0) += 1;
        if st == "accepted" {
            self.suggestions_accepted += 1;
        }
    }

    /// Record an ambient lifecycle event (`shown` | `accepted` | `muted` | `dismissed` | `deferred` | `resurfaced`).
    pub fn inc_ambient(&mut self, stage: &str) {
        match stage.trim() {
            "shown" => self.ambient_shown += 1,
            "accepted" => self.ambient_accepted += 1,
            "muted" => self.ambient_muted += 1,
            "dismissed" => self.ambient_dismissed += 1,
            "deferred" => self.ambient_deferred += 1,
            "resurfaced" => self.ambient_resurfaced += 1,
            _ => {}
        }
    }

    pub fn inc_guard_block(&mut self) {
        self.guard_blocks += 1;
    }

    pub fn inc_soft_run(&mut self) {
        self.soft_runs += 1;
    }

    pub fn inc_auto_apply(&mut self) {
        self.auto_applies += 1;
    }

    /// Local intent interception rate `resolved / (resolved + fell_through)`.
    /// Returns `None` when denominator is 0.
    pub fn interception_rate(&self) -> Option<f64> {
        let denom = self.intent_resolved + self.intent_fell_through;
        if denom == 0 {
            None
        } else {
            Some(self.intent_resolved as f64 / denom as f64)
        }
    }

    /// Suggestion apply rate `applied / accepted` across all actions.
    pub fn apply_rate(&self) -> Option<f64> {
        let mut accepted = 0u64;
        let mut applied = 0u64;
        for stages in self.suggestion_by_action.values() {
            accepted += stages.get("accepted").copied().unwrap_or(0);
            applied += stages.get("applied").copied().unwrap_or(0);
        }
        if accepted == 0 {
            None
        } else {
            Some((applied as f64 / accepted as f64).min(1.0))
        }
    }

    /// Closed-key JSON telemetry snapshot matching Python `metrics.py:snapshot()` (no free-text/secrets).
    pub fn to_telemetry_json(&self) -> Value {
        let ir = self
            .interception_rate()
            .map(|v| (v * 10000.0).round() / 10000.0);
        let ar = self.apply_rate().map(|v| (v * 10000.0).round() / 10000.0);
        json!({
            "intent": {
                "resolved": self.intent_resolved,
                "fell_through": self.intent_fell_through,
            },
            "suggestion_by_action": self.suggestion_by_action,
            "ambient": {
                "shown": self.ambient_shown,
                "accepted": self.ambient_accepted,
                "muted": self.ambient_muted,
                "dismissed": self.ambient_dismissed,
                "deferred": self.ambient_deferred,
                "resurfaced": self.ambient_resurfaced,
            },
            "guard": {
                "blocks": self.guard_blocks,
            },
            "job": {
                "started": self.job_started,
                "completed": self.job_completed,
                "failed": self.job_failed,
                "cancelled": self.job_cancelled,
            },
            "soft": {
                "runs": self.soft_runs,
            },
            "auto": {
                "applies": self.auto_applies,
            },
            "legacy": {
                "suggestions_accepted": self.suggestions_accepted,
                "suggestions_deferred": self.suggestions_deferred,
                "commands_executed": self.commands_executed,
                "circuit_trips": self.circuit_trips,
            },
            "interception_rate": ir,
            "apply_rate": ar,
        })
    }
}

#[derive(Debug, Clone)]
pub struct BackgroundJobInfo {
    pub id: String,
    pub label: String,
    pub status: String,
    pub progress: Option<f32>,
    pub node_id: Option<String>,
    /// Target node locator (`section_id` / `unit_id` / `lesson_id`) for JobTray jump-to-node.
    pub target_node: Option<String>,
    /// Moving-average completion duration in milliseconds for jobs sharing this `label`.
    pub avg_duration_ms: Option<u64>,
    pub done: bool,
    pub failed: bool,
    pub cancellable: bool,
    pub cancel_requested: bool,
}

impl BackgroundJobInfo {
    /// Human-readable remaining ETA hint based on `avg_duration_ms` and current `progress`.
    pub fn eta_hint(&self) -> Option<String> {
        if self.done {
            return None;
        }
        let avg_ms = self.avg_duration_ms?;
        if avg_ms == 0 {
            return None;
        }
        let frac = self.progress.unwrap_or(0.0).clamp(0.0, 0.99) as f64;
        let rem_ms = ((avg_ms as f64) * (1.0 - frac)).round() as u64;
        if rem_ms < 1000 {
            Some("约 <1 秒".to_string())
        } else if rem_ms < 60_000 {
            let secs = (rem_ms + 500) / 1000;
            Some(format!("约 {secs} 秒"))
        } else {
            let total_secs = (rem_ms + 500) / 1000;
            let mins = total_secs / 60;
            let secs = total_secs % 60;
            if secs == 0 {
                Some(format!("约 {mins} 分钟"))
            } else {
                Some(format!("约 {mins} 分 {secs} 秒"))
            }
        }
    }
}

/// Outcome of a `PrecogCache::refresh_from_bundle` pass (mirrors `precognition.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrecogRefreshOutcome {
    Hit,
    Miss,
    SkippedBudget,
}

/// Fingerprint-keyed local precognition cache for Soft Autopilot / empty-lesson / weak-section
/// readiness without running any network LLM calls (mirrors `tool/gui/src/backend/experience/precognition.py`).
#[derive(Debug, Clone)]
pub struct PrecogCache {
    pub soft_fix_count: Option<usize>,
    pub empty_lesson_ids: Vec<String>,
    pub weak_section_ids: Vec<String>,
    pub fingerprint: String,
    pub hits: u64,
    pub misses: u64,
    pub skipped_budget: u64,
    stale: bool,
}

impl Default for PrecogCache {
    fn default() -> Self {
        Self {
            soft_fix_count: None,
            empty_lesson_ids: Vec::new(),
            weak_section_ids: Vec::new(),
            fingerprint: String::new(),
            hits: 0,
            misses: 0,
            skipped_budget: 0,
            stale: true,
        }
    }
}

impl PrecogCache {
    pub fn mark_stale(&mut self) {
        self.stale = true;
        self.soft_fix_count = None;
        self.empty_lesson_ids.clear();
        self.weak_section_ids.clear();
        self.fingerprint.clear();
    }

    pub fn is_stale(&self) -> bool {
        self.stale
    }

    pub fn compute_fingerprint(
        empty_lessons: &[String],
        weak_sections: &[String],
        soft_count: Option<usize>,
    ) -> String {
        let mut e: Vec<&str> = empty_lessons.iter().take(40).map(String::as_str).collect();
        e.sort_unstable();
        let mut w: Vec<&str> = weak_sections.iter().take(40).map(String::as_str).collect();
        w.sort_unstable();
        let s = soft_count
            .map(|n| n.to_string())
            .unwrap_or_else(|| "none".to_string());
        format!("e={}|w={}|s={s}", e.join(","), w.join(","))
    }

    /// Recompute local readiness summary against `bundle`, returning `Hit`, `Miss`, or `SkippedBudget`.
    pub fn refresh_from_bundle(
        &mut self,
        bundle: &CourseBundle,
        budget_ok: bool,
    ) -> PrecogRefreshOutcome {
        if !budget_ok {
            self.skipped_budget += 1;
            return PrecogRefreshOutcome::SkippedBudget;
        }
        let soft_count = Some(crate::autopilot::preview_soft_autopilot(bundle).total_changes());
        let mut empty_ids = Vec::new();
        let mut weak_ids = Vec::new();
        for sec in &bundle.sections {
            let mean = compute_section_quality_mean(sec, &bundle.vocab);
            if mean > 0.0 && mean < 0.70 {
                weak_ids.push(sec.id.clone());
            }
            for u in &sec.units {
                for l in &u.lessons {
                    if l.is_empty() {
                        empty_ids.push(l.id.clone());
                    }
                }
            }
        }
        empty_ids.sort();
        empty_ids.truncate(40);
        weak_ids.sort();
        weak_ids.truncate(40);

        let fp = Self::compute_fingerprint(&empty_ids, &weak_ids, soft_count);
        if !self.stale && self.fingerprint == fp {
            self.hits += 1;
            return PrecogRefreshOutcome::Hit;
        }
        self.soft_fix_count = soft_count;
        self.empty_lesson_ids = empty_ids;
        self.weak_section_ids = weak_ids;
        self.fingerprint = fp;
        self.stale = false;
        self.misses += 1;
        PrecogRefreshOutcome::Miss
    }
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
    /// Single-probe lock in `HalfOpen`: blocks concurrent probes until the in-flight probe completes.
    half_open_in_flight: bool,
    burst_timestamps: VecDeque<Instant>,
}

impl Default for CircuitRecord {
    fn default() -> Self {
        Self {
            state: CircuitState::Closed,
            failures: 0,
            last_failure: Instant::now(),
            opened_at: None,
            half_open_in_flight: false,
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
    pub precog: PrecogCache,
    history: VecDeque<ContextEvent>,
    deferred: HashMap<String, DeferEntry>,
    defer_store_path: Option<PathBuf>,
    mute_until_epoch: Option<i64>,
    mute_forever: bool,
    circuits: HashMap<String, CircuitRecord>,
    job_started_at: HashMap<String, Instant>,
    job_durations_ms: HashMap<String, VecDeque<u64>>,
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
            precog: PrecogCache::default(),
            history: VecDeque::with_capacity(100),
            deferred: HashMap::new(),
            defer_store_path: None,
            mute_until_epoch: None,
            mute_forever: false,
            circuits: HashMap::new(),
            job_started_at: HashMap::new(),
            job_durations_ms: HashMap::new(),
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

    /// Record a lightweight event on the timeline (backward-compatible).
    pub fn emit(&mut self, kind: impl Into<String>, detail: impl Into<String>) {
        self.push_timeline_entry(kind, detail, "", "", "", false);
    }

    /// Alias for `emit(kind, detail)` preserving timeline ergonomics.
    pub fn push_event(&mut self, kind: impl Into<String>, detail: impl Into<String>) {
        self.emit(kind, detail);
    }

    /// Record a rich structured `TimelineEntry` (with timestamp, action_id, scope, undo_hint, replayable).
    pub fn push_timeline_entry(
        &mut self,
        kind: impl Into<String>,
        detail: impl Into<String>,
        action_id: impl Into<String>,
        scope: impl Into<String>,
        undo_hint: impl Into<String>,
        replayable: bool,
    ) {
        self.history.push_front(ContextEvent {
            kind: kind.into(),
            detail: detail.into(),
            timestamp: Utc::now().to_rfc3339(),
            action_id: action_id.into(),
            scope: scope.into(),
            undo_hint: undo_hint.into(),
            replayable,
        });
        while self.history.len() > 100 {
            self.history.pop_back();
        }
    }

    /// Return all replayable timeline entries (newest first) suitable for Command Palette re-run.
    pub fn replayable_entries(&self) -> Vec<&ContextEvent> {
        self.history
            .iter()
            .filter(|e| e.replayable && !e.action_id.trim().is_empty())
            .collect()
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
        self.update_focus_full(
            view.clone(),
            view,
            section_id,
            unit_id,
            lesson_id,
            selected_ids,
        );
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
        self.metrics.ambient_deferred += 1;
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
        self.metrics.ambient_deferred += 1;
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
        self.metrics.ambient_dismissed += 1;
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
        self.metrics.ambient_muted += 1;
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
        self.metrics.ambient_muted += 1;
        self.emit("mute", "已静音主动建议至今日结束");
        self.persist_defer_store();
    }

    pub fn mute_permanently(&mut self) {
        self.mute_forever = true;
        self.mute_until_epoch = None;
        self.metrics.ambient_muted += 1;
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

    // ── Background Job Registry (for JobTray flyout with target_node & ETA) ──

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
        let label = label.into();
        let avg_duration_ms = self.avg_job_duration_ms(&label);
        self.jobs.retain(|j| j.id != id);
        if let Some(ref n) = node_id {
            self.busy_node = Some(n.clone());
        }
        self.job_started_at.insert(id.clone(), Instant::now());
        self.metrics.job_started += 1;
        self.jobs.push(BackgroundJobInfo {
            id,
            label,
            status: "运行中".to_string(),
            progress: Some(0.0),
            target_node: node_id.clone(),
            node_id,
            avg_duration_ms,
            done: false,
            failed: false,
            cancellable,
            cancel_requested: false,
        });
    }

    /// Record an observed job completion duration (ms) for moving-average ETA calculation.
    pub fn record_job_duration_ms(&mut self, label: &str, duration_ms: u64) {
        let hist = self
            .job_durations_ms
            .entry(label.to_string())
            .or_default();
        hist.push_back(duration_ms.max(1));
        while hist.len() > 20 {
            hist.pop_front();
        }
    }

    pub fn avg_job_duration_ms(&self, label: &str) -> Option<u64> {
        let hist = self.job_durations_ms.get(label)?;
        if hist.is_empty() {
            return None;
        }
        let sum: u128 = hist.iter().map(|&d| d as u128).sum();
        Some((sum / hist.len() as u128) as u64)
    }

    pub fn update_job_progress(&mut self, id: &str, progress: f32, status: impl Into<String>) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.progress = Some(progress.clamp(0.0, 1.0));
            j.status = status.into();
        }
    }

    pub fn finish_job(&mut self, id: &str, status: impl Into<String>) {
        let mut finished_label: Option<String> = None;
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.status = status.into();
            j.progress = Some(1.0);
            j.done = true;
            j.failed = false;
            finished_label = Some(j.label.clone());
        }
        if let (Some(label), Some(started)) = (finished_label, self.job_started_at.remove(id)) {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            self.record_job_duration_ms(&label, elapsed_ms);
        }
        self.metrics.job_completed += 1;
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
        self.job_started_at.remove(id);
        self.metrics.job_failed += 1;
        if !self.jobs.iter().any(|j| !j.done) {
            self.busy_node = None;
        }
    }

    pub fn request_cancel_job(&mut self, id: &str) -> bool {
        if let Some(j) = self
            .jobs
            .iter_mut()
            .find(|j| j.id == id && !j.done && j.cancellable)
        {
            j.cancel_requested = true;
            j.status = "正在取消...".to_string();
            self.metrics.job_cancelled += 1;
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

    // ── 3-State Circuit Breaker (`Closed` / `Open` / `HalfOpen` + Single-Probe Lock) + Burst Throttle ──

    const OPEN_COOLDOWN_SECS: u64 = 300;
    const BURST_WINDOW_SECS: u64 = 10;
    const BURST_MAX_CALLS: usize = 6;

    /// Check whether `skill_id` may execute right now (respects Open, HalfOpen single-probe lock, & burst throttle).
    pub fn allow_skill_call(&mut self, skill_id: &str) -> Result<(), String> {
        let now = Instant::now();
        let rec = self.circuits.entry(skill_id.to_string()).or_default();

        // Transition Open -> HalfOpen after cooldown
        if rec.state == CircuitState::Open {
            if let Some(opened) = rec.opened_at {
                if opened.elapsed() >= Duration::from_secs(Self::OPEN_COOLDOWN_SECS) {
                    rec.state = CircuitState::HalfOpen;
                    rec.half_open_in_flight = false;
                } else {
                    let rem = Self::OPEN_COOLDOWN_SECS.saturating_sub(opened.elapsed().as_secs());
                    return Err(format!(
                        "技能 `{skill_id}` 已熔断（连续失败 ≥3 次），剩余冷却 {rem}s，可在设置中手动重置"
                    ));
                }
            }
        }

        // HalfOpen single-probe lock: allow at most ONE concurrent probe while recovering
        if rec.state == CircuitState::HalfOpen && rec.half_open_in_flight {
            return Err(format!(
                "技能 `{skill_id}` 正处于半开试探期（已有试探请求在途），请等待本次试探完成"
            ));
        }

        // Burst rate limit (checked before consuming HalfOpen probe slot)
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
        if rec.state == CircuitState::HalfOpen {
            rec.half_open_in_flight = true;
        }
        Ok(())
    }

    /// Circuit breaker: trips to `Open` after 3 consecutive failures within 5 minutes,
    /// or immediately back to `Open` if a `HalfOpen` probe fails.
    pub fn record_skill_failure(&mut self, skill_id: &str) {
        let now = Instant::now();
        let rec = self.circuits.entry(skill_id.to_string()).or_default();
        rec.half_open_in_flight = false;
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

    /// Whether a `HalfOpen` probe is currently in flight for `skill_id`.
    pub fn is_half_open_in_flight(&self, skill_id: &str) -> bool {
        self.circuits
            .get(skill_id)
            .is_some_and(|r| r.state == CircuitState::HalfOpen && r.half_open_in_flight)
    }

    /// Force a circuit into `HalfOpen` (useful for tests or manual probe).
    pub fn force_half_open(&mut self, skill_id: &str) {
        if let Some(rec) = self.circuits.get_mut(skill_id) {
            rec.state = CircuitState::HalfOpen;
            rec.opened_at = None;
            rec.half_open_in_flight = false;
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
