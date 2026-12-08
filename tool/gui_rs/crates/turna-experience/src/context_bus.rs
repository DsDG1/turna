//! Context Bus, Focus Ring, Defer Store, and Circuit Breaker for Experience OS.
//!
//! Mirrors `tool/gui/src/backend/experience/{context_bus,focus_ring,defer_store,circuit_breaker}.py`.

use std::collections::{HashMap, HashSet, VecDeque};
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

#[derive(Default)]
pub struct ContextBus {
    pub focus: FocusSnapshot,
    history: VecDeque<ContextEvent>,
    deferred: HashSet<String>,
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

    pub fn recent_events(&self, limit: usize) -> Vec<&ContextEvent> {
        self.history.iter().take(limit).collect()
    }

    pub fn defer_suggestion(&mut self, suggestion_id: &str) {
        self.deferred.insert(suggestion_id.to_string());
    }

    pub fn is_deferred(&self, suggestion_id: &str) -> bool {
        self.deferred.contains(suggestion_id)
    }

    pub fn clear_deferred(&mut self) {
        self.deferred.clear();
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
