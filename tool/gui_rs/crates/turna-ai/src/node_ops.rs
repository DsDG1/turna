//! Single-node AI editing (Section / Unit / Lesson / Item), local draft regeneration,
//! batch validation error grouping & fixing, streamed error diagnosis with op-log context
//! & full path/secret redaction, and Quality Campaign prioritization.
//!
//! Mirrors `backend/ai/{course_generate.py, section_ops.py, resource_fix.py}`,
//! `backend/{ai_fixer.py, ai_fix_batch.py, quality_campaign.py}`, and `dialogs/ai_error_analyzer.py`.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use turna_course_core::{CourseBundle, Lesson, Problem, Section, Unit};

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

/// Edit or regenerate a single Unit in-place while strictly preserving its immutable `id`
/// and leaving sibling Units untouched.
pub async fn ai_edit_unit(
    client: &AiClient,
    cfg: &AiConfig,
    unit: &Unit,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Unit, AiError> {
    let sys = format!(
        "你是 Turna 单元教研编辑专家（目标语言：{language}）。\
         请按用户指令修改或重生成给定 Unit JSON：\
         1. 严格保留 unit.id = \"{}\" 与既有课时的 id；\
         2. 仅输出合法完整的 Unit JSON 对象，不要附加任何解释。",
        unit.id
    );
    let user = format!(
        "【修改指令】：{instruction}\n\n【原 Unit JSON】：\n{}",
        serde_json::to_string_pretty(unit).unwrap_or_default()
    );
    let val = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            cancel,
        )
        .await?;
    let mut parsed: Unit =
        serde_json::from_value(val).map_err(|e| AiError::Json(e.to_string()))?;
    parsed.id = unit.id.clone();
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

/// Regenerate a single Lesson inside a Section draft, returning the updated Section.
#[allow(clippy::too_many_arguments)]
pub async fn regenerate_lesson_in_section(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    unit_id: &str,
    lesson_id: &str,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Section, AiError> {
    let target_lesson = section
        .units
        .iter()
        .find(|u| u.id == unit_id)
        .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
        .ok_or_else(|| AiError::Json(format!("未找到目标课时 {unit_id}/{lesson_id}")))?;
    let new_lesson =
        ai_edit_lesson(client, cfg, target_lesson, instruction, language, cancel).await?;
    let mut updated = section.clone();
    if let Some(l) = updated
        .units
        .iter_mut()
        .find(|u| u.id == unit_id)
        .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
    {
        *l = new_lesson;
    }
    Ok(updated)
}

/// Regenerate a single Unit inside a Section draft, returning the updated Section.
pub async fn regenerate_unit_in_section(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    unit_id: &str,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Section, AiError> {
    let target_unit = section
        .units
        .iter()
        .find(|u| u.id == unit_id)
        .ok_or_else(|| AiError::Json(format!("未找到目标单元 {unit_id}")))?;
    let new_unit = ai_edit_unit(client, cfg, target_unit, instruction, language, cancel).await?;
    let mut updated = section.clone();
    if let Some(u) = updated.units.iter_mut().find(|u| u.id == unit_id) {
        *u = new_unit;
    }
    Ok(updated)
}

/// Rewrite a single interaction item JSON (used by Teacher Item AI Chip & Experience OS).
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

/// Group validation/lint problems by section ID (or `"_global"` for cross-section/resource files)
/// so batch AI fixing dispatches cleanly per section (mirrors `ai_fix_batch.py`).
pub fn group_problems_for_fix(
    bundle: &CourseBundle,
    problems: &[Problem],
) -> BTreeMap<String, Vec<Problem>> {
    let mut groups: BTreeMap<String, Vec<Problem>> = BTreeMap::new();
    for p in problems {
        let mut matched_sid: Option<String> = None;
        for sec in &bundle.sections {
            let file_marker = format!("sections/{}.json", sec.id);
            if p.path.contains(&file_marker)
                || p.path.contains(&sec.id)
                || p.message.contains(&sec.id)
            {
                matched_sid = Some(sec.id.clone());
                break;
            }
            for u in &sec.units {
                if p.path.contains(&u.id) || u.lessons.iter().any(|l| p.path.contains(&l.id)) {
                    matched_sid = Some(sec.id.clone());
                    break;
                }
            }
            if matched_sid.is_some() {
                break;
            }
        }
        let key = matched_sid.unwrap_or_else(|| "_global".to_string());
        groups.entry(key).or_default().push(p.clone());
    }
    groups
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

/// Redact local filesystem paths (both backslash and forward-slash Windows/Unix paths)
/// plus Bearer/API key tokens before sending logs to AI.
pub fn redact_local_paths(raw: &str) -> String {
    let mut out = raw.to_string();
    if let Ok(re_path) =
        regex::Regex::new(r#"(?i)[a-z]:[\\/][^\s"'<>|]+|/(?:Users|home|var|opt)/[^\s"'<>|]+"#)
    {
        out = re_path.replace_all(&out, "<LOCAL_PATH>").to_string();
    }
    if let Ok(re_secret) =
        regex::Regex::new(r#"(?i)(?:sk-[a-z0-9_-]{12,}|Bearer\s+[a-z0-9._-]{8,})"#)
    {
        out = re_secret.replace_all(&out, "<REDACTED_SECRET>").to_string();
    }
    out
}

/// Streamed error diagnosis with automatic path/secret redaction + last 80 op-log lines.
pub async fn ai_diagnose_error_stream<F>(
    client: &AiClient,
    cfg: &AiConfig,
    raw_error: &str,
    context_note: &str,
    recent_op_logs: &[String],
    cancel: Option<&AtomicBool>,
    on_chunk: F,
) -> Result<String, AiError>
where
    F: FnMut(&str),
{
    let redacted = redact_local_paths(raw_error);
    let logs_block = if recent_op_logs.is_empty() {
        String::new()
    } else {
        let tail: Vec<String> = recent_op_logs
            .iter()
            .rev()
            .take(80)
            .rev()
            .map(|l| redact_local_paths(l))
            .collect();
        format!("\n最近操作日志（已脱敏，最多 80 条）：\n```\n{}\n```", tail.join("\n"))
    };
    let prompt = format!(
        "你是 Turna 课程编辑器技术诊断助手。请用简洁中文分析以下报错的根因并给出 2-3 条可立即执行的修复建议：\n\
         上下文：{context_note}\n\
         脱敏报错信息：\n```\n{redacted}\n```{logs_block}"
    );
    client
        .chat_stream(
            cfg,
            crate::config::ModelRole::Chat,
            &[ChatMessage::user(prompt)],
            cancel,
            on_chunk,
        )
        .await
}

/// Convenience wrapper without streaming/op-logs.
pub async fn ai_diagnose_error(
    client: &AiClient,
    cfg: &AiConfig,
    raw_error: &str,
    context_note: &str,
    cancel: Option<&AtomicBool>,
) -> Result<String, AiError> {
    ai_diagnose_error_stream(client, cfg, raw_error, context_note, &[], cancel, |_| {}).await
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
    pub empty_lesson_ids: Vec<String>,
    pub lesson_count: usize,
    pub top_issues: Vec<String>,
}

/// Rank sections by ascending 6-dim quality score (optionally filtering to `< threshold` or
/// having empty lessons) and return the worst `limit` sections.
pub fn build_quality_campaign_items(bundle: &CourseBundle, limit: usize) -> Vec<QualityCampaignItem> {
    build_quality_campaign_items_filtered(bundle, limit, None)
}

pub fn build_quality_campaign_items_filtered(
    bundle: &CourseBundle,
    limit: usize,
    max_score_threshold: Option<f32>,
) -> Vec<QualityCampaignItem> {
    let mut items: Vec<QualityCampaignItem> = bundle
        .sections
        .iter()
        .filter_map(|sec| {
            let q = score_section_quality(sec);
            let empty_lesson_ids: Vec<String> = sec
                .units
                .iter()
                .flat_map(|u| u.lessons.iter())
                .filter(|l| l.is_empty())
                .map(|l| l.id.clone())
                .collect();
            if let Some(th) = max_score_threshold {
                if q.mean >= th && empty_lesson_ids.is_empty() {
                    return None;
                }
            }
            Some(QualityCampaignItem {
                section_id: sec.id.clone(),
                section_name: sec.name.clone(),
                score: q.mean,
                empty_lessons: q.empty_lessons,
                empty_lesson_ids,
                lesson_count: q.lesson_count,
                top_issues: q.notes,
            })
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
