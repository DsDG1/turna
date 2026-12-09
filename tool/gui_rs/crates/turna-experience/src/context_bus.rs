//! Context Bus, Focus Ring, Cooldown Defer Store, Mute State, Metrics, Pinning,
//! Background Job Registry, and Circuit Breaker for Experience OS.
//!
//! Mirrors `tool/gui/src/backend/experience/{context_bus,focus_ring,defer_store,circuit_breaker,metrics,job_registry,proactive}.py`.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FocusSnapshot {
    pub active_view: String,
    pub section_id: Option<String>,
    pub unit_id: Option<String>,
    pub lesson_id: Option<String>,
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
    pub done: bool,
}

#[derive(Default)]
pub struct ContextBus {
    pub focus: FocusSnapshot,
    pub pinned_node: Option<String>,
    pub metrics: ExperienceMetrics,
    pub jobs: Vec<BackgroundJobInfo>,
    history: VecDeque<ContextEvent>,
    /// Deferred suggestions mapped to optional cooldown expiry (`None` = session/permanent until cleared).
    deferred: HashMap<String, Option<Instant>>,
    mute_until: Option<Instant>,
    mute_forever: bool,
    failures: HashMap<String, (u32, Instant)>,
}

impl ContextBus {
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
        let next = FocusSnapshot {
            active_view: active_view.into(),
            section_id,
            unit_id,
            lesson_id,
        };
        if next != self.focus {
            self.focus = next;
        }
    }

    pub fn recent_events(&self, limit: usize) -> Vec<&ContextEvent> {
        self.history.iter().take(limit).collect()
    }

    pub fn defer_suggestion(&mut self, suggestion_id: &str) {
        self.deferred
            .insert(suggestion_id.to_string(), Some(Instant::now() + Duration::from_secs(30 * 60)));
        self.metrics.suggestions_deferred += 1;
    }

    pub fn defer_suggestion_for(&mut self, suggestion_id: &str, minutes: u64) {
        self.deferred.insert(
            suggestion_id.to_string(),
            Some(Instant::now() + Duration::from_secs(minutes * 60)),
        );
        self.metrics.suggestions_deferred += 1;
    }

    pub fn is_deferred(&self, suggestion_id: &str) -> bool {
        match self.deferred.get(suggestion_id) {
            None => false,
            Some(None) => true,
            Some(Some(until)) => Instant::now() < *until,
        }
    }

    pub fn clear_deferred(&mut self) {
        self.deferred.clear();
    }

    pub fn mute_for_hours(&mut self, hours: u64) {
        self.mute_forever = false;
        self.mute_until = Some(Instant::now() + Duration::from_secs(hours * 3600));
        self.emit("mute", format!("已静音主动建议 {hours} 小时"));
    }

    pub fn mute_permanently(&mut self) {
        self.mute_forever = true;
        self.emit("mute", "已永久静音主动建议");
    }

    pub fn unmute(&mut self) {
        self.mute_forever = false;
        self.mute_until = None;
        self.emit("mute", "已恢复主动建议");
    }

    pub fn is_muted(&self) -> bool {
        if self.mute_forever {
            return true;
        }
        self.mute_until.is_some_and(|u| Instant::now() < u)
    }

    pub fn register_job(&mut self, id: impl Into<String>, label: impl Into<String>) {
        let id = id.into();
        self.jobs.retain(|j| j.id != id);
        self.jobs.push(BackgroundJobInfo {
            id,
            label: label.into(),
            status: "运行中".to_string(),
            done: false,
        });
    }

    pub fn finish_job(&mut self, id: &str, status: impl Into<String>) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.status = status.into();
            j.done = true;
        }
    }

    /// Circuit breaker: trips after 3 consecutive failures within 5 minutes.
    pub fn record_skill_failure(&mut self, skill_id: &str) {
        let entry = self
            .failures
            .entry(skill_id.to_string())
            .or_insert((0, Instant::now()));
        if entry.1.elapsed() > Duration::from_secs(300) {
            *entry = (1, Instant::now());
        } else {
            entry.0 += 1;
            entry.1 = Instant::now();
        }
        if entry.0 >= 3 {
            self.metrics.circuit_trips += 1;
        }
    }

    pub fn record_skill_success(&mut self, skill_id: &str) {
        self.failures.remove(skill_id);
    }

    pub fn is_circuit_open(&self, skill_id: &str) -> bool {
        self.failures
            .get(skill_id)
            .is_some_and(|&(count, ts)| count >= 3 && ts.elapsed() < Duration::from_secs(300))
    }
}
