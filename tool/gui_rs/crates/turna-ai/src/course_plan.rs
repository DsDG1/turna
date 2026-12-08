//! Whole-course planning with deterministic IDs, syllabus heuristic import,
//! validation warnings, and persistent plan store (`tool/var/course_plans/<plan_id>/`).
//!
//! Mirrors `tool/gui/src/backend/ai/course_plan.py` & `course_plan_store.py`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::AiError;
use crate::textbook::{slugify, split_chapters_auto};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoursePlanParams {
    pub title: String,
    pub target_lang: String,
    pub source_lang: String,
    pub cefr_range: String,
    pub section_count: usize,
    pub lessons_per_section: usize,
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
            cefr_range: "A1-A2".to_string(),
            section_count: 6,
            lessons_per_section: 4,
            new_word_budget: 180,
            can_do: String::new(),
            constraints: String::new(),
            token_budget: 0,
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
    };
    plan.warnings = validate_course_plan(&plan);
    plan
}

/// Assign deterministic IDs (`sec-01`, `w-<slug>-001`) to sections & words.
pub fn assign_deterministic_plan_ids(plan: &mut CoursePlan) {
    let mut old_to_new_sec: HashMap<String, String> = HashMap::new();
    for (idx, sec) in plan.sections.iter_mut().enumerate() {
        let new_id = format!("sec-{:02}", idx + 1);
        old_to_new_sec.insert(sec.id.clone(), new_id.clone());
        sec.id = new_id;
    }

    let mut old_to_new_word: HashMap<String, String> = HashMap::new();
    for (idx, w) in plan.global_vocab.iter_mut().enumerate() {
        let new_id = format!("w-{}-{:03}", slugify(&w.term), idx + 1);
        old_to_new_word.insert(w.id.clone(), new_id.clone());
        w.id = new_id;
        if let Some(mapped) = old_to_new_sec.get(&w.introduced_in_section) {
            w.introduced_in_section = mapped.clone();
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
        let tmp = dir.join("plan.json.tmp");
        let text =
            serde_json::to_string_pretty(plan).map_err(|e| AiError::Json(e.to_string()))?;
        fs::write(&tmp, format!("{text}\n"))?;
        fs::rename(&tmp, &path)?;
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
        let text =
            serde_json::to_string_pretty(draft).map_err(|e| AiError::Json(e.to_string()))?;
        fs::write(&path, format!("{text}\n"))?;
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
