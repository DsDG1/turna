//! Proactive suggestion engine (all 9 P0-P3 collectors).
//!
//! Mirrors `tool/gui/src/backend/experience/proactive.py` & `suggestions/p0..p3`.

use std::collections::HashSet;

use turna_course_core::{
    audit_course, compute_section_quality_mean, CourseStore, HealthSeverity, ProblemLevel,
};

use crate::context_bus::ContextBus;
use crate::policy::{ExperienceMode, PolicyEngine};
use crate::skills::run_pos_skill;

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
    /// Open Validation panel and start AI fix flow (for P0 validation errors).
    OpenValidationAndFix,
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
    OpenQualityCampaign,
    RunOcrWorkshop,
    OpenPosReview,
    OpenTermConflicts,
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

/// Optional contextual signals from Workshop / Resources views for richer suggestions.
#[derive(Debug, Clone, Default)]
pub struct SuggestionContext {
    pub workshop_unfinished_drafts: usize,
    pub workshop_image_attachments: usize,
    pub selected_resource_count: usize,
}

/// Compute prioritized proactive suggestions from current store state (default Copilot policy).
pub fn compute_proactive_suggestions(store: &CourseStore, bus: &ContextBus) -> Vec<Suggestion> {
    let default_policy = PolicyEngine::default();
    compute_proactive_suggestions_with_ctx(
        store,
        bus,
        &default_policy,
        &SuggestionContext::default(),
    )
}

