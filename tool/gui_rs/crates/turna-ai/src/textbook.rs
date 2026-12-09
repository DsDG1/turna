//! Textbook loading (MD/TXT/DOCX), heuristic document profiling, smart chapter splitting,
//! sliding-window slicing, knowledge merging, and Workshop project persistence.
//!
//! Mirrors `document_profile.py`, `markdown_chopper.py`, `knowledge_extractor.py`,
//! `knowledge_merger.py`, and `textbook_project.py`.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentKind {
    Textbook,
    Grammar,
    Dialogue,
    Reading,
    Syllabus,
}

impl DocumentKind {
    pub fn label(self) -> &'static str {
        match self {
            DocumentKind::Textbook => "教材",
            DocumentKind::Grammar => "语法书",
            DocumentKind::Dialogue => "对话书",
            DocumentKind::Reading => "阅读材料",
            DocumentKind::Syllabus => "教学纲领 / 课程大纲",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DocumentKind::Textbook => "textbook",
            DocumentKind::Grammar => "grammar",
            DocumentKind::Dialogue => "dialogue",
            DocumentKind::Reading => "reading",
            DocumentKind::Syllabus => "syllabus",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentProfile {
    pub kind: DocumentKind,
    pub confidence: f32,
    pub reason: String,
}

/// Deterministic keyword-weighted heuristic matching `document_profile.py`.
pub fn profile_document(text: &str) -> DocumentProfile {
    let lower = text.to_lowercase();
    let specs: &[(DocumentKind, &[(&str, f32)])] = &[
        (
            DocumentKind::Syllabus,
            &[
                ("教学大纲", 3.0),
                ("教学纲领", 3.0),
                ("课程大纲", 3.0),
                ("课程标准", 3.0),
                ("教学目标", 2.5),
                ("学习目标", 2.5),
                ("课程安排", 2.0),
                ("syllabus", 3.0),
                ("curriculum", 2.0),
                ("learning outcome", 2.5),
                ("can-do", 2.0),
                ("ders izlencesi", 3.0),
                ("öğrenme çıktısı", 2.5),
                ("ünite hedefleri", 2.0),
            ],
        ),
        (
            DocumentKind::Grammar,
            &[
                ("语法", 2.0),
                ("时态", 2.0),
                ("变位", 2.5),
                ("词法", 2.0),
                ("句法", 2.0),
                ("grammar", 2.0),
                ("conjugation", 2.5),
                ("çekim", 2.0),
                ("ekler", 1.5),
            ],
        ),
        (
            DocumentKind::Dialogue,
            &[
                ("对话", 2.0),
                ("diyalog", 2.0),
                ("情景会话", 2.5),
                ("口语", 1.5),
                ("dialogue", 2.0),
                ("conversation", 1.5),
            ],
        ),
        (
            DocumentKind::Reading,
            &[
                ("阅读", 2.0),
                ("短文", 1.5),
                ("阅读材料", 2.5),
                ("reading passage", 2.0),
                ("okuma", 1.5),
            ],
        ),
    ];

    let mut best_kind = DocumentKind::Textbook;
    let mut best_score = 0.0f32;
    let mut total_score = 0.0f32;
    let mut best_hits: Vec<&str> = Vec::new();

    for &(kind, kws) in specs {
        let mut score = 0.0f32;
        let mut hits = Vec::new();
        for &(kw, weight) in kws {
            if lower.contains(kw) {
                score += weight;
                hits.push(kw);
            }
        }
        total_score += score;
        if score > best_score {
            best_score = score;
            best_kind = kind;
            best_hits = hits;
        }
    }

    if best_score < 2.0 {
        return DocumentProfile {
            kind: DocumentKind::Textbook,
            confidence: 0.35,
            reason: "未命中特定体裁强关键词，默认按通用教材处理".to_string(),
        };
    }

    let confidence = if total_score > 0.0 {
        (best_score / total_score).clamp(0.45, 0.98)
    } else {
        0.5
    };
    DocumentProfile {
        kind: best_kind,
        confidence,
        reason: format!(
            "命中 {} 关键词：{}",
            best_kind.label(),
            best_hits.into_iter().take(5).collect::<Vec<_>>().join("、")
        ),
    }
}

/// Load plain text from `.md`, `.txt`, or `.docx` (extracts `word/document.xml`).
pub fn load_source_text(path: impl AsRef<Path>) -> Result<String, AiError> {
    let p = path.as_ref();
    let ext = p
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    if ext == "docx" {
        return extract_docx_text(p);
    }
    Ok(fs::read_to_string(p)?)
}

fn extract_docx_text(path: &Path) -> Result<String, AiError> {
    let file = fs::File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| AiError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
    let mut xml_file = archive
        .by_name("word/document.xml")
        .map_err(|e| AiError::Io(std::io::Error::new(std::io::ErrorKind::NotFound, e)))?;
    let mut xml = String::new();
    xml_file.read_to_string(&mut xml)?;

    let mut reader = Reader::from_str(&xml);
    let mut out = String::new();
    let mut in_text = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                if e.name().as_ref().ends_with(b":t") || e.name().as_ref() == b"t" {
                    in_text = true;
                }
            }
            Ok(Event::End(e)) => {
                let n = e.name();
                if n.as_ref().ends_with(b":t") || n.as_ref() == b"t" {
                    in_text = false;
                } else if n.as_ref().ends_with(b":p") || n.as_ref() == b"p" {
                    out.push('\n');
                }
            }
            Ok(Event::Text(t)) if in_text => {
                if let Ok(s) = t.unescape() {
                    out.push_str(&s);
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(AiError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    e,
                )))
            }
            _ => {}
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chapter {
    pub idx: usize,
    pub level: usize,
    pub title: String,
    pub slug: String,
    pub markdown: String,
}

pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "ch".to_string()
    } else {
        trimmed.chars().take(32).collect()
    }
}

