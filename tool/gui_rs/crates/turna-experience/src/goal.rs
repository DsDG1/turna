//! Goal DAG Planner & Course Sandbox Execution with ConflictGuard fingerprint protection,
//! post-preview subset merge (`apply_goal_subset`), real AI listening gap repair,
//! explicit `prefer_ai` mode, and LLM goal expansion (`expand_goal_with_llm`).
//!
//! Mirrors the retired Python editor and `goal_controller.py`.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use turna_ai::{ai_edit_lesson, AiClient, AiConfig, ChatMessage};
use turna_course_core::{
    apply_preset_to_lesson, audit_course, CourseBundle, CourseStore, StructuralDiffReport,
};

use crate::autopilot::{
    count_bundle_hygiene_signals, has_any_soft_autopilot_change, normalize_bundle_in_place,
};
use crate::patch::{compute_bundle_fingerprint, lesson_patches_from_section_diff, CoursePatch};
use crate::skills::{
    ai_fill_listening_gaps_skill, apply_outline_to_section_in_place, run_pos_skill,
};

pub const MAX_GOAL_STEPS: usize = 8;
pub const GOAL_LLM_MIN_CONFIDENCE: f32 = 0.55;

/// Closed allowlist of focus action IDs accepted from `expand_goal_with_llm` (`goal_llm.py`).
pub const GOAL_EXPAND_ALLOWED_ACTIONS: &[&str] = &[
    "validate.open_and_fix",
    "lesson.fill_empty",
    "resource.fill_stubs",
    "resource.align_pos_tags",
    "listening.fill_gaps",
    "quality.campaign_worst_n",
    "soft.preview_hygiene",
    "lesson.balance",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalStep {
    pub id: String,
    pub title: String,
    pub description: String,
    pub badge: String,
    pub kind: GoalStepKind,
    pub selected: bool,
    /// Step IDs that must precede this step in the Goal DAG.
    #[serde(default)]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GoalPlan {
    pub goal_text: String,
    pub steps: Vec<GoalStep>,
}

/// Per-step execution record captured during sandbox preview so `apply_goal_subset`
/// can merge any user-selected subset of steps cleanly with single-step Undo.
#[derive(Debug, Clone)]
pub struct GoalStepOutcome {
    pub step_id: String,
    pub title: String,
    pub badge: String,
    pub applied: bool,
    pub depends_on: Vec<String>,
    pub patches: Vec<CoursePatch>,
}

#[derive(Debug, Clone)]
pub struct GoalSandboxPreview {
    pub candidate_bundle: CourseBundle,
    pub base_fingerprint: String,
    pub diff: StructuralDiffReport,
    pub step_badges: Vec<(String, String)>,
    pub summary: String,
    /// Per-step selection flags mirroring `step_outcomes` for post-preview subset merge UI.
    pub selected_steps: Vec<bool>,
    /// Per-step reversible patches enabling `apply_goal_subset`.
    pub step_outcomes: Vec<GoalStepOutcome>,
}

impl GoalSandboxPreview {
    /// Verify via SHA-256 fingerprint that the live bundle has not diverged while previewing.
    pub fn verify_no_conflict(&self, current: &CourseBundle) -> Result<(), String> {
        let now = compute_bundle_fingerprint(current);
        if now != self.base_fingerprint {
            return Err(
                "检测到并发编辑冲突：当前课程内容在沙箱预演后已被改动，请重新预演后再合并"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Return the step IDs currently marked `true` in `self.selected_steps`.
    pub fn selected_step_ids(&self) -> Vec<String> {
        self.step_outcomes
            .iter()
            .zip(self.selected_steps.iter())
            .filter_map(|(o, &sel)| {
                if sel && o.applied {
                    Some(o.step_id.clone())
                } else {
                    None
                }
            })
            .collect()
    }
}

/// Decompose a high-level authoring goal into concrete, selectable DAG steps (capped at 8)
/// by parsing `goal_text` intent keywords against current course health.
pub fn build_goal_plan(goal_text: &str, store: &CourseStore) -> GoalPlan {
    build_goal_plan_with_mode(goal_text, store, false)
}

/// Decompose a goal into selectable DAG steps with an explicit `prefer_ai` switch so callers
/// (e.g. "异步沙箱预演（含 AI 生成）") genuinely schedule AI steps even when `goal_text` is empty.
pub fn build_goal_plan_with_mode(
    goal_text: &str,
    store: &CourseStore,
    prefer_ai: bool,
) -> GoalPlan {
    let trimmed = goal_text.trim();
    let lower = trimmed.to_lowercase();
    let want_ai =
        prefer_ai || lower.contains("ai") || lower.contains("智能") || lower.contains("高质量");
    let want_pos = lower.contains("词性") || lower.contains("pos") || lower.contains("资源");
    let want_listening =
        lower.contains("听力") || lower.contains("音频") || lower.contains("listening");
    let want_outline =
        trimmed.contains('\n') && (trimmed.contains("- ") || trimmed.contains("## "));
    let explicit_narrow = want_pos || want_listening || want_outline;

    let mut steps: Vec<GoalStep> = Vec::new();
    let mut outline_step_id: Option<String> = None;
    let mut autopilot_step_id: Option<String> = None;

    if want_outline {
        if let Some(sec) = store.bundle.sections.first() {
            let sid = "goal-outline".to_string();
            outline_step_id = Some(sid.clone());
            steps.push(GoalStep {
                id: sid,
                title: format!("按粘贴大纲在「{}」生成单元与课壳", sec.name),
                description: "零 LLM 确定性解析多级列表并创建结构".to_string(),
                badge: "Skill".to_string(),
                kind: GoalStepKind::ApplyOutline {
                    section_id: sec.id.clone(),
                    outline_text: trimmed.to_string(),
                },
                selected: true,
                depends_on: Vec::new(),
            });
        }
    }

    // 1. Soft Autopilot hygiene
    if !explicit_narrow
        || lower.contains("规范")
        || lower.contains("清理")
        || lower.contains("补齐")
    {
        let aid = "goal-autopilot".to_string();
        autopilot_step_id = Some(aid.clone());
        steps.push(GoalStep {
            id: aid,
            title: "全局卫生规范化（去空白/零宽/引号、补 ID、去重引用）".to_string(),
            description: "安全确定性规范化，绝不修改已有非空 ID".to_string(),
            badge: "Skill".to_string(),
            kind: GoalStepKind::SoftAutopilot,
            selected: true,
            depends_on: outline_step_id.iter().cloned().collect(),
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
            depends_on: autopilot_step_id.iter().cloned().collect(),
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
            depends_on: autopilot_step_id.iter().cloned().collect(),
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
                    title: format!(
                        "用 AI 为空课 `{}` 生成完整题项（无 AI 时回退骨架）",
                        f.lesson_id
                    ),
                    description: f.detail.clone(),
                    badge: "AI 生成".to_string(),
                    kind: GoalStepKind::FillEmptyLessonWithAi {
                        section_id: f.section_id.clone(),
                        unit_id: f.unit_id.clone(),
                        lesson_id: f.lesson_id.clone(),
                        lesson_name: f.title.clone(),
                    },
                    selected: true,
                    depends_on: outline_step_id.iter().cloned().collect(),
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
                    depends_on: outline_step_id.iter().cloned().collect(),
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
                title: format!("用 AI 补齐听力课 `{}` 的真实听力文本与配置", f.lesson_id),
                description: f.detail.clone(),
                badge: "AI 听力".to_string(),
                kind: GoalStepKind::FixListeningGaps {
                    section_id: f.section_id.clone(),
                    unit_id: f.unit_id.clone(),
                    lesson_id: f.lesson_id.clone(),
                },
                selected: want_listening,
                depends_on: autopilot_step_id.iter().cloned().collect(),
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
            if prefer_ai {
                "全课自动化体检与 AI 智能补齐".to_string()
            } else {
                "全课自动化体检与骨架补齐".to_string()
            }
        } else {
            trimmed.to_string()
        },
        steps,
    }
}

/// Pure parser for `expand_goal_with_llm` JSON output
/// `{"actions":["lesson.fill_empty","listening.fill_gaps"],"confidence":0.8}`.
/// Rejects low confidence (`< 0.55`) and filters strictly to `GOAL_EXPAND_ALLOWED_ACTIONS`.
pub fn parse_goal_expand_reply(reply: &Value) -> Option<Vec<String>> {
    let conf = reply
        .get("confidence")
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;
    if conf < GOAL_LLM_MIN_CONFIDENCE {
        return None;
    }
    let arr = reply
        .get("actions")
        .or_else(|| reply.get("action_ids"))
        .and_then(Value::as_array)?;
    let mut out = Vec::new();
    for v in arr {
        if let Some(aid) = v.as_str().map(str::trim) {
            if GOAL_EXPAND_ALLOWED_ACTIONS.contains(&aid) && !out.iter().any(|x| x == aid) {
                out.push(aid.to_string());
                if out.len() >= 6 {
                    break;
                }
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Synthesize a concrete `GoalPlan` from a closed list of focus action IDs (`goal_llm.py`).
pub fn build_goal_plan_from_focus_actions(
    goal_text: &str,
    store: &CourseStore,
    actions: &[String],
) -> GoalPlan {
    let mut keywords = Vec::new();
    let mut prefer_ai = false;
    for a in actions {
        match a.as_str() {
            "lesson.fill_empty" => {
                keywords.push("补齐 空课 ai");
                prefer_ai = true;
            }
            "listening.fill_gaps" => {
                keywords.push("听力 音频");
                prefer_ai = true;
            }
            "resource.align_pos_tags" | "resource.fill_stubs" => {
                keywords.push("词性 pos 资源");
            }
            "soft.preview_hygiene" => {
                keywords.push("规范 清理");
            }
            "validate.open_and_fix" | "quality.campaign_worst_n" | "lesson.balance" => {
                keywords.push("规范 补齐");
                prefer_ai = true;
            }
            _ => {}
        }
    }
    let synthetic = keywords.join(" ");
    let mut plan = build_goal_plan_with_mode(&synthetic, store, prefer_ai);
    if !goal_text.trim().is_empty() {
        plan.goal_text = goal_text.trim().to_string();
    }
    if plan.steps.is_empty() {
        return build_goal_plan_with_mode(goal_text, store, true);
    }
    plan
}

/// Async LLM goal expansion (`goal_llm.py` / `/goal-expand` parity).
/// Sends ONLY closed-set health counts (no raw course text/secrets) and maps the model's
/// proposed focus actions onto concrete DAG `GoalStep`s, falling back to local expansion
/// on low confidence or empty results.
pub async fn expand_goal_with_llm(
    client: &AiClient,
    cfg: &AiConfig,
    goal_text: &str,
    store: &CourseStore,
) -> Result<GoalPlan, String> {
    let findings = audit_course(&store.bundle, 100);
    let empty_cnt = findings.iter().filter(|f| f.kind == "empty_lesson").count();
    let listening_cnt = findings
        .iter()
        .filter(|f| f.kind == "listening_audio_gap" || f.kind == "listening_transcript_gap")
        .count();
    let pos_cnt = run_pos_skill(&store.bundle).len();
    let (placeholder_cnt, needs_review_cnt) = count_bundle_hygiene_signals(&store.bundle);
    let err_cnt = store
        .last_problems
        .iter()
        .filter(|p| p.level == turna_course_core::ProblemLevel::Error)
        .count();
    let warn_cnt = store
        .last_problems
        .iter()
        .filter(|p| p.level == turna_course_core::ProblemLevel::Warning)
        .count();

    let health_summary = format!(
        "errors={err_cnt}, warnings={warn_cnt}, empty_lessons={empty_cnt}, listening_gaps={listening_cnt}, pos_gaps={pos_cnt}, placeholders={placeholder_cnt}, needs_review={needs_review_cnt}"
    );
    let sys = "You map a language-course authoring goal to a concise ordered list of skill action ids from the allowed set. Reply ONLY with valid JSON.";
    let user = format!(
        "Allowed action_ids: {:?}\nCourse health counts: {health_summary}\nAuthor goal: {}\n\
         Reply JSON only: {{\"actions\":[\"lesson.fill_empty\"],\"confidence\":0.0-1.0}}",
        GOAL_EXPAND_ALLOWED_ACTIONS,
        if goal_text.trim().is_empty() {
            "(improve overall course health)"
        } else {
            goal_text.trim()
        }
    );

    let reply = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;

    if let Some(actions) = parse_goal_expand_reply(&reply) {
        Ok(build_goal_plan_from_focus_actions(
            goal_text, store, &actions,
        ))
    } else {
        Ok(build_goal_plan_with_mode(goal_text, store, true))
    }
}

/// Deterministic synchronous sandbox execution (used by tests and offline execution).
/// Never writes fake placeholder strings for `FixListeningGaps`.
pub fn run_goal_in_sandbox(store: &CourseStore, plan: &GoalPlan) -> GoalSandboxPreview {
    let base_fingerprint = compute_bundle_fingerprint(&store.bundle);
    let mut candidate = store.bundle.clone();
    let mut applied_steps = 0usize;
    let mut step_badges = Vec::new();
    let mut step_outcomes = Vec::new();

    for step in plan
        .steps
        .iter()
        .filter(|s| s.selected)
        .take(MAX_GOAL_STEPS)
    {
        let (changed, patches) = apply_deterministic_step_with_patches(&mut candidate, &step.kind);
        if changed {
            applied_steps += 1;
            step_badges.push((step.title.clone(), step.badge.clone()));
        }
        step_outcomes.push(GoalStepOutcome {
            step_id: step.id.clone(),
            title: step.title.clone(),
            badge: if changed {
                step.badge.clone()
            } else {
                "跳过 / 无需变更".to_string()
            },
            applied: changed,
            depends_on: step.depends_on.clone(),
            patches,
        });
    }

    finalize_preview(
        &store.bundle,
        candidate,
        base_fingerprint,
        applied_steps,
        step_badges,
        step_outcomes,
    )
}

/// Async sandbox execution supporting real AI lesson generation (`FillEmptyLessonWithAi`)
/// and real AI listening gap repair (`FixListeningGaps` via `ai_fill_listening_gaps_skill`),
/// strictly preserving immutable lesson/section IDs and never writing fake placeholders.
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
    let mut step_outcomes = Vec::new();

    let ai_ready = match (ai_client, ai_cfg) {
        (Some(client), Some(cfg))
            if (!cfg.api_key.trim().is_empty() || cfg.is_local_ollama())
                && !cfg.model_json.trim().is_empty() =>
        {
            Some((client, cfg))
        }
        _ => None,
    };

    for step in plan
        .steps
        .iter()
        .filter(|s| s.selected)
        .take(MAX_GOAL_STEPS)
    {
        match &step.kind {
            GoalStepKind::FillEmptyLessonWithAi {
                section_id,
                unit_id,
                lesson_id,
                lesson_name,
            } => {
                let mut used_ai = false;
                let mut applied = false;
                let mut badge = "跳过".to_string();
                let mut patches = Vec::new();
                if let Some((client, cfg)) = ai_ready {
                    if let Some(lesson) = find_lesson(&candidate, section_id, unit_id, lesson_id) {
                        let prompt = format!(
                            "请为空课时「{}」生成标准三步入门教学内容（含 showWord / choice / matchPairs），严格保留原 lesson id `{}`。",
                            lesson_name, lesson_id
                        );
                        if let Ok(mut updated) = ai_edit_lesson(
                            client,
                            cfg,
                            lesson,
                            &prompt,
                            &candidate.index.language,
                            None,
                        )
                        .await
                        {
                            // Strictly enforce immutable lesson.id
                            updated.id = lesson_id.clone();
                            if let Some(slot) =
                                find_lesson_mut(&mut candidate, section_id, unit_id, lesson_id)
                            {
                                let before_lesson = slot.clone();
                                *slot = updated;
                                if !lesson_id.trim().is_empty() && *slot != before_lesson {
                                    patches.push(CoursePatch::LessonPatch {
                                        section_id: section_id.clone(),
                                        unit_id: unit_id.clone(),
                                        lesson_id: lesson_id.clone(),
                                        before: before_lesson,
                                        after: slot.clone(),
                                    });
                                }
                                applied = true;
                                used_ai = true;
                                badge = "AI 生成".to_string();
                            }
                        }
                    }
                }
                if !used_ai {
                    if let Some(slot) =
                        find_lesson_mut(&mut candidate, section_id, unit_id, lesson_id)
                    {
                        let before_lesson = slot.clone();
                        if apply_preset_to_lesson(slot, "intro-3step") {
                            slot.id = lesson_id.clone();
                            if !lesson_id.trim().is_empty() && *slot != before_lesson {
                                patches.push(CoursePatch::LessonPatch {
                                    section_id: section_id.clone(),
                                    unit_id: unit_id.clone(),
                                    lesson_id: lesson_id.clone(),
                                    before: before_lesson,
                                    after: slot.clone(),
                                });
                            }
                            applied = true;
                            badge = "占位骨架（AI 降级）".to_string();
                        }
                    }
                }
                if applied {
                    applied_steps += 1;
                    step_badges.push((step.title.clone(), badge.clone()));
                }
                step_outcomes.push(GoalStepOutcome {
                    step_id: step.id.clone(),
                    title: step.title.clone(),
                    badge,
                    applied,
                    depends_on: step.depends_on.clone(),
                    patches,
                });
            }
            GoalStepKind::FixListeningGaps {
                section_id,
                unit_id,
                lesson_id,
            } => {
                // Real AI listening gap repair via `ai_fill_listening_gaps_skill` — NEVER writes fake placeholders!
                let mut applied = false;
                let mut badge = "需配置 AI（未写入假占位）".to_string();
                let mut patches = Vec::new();
                if let Some((client, cfg)) = ai_ready {
                    if let Some(sec) = candidate
                        .sections
                        .iter()
                        .find(|s| s.id == *section_id)
                        .cloned()
                    {
                        if let Ok(repaired_sec) =
                            ai_fill_listening_gaps_skill(client, cfg, &sec).await
                        {
                            if let Some(new_lesson) = repaired_sec
                                .units
                                .iter()
                                .find(|u| u.id == *unit_id)
                                .and_then(|u| u.lessons.iter().find(|l| l.id == *lesson_id))
                                .cloned()
                            {
                                if let Some(slot) =
                                    find_lesson_mut(&mut candidate, section_id, unit_id, lesson_id)
                                {
                                    let mut clean_l = new_lesson;
                                    clean_l.id = lesson_id.clone();
                                    if *slot != clean_l {
                                        let before_lesson = slot.clone();
                                        *slot = clean_l;
                                        if !lesson_id.trim().is_empty() {
                                            patches.push(CoursePatch::LessonPatch {
                                                section_id: section_id.clone(),
                                                unit_id: unit_id.clone(),
                                                lesson_id: lesson_id.clone(),
                                                before: before_lesson,
                                                after: slot.clone(),
                                            });
                                        }
                                        applied = true;
                                        badge = "AI 听力补全".to_string();
                                    }
                                }
                            }
                        }
                    }
                }
                if applied {
                    applied_steps += 1;
                    step_badges.push((step.title.clone(), badge.clone()));
                }
                step_outcomes.push(GoalStepOutcome {
                    step_id: step.id.clone(),
                    title: step.title.clone(),
                    badge,
                    applied,
                    depends_on: step.depends_on.clone(),
                    patches,
                });
            }
            _ => {
                let (changed, patches) =
                    apply_deterministic_step_with_patches(&mut candidate, &step.kind);
                if changed {
                    applied_steps += 1;
                    step_badges.push((step.title.clone(), step.badge.clone()));
                }
                step_outcomes.push(GoalStepOutcome {
                    step_id: step.id.clone(),
                    title: step.title.clone(),
                    badge: if changed {
                        step.badge.clone()
                    } else {
                        "跳过 / 无需变更".to_string()
                    },
                    applied: changed,
                    depends_on: step.depends_on.clone(),
                    patches,
                });
            }
        }
    }

    finalize_preview(
        &store.bundle,
        candidate,
        base_fingerprint,
        applied_steps,
        step_badges,
        step_outcomes,
    )
}

/// Apply ONLY the user-selected subset of steps (`selected_step_ids`) from a `GoalSandboxPreview`
/// onto `store` as a single atomic Undo-able transaction, verifying ConflictGuard fingerprint first.
pub fn apply_goal_subset(
    store: &mut CourseStore,
    preview: &GoalSandboxPreview,
    selected_step_ids: &[String],
) -> Result<usize, String> {
    preview.verify_no_conflict(&store.bundle)?;
    if selected_step_ids.is_empty() {
        return Ok(0);
    }
    let wanted: HashSet<&str> = selected_step_ids.iter().map(String::as_str).collect();
    let applied_outcomes: HashMap<&str, &GoalStepOutcome> = preview
        .step_outcomes
        .iter()
        .filter(|o| o.applied)
        .map(|o| (o.step_id.as_str(), o))
        .collect();
    for outcome in preview
        .step_outcomes
        .iter()
        .filter(|o| o.applied && wanted.contains(o.step_id.as_str()))
    {
        for dep in &outcome.depends_on {
            if let Some(dep_out) = applied_outcomes.get(dep.as_str()) {
                if !wanted.contains(dep.as_str()) {
                    return Err(format!(
                        "步骤「{}」依赖前置步骤「{}」，请同时勾选该前置步骤后再合并",
                        outcome.title, dep_out.title
                    ));
                }
            }
        }
    }
    let mut candidate = store.bundle.clone();
    let mut applied_steps = 0usize;

    for outcome in &preview.step_outcomes {
        if !outcome.applied || !wanted.contains(outcome.step_id.as_str()) {
            continue;
        }
        for patch in &outcome.patches {
            patch.apply_without_rollback_clone(&mut candidate)?;
        }
        applied_steps += 1;
    }

    if applied_steps > 0 && candidate != store.bundle {
        store.push_undo();
        store.bundle = candidate;
    }
    Ok(applied_steps)
}

fn apply_deterministic_step_with_patches(
    candidate: &mut CourseBundle,
    kind: &GoalStepKind,
) -> (bool, Vec<CoursePatch>) {
    match kind {
        GoalStepKind::SoftAutopilot => {
            if !has_any_soft_autopilot_change(candidate) {
                return (false, Vec::new());
            }
            let before = candidate.clone();
            let changed = normalize_bundle_in_place(candidate).total_changes() > 0;
            if changed {
                let patches = diff_bundle_to_patches(&before, candidate);
                (true, patches)
            } else {
                (false, Vec::new())
            }
        }
        GoalStepKind::FillEmptyLessonWithPreset {
            section_id,
            unit_id,
            lesson_id,
            preset_id,
        } => {
            let Some(l) = find_lesson_mut(candidate, section_id, unit_id, lesson_id) else {
                return (false, Vec::new());
            };
            let before = l.clone();
            let ok = apply_preset_to_lesson(l, preset_id);
            l.id = lesson_id.clone();
            if ok {
                let patches = if !lesson_id.trim().is_empty() && *l != before {
                    vec![CoursePatch::LessonPatch {
                        section_id: section_id.clone(),
                        unit_id: unit_id.clone(),
                        lesson_id: lesson_id.clone(),
                        before,
                        after: l.clone(),
                    }]
                } else {
                    Vec::new()
                };
                (true, patches)
            } else {
                (false, Vec::new())
            }
        }
        GoalStepKind::FillEmptyLessonWithAi {
            section_id,
            unit_id,
            lesson_id,
            ..
        } => {
            let Some(l) = find_lesson_mut(candidate, section_id, unit_id, lesson_id) else {
                return (false, Vec::new());
            };
            let before = l.clone();
            let ok = apply_preset_to_lesson(l, "intro-3step");
            l.id = lesson_id.clone();
            if ok {
                let patches = if !lesson_id.trim().is_empty() && *l != before {
                    vec![CoursePatch::LessonPatch {
                        section_id: section_id.clone(),
                        unit_id: unit_id.clone(),
                        lesson_id: lesson_id.clone(),
                        before,
                        after: l.clone(),
                    }]
                } else {
                    Vec::new()
                };
                (true, patches)
            } else {
                (false, Vec::new())
            }
        }
        // Never write fake placeholder audio paths or `[待补听力文本]` in offline mode;
        // real listening gap repair requires async AI (`run_goal_in_sandbox_async`).
        GoalStepKind::FixListeningGaps { .. } => (false, Vec::new()),
        GoalStepKind::NormalizeVocabPos => {
            let suggestions = run_pos_skill(candidate);
            if suggestions.is_empty() {
                return (false, Vec::new());
            }
            let mut sug_by_id: HashMap<String, String> = HashMap::with_capacity(suggestions.len());
            for sug in suggestions {
                sug_by_id.entry(sug.word_id).or_insert(sug.suggested_pos);
            }
            let mut changed = 0usize;
            let mut patches = Vec::new();
            for v in &mut candidate.vocab {
                if let Some(new_pos) = sug_by_id.remove(v.id.as_str()) {
                    let before = v.extra.get("pos").cloned().unwrap_or(Value::Null);
                    let after = Value::String(new_pos);
                    v.extra.insert("pos".to_string(), after.clone());
                    changed += 1;
                    if before != after {
                        patches.push(CoursePatch::FieldPatch {
                            target_kind: "vocab".to_string(),
                            target_id: v.id.clone(),
                            field: "pos".to_string(),
                            before,
                            after,
                        });
                    }
                }
            }
            (changed > 0, patches)
        }
        GoalStepKind::DedupeReferences => {
            let mut removed = 0usize;
            let mut patches = Vec::new();
            for sec in &mut candidate.sections {
                for u in &mut sec.units {
                    for l in &mut u.lessons {
                        if l.prerequisite_lesson_ids.is_empty() {
                            continue;
                        }
                        let needs_dedupe = {
                            let mut seen: HashSet<&str> =
                                HashSet::with_capacity(l.prerequisite_lesson_ids.len());
                            l.prerequisite_lesson_ids
                                .iter()
                                .any(|id| id.trim().is_empty() || !seen.insert(id.as_str()))
                        };
                        if !needs_dedupe {
                            continue;
                        }
                        let before = l.clone();
                        let b = l.prerequisite_lesson_ids.len();
                        let mut seen = HashSet::with_capacity(b);
                        l.prerequisite_lesson_ids
                            .retain(|id| !id.trim().is_empty() && seen.insert(id.clone()));
                        let diff = b.saturating_sub(l.prerequisite_lesson_ids.len());
                        if diff > 0 {
                            removed += diff;
                            if !l.id.trim().is_empty() {
                                patches.push(CoursePatch::LessonPatch {
                                    section_id: sec.id.clone(),
                                    unit_id: u.id.clone(),
                                    lesson_id: l.id.clone(),
                                    before,
                                    after: l.clone(),
                                });
                            }
                        }
                    }
                }
            }
            (removed > 0, patches)
        }
        GoalStepKind::ApplyOutline {
            section_id,
            outline_text,
        } => {
            let Some(sec) = candidate.sections.iter_mut().find(|s| s.id == *section_id) else {
                return (false, Vec::new());
            };
            let before = sec.clone();
            if apply_outline_to_section_in_place(sec, outline_text).is_ok() {
                let patches = if *sec != before {
                    vec![CoursePatch::SectionPatch {
                        section_id: section_id.clone(),
                        before,
                        after: sec.clone(),
                    }]
                } else {
                    Vec::new()
                };
                (true, patches)
            } else {
                (false, Vec::new())
            }
        }
    }
}

/// Convert a single-step `CourseBundle` delta into reversible `CoursePatch` entries so
/// `apply_goal_subset` can replay any arbitrary subset of sandbox steps.
fn diff_bundle_to_patches(before: &CourseBundle, after: &CourseBundle) -> Vec<CoursePatch> {
    let mut patches = Vec::new();

    let before_vocab: HashMap<&str, &turna_course_core::VocabEntry> =
        before.vocab.iter().map(|v| (v.id.as_str(), v)).collect();
    for av in &after.vocab {
        if let Some(&bv) = before_vocab.get(av.id.as_str()) {
            if bv.term != av.term {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "vocab".to_string(),
                    target_id: av.id.clone(),
                    field: "term".to_string(),
                    before: Value::String(bv.term.clone()),
                    after: Value::String(av.term.clone()),
                });
            }
            if bv.translation != av.translation {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "vocab".to_string(),
                    target_id: av.id.clone(),
                    field: "translation".to_string(),
                    before: Value::String(bv.translation.clone()),
                    after: Value::String(av.translation.clone()),
                });
            }
            if bv.pronunciation != av.pronunciation {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "vocab".to_string(),
                    target_id: av.id.clone(),
                    field: "pronunciation".to_string(),
                    before: bv
                        .pronunciation
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                    after: av
                        .pronunciation
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                });
            }
            if bv.tags != av.tags {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "vocab".to_string(),
                    target_id: av.id.clone(),
                    field: "tags".to_string(),
                    before: json!(bv.tags),
                    after: json!(av.tags),
                });
            }
            if bv.extra.get("pos") != av.extra.get("pos") {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "vocab".to_string(),
                    target_id: av.id.clone(),
                    field: "pos".to_string(),
                    before: bv.extra.get("pos").cloned().unwrap_or(Value::Null),
                    after: av.extra.get("pos").cloned().unwrap_or(Value::Null),
                });
            }
        }
    }

    let before_expr: HashMap<&str, &turna_course_core::ExpressionEntry> = before
        .expressions
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect();
    for ae in &after.expressions {
        if let Some(&be) = before_expr.get(ae.id.as_str()) {
            if be.term != ae.term {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "expression".to_string(),
                    target_id: ae.id.clone(),
                    field: "term".to_string(),
                    before: Value::String(be.term.clone()),
                    after: Value::String(ae.term.clone()),
                });
            }
            if be.translation != ae.translation {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "expression".to_string(),
                    target_id: ae.id.clone(),
                    field: "translation".to_string(),
                    before: Value::String(be.translation.clone()),
                    after: Value::String(ae.translation.clone()),
                });
            }
            if be.pronunciation != ae.pronunciation {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "expression".to_string(),
                    target_id: ae.id.clone(),
                    field: "pronunciation".to_string(),
                    before: be
                        .pronunciation
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                    after: ae
                        .pronunciation
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                });
            }
            if be.tags != ae.tags {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "expression".to_string(),
                    target_id: ae.id.clone(),
                    field: "tags".to_string(),
                    before: json!(be.tags),
                    after: json!(ae.tags),
                });
            }
        }
    }

    let before_gp: HashMap<&str, &turna_course_core::GrammarPoint> = before
        .grammar_points
        .iter()
        .map(|g| (g.id.as_str(), g))
        .collect();
    for ag in &after.grammar_points {
        if let Some(&bg) = before_gp.get(ag.id.as_str()) {
            if bg.title != ag.title {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "grammar".to_string(),
                    target_id: ag.id.clone(),
                    field: "title".to_string(),
                    before: Value::String(bg.title.clone()),
                    after: Value::String(ag.title.clone()),
                });
            }
            if bg.explanation != ag.explanation {
                patches.push(CoursePatch::FieldPatch {
                    target_kind: "grammar".to_string(),
                    target_id: ag.id.clone(),
                    field: "explanation".to_string(),
                    before: Value::String(bg.explanation.clone()),
                    after: Value::String(ag.explanation.clone()),
                });
            }
        }
    }

    let before_secs: HashMap<&str, &turna_course_core::Section> =
        before.sections.iter().map(|s| (s.id.as_str(), s)).collect();
    for asec in &after.sections {
        if let Some(&bsec) = before_secs.get(asec.id.as_str()) {
            if bsec == asec {
                continue;
            }
            let same_unit_skeleton = bsec.name == asec.name
                && bsec.description == asec.description
                && bsec.level == asec.level
                && bsec.units.len() == asec.units.len()
                && bsec.units.iter().zip(asec.units.iter()).all(|(bu, au)| {
                    bu.id == au.id
                        && bu.name == au.name
                        && bu.description == au.description
                        && bu.lessons.len() == au.lessons.len()
                });
            if same_unit_skeleton {
                patches.extend(lesson_patches_from_section_diff(bsec, asec));
            } else {
                patches.push(CoursePatch::SectionPatch {
                    section_id: asec.id.clone(),
                    before: bsec.clone(),
                    after: asec.clone(),
                });
            }
        }
    }

    patches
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
    step_outcomes: Vec<GoalStepOutcome>,
) -> GoalSandboxPreview {
    let diff = turna_course_core::diff_bundles(original, &candidate);
    let summary = format!(
        "沙箱预演完成（生效 {applied_steps} 步）：+{} 新增 / ~{} 修改 / -{} 删除",
        diff.added_count(),
        diff.modified_count(),
        diff.removed_count()
    );
    let selected_steps: Vec<bool> = step_outcomes.iter().map(|o| o.applied).collect();
    GoalSandboxPreview {
        candidate_bundle: candidate,
        base_fingerprint,
        diff,
        step_badges,
        summary,
        selected_steps,
        step_outcomes,
    }
}
