//! Goal DAG Planner & Course Sandbox Execution with ConflictGuard fingerprint protection.
//!
//! Mirrors `tool/gui/src/backend/experience/{planner.py, sandbox.py}` and `goal_controller.py`.

use std::collections::HashSet;

use turna_ai::{ai_edit_lesson, AiClient, AiConfig};
use turna_course_core::{
    apply_preset_to_lesson, audit_course, CourseBundle, CourseStore, StructuralDiffReport,
};

use crate::autopilot::normalize_bundle_in_place;
use crate::patch::compute_bundle_fingerprint;
use crate::skills::{apply_outline_to_section, run_pos_skill};

pub const MAX_GOAL_STEPS: usize = 8;

#[derive(Debug, Clone)]
pub struct GoalStep {
    pub id: String,
    pub title: String,
    pub description: String,
    pub badge: String,
    pub kind: GoalStepKind,
    pub selected: bool,
}

#[derive(Debug, Clone)]
pub enum GoalStepKind {
    SoftAutopilot,
    FillEmptyLessonWithPreset {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        preset_id: String,
    },
    FillEmptyLessonWithAi {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        lesson_name: String,
    },
    FixListeningGaps {
        section_id: String,
        unit_id: String,
        lesson_id: String,
    },
    NormalizeVocabPos,
    DedupeReferences,
    ApplyOutline {
        section_id: String,
        outline_text: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct GoalPlan {
    pub goal_text: String,
    pub steps: Vec<GoalStep>,
}

#[derive(Debug, Clone)]
pub struct GoalSandboxPreview {
    pub candidate_bundle: CourseBundle,
    pub base_fingerprint: String,
    pub diff: StructuralDiffReport,
    pub step_badges: Vec<(String, String)>,
    pub summary: String,
}

impl GoalSandboxPreview {
    /// Verify via SHA-256 fingerprint that the live bundle has not diverged while previewing.
    pub fn verify_no_conflict(&self, current: &CourseBundle) -> Result<(), String> {
        let now = compute_bundle_fingerprint(current);
        if now != self.base_fingerprint {
            return Err("检测到并发编辑冲突：当前课程内容在沙箱预演后已被改动，请重新预演后再合并".to_string());
        }
        Ok(())
    }
}

/// Decompose a high-level authoring goal into concrete, selectable steps (capped at 8)
/// by parsing `goal_text` intent keywords against current course health.
pub fn build_goal_plan(goal_text: &str, store: &CourseStore) -> GoalPlan {
    let trimmed = goal_text.trim();
    let lower = trimmed.to_lowercase();
    let want_ai = lower.contains("ai") || lower.contains("智能") || lower.contains("高质量");
    let want_pos = lower.contains("词性") || lower.contains("pos") || lower.contains("资源");
    let want_listening = lower.contains("听力") || lower.contains("音频") || lower.contains("listening");
    let want_outline = trimmed.contains('\n') && (trimmed.contains("- ") || trimmed.contains("## "));
    let explicit_narrow = want_pos || want_listening || want_outline;

    let mut steps = Vec::new();

    if want_outline {
        if let Some(sec) = store.bundle.sections.first() {
            steps.push(GoalStep {
                id: "goal-outline".to_string(),
                title: format!("按粘贴大纲在「{}」生成单元与课壳", sec.name),
                description: "零 LLM 确定性解析多级列表并创建结构".to_string(),
                badge: "Skill".to_string(),
                kind: GoalStepKind::ApplyOutline {
                    section_id: sec.id.clone(),
                    outline_text: trimmed.to_string(),
                },
                selected: true,
            });
        }
    }

    // 1. Soft Autopilot hygiene
    if !explicit_narrow || lower.contains("规范") || lower.contains("清理") || lower.contains("补齐") {
        steps.push(GoalStep {
            id: "goal-autopilot".to_string(),
            title: "全局卫生规范化（去空白/零宽/引号、补 ID、去重引用）".to_string(),
            description: "安全确定性规范化，绝不修改已有非空 ID".to_string(),
            badge: "Skill".to_string(),
            kind: GoalStepKind::SoftAutopilot,
            selected: true,
        });
    }

    // 2. POS alignment
    let pos_gaps = run_pos_skill(&store.bundle);
    if !pos_gaps.is_empty() && (want_pos || !explicit_narrow) && steps.len() < MAX_GOAL_STEPS {
        steps.push(GoalStep {
            id: "goal-pos".to_string(),
            title: format!("自动补齐 {} 条词汇的规范词性 (POS)", pos_gaps.len()),
            description: "按规则填充缺失/旧版 particle 词性，支持 Undo".to_string(),
            badge: "Skill".to_string(),
            kind: GoalStepKind::NormalizeVocabPos,
            selected: want_pos,
        });
    }

    // 3. Dedupe prereq & grammar references
    if (!explicit_narrow || lower.contains("去重")) && steps.len() < MAX_GOAL_STEPS {
        steps.push(GoalStep {
            id: "goal-dedupe".to_string(),
            title: "去重全部先修依赖与关联语法 ID".to_string(),
            description: "保持原有顺序移除重复/空白 ID".to_string(),
            badge: "Skill".to_string(),
            kind: GoalStepKind::DedupeReferences,
            selected: false,
        });
    }

    // 4. Health audit driven steps (empty lessons & listening gaps)
    let findings = audit_course(&store.bundle, 100);
    for (idx, f) in findings.iter().enumerate() {
        if steps.len() >= MAX_GOAL_STEPS {
            break;
        }
        if f.kind == "empty_lesson"
            && !f.section_id.is_empty()
            && !f.unit_id.is_empty()
            && !f.lesson_id.is_empty()
        {
            if want_ai {
                steps.push(GoalStep {
                    id: format!("goal-ai-fill-{idx}"),
                    title: format!("用 AI 为空课 `{}` 生成完整题项（无 AI 时回退骨架）", f.lesson_id),
                    description: f.detail.clone(),
                    badge: "AI 生成".to_string(),
                    kind: GoalStepKind::FillEmptyLessonWithAi {
                        section_id: f.section_id.clone(),
                        unit_id: f.unit_id.clone(),
                        lesson_id: f.lesson_id.clone(),
                        lesson_name: f.title.clone(),
                    },
                    selected: true,
                });
            } else {
                steps.push(GoalStep {
                    id: format!("goal-fill-{idx}"),
                    title: format!("为空课 `{}` 套用标准三步入门骨架", f.lesson_id),
                    description: f.detail.clone(),
                    badge: "占位骨架".to_string(),
                    kind: GoalStepKind::FillEmptyLessonWithPreset {
                        section_id: f.section_id.clone(),
                        unit_id: f.unit_id.clone(),
                        lesson_id: f.lesson_id.clone(),
                        preset_id: "intro-3step".to_string(),
                    },
                    selected: !explicit_narrow || lower.contains("空课") || lower.contains("补齐"),
                });
            }
        } else if (f.kind == "listening_transcript_gap" || f.kind == "listening_audio_gap")
            && (want_listening || !explicit_narrow)
            && !f.section_id.is_empty()
            && !f.unit_id.is_empty()
            && !f.lesson_id.is_empty()
        {
            steps.push(GoalStep {
                id: format!("goal-listen-{idx}"),
                title: format!("补齐听力课 `{}` 的缺失字幕/音频占位", f.lesson_id),
                description: f.detail.clone(),
                badge: "Skill".to_string(),
                kind: GoalStepKind::FixListeningGaps {
                    section_id: f.section_id.clone(),
                    unit_id: f.unit_id.clone(),
                    lesson_id: f.lesson_id.clone(),
                },
                selected: want_listening,
            });
        }
    }

    // Ensure at most MAX_GOAL_STEPS selected
    let mut selected_cnt = 0usize;
    for s in &mut steps {
        if s.selected {
            selected_cnt += 1;
            if selected_cnt > MAX_GOAL_STEPS {
                s.selected = false;
            }
        }
    }

    GoalPlan {
        goal_text: if trimmed.is_empty() {
            "全课自动化体检与骨架补齐".to_string()
        } else {
            trimmed.to_string()
        },
        steps,
    }
}

/// Deterministic synchronous sandbox execution (used by tests and offline execution).
pub fn run_goal_in_sandbox(store: &CourseStore, plan: &GoalPlan) -> GoalSandboxPreview {
    let base_fingerprint = compute_bundle_fingerprint(&store.bundle);
    let mut candidate = store.bundle.clone();
    let mut applied_steps = 0usize;
    let mut step_badges = Vec::new();

    for step in plan.steps.iter().filter(|s| s.selected).take(MAX_GOAL_STEPS) {
        let changed = apply_deterministic_step(&mut candidate, &step.kind);
        if changed {
            applied_steps += 1;
            step_badges.push((step.title.clone(), step.badge.clone()));
        }
    }

    finalize_preview(&store.bundle, candidate, base_fingerprint, applied_steps, step_badges)
}

/// Async sandbox execution supporting real AI lesson generation (falling back to preset skeleton if unconfigured).
pub async fn run_goal_in_sandbox_async(
    store: &CourseStore,
    plan: &GoalPlan,
    ai_client: Option<&AiClient>,
    ai_cfg: Option<&AiConfig>,
) -> GoalSandboxPreview {
    let base_fingerprint = compute_bundle_fingerprint(&store.bundle);
    let mut candidate = store.bundle.clone();
    let mut applied_steps = 0usize;
    let mut step_badges = Vec::new();

    for step in plan.steps.iter().filter(|s| s.selected).take(MAX_GOAL_STEPS) {
        match &step.kind {
            GoalStepKind::FillEmptyLessonWithAi {
                section_id,
                unit_id,
                lesson_id,
                lesson_name,
            } => {
                let mut used_ai = false;
                if let (Some(client), Some(cfg)) = (ai_client, ai_cfg) {
                    if !cfg.api_key.trim().is_empty() && !cfg.model_json.trim().is_empty() {
                        if let Some(lesson) = find_lesson(&candidate, section_id, unit_id, lesson_id)
                        {
                            let prompt = format!(
                                "请为空课时「{}」生成标准三步入门教学内容（含 showWord / choice / matchPairs），严格保留原 lesson id `{}`。",
                                lesson_name, lesson_id
                            );
                            if let Ok(updated) = ai_edit_lesson(
                                client,
                                cfg,
                                lesson,
                                &prompt,
                                &candidate.index.language,
                                None,
                            )
                            .await
                            {
                                if let Some(slot) =
                                    find_lesson_mut(&mut candidate, section_id, unit_id, lesson_id)
                                {
                                    *slot = updated;
                                    applied_steps += 1;
                                    step_badges.push((step.title.clone(), "AI 生成".to_string()));
                                    used_ai = true;
                                }
                            }
                        }
                    }
                }
                if !used_ai {
                    if let Some(slot) =
                        find_lesson_mut(&mut candidate, section_id, unit_id, lesson_id)
                    {
                        if apply_preset_to_lesson(slot, "intro-3step") {
                            applied_steps += 1;
                            step_badges
                                .push((step.title.clone(), "占位骨架（AI 降级）".to_string()));
                        }
                    }
                }
            }
            _ => {
                if apply_deterministic_step(&mut candidate, &step.kind) {
                    applied_steps += 1;
                    step_badges.push((step.title.clone(), step.badge.clone()));
                }
            }
        }
    }

    finalize_preview(&store.bundle, candidate, base_fingerprint, applied_steps, step_badges)
}

fn apply_deterministic_step(candidate: &mut CourseBundle, kind: &GoalStepKind) -> bool {
    match kind {
        GoalStepKind::SoftAutopilot => normalize_bundle_in_place(candidate).total_changes() > 0,
        GoalStepKind::FillEmptyLessonWithPreset {
            section_id,
            unit_id,
            lesson_id,
            preset_id,
        } => find_lesson_mut(candidate, section_id, unit_id, lesson_id)
            .is_some_and(|l| apply_preset_to_lesson(l, preset_id)),
        GoalStepKind::FillEmptyLessonWithAi {
            section_id,
            unit_id,
            lesson_id,
            ..
        } => find_lesson_mut(candidate, section_id, unit_id, lesson_id)
            .is_some_and(|l| apply_preset_to_lesson(l, "intro-3step")),
        GoalStepKind::FixListeningGaps {
            section_id,
            unit_id,
            lesson_id,
        } => {
            let Some(lesson) = find_lesson_mut(candidate, section_id, unit_id, lesson_id) else {
                return false;
            };
            let mut changed = false;
            if let Some(phases) = lesson
                .content
                .get_mut("listeningPhases")
                .and_then(|v| v.as_array_mut())
            {
                for (i, ph) in phases.iter_mut().enumerate() {
                    if let Some(map) = ph.as_object_mut() {
                        if map
                            .get("audioAsset")
                            .and_then(|v| v.as_str())
                            .is_none_or(|s| s.trim().is_empty())
                        {
                            map.insert(
                                "audioAsset".to_string(),
                                serde_json::Value::String(format!("media/audio/{lesson_id}_p{}.mp3", i + 1)),
                            );
                            changed = true;
                        }
                        if map
                            .get("transcript")
                            .and_then(|v| v.as_str())
                            .is_none_or(|s| s.trim().is_empty())
                        {
                            map.insert(
                                "transcript".to_string(),
                                serde_json::Value::String("[待补听力文本]".to_string()),
                            );
                            changed = true;
                        }
                    }
                }
            }
            changed
        }
        GoalStepKind::NormalizeVocabPos => {
            let suggestions = run_pos_skill(candidate);
            let mut changed = 0usize;
            for sug in suggestions {
                if let Some(v) = candidate.vocab.iter_mut().find(|v| v.id == sug.word_id) {
                    v.extra.insert(
                        "pos".to_string(),
                        serde_json::Value::String(sug.suggested_pos),
                    );
                    changed += 1;
                }
            }
            changed > 0
        }
        GoalStepKind::DedupeReferences => {
            let mut removed = 0usize;
            for sec in &mut candidate.sections {
                for u in &mut sec.units {
                    for l in &mut u.lessons {
                        let b = l.prerequisite_lesson_ids.len();
                        let mut seen = HashSet::new();
                        l.prerequisite_lesson_ids
                            .retain(|id| !id.trim().is_empty() && seen.insert(id.clone()));
                        removed += b.saturating_sub(l.prerequisite_lesson_ids.len());
                    }
                }
            }
            removed > 0
        }
        GoalStepKind::ApplyOutline {
            section_id,
            outline_text,
        } => {
            let mut tmp_store = CourseStore::new();
            tmp_store.bundle = candidate.clone();
            if apply_outline_to_section(&mut tmp_store, section_id, outline_text).is_ok() {
                *candidate = tmp_store.bundle;
                true
            } else {
                false
            }
        }
    }
}

fn find_lesson<'a>(
    bundle: &'a CourseBundle,
    section_id: &str,
    unit_id: &str,
    lesson_id: &str,
) -> Option<&'a turna_course_core::Lesson> {
    bundle
        .sections
        .iter()
        .find(|s| s.id == section_id)
        .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
        .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
}

fn find_lesson_mut<'a>(
    bundle: &'a mut CourseBundle,
    section_id: &str,
    unit_id: &str,
    lesson_id: &str,
) -> Option<&'a mut turna_course_core::Lesson> {
    bundle
        .sections
        .iter_mut()
        .find(|s| s.id == section_id)
        .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
        .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
}

fn finalize_preview(
    original: &CourseBundle,
    candidate: CourseBundle,
    base_fingerprint: String,
    applied_steps: usize,
    step_badges: Vec<(String, String)>,
) -> GoalSandboxPreview {
    let diff = turna_course_core::diff_bundles(original, &candidate);
    let summary = format!(
        "沙箱预演完成（生效 {applied_steps} 步）：+{} 新增 / ~{} 修改 / -{} 删除",
        diff.added_count(),
        diff.modified_count(),
        diff.removed_count()
    );
    GoalSandboxPreview {
        candidate_bundle: candidate,
        base_fingerprint,
        diff,
        step_badges,
        summary,
    }
}
