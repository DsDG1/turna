//! Whole-course planning with deterministic IDs, PDF/DOCX/MD/TXT syllabus heuristic + structured
//! LLM parameter prefill, existing course resource injection, validation-feedback retry loop,
//! token budget tracking, and backward-compatible atomic persistent plan store
//! (`tool/var/course_plans/<plan_id>/plan.json`).
//!
//! Mirrors the retired Python editor, `course_plan_store.py`, and `syllabus_brief.py`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use turna_course_core::{
    find_workspace_or_repo_root, fold_turkish, write_json_atomic, CourseBundle,
};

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
            if self
                .level_from
                .trim()
                .eq_ignore_ascii_case(self.level_to.trim())
            {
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
    #[serde(default, alias = "section_id")]
    pub introduced_in_section: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedSection {
    #[serde(alias = "section_id")]
    pub id: String,
    #[serde(alias = "name")]
    pub title: String,
    pub level: String,
    #[serde(default)]
    pub can_do: String,
    #[serde(default)]
    pub lesson_count: usize,
    #[serde(default)]
    pub new_word_ids: Vec<String>,
    #[serde(default)]
    pub review_word_ids: Vec<String>,
    #[serde(default)]
    pub generated: bool,
    /// Optional Python `plan.json` compatibility metadata
    #[serde(default)]
    pub unit_count: usize,
    #[serde(default)]
    pub lessons_per_unit: usize,
    #[serde(default)]
    pub template_mix: Vec<String>,
    #[serde(default)]
    pub brief: String,
    #[serde(default)]
    pub review_terms: Vec<String>,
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

fn is_legacy_python_plan(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    obj.contains_key("plan_id")
        || obj.contains_key("spec")
        || obj.contains_key("lexicon")
        || obj.contains_key("progress")
}

impl CoursePlan {
    /// Parse BOTH native Rust `plan.json` AND Python `tool/var/course_plans/<id>/plan.json`
    /// (`plan_id`, `spec`, `lexicon`, `sections` with `section_id`/`name`/`unit_count`/
    /// `lessons_per_unit`/`template_mix`/`can_do: Vec<String>`/`brief`/`review_terms`, `progress`).
    pub fn from_json_value(val: &Value, fallback_id: Option<&str>) -> Result<Self, AiError> {
        if !is_legacy_python_plan(val) {
            if let Ok(plan) = serde_json::from_value::<Self>(val.clone()) {
                return Ok(plan);
            }
        }

        let obj = val
            .as_object()
            .ok_or_else(|| AiError::Json("plan.json 根元素不是对象".to_string()))?;

        let id = obj
            .get("id")
            .or_else(|| obj.get("plan_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(fallback_id)
            .unwrap_or("plan-imported")
            .to_string();

        let spec_obj = obj.get("spec").and_then(Value::as_object);
        let raw_sections = obj
            .get("sections")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let level_from = spec_obj
            .and_then(|s| s.get("level_from"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("A1")
            .to_uppercase();
        let level_to = spec_obj
            .and_then(|s| s.get("level_to"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("A2")
            .to_uppercase();

        let title = obj
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                spec_obj
                    .and_then(|s| s.get("topic"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(&id)
            .to_string();

        let spec_can_do = spec_obj
            .and_then(|s| s.get("can_do"))
            .map(value_to_joined_lines)
            .unwrap_or_default();

        let first_lpu = raw_sections
            .first()
            .and_then(|s| s.get("lessons_per_unit"))
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(3);

        let mut params = CoursePlanParams {
            title,
            target_lang: spec_obj
                .and_then(|s| s.get("language"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("tr")
                .to_string(),
            source_lang: spec_obj
                .and_then(|s| s.get("source_language"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Chinese")
                .to_string(),
            level_from,
            level_to,
            cefr_range: String::new(),
            section_count: spec_obj
                .and_then(|s| s.get("section_count"))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or_else(|| raw_sections.len().max(1)),
            lessons_per_section: spec_obj
                .and_then(|s| s.get("lessons_per_section"))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(9),
            lessons_per_unit: first_lpu,
            new_word_budget: spec_obj
                .and_then(|s| s.get("word_budget"))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(240),
            can_do: spec_can_do,
            constraints: spec_obj
                .and_then(|s| s.get("constraints"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            token_budget: obj.get("token_budget").and_then(Value::as_u64).unwrap_or(0),
        };
        params.cefr_range = params.effective_cefr_range();

        let mut global_vocab = Vec::new();
        let mut term_to_wid: HashMap<String, String> = HashMap::new();
        if let Some(arr) = obj
            .get("lexicon")
            .or_else(|| obj.get("global_vocab"))
            .and_then(Value::as_array)
        {
            for (idx, w) in arr.iter().enumerate() {
                let term = w.get("term").and_then(Value::as_str).unwrap_or("").trim();
                if term.is_empty() {
                    continue;
                }
                let wid = w
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("w-{}-{:03}", slugify(term), idx + 1));
                term_to_wid
                    .entry(fold_turkish(term))
                    .or_insert_with(|| wid.clone());
                global_vocab.push(PlannedWord {
                    id: wid,
                    term: term.to_string(),
                    translation: w
                        .get("translation")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    pos: w
                        .get("pos")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    introduced_in_section: w
                        .get("introduced_in_section")
                        .or_else(|| w.get("section_id"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                });
            }
        }

        let progress_map = obj.get("progress").and_then(Value::as_object);
        let mut sections = Vec::new();
        for (idx, s) in raw_sections.iter().enumerate() {
            let sid = s
                .get("id")
                .or_else(|| s.get("section_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("sec-{:02}", idx + 1));
            let sec_title = s
                .get("title")
                .or_else(|| s.get("name"))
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
                .map(value_to_joined_semicolon)
                .unwrap_or_default();
            let unit_count = s
                .get("unit_count")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(2);
            let lessons_per_unit = s
                .get("lessons_per_unit")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(params.lessons_per_unit);
            let lesson_count = s
                .get("lesson_count")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or_else(|| {
                    let prod = unit_count.saturating_mul(lessons_per_unit);
                    if prod > 0 {
                        prod
                    } else {
                        params.lessons_per_section
                    }
                });
            let template_mix = json_string_vec(s.get("template_mix"));
            let brief = s
                .get("brief")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let new_word_ids = json_string_vec(s.get("new_word_ids"));
            let review_terms = json_string_vec(s.get("review_terms"));
            let mut review_word_ids = json_string_vec(s.get("review_word_ids"));
            if review_word_ids.is_empty() && !review_terms.is_empty() {
                for rt in &review_terms {
                    if let Some(wid) = term_to_wid.get(&fold_turkish(rt)) {
                        if !review_word_ids.contains(wid) {
                            review_word_ids.push(wid.clone());
                        }
                    }
                }
            }
            let generated = s
                .get("generated")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| {
                    progress_map
                        .and_then(|pm| pm.get(&sid))
                        .and_then(|p| p.get("status"))
                        .and_then(Value::as_str)
                        .is_some_and(|st| matches!(st, "draft" | "imported"))
                });

            sections.push(PlannedSection {
                id: sid,
                title: sec_title,
                level,
                can_do,
                lesson_count,
                new_word_ids,
                review_word_ids,
                generated,
                unit_count,
                lessons_per_unit,
                template_mix,
                brief,
                review_terms,
            });
        }

        let warnings = json_string_vec(obj.get("warnings"));
        let usage_total_tokens = obj
            .get("usage_total_tokens")
            .or_else(|| obj.get("usage_total"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let syllabus_brief = obj
            .get("syllabus_brief")
            .or_else(|| obj.get("description"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        Ok(Self {
            id,
            params,
            sections,
            global_vocab,
            warnings,
            usage_total_tokens,
            syllabus_brief,
        })
    }
}

fn value_to_joined_lines(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.trim().to_string();
    }
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
    }
    String::new()
}

fn value_to_joined_semicolon(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.trim().to_string();
    }
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("；");
    }
    String::new()
}

fn json_string_vec(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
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

/// Parse a syllabus document locally (heuristic, mirroring `backend/syllabus_brief.py`):
/// extracts unit ladder, CEFR `level_from`/`level_to`, `can_do` objectives,
/// `lessons_per_section`, and `new_word_budget`.
pub fn parse_syllabus_heuristic(text: &str, base: &CoursePlanParams) -> CoursePlan {
    let chapters = split_chapters_auto(text);
    let mut params = base.clone();

    // 1. CEFR level_from / level_to extraction
    static LVL_RE: OnceLock<Regex> = OnceLock::new();
    let lvl_re = LVL_RE
        .get_or_init(|| Regex::new(r"\b(A1|A2|B1|B2|C1|C2)\b").expect("valid CEFR level regex"));
    {
        let mut found_levels: Vec<String> = lvl_re
            .captures_iter(text)
            .map(|c| c[1].to_uppercase())
            .collect();
        if !found_levels.is_empty() {
            found_levels.sort_by_key(|l| cefr_rank(l));
            found_levels.dedup();
            params.level_from = found_levels[0].clone();
            params.level_to = found_levels[found_levels.len() - 1].clone();
            params.cefr_range = params.effective_cefr_range();
        }
    }

    // 2. Can-do objectives extraction
    static CAN_DO_RE: OnceLock<Regex> = OnceLock::new();
    let can_do_re = CAN_DO_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^\s*(?:[-*•·]|\d+[\.\)])?\s*(?:能|可以|能够|会|掌握|学会|can\b|be able to|öğrenci|öğrenebilir|yapabilir)",
        )
        .expect("valid can-do regex")
    });
    {
        let mut can_do_lines: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for line in text.lines() {
            let stripped = line
                .trim()
                .trim_start_matches(['-', '*', '•', '·', ' '])
                .trim();
            let char_len = stripped.chars().count();
            if stripped.is_empty() || !(4..=180).contains(&char_len) {
                continue;
            }
            let is_can_do =
                can_do_re.is_match(line) || (stripped.contains("目标") && char_len <= 90);
            if is_can_do {
                let clipped: String = stripped.chars().take(90).collect();
                let key = clipped.to_lowercase();
                if seen.insert(key) {
                    can_do_lines.push(clipped);
                }
                if can_do_lines.len() >= 12 {
                    break;
                }
            }
        }
        if !can_do_lines.is_empty() {
            params.can_do = can_do_lines.join("\n");
        }
    }

    // 3. Lessons per section / unit extraction
    static LPU_RE: OnceLock<Regex> = OnceLock::new();
    let lpu_re = LPU_RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:每\s*(?:单元|章|节|課|课)\s*(\d{1,2})\s*(?:课|课时|学时))|(?:(\d{1,2})\s*lessons?\s*per\s*(?:unit|section))",
        )
        .expect("valid lessons-per-unit regex")
    });
    if let Some(cap) = lpu_re.captures(text) {
        if let Some(m) = cap.get(1).or_else(|| cap.get(2)) {
            if let Ok(n) = m.as_str().parse::<usize>() {
                params.lessons_per_section = n.clamp(1, 60);
            }
        }
    }

    // 4. Word budget extraction (`词汇量 800`, `800 words`, `800 kelime`)
    static WB_RE: OnceLock<Regex> = OnceLock::new();
    let wb_re = WB_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:词汇量\s*[:：]?\s*(\d{2,4}))|(?:(\d{2,4})\s*(?:words|kelime|词))")
            .expect("valid word-budget regex")
    });
    if let Some(cap) = wb_re.captures(text) {
        if let Some(m) = cap.get(1).or_else(|| cap.get(2)) {
            if let Ok(n) = m.as_str().parse::<usize>() {
                params.new_word_budget = n.clamp(20, 5000);
            }
        }
    }

    if !chapters.is_empty() {
        params.section_count = chapters.len().clamp(1, 24);
        let order_hint: Vec<String> = chapters
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{}. {}", i + 1, c.title))
            .collect();
        params.constraints = format!("按纲领单元顺序编排：\n{}", order_hint.join("\n"));
    }

    let from_rank = cefr_rank(&params.level_from);
    let to_rank = cefr_rank(&params.level_to).max(from_rank);

    let sections: Vec<PlannedSection> = if chapters.is_empty() {
        (1..=params.section_count)
            .map(|i| PlannedSection {
                id: format!("sec-{i:02}"),
                title: format!("Section {i}"),
                level: cefr_for_range(i, params.section_count, from_rank, to_rank),
                can_do: String::new(),
                lesson_count: params.lessons_per_section,
                new_word_ids: Vec::new(),
                review_word_ids: Vec::new(),
                generated: false,
                unit_count: 2,
                lessons_per_unit: params.lessons_per_unit,
                template_mix: vec!["intro".to_string(), "practice".to_string()],
                brief: String::new(),
                review_terms: Vec::new(),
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
                level: cefr_for_range(idx + 1, total, from_rank, to_rank),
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
                unit_count: 2,
                lessons_per_unit: params.lessons_per_unit,
                template_mix: vec!["intro".to_string(), "practice".to_string()],
                brief: String::new(),
                review_terms: Vec::new(),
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

/// Use LLM to distill a plain-language syllabus brief from raw PDF/DOCX/MD/TXT teaching outline.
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

/// Structured LLM syllabus parameter extraction returning a JSON-prefilled `CoursePlanParams`
/// covering all fields (`title`, `level_from`, `level_to`, `section_count`, `lessons_per_section`,
/// `new_word_budget`, `can_do`, `constraints`). Falls back to heuristic on non-cancel errors
/// (mirrors `backend/syllabus_brief.py:ai_brief`).
pub async fn ai_refine_syllabus_params(
    client: &AiClient,
    cfg: &AiConfig,
    raw_text: &str,
    base: &CoursePlanParams,
    cancel: Option<&AtomicBool>,
) -> Result<CoursePlanParams, AiError> {
    let heuristic_plan = parse_syllabus_heuristic(raw_text, base);
    let mut out = heuristic_plan.params;
    let units_hint: Vec<String> = heuristic_plan
        .sections
        .iter()
        .map(|s| s.title.clone())
        .collect();
    let hint_json = serde_json::to_string(&json!({
        "units": units_hint,
        "level_from": out.level_from,
        "level_to": out.level_to,
        "section_count": out.section_count,
    }))
    .unwrap_or_default();

    let excerpt: String = raw_text.chars().take(12000).collect();
    let prompt = format!(
        "Read the teaching syllabus below and return the parameters a course planner needs.\n\n\
         Target language: {}\n\
         Source language: {}\n\n\
         Return STRICT JSON with this shape:\n\
         {{\"topic\":\"...\",\"level_from\":\"A1\",\"level_to\":\"A2\",\"section_count\":6,\
         \"lessons_per_section\":9,\"word_budget\":240,\"can_do\":[\"能...\"],\"units\":[\"Unit 1\"],\
         \"constraints\":\"hard requirements\"}}\n\n\
         Heuristic pre-read cross-check: {hint_json}\n\n\
         Syllabus:\n{excerpt}",
        out.target_lang, out.source_lang
    );

    let mut run_cfg = cfg.clone();
    run_cfg.temperature = 0.2;
    match client
        .chat_json(
            &run_cfg,
            &[
                ChatMessage::system(
                    "You are a language-course planning assistant. You output ONLY valid JSON, no prose, no markdown fences.",
                ),
                ChatMessage::user(prompt),
            ],
            None,
            cancel,
        )
        .await
    {
        Ok(raw) => {
            if let Some(topic) = raw
                .get("topic")
                .or_else(|| raw.get("title"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.title = topic.to_string();
            }
            if let Some(lf) = raw.get("level_from").and_then(Value::as_str) {
                if let Some(norm) = normalize_cefr(lf) {
                    out.level_from = norm;
                }
            }
            if let Some(lt) = raw.get("level_to").and_then(Value::as_str) {
                if let Some(norm) = normalize_cefr(lt) {
                    out.level_to = norm;
                }
            }
            if cefr_rank(&out.level_to) < cefr_rank(&out.level_from) {
                std::mem::swap(&mut out.level_from, &mut out.level_to);
            }
            out.cefr_range = out.effective_cefr_range();

            let units_vec = json_string_vec(raw.get("units"));
            if !units_vec.is_empty() {
                out.section_count = units_vec.len().clamp(1, 24);
            } else if let Some(sc) = raw.get("section_count").and_then(Value::as_u64) {
                out.section_count = (sc as usize).clamp(1, 24);
            }
            if let Some(lps) = raw.get("lessons_per_section").and_then(Value::as_u64) {
                out.lessons_per_section = (lps as usize).clamp(1, 60);
            }
            if let Some(wb) = raw
                .get("word_budget")
                .or_else(|| raw.get("new_word_budget"))
                .and_then(Value::as_u64)
            {
                out.new_word_budget = (wb as usize).clamp(0, 5000);
            }
            if let Some(cd) = raw.get("can_do") {
                let joined = value_to_joined_lines(cd);
                if !joined.is_empty() {
                    out.can_do = joined;
                }
            }
            if let Some(cons) = raw
                .get("constraints")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.constraints = cons.to_string();
            }
            Ok(out)
        }
        Err(AiError::Cancelled) => Err(AiError::Cancelled),
        Err(_) => Ok(out),
    }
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
                warnings.push(format!("章节 {} 的复习词 `{rw}` 未在前面章节引入", sec.id));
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

fn normalize_cefr(level: &str) -> Option<String> {
    let u = level.trim().to_uppercase();
    matches!(u.as_str(), "A1" | "A2" | "B1" | "B2" | "C1" | "C2").then_some(u)
}

fn rank_to_cefr(rank: u8) -> &'static str {
    match rank {
        1 => "A1",
        2 => "A2",
        3 => "B1",
        4 => "B2",
        5 => "C1",
        _ => "C2",
    }
}

fn cefr_for_range(idx_1based: usize, total: usize, from_rank: u8, to_rank: u8) -> String {
    if total <= 1 || from_rank >= to_rank {
        return rank_to_cefr(from_rank).to_string();
    }
    let span = (to_rank - from_rank) as f32;
    let pos = (idx_1based.saturating_sub(1)) as f32 / (total - 1) as f32;
    let r = (from_rank as f32 + span * pos).round() as u8;
    rank_to_cefr(r.clamp(from_rank, to_rank)).to_string()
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

    /// Load a single plan by `plan_id`, seamlessly accepting both Rust and Python `plan.json` layouts.
    pub fn load(&self, plan_id: &str) -> Option<CoursePlan> {
        let path = self.root.join(plan_id).join("plan.json");
        let raw = fs::read_to_string(path).ok()?;
        let val: Value = serde_json::from_str(&raw).ok()?;
        CoursePlan::from_json_value(&val, Some(plan_id)).ok()
    }

    /// Load all plans in the store directory (both Rust and Python `plan.json` formats).
    pub fn load_all(&self) -> Vec<CoursePlan> {
        self.list_plans()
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
            if let Ok(raw) = fs::read_to_string(&p) {
                if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                    let dir_name = entry.file_name().to_string_lossy().to_string();
                    if let Ok(plan) = CoursePlan::from_json_value(&val, Some(&dir_name)) {
                        out.push(plan);
                    }
                }
            }
        }
        out.sort_by(|a, b| a.params.title.cmp(&b.params.title));
        out
    }

    pub fn delete_plan(&self, plan_id: &str) -> Result<(), AiError> {
        let trimmed = plan_id.trim();
        if trimmed.is_empty()
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed.contains("..")
            || trimmed.contains('\0')
        {
            return Err(AiError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("非法规划 ID，拒绝删除: {plan_id}"),
            )));
        }
        let dir = self.root.join(trimmed);
        if dir.exists() {
            let canon_root = fs::canonicalize(&self.root)?;
            let canon_dir = fs::canonicalize(&dir)?;
            if !canon_dir.starts_with(&canon_root) || canon_dir == canon_root {
                return Err(AiError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("规划路径越界，拒绝删除: {plan_id}"),
                )));
            }
            fs::remove_dir_all(&canon_dir)?;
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
/// duplication, running a real validation-feedback retry loop on `validate_course_plan` errors
/// before falling back to heuristic parsing, populating `introduced_in_section`, and assigning
/// deterministic IDs).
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
         2. 章节 CEFR 等级按顺序单调不降；\
         3. 总词汇预算约 {} 词，每个新词仅在首现章节引入一次，review_word_ids 只能引用前面章节已引入的词；\
         4. 所有 word_id 必须来自 global_vocab。",
        params.target_lang,
        params.source_lang,
        params.section_count.clamp(2, 24),
        params.lessons_per_section.clamp(2, 8),
        params.new_word_budget.max(20)
    );
    let base_user = format!(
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

    let max_attempts = cfg.max_retries.clamp(1, 3) + 1;
    let mut prev_errors: Vec<String> = Vec::new();
    let mut best_plan: Option<CoursePlan> = None;

    for attempt in 0..max_attempts {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }
        let user_prompt = if prev_errors.is_empty() {
            base_user.clone()
        } else {
            format!(
                "{base_user}\n\n## 上次大纲未通过校验（第 {attempt} 轮反馈），请逐项修正后重新输出完整 JSON：\n- {}",
                prev_errors.join("\n- ")
            )
        };
        let val = client
            .chat_json(
                cfg,
                &[ChatMessage::system(&sys), ChatMessage::user(&user_prompt)],
                None,
                cancel,
            )
            .await?;

        let (global_vocab, sections) = parse_course_plan_response(&val, &params);
        if sections.is_empty() {
            prev_errors = vec!["返回缺少非空 sections 数组".to_string()];
            continue;
        }

        let after_tokens = client.usage.snapshot().total_tokens;
        let mut candidate = CoursePlan {
            id: format!("plan-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            params: params.clone(),
            sections,
            global_vocab,
            warnings: Vec::new(),
            usage_total_tokens: after_tokens.saturating_sub(before_tokens),
            syllabus_brief: String::new(),
        };
        assign_deterministic_plan_ids(&mut candidate);
        let warns = validate_course_plan(&candidate);
        // Structural errors (level downgrade, duplicate new words, review-before-introduce) trigger retry
        let structural_errs: Vec<String> = warns
            .iter()
            .filter(|w| !w.contains("新词预算偏低"))
            .cloned()
            .collect();
        candidate.warnings = warns;

        if structural_errs.is_empty() {
            return Ok(candidate);
        }
        prev_errors = structural_errs;
        best_plan = Some(candidate);
    }

    if let Some(mut plan) = best_plan {
        let after_tokens = client.usage.snapshot().total_tokens;
        plan.usage_total_tokens = after_tokens.saturating_sub(before_tokens);
        return Ok(plan);
    }

    Ok(parse_syllabus_heuristic(syllabus_hint, &params))
}

fn parse_course_plan_response(
    val: &Value,
    params: &CoursePlanParams,
) -> (Vec<PlannedWord>, Vec<PlannedSection>) {
    let mut global_vocab = Vec::new();
    if let Some(arr) = val
        .get("global_vocab")
        .or_else(|| val.get("lexicon"))
        .and_then(Value::as_array)
    {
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
                pos: v
                    .get("pos")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                introduced_in_section: v
                    .get("introduced_in_section")
                    .or_else(|| v.get("section_id"))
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
                .or_else(|| s.get("name"))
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
                .map(value_to_joined_semicolon)
                .unwrap_or_default();
            let unit_count = s
                .get("unit_count")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(2);
            let lessons_per_unit = s
                .get("lessons_per_unit")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(params.lessons_per_unit);
            let lesson_count = s
                .get("lesson_count")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(params.lessons_per_section);
            let new_word_ids = json_string_vec(s.get("new_word_ids"));
            let review_word_ids = json_string_vec(s.get("review_word_ids"));
            let template_mix = json_string_vec(s.get("template_mix"));
            let brief = s
                .get("brief")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let review_terms = json_string_vec(s.get("review_terms"));
            sections.push(PlannedSection {
                id: String::new(),
                title,
                level,
                can_do,
                lesson_count,
                new_word_ids,
                review_word_ids,
                generated: false,
                unit_count,
                lessons_per_unit,
                template_mix,
                brief,
                review_terms,
            });
        }
    }
    (global_vocab, sections)
}
