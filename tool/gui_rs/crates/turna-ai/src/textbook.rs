//! Textbook loading (MD/TXT/DOCX/PDF), heuristic document profiling, ATX-first smart chapter
//! splitting, Turkish-folded slugify, fault-tolerant sliding-window knowledge extraction,
//! targeted re-extraction, and atomic Workshop project persistence (`tool/var/textbooks/`).
//!
//! Mirrors `document_profile.py`, `markdown_chopper.py`, `knowledge_extractor.py`,
//! `knowledge_merger.py`, and `textbook_project.py`.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use turna_course_core::{find_workspace_or_repo_root, fold_turkish, write_json_atomic};

use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage};
use crate::prompt_library::KnowledgePromptTemplates;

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

/// Load plain text from `.md`, `.txt`, `.docx`, or `.pdf` (via `pdf-extract`).
pub fn load_source_text(path: impl AsRef<Path>) -> Result<String, AiError> {
    let p = path.as_ref();
    let ext = p
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "docx" => extract_docx_text(p),
        "pdf" => extract_pdf_text(p),
        _ => {
            let raw = fs::read(p)?;
            turna_course_core::decode_utf8_or_gbk(&raw)
                .map_err(|e| AiError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())))
        }
    }
}

fn extract_pdf_text(path: &Path) -> Result<String, AiError> {
    let text = pdf_extract::extract_text(path).map_err(|e| {
        AiError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("PDF 文本抽取失败: {e}"),
        ))
    })?;
    let cleaned = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return Err(AiError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "PDF 未提取到可选中文本（可能是纯扫描图片 PDF，请先使用 OCR 识别）",
        )));
    }
    Ok(cleaned)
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

