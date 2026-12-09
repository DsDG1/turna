//! 6-dimension content quality scoring, real JSON Schema constraint, two-stage Refine Pipeline,
//! and real `NativeCourseValidator` validate-and-retry loop.
//!
//! Mirrors `tool/gui/src/backend/content_quality.py`, `ai_pipeline.py`, `ai_phased.py`,
//! and `backend/ai/validate_loop.py`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use turna_course_core::{
    iter_lesson_interactions, write_files_to_dir, CourseBundle, CourseIndex, CourseValidator,
    NativeCourseValidator, ProblemLevel, Section, SectionShell,
};

use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage};

/// JSON Schema object passed to OpenAI-compatible `response_format: json_schema`
/// (client automatically falls back to `json_object` on HTTP 400).
pub fn section_json_schema() -> Value {
    json!({
        "name": "turna_section",
        "strict": false,
        "schema": {
            "type": "object",
            "required": ["id", "name", "units"],
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "description": { "type": "string" },
                "level": { "type": "string" },
                "units": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["id", "name", "lessons"],
                        "properties": {
                            "id": { "type": "string" },
                            "name": { "type": "string" },
                            "description": { "type": "string" },
                            "lessons": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "required": ["id", "name", "template", "content"],
                                    "properties": {
                                        "id": { "type": "string" },
                                        "name": { "type": "string" },
                                        "template": { "type": "string" },
                                        "content": { "type": "object" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityDimensionScore {
    pub dimension: String,
    pub label: String,
    pub score: f32,
    pub fix_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityReport {
    pub mean: f32,
    pub lesson_count: usize,
    pub empty_lessons: usize,
    pub unique_interaction_types: usize,
    pub dimensions: Vec<QualityDimensionScore>,
    pub notes: Vec<String>,
}

/// 6-dimension deterministic pedagogical quality scorer (0.0 ..= 1.0):
/// 1. `coverage`: non-empty lesson coverage
/// 2. `balance`: interaction type diversity & balance
/// 3. `distractor`: multiple-choice distractor count & uniqueness
/// 4. `level_fit`: per-lesson item density appropriateness
/// 5. `audio_ready`: listening audio/transcript readiness
/// 6. `resource_hygiene`: non-empty IDs & required prompt fields
pub fn score_section_quality(section: &Section) -> QualityReport {
    let mut lesson_count = 0usize;
    let mut empty_lessons = 0usize;
    let mut total_items = 0usize;
    let mut rts = HashSet::new();
    let mut notes = Vec::new();

    let mut mcq_total = 0usize;
    let mut mcq_good = 0usize;
    let mut listening_total = 0usize;
    let mut listening_ready = 0usize;
    let mut hygiene_total = 0usize;
    let mut hygiene_ok = 0usize;

    for u in &section.units {
        for l in &u.lessons {
            lesson_count += 1;
            if l.is_empty() {
                empty_lessons += 1;
            }
            let items = iter_lesson_interactions(l);
            total_items += l.item_count();
            for rt in l.collect_interaction_types() {
                rts.insert(rt);
            }
            if let Some(phases) = l.content.get("listeningPhases").and_then(Value::as_array) {
                for ph in phases {
                    listening_total += 1;
                    let has_audio = ph
                        .get("audioAsset")
                        .and_then(Value::as_str)
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false);
                    let has_tr = ph
                        .get("transcript")
                        .and_then(Value::as_str)
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false);
                    if has_audio && has_tr {
                        listening_ready += 1;
                    }
                }
            }
            for it in items {
                hygiene_total += 1;
                let has_rt = it.get("runtimeType").and_then(Value::as_str).is_some();
                if has_rt {
                    hygiene_ok += 1;
                }
                let rt = it.get("runtimeType").and_then(Value::as_str).unwrap_or("");
                if matches!(rt, "multipleChoice" | "listenAndPick" | "readingMcq") {
                    mcq_total += 1;
                    if let Some(opts) = it.get("options").and_then(Value::as_array) {
                        let uniq: HashSet<&str> = opts
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .collect();
                        if opts.len() >= 3 && uniq.len() == opts.len() {
                            mcq_good += 1;
                        }
                    }
                }
            }
        }
    }

    if lesson_count == 0 {
        return QualityReport {
            mean: 0.0,
            lesson_count: 0,
            empty_lessons: 0,
            unique_interaction_types: 0,
            dimensions: Vec::new(),
            notes: vec!["章节没有课时".to_string()],
        };
    }

    let coverage = (lesson_count - empty_lessons) as f32 / lesson_count as f32;
    if empty_lessons > 0 {
        notes.push(format!("{empty_lessons} 节空课"));
    }

    let balance = (rts.len() as f32 / 4.0).min(1.0);
    if rts.len() < 3 {
        notes.push(format!("题型较单一（仅 {} 种）", rts.len()));
    }

    let distractor = if mcq_total == 0 {
        1.0
    } else {
        mcq_good as f32 / mcq_total as f32
    };
    if distractor < 0.85 {
        notes.push("部分选择题干扰项不足 3 个或存在重复选项".to_string());
    }

    let avg_items = total_items as f32 / lesson_count as f32;
    let level_fit = (avg_items / 5.0).min(1.0);
    if avg_items < 3.0 {
        notes.push(format!("平均每课仅 {avg_items:.1} 题，偏少"));
    }

    let audio_ready = if listening_total == 0 {
        1.0
    } else {
        listening_ready as f32 / listening_total as f32
    };
    if audio_ready < 1.0 {
        notes.push("部分听力阶段缺少 audioAsset 或 transcript".to_string());
    }

    let resource_hygiene = if hygiene_total == 0 {
        0.5
    } else {
        hygiene_ok as f32 / hygiene_total as f32
    };

    let dimensions = vec![
        QualityDimensionScore {
            dimension: "coverage".to_string(),
            label: "课时覆盖率".to_string(),
            score: coverage,
            fix_hint: (coverage < 1.0).then(|| "补全所有空课时的互动练习题".to_string()),
        },
        QualityDimensionScore {
            dimension: "balance".to_string(),
            label: "题型配比".to_string(),
            score: balance,
            fix_hint: (balance < 0.75)
                .then(|| "增加多种互动题型（如 fillBlank、reorderSentence、translateSentence）".to_string()),
        },
        QualityDimensionScore {
            dimension: "distractor".to_string(),
            label: "干扰项质量".to_string(),
            score: distractor,
            fix_hint: (distractor < 0.85)
                .then(|| "确保每道选择题有 3-4 个不重复、具有区分度的选项".to_string()),
        },
        QualityDimensionScore {
            dimension: "level_fit".to_string(),
            label: "密度适配".to_string(),
            score: level_fit,
            fix_hint: (level_fit < 0.7)
                .then(|| "将每课互动题量扩充至 4-6 题".to_string()),
        },
        QualityDimensionScore {
            dimension: "audio_ready".to_string(),
            label: "听力就绪度".to_string(),
            score: audio_ready,
            fix_hint: (audio_ready < 1.0)
                .then(|| "为所有听力阶段补齐 audioAsset 文件名与完整 transcript 原文".to_string()),
        },
        QualityDimensionScore {
            dimension: "resource_hygiene".to_string(),
            label: "规范健康度".to_string(),
            score: resource_hygiene,
            fix_hint: (resource_hygiene < 1.0)
                .then(|| "补全每道题缺失的 runtimeType 与必填字段".to_string()),
        },
    ];

    let mean = (coverage * 0.25
        + balance * 0.20
        + distractor * 0.15
        + level_fit * 0.15
        + audio_ready * 0.10
        + resource_hygiene * 0.15)
        .clamp(0.0, 1.0);

    QualityReport {
        mean,
        lesson_count,
        empty_lessons,
        unique_interaction_types: rts.len(),
        dimensions,
        notes,
    }
}

/// Validate a standalone Section JSON using `NativeCourseValidator` in a temp directory.
pub fn validate_section_with_native(section: &Section, language: &str) -> Vec<String> {
    let Ok(tmp) = tempfile::tempdir() else {
        return Vec::new();
    };
    let bundle = CourseBundle {
        index: CourseIndex {
            version: 1,
            language: language.to_string(),
            sections: vec![SectionShell {
                id: section.id.clone(),
                name: section.name.clone(),
                description: section.description.clone(),
                level: section.level.clone(),
                prerequisite_section_ids: section.prerequisite_section_ids.clone(),
                file: format!("sections/{}.json", section.id),
                extra: Default::default(),
            }],
            extra: Default::default(),
        },
        sections: vec![section.clone()],
        vocab: Vec::new(),
        expressions: Vec::new(),
        grammar_points: Vec::new(),
        ..Default::default()
    };
    if write_files_to_dir(&bundle, tmp.path()).is_err() {
        return Vec::new();
    }
    let res = NativeCourseValidator.validate(tmp.path());
    res.problems
        .into_iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .map(|p| format!("[{}] {}", p.path, p.message))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepStatus {
    Pending,
    Running,
    Done,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineStep {
    pub id: &'static str,
    pub label: &'static str,
    pub status: StepStatus,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerationMode {
    Fast,
    Refine,
}

#[derive(Debug, Clone)]
pub struct DraftGenerationRequest {
    pub topic: String,
    pub level: String,
    pub unit_count: usize,
    pub lessons_per_unit: usize,
    pub template: String,
    pub mode: GenerationMode,
    pub extra_prompt: String,
    pub target_lang: String,
    pub grounded_pool: Value,
    pub chat_context: Vec<ChatMessage>,
    pub skip_fix: bool,
    pub skip_explain: bool,
}

#[derive(Debug, Clone)]
pub struct PipelineResult {
    pub steps: Vec<PipelineStep>,
    pub section_json: Value,
    pub quality: Option<QualityReport>,
    pub explanation: String,
}

pub fn initial_pipeline_steps(
    mode: GenerationMode,
    skip_fix: bool,
    skip_explain: bool,
) -> Vec<PipelineStep> {
    vec![
        PipelineStep {
            id: "outline",
            label: if mode == GenerationMode::Refine {
                "1. 生成章节大纲并逐课填充"
            } else {
                "1. 快速生成整节 JSON"
            },
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "validate",
            label: "2. 原生校验与错误回灌重修",
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "quality",
            label: "3. 6 维教学质量评分",
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "fix",
            label: "4. 按低分维度定向精修",
            status: if skip_fix || mode == GenerationMode::Fast {
                StepStatus::Skipped
            } else {
                StepStatus::Pending
            },
            note: String::new(),
        },
        PipelineStep {
            id: "explain",
            label: "5. 生成通俗设计说明",
            status: if skip_explain {
                StepStatus::Skipped
            } else {
                StepStatus::Pending
            },
            note: String::new(),
        },
    ]
}

/// Execute the generation pipeline (Fast or true two-stage Refine + native validate_loop + 6-dim quality fix).
pub async fn run_generation_pipeline(
    client: &AiClient,
    cfg: &AiConfig,
    req: &DraftGenerationRequest,
    cancel: Option<&AtomicBool>,
) -> Result<PipelineResult, AiError> {
    let mut steps = initial_pipeline_steps(req.mode, req.skip_fix, req.skip_explain);
    let schema = section_json_schema();

    let mut chat_summary = String::new();
    if !req.chat_context.is_empty() {
        chat_summary.push_str("\n\n【前期对话讨论共识（请务必遵循）】：\n");
        for m in req.chat_context.iter().rev().take(6).rev() {
            chat_summary.push_str(&format!("- {}: {}\n", m.role, m.content.chars().take(240).collect::<String>()));
        }
    }

    // Step 1: Outline (in Refine mode) + Full Section JSON generation
    steps[0].status = StepStatus::Running;
    let sys = format!(
        "你是 Turna 语言课程设计师。请严格输出合法的 Turna Section JSON 对象，\
         包含 id、name、description、level、units（每个 unit 含 id/name/description/lessons，\
         每个 lesson 含 id/name/template/content）。目标语言：{}，CEFR 等级：{}，默认课型模板：{}。\
         每个课时至少包含 3-5 道多样化互动题（multipleChoice / fillBlank / reorderSentence / translateSentence / listenAndPick），\
         选择题必须提供 3-4 个不重复选项与正确 correctIndex。",
        req.target_lang, req.level, req.template
    );

    let mut section_json = if req.mode == GenerationMode::Refine {
        // Stage 1A: Generate structured outline first
        let outline_prompt = format!(
            "请先为以下主题规划一个章节教学大纲 JSON（包含章节 id/name/description/level 及 {} 个 Unit、每 Unit {} 课时的名称、教学目标与核心词/语法分配）：\n\
             主题：{}\n默认课型：{}\n额外要求：{}\n参考知识点池：{}\n{}",
            req.unit_count,
            req.lessons_per_unit,
            req.topic,
            req.template,
            req.extra_prompt,
            serde_json::to_string(&req.grounded_pool).unwrap_or_default(),
            chat_summary,
        );
        let outline = client
            .chat_json(
                cfg,
                &[
                    ChatMessage::system("你是 Turna 课程大纲规划师，仅输出 JSON 大纲。"),
                    ChatMessage::user(outline_prompt),
                ],
                None,
                cancel,
            )
            .await?;

        // Stage 1B: Fill full section JSON grounded on the generated outline
        let fill_prompt = format!(
            "请严格按照以下章节大纲，逐课填充完整可运行的 Turna Section JSON（保留所有规划好的单元/课时与知识点）：\n\
             大纲：{}\n参考知识点池：{}\n额外要求：{}",
            serde_json::to_string(&outline).unwrap_or_default(),
            serde_json::to_string(&req.grounded_pool).unwrap_or_default(),
            req.extra_prompt,
        );
        client
            .chat_json(
                cfg,
                &[ChatMessage::system(&sys), ChatMessage::user(fill_prompt)],
                Some(&schema),
                cancel,
            )
            .await?
    } else {
        let user = format!(
            "主题：{}\n要求：生成 {} 个 Unit，每个 Unit 含 {} 节课时，主课型模板 {}。\n\
             额外要求：{}\n参考知识点池（如非空请优先覆盖）：{}\n{}",
            req.topic,
            req.unit_count,
            req.lessons_per_unit,
            req.template,
            req.extra_prompt,
            serde_json::to_string(&req.grounded_pool).unwrap_or_default(),
            chat_summary,
        );
        client
            .chat_json(
                cfg,
                &[ChatMessage::system(&sys), ChatMessage::user(user)],
                Some(&schema),
                cancel,
            )
            .await?
    };

    steps[0].status = StepStatus::Done;
    steps[0].note = if req.mode == GenerationMode::Refine {
        "大纲规划 + 逐课填充完成".to_string()
    } else {
        "整节 JSON 生成完成".to_string()
    };

    // Step 2: Real NativeCourseValidator check + validate_loop error-feedback retry (up to 2 rounds)
    steps[1].status = StepStatus::Running;
    let mut parsed_sec = serde_json::from_value::<Section>(section_json.clone()).ok();
    let mut val_errors = parsed_sec
        .as_ref()
        .map(|s| validate_section_with_native(s, &req.target_lang))
        .unwrap_or_else(|| vec!["JSON 无法反序列化为合法 Section 结构".to_string()]);

    let mut repair_attempts = 0usize;
    while !val_errors.is_empty() && repair_attempts < 2 {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }
        repair_attempts += 1;
        let fix_prompt = format!(
            "以下 Turna Section JSON 未通过原生校验器，请针对每一条错误进行精确修复并输出完整合法 JSON（严禁改动已有 ID）：\n\
             错误列表：\n- {}\n\n原 JSON：\n{}",
            val_errors.join("\n- "),
            serde_json::to_string(&section_json).unwrap_or_default()
        );
        if let Ok(repaired) = client
            .chat_json(
                cfg,
                &[
                    ChatMessage::system("你是 Turna JSON 校验修复专家，仅输出修复后的合法 Section JSON。"),
                    ChatMessage::user(fix_prompt),
                ],
                Some(&schema),
                cancel,
            )
            .await
        {
            section_json = repaired;
            parsed_sec = serde_json::from_value::<Section>(section_json.clone()).ok();
            val_errors = parsed_sec
                .as_ref()
                .map(|s| validate_section_with_native(s, &req.target_lang))
                .unwrap_or_else(|| vec!["修复后仍无法反序列化为 Section".to_string()]);
        } else {
            break;
        }
    }

    if val_errors.is_empty() {
        steps[1].status = StepStatus::Done;
        steps[1].note = if repair_attempts > 0 {
            format!("原生校验通过（自动修复 {repair_attempts} 轮）")
        } else {
            "原生校验一次通过".to_string()
        };
    } else {
        steps[1].status = StepStatus::Failed;
        steps[1].note = format!("仍有 {} 条校验问题", val_errors.len());
    }

    // Step 3: 6-dimension quality score
    steps[2].status = StepStatus::Running;
    let mut quality = parsed_sec.as_ref().map(score_section_quality);
    if let Some(ref q) = quality {
        steps[2].status = StepStatus::Done;
        steps[2].note = format!(
            "6 维均分 {:.0}%（{} 课，{} 种题型）",
            q.mean * 100.0,
            q.lesson_count,
            q.unique_interaction_types
        );
    } else {
        steps[2].status = StepStatus::Skipped;
    }

    // Step 4: Targeted dimension-driven refine (if score < 0.80)
    if steps[3].status == StepStatus::Pending {
        if let Some(ref q) = quality {
            if q.mean < 0.80 {
                steps[3].status = StepStatus::Running;
                let hints: Vec<String> = q
                    .dimensions
                    .iter()
                    .filter_map(|d| d.fix_hint.as_ref().map(|h| format!("[{}] {}", d.label, h)))
                    .collect();
                let fix_prompt = format!(
                    "请针对以下 6 维质量评分暴露的短板定向精修 Section JSON（保留原 ID 与合法结构）：\n{}\n\n原 JSON：\n{}",
                    hints.join("\n"),
                    serde_json::to_string(&section_json).unwrap_or_default()
                );
                if let Ok(refined) = client
                    .chat_json(
                        cfg,
                        &[
                            ChatMessage::system("你是 Turna 课程精修专家，仅输出改进后的合法 Section JSON。"),
                            ChatMessage::user(fix_prompt),
                        ],
                        Some(&schema),
                        cancel,
                    )
                    .await
                {
                    if let Ok(sec2) = serde_json::from_value::<Section>(refined.clone()) {
                        let q2 = score_section_quality(&sec2);
                        section_json = refined;
                        quality = Some(q2.clone());
                        steps[3].status = StepStatus::Done;
                        steps[3].note = format!("精修后 6 维均分 {:.0}%", q2.mean * 100.0);
                    } else {
                        steps[3].status = StepStatus::Failed;
                        steps[3].note = "精修产物反序列化失败，已保留原草稿".to_string();
                    }
                } else {
                    steps[3].status = StepStatus::Failed;
                    steps[3].note = "精修请求失败，保留初稿".to_string();
                }
            } else {
                steps[3].status = StepStatus::Skipped;
                steps[3].note = "质量达标 (≥80%)，跳过精修".to_string();
            }
        }
    }

    // Step 5: Human-readable explanation
    let mut explanation = String::new();
    if steps[4].status == StepStatus::Pending && !cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        steps[4].status = StepStatus::Running;
        let exp_prompt = format!(
            "用简洁中文向教研老师总结这份课程草稿的教学设计亮点与覆盖知识点（150 字以内）：\n{}",
            serde_json::to_string(&section_json).unwrap_or_default()
        );
        if let Ok(txt) = client
            .chat_stream(
                cfg,
                crate::config::ModelRole::Chat,
                &[ChatMessage::user(exp_prompt)],
                cancel,
                |_| {},
            )
            .await
        {
            explanation = txt;
            steps[4].status = StepStatus::Done;
            steps[4].note = "已生成设计说明".to_string();
        } else {
            steps[4].status = StepStatus::Failed;
        }
    }

    Ok(PipelineResult {
        steps,
        section_json,
        quality,
        explanation,
    })
}