/// Promote plain-text unit lines (`Ünite 1`, `Bölüm 2`, `1. Title`, `**Bold**`) to `##` headings.
pub fn promote_plain_headings(text: &str) -> String {
    let unit_re = Regex::new(
        r"(?i)^\s*(Ünite|Unite|Bölüm|Bolum|Ders|Unit|Lesson|Chapter|Module|单元|模块|第\s*\d+\s*[章节课])\b(.*)$",
    )
    .unwrap();
    let num_re = Regex::new(r"^\s*(\d{1,2}(?:\.\d{1,2})?)\s*[\.\)、:：]\s+(\S.*)$").unwrap();
    let bold_re = Regex::new(r"^\s*(?:\*\*|__)(.+?)(?:\*\*|__)\s*$").unwrap();

    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() || trimmed.chars().count() > 90 {
            out.push(line.to_string());
            continue;
        }
        let ends_sentence = matches!(
            trimmed.chars().last(),
            Some('。' | '！' | '？' | '.' | '!' | '?' | '；' | ';')
        );
        if !ends_sentence && (unit_re.is_match(trimmed) || num_re.is_match(trimmed)) {
            out.push(format!("## {trimmed}"));
        } else if let Some(caps) = bold_re.captures(trimmed) {
            let inner = caps[1].trim();
            if !inner.is_empty() && inner.chars().count() <= 60 {
                out.push(format!("## {inner}"));
            } else {
                out.push(line.to_string());
            }
        } else {
            out.push(line.to_string());
        }
    }
    out.join("\n")
}

/// Automatically split a textbook/syllabus document into chapters.
pub fn split_chapters_auto(raw: &str) -> Vec<Chapter> {
    let promoted = promote_plain_headings(raw);
    let heading_re = Regex::new(r"^(#{1,3})\s+(.+?)\s*#*\s*$").unwrap();
    let lines: Vec<&str> = promoted.lines().collect();

    let mut headings: Vec<(usize, usize, String)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(c) = heading_re.captures(line) {
            headings.push((i, c[1].len(), c[2].trim().to_string()));
        }
    }

    // Prefer level 2; fallback to level 1 if there are no level 2 headings.
    let target_level = if headings.iter().any(|h| h.1 == 2) {
        2
    } else if headings.iter().any(|h| h.1 == 1) {
        1
    } else {
        return if raw.trim().is_empty() {
            Vec::new()
        } else {
            vec![Chapter {
                idx: 1,
                level: 2,
                title: "全文".to_string(),
                slug: "full-text".to_string(),
                markdown: raw.to_string(),
            }]
        };
    };

    let mut chapters = Vec::new();
    for (hi, &(line_i, level, ref title)) in headings.iter().enumerate() {
        if level != target_level {
            continue;
        }
        let mut end = lines.len();
        for &(nxt_line, nxt_level, _) in &headings[hi + 1..] {
            if nxt_level <= level {
                end = nxt_line;
                break;
            }
        }
        let body = lines[line_i..end].join("\n");
        let idx = chapters.len() + 1;
        chapters.push(Chapter {
            idx,
            level,
            title: title.clone(),
            slug: slugify(title),
            markdown: body,
        });
    }
    chapters
}

