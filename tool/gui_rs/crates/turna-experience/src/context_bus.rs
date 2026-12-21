//! Context Bus, Focus Ring (`Busy > AiScope > Pin > Selection`), Persisted Escalating
//! DeferStore (`15m -> 30m -> 60m -> archived`), Mute State, 7-Group ExperienceMetrics,
//! Timeline Entries, Background Job Registry (with target_node & ETA), PrecogCache,
//! and 3-state Circuit Breaker (`Closed` / `Open` / `HalfOpen` with single-probe lock + burst throttle).
//!
//! Mirrors `retired-python-gui/src/backend/experience/{context_bus,focus_ring,defer_store,circuit_breaker,metrics,job_registry,timeline,precognition,proactive}.py`.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use turna_course_core::{
    audit_course, audit_course_with_quality_means, build_vocab_role_map,
    compute_section_quality_mean_with_roles, CourseBundle, CourseStore, HealthFinding,
};

use crate::autopilot::{
    inspect_lesson_for_analysis, inspect_text_field, is_stub_tag_str, AutopilotSummary,
};
use crate::memory::write_json_atomic_nosync;
use crate::skills::vocab_has_pos_issue;
use crate::suggestions::{Suggestion, SuggestionContext};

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

/// Unified single-pass analysis snapshot of a `CourseBundle`, cached in `PrecogCache`
/// keyed by `CourseStore::revision()` to eliminate redundant whole-bundle scans across
/// `PrecogCache`, proactive suggestions, and UI telemetry.
#[derive(Debug, Clone, Default)]
pub struct BundleAnalysisCache {
    pub soft_preview: AutopilotSummary,
    pub empty_lesson_ids: Vec<String>,
    pub total_lesson_count: usize,
    pub total_item_count: usize,
    /// Low-quality (`0.0 < mean < 0.70`) section IDs in original bundle order.
    pub low_quality_section_ids: Vec<String>,
    /// Per-section quality mean `(section_id, mean)` in original bundle order.
    pub section_quality_means: Vec<(String, f64)>,
    /// Count of lessons with `>= 4` items and `<= 1` distinct `runtimeType`.
    pub imbalanced_lesson_count: usize,
    /// First imbalanced lesson `(section_id, unit_id, lesson_id, lesson_name)`.
    pub first_imbalanced_lesson: Option<(String, String, String, String)>,
    /// Count of stubbed entries across vocab/expressions/grammar (`has_stub_tag || has_placeholder`).
    pub resource_stub_count: usize,
    /// Count of entries with empty or `[待补]` placeholder fields across all 3 resource tables.
    pub placeholder_count: usize,
    /// Count of entries tagged `needs-review` / `needs_review` / `auto-fix` across all 3 tables.
    pub needs_review_count: usize,
    /// Count of vocab entries with missing, invalid, or tag-conflicting POS.
    pub pos_issue_count: usize,
    /// Cached `audit_course(&bundle, 60)` findings (computed at most once per revision).
    pub audit_findings: Option<Vec<HealthFinding>>,
}

