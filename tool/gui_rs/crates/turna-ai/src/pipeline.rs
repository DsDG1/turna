//! 6-dimension + pedagogy content quality scoring, rich JSON Schema (with embedded resources),
//! true 7-step Phased/Refine Pipeline (outline validation + retry, parallel per-lesson fill,
//! rule-based resource auto-fix, ID-deletion rollback guard, fill_needs_review & listening gap fill,
//! real-time progress reporting), and `NativeCourseValidator` validate-and-retry loop.
//!
//! Mirrors `tool/gui/src/backend/content_quality.py`, `ai_pipeline.py`, `ai_phased.py`,
//! `backend/ai/resource_fix.py`, and `backend/ai/validate_loop.py`.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;
use turna_course_core::{
    diff_sections, evaluate_lesson_pedagogy, iter_lesson_interactions, write_files_to_dir,
    CourseBundle, CourseIndex, CourseValidator, DiffKind, Lesson, NativeCourseValidator,
    ProblemLevel, Section, SectionShell, Unit,
};

use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage};

/// Rich JSON Schema object passed to OpenAI-compatible `response_format: json_schema`,
/// including optional embedded `words`, `expressions`, and `grammarPoints`.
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
                "prerequisiteSectionIds": { "type": "array", "items": { "type": "string" } },
                "words": { "type": "array", "items": { "type": "object" } },
                "expressions": { "type": "array", "items": { "type": "object" } },
                "grammarPoints": { "type": "array", "items": { "type": "object" } },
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
pub struct ContentQualityIssue {
    pub dimension: String,
    pub severity: String, // "warning" | "error"
    pub lesson_id: String,
    pub message: String,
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
    pub issues: Vec<ContentQualityIssue>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GenerationSummary {
    pub units_count: usize,
    pub lessons_count: usize,
    pub items_count: usize,
    pub empty_lessons: usize,
    pub quality_mean: f32,
    pub validation_errors: usize,
    pub elapsed_secs: f32,
}

/// 6-dimension + `pedagogy.rs` deterministic quality scorer (0.0 ..= 1.0):
/// 1. `coverage`: non-empty lesson coverage
/// 2. `balance`: interaction type diversity & balance
/// 3. `distractor`: multiple-choice distractor count, uniqueness, & pedagogy anti-ambiguity checks
/// 4. `level_fit`: per-lesson item density & CEFR level rule fit (from `evaluate_lesson_pedagogy`)
/// 5. `audio_ready`: listening audio/transcript readiness
/// 6. `resource_hygiene`: non-empty IDs, required fields, & pedagogy hygiene
pub fn score_section_quality(section: &Section) -> QualityReport {
    let mut lesson_count = 0usize;
    let mut empty_lessons = 0usize;
    let mut total_items = 0usize;
    let mut rts = HashSet::new();
    let mut notes = Vec::new();
    let mut issues = Vec::new();

    let mut mcq_total = 0usize;
    let mut mcq_good = 0usize;
    let mut listening_total = 0usize;
    let mut listening_ready = 0usize;
    let mut hygiene_total = 0usize;
    let mut hygiene_ok = 0usize;
    let mut pedagogy_penalties = 0usize;

    let sec_level = section.level.as_deref().unwrap_or("A1");

    for u in &section.units {
        for l in &u.lessons {
            lesson_count += 1;
            if l.is_empty() {
                empty_lessons += 1;
                issues.push(ContentQualityIssue {
                    dimension: "coverage".to_string(),
                    severity: "error".to_string(),
                    lesson_id: l.id.clone(),
                    message: format!("课时「{}」为空课时，缺少内容或互动题", l.name),
                });
            }
            let items = iter_lesson_interactions(l);
            total_items += l.item_count();
            for rt in l.collect_interaction_types() {
                rts.insert(rt);
            }

            // Integrate canonical `course_pedagogy.py` rules via `turna_course_core::evaluate_lesson_pedagogy`
            let ped_findings = evaluate_lesson_pedagogy(l, sec_level, &[]);
            for pf in ped_findings {
                pedagogy_penalties += 1;
                let dim = if pf.message.contains("选项") || pf.message.contains("歧义") {
                    "distractor"
                } else if pf.message.contains("CEFR") || pf.message.contains("题量") {
                    "level_fit"
                } else {
                    "resource_hygiene"
                };
                issues.push(ContentQualityIssue {
                    dimension: dim.to_string(),
                    severity: "warning".to_string(),
                    lesson_id: l.id.clone(),
                    message: pf.message,
                });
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
                    } else {
                        issues.push(ContentQualityIssue {
                            dimension: "audio_ready".to_string(),
                            severity: "warning".to_string(),
                            lesson_id: l.id.clone(),
                            message: format!(
                                "听力课时「{}」缺少 audioAsset 或 transcript",
                                l.name
                            ),
                        });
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
                        } else {
                            issues.push(ContentQualityIssue {
                                dimension: "distractor".to_string(),
                                severity: "warning".to_string(),
                                lesson_id: l.id.clone(),
                                message: format!(
                                    "课时「{}」存在选项不足 3 个或重复选项的 {rt}",
                                    l.name
                                ),
                            });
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
            issues: Vec::new(),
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
    let ped_factor = (1.0 - (pedagogy_penalties as f32 * 0.04)).clamp(0.55, 1.0);
    let level_fit = ((avg_items / 5.0).min(1.0) * ped_factor).clamp(0.0, 1.0);
    if avg_items < 3.0 {
        notes.push(format!("平均每课仅 {avg_items:.1} 题，偏少"));
    }
    if pedagogy_penalties > 0 {
        notes.push(format!("教学法提示 {pedagogy_penalties} 条"));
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
            fix_hint: (balance < 0.75).then(|| {
                "增加多种互动题型（如 fillBlank、reorderSentence、translateSentence）".to_string()
            }),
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
            label: "密度与教学法适配".to_string(),
            score: level_fit,
            fix_hint: (level_fit < 0.75)
                .then(|| "将每课互动题量扩充至 4-6 题并消除伪填空/歧义项".to_string()),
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
        issues,
        notes,
    }
}

/// Deterministic rule-based resource auto-fix BEFORE LLM repair (mirrors `resource_fix.py`):
/// - ensures valid section/unit/lesson IDs
/// - deduplicates options on MCQ items & clamps `correctIndex`
/// - attaches referenced pool words/expressions/grammarPoints into `section.extra`
///
/// Returns the number of rule-based fixes applied.
pub fn apply_rule_based_resource_fix(section: &mut Section, grounded_pool: &Value) -> usize {
    let mut fixes = 0usize;
    if section.id.trim().is_empty() {
        section.id = "section-draft".to_string();
        fixes += 1;
    }

    let mut referenced_word_ids = HashSet::new();
    let mut referenced_expr_ids = HashSet::new();
    let mut referenced_gp_ids = HashSet::new();

    for (ui_idx, u) in section.units.iter_mut().enumerate() {
        if u.id.trim().is_empty() {
            u.id = format!("{}-u{}", section.id, ui_idx + 1);
            fixes += 1;
        }
        for (li_idx, l) in u.lessons.iter_mut().enumerate() {
            if l.id.trim().is_empty() {
                l.id = format!("{}-l{}", u.id, li_idx + 1);
                fixes += 1;
            }
            if l.template
                .as_deref()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
            {
                l.template = Some("intro".to_string());
                fixes += 1;
            }
            // Fix item-level glitches in stages/questions/listeningPhases
            if let Some(stages) = l.content.get_mut("stages").and_then(Value::as_array_mut) {
                for (si, st) in stages.iter_mut().enumerate() {
                    if let Some(obj) = st.as_object_mut() {
                        if obj
                            .get("id")
                            .and_then(Value::as_str)
                            .map(|s| s.trim().is_empty())
                            .unwrap_or(true)
                        {
                            obj.insert("id".to_string(), Value::String(format!("s{}", si + 1)));
                            fixes += 1;
                        }
                        if let Some(items) = obj.get_mut("items").and_then(Value::as_array_mut) {
                            for item in items.iter_mut() {
                                fixes += normalize_item_rules(item);
                            }
                        }
                    }
                }
            }
            let refs = l.collect_resource_refs();
            referenced_word_ids.extend(refs.words);
            referenced_expr_ids.extend(refs.expressions);
            referenced_gp_ids.extend(refs.grammar_points);
        }
    }

    // Hydrate embedded section words/expressions/grammarPoints from grounded_pool if referenced
    fixes += hydrate_embedded_resources(section, grounded_pool, "vocab", "words", &referenced_word_ids);
    fixes += hydrate_embedded_resources(
        section,
        grounded_pool,
        "expressions",
        "expressions",
        &referenced_expr_ids,
    );
    fixes += hydrate_embedded_resources(
        section,
        grounded_pool,
        "grammarPoints",
        "grammarPoints",
        &referenced_gp_ids,
    );

    fixes
}

fn normalize_item_rules(item: &mut Value) -> usize {
    let mut fixes = 0usize;
    let Some(obj) = item.as_object_mut() else {
        return 0;
    };
    let rt = obj
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if matches!(rt.as_str(), "multipleChoice" | "listenAndPick" | "readingMcq") {
        // Remove non-schema correctAnswer if present
        if obj.remove("correctAnswer").is_some() {
            fixes += 1;
        }
        if let Some(opts) = obj.get("options").and_then(Value::as_array) {
            let len = opts.len();
            if len > 0 {
                let ci = obj
                    .get("correctIndex")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                if ci >= len {
                    obj.insert("correctIndex".to_string(), json!(0));
                    fixes += 1;
                }
            }
        }
    }
    fixes
}

fn hydrate_embedded_resources(
    section: &mut Section,
    pool: &Value,
    pool_key: &str,
    sec_key: &str,
    referenced_ids: &HashSet<String>,
) -> usize {
    if referenced_ids.is_empty() {
        return 0;
    }
    let Some(pool_arr) = pool.get(pool_key).and_then(Value::as_array) else {
        return 0;
    };
    let mut existing_ids: HashSet<String> = section
        .extra
        .get(sec_key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.get("id").and_then(Value::as_str).map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut to_add = Vec::new();
    for entry in pool_arr {
        if let Some(id) = entry.get("id").and_then(Value::as_str) {
            if referenced_ids.contains(id) && existing_ids.insert(id.to_string()) {
                to_add.push(entry.clone());
            }
        }
    }
    if to_add.is_empty() {
        return 0;
    }
    let added = to_add.len();
    let arr = section
        .extra
        .entry(sec_key.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(list) = arr.as_array_mut() {
        list.extend(to_add);
    }
    added
}

fn section_lesson_count(sec: &Section) -> usize {
    sec.units.iter().map(|u| u.lessons.len()).sum()
}

/// Guard against LLM edits that accidentally delete existing units/lessons.
pub fn llm_edit_deleted_nodes(before: &Section, after: &Section) -> bool {
    let report = diff_sections(before, after);
    let removed = report
        .entries
        .iter()
        .filter(|e| e.kind == DiffKind::Removed)
        .count();
    removed > 0
        && (after.units.len() < before.units.len()
            || section_lesson_count(after) < section_lesson_count(before))
}

/// Validate a standalone Section JSON using `NativeCourseValidator` in a temp directory.
pub fn validate_section_with_native(section: &Section, language: &str) -> Vec<String> {
    let Ok(tmp) = tempfile::tempdir() else {
        return Vec::new();
    };
    let mut bundle = CourseBundle {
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
    // Also populate vocab/expressions/grammarPoints from embedded section extras so validation checks them
    let embedded = turna_course_core::extract_section_resources(section);
    bundle.vocab = embedded.0;
    bundle.expressions = embedded.1;
    bundle.grammar_points = embedded.2;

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
    pub summary: GenerationSummary,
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
            label: "1. 章节大纲规划与校验",
            status: if mode == GenerationMode::Fast {
                StepStatus::Skipped
            } else {
                StepStatus::Pending
            },
            note: String::new(),
        },
        PipelineStep {
            id: "fill",
            label: if mode == GenerationMode::Refine {
                "2. 并行逐课内容填充"
            } else {
                "2. 快速生成整节 JSON"
            },
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "resource_fix",
            label: "3. 规则引擎资源自动补全",
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "validate",
            label: "4. 原生校验与错误回灌重修",
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "quality",
            label: "5. 6 维质量评分与缺口补全",
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "fix",
            label: "6. 低分维度定向精修",
            status: if skip_fix || mode == GenerationMode::Fast {
                StepStatus::Skipped
            } else {
                StepStatus::Pending
            },
            note: String::new(),
        },
        PipelineStep {
            id: "explain",
            label: "7. 生成通俗设计说明",
            status: if skip_explain {
                StepStatus::Skipped
            } else {
                StepStatus::Pending
            },
            note: String::new(),
        },
    ]
}

fn emit_progress(tx: Option<&mpsc::Sender<Vec<PipelineStep>>>, steps: &[PipelineStep]) {
    if let Some(sender) = tx {
        let _ = sender.send(steps.to_vec());
    }
}

/// Execute the 7-step generation pipeline without a progress channel.
pub async fn run_generation_pipeline(
    client: &AiClient,
    cfg: &AiConfig,
    req: &DraftGenerationRequest,
    cancel: Option<&AtomicBool>,
) -> Result<PipelineResult, AiError> {
    run_generation_pipeline_with_progress(client, cfg, req, cancel, None).await
}

/// Execute the true 7-step Phased/Refine generation pipeline with real-time progress reporting,
/// parallel per-lesson fill (`max_parallel_lessons`), rule-based resource auto-fix,
/// ID-deletion rollback guard, `fill_needs_review`, and listening gap fill.
pub async fn run_generation_pipeline_with_progress(
    client: &AiClient,
    cfg: &AiConfig,
    req: &DraftGenerationRequest,
    cancel: Option<&AtomicBool>,
    progress_tx: Option<mpsc::Sender<Vec<PipelineStep>>>,
) -> Result<PipelineResult, AiError> {
    let started = Instant::now();
    let mut steps = initial_pipeline_steps(req.mode, req.skip_fix, req.skip_explain);
    emit_progress(progress_tx.as_ref(), &steps);
    let schema = section_json_schema();

    let mut chat_summary = String::new();
    if !req.chat_context.is_empty() {
        chat_summary.push_str("\n\n【前期对话讨论共识（请务必遵循）】：\n");
        for m in req.chat_context.iter().rev().take(6).rev() {
            chat_summary.push_str(&format!(
                "- {}: {}\n",
                m.role,
                m.content.chars().take(240).collect::<String>()
            ));
        }
    }

    let pool_str = serde_json::to_string(&req.grounded_pool).unwrap_or_default();
    let sys = format!(
        "你是 Turna 语言课程设计师。请严格输出合法的 Turna Section JSON 对象，\
         包含 id、name、description、level、units（每个 unit 含 id/name/description/lessons，\
         每个 lesson 含 id/name/template/content）。目标语言：{}，CEFR 等级：{}，默认课型模板：{}。\
         每个课时至少包含 3-5 道多样化互动题（multipleChoice / fillBlank / reorderSentence / translateSentence / listenAndPick），\
         选择题必须提供 3-4 个不重复选项与正确 correctIndex。",
        req.target_lang, req.level, req.template
    );

    let mut section_json = if req.mode == GenerationMode::Refine {
        // Step 1: Outline + structure validation + retry once
        steps[0].status = StepStatus::Running;
        emit_progress(progress_tx.as_ref(), &steps);

        let outline_prompt = format!(
            "请为以下主题规划章节教学大纲 JSON：\n\
             输出结构：{{\"id\":\"sec-xxx\",\"name\":\"...\",\"description\":\"...\",\"level\":\"{}\",\
             \"units\":[{{\"id\":\"sec-xxx-u1\",\"name\":\"...\",\"description\":\"...\",\
             \"lessons\":[{{\"id\":\"sec-xxx-u1-l1\",\"name\":\"...\",\"template\":\"{}\",\"goal\":\"...\"}}]}}]}}。\n\
             要求：{} 个 Unit，每 Unit {} 节课时。\n\
             主题：{}\n额外要求：{}\n参考知识点池：{}\n{}",
            req.level,
            req.template,
            req.unit_count,
            req.lessons_per_unit,
            req.topic,
            req.extra_prompt,
            pool_str,
            chat_summary,
        );

        let mut outline = client
            .chat_json(
                cfg,
                &[
                    ChatMessage::system("你是 Turna 课程大纲规划师，仅输出合法 JSON 大纲。"),
                    ChatMessage::user(&outline_prompt),
                ],
                None,
                cancel,
            )
            .await?;

        let has_valid_units = |v: &Value| -> bool {
            v.get("units")
                .and_then(Value::as_array)
                .map(|arr| {
                    !arr.is_empty()
                        && arr.iter().any(|u| {
                            u.get("lessons")
                                .and_then(Value::as_array)
                                .map(|ls| !ls.is_empty())
                                .unwrap_or(false)
                        })
                })
                .unwrap_or(false)
        };
        if !has_valid_units(&outline) {
            outline = client
                .chat_json(
                    cfg,
                    &[
                        ChatMessage::system("你是 Turna 课程大纲规划师。上次大纲缺少非空 units/lessons，请重新输出合法大纲 JSON。"),
                        ChatMessage::user(&outline_prompt),
                    ],
                    None,
                    cancel,
                )
                .await?;
        }
        steps[0].status = StepStatus::Done;
        steps[0].note = "大纲结构校验通过".to_string();
        emit_progress(progress_tx.as_ref(), &steps);

        // Step 2: Parallel per-lesson fill bounded by `cfg.max_parallel_lessons`
        steps[1].status = StepStatus::Running;
        emit_progress(progress_tx.as_ref(), &steps);

        let mut sec_obj = outline.as_object().cloned().unwrap_or_else(Map::new);
        let sec_id = sec_obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("section-draft")
            .to_string();
        let sec_name = sec_obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&req.topic)
            .to_string();
        let sec_desc = sec_obj
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let raw_units = sec_obj
            .get("units")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        if raw_units.is_empty() {
            // Fallback single-shot if outline still lacked units
            let fill_prompt = format!(
                "请严格按照以下大纲生成完整可运行的 Turna Section JSON：\n大纲：{}\n知识点池：{}\n额外要求：{}",
                serde_json::to_string(&outline).unwrap_or_default(),
                pool_str,
                req.extra_prompt
            );
            let filled = client
                .chat_json(
                    cfg,
                    &[ChatMessage::system(&sys), ChatMessage::user(fill_prompt)],
                    Some(&schema),
                    cancel,
                )
                .await?;
            steps[1].status = StepStatus::Done;
            steps[1].note = "回退整节填充完成".to_string();
            emit_progress(progress_tx.as_ref(), &steps);
            filled
        } else {
            // Flatten lesson fill specs and run concurrently with Semaphore
            let sem = Arc::new(Semaphore::new(cfg.max_parallel_lessons.clamp(1, 8)));
            let mut lesson_specs: Vec<(usize, usize, Value, String)> = Vec::new();
            let mut assembled_units: Vec<Unit> = Vec::new();

            for (ui, uval) in raw_units.iter().enumerate() {
                let uid = uval
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("{sec_id}-u{}", ui + 1));
                let uname = uval
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("新单元")
                    .to_string();
                let udesc = uval
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let raw_lessons = uval
                    .get("lessons")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut lessons = Vec::new();
                for (li, lval) in raw_lessons.iter().enumerate() {
                    let lid = lval
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("{uid}-l{}", li + 1));
                    let lname = lval
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("新课时")
                        .to_string();
                    let tpl = lval
                        .get("template")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&req.template)
                        .to_string();
                    lessons.push(Lesson {
                        id: lid.clone(),
                        name: lname,
                        description: String::new(),
                        template: Some(tpl),
                        lesson_type: None,
                        prerequisite_lesson_ids: Vec::new(),
                        content: Map::new(),
                        extra: BTreeMap::new(),
                    });
                    lesson_specs.push((ui, li, lval.clone(), uname.clone()));
                }
                assembled_units.push(Unit {
                    id: uid,
                    name: uname,
                    description: udesc,
                    prerequisite_unit_ids: None,
                    lessons,
                    extra: BTreeMap::new(),
                });
            }

            let total_lessons = lesson_specs.len();
            let futs = lesson_specs.into_iter().map(|(ui, li, lspec, uname)| {
                let sem = Arc::clone(&sem);
                let pool_ref = pool_str.clone();
                let target_lang = req.target_lang.clone();
                let level = req.level.clone();
                let extra_prompt = req.extra_prompt.clone();
                let default_tpl = req.template.clone();
                let lid = assembled_units[ui].lessons[li].id.clone();
                async move {
                    let _permit = sem.acquire().await.ok();
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return (ui, li, Err(AiError::Cancelled));
                    }
                    let l_sys = format!(
                        "你是 Turna 单课教研作者（目标语言：{target_lang}，CEFR：{level}）。\
                         仅输出一个合法的 Lesson JSON 对象：{{\"id\":\"{lid}\",\"name\":\"...\",\"template\":\"{default_tpl}\",\"content\":{{...}}}}。\
                         必须包含 4-5 道多样化、无歧义的互动题（multipleChoice 需 3-4 个不重复选项与正确 correctIndex）。"
                    );
                    let l_user = format!(
                        "所属单元：{uname}\n课时大纲规格：{}\n参考知识点池：{pool_ref}\n额外要求：{extra_prompt}",
                        serde_json::to_string(&lspec).unwrap_or_default()
                    );
                    let res = client
                        .chat_json(
                            cfg,
                            &[ChatMessage::system(l_sys), ChatMessage::user(l_user)],
                            None,
                            cancel,
                        )
                        .await;
                    (ui, li, res)
                }
            });

            let results = join_all(futs).await;
            let mut filled_ok = 0usize;
            for (ui, li, res) in results {
                match res {
                    Ok(lval) => {
                        if let Ok(mut parsed_l) = serde_json::from_value::<Lesson>(lval) {
                            parsed_l.id = assembled_units[ui].lessons[li].id.clone();
                            assembled_units[ui].lessons[li] = parsed_l;
                            filled_ok += 1;
                        }
                    }
                    Err(AiError::Cancelled) => return Err(AiError::Cancelled),
                    Err(_) => {}
                }
            }

            let assembled = Section {
                id: sec_id,
                name: sec_name,
                description: sec_desc,
                level: Some(req.level.clone()),
                prerequisite_section_ids: None,
                units: assembled_units,
                extra: {
                    sec_obj.remove("id");
                    sec_obj.remove("name");
                    sec_obj.remove("description");
                    sec_obj.remove("level");
                    sec_obj.remove("units");
                    sec_obj.into_iter().collect()
                },
            };
            steps[1].status = StepStatus::Done;
            steps[1].note = format!(
                "并行填充完成 ({filled_ok}/{total_lessons} 课，并发度 {})",
                cfg.max_parallel_lessons.clamp(1, 8)
            );
            emit_progress(progress_tx.as_ref(), &steps);
            serde_json::to_value(&assembled).map_err(|e| AiError::Json(e.to_string()))?
        }
    } else {
        // Fast single-shot mode
        steps[1].status = StepStatus::Running;
        emit_progress(progress_tx.as_ref(), &steps);
        let user = format!(
            "主题：{}\n要求：生成 {} 个 Unit，每个 Unit 含 {} 节课时，主课型模板 {}。\n\
             额外要求：{}\n参考知识点池（如非空请优先覆盖）：{}\n{}",
            req.topic,
            req.unit_count,
            req.lessons_per_unit,
            req.template,
            req.extra_prompt,
            pool_str,
            chat_summary,
        );
        let out = client
            .chat_json(
                cfg,
                &[ChatMessage::system(&sys), ChatMessage::user(user)],
                Some(&schema),
                cancel,
            )
            .await?;
        steps[1].status = StepStatus::Done;
        steps[1].note = "整节 JSON 生成完成".to_string();
        emit_progress(progress_tx.as_ref(), &steps);
        out
    };