/// Slice a long chapter into overlapping paragraph-aligned windows for LLM extraction.
pub fn slice_chapter_windows(
    markdown: &str,
    window_chars: usize,
    overlap_chars: usize,
) -> Vec<String> {
    if window_chars == 0 || markdown.chars().count() <= window_chars {
        return vec![markdown.to_string()];
    }
    let paras: Vec<&str> = markdown.split("\n\n").collect();
    let mut windows = Vec::new();
    let mut cur = String::new();

    for p in paras {
        let p_len = p.chars().count();
        let cur_len = cur.chars().count();
        if cur_len > 0 && cur_len + p_len + 2 > window_chars {
            windows.push(cur.clone());
            // Keep trailing overlap characters
            let tail: String = cur
                .chars()
                .rev()
                .take(overlap_chars)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            cur = if tail.is_empty() {
                p.to_string()
            } else {
                format!("{tail}\n\n{p}")
            };
        } else {
            if !cur.is_empty() {
                cur.push_str("\n\n");
            }
            cur.push_str(p);
        }
    }
    if !cur.trim().is_empty() {
        windows.push(cur);
    }
    windows
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeItem {
    pub id: String,
    /// `"vocab"`, `"expression"`, or `"grammar"`
    pub kind: String,
    pub term: String,
    pub translation: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub chapter_idx: usize,
    #[serde(default = "default_true")]
    pub selected: bool,
}

fn default_true() -> bool {
    true
}

/// Deduplicate & merge knowledge items extracted from sliding windows, assigning deterministic IDs.
pub fn merge_extracted_knowledge(chapter: &Chapter, raw_items: Vec<KnowledgeItem>) -> Vec<KnowledgeItem> {
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::new();
    let mut w_seq = 0usize;
    let mut e_seq = 0usize;
    let mut g_seq = 0usize;

    for mut item in raw_items {
        let term_clean = item.term.trim().to_string();
        if term_clean.is_empty() {
            continue;
        }
        let key = (item.kind.clone(), term_clean.to_lowercase());
        if !seen.insert(key) {
            continue;
        }
        item.term = term_clean;
        item.chapter_idx = chapter.idx;
        let prefix = match item.kind.as_str() {
            "expression" => {
                e_seq += 1;
                format!("ch-{}-e{:03}", chapter.slug, e_seq)
            }
            "grammar" => {
                g_seq += 1;
                format!("ch-{}-g{:03}", chapter.slug, g_seq)
            }
            _ => {
                w_seq += 1;
                item.kind = "vocab".to_string();
                format!("ch-{}-w{:03}", chapter.slug, w_seq)
            }
        };
        item.id = prefix;
        out.push(item);
    }
    out
}

/// Extract knowledge items from a chapter via LLM, with sliding windows and automatic
/// `standard` -> `vocab_only` cascade fallback on failure.
pub async fn extract_chapter_knowledge(
    client: &AiClient,
    cfg: &AiConfig,
    chapter: &Chapter,
    target_lang: &str,
    source_lang: &str,
    doc_kind: DocumentKind,
    custom_prompt: Option<&str>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<(Vec<KnowledgeItem>, bool), AiError> {
    let windows = slice_chapter_windows(&chapter.markdown, 3500, 300);
    let mut all_items = Vec::new();
    let mut cascaded = false;

    for win in &windows {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }
        let sys = match custom_prompt.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => p.to_string(),
            None => format!(
                "You are a language textbook knowledge extractor ({target_lang} <-> {source_lang}, document kind: {}). \
                 Output ONLY valid JSON with keys `vocab` (array of {{term, translation, notes}}), \
                 `expressions` (array of {{term, translation, notes}}), and \
                 `grammar` (array of {{title, summary}}). Never fabricate target forms not grounded in text.",
                doc_kind.as_str()
            ),
        };
        let msgs = vec![
            ChatMessage::system(sys),
            ChatMessage::user(format!("Chapter: {}\n\n{}", chapter.title, win)),
        ];
        let val = match client.chat_json(cfg, &msgs, None, cancel).await {
            Ok(v) => v,
            Err(AiError::Cancelled) => return Err(AiError::Cancelled),
            Err(_) => {
                // Cascade fallback: vocab_only
                cascaded = true;
                let fallback_msgs = vec![
                    ChatMessage::system(format!(
                        "Extract ONLY vocabulary pairs ({target_lang} -> {source_lang}) as JSON: {{\"vocab\": [{{\"term\": \"...\", \"translation\": \"...\"}}]}}"
                    )),
                    ChatMessage::user(win.clone()),
                ];
                client.chat_json(cfg, &fallback_msgs, None, cancel).await?
            }
        };
        all_items.extend(parse_knowledge_json(&val, chapter.idx));
    }

    Ok((merge_extracted_knowledge(chapter, all_items), cascaded))
}