/// Compute all 9 P0–P3 suggestion collectors respecting PolicyEngine mode/flags & DeferStore.
pub fn compute_proactive_suggestions_with_ctx(
    store: &CourseStore,
    bus: &ContextBus,
    policy: &PolicyEngine,
    ctx: &SuggestionContext,
) -> Vec<Suggestion> {
    if !store.is_loaded()
        || bus.is_muted()
        || policy.config.mode == ExperienceMode::Observer
        || !policy.config.flags.proactive_suggestions
    {
        return Vec::new();
    }

    let mut out = Vec::new();

    // 1. P0: Validation errors -> route to `validate.open_and_fix` (NOT Soft Autopilot)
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
                title: format!("存在 {err_count} 个阻断校验错误，建议立即定位并修复"),
                why: "保存校验存在阻断错误，将打开校验面板并准备 AI 批量修复或手动修正。".to_string(),
                preview_summary: "打开校验面板并进入 `validate.open_and_fix` 修复流程。".to_string(),
                action: SuggestionAction::OpenValidationAndFix,
                section_id: String::new(),
                unit_id: String::new(),
                lesson_id: String::new(),
            });
        }
    }

    // 2-5. Reuse read-only health audit for P0 prereq / P1 empty / P2 gaps & conflicts / P3 spiral & balance
    let findings = audit_course(&store.bundle, 60);
    for f in findings {
        let (priority, action, preview) = match f.kind.as_str() {
            "prereq_cycle" | "prereq_invalid" => (
                Priority::P0,
                SuggestionAction::JumpToNode {
                    section_id: f.section_id.clone(),
                    unit_id: if f.unit_id.is_empty() {
                        None
                    } else {
                        Some(f.unit_id.clone())
                    },
                    lesson_id: if f.lesson_id.is_empty() {
                        None
                    } else {
                        Some(f.lesson_id.clone())
                    },
                },
                format!("定位到前置依赖异常节点以解除环路/悬空引用：{}", f.title),
            ),
            "empty_lesson" => (
                Priority::P1,
                SuggestionAction::ApplyPreset {
                    section_id: f.section_id.clone(),
                    unit_id: f.unit_id.clone(),
                    lesson_id: f.lesson_id.clone(),
                    preset_id: "intro-3step".to_string(),
                },
                format!(
                    "为「{}」套用「认识新词·混合」预设骨架（保留原 ID，支持 Ctrl+Z 撤销）。",
                    f.title
                ),
            ),
            "reading_empty"
            | "listening_audio_gap"
            | "listening_transcript_gap"
            | "read_aloud_empty_target" => (
                Priority::P2,
                SuggestionAction::JumpToNode {
                    section_id: f.section_id.clone(),
                    unit_id: if f.unit_id.is_empty() {
                        None
                    } else {
                        Some(f.unit_id.clone())
                    },
                    lesson_id: if f.lesson_id.is_empty() {
                        None
                    } else {
                        Some(f.lesson_id.clone())
                    },
                },
                format!("定位到对应节点以补齐缺失内容：{}", f.title),
            ),
            "term_conflict" => (
                Priority::P2,
                SuggestionAction::OpenTermConflicts,
                "打开同词异译仲裁清单，合并或消歧冲突词条。".to_string(),
            ),
            "duplicate_term" => (
                Priority::P2,
                SuggestionAction::OpenResourcesTab,
                "前往语言资源库核对并合并重复词条。".to_string(),
            ),
            _ => {
                // Fixed: Warning maps to P2, Info maps to P3
                let pri = match f.severity {
                    HealthSeverity::Error => Priority::P1,
                    HealthSeverity::Warning => Priority::P2,
                    HealthSeverity::Info => Priority::P3,
                };
                (
                    pri,
                    if !f.section_id.is_empty() {
                        SuggestionAction::JumpToNode {
                            section_id: f.section_id.clone(),
                            unit_id: if f.unit_id.is_empty() {
                                None
                            } else {
                                Some(f.unit_id.clone())
                            },
                            lesson_id: if f.lesson_id.is_empty() {
                                None
                            } else {
                                Some(f.lesson_id.clone())
                            },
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

    // 6. P1: Workshop unfinished draft waiting to import
    if ctx.workshop_unfinished_drafts > 0 && !bus.is_deferred("p1-workshop-unfinished") {
        out.push(Suggestion {
            id: "p1-workshop-unfinished".to_string(),
            priority: Priority::P1,
            title: format!(
                "AI 工坊有 {} 份未导入草稿等待入库",
                ctx.workshop_unfinished_drafts
            ),
            why: "教材工坊已完成章节生成草稿但尚未合并进当前课程。".to_string(),
            preview_summary: "切换至 AI 课程工坊查看草稿并导入".to_string(),
            action: SuggestionAction::OpenWorkshop,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    // 7. P2: Workshop image attachments ready for local OCR
    if ctx.workshop_image_attachments > 0
        && policy.config.flags.allow_ocr_skill
        && !bus.is_deferred("p2-workshop-ocr")
    {
        out.push(Suggestion {
            id: "p2-workshop-ocr".to_string(),
            priority: Priority::P2,
            title: format!(
                "工坊检测到 {} 张图片附件，可运行离线 OCR 提取文本",
                ctx.workshop_image_attachments
            ),
            why: "本地 Tesseract OCR 可将扫描教材页转为可编辑文本，不上传原文。".to_string(),
            preview_summary: "执行本地 OCR 并将识别结果回流至工坊".to_string(),
            action: SuggestionAction::RunOcrWorkshop,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    // 8. P2: Soft Autopilot hygiene preview count
    let soft_preview = crate::autopilot::preview_soft_autopilot(&store.bundle);
    if soft_preview.total_changes() > 0 && !bus.is_deferred("p2-soft-hygiene") {
        out.push(Suggestion {
            id: "p2-soft-hygiene".to_string(),
            priority: Priority::P2,
            title: format!(
                "发现 {} 处可自动规范化的卫生项",
                soft_preview.total_changes()
            ),
            why: soft_preview.human_summary(),
            preview_summary: "点击预览逐字段差异并一键应用（支持 Ctrl+Z 撤销）".to_string(),
            action: SuggestionAction::RunSoftAutopilot,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    // 9. P2: needs-review vocab, missing POS, multi-select resources, & low-quality (<0.70) sections
    let needs_review_cnt = store
        .bundle
        .vocab
        .iter()
        .filter(|v| {
            v.tags.iter().any(|t| {
                t.eq_ignore_ascii_case("needs-review") || t.eq_ignore_ascii_case("needs_review")
            })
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

    let pos_gaps = run_pos_skill(&store.bundle);
    if !pos_gaps.is_empty() && !bus.is_deferred("p3-pos-alignment") {
        out.push(Suggestion {
            id: "p3-pos-alignment".to_string(),
            priority: Priority::P3,
            title: format!("{} 条词汇缺失或含非规范词性标签", pos_gaps.len()),
            why: "补齐规范 POS 词性可提升练习题干扰项与语法关联质量。".to_string(),
            preview_summary: "运行 `/pos` 查看词性对齐建议".to_string(),
            action: SuggestionAction::OpenPosReview,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    if ctx.selected_resource_count >= 2 && !bus.is_deferred("p3-multi-resource-polish") {
        out.push(Suggestion {
            id: "p3-multi-resource-polish".to_string(),
            priority: Priority::P3,
            title: format!("已多选 {} 条资源，可批量规范化或润色", ctx.selected_resource_count),
            why: "支持对选中的词汇/表达一键清理格式或批量审校。".to_string(),
            preview_summary: "运行安全卫生规范化".to_string(),
            action: SuggestionAction::RunSoftAutopilot,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    let low_quality_secs: Vec<&str> = store
        .bundle
        .sections
        .iter()
        .filter(|s| {
            let mean = compute_section_quality_mean(s, &store.bundle.vocab);
            mean > 0.0 && mean < 0.70
        })
        .map(|s| s.id.as_str())
        .collect();
    if !low_quality_secs.is_empty() && !bus.is_deferred("p2-low-quality-campaign") {
        out.push(Suggestion {
            id: "p2-low-quality-campaign".to_string(),
            priority: Priority::P2,
            title: format!("{} 个章节质量均分低于 70%，建议发起质量专项战役", low_quality_secs.len()),
            why: format!("涉及章节：{}", low_quality_secs.join(", ")),
            preview_summary: "打开质量专项战役（按 6 维评分治理最差章节）".to_string(),
            action: SuggestionAction::OpenQualityCampaign,
            section_id: low_quality_secs.first().copied().unwrap_or("").to_string(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    out.truncate(30);
    out
}

/// Collect active suggestion IDs (ignoring defer state) so `ContextBus::purge_resolved` can
/// drop stale deferred entries once the author fixes them.
pub fn active_suggestion_id_set(
    store: &CourseStore,
    policy: &PolicyEngine,
    ctx: &SuggestionContext,
) -> HashSet<String> {
    let empty_bus = ContextBus::default();
    compute_proactive_suggestions_with_ctx(store, &empty_bus, policy, ctx)
        .into_iter()
        .map(|s| s.id)
        .collect()
}