/// Turkish/Latin diacritic-friendly ASCII slugify (`Ünite 1: Çay` -> `unite-1-cay`).
pub fn slugify(text: &str) -> String {
    let folded = fold_turkish(text);
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in folded.chars() {
        let mapped: Option<&str> = match ch {
            'ü' | 'û' | 'ù' | 'ú' => Some("u"),
            'ö' | 'ô' | 'ò' | 'ó' => Some("o"),
            'ç' => Some("c"),
            'ş' => Some("s"),
            'ğ' => Some("g"),
            'ı' | 'î' | 'ì' | 'í' => Some("i"),
            'é' | 'è' | 'ê' | 'ë' => Some("e"),
            'á' | 'à' | 'â' | 'ä' => Some("a"),
            'ñ' => Some("n"),
            'ß' => Some("ss"),
            _ => None,
        };
        if let Some(ascii) = mapped {
            out.push_str(ascii);
            prev_dash = false;
        } else if ch.is_ascii_alphanumeric() {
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

/// Automatically split a textbook/syllabus document into chapters (ATX headings take priority
/// before promoting plain-text unit headings, avoiding false splits inside rich Markdown).
pub fn split_chapters_auto(raw: &str) -> Vec<Chapter> {
    let heading_re = Regex::new(r"^(#{1,3})\s+(.+?)\s*#*\s*$").unwrap();
    let raw_h2 = raw
        .lines()
        .filter(|l| {
            heading_re
                .captures(l)
                .map(|c| c[1].len() == 2)
                .unwrap_or(false)
        })
        .count();
    let raw_h1 = raw
        .lines()
        .filter(|l| {
            heading_re
                .captures(l)
                .map(|c| c[1].len() == 1)
                .unwrap_or(false)
        })
        .count();

    let source = if raw_h2 >= 2 || raw_h1 >= 2 {
        raw.to_string()
    } else {
        promote_plain_headings(raw)
    };
    let lines: Vec<&str> = source.lines().collect();

    let mut headings: Vec<(usize, usize, String)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(c) = heading_re.captures(line) {
            headings.push((i, c[1].len(), c[2].trim().to_string()));
        }
    }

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
pub fn merge_extracted_knowledge(
    chapter: &Chapter,
    raw_items: Vec<KnowledgeItem>,
) -> Vec<KnowledgeItem> {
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
        let key = (item.kind.clone(), fold_turkish(&term_clean));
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

pub struct ExtractionContext<'a> {
    pub target_lang: &'a str,
    pub source_lang: &'a str,
    pub doc_kind: DocumentKind,
    pub custom_prompt: Option<&'a str>,
}

/// Extract knowledge items from a chapter via LLM, with fault-tolerant sliding windows
/// and automatic `standard` -> `vocab_only` cascade fallback.
pub async fn extract_chapter_knowledge(
    client: &AiClient,
    cfg: &AiConfig,
    chapter: &Chapter,
    ctx: &ExtractionContext<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<KnowledgeItem>, bool), AiError> {
    let windows = slice_chapter_windows(&chapter.markdown, 3500, 300);
    let mut all_items = Vec::new();
    let mut cascaded = false;
    let mut succeeded_windows = 0usize;
    let mut last_err: Option<AiError> = None;

    let sys = match ctx.custom_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => KnowledgePromptTemplates::render_system_prompt(
            ctx.target_lang,
            ctx.source_lang,
            ctx.doc_kind,
            None,
        ),
    };

    for win in &windows {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }
        let msgs = vec![
            ChatMessage::system(&sys),
            ChatMessage::user(format!("Chapter: {}\n\n{}", chapter.title, win)),
        ];
        match client.chat_json(cfg, &msgs, None, cancel).await {
            Ok(val) => {
                succeeded_windows += 1;
                all_items.extend(parse_knowledge_json(&val, chapter.idx));
            }
            Err(AiError::Cancelled) => return Err(AiError::Cancelled),
            Err(err1) => {
                cascaded = true;
                let fallback_msgs = vec![
                    ChatMessage::system(format!(
                        "Extract ONLY vocabulary pairs ({} -> {}) as JSON: {{\"vocab\": [{{\"term\": \"...\", \"translation\": \"...\"}}]}}",
                        ctx.target_lang, ctx.source_lang
                    )),
                    ChatMessage::user(win.clone()),
                ];
                match client.chat_json(cfg, &fallback_msgs, None, cancel).await {
                    Ok(val) => {
                        succeeded_windows += 1;
                        all_items.extend(parse_knowledge_json(&val, chapter.idx));
                    }
                    Err(AiError::Cancelled) => return Err(AiError::Cancelled),
                    Err(_) => {
                        last_err = Some(err1);
                    }
                }
            }
        }
    }

    if succeeded_windows == 0 {
        if let Some(e) = last_err {
            return Err(e);
        }
    }

    Ok((merge_extracted_knowledge(chapter, all_items), cascaded))
}

/// Targeted re-extraction of a single knowledge kind (`"vocab"` | `"expression"` | `"grammar"`)
/// for a chapter when initial extraction missed items.
pub async fn reextract_knowledge_targeted(
    client: &AiClient,
    cfg: &AiConfig,
    chapter: &Chapter,
    kind: &str,
    ctx: &ExtractionContext<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<KnowledgeItem>, AiError> {
    let key = match kind {
        "expression" => "expressions",
        "grammar" => "grammar",
        _ => "vocab",
    };
    let prompt = format!(
        "请从以下教材章节中专项补充抽取 `{key}`（{} <-> {}），仅输出 JSON 对象 `{{\"{key}\": [...]}}`：\n\n章节：{}\n{}",
        ctx.target_lang,
        ctx.source_lang,
        chapter.title,
        chapter.markdown.chars().take(6000).collect::<String>()
    );
    let val = client
        .chat_json(
            cfg,
            &[
                ChatMessage::system("你是 Turna 教材知识定向补抽助手，仅输出合法 JSON。"),
                ChatMessage::user(prompt),
            ],
            None,
            cancel,
        )
        .await?;
    Ok(merge_extracted_knowledge(
        chapter,
        parse_knowledge_json(&val, chapter.idx),
    ))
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
                .map(|v| (fold_turkish(&v.term), v.translation.clone()))
                .chain(
                    b.expressions
                        .iter()
                        .map(|e| (fold_turkish(&e.term), e.translation.clone())),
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
        let norm = fold_turkish(&it.term);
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
                    translation: v
                        .get("translation")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    notes: v
                        .get("notes")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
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
                    translation: v
                        .get("translation")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    notes: v
                        .get("notes")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    chapter_idx,
                    selected: true,
                });
            }
        }
    }
    if let Some(arr) = val
        .get("grammar")
        .or_else(|| val.get("grammarPoints"))
        .and_then(Value::as_array)
    {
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
                        .get("explanation")
                        .or_else(|| v.get("summary"))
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

/// Resolve the default Workshop projects root:
/// prefers `<repo>/tool/var/textbooks` when inside a Turna repo, else `fallback_root`.
pub fn default_workshop_root(course_dir: Option<&Path>, fallback_root: PathBuf) -> PathBuf {
    if let Some(dir) = course_dir {
        if let Some(repo) = find_workspace_or_repo_root(dir) {
            if repo.join("tool").is_dir() {
                return repo.join("tool").join("var").join("textbooks");
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors() {
            if anc.join("pubspec.yaml").is_file() && anc.join("tool").is_dir() {
                return anc.join("tool").join("var").join("textbooks");
            }
        }
    }
    fallback_root
}

pub fn save_last_project_id(root: &Path, project_id: &str) {
    let _ = fs::create_dir_all(root);
    let _ = fs::write(root.join(".last_project_id"), project_id.trim());
}

pub fn load_last_project_id(root: &Path) -> Option<String> {
    fs::read_to_string(root.join(".last_project_id"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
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
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    #[serde(alias = "title")]
    pub name: String,
    #[serde(default = "default_target_lang")]
    pub target_lang: String,
    #[serde(default = "default_source_lang")]
    pub source_lang: String,
    #[serde(default)]
    pub is_blank: bool,
    #[serde(default)]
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
    #[serde(default)]
    pub previous_draft_json: Option<Value>,
}

fn default_schema_version() -> u32 {
    2
}

fn default_target_lang() -> String {
    "tr".to_string()
}

fn default_source_lang() -> String {
    "Chinese".to_string()
}

impl TextbookProject {
    pub fn new_blank(name: impl Into<String>, target_lang: impl Into<String>) -> Self {
        Self {
            schema_version: 2,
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
            previous_draft_json: None,
        }
    }

    pub fn set_draft_preserving_previous(&mut self, new_draft: Value) {
        if let Some(prev) = self.draft_section_json.take() {
            self.previous_draft_json = Some(prev);
        }
        self.draft_section_json = Some(new_draft);
    }

    pub fn restore_previous_draft(&mut self) -> bool {
        if let Some(prev) = self.previous_draft_json.take() {
            let cur = self.draft_section_json.replace(prev);
            self.previous_draft_json = cur;
            true
        } else {
            false
        }
    }

    pub fn save_to_dir(&self, root: impl AsRef<Path>) -> Result<PathBuf, AiError> {
        let dir = root.as_ref().join(&self.id);
        fs::create_dir_all(&dir)?;
        let path = dir.join("project.json");
        write_json_atomic(&path, self)
            .map_err(|e| AiError::Io(std::io::Error::other(e.to_string())))?;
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
            .map(|k| json!({"id": k.id, "title": k.term, "explanation": k.translation}))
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
