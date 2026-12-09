//! Whole-course planning with deterministic IDs, PDF/DOCX/MD/TXT syllabus heuristic + LLM brief
//! import, existing course resource injection, token budget tracking, validation warnings,
//! and atomic persistent plan store (`tool/var/course_plans/<plan_id>/`).
//!
//! Mirrors `tool/gui/src/backend/ai/course_plan.py` & `course_plan_store.py`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use turna_course_core::{find_workspace_or_repo_root, write_json_atomic, CourseBundle};

use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage};
use crate::textbook::{slugify, split_chapters_auto};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CoursePlanParams {
    pub title: String,
    pub target_lang: String,
    pub source_lang: String,
    pub level_from: String,
    pub level_to: String,
    pub cefr_range: String,
    pub section_count: usize,
    pub lessons_per_section: usize,
    pub lessons_per_unit: usize,
    pub new_word_budget: usize,
    pub can_do: String,
    pub constraints: String,
    pub token_budget: u64,
}

impl Default for CoursePlanParams {
    fn default() -> Self {
        Self {
            title: "新土耳其语 A1 规划".to_string(),
            target_lang: "tr".to_string(),
            source_lang: "Chinese".to_string(),
            level_from: "A1".to_string(),
            level_to: "A2".to_string(),
            cefr_range: "A1-A2".to_string(),
            section_count: 6,
            lessons_per_section: 4,
            lessons_per_unit: 3,
            new_word_budget: 180,
            can_do: String::new(),
            constraints: String::new(),
            token_budget: 0,
        }
    }
}

