//! Content quality scoring and multi-step Refine Pipeline state machine.
//!
//! Mirrors `tool/gui/src/backend/content_quality.py` and `ai_pipeline.py`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use turna_course_core::Section;

use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityReport {
    pub mean: f32,
    pub lesson_count: usize,
    pub empty_lessons: usize,
    pub unique_interaction_types: usize,
    pub notes: Vec<String>,
}

/// Deterministic rule-based quality score for a generated or existing Section (0.0 ..= 1.0).
pub fn score_section_quality(section: &Section) -> QualityReport {
    let mut lesson_count = 0usize;
    let mut empty_lessons = 0usize;
    let mut total_items = 0usize;
    let mut rts = HashSet::new();
    let mut notes = Vec::new();

    for u in &section.units {
        for l in &u.lessons {
            lesson_count += 1;
            if l.is_empty() {
                empty_lessons += 1;
            }
            total_items += l.item_count();
            for rt in l.collect_interaction_types() {
                rts.insert(rt);
            }
        }
    }

    if lesson_count == 0 {
        return QualityReport {
            mean: 0.0,
            lesson_count: 0,
            empty_lessons: 0,
            unique_interaction_types: 0,
            notes: vec!["章节没有课时".to_string()],
        };
    }

    let non_empty_score = (lesson_count - empty_lessons) as f32 / lesson_count as f32;
    if empty_lessons > 0 {
        notes.push(format!("{empty_lessons} 节空课"));
    }

    let diversity_score = (rts.len() as f32 / 4.0).min(1.0);
    if rts.len() < 3 {
        notes.push(format!("题型较单一（仅 {} 种）", rts.len()));
    }

    let avg_items = total_items as f32 / lesson_count as f32;
    let density_score = (avg_items / 5.0).min(1.0);
    if avg_items < 3.0 {
        notes.push(format!("平均每课仅 {avg_items:.1} 题，偏少"));
    }

    let mean = (non_empty_score * 0.45 + diversity_score * 0.30 + density_score * 0.25).clamp(0.0, 1.0);
    QualityReport {
        mean,
        lesson_count,
        empty_lessons,
        unique_interaction_types: rts.len(),
        notes,
    }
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

pub fn initial_pipeline_steps(mode: GenerationMode, skip_fix: bool, skip_explain: bool) -> Vec<PipelineStep> {
    let mut steps = vec![
        PipelineStep {
            id: "outline",
            label: if mode == GenerationMode::Refine { "1. 生成章节大纲" } else { "1. 快速生成整节 JSON" },
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "validate",
            label: "2. 结构校验与规范化",
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "quality",
            label: "3. 规则内容质量评分",
            status: StepStatus::Pending,
            note: String::new(),
        },
        PipelineStep {
            id: "fix",
            label: "4. 质量回灌精修",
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
    ];
    if mode == GenerationMode::Fast && skip_fix {
        steps[3].status = StepStatus::Skipped;
    }
    steps
}

/// Execute the Fast or Refine generation pipeline and return the draft Section JSON + checklist.
pub async fn run_generation_pipeline(
    client: &AiClient,
    cfg: &AiConfig,
    req: &DraftGenerationRequest,
    cancel: Option<&AtomicBool>,
) -> Result<PipelineResult, AiError> {
    let mut steps = initial_pipeline_steps(req.mode, req.skip_fix, req.skip_explain);

    // Step 1: Generate Section JSON
    steps[0].status = StepStatus::Running;
    let sys = format!(
        "You are a Turna SLA language course designer for target language `{}`. \
         Return ONLY a valid Turna Section JSON object with keys: id, name, description, level, \
         units (array of {{id, name, description, lessons: [{{id, name, description, template, content: {{stages: [{{id, name, items: [...]}}]}}}}]}}). \
         Prefer grounded vocabulary/expressions/grammar from the provided pool.",
        req.target_lang
    );
    let user = format!(
        "Topic: {}\nCEFR Level: {}\nUnits: {}\nLessons per unit: {}\nPreferred template: {}\nExtra notes: {}\nGrounded pool:\n{}",
        req.topic,
        req.level,
        req.unit_count,
        req.lessons_per_unit,
        req.template,
        req.extra_prompt,
        serde_json::to_string_pretty(&req.grounded_pool).unwrap_or_default()
    );
    let msgs = vec![ChatMessage::system(sys), ChatMessage::user(user)];
    let mut section_json = match client.chat_json(cfg, &msgs, None, cancel).await {
        Ok(v) => {
            steps[0].status = StepStatus::Done;
            v
        }
        Err(e) => {
            steps[0].status = StepStatus::Failed;
            steps[0].note = e.to_string();
            return Err(e);
        }
    };

    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(AiError::Cancelled);
    }

    // Step 2: Structural check
    steps[1].status = StepStatus::Running;
    let parsed_section: Result<Section, _> = serde_json::from_value(section_json.clone());
    let quality = match parsed_section {
        Ok(sec) => {
            steps[1].status = StepStatus::Done;
            steps[1].note = format!("{} Units", sec.units.len());
            steps[2].status = StepStatus::Running;
            let q = score_section_quality(&sec);
            steps[2].status = StepStatus::Done;
            steps[2].note = format!("得分 {:.0}%", q.mean * 100.0);
            Some(q)
        }
        Err(e) => {
            steps[1].status = StepStatus::Failed;
            steps[1].note = format!("JSON 字段不完整: {e}");
            steps[2].status = StepStatus::Skipped;
            None
        }
    };

    // Step 4: Optional Refine Fix if quality < 0.75
    if steps[3].status == StepStatus::Pending {
        let needs_fix = quality.as_ref().is_none_or(|q| q.mean < 0.75);
        if needs_fix {
            steps[3].status = StepStatus::Running;
            let issues_str = quality
                .as_ref()
                .map(|q| q.notes.join("; "))
                .unwrap_or_else(|| "JSON 结构不完整".to_string());
            let fix_msgs = vec![
                ChatMessage::system(
                    "Fix and enrich this Turna Section JSON while preserving all existing IDs. Return ONLY valid JSON.",
                ),
                ChatMessage::user(format!(
                    "Issues to fix: {issues_str}\n\nCurrent JSON:\n{}",
                    serde_json::to_string_pretty(&section_json).unwrap_or_default()
                )),
            ];
            if let Ok(fixed) = client.chat_json(cfg, &fix_msgs, None, cancel).await {
                section_json = fixed;
                steps[3].status = StepStatus::Done;
                steps[3].note = "已按质量维度回灌修复".to_string();
            } else {
                steps[3].status = StepStatus::Failed;
                steps[3].note = "修复跳过，保留原稿".to_string();
            }
        } else {
            steps[3].status = StepStatus::Skipped;
            steps[3].note = "质量达标，无需修复".to_string();
        }
    }

    // Step 5: Optional plain-language explanation
    let mut explanation = String::new();
    if steps[4].status == StepStatus::Pending {
        steps[4].status = StepStatus::Running;
        let exp_msgs = vec![
            ChatMessage::system("用简洁中文向课程教师总结这节草稿的结构、核心词汇与教学梯度（不超过 150 字）。"),
            ChatMessage::user(
                json!({
                    "name": section_json.get("name"),
                    "level": section_json.get("level"),
                    "units_count": section_json.get("units").and_then(Value::as_array).map(Vec::len),
                })
                .to_string(),
            ),
        ];
        match client
            .chat_stream(cfg, crate::config::ModelRole::Chat, &exp_msgs, cancel, |_| {})
            .await
        {
            Ok(text) => {
                explanation = text;
                steps[4].status = StepStatus::Done;
            }
            Err(_) => {
                steps[4].status = StepStatus::Skipped;
            }
        }
    }

    Ok(PipelineResult {
        steps,
        section_json,
        quality,
        explanation,
    })
}
