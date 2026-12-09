//! Proactive suggestion engine (P0 validate -> P1 empty lessons -> P2 listening/reading/resources -> P3 spiral/structure).
//!
//! Mirrors `tool/gui/src/backend/experience/proactive.py` & `suggestions/p0..p3`.

use turna_course_core::{audit_course, CourseStore, HealthSeverity, ProblemLevel};

use crate::context_bus::ContextBus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    P0,
    P1,
    P2,
    P3,
}

impl Priority {
    pub fn label(self) -> &'static str {
        match self {
            Priority::P0 => "P0 校验",
            Priority::P1 => "P1 空课",
            Priority::P2 => "P2 补全",
            Priority::P3 => "P3 优化",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestionAction {
    RunSoftAutopilot,
    ApplyPreset {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        preset_id: String,
    },
    JumpToNode {
        section_id: String,
        unit_id: Option<String>,
        lesson_id: Option<String>,
    },
    OpenResourcesTab,
    OpenWorkshop,
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    pub id: String,
    pub priority: Priority,
    pub title: String,
    pub why: String,
    pub preview_summary: String,
    pub action: SuggestionAction,
    pub section_id: String,
    pub unit_id: String,
    pub lesson_id: String,
}

/// Compute prioritized proactive suggestions from current store state, filtering out deferred items.
pub fn compute_proactive_suggestions(store: &CourseStore, bus: &ContextBus) -> Vec<Suggestion> {
    if !store.is_loaded() || bus.is_muted() {
        return Vec::new();
    }

    let mut out = Vec::new();

    // P0: Validation errors from last run
    let err_count = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .count();
    if err_count > 0 {
        let id = format!("p0:validate:{err_count}");
        if !bus.is_deferred(&id) {
            out.push(Suggestion {
                id,
                priority: Priority::P0,
                title: format!("存在 {err_count} 个校验错误，建议先规范化并修复"),
                why: "保存校验存在阻断错误，先运行 Soft Autopilot 清理常见空白/缺失 ID 并定位问题。".to_string(),
                preview_summary: "对当前课程运行安全规范化（补齐缺失 ID、去重引用、清理首尾空白），支持 Ctrl+Z 撤销。".to_string(),
                action: SuggestionAction::RunSoftAutopilot,
                section_id: String::new(),
                unit_id: String::new(),
                lesson_id: String::new(),
            });
        }
    }

    // Reuse read-only health audit for P1 / P2 / P3 signals
    let findings = audit_course(&store.bundle, 60);
    for f in findings {
        let (priority, action, preview) = match f.kind.as_str() {
            "empty_lesson" => (
                Priority::P1,
                SuggestionAction::ApplyPreset {
                    section_id: f.section_id.clone(),
                    unit_id: f.unit_id.clone(),
                    lesson_id: f.lesson_id.clone(),
                    preset_id: "intro-3step".to_string(),
                },
                format!("为「{}」套用「认识新词·混合」预设骨架（保留原 ID，支持 Ctrl+Z 撤销）。", f.title),
            ),
            "reading_empty" | "listening_audio_gap" | "listening_transcript_gap" | "read_aloud_empty_target" => (
                Priority::P2,
                SuggestionAction::JumpToNode {
                    section_id: f.section_id.clone(),
                    unit_id: if f.unit_id.is_empty() { None } else { Some(f.unit_id.clone()) },
                    lesson_id: if f.lesson_id.is_empty() { None } else { Some(f.lesson_id.clone()) },
                },
                format!("定位到对应节点以补齐缺失内容：{}", f.title),
            ),
            "duplicate_term" | "term_conflict" => (
                Priority::P2,
                SuggestionAction::OpenResourcesTab,
                "前往语言资源库核对并合并重复或冲突词条。".to_string(),
            ),
            "prereq_cycle" | "prereq_invalid" => (
                Priority::P0,
                SuggestionAction::JumpToNode {
                    section_id: f.section_id.clone(),
                    unit_id: if f.unit_id.is_empty() { None } else { Some(f.unit_id.clone()) },
                    lesson_id: if f.lesson_id.is_empty() { None } else { Some(f.lesson_id.clone()) },
                },
                format!("定位到前置依赖异常节点以解除环路/悬空引用：{}", f.title),
            ),
            _ => {
                let pri = if f.severity == HealthSeverity::Warning {
                    Priority::P3
                } else {
                    Priority::P3
                };
                (
                    pri,
                    if !f.section_id.is_empty() {
                        SuggestionAction::JumpToNode {
                            section_id: f.section_id.clone(),
                            unit_id: if f.unit_id.is_empty() { None } else { Some(f.unit_id.clone()) },
                            lesson_id: if f.lesson_id.is_empty() { None } else { Some(f.lesson_id.clone()) },
                        }
                    } else {
                        SuggestionAction::OpenWorkshop
                    },
                    format!("查看并优化：{}", f.title),
                )
            }
        };

        if bus.is_deferred(&f.finding_id) {
            continue;
        }
        out.push(Suggestion {
            id: f.finding_id,
            priority,
            title: f.title,
            why: f.detail,
            preview_summary: preview,
            action,
            section_id: f.section_id,
            unit_id: f.unit_id,
            lesson_id: f.lesson_id,
        });
    }

    // P2: Soft Autopilot hygiene preview count
    let soft_preview = crate::autopilot::preview_soft_autopilot(&store.bundle);
    if soft_preview.total_changes() > 0 && !bus.is_deferred("p2-soft-hygiene") {
        out.push(Suggestion {
            id: "p2-soft-hygiene".to_string(),
            priority: Priority::P2,
            title: format!("发现 {} 处可自动规范化的卫生项", soft_preview.total_changes()),
            why: soft_preview.human_summary(),
            preview_summary: "点击预览后一键应用（支持 Ctrl+Z 撤销）".to_string(),
            action: SuggestionAction::RunSoftAutopilot,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    // P2: needs_review vocab count
    let needs_review_cnt = store
        .bundle
        .vocab
        .iter()
        .filter(|v| {
            v.tags
                .iter()
                .any(|t| t.eq_ignore_ascii_case("needs-review") || t.eq_ignore_ascii_case("needs_review"))
        })
        .count();
    if needs_review_cnt > 0 && !bus.is_deferred("p2-needs-review-vocab") {
        out.push(Suggestion {
            id: "p2-needs-review-vocab".to_string(),
            priority: Priority::P2,
            title: format!("{needs_review_cnt} 条词汇标记为 needs-review"),
            why: "这些词条需要人工审校或补全释义与标签。".to_string(),
            preview_summary: "打开语言资源库查看".to_string(),
            action: SuggestionAction::OpenResourcesTab,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    out.truncate(30);
    out
}
