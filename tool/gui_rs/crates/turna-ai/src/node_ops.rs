//! Single-node AI editing (Section / Unit / Lesson / Item with pedagogy injection & schema
//! normalization), local draft regeneration with ID preservation and per-lesson validation,
//! granular node-level batch validation grouping & hint-guided fixing, streamed error diagnosis
//! with op-log context & full path/secret redaction, and Quality Campaign prioritization.
//!
//! Mirrors `backend/ai/{course_generate.py, section_ops.py, resource_fix.py}`,
//! `backend/{ai_fixer.py, ai_fix_batch.py, error_mapper.py, quality_campaign.py}`, and
//! `dialogs/ai_error_analyzer.py`.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use turna_course_core::{
    normalize_item, pedagogy_prompt_block, CourseBundle, Lesson, Problem, Section, Unit,
};

use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage};
use crate::pipeline::{score_section_quality, section_json_schema, validate_section_with_native};

/// Edit an existing Section with natural language while strictly preserving its immutable `id`
/// and injecting canonical Turna pedagogy constraints.
pub async fn ai_edit_section(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Section, AiError> {
    let schema = section_json_schema();
    let level = section.level.as_deref().unwrap_or("A1");
    let pedagogy = pedagogy_prompt_block(level, language, "mixed");
    let scope = crate::ai_scope::resolve_edit_scope_in_section(instruction, section);
    let mut scope_hint = String::new();
    if !scope.targets.is_empty() {
        let target_ids: Vec<String> = scope
            .targets
            .iter()
            .take(12)
            .map(|t| format!("{} `{}` ({})", t.kind, t.id, t.label))
            .collect();
        scope_hint = format!(
            "\n\n【解析作用域】：{}\n限定目标节点 ID：{}\n请仅针对以上限定目标实施修改，其余节点保持原封不动。",
            crate::ai_scope::format_scope_resolution(&scope),
            target_ids.join(", ")
        );
    }
    let spiral = crate::pipeline::evaluate_unit_spiral(section);
    let mut spiral_hint = String::new();
    if !spiral.unsurfaced.is_empty()
        && (instruction.contains("螺旋") || instruction.to_ascii_lowercase().contains("spiral"))
    {
        let terms: Vec<String> = spiral
            .unsurfaced
            .iter()
            .take(8)
            .map(|w| format!("{}({})", w.term, w.word_id))
            .collect();
        spiral_hint = format!(
            "\n\n【螺旋复现检测】：以下词汇首次引入后尚未在后续课时复现：{}\n",
            terms.join("、")
        );
    }
    let genre_hint = if !crate::ai_genre::genre_tags_in_text(instruction).is_empty() {
        format!("\n\n{}", crate::ai_genre::genre_prompt_block())
    } else {
        String::new()
    };
    let sys = format!(
        "你是 Turna 课程局部精修专家（目标语言：{language}，CEFR：{level}）。\
         请按用户指令修改给定的 Section JSON，并严格遵守：\
         1. 必须原样保留原有 section.id 及未删除的 unit.id / lesson.id / 资源 id；\
         2. 仅输出合法完整的 Section JSON 对象，不要附加任何解释。\n\n{pedagogy}{genre_hint}"
    );
    let user = format!(
        "【修改指令】：{instruction}{scope_hint}{spiral_hint}\n\n【原 Section JSON】：\n{}",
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

/// Edit or regenerate a single Unit in-place while strictly preserving its immutable `id`,
/// sibling Units, and injecting canonical Turna pedagogy constraints.
pub async fn ai_edit_unit(
    client: &AiClient,
    cfg: &AiConfig,
    unit: &Unit,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Unit, AiError> {
    let pedagogy = pedagogy_prompt_block("A1", language, "mixed");
    let genre_hint = if !crate::ai_genre::genre_tags_in_text(instruction).is_empty() {
        format!("\n\n{}", crate::ai_genre::genre_prompt_block())
    } else {
        String::new()
    };
    let sys = format!(
        "你是 Turna 单元教研编辑专家（目标语言：{language}）。\
         请按用户指令修改或重生成给定 Unit JSON：\
         1. 严格保留 unit.id = \"{}\" 与既有课时的 id；\
         2. 仅输出合法完整的 Unit JSON 对象，不要附加任何解释。\n\n{pedagogy}{genre_hint}",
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
    let mut parsed: Unit = serde_json::from_value(val).map_err(|e| AiError::Json(e.to_string()))?;
    parsed.id = unit.id.clone();
    // Preserve existing lesson IDs in positional order when the model accidentally mutates them
    for (orig, edited) in unit.lessons.iter().zip(parsed.lessons.iter_mut()) {
        if !orig.id.trim().is_empty() {
            edited.id = orig.id.clone();
        }
    }
    Ok(parsed)
}

/// Edit or regenerate a single Lesson in-place while preserving its immutable `id`
/// and injecting canonical Turna pedagogy constraints for its template.
pub async fn ai_edit_lesson(
    client: &AiClient,
    cfg: &AiConfig,
    lesson: &Lesson,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Lesson, AiError> {
    let tpl = lesson.template.as_deref().unwrap_or("intro");
    let pedagogy = pedagogy_prompt_block("A1", language, tpl);
    let genre_hint = if !crate::ai_genre::genre_tags_in_text(instruction).is_empty() {
        format!("\n\n{}", crate::ai_genre::genre_prompt_block())
    } else {
        String::new()
    };
    let sys = format!(
        "你是 Turna 单课教研编辑专家（目标语言：{language}，课型模板：{tpl}）。\
         请按用户指令修改或重生成给定 Lesson JSON：\
         1. 严格保留 lesson.id = \"{}\" 与 template = \"{tpl}\"；\
         2. 仅输出合法完整的 Lesson JSON 对象。\n\n{pedagogy}{genre_hint}",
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
    if parsed
        .template
        .as_deref()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        parsed.template = lesson.template.clone();
    }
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

/// Regenerate every Lesson inside a target Unit in-place, preserving every existing lesson ID,
/// validating each regenerated lesson with `NativeCourseValidator` (retrying once on validation
/// errors), and leaving sibling Units untouched (mirrors `section_ops.py:regenerate_unit_in_section`).
pub async fn regenerate_unit_in_section(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    unit_id: &str,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Section, AiError> {
    let unit_idx = section
        .units
        .iter()
        .position(|u| u.id == unit_id)
        .ok_or_else(|| AiError::Json(format!("未找到目标单元 {unit_id}")))?;

    if section.units[unit_idx].lessons.is_empty() {
        let new_unit = ai_edit_unit(
            client,
            cfg,
            &section.units[unit_idx],
            instruction,
            language,
            cancel,
        )
        .await?;
        let mut updated = section.clone();
        updated.units[unit_idx] = new_unit;
        return Ok(updated);
    }

    let mut updated = section.clone();
    let lesson_count = updated.units[unit_idx].lessons.len();

    for li in 0..lesson_count {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }
        let lid = updated.units[unit_idx].lessons[li].id.clone();

        let mut candidate = ai_edit_lesson(
            client,
            cfg,
            &updated.units[unit_idx].lessons[li],
            instruction,
            language,
            cancel,
        )
        .await?;
        candidate.id = lid.clone();

        // Swap candidate into `updated` in-place for validation (no full Section clone per lesson).
        std::mem::swap(&mut updated.units[unit_idx].lessons[li], &mut candidate);
        let lesson_errs: Vec<String> = validate_section_with_native(&updated, language)
            .into_iter()
            .filter(|e| e.contains(&lid))
            .collect();
        if !lesson_errs.is_empty() {
            let retry_instr = format!(
                "{instruction}\n\n上次生成的课时未通过结构校验，请逐项修复并严格保留 id=\"{lid}\"：\n- {}",
                lesson_errs.join("\n- ")
            );
            match ai_edit_lesson(
                client,
                cfg,
                &updated.units[unit_idx].lessons[li],
                &retry_instr,
                language,
                cancel,
            )
            .await
            {
                Ok(mut fixed) => {
                    fixed.id = lid;
                    updated.units[unit_idx].lessons[li] = fixed;
                }
                Err(AiError::Cancelled) => {
                    // Restore original lesson on cancellation rollback
                    std::mem::swap(&mut updated.units[unit_idx].lessons[li], &mut candidate);
                    return Err(AiError::Cancelled);
                }
                Err(_) => {
                    // Keep first regenerated candidate in place (matches previous behavior)
                }
            }
        }
    }

    Ok(updated)
}

/// Rewrite a single interaction item JSON (used by Teacher Item AI Chip & Experience OS),
/// injecting pedagogy constraints, preserving immutable `id` & `runtimeType`, and running
/// `turna_course_core::normalize_item` on the result (mirrors `section_ops.py:request_item_transform`).
pub async fn ai_rewrite_item(
    client: &AiClient,
    cfg: &AiConfig,
    item: &Value,
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Value, AiError> {
    let orig_id = item
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let orig_rt = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let pedagogy = pedagogy_prompt_block("A1", language, "practice");
    let sys = format!(
        "你是 Turna 单题改写专家（目标语言：{language}）。\
         按指令改写以下单个互动题 JSON，严格保留原有 id 与 runtimeType 及合法字段结构，仅输出一个 JSON 对象。\n\n{pedagogy}"
    );
    let user = format!(
        "【改写指令】：{instruction}\n\n【原题 JSON】：\n{}",
        serde_json::to_string_pretty(item).unwrap_or_default()
    );
    let mut parsed = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            cancel,
        )
        .await?;

    if let Some(obj) = parsed.as_object_mut() {
        if let Some(id) = orig_id {
            obj.insert("id".to_string(), Value::String(id));
        }
        if let Some(rt) = orig_rt {
            obj.insert("runtimeType".to_string(), Value::String(rt));
        }
    }
    normalize_item(&mut parsed);
    Ok(parsed)
}

/// Granular problem grouping entry matching `backend/ai_fix_batch.py` + `error_mapper.py`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeProblemGroup {
    /// `"lesson"` | `"unit"` | `"section"` | `"global"`
    pub kind: String,
    pub section_id: String,
    pub unit_id: String,
    pub lesson_id: String,
    pub node_id: String,
    pub problems: Vec<Problem>,
}

/// Group validation/lint problems by most-specific course node `(kind, section_id, unit_id, lesson_id)`
/// in first-seen order (mirrors `backend/ai_fix_batch.py:group_problems_for_fix`).
pub fn group_problems_by_node(
    bundle: &CourseBundle,
    problems: &[Problem],
) -> Vec<NodeProblemGroup> {
    static PATH_RE: OnceLock<Regex> = OnceLock::new();
    let path_re = PATH_RE.get_or_init(|| {
        Regex::new(
            r"section:(?P<section>[^\s/]+)(?:/unit:(?P<unit>[^\s/]+))?(?:/lesson:(?P<lesson>[^\s/]+))?",
        )
        .expect("valid problem path regex")
    });

    let mut order: Vec<(String, String, String, String)> = Vec::new();
    let mut buckets: HashMap<(String, String, String, String), Vec<Problem>> = HashMap::new();

    for p in problems {
        let key = resolve_problem_node_key(bundle, p, Some(path_re));
        if !buckets.contains_key(&key) {
            order.push(key.clone());
        }
        buckets.entry(key).or_default().push(p.clone());
    }

    order
        .into_iter()
        .filter_map(|key| {
            let probs = buckets.remove(&key)?;
            let (kind, section_id, unit_id, lesson_id) = key;
            let node_id = match kind.as_str() {
                "lesson" => lesson_id.clone(),
                "unit" => unit_id.clone(),
                "section" => section_id.clone(),
                _ => "_global".to_string(),
            };
            Some(NodeProblemGroup {
                kind,
                section_id,
                unit_id,
                lesson_id,
                node_id,
                problems: probs,
            })
        })
        .collect()
}

fn resolve_problem_node_key(
    bundle: &CourseBundle,
    p: &Problem,
    path_re: Option<&Regex>,
) -> (String, String, String, String) {
    // 1. Structured CLI/validator path (`section:s1/unit:u1/lesson:l1`)
    if let Some(re) = path_re {
        if let Some(cap) = re.captures(&p.path) {
            let sid = cap
                .name("section")
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            let uid = cap
                .name("unit")
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            let lid = cap
                .name("lesson")
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            if !lid.is_empty() {
                return ("lesson".to_string(), sid, uid, lid);
            }
            if !uid.is_empty() {
                return ("unit".to_string(), sid, uid, String::new());
            }
            if !sid.is_empty() {
                return ("section".to_string(), sid, String::new(), String::new());
            }
        }
    }

    // 2. Tree match against bundle IDs (most specific first: lesson -> unit -> section)
    for sec in &bundle.sections {
        for u in &sec.units {
            for l in &u.lessons {
                if !l.id.is_empty() && (p.path.contains(&l.id) || p.message.contains(&l.id)) {
                    return (
                        "lesson".to_string(),
                        sec.id.clone(),
                        u.id.clone(),
                        l.id.clone(),
                    );
                }
            }
            if !u.id.is_empty() && (p.path.contains(&u.id) || p.message.contains(&u.id)) {
                return (
                    "unit".to_string(),
                    sec.id.clone(),
                    u.id.clone(),
                    String::new(),
                );
            }
        }
        let file_marker = format!("sections/{}.json", sec.id);
        if !sec.id.is_empty()
            && (p.path.contains(&file_marker)
                || p.path.contains(&sec.id)
                || p.message.contains(&sec.id))
        {
            return (
                "section".to_string(),
                sec.id.clone(),
                String::new(),
                String::new(),
            );
        }
    }

    (
        "global".to_string(),
        String::new(),
        String::new(),
        String::new(),
    )
}

/// Group validation/lint problems by section ID (or `"_global"` for cross-section/resource files)
/// so legacy callers continue working seamlessly.
pub fn group_problems_for_fix(
    bundle: &CourseBundle,
    problems: &[Problem],
) -> BTreeMap<String, Vec<Problem>> {
    let mut groups: BTreeMap<String, Vec<Problem>> = BTreeMap::new();
    for ng in group_problems_by_node(bundle, problems) {
        let key = if ng.section_id.is_empty() {
            "_global".to_string()
        } else {
            ng.section_id
        };
        groups.entry(key).or_default().extend(ng.problems);
    }
    groups
}

/// Build the correction instruction block for validation/lint problems with an optional
/// high-priority custom user hint (mirrors `backend/ai_fixer.py:build_correction_prompt`).
pub fn build_problem_fix_instruction(problems: &[Problem], user_hint: Option<&str>) -> String {
    let prob_lines: Vec<String> = problems
        .iter()
        .map(|p| format!("- [{}] {}", p.path, p.message))
        .collect();
    let mut instr = format!(
        "请修复以下校验/规范错误，确保修复后完全符合 Turna Schema（严禁修改已有 ID）：\n{}",
        prob_lines.join("\n")
    );
    if let Some(hint) = user_hint.map(str::trim).filter(|s| !s.is_empty()) {
        instr.push_str(&format!(
            "\n\n## 额外用户指引 (优先级高)\n用户提供了以下修正指导/线索，请务必遵守并结合修正：\n- {hint}"
        ));
    }
    instr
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
    ai_fix_node_problems_with_hint(
        client, cfg, section, None, None, problems, None, language, cancel,
    )
    .await
}

/// Fix validation/lint problems for a specific node (`lesson`, `unit`, or whole `section`)
/// with an optional high-priority custom user fix hint.
#[allow(clippy::too_many_arguments)]
pub async fn ai_fix_node_problems_with_hint(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    unit_id: Option<&str>,
    lesson_id: Option<&str>,
    problems: &[Problem],
    user_hint: Option<&str>,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Section, AiError> {
    let instr = build_problem_fix_instruction(problems, user_hint);
    match (
        unit_id.map(str::trim).filter(|s| !s.is_empty()),
        lesson_id.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(uid), Some(lid)) => {
            regenerate_lesson_in_section(client, cfg, section, uid, lid, &instr, language, cancel)
                .await
        }
        (Some(uid), None) => {
            regenerate_unit_in_section(client, cfg, section, uid, &instr, language, cancel).await
        }
        _ => ai_edit_section(client, cfg, section, &instr, language, cancel).await,
    }
}

/// Redact local filesystem paths (both backslash and forward-slash Windows/Unix paths)
/// plus Bearer/API key tokens before sending logs to AI.
pub fn redact_local_paths(raw: &str) -> String {
    static RE_PATH: OnceLock<Regex> = OnceLock::new();
    static RE_SECRET: OnceLock<Regex> = OnceLock::new();
    let re_path = RE_PATH.get_or_init(|| {
        Regex::new(r#"(?i)[a-z]:[\\/][^\s"'<>|]+|/(?:Users|home|var|opt)/[^\s"'<>|]+"#)
            .expect("valid local path regex")
    });
    let re_secret = RE_SECRET.get_or_init(|| {
        Regex::new(r#"(?i)(?:sk-[a-z0-9_-]{12,}|Bearer\s+[a-z0-9._-]{8,})"#)
            .expect("valid secret regex")
    });
    let step1 = re_path.replace_all(raw, "<LOCAL_PATH>");
    re_secret
        .replace_all(&step1, "<REDACTED_SECRET>")
        .into_owned()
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
        format!(
            "\n最近操作日志（已脱敏，最多 80 条）：\n```\n{}\n```",
            tail.join("\n")
        )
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
pub fn build_quality_campaign_items(
    bundle: &CourseBundle,
    limit: usize,
) -> Vec<QualityCampaignItem> {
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
