//! Single-node AI editing, validation error fixing, item rewriting, error diagnosis,
//! and Quality Campaign (worst-N prioritization).
//!
//! Mirrors `backend/ai/{course_generate.py, section_ops.py, resource_fix.py}`,
//! `backend/{ai_fixer.py, quality_campaign.py}`, and `dialogs/ai_error_analyzer.py`.

use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use turna_course_core::{CourseBundle, Lesson, Problem, Section};

use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage};
use crate::pipeline::{score_section_quality, section_json_schema};

/// Edit an existing Section with natural language while strictly preserving its immutable `id`.
pub async fn ai_edit_section(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Section, AiError> {
    let schema = section_json_schema();
    let sys = format!(
        "你是 Turna 课程局部精修专家（目标语言：{language}）。\
         请按用户指令修改给定的 Section JSON，并严格遵守：\
         1. 必须原样保留原有 section.id 及未删除的 unit.id / lesson.id；\
         2. 仅输出合法完整的 Section JSON 对象，不要附加任何解释。"
    );
    let user = format!(
        "【修改指令】：{instruction}\n\n【原 Section JSON】：\n{}",
        serde_json::to_string_pretty(section).unwrap_or_default()
    );
    let val = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            Some(&schema),
            cancel,
        )
        .await?;
    let mut parsed: Section =
        serde_json::from_value(val).map_err(|e| AiError::Json(e.to_string()))?;
    parsed.id = section.id.clone();
    Ok(parsed)
}

/// Edit or regenerate a single Lesson in-place while preserving its immutable `id`.
pub async fn ai_edit_lesson(
    client: &AiClient,
    cfg: &AiConfig,
    lesson: &Lesson,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Lesson, AiError> {
    let sys = format!(
        "你是 Turna 单课教研编辑专家（目标语言：{language}）。\
         请按用户指令修改或重生成给定 Lesson JSON：\
         1. 严格保留 lesson.id = \"{}\"；\
         2. 仅输出合法完整的 Lesson JSON 对象。",
        lesson.id
    );
    let user = format!(
        "【修改指令】：{instruction}\n\n【原 Lesson JSON】：\n{}",
        serde_json::to_string_pretty(lesson).unwrap_or_default()
    );
    let val = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            cancel,
        )
        .await?;
    let mut parsed: Lesson =
        serde_json::from_value(val).map_err(|e| AiError::Json(e.to_string()))?;
    parsed.id = lesson.id.clone();
    Ok(parsed)
}

/// Rewrite a single interaction item JSON (used by Teacher Item AI Chip).
pub async fn ai_rewrite_item(
    client: &AiClient,
    cfg: &AiConfig,
    item: &Value,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Value, AiError> {
    let sys = format!(
        "你是 Turna 单题改写专家（目标语言：{language}）。\
         按指令改写以下单个互动题 JSON，保留合法的 runtimeType 与字段结构，仅输出一个 JSON 对象。"
    );
    let user = format!(
        "【改写指令】：{instruction}\n\n【原题 JSON】：\n{}",
        serde_json::to_string_pretty(item).unwrap_or_default()
    );
    client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            cancel,
        )
        .await
}

/// Fix validation/lint problems for a target Section using AI (mirrors `ai_fixer.py` + `ai_fix_batch.py`).
pub async fn ai_fix_section_problems(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    problems: &[Problem],
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Section, AiError> {
    let prob_lines: Vec<String> = problems
        .iter()
        .map(|p| format!("- [{}] {}", p.path, p.message))
        .collect();
    let instr = format!(
        "请修复以下校验/规范错误，确保修复后完全符合 Turna Schema（严禁修改已有 ID）：\n{}",
        prob_lines.join("\n")
    );
    ai_edit_section(client, cfg, section, &instr, language, cancel).await
}

/// Redact local filesystem paths and ask AI to diagnose a runtime/load/validation error
/// (mirrors `dialogs/ai_error_analyzer.py`).
pub async fn ai_diagnose_error(
    client: &AiClient,
    cfg: &AiConfig,
    raw_error: &str,
    context_note: &str,
    cancel: Option<&AtomicBool>,
) -> Result<String, AiError> {
    let redacted = redact_local_paths(raw_error);
    let prompt = format!(
        "你是 Turna 课程编辑器技术诊断助手。请用简洁中文分析以下报错的根因并给出 2-3 条可立即执行的修复建议：\n\
         上下文：{context_note}\n\
         脱敏报错信息：\n```\n{redacted}\n```"
    );
    client
        .chat_stream(
            cfg,
            crate::config::ModelRole::Chat,
            &[ChatMessage::user(prompt)],
            cancel,
            |_| {},
        )
        .await
}

pub fn redact_local_paths(raw: &str) -> String {
    let re = regex::Regex::new(r#"(?i)[a-z]:\\[^\s"']+|/(?:Users|home)/[^\s"']+"#).ok();
    match re {
        Some(r) => r.replace_all(raw, "<LOCAL_PATH>").to_string(),
        None => raw.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Quality Campaign (worst-N prioritization, mirrors `backend/quality_campaign.py`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityCampaignItem {
    pub section_id: String,
    pub section_name: String,
    pub score: f32,
    pub empty_lessons: usize,
    pub lesson_count: usize,
    pub top_issues: Vec<String>,
}

/// Rank sections by ascending 6-dim quality score and return the worst `limit` sections.
pub fn build_quality_campaign_items(bundle: &CourseBundle, limit: usize) -> Vec<QualityCampaignItem> {
    let mut items: Vec<QualityCampaignItem> = bundle
        .sections
        .iter()
        .map(|sec| {
            let q = score_section_quality(sec);
            QualityCampaignItem {
                section_id: sec.id.clone(),
                section_name: sec.name.clone(),
                score: q.mean,
                empty_lessons: q.empty_lessons,
                lesson_count: q.lesson_count,
                top_issues: q.notes,
            }
        })
        .collect();
    items.sort_by(|a, b| {
        a.score
            .partial_cmp(&b.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.empty_lessons.cmp(&a.empty_lessons))
    });
    items.truncate(limit.max(1));
    items
}