#[derive(Debug, Clone)]
pub struct ExtractionQualitySummary {
    pub total_items: usize,
    pub vocab_count: usize,
    pub expression_count: usize,
    pub grammar_count: usize,
    pub missing_translation: usize,
    pub duplicate_terms: usize,
    pub course_collisions: Vec<String>,
}

/// Evaluate extracted knowledge quality and cross-course vocabulary/expression collisions
/// (mirrors `extraction_quality.py` + `knowledge_merger.py`).
pub fn analyze_extraction_quality(
    project: &TextbookProject,
    bundle: Option<&turna_course_core::CourseBundle>,
) -> ExtractionQualitySummary {
    let mut vocab_count = 0usize;
    let mut expression_count = 0usize;
    let mut grammar_count = 0usize;
    let mut missing_translation = 0usize;
    let mut seen_terms = std::collections::HashSet::new();
    let mut duplicate_terms = 0usize;
    let mut course_collisions = Vec::new();

    let existing_terms: std::collections::HashMap<String, String> = bundle
        .map(|b| {
            b.vocab
                .iter()
                .map(|v| (v.term.trim().to_lowercase(), v.translation.clone()))
                .chain(
                    b.expressions
                        .iter()
                        .map(|e| (e.term.trim().to_lowercase(), e.translation.clone())),
                )
                .collect()
        })
        .unwrap_or_default();

    for it in &project.knowledge {
        match it.kind.as_str() {
            "vocab" => vocab_count += 1,
            "expression" => expression_count += 1,
            "grammar" => grammar_count += 1,
            _ => {}
        }
        if it.translation.trim().is_empty() {
            missing_translation += 1;
        }
        let norm = it.term.trim().to_lowercase();
        if !norm.is_empty() {
            if !seen_terms.insert(norm.clone()) {
                duplicate_terms += 1;
            }
            if let Some(ex_trans) = existing_terms.get(&norm) {
                if ex_trans.trim() != it.translation.trim() {
                    course_collisions.push(format!(
                        "{}: 教材「{}」 vs 现有课程「{}」",
                        it.term, it.translation, ex_trans
                    ));
                }
            }
        }
    }

    ExtractionQualitySummary {
        total_items: project.knowledge.len(),
        vocab_count,
        expression_count,
        grammar_count,
        missing_translation,
        duplicate_terms,
        course_collisions,
    }
}

