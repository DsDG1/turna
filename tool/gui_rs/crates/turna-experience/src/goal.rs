//! Goal DAG Planner & Course Sandbox Execution.
//!
//! Mirrors `tool/gui/src/backend/experience/{planner.py, sandbox.py}` and `goal_controller.py`.

use turna_course_core::{
    apply_preset_to_lesson, audit_course, CourseBundle, CourseStore, StructuralDiffReport,
};

use crate::autopilot::normalize_bundle_in_place;

#[derive(Debug, Clone)]
pub struct GoalStep {
    pub id: String,
    pub title: String,
    pub description: String,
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
}

#[derive(Debug, Clone, Default)]
pub struct GoalPlan {
    pub goal_text: String,
    pub steps: Vec<GoalStep>,
}

#[derive(Debug, Clone)]
pub struct GoalSandboxPreview {
    pub candidate_bundle: CourseBundle,
    pub diff: StructuralDiffReport,
    pub summary: String,
}

/// Decompose a high-level authoring goal into concrete, selectable steps based on current course health.
pub fn build_goal_plan(goal_text: &str, store: &CourseStore) -> GoalPlan {
    let mut steps = Vec::new();
    steps.push(GoalStep {
        id: "goal-autopilot".to_string(),
        title: "全局卫生规范化（去空白/零宽/引号、补 ID、去重引用）".to_string(),
        description: "安全确定性规范化，不修改已有非空 ID".to_string(),
        kind: GoalStepKind::SoftAutopilot,
        selected: true,
    });

    let findings = audit_course(&store.bundle, 100);
    for (idx, f) in findings
        .into_iter()
        .filter(|f| f.kind == "empty_lesson")
        .take(8)
        .enumerate()
    {
        if !f.section_id.is_empty() && !f.unit_id.is_empty() && !f.lesson_id.is_empty() {
            steps.push(GoalStep {
                id: format!("goal-fill-{idx}"),
                title: format!("为空课 `{}` 套用标准三步入门骨架", f.lesson_id),
                description: f.detail,
                kind: GoalStepKind::FillEmptyLessonWithPreset {
                    section_id: f.section_id,
                    unit_id: f.unit_id,
                    lesson_id: f.lesson_id,
                    preset_id: "intro-3step".to_string(),
                },
                selected: true,
            });
        }
    }

    GoalPlan {
        goal_text: if goal_text.trim().is_empty() {
            "全课自动化体检与骨架补齐".to_string()
        } else {
            goal_text.trim().to_string()
        },
        steps,
    }
}

/// Execute selected `GoalPlan` steps inside an isolated `CourseBundle` sandbox clone
/// and produce a structural Diff report for human confirmation before merging.
pub fn run_goal_in_sandbox(store: &CourseStore, plan: &GoalPlan) -> GoalSandboxPreview {
    let mut candidate = store.bundle.clone();
    let mut applied_steps = 0usize;

    for step in &plan.steps {
        if !step.selected {
            continue;
        }
        match &step.kind {
            GoalStepKind::SoftAutopilot => {
                let s = normalize_bundle_in_place(&mut candidate);
                if s.total_changes() > 0 {
                    applied_steps += 1;
                }
            }
            GoalStepKind::FillEmptyLessonWithPreset {
                section_id,
                unit_id,
                lesson_id,
                preset_id,
            } => {
                if let Some(lesson) = candidate
                    .sections
                    .iter_mut()
                    .find(|s| s.id == *section_id)
                    .and_then(|s| s.units.iter_mut().find(|u| u.id == *unit_id))
                    .and_then(|u| u.lessons.iter_mut().find(|l| l.id == *lesson_id))
                {
                    if apply_preset_to_lesson(lesson, preset_id) {
                        applied_steps += 1;
                    }
                }
            }
        }
    }

    let diff = turna_course_core::diff_bundles(&store.bundle, &candidate);
    let summary = format!(
        "沙箱预演完成（生效 {applied_steps} 步）：+{} 新增 / ~{} 修改 / -{} 删除",
        diff.added_count(),
        diff.modified_count(),
        diff.removed_count()
    );
    GoalSandboxPreview {
        candidate_bundle: candidate,
        diff,
        summary,
    }
}