impl BundleAnalysisCache {
    /// Compute all bundle readiness, quality, hygiene, POS, and imbalance signals in a SINGLE
    /// unified pass over resources and sections/units/lessons (plus optional single `audit_course`).
    pub fn compute(bundle: &CourseBundle, include_audit: bool) -> Self {
        let mut soft_preview = AutopilotSummary::default();
        let mut resource_stub_count = 0usize;
        let mut placeholder_count = 0usize;
        let mut needs_review_count = 0usize;
        let mut pos_issue_count = 0usize;

        for v in &bundle.vocab {
            inspect_text_field(&v.term, &mut soft_preview);
            inspect_text_field(&v.translation, &mut soft_preview);
            if let Some(ref pron) = v.pronunciation {
                inspect_text_field(pron, &mut soft_preview);
            }
            let mut has_stub_tag = false;
            for t in &v.tags {
                if t.trim().is_empty() {
                    soft_preview.dropped_empty_tags += 1;
                } else if !has_stub_tag && is_stub_tag_str(t) {
                    has_stub_tag = true;
                }
            }
            let has_placeholder = v.translation.trim().is_empty()
                || v.translation.contains("[待补]")
                || v.term.contains("[待补]");
            if has_stub_tag {
                needs_review_count += 1;
            }
            if has_placeholder {
                placeholder_count += 1;
            }
            if has_stub_tag || has_placeholder {
                resource_stub_count += 1;
            }
            if vocab_has_pos_issue(v) {
                pos_issue_count += 1;
            }
        }

        for e in &bundle.expressions {
            inspect_text_field(&e.term, &mut soft_preview);
            inspect_text_field(&e.translation, &mut soft_preview);
            if let Some(ref pron) = e.pronunciation {
                inspect_text_field(pron, &mut soft_preview);
            }
            let mut has_stub_tag = false;
            for t in &e.tags {
                if t.trim().is_empty() {
                    soft_preview.dropped_empty_tags += 1;
                } else if !has_stub_tag && is_stub_tag_str(t) {
                    has_stub_tag = true;
                }
            }
            let has_placeholder = e.translation.trim().is_empty()
                || e.translation.contains("[待补]")
                || e.term.contains("[待补]");
            if has_stub_tag {
                needs_review_count += 1;
            }
            if has_placeholder {
                placeholder_count += 1;
            }
            if has_stub_tag || has_placeholder {
                resource_stub_count += 1;
            }
        }

        for g in &bundle.grammar_points {
            inspect_text_field(&g.title, &mut soft_preview);
            inspect_text_field(&g.explanation, &mut soft_preview);
            let has_stub_tag = g
                .extra
                .get("tags")
                .and_then(Value::as_array)
                .is_some_and(|arr| arr.iter().filter_map(Value::as_str).any(is_stub_tag_str));
            let has_placeholder = g.explanation.trim().is_empty()
                || g.explanation.contains("[待补]")
                || g.title.contains("[待补]");
            if has_stub_tag {
                needs_review_count += 1;
            }
            if has_placeholder {
                placeholder_count += 1;
            }
            if has_stub_tag || has_placeholder {
                resource_stub_count += 1;
            }
        }

        let mut empty_lesson_ids = Vec::new();
        let mut total_lesson_count = 0usize;
        let mut total_item_count = 0usize;
        let mut imbalanced_lesson_count = 0usize;
        let mut first_imbalanced_lesson: Option<(String, String, String, String)> = None;
        let mut seen_refs: HashSet<&str> = HashSet::new();

        for sec in &bundle.sections {
            inspect_text_field(&sec.name, &mut soft_preview);
            for u in &sec.units {
                inspect_text_field(&u.name, &mut soft_preview);
                for l in &u.lessons {
                    total_lesson_count += 1;
                    if l.is_empty() {
                        empty_lesson_ids.push(l.id.clone());
                    }
                    let (items_in_lesson, is_imbalanced) =
                        inspect_lesson_for_analysis(l, &mut soft_preview, &mut seen_refs);
                    total_item_count += items_in_lesson;
                    if is_imbalanced {
                        imbalanced_lesson_count += 1;
                        if first_imbalanced_lesson.is_none() {
                            first_imbalanced_lesson = Some((
                                sec.id.clone(),
                                u.id.clone(),
                                l.id.clone(),
                                l.name.clone(),
                            ));
                        }
                    }
                }
            }
        }

        let (audit_findings, section_quality_means, low_quality_section_ids) = if include_audit {
            let (findings, means_f32) = audit_course_with_quality_means(bundle, 60);
            let mut section_quality_means = Vec::with_capacity(means_f32.len());
            let mut low_quality_section_ids = Vec::new();
            for (sec_id, mean) in means_f32 {
                if mean > 0.0 && mean < 0.70 {
                    low_quality_section_ids.push(sec_id.clone());
                }
                section_quality_means.push((sec_id, mean as f64));
            }
            (Some(findings), section_quality_means, low_quality_section_ids)
        } else {
            let role_map = build_vocab_role_map(&bundle.vocab);
            let means_f32: Vec<f32> = if bundle.sections.len() >= 2 {
                let workers = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
                    .min(bundle.sections.len());
                if workers >= 2 {
                    let chunk_size = bundle.sections.len().div_ceil(workers);
                    std::thread::scope(|s| {
                        let mut chunks = bundle.sections.chunks(chunk_size);
                        let first_chunk = chunks.next().unwrap_or(&[]);
                        let role_map_ref = &role_map;
                        let handles: Vec<_> = chunks
                            .map(|chunk| {
                                s.spawn(move || {
                                    chunk
                                        .iter()
                                        .map(|sec| {
                                            compute_section_quality_mean_with_roles(
                                                sec,
                                                role_map_ref,
                                            )
                                        })
                                        .collect::<Vec<f32>>()
                                })
                            })
                            .collect();
                        let mut out = Vec::with_capacity(bundle.sections.len());
                        out.extend(
                            first_chunk.iter().map(|sec| {
                                compute_section_quality_mean_with_roles(sec, role_map_ref)
                            }),
                        );
                        for h in handles {
                            out.extend(h.join().expect("section quality worker panicked"));
                        }
                        out
                    })
                } else {
                    bundle
                        .sections
                        .iter()
                        .map(|sec| compute_section_quality_mean_with_roles(sec, &role_map))
                        .collect()
                }
            } else {
                bundle
                    .sections
                    .iter()
                    .map(|sec| compute_section_quality_mean_with_roles(sec, &role_map))
                    .collect()
            };

            let mut section_quality_means = Vec::with_capacity(bundle.sections.len());
            let mut low_quality_section_ids = Vec::new();
            for (sec, mean) in bundle.sections.iter().zip(means_f32) {
                section_quality_means.push((sec.id.clone(), mean as f64));
                if mean > 0.0 && mean < 0.70 {
                    low_quality_section_ids.push(sec.id.clone());
                }
            }
            (None, section_quality_means, low_quality_section_ids)
        };

        Self {
            soft_preview,
            empty_lesson_ids,
            total_lesson_count,
            total_item_count,
            low_quality_section_ids,
            section_quality_means,
            imbalanced_lesson_count,
            first_imbalanced_lesson,
            resource_stub_count,
            placeholder_count,
            needs_review_count,
            pos_issue_count,
            audit_findings,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SuggestionCacheKey {
    pub bundle_revision: u64,
    pub problems_revision: u64,
    pub error_count: usize,
    pub surface: String,
    pub section_id: Option<String>,
    pub unit_id: Option<String>,
    pub lesson_id: Option<String>,
    pub workshop_unfinished_drafts: usize,
    pub workshop_attachments: usize,
    pub workshop_image_attachments: usize,
    pub selected_resource_count: usize,
    pub ai_configured: bool,
    pub allow_ocr_skill: bool,
}

impl SuggestionCacheKey {
    pub(crate) fn matches(
        &self,
        bundle_revision: u64,
        problems_revision: u64,
        error_count: usize,
        focus: &FocusSnapshot,
        ctx: &SuggestionContext,
        allow_ocr_skill: bool,
    ) -> bool {
        self.bundle_revision == bundle_revision
            && self.problems_revision == problems_revision
            && self.error_count == error_count
            && self.surface == focus.surface
            && self.section_id == focus.section_id
            && self.unit_id == focus.unit_id
            && self.lesson_id == focus.lesson_id
            && self.workshop_unfinished_drafts == ctx.workshop_unfinished_drafts
            && self.workshop_attachments == ctx.workshop_attachments
            && self.workshop_image_attachments == ctx.workshop_image_attachments
            && self.selected_resource_count == ctx.selected_resource_count
            && self.ai_configured == ctx.ai_configured
            && self.allow_ocr_skill == allow_ocr_skill
    }

    pub(crate) fn from_inputs(
        bundle_revision: u64,
        problems_revision: u64,
        error_count: usize,
        focus: &FocusSnapshot,
        ctx: &SuggestionContext,
        allow_ocr_skill: bool,
    ) -> Self {
        Self {
            bundle_revision,
            problems_revision,
            error_count,
            surface: focus.surface.clone(),
            section_id: focus.section_id.clone(),
            unit_id: focus.unit_id.clone(),
            lesson_id: focus.lesson_id.clone(),
            workshop_unfinished_drafts: ctx.workshop_unfinished_drafts,
            workshop_attachments: ctx.workshop_attachments,
            workshop_image_attachments: ctx.workshop_image_attachments,
            selected_resource_count: ctx.selected_resource_count,
            ai_configured: ctx.ai_configured,
            allow_ocr_skill,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CachedSuggestions {
    pub key: SuggestionCacheKey,
    pub suggestions: Vec<Suggestion>,
    pub was_truncated: bool,
}

#[derive(Debug, Clone)]
struct CachedAnalysisSlot {
    revision: u64,
    course_dir: Option<PathBuf>,
    analysis: Arc<BundleAnalysisCache>,
    soft_fix_count: Option<usize>,
    empty_lesson_ids: Vec<String>,
    weak_section_ids: Vec<String>,
    fingerprint: String,
}

/// Fingerprint-keyed local precognition cache for Soft Autopilot / empty-lesson / weak-section
/// readiness without running any network LLM calls (mirrors `retired-python-gui/src/backend/experience/precognition.py`).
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
    cached_revision: Option<u64>,
    cached_course_dir: Option<PathBuf>,
    analysis: Option<Arc<BundleAnalysisCache>>,
    prev_analysis: Option<CachedAnalysisSlot>,
    cached_suggestions: Option<CachedSuggestions>,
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
            cached_revision: None,
            cached_course_dir: None,
            analysis: None,
            prev_analysis: None,
            cached_suggestions: None,
        }
    }
}

impl PrecogCache {
    pub fn mark_stale(&mut self) {
        self.stale = true;
        self.cached_revision = None;
        self.cached_course_dir = None;
        self.analysis = None;
        self.prev_analysis = None;
        self.cached_suggestions = None;
        self.soft_fix_count = None;
        self.empty_lesson_ids.clear();
        self.weak_section_ids.clear();
        self.fingerprint.clear();
    }

    pub fn is_stale(&self) -> bool {
        self.stale
    }

    /// Return the cached unified bundle analysis if available.
    pub fn analysis(&self) -> Option<&BundleAnalysisCache> {
        self.analysis.as_deref()
    }

    /// Return the `CourseStore` revision for which this cache was populated, if any.
    pub fn cached_revision(&self) -> Option<u64> {
        self.cached_revision
    }

    #[inline]
    pub(crate) fn matches_store(&self, store: &CourseStore) -> bool {
        !self.stale
            && self.cached_revision == Some(store.revision())
            && self.cached_course_dir.as_deref() == store.course_dir.as_deref()
    }

    fn demote_current_to_prev(&mut self) {
        if self.stale {
            return;
        }
        let (Some(revision), Some(analysis)) = (self.cached_revision, self.analysis.as_ref()) else {
            return;
        };
        self.prev_analysis = Some(CachedAnalysisSlot {
            revision,
            course_dir: self.cached_course_dir.clone(),
            analysis: Arc::clone(analysis),
            soft_fix_count: self.soft_fix_count,
            empty_lesson_ids: self.empty_lesson_ids.clone(),
            weak_section_ids: self.weak_section_ids.clone(),
            fingerprint: self.fingerprint.clone(),
        });
    }

    fn try_restore_prev_for_store(&mut self, store: &CourseStore) -> bool {
        let matches = self.prev_analysis.as_ref().is_some_and(|prev| {
            prev.revision == store.revision()
                && prev.course_dir.as_deref() == store.course_dir.as_deref()
                && prev.analysis.audit_findings.is_some()
        });
        if !matches {
            return false;
        }
        let restored = self.prev_analysis.take().expect("checked matches above");
        let outgoing = if !self.stale {
            match (self.cached_revision, self.analysis.take()) {
                (Some(revision), Some(analysis)) => Some(CachedAnalysisSlot {
                    revision,
                    course_dir: self.cached_course_dir.take(),
                    analysis,
                    soft_fix_count: self.soft_fix_count,
                    empty_lesson_ids: std::mem::take(&mut self.empty_lesson_ids),
                    weak_section_ids: std::mem::take(&mut self.weak_section_ids),
                    fingerprint: std::mem::take(&mut self.fingerprint),
                }),
                _ => None,
            }
        } else {
            None
        };
        self.prev_analysis = outgoing;
        self.stale = false;
        self.cached_revision = Some(restored.revision);
        self.cached_course_dir = restored.course_dir;
        self.analysis = Some(restored.analysis);
        self.soft_fix_count = restored.soft_fix_count;
        self.empty_lesson_ids = restored.empty_lesson_ids;
        self.weak_section_ids = restored.weak_section_ids;
        self.fingerprint = restored.fingerprint;
        self.cached_suggestions = None;
        true
    }

    pub(crate) fn ensure_store_analysis(&mut self, store: &CourseStore) -> &BundleAnalysisCache {
        let rev = store.revision();
        let needs_refresh = !self.matches_store(store)
            || self.analysis.is_none()
            || self
                .analysis
                .as_ref()
                .is_some_and(|a| a.audit_findings.is_none());
        if needs_refresh {
            if self.matches_store(store) && self.analysis.is_some() {
                if let Some(ref mut analysis) = self.analysis {
                    if analysis.audit_findings.is_none() {
                        Arc::make_mut(analysis).audit_findings =
                            Some(audit_course(&store.bundle, 60));
                    }
                }
            } else if self.try_restore_prev_for_store(store) {
                self.hits += 1;
            } else {
                self.demote_current_to_prev();
                let _ = self.refresh_from_bundle_impl(&store.bundle, true, true);
                self.cached_revision = Some(rev);
                self.cached_course_dir = store.course_dir.clone();
                self.cached_suggestions = None;
            }
        }
        self.analysis.as_deref().expect("analysis just populated")
    }

    pub(crate) fn get_cached_suggestions(
        &self,
        store: &CourseStore,
        error_count: usize,
        focus: &FocusSnapshot,
        ctx: &SuggestionContext,
        allow_ocr_skill: bool,
    ) -> Option<&CachedSuggestions> {
        if !self.matches_store(store) {
            return None;
        }
        self.cached_suggestions.as_ref().filter(|c| {
            c.key.matches(
                store.revision(),
                store.problems_revision(),
                error_count,
                focus,
                ctx,
                allow_ocr_skill,
            )
        })
    }

    pub(crate) fn set_cached_suggestions(
        &mut self,
        key: SuggestionCacheKey,
        suggestions: Vec<Suggestion>,
        was_truncated: bool,
    ) {
        self.cached_suggestions = Some(CachedSuggestions {
            key,
            suggestions,
            was_truncated,
        });
    }

    pub(crate) fn cached_suggestions_slice(&self) -> &[Suggestion] {
        self.cached_suggestions
            .as_ref()
            .map(|c| c.suggestions.as_slice())
            .unwrap_or(&[])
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

    /// O(1) revision-keyed refresh against `CourseStore`: returns `Hit` immediately when the
    /// bundle revision has not changed since the last refresh (or reverted to the previous cached
    /// revision via Undo/rollback). On miss, computes the unified `BundleAnalysisCache`
    /// (including `audit_course` findings) in a SINGLE pass.
    pub fn refresh_from_store(
        &mut self,
        store: &CourseStore,
        budget_ok: bool,
    ) -> PrecogRefreshOutcome {
        if !budget_ok {
            self.skipped_budget += 1;
            return PrecogRefreshOutcome::SkippedBudget;
        }
        let rev = store.revision();
        if self.matches_store(store)
            && self
                .analysis
                .as_ref()
                .is_some_and(|a| a.audit_findings.is_some())
        {
            self.hits += 1;
            return PrecogRefreshOutcome::Hit;
        }
        if !self.matches_store(store) && self.try_restore_prev_for_store(store) {
            self.hits += 1;
            return PrecogRefreshOutcome::Hit;
        }
        if !self.matches_store(store) {
            self.demote_current_to_prev();
        }
        let out = self.refresh_from_bundle_impl(&store.bundle, budget_ok, true);
        self.cached_revision = Some(rev);
        self.cached_course_dir = store.course_dir.clone();
        self.cached_suggestions = None;
        out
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
        self.cached_revision = None;
        self.cached_course_dir = None;
        self.prev_analysis = None;
        self.cached_suggestions = None;
        self.refresh_from_bundle_impl(bundle, budget_ok, false)
    }

    fn refresh_from_bundle_impl(
        &mut self,
        bundle: &CourseBundle,
        budget_ok: bool,
        include_audit: bool,
    ) -> PrecogRefreshOutcome {
        if !budget_ok {
            self.skipped_budget += 1;
            return PrecogRefreshOutcome::SkippedBudget;
        }
        let analysis = BundleAnalysisCache::compute(bundle, include_audit);
        let soft_count = Some(analysis.soft_preview.total_changes());
        let mut empty_ids = analysis.empty_lesson_ids.clone();
        empty_ids.sort();
        empty_ids.truncate(40);
        let mut weak_ids = analysis.low_quality_section_ids.clone();
        weak_ids.sort();
        weak_ids.truncate(40);

        let fp = Self::compute_fingerprint(&empty_ids, &weak_ids, soft_count);
        self.analysis = Some(Arc::new(analysis));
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

#[derive(Serialize)]
struct DeferStoreFileRef<'a> {
    entries: &'a HashMap<String, DeferEntry>,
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
            let doc = DeferStoreFileRef {
                entries: &self.deferred,
                mute_until_epoch_secs: self.mute_until_epoch,
                mute_forever: self.mute_forever,
            };
            let _ = write_json_atomic_nosync(p, &doc);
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

    fn push_focus_snapshot(&mut self, next: FocusSnapshot) {
        self.focus_ring.push_front(self.focus.clone());
        while self.focus_ring.len() > 10 {
            self.focus_ring.pop_back();
        }
        self.focus = next;
    }

    /// Zero-allocation focus update: compares `&str` references against `self.focus` before
    /// allocating owned `String`s, returning `true` only when focus actually changed.
    pub fn update_focus_if_changed(
        &mut self,
        active_view: &str,
        surface: &str,
        section_id: Option<&str>,
        unit_id: Option<&str>,
        lesson_id: Option<&str>,
        selected_ids: &[String],
    ) -> bool {
        let unchanged = self.focus.active_view == active_view
            && self.focus.surface == surface
            && self.focus.section_id.as_deref() == section_id
            && self.focus.unit_id.as_deref() == unit_id
            && self.focus.lesson_id.as_deref() == lesson_id
            && self.focus.selected_ids.as_slice() == selected_ids;
        if unchanged {
            return false;
        }
        self.push_focus_snapshot(FocusSnapshot {
            active_view: active_view.to_string(),
            surface: surface.to_string(),
            section_id: section_id.map(str::to_string),
            unit_id: unit_id.map(str::to_string),
            lesson_id: lesson_id.map(str::to_string),
            selected_ids: selected_ids.to_vec(),
        });
        true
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
            self.push_focus_snapshot(next);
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

    /// Return whether any deferred or archived suggestion entries exist.
    #[inline]
    pub fn has_deferred_entries(&self) -> bool {
        !self.deferred.is_empty()
    }

    /// Purge deferred entries whose underlying findings are no longer present in `active_ids`.
    pub fn purge_resolved(&mut self, active_ids: &HashSet<String>) -> usize {
        if self.deferred.is_empty() {
            return 0;
        }
        let before = self.deferred.len();
        self.deferred.retain(|id, _| active_ids.contains(id));
        let removed = before.saturating_sub(self.deferred.len());
        if removed > 0 {
            self.persist_defer_store();
        }
        removed
    }

    /// Allocation-light purge against `self.precog`'s cached unfiltered suggestions.
    pub(crate) fn purge_resolved_from_cached_suggestions(&mut self) -> usize {
        if self.deferred.is_empty() {
            return 0;
        }
        let removed = {
            let Some(ref cached) = self.precog.cached_suggestions else {
                return 0;
            };
            let active: HashSet<&str> = cached.suggestions.iter().map(|s| s.id.as_str()).collect();
            let before = self.deferred.len();
            self.deferred.retain(|id, _| active.contains(id.as_str()));
            before.saturating_sub(self.deferred.len())
        };
        if removed > 0 {
            self.persist_defer_store();
        }
        removed
    }

    pub fn clear_deferred(&mut self) {
        if self.deferred.is_empty() {
            return;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use turna_course_core::{init_new_course, NewCourseConfig};

    #[test]
    fn bundle_analysis_cache_audit_and_non_audit_match_quality_means() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bundle = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        // Add a second section so the `include_audit = false` path exercises `std::thread::scope`.
        let mut sec2 = bundle.sections[0].clone();
        sec2.id = "section_copy".to_string();
        sec2.name = "Copy Section".to_string();
        bundle.sections.push(sec2);

        let with_audit = BundleAnalysisCache::compute(&bundle, true);
        let without_audit = BundleAnalysisCache::compute(&bundle, false);

        assert!(with_audit.audit_findings.is_some());
        assert!(without_audit.audit_findings.is_none());
        assert_eq!(
            with_audit.section_quality_means,
            without_audit.section_quality_means
        );
        assert_eq!(
            with_audit.low_quality_section_ids,
            without_audit.low_quality_section_ids
        );
    }

    #[test]
    fn precog_two_slot_cache_hits_on_undo_and_redo() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();

        let rev1 = store.revision();
        let mut precog = PrecogCache::default();
        assert_eq!(
            precog.refresh_from_store(&store, true),
            PrecogRefreshOutcome::Miss
        );
        assert_eq!(precog.cached_revision(), Some(rev1));
        let ptr1: *const BundleAnalysisCache = precog.analysis().unwrap();

        // Edit 1 -> new revision `rev2`
        store.push_undo();
        store.bundle.vocab[0].term = "  「Merhaba」  ".to_string();
        let rev2 = store.revision();
        assert_ne!(rev1, rev2);

        assert_eq!(
            precog.refresh_from_store(&store, true),
            PrecogRefreshOutcome::Miss
        );
        assert_eq!(precog.cached_revision(), Some(rev2));
        let ptr2: *const BundleAnalysisCache = precog.analysis().unwrap();
        assert!(!std::ptr::eq(ptr1, ptr2));

        // Undo -> reverts to `rev1`; must be an instant 2-slot cache hit reusing the exact Arc
        assert!(store.undo());
        assert_eq!(store.revision(), rev1);
        assert_eq!(
            precog.refresh_from_store(&store, true),
            PrecogRefreshOutcome::Hit
        );
        assert_eq!(precog.cached_revision(), Some(rev1));
        assert!(std::ptr::eq(
            precog.analysis().unwrap() as *const _,
            ptr1
        ));

        // Redo -> returns to `rev2`; swapped prev slot is also an instant cache hit
        assert!(store.redo());
        assert_eq!(store.revision(), rev2);
        assert_eq!(
            precog.refresh_from_store(&store, true),
            PrecogRefreshOutcome::Hit
        );
        assert_eq!(precog.cached_revision(), Some(rev2));
        assert!(std::ptr::eq(
            precog.analysis().unwrap() as *const _,
            ptr2
        ));

        // mark_stale clears both current and prev slots
        precog.mark_stale();
        assert!(precog.is_stale());
        assert_eq!(
            precog.refresh_from_store(&store, true),
            PrecogRefreshOutcome::Miss
        );
    }
}
