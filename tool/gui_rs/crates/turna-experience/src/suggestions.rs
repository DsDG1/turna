//! Proactive suggestion engine (all P0–P3 collectors dispatching real Experience OS skills).
//!
//! Mirrors the retired Python editor & `suggestions/p0..p3`.

use std::collections::HashSet;

use turna_course_core::{audit_course, CourseStore, HealthFinding, HealthSeverity, ProblemLevel};

use crate::context_bus::{BundleAnalysisCache, ContextBus, FocusSnapshot, SuggestionCacheKey};
use crate::policy::PolicyEngine;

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
    // ── Real skill dispatch actions (Full Parity) ──
    /// P1: AI-fill an empty lesson (`lesson.fill_empty`).
    FillEmptyLessonAi {
        section_id: String,
        unit_id: String,
        lesson_id: String,
    },
    /// P2: Batch-fill `[待补]` and `needs-review` resource stubs across all 3 resource tables (`resource.fill_stubs_batch`).
    FillResourceStubs,
    /// P2 (surface-aware): Batch-polish multi-selected resources (`resource.batch_polish`).
    BatchPolishResources,
    /// P2: AI-fill listening audio/transcript gaps in a section (`listening.fill_gaps`).
    FillListeningGaps {
        section_id: String,
    },
    /// P3: AI-generate a graded reading passage + comprehension items (`reading.passages_gen`).
    GenerateReadingPassage {
        section_id: String,
        unit_id: String,
        lesson_id: String,
    },
    /// P3: AI-weave spiral vocabulary reinforcement items in a unit (`unit.spiral_vocab`).
    SpiralVocabUnit {
        section_id: String,
        unit_id: String,
    },
    /// P3: Rebalance a lesson whose interaction types are monotonic (`lesson.balance`).
    BalanceLesson {
        section_id: String,
        unit_id: String,
        lesson_id: String,
    },
    /// P3: Contextual AI edit for the currently focused tree node (`section.edit` / `unit.edit` / `lesson.edit`).
    EditFocusedNode {
        kind: String,
        node_id: String,
    },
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

/// Optional contextual signals from Workshop / Resources views & AI configuration for richer suggestions.
#[derive(Debug, Clone)]
pub struct SuggestionContext {
    pub workshop_unfinished_drafts: usize,
    pub workshop_attachments: usize,
    pub workshop_image_attachments: usize,
    pub selected_resource_count: usize,
    /// Whether an AI provider key (or local Ollama) is configured.
    /// Defaults to `true`; when `false`, P1 `empty_lesson` falls back to `ApplyPreset`.
    pub ai_configured: bool,
}