fn parse_knowledge_json(val: &Value, chapter_idx: usize) -> Vec<KnowledgeItem> {
    let mut out = Vec::new();
    if let Some(arr) = val.get("vocab").and_then(Value::as_array) {
        for v in arr {
            if let Some(term) = v.get("term").and_then(Value::as_str) {
                out.push(KnowledgeItem {
                    id: String::new(),
                    kind: "vocab".to_string(),
                    term: term.to_string(),
                    translation: v.get("translation").and_then(Value::as_str).unwrap_or("").to_string(),
                    notes: v.get("notes").and_then(Value::as_str).unwrap_or("").to_string(),
                    chapter_idx,
                    selected: true,
                });
            }
        }
    }
    if let Some(arr) = val.get("expressions").and_then(Value::as_array) {
        for v in arr {
            if let Some(term) = v.get("term").and_then(Value::as_str) {
                out.push(KnowledgeItem {
                    id: String::new(),
                    kind: "expression".to_string(),
                    term: term.to_string(),
                    translation: v.get("translation").and_then(Value::as_str).unwrap_or("").to_string(),
                    notes: v.get("notes").and_then(Value::as_str).unwrap_or("").to_string(),
                    chapter_idx,
                    selected: true,
                });
            }
        }
    }
    if let Some(arr) = val.get("grammar").and_then(Value::as_array) {
        for v in arr {
            let title = v
                .get("title")
                .or_else(|| v.get("term"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !title.is_empty() {
                out.push(KnowledgeItem {
                    id: String::new(),
                    kind: "grammar".to_string(),
                    term: title.to_string(),
                    translation: v
                        .get("summary")
                        .or_else(|| v.get("translation"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    notes: String::new(),
                    chapter_idx,
                    selected: true,
                });
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WorkshopStage {
    Materials,
    Knowledge,
    #[default]
    Draft,
    Import,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextbookProject {
    pub id: String,
    pub name: String,
    pub target_lang: String,
    pub source_lang: String,
    pub is_blank: bool,
    pub stage: WorkshopStage,
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub profile: Option<DocumentProfile>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
    #[serde(default)]
    pub knowledge: Vec<KnowledgeItem>,
    #[serde(default)]
    pub chat_history: Vec<ChatMessage>,
    #[serde(default)]
    pub draft_section_json: Option<Value>,
}

impl TextbookProject {
    pub fn new_blank(name: impl Into<String>, target_lang: impl Into<String>) -> Self {
        Self {
            id: format!("proj-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            name: name.into(),
            target_lang: target_lang.into(),
            source_lang: "Chinese".to_string(),
            is_blank: true,
            stage: WorkshopStage::Draft,
            source_file: None,
            profile: None,
            chapters: Vec::new(),
            knowledge: Vec::new(),
            chat_history: Vec::new(),
            draft_section_json: None,
        }
    }

    pub fn save_to_dir(&self, root: impl AsRef<Path>) -> Result<PathBuf, AiError> {
        let dir = root.as_ref().join(&self.id);
        fs::create_dir_all(&dir)?;
        let path = dir.join("project.json");
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| AiError::Json(e.to_string()))?;
        fs::write(&path, format!("{text}\n"))?;
        Ok(path)
    }

    pub fn load_all(root: impl AsRef<Path>) -> Vec<Self> {
        let mut list = Vec::new();
        let Ok(rd) = fs::read_dir(root) else {
            return list;
        };
        for entry in rd.flatten() {
            let p = entry.path().join("project.json");
            if let Ok(raw) = fs::read_to_string(p) {
                if let Ok(proj) = serde_json::from_str::<Self>(&raw) {
                    list.push(proj);
                }
            }
        }
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    pub fn selected_knowledge(&self) -> Vec<&KnowledgeItem> {
        self.knowledge.iter().filter(|k| k.selected).collect()
    }

    /// Build a grounded JSON summary of selected knowledge for AI section generation prompts.
    pub fn grounded_pool_json(&self) -> Value {
        let vocab: Vec<Value> = self
            .knowledge
            .iter()
            .filter(|k| k.selected && k.kind == "vocab")
            .take(120)
            .map(|k| json!({"id": k.id, "term": k.term, "translation": k.translation}))
            .collect();
        let expressions: Vec<Value> = self
            .knowledge
            .iter()
            .filter(|k| k.selected && k.kind == "expression")
            .take(60)
            .map(|k| json!({"id": k.id, "term": k.term, "translation": k.translation}))
            .collect();
        let grammar: Vec<Value> = self
            .knowledge
            .iter()
            .filter(|k| k.selected && k.kind == "grammar")
            .take(40)
            .map(|k| json!({"id": k.id, "title": k.term, "summary": k.translation}))
            .collect();
        let _used_ids: BTreeSet<&str> = self
            .knowledge
            .iter()
            .filter(|k| k.selected)
            .map(|k| k.id.as_str())
            .collect();
        json!({
            "vocab": vocab,
            "expressions": expressions,
            "grammarPoints": grammar,
        })
    }
}