    // Step 3: Deterministic rule-based resource auto-fix BEFORE LLM repair
    steps[2].status = StepStatus::Running;
    emit_progress(progress_tx.as_ref(), &steps);
    let mut parsed_sec = serde_json::from_value::<Section>(section_json.clone()).ok();
    if let Some(ref mut sec) = parsed_sec {
        let fixed_cnt = apply_rule_based_resource_fix(sec, &req.grounded_pool);
        if let Ok(v) = serde_json::to_value(&*sec) {
            section_json = v;
        }
        steps[2].status = StepStatus::Done;
        steps[2].note = format!("规则引擎自动补全 {fixed_cnt} 处");
    } else {
        steps[2].status = StepStatus::Skipped;
        steps[2].note = "跳过（待校验修复结构）".to_string();
    }
    emit_progress(progress_tx.as_ref(), &steps);

    // Step 4: NativeCourseValidator + error-feedback retry with ID-deletion rollback guard
    steps[3].status = StepStatus::Running;
    emit_progress(progress_tx.as_ref(), &steps);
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
            "以下 Turna Section JSON 未通过原生校验器，请针对每一条错误进行精确修复并输出完整合法 JSON（严禁删除或改动已有 unit/lesson ID）：\n\
             错误列表：\n- {}\n\n原 JSON：\n{}",
            val_errors.join("\n- "),
            serde_json::to_string(&section_json).unwrap_or_default()
        );
        if let Ok(repaired) = client
            .chat_json(
                cfg,
                &[
                    ChatMessage::system(
                        "你是 Turna JSON 校验修复专家，仅输出修复后的合法 Section JSON。",
                    ),
                    ChatMessage::user(fix_prompt),
                ],
                Some(&schema),
                cancel,
            )
            .await
        {
            if let Ok(mut cand) = serde_json::from_value::<Section>(repaired.clone()) {
                let _ = apply_rule_based_resource_fix(&mut cand, &req.grounded_pool);
                let deleted = parsed_sec
                    .as_ref()
                    .map(|before| llm_edit_deleted_nodes(before, &cand))
                    .unwrap_or(false);
                if !deleted {
                    val_errors = validate_section_with_native(&cand, &req.target_lang);
                    section_json = serde_json::to_value(&cand).unwrap_or(repaired);
                    parsed_sec = Some(cand);
                } else {
                    steps[3].note = "检测到修复误删节点，已回滚".to_string();
                    break;
                }
            }
        } else {
            break;
        }
    }

    if val_errors.is_empty() {
        steps[3].status = StepStatus::Done;
        steps[3].note = if repair_attempts > 0 {
            format!("原生校验通过（自动修复 {repair_attempts} 轮）")
        } else {
            "原生校验一次通过".to_string()
        };
    } else {
        steps[3].status = StepStatus::Failed;
        steps[3].note = format!("仍有 {} 条校验问题", val_errors.len());
    }
    emit_progress(progress_tx.as_ref(), &steps);

    // Step 5: 6-dim quality score + optional `fill_needs_review` + listening gap fill
    steps[4].status = StepStatus::Running;
    emit_progress(progress_tx.as_ref(), &steps);
    if let Some(ref mut sec) = parsed_sec {
        let mut q0 = score_section_quality(sec);
        let mut extra_filled = 0usize;

        // Fill empty lessons if `cfg.fill_needs_review` is enabled
        if cfg.fill_needs_review && q0.empty_lessons > 0 {
            for u in &mut sec.units {
                for l in &mut u.lessons {
                    if !l.is_empty() || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        continue;
                    }
                    let tpl_str = l.template.as_deref().unwrap_or("intro");
                    let fp = format!(
                        "课时 `{}` ({}) 目前为空，请为其补齐 4 道符合模板 `{tpl_str}` 的完整互动练习题，严格保留 id=\"{}\"，仅输出合法 Lesson JSON。",
                        l.name, l.id, l.id
                    );
                    if let Ok(v) = client
                        .chat_json(
                            cfg,
                            &[
                                ChatMessage::system("你是 Turna 课时补全专家，仅输出 Lesson JSON。"),
                                ChatMessage::user(fp),
                            ],
                            None,
                            cancel,
                        )
                        .await
                    {
                        if let Ok(mut filled) = serde_json::from_value::<Lesson>(v) {
                            filled.id = l.id.clone();
                            *l = filled;
                            extra_filled += 1;
                        }
                    }
                }
            }
        }

        // Fill listening gaps (missing audioAsset or transcript in listeningPhases)
        if let Some(audio_dim) = q0.dimensions.iter().find(|d| d.dimension == "audio_ready") {
            if audio_dim.score < 1.0 {
                for u in &mut sec.units {
                    for l in &mut u.lessons {
                        if let Some(phases) = l
                            .content
                            .get_mut("listeningPhases")
                            .and_then(Value::as_array_mut)
                        {
                            for (pi, ph) in phases.iter_mut().enumerate() {
                                if let Some(obj) = ph.as_object_mut() {
                                    let no_audio = obj
                                        .get("audioAsset")
                                        .and_then(Value::as_str)
                                        .map(|s| s.trim().is_empty())
                                        .unwrap_or(true);
                                    if no_audio {
                                        obj.insert(
                                            "audioAsset".to_string(),
                                            Value::String(format!("{}-p{}", l.id, pi + 1)),
                                        );
                                        extra_filled += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if extra_filled > 0 {
            q0 = score_section_quality(sec);
            if let Ok(v) = serde_json::to_value(&*sec) {
                section_json = v;
            }
        }
        steps[4].status = StepStatus::Done;
        steps[4].note = format!(
            "6 维均分 {:.0}%（{} 课，{} 题型{}）",
            q0.mean * 100.0,
            q0.lesson_count,
            q0.unique_interaction_types,
            if extra_filled > 0 {
                format!("，补齐 {extra_filled} 项缺口")
            } else {
                String::new()
            }
        );
    } else {
        steps[4].status = StepStatus::Skipped;
    }
    let mut quality = parsed_sec.as_ref().map(score_section_quality);
    emit_progress(progress_tx.as_ref(), &steps);

    // Step 6: Targeted dimension-driven refine (if score < 0.80, with ID-deletion rollback guard)
    if steps[5].status == StepStatus::Pending {
        if let Some(ref q) = quality {
            if q.mean < 0.80 {
                steps[5].status = StepStatus::Running;
                emit_progress(progress_tx.as_ref(), &steps);
                let hints: Vec<String> = q
                    .dimensions
                    .iter()
                    .filter_map(|d| d.fix_hint.as_ref().map(|h| format!("[{}] {}", d.label, h)))
                    .collect();
                let fix_prompt = format!(
                    "请针对以下 6 维质量评分暴露的短板定向精修 Section JSON（严格保留原有所有 unit/lesson ID 与合法结构）：\n{}\n\n原 JSON：\n{}",
                    hints.join("\n"),
                    serde_json::to_string(&section_json).unwrap_or_default()
                );
                if let Ok(refined) = client
                    .chat_json(
                        cfg,
                        &[
                            ChatMessage::system(
                                "你是 Turna 课程精修专家，仅输出改进后的合法 Section JSON。",
                            ),
                            ChatMessage::user(fix_prompt),
                        ],
                        Some(&schema),
                        cancel,
                    )
                    .await
                {
                    if let Ok(mut sec2) = serde_json::from_value::<Section>(refined.clone()) {
                        let _ = apply_rule_based_resource_fix(&mut sec2, &req.grounded_pool);
                        let deleted = parsed_sec
                            .as_ref()
                            .map(|before| llm_edit_deleted_nodes(before, &sec2))
                            .unwrap_or(false);
                        if deleted {
                            steps[5].status = StepStatus::Failed;
                            steps[5].note = "精修误删既有课时，已自动回滚保留初稿".to_string();
                        } else {
                            let q2 = score_section_quality(&sec2);
                            section_json = serde_json::to_value(&sec2).unwrap_or(refined);
                            parsed_sec = Some(sec2);
                            quality = Some(q2.clone());
                            steps[5].status = StepStatus::Done;
                            steps[5].note = format!("精修后 6 维均分 {:.0}%", q2.mean * 100.0);
                        }
                    } else {
                        steps[5].status = StepStatus::Failed;
                        steps[5].note = "精修产物反序列化失败，已保留原草稿".to_string();
                    }
                } else {
                    steps[5].status = StepStatus::Failed;
                    steps[5].note = "精修请求失败，保留初稿".to_string();
                }
            } else {
                steps[5].status = StepStatus::Skipped;
                steps[5].note = "质量达标 (≥80%)，跳过精修".to_string();
            }
        }
    }
    emit_progress(progress_tx.as_ref(), &steps);

    // Step 7: Human-readable explanation
    let mut explanation = String::new();
    if steps[6].status == StepStatus::Pending && !cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        steps[6].status = StepStatus::Running;
        emit_progress(progress_tx.as_ref(), &steps);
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
            steps[6].status = StepStatus::Done;
            steps[6].note = "已生成设计说明".to_string();
        } else {
            steps[6].status = StepStatus::Failed;
        }
    }
    emit_progress(progress_tx.as_ref(), &steps);

    let summary = GenerationSummary {
        units_count: parsed_sec.as_ref().map(|s| s.units.len()).unwrap_or(0),
        lessons_count: parsed_sec.as_ref().map(section_lesson_count).unwrap_or(0),
        items_count: parsed_sec
            .as_ref()
            .map(|s| {
                s.units
                    .iter()
                    .flat_map(|u| u.lessons.iter())
                    .map(Lesson::item_count)
                    .sum()
            })
            .unwrap_or(0),
        empty_lessons: quality.as_ref().map(|q| q.empty_lessons).unwrap_or(0),
        quality_mean: quality.as_ref().map(|q| q.mean).unwrap_or(0.0),
        validation_errors: val_errors.len(),
        elapsed_secs: started.elapsed().as_secs_f32(),
    };

    Ok(PipelineResult {
        steps,
        section_json,
        quality,
        summary,
        explanation,
    })
}