impl CoursePlanParams {
    pub fn effective_cefr_range(&self) -> String {
        if !self.level_from.trim().is_empty() && !self.level_to.trim().is_empty() {
            if self.level_from.trim().eq_ignore_ascii_case(self.level_to.trim()) {
                self.level_from.trim().to_uppercase()
            } else {
                format!(
                    "{}-{}",
                    self.level_from.trim().to_uppercase(),
                    self.level_to.trim().to_uppercase()
                )
            }
        } else if !self.cefr_range.trim().is_empty() {
            self.cefr_range.trim().to_string()
        } else {
            "A1-A2".to_string()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedWord {
    pub id: String,
    pub term: String,
    pub translation: String,
    #[serde(default)]
    pub pos: String,
    #[serde(default)]
    pub introduced_in_section: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedSection {
    pub id: String,
    pub title: String,
    pub level: String,
    pub can_do: String,
    pub lesson_count: usize,
    pub new_word_ids: Vec<String>,
    pub review_word_ids: Vec<String>,
    #[serde(default)]
    pub generated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoursePlan {
    pub id: String,
    pub params: CoursePlanParams,
    pub sections: Vec<PlannedSection>,
    pub global_vocab: Vec<PlannedWord>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub usage_total_tokens: u64,
    #[serde(default)]
    pub syllabus_brief: String,
}

/// Resolve the default Course Plan storage root (`<repo>/tool/var/course_plans` when in Turna repo).
pub fn default_course_plans_root(course_dir: Option<&Path>, fallback_root: PathBuf) -> PathBuf {
    if let Some(dir) = course_dir {
        if let Some(repo) = find_workspace_or_repo_root(dir) {
            if repo.join("tool").is_dir() {
                return repo.join("tool").join("var").join("course_plans");
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors() {
            if anc.join("pubspec.yaml").is_file() && anc.join("tool").is_dir() {
                return anc.join("tool").join("var").join("course_plans");
            }
        }
    }
    fallback_root
}

/// Parse a syllabus document locally (heuristic) to prefill `CoursePlanParams` and initial sections.
pub fn parse_syllabus_heuristic(text: &str, base: &CoursePlanParams) -> CoursePlan {
    let chapters = split_chapters_auto(text);
    let mut params = base.clone();
    if !chapters.is_empty() {
        params.section_count = chapters.len().clamp(1, 24);
        let order_hint: Vec<String> = chapters
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{}. {}", i + 1, c.title))
            .collect();
        params.constraints = format!("按纲领单元顺序编排：\n{}", order_hint.join("\n"));
    }

    let sections: Vec<PlannedSection> = if chapters.is_empty() {
        (1..=params.section_count)
            .map(|i| PlannedSection {
                id: format!("sec-{i:02}"),
                title: format!("Section {i}"),
                level: cefr_for_index(i, params.section_count),
                can_do: String::new(),
                lesson_count: params.lessons_per_section,
                new_word_ids: Vec::new(),
                review_word_ids: Vec::new(),
                generated: false,
            })
            .collect()
    } else {
        let total = chapters.len();
        chapters
            .iter()
            .enumerate()
            .map(|(idx, ch)| PlannedSection {
                id: format!("sec-{:02}", idx + 1),
                title: ch.title.clone(),
                level: cefr_for_index(idx + 1, total),
                can_do: ch
                    .markdown
                    .lines()
                    .nth(1)
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(80)
                    .collect(),
                lesson_count: params.lessons_per_section,
                new_word_ids: Vec::new(),
                review_word_ids: Vec::new(),
                generated: false,
            })
            .collect()
    };

    let mut plan = CoursePlan {
        id: format!("plan-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
        params,
        sections,
        global_vocab: Vec::new(),
        warnings: Vec::new(),
        usage_total_tokens: 0,
        syllabus_brief: String::new(),
    };
    plan.warnings = validate_course_plan(&plan);
    plan
}

/// Use LLM to distill a structured syllabus brief from raw PDF/DOCX/MD/TXT teaching outline.
pub async fn ai_extract_syllabus_brief(
    client: &AiClient,
    cfg: &AiConfig,
    raw_text: &str,
    cancel: Option<&AtomicBool>,
) -> Result<String, AiError> {
    let excerpt: String = raw_text.chars().take(8000).collect();
    let prompt = format!(
        "请阅读以下教学大纲/教材目录，用 200 字以内提炼结构化课程摘要（包含：目标 CEFR 范围、主要交际主题顺序、建议章节数与核心语法主线）：\n\n{excerpt}"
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

/// Assign deterministic IDs (`sec-01`, `w-<slug>-001`) to sections & words, AND populate
/// `introduced_in_section` accurately from each section's `new_word_ids`.
pub fn assign_deterministic_plan_ids(plan: &mut CoursePlan) {
    let mut old_to_new_sec: HashMap<String, String> = HashMap::new();
    for (idx, sec) in plan.sections.iter_mut().enumerate() {
        let new_id = format!("sec-{:02}", idx + 1);
        if !sec.id.is_empty() {
            old_to_new_sec.insert(sec.id.clone(), new_id.clone());
        }
        sec.id = new_id;
    }

    // Infer each word's introducing section from `sections[i].new_word_ids` BEFORE remapping word IDs
    let mut first_intro_by_old_wid: HashMap<String, String> = HashMap::new();
    for sec in &plan.sections {
        for wid in &sec.new_word_ids {
            first_intro_by_old_wid
                .entry(wid.clone())
                .or_insert_with(|| sec.id.clone());
        }
    }

    let mut old_to_new_word: HashMap<String, String> = HashMap::new();
    for (idx, w) in plan.global_vocab.iter_mut().enumerate() {
        let old_wid = w.id.clone();
        let new_id = format!("w-{}-{:03}", slugify(&w.term), idx + 1);
        old_to_new_word.insert(old_wid.clone(), new_id.clone());
        w.id = new_id;

        if let Some(inferred) = first_intro_by_old_wid.get(&old_wid) {
            w.introduced_in_section = inferred.clone();
        } else if let Some(mapped) = old_to_new_sec.get(&w.introduced_in_section) {
            w.introduced_in_section = mapped.clone();
        } else if w.introduced_in_section.trim().is_empty() {
            if let Some(first_sec) = plan.sections.first() {
                w.introduced_in_section = first_sec.id.clone();
            }
        }
    }

    for sec in &mut plan.sections {
        for wid in &mut sec.new_word_ids {
            if let Some(m) = old_to_new_word.get(wid) {
                *wid = m.clone();
            }
        }
        for wid in &mut sec.review_word_ids {
            if let Some(m) = old_to_new_word.get(wid) {
                *wid = m.clone();
            }
        }
    }
}

/// Validate a course plan (monotonic CEFR levels, unique new words, review words introduced earlier).
pub fn validate_course_plan(plan: &CoursePlan) -> Vec<String> {
    let mut warnings = Vec::new();
    if plan.sections.is_empty() {
        warnings.push("大纲没有任何章节".to_string());
        return warnings;
    }

    let mut prev_rank = 0u8;
    let mut introduced_so_far: HashSet<&str> = HashSet::new();

    for sec in &plan.sections {
        let rank = cefr_rank(&sec.level);
        if rank < prev_rank {
            warnings.push(format!(
                "章节 {} ({}) 的 CEFR 等级低于前一章",
                sec.id, sec.level
            ));
        }
        prev_rank = prev_rank.max(rank);

        for rw in &sec.review_word_ids {
            if !introduced_so_far.contains(rw.as_str()) {
                warnings.push(format!(
                    "章节 {} 的复习词 `{rw}` 未在前面章节引入",
                    sec.id
                ));
            }
        }
        for nw in &sec.new_word_ids {
            if !introduced_so_far.insert(nw.as_str()) {
                warnings.push(format!("新词 `{nw}` 在章节 {} 重复引入", sec.id));
            }
        }
    }

    if plan.params.new_word_budget < plan.sections.len() * 5 {
        warnings.push("全课程新词预算偏低（建议每章至少 5 词）".to_string());
    }
    warnings
}

fn cefr_for_index(idx_1based: usize, total: usize) -> String {
    if total <= 3 || idx_1based <= total / 2 {
        "A1".to_string()
    } else if idx_1based <= (total * 3) / 4 {
        "A2".to_string()
    } else {
        "B1".to_string()
    }
}

fn cefr_rank(level: &str) -> u8 {
    match level.trim().to_uppercase().as_str() {
        "A1" => 1,
        "A2" => 2,
        "B1" => 3,
        "B2" => 4,
        "C1" => 5,
        "C2" => 6,
        _ => 1,
    }
}

/// Persistent store for course plans & per-section drafts (`<root>/<plan_id>/plan.json`).
pub struct CoursePlanStore {
    root: PathBuf,
}

impl CoursePlanStore {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
        }
    }

    pub fn save_plan(&self, plan: &CoursePlan) -> Result<PathBuf, AiError> {
        let dir = self.root.join(&plan.id);
        fs::create_dir_all(dir.join("drafts"))?;
        let path = dir.join("plan.json");
        write_json_atomic(&path, plan)
            .map_err(|e| AiError::Io(std::io::Error::other(e.to_string())))?;
        Ok(path)
    }

    pub fn save_section_draft(
        &self,
        plan_id: &str,
        section_id: &str,
        draft: &Value,
    ) -> Result<PathBuf, AiError> {
        let dir = self.root.join(plan_id).join("drafts");
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{section_id}.json"));
        write_json_atomic(&path, draft)
            .map_err(|e| AiError::Io(std::io::Error::other(e.to_string())))?;
        Ok(path)
    }

    pub fn load_section_draft(&self, plan_id: &str, section_id: &str) -> Option<Value> {
        let path = self
            .root
            .join(plan_id)
            .join("drafts")
            .join(format!("{section_id}.json"));
        let raw = fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn list_plans(&self) -> Vec<CoursePlan> {
        let mut out = Vec::new();
        let Ok(rd) = fs::read_dir(&self.root) else {
            return out;
        };
        for entry in rd.flatten() {
            let p = entry.path().join("plan.json");
            if let Ok(raw) = fs::read_to_string(p) {
                if let Ok(plan) = serde_json::from_str::<CoursePlan>(&raw) {
                    out.push(plan);
                }
            }
        }
        out.sort_by(|a, b| a.params.title.cmp(&b.params.title));
        out
    }

    pub fn delete_plan(&self, plan_id: &str) -> Result<(), AiError> {
        let dir = self.root.join(plan_id);
        if dir.exists() {
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }
}

/// Generate a complete `CoursePlan` via LLM without existing course context.
pub async fn ai_generate_course_plan(
    client: &AiClient,
    cfg: &AiConfig,
    params: CoursePlanParams,
    syllabus_hint: &str,
    cancel: Option<&AtomicBool>,
) -> Result<CoursePlan, AiError> {
    ai_generate_course_plan_with_context(client, cfg, params, syllabus_hint, None, cancel).await
}

/// Generate a complete `CoursePlan` via LLM (injecting existing course vocabulary to avoid
/// duplication, retrying once if outline returns empty sections, populating `introduced_in_section`,
/// and running deterministic ID assignment + validation).
pub async fn ai_generate_course_plan_with_context(
    client: &AiClient,
    cfg: &AiConfig,
    mut params: CoursePlanParams,
    syllabus_hint: &str,
    existing_course: Option<&CourseBundle>,
    cancel: Option<&AtomicBool>,
) -> Result<CoursePlan, AiError> {
    let before_tokens = client.usage.snapshot().total_tokens;
    let cefr = params.effective_cefr_range();
    params.cefr_range = cefr.clone();

    let existing_vocab_note = existing_course
        .map(|b| {
            let terms: Vec<String> = b
                .vocab
                .iter()
                .take(80)
                .map(|w| format!("{}({})", w.term, w.translation))
                .collect();
            if terms.is_empty() {
                String::new()
            } else {
                format!(
                    "\n当前课程已有词汇（请复用或衔接，避免同义重复造词）：{}\n",
                    terms.join("、")
                )
            }
        })
        .unwrap_or_default();

    let sys = format!(
        "你是 Turna 整门课程架构师。请为语言 `{}`（母语讲解：`{}`，CEFR：`{cefr}`）设计一份完整的整门课程规划 JSON。\
         输出结构必须是 JSON 对象：\
         {{\"global_vocab\":[{{\"id\":\"w-xxx\",\"term\":\"...\",\"translation\":\"...\",\"pos\":\"noun\"}}],\
         \"sections\":[{{\"title\":\"...\",\"level\":\"A1\",\"can_do\":\"...\",\"lesson_count\":4,\"new_word_ids\":[\"w-xxx\"],\"review_word_ids\":[\"w-yyy\"]}}]}}。\
         要求：\
         1. 生成 {} 个循序渐进的章节，每章约 {} 课时；\
         2. 总词汇预算约 {} 词，每章引入新词并在后续章节通过 review_word_ids 安排螺旋复习；\
         3. 所有 word_id 必须来自 global_vocab。",
        params.target_lang,
        params.source_lang,
        params.section_count.clamp(2, 24),
        params.lessons_per_section.clamp(2, 8),
        params.new_word_budget.max(20)
    );
    let user = format!(
        "课程名称：{}\n总体 Can-Do：{}\n额外约束：{}\n{}教学纲领/参考：\n{}",
        params.title,
        params.can_do,
        params.constraints,
        existing_vocab_note,
        if syllabus_hint.trim().is_empty() {
            "（无固定纲领，请按 CEFR 交际场景标准编排）"
        } else {
            syllabus_hint
        }
    );

    let mut val = client
        .chat_json(
            cfg,
            &[ChatMessage::system(&sys), ChatMessage::user(&user)],
            None,
            cancel,
        )
        .await?;

    let mut parsed = parse_course_plan_response(&val, &params);
    if parsed.1.is_empty() {
        // Retry once if LLM returned empty sections
        val = client
            .chat_json(
                cfg,
                &[
                    ChatMessage::system(format!("{sys}\n上次返回缺少 sections 数组，请务必输出非空 sections！")),
                    ChatMessage::user(&user),
                ],
                None,
                cancel,
            )
            .await?;
        parsed = parse_course_plan_response(&val, &params);
    }

    let (global_vocab, sections) = parsed;
    if sections.is_empty() {
        return Ok(parse_syllabus_heuristic(syllabus_hint, &params));
    }

    let after_tokens = client.usage.snapshot().total_tokens;
    let mut plan = CoursePlan {
        id: format!("plan-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
        params,
        sections,
        global_vocab,
        warnings: Vec::new(),
        usage_total_tokens: after_tokens.saturating_sub(before_tokens),
        syllabus_brief: String::new(),
    };
    assign_deterministic_plan_ids(&mut plan);
    plan.warnings = validate_course_plan(&plan);
    Ok(plan)
}

fn parse_course_plan_response(
    val: &Value,
    params: &CoursePlanParams,
) -> (Vec<PlannedWord>, Vec<PlannedSection>) {
    let mut global_vocab = Vec::new();
    if let Some(arr) = val.get("global_vocab").and_then(Value::as_array) {
        for (idx, v) in arr.iter().enumerate() {
            let term = v.get("term").and_then(Value::as_str).unwrap_or("").trim();
            if term.is_empty() {
                continue;
            }
            let id = v
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("w-plan-{:03}", idx + 1));
            global_vocab.push(PlannedWord {
                id,
                term: term.to_string(),
                translation: v
                    .get("translation")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                pos: v.get("pos").and_then(Value::as_str).unwrap_or("").to_string(),
                introduced_in_section: v
                    .get("introduced_in_section")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
        }
    }

    let mut sections = Vec::new();
    if let Some(arr) = val.get("sections").and_then(Value::as_array) {
        for s in arr {
            let title = s
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("未命名章节")
                .to_string();
            let level = s
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("A1")
                .to_string();
            let can_do = s
                .get("can_do")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .or_else(|| {
                    s.get("can_do").and_then(Value::as_array).map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("；")
                    })
                })
                .unwrap_or_default();
            let lesson_count = s
                .get("lesson_count")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(params.lessons_per_section);
            let new_word_ids: Vec<String> = s
                .get("new_word_ids")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let review_word_ids: Vec<String> = s
                .get("review_word_ids")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            sections.push(PlannedSection {
                id: String::new(),
                title,
                level,
                can_do,
                lesson_count,
                new_word_ids,
                review_word_ids,
                generated: false,
            });
        }
    }
    (global_vocab, sections)
}