impl Default for SuggestionContext {
    fn default() -> Self {
        Self {
            workshop_unfinished_drafts: 0,
            workshop_attachments: 0,
            workshop_image_attachments: 0,
            selected_resource_count: 0,
            ai_configured: true,
        }
    }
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

/// Compute all P0–P3 suggestion collectors respecting PolicyEngine effective flags & DeferStore.
/// Reuses `bus.precog`'s revision-keyed `BundleAnalysisCache` and unfiltered suggestion cache
/// when up to date, falling back to a single unified pass when stale.
pub fn compute_proactive_suggestions_with_ctx(
    store: &CourseStore,
    bus: &ContextBus,
    policy: &PolicyEngine,
    ctx: &SuggestionContext,
) -> Vec<Suggestion> {
    let eff = policy.effective_flags();
    if !store.is_loaded() || bus.is_muted() || eff.is_observer || !eff.proactive_suggestions {
        return Vec::new();
    }

    let err_count = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .count();

    // Fast path 1: O(30) filter from cached unfiltered suggestions on ContextBus/PrecogCache
    if let Some(cached) =
        bus.precog
            .get_cached_suggestions(store, err_count, &bus.focus, ctx, eff.allow_ocr_skill)
    {
        if !bus.has_deferred_entries() {
            return cached.suggestions.clone();
        }
        if !cached.was_truncated {
            return cached
                .suggestions
                .iter()
                .filter(|s| !bus.is_deferred(&s.id))
                .cloned()
                .collect();
        }
    }

    // Fast path 2: reuse revision-matched `BundleAnalysisCache` from `bus.precog`
    if bus.precog.matches_store(store) {
        if let Some(analysis) = bus.precog.analysis() {
            let owned_audit;
            let findings = match analysis.audit_findings.as_deref() {
                Some(f) => f,
                None => {
                    owned_audit = audit_course(&store.bundle, 60);
                    &owned_audit
                }
            };
            return collect_suggestions_from_analysis(
                analysis,
                findings,
                err_count,
                &bus.focus,
                ctx,
                eff.allow_ocr_skill,
                Some(bus),
            )
            .0;
        }
    }

    // Fallback: single unified pass (eliminates the previous 6-pass rescanning)
    let analysis = BundleAnalysisCache::compute(&store.bundle, true);
    let findings = analysis.audit_findings.as_deref().unwrap_or(&[]);
    collect_suggestions_from_analysis(
        &analysis,
        findings,
        err_count,
        &bus.focus,
        ctx,
        eff.allow_ocr_skill,
        Some(bus),
    )
    .0
}

fn collect_suggestions_from_analysis(
    analysis: &BundleAnalysisCache,
    findings: &[HealthFinding],
    err_count: usize,
    focus: &FocusSnapshot,
    ctx: &SuggestionContext,
    allow_ocr_skill: bool,
    defer_bus: Option<&ContextBus>,
) -> (Vec<Suggestion>, bool) {
    let is_deferred = |id: &str| defer_bus.is_some_and(|b| b.is_deferred(id));
    let mut out = Vec::new();

    // 1. P0: Validation errors -> route to `validate.open_and_fix` (NOT Soft Autopilot)
    if err_count > 0 {
        let id = format!("p0:validate:{err_count}");
        if !is_deferred(&id) {
            out.push(Suggestion {
                id,
                priority: Priority::P0,
                title: format!("存在 {err_count} 个阻断校验错误，建议立即定位并修复"),
                why: "保存校验存在阻断错误，将打开校验面板并准备 AI 批量修复或手动修正。"
                    .to_string(),
                preview_summary: "打开校验面板并进入 `validate.open_and_fix` 修复流程。"
                    .to_string(),
                action: SuggestionAction::OpenValidationAndFix,
                section_id: String::new(),
                unit_id: String::new(),
                lesson_id: String::new(),
            });
        }
    }

    // 2-5. Reuse cached read-only health audit for P0 prereq / P1 empty / P2 listening & conflicts / P3 reading & spiral
    let mut listening_gap_count = 0usize;
    let mut first_listening_sec = String::new();
    let mut first_listening_unit = String::new();
    let mut first_listening_lesson = String::new();

    for f in findings {
        if matches!(
            f.kind.as_str(),
            "listening_audio_gap" | "listening_transcript_gap" | "listening_empty_phase"
        ) {
            listening_gap_count += 1;
            if first_listening_sec.is_empty() {
                first_listening_sec = f.section_id.clone();
                first_listening_unit = f.unit_id.clone();
                first_listening_lesson = f.lesson_id.clone();
            }
            continue;
        }

        if is_deferred(&f.finding_id) {
            continue;
        }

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
            "empty_lesson" => {
                if ctx.ai_configured {
                    (
                        Priority::P1,
                        SuggestionAction::FillEmptyLessonAi {
                            section_id: f.section_id.clone(),
                            unit_id: f.unit_id.clone(),
                            lesson_id: f.lesson_id.clone(),
                        },
                        format!(
                            "调用 AI（lesson.fill_empty）为「{}」生成完整教学题项（保留原 ID，支持 Ctrl+Z 撤销；无 AI 时可降级套用预设骨架）。",
                            f.title
                        ),
                    )
                } else {
                    (
                        Priority::P1,
                        SuggestionAction::ApplyPreset {
                            section_id: f.section_id.clone(),
                            unit_id: f.unit_id.clone(),
                            lesson_id: f.lesson_id.clone(),
                            preset_id: "intro-3step".to_string(),
                        },
                        format!(
                            "未配置 AI Key：为「{}」降级套用「认识新词·混合」预设骨架（保留原 ID，支持 Ctrl+Z 撤销）。",
                            f.title
                        ),
                    )
                }
            }
            "reading_empty" => (
                Priority::P3,
                SuggestionAction::GenerateReadingPassage {
                    section_id: f.section_id.clone(),
                    unit_id: f.unit_id.clone(),
                    lesson_id: f.lesson_id.clone(),
                },
                format!(
                    "调用 AI（reading.passages_gen）为阅读课「{}」生成分级短文与配套理解题。",
                    f.title
                ),
            ),
            "spiral_gap" => (
                Priority::P3,
                SuggestionAction::SpiralVocabUnit {
                    section_id: f.section_id.clone(),
                    unit_id: f.unit_id.clone(),
                },
                format!(
                    "调用 AI（unit.spiral_vocab）为单元「{}」补充未复现词汇的螺旋练习题。",
                    f.title
                ),
            ),
            "read_aloud_empty_target" => (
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
                format!("定位到对应节点以补齐跟读目标句：{}", f.title),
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

        out.push(Suggestion {
            id: f.finding_id.clone(),
            priority,
            title: f.title.clone(),
            why: f.detail.clone(),
            preview_summary: preview,
            action,
            section_id: f.section_id.clone(),
            unit_id: f.unit_id.clone(),
            lesson_id: f.lesson_id.clone(),
        });
    }

    // P2: Aggregated listening gaps -> dispatch `FillListeningGaps { section_id }`
    if listening_gap_count > 0 && !is_deferred("p2-listening") {
        out.push(Suggestion {
            id: "p2-listening".to_string(),
            priority: Priority::P2,
            title: format!("发现 {listening_gap_count} 处听力缺口，建议 AI 补齐听力音频配置与文本"),
            why: "部分听力阶段缺少 audioAsset、transcript 或听力题项。".to_string(),
            preview_summary: "运行 `listening.fill_gaps` 生成自然听力文本与配置（需预览确认）。"
                .to_string(),
            action: SuggestionAction::FillListeningGaps {
                section_id: first_listening_sec.clone(),
            },
            section_id: first_listening_sec,
            unit_id: first_listening_unit,
            lesson_id: first_listening_lesson,
        });
    }

    // 6. P1: Workshop unfinished draft waiting to import
    if ctx.workshop_unfinished_drafts > 0 && !is_deferred("p1-workshop-unfinished") {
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

    // 7. P2: Workshop attachments & image attachments ready for local OCR
    if ctx.workshop_attachments > 0 && !is_deferred("p2-attachments") {
        out.push(Suggestion {
            id: "p2-attachments".to_string(),
            priority: Priority::P2,
            title: format!(
                "工坊已有 {} 个附件可用于生成或参考",
                ctx.workshop_attachments
            ),
            why: "在 AI 课程工坊中可直接基于已导入附件执行有依据生成（grounded_fill）。"
                .to_string(),
            preview_summary: "打开 AI 课程工坊查看附件并生成课程内容".to_string(),
            action: SuggestionAction::OpenWorkshop,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }
    if ctx.workshop_image_attachments > 0 && allow_ocr_skill && !is_deferred("p2-workshop-ocr") {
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

    // 8. P2: Soft Autopilot hygiene preview count (reused from BundleAnalysisCache)
    if analysis.soft_preview.total_changes() > 0 && !is_deferred("p2-soft-hygiene") {
        out.push(Suggestion {
            id: "p2-soft-hygiene".to_string(),
            priority: Priority::P2,
            title: format!(
                "发现 {} 处可自动规范化的卫生项",
                analysis.soft_preview.total_changes()
            ),
            why: analysis.soft_preview.human_summary(),
            preview_summary: "点击预览逐字段差异并一键应用（支持 Ctrl+Z 撤销）".to_string(),
            action: SuggestionAction::RunSoftAutopilot,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    // 9. P2 `p2-hygiene`: reused resource stub counts across all 3 resource tables
    if analysis.resource_stub_count > 0 && !is_deferred("p2-hygiene") {
        let ph_cnt = analysis.placeholder_count;
        let nr_cnt = analysis.needs_review_count;
        let mut bits = Vec::new();
        if ph_cnt > 0 {
            bits.push(format!("{ph_cnt} 待补"));
        }
        if nr_cnt > 0 {
            bits.push(format!("{nr_cnt} needs-review"));
        }
        out.push(Suggestion {
            id: "p2-hygiene".to_string(),
            priority: Priority::P2,
            title: format!(
                "清理全课资源：{}（共 {} 条）",
                bits.join(" / "),
                analysis.resource_stub_count
            ),
            why: "词汇、表达与语法表中存在 `[待补]` 占位或 `needs-review` 标记，建议批量补全并自动清理标签。"
                .to_string(),
            preview_summary: "运行 `resource.fill_stubs_batch` 批量补全释义/读音/词性并清除待审标签。"
                .to_string(),
            action: SuggestionAction::FillResourceStubs,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    // 10. P2 `p2-multi-resource` (surface-aware): dispatch `BatchPolishResources` when on Resources surface
    let on_resources_surface =
        focus.surface.is_empty() || focus.surface.eq_ignore_ascii_case("resources");
    if ctx.selected_resource_count >= 2 && on_resources_surface && !is_deferred("p2-multi-resource")
    {
        out.push(Suggestion {
            id: "p2-multi-resource".to_string(),
            priority: Priority::P2,
            title: format!(
                "已多选 {} 条资源，可运行 AI 批量润色",
                ctx.selected_resource_count
            ),
            why: "支持对选中的词汇/表达/语法点按闭集字段白名单一键润色并可单步撤销。".to_string(),
            preview_summary: "运行 `resource.batch_polish` 批量润色选中词条。".to_string(),
            action: SuggestionAction::BatchPolishResources,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    // 11. P2: low-quality (<0.70) sections -> Quality Campaign (reused from BundleAnalysisCache)
    if !analysis.low_quality_section_ids.is_empty() && !is_deferred("p2-low-quality-campaign") {
        out.push(Suggestion {
            id: "p2-low-quality-campaign".to_string(),
            priority: Priority::P2,
            title: format!(
                "{} 个章节质量均分低于 70%，建议发起质量专项战役",
                analysis.low_quality_section_ids.len()
            ),
            why: format!("涉及章节：{}", analysis.low_quality_section_ids.join(", ")),
            preview_summary: "打开质量专项战役（按 6 维评分治理最差章节）".to_string(),
            action: SuggestionAction::OpenQualityCampaign,
            section_id: analysis
                .low_quality_section_ids
                .first()
                .cloned()
                .unwrap_or_default(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    // 12. P3: Monotonic-interaction-type lessons -> `lesson.balance` (reused from BundleAnalysisCache)
    if let Some((sid, uid, lid, lname)) = analysis.first_imbalanced_lesson.as_ref() {
        if !is_deferred("p3-lesson-balance") {
            out.push(Suggestion {
                id: "p3-lesson-balance".to_string(),
                priority: Priority::P3,
                title: format!(
                    "{} 节课时题型单一，建议调整配比（首节：{}）",
                    analysis.imbalanced_lesson_count, lname
                ),
                why: "连续使用单一互动题型会降低学习节奏变化，建议通过 `lesson.balance` 均衡题型。"
                    .to_string(),
                preview_summary:
                    "调用 AI 调整当前课时的互动题型配比（支持 PreviewHost 确认与撤销）。"
                        .to_string(),
                action: SuggestionAction::BalanceLesson {
                    section_id: sid.clone(),
                    unit_id: uid.clone(),
                    lesson_id: lid.clone(),
                },
                section_id: sid.clone(),
                unit_id: uid.clone(),
                lesson_id: lid.clone(),
            });
        }
    }

    // 13. P3: Missing / invalid / conflicting POS tags (reused from BundleAnalysisCache)
    if analysis.pos_issue_count > 0 && !is_deferred("p3-pos-alignment") {
        out.push(Suggestion {
            id: "p3-pos-alignment".to_string(),
            priority: Priority::P3,
            title: format!(
                "{} 条词汇缺失、非法或含标签冲突词性",
                analysis.pos_issue_count
            ),
            why: "补齐并统一规范 POS 词性可提升练习题干扰项与语法关联质量。".to_string(),
            preview_summary: "运行 `/pos` 查看词性对齐建议或批量 AI 对齐".to_string(),
            action: SuggestionAction::OpenPosReview,
            section_id: String::new(),
            unit_id: String::new(),
            lesson_id: String::new(),
        });
    }

    // 14. P3 `p3-context-edit`: contextual focus AI edit suggestion for selected tree node
    let focused_target = if let Some(ref lid) = focus.lesson_id {
        if !lid.trim().is_empty() {
            Some(("lesson", "课时", lid.clone()))
        } else {
            None
        }
    } else if let Some(ref uid) = focus.unit_id {
        if !uid.trim().is_empty() {
            Some(("unit", "单元", uid.clone()))
        } else {
            None
        }
    } else if let Some(ref sid) = focus.section_id {
        if !sid.trim().is_empty() {
            Some(("section", "章节", sid.clone()))
        } else {
            None
        }
    } else {
        None
    };

    if let Some((kind, label, node_id)) = focused_target {
        if !is_deferred("p3-context-edit") {
            out.push(Suggestion {
                id: "p3-context-edit".to_string(),
                priority: Priority::P3,
                title: format!("AI 局部编辑当前{label} `{node_id}`"),
                why: format!("针对当前焦点{label}发起自然语言精修，保留原有 ID 并支持预览与撤销。"),
                preview_summary: format!("打开 `{kind}.edit` 对当前焦点节点进行局部改写。"),
                action: SuggestionAction::EditFocusedNode {
                    kind: kind.to_string(),
                    node_id,
                },
                section_id: focus.section_id.clone().unwrap_or_default(),
                unit_id: focus.unit_id.clone().unwrap_or_default(),
                lesson_id: focus.lesson_id.clone().unwrap_or_default(),
            });
        }
    }

    out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    let was_truncated = out.len() > 30;
    out.truncate(30);
    (out, was_truncated)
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

/// Compute both the full active suggestion ID set (for `purge_resolved`) AND the filtered
/// non-deferred suggestions using `bus.precog`'s revision-keyed `BundleAnalysisCache` and
/// unfiltered suggestion cache. On same-revision refreshes (or defer/mute changes), runs in O(30).
pub fn compute_suggestions_and_active_ids(
    store: &CourseStore,
    bus: &mut ContextBus,
    policy: &PolicyEngine,
    ctx: &SuggestionContext,
) -> Vec<Suggestion> {
    let eff = policy.effective_flags();
    if !store.is_loaded() || eff.is_observer || !eff.proactive_suggestions {
        if bus.has_deferred_entries() {
            bus.purge_resolved(&HashSet::new());
        }
        return Vec::new();
    }

    let err_count = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .count();

    let cache_hit = bus
        .precog
        .get_cached_suggestions(store, err_count, &bus.focus, ctx, eff.allow_ocr_skill)
        .is_some();

    if !cache_hit {
        let key = SuggestionCacheKey::from_inputs(
            store.revision(),
            store.problems_revision(),
            err_count,
            &bus.focus,
            ctx,
            eff.allow_ocr_skill,
        );
        let (all, was_truncated) = {
            let analysis = bus.precog.ensure_store_analysis(store);
            let findings = analysis.audit_findings.as_deref().unwrap_or(&[]);
            collect_suggestions_from_analysis(
                analysis,
                findings,
                err_count,
                &bus.focus,
                ctx,
                eff.allow_ocr_skill,
                None,
            )
        };
        bus.precog.set_cached_suggestions(key, all, was_truncated);
    }

    bus.purge_resolved_from_cached_suggestions();

    let all = bus.precog.cached_suggestions_slice();
    if !bus.has_deferred_entries() {
        all.to_vec()
    } else {
        all.iter()
            .filter(|s| !bus.is_deferred(&s.id))
            .cloned()
            .collect()
    }
}
