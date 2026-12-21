//! Textbook loading (MD/TXT/DOCX/PDF), heuristic + AI document profiling, content presets,
//! ATX-first smart chapter splitting, Turkish-folded slugify, fault-tolerant sliding-window
//! & concurrent knowledge extraction, quality-guided targeted re-extraction, per-chapter
//! extraction quality analysis, deterministic chapter-to-section bulk conversion, and
//! backward-compatible atomic Workshop project persistence (`tool/var/textbooks/`).
//!
//! Mirrors `document_profile.py`, `textbook_presets.py`, `markdown_chopper.py`,
//! `knowledge_extractor.py`, `knowledge_merger.py`, `extraction_quality.py`,
//! `textbook_to_course.py`, and `textbook_project.py`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use futures_util::future::join_all;
use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;
use turna_course_core::{
    find_workspace_or_repo_root, fold_turkish, write_json_atomic, Lesson, Section, Unit,
};

use crate::client::AiClient;
use crate::config::{AiConfig, AiError, ChatMessage, ContentPart};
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

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "textbook" | "general" => Some(DocumentKind::Textbook),
            "grammar" => Some(DocumentKind::Grammar),
            "dialogue" => Some(DocumentKind::Dialogue),
            "reading" => Some(DocumentKind::Reading),
            "syllabus" => Some(DocumentKind::Syllabus),
            _ => None,
        }
    }
}

/// Textbook content-type extraction presets mirroring `backend/textbook_presets.py`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TextbookPreset {
    #[default]
    General,
    Grammar,
    Dialogue,
    Reading,
    Syllabus,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextbookPresetSpec {
    pub preset: TextbookPreset,
    pub name: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub temperature: f32,
    pub vocab_only: bool,
    pub window_chars: usize,
    pub overlap_chars: usize,
    pub lesson_template: &'static str,
    pub document_kind: DocumentKind,
    pub prompt_addendum: &'static str,
}

const SYLLABUS_ADDENDUM: &str = "\n- This document is a TEACHING SYLLABUS / curriculum outline, not a textbook chapter. Its entries are objectives, functions, grammar topics and assessment notes; example sentences are sparse.\n\
- Extract only what the syllabus explicitly names. Never invent a target-language form for an objective that is written only in the source language; skip that entry instead.\n\
- Expand a stated objective into at most 3-5 concrete words or fixed expressions that a teacher would obviously need first.\n\
- Grammar topics named in the syllabus become grammar points even when no example sentence is present; put the syllabus wording into `explanation`.";

impl TextbookPreset {
    pub const ALL: &'static [TextbookPreset] = &[
        TextbookPreset::General,
        TextbookPreset::Grammar,
        TextbookPreset::Dialogue,
        TextbookPreset::Reading,
        TextbookPreset::Syllabus,
    ];

    pub fn spec(self) -> TextbookPresetSpec {
        match self {
            TextbookPreset::General => TextbookPresetSpec {
                preset: self,
                name: "general",
                label: "通用教材",
                description: "词汇 + 表达 + 语法，均衡抽取。适合大多数课本。",
                temperature: 0.3,
                vocab_only: false,
                window_chars: 8000,
                overlap_chars: 500,
                lesson_template: "intro",
                document_kind: DocumentKind::Textbook,
                prompt_addendum: "",
            },
            TextbookPreset::Grammar => TextbookPresetSpec {
                preset: self,
                name: "grammar",
                label: "语法书",
                description: "低温抽取，侧重语法点与例句，规则更确定。",
                temperature: 0.15,
                vocab_only: false,
                window_chars: 8000,
                overlap_chars: 500,
                lesson_template: "intro",
                document_kind: DocumentKind::Grammar,
                prompt_addendum: "\n- Focus on explicit grammar rules, affixes, conjugation tables, and canonical chapter examples.",
            },
            TextbookPreset::Dialogue => TextbookPresetSpec {
                preset: self,
                name: "dialogue",
                label: "对话书",
                description: "略高温抽取，侧重日常表达与口语词汇。",
                temperature: 0.5,
                vocab_only: false,
                window_chars: 8000,
                overlap_chars: 500,
                lesson_template: "intro",
                document_kind: DocumentKind::Dialogue,
                prompt_addendum: "\n- Prioritize conversational phrases, greetings, polite requests, and situational dialogue expressions.",
            },
            TextbookPreset::Reading => TextbookPresetSpec {
                preset: self,
                name: "reading",
                label: "阅读材料",
                description: "仅抽词汇，忽略隐式语法；适合长篇阅读导入。",
                temperature: 0.3,
                vocab_only: true,
                window_chars: 10000,
                overlap_chars: 500,
                lesson_template: "intro",
                document_kind: DocumentKind::Reading,
                prompt_addendum: "\n- Extract ONLY vocabulary words (`vocab` / `words`), skipping implicit grammar commentary.",
            },
            TextbookPreset::Syllabus => TextbookPresetSpec {
                preset: self,
                name: "syllabus",
                label: "教学纲领 / 课程大纲",
                description: "按纲领条目抽取：目标、语法主题、必备词汇；不编造纲领没写的词形。",
                temperature: 0.2,
                vocab_only: false,
                window_chars: 12000,
                overlap_chars: 500,
                lesson_template: "intro",
                document_kind: DocumentKind::Syllabus,
                prompt_addendum: SYLLABUS_ADDENDUM,
            },
        }
    }

    pub fn from_document_kind(kind: DocumentKind) -> Self {
        match kind {
            DocumentKind::Textbook => TextbookPreset::General,
            DocumentKind::Grammar => TextbookPreset::Grammar,
            DocumentKind::Dialogue => TextbookPreset::Dialogue,
            DocumentKind::Reading => TextbookPreset::Reading,
            DocumentKind::Syllabus => TextbookPreset::Syllabus,
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "grammar" => TextbookPreset::Grammar,
            "dialogue" => TextbookPreset::Dialogue,
            "reading" => TextbookPreset::Reading,
            "syllabus" => TextbookPreset::Syllabus,
            _ => TextbookPreset::General,
        }
    }

    pub fn window_chars(self) -> usize {
        self.spec().window_chars
    }

    pub fn overlap_chars(self) -> usize {
        self.spec().overlap_chars
    }

    pub fn temperature(self) -> f32 {
        self.spec().temperature
    }

    pub fn prompt_addendum(self) -> &'static str {
        self.spec().prompt_addendum
    }

    pub fn is_vocab_only(self) -> bool {
        self.spec().vocab_only
    }

    pub fn label(self) -> &'static str {
        self.spec().label
    }

    pub fn as_str(self) -> &'static str {
        self.spec().name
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

/// Optional AI-assisted document classifier mirroring `document_profile.py:classify_document_with_ai`.
/// Advisory: non-cancel errors fall back cleanly to the deterministic heuristic profile.
pub async fn classify_document_with_ai(
    client: &AiClient,
    cfg: &AiConfig,
    target_lang: &str,
    source_lang: &str,
    text: &str,
    cancel: Option<&AtomicBool>,
) -> Result<DocumentProfile, AiError> {
    let heuristic = profile_document(text);
    let excerpt: String = text.chars().take(6000).collect();
    let prompt = format!(
        "Classify the teaching document below into exactly one kind:\n\
         - textbook: a coursebook chapter with vocabulary, texts and exercises\n\
         - grammar: a grammar reference (rules, tables, conjugation)\n\
         - dialogue: a phrasebook / dialogue collection\n\
         - reading: long reading passages, few exercises\n\
         - syllabus: a teaching syllabus / curriculum outline (objectives, unit list, assessment)\n\n\
         Target language: {target_lang}\n\
         Source language: {source_lang}\n\n\
         Return STRICT JSON: {{\"kind\": \"...\", \"confidence\": 0.0-1.0, \"reason\": \"<= 40 chars\"}}\n\n\
         Document excerpt:\n{excerpt}"
    );
    let mut probe_cfg = cfg.clone();
    probe_cfg.temperature = 0.0;
    match client
        .chat_json(
            &probe_cfg,
            &[
                ChatMessage::system(
                    "You classify language-teaching documents. You output ONLY valid JSON, no prose, no markdown fences.",
                ),
                ChatMessage::user(prompt),
            ],
            None,
            cancel,
        )
        .await
    {
        Ok(raw) => {
            let Some(kind_str) = raw.get("kind").and_then(Value::as_str) else {
                return Ok(heuristic);
            };
            let Some(kind) = DocumentKind::from_str_opt(kind_str) else {
                return Ok(heuristic);
            };
            let conf = raw
                .get("confidence")
                .and_then(Value::as_f64)
                .map(|c| c as f32)
                .filter(|c| (0.0..=1.0).contains(c) && *c > 0.0)
                .unwrap_or(heuristic.confidence);
            let reason = raw
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|r| format!("AI：{r}"))
                .unwrap_or(heuristic.reason);
            Ok(DocumentProfile {
                kind,
                confidence: conf,
                reason,
            })
        }
        Err(AiError::Cancelled) => Err(AiError::Cancelled),
        Err(_) => Ok(heuristic),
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
            turna_course_core::decode_utf8_or_gbk(&raw).map_err(|e| {
                AiError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    e.to_string(),
                ))
            })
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
    static UNIT_RE: OnceLock<Regex> = OnceLock::new();
    static NUM_RE: OnceLock<Regex> = OnceLock::new();
    static BOLD_RE: OnceLock<Regex> = OnceLock::new();
    let unit_re = UNIT_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^\s*(Ünite|Unite|Bölüm|Bolum|Ders|Unit|Lesson|Chapter|Module|单元|模块|第\s*\d+\s*[章节课])\b(.*)$",
        )
        .expect("valid unit heading regex")
    });
    let num_re = NUM_RE.get_or_init(|| {
        Regex::new(r"^\s*(\d{1,2}(?:\.\d{1,2})?)\s*[\.\)、:：]\s+(\S.*)$")
            .expect("valid numbered heading regex")
    });
    let bold_re = BOLD_RE.get_or_init(|| {
        Regex::new(r"^\s*(?:\*\*|__)(.+?)(?:\*\*|__)\s*$").expect("valid bold heading regex")
    });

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
    static HEADING_RE: OnceLock<Regex> = OnceLock::new();
    let heading_re = HEADING_RE
        .get_or_init(|| Regex::new(r"^(#{1,3})\s+(.+?)\s*#*\s*$").expect("valid heading regex"));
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

/// Extract knowledge items from a chapter via LLM, inferring the `TextbookPreset` from `ctx.doc_kind`.
pub async fn extract_chapter_knowledge(
    client: &AiClient,
    cfg: &AiConfig,
    chapter: &Chapter,
    ctx: &ExtractionContext<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<KnowledgeItem>, bool), AiError> {
    let preset = TextbookPreset::from_document_kind(ctx.doc_kind);
    extract_chapter_knowledge_with_preset(client, cfg, chapter, ctx, preset, cancel).await
}

/// Extract knowledge items from a chapter using an explicit `TextbookPreset`
/// (`window_chars`, `overlap_chars`, `temperature`, `prompt_addendum`, `vocab_only`).
pub async fn extract_chapter_knowledge_with_preset(
    client: &AiClient,
    cfg: &AiConfig,
    chapter: &Chapter,
    ctx: &ExtractionContext<'_>,
    preset: TextbookPreset,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<KnowledgeItem>, bool), AiError> {
    let spec = preset.spec();
    let windows = slice_chapter_windows(&chapter.markdown, spec.window_chars, spec.overlap_chars);
    let mut all_items = Vec::new();
    let mut cascaded = false;
    let mut succeeded_windows = 0usize;
    let mut last_err: Option<AiError> = None;

    let mut run_cfg = cfg.clone();
    run_cfg.temperature = spec.temperature;

    let mut sys = match ctx.custom_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => KnowledgePromptTemplates::render_system_prompt(
            ctx.target_lang,
            ctx.source_lang,
            ctx.doc_kind,
            None,
        ),
    };
    if !spec.prompt_addendum.is_empty() {
        sys.push_str(spec.prompt_addendum);
    }

    for win in &windows {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError::Cancelled);
        }
        if spec.vocab_only {
            let vocab_msgs = vec![
                ChatMessage::system(format!(
                    "{sys}\nExtract ONLY vocabulary pairs ({} -> {}) as JSON: {{\"vocab\": [{{\"term\": \"...\", \"translation\": \"...\"}}]}}",
                    ctx.target_lang, ctx.source_lang
                )),
                ChatMessage::user(format!("Chapter: {}\n\n{}", chapter.title, win)),
            ];
            match client.chat_json(&run_cfg, &vocab_msgs, None, cancel).await {
                Ok(val) => {
                    succeeded_windows += 1;
                    let items: Vec<KnowledgeItem> = parse_knowledge_json(&val, chapter.idx)
                        .into_iter()
                        .filter(|k| k.kind == "vocab")
                        .collect();
                    all_items.extend(items);
                }
                Err(AiError::Cancelled) => return Err(AiError::Cancelled),
                Err(e) => {
                    last_err = Some(e);
                }
            }
            continue;
        }

        let msgs = vec![
            ChatMessage::system(&sys),
            ChatMessage::user(format!("Chapter: {}\n\n{}", chapter.title, win)),
        ];
        match client.chat_json(&run_cfg, &msgs, None, cancel).await {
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
                match client
                    .chat_json(&run_cfg, &fallback_msgs, None, cancel)
                    .await
                {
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

/// Concurrent batch chapter extraction bounded by `concurrency` using `tokio::sync::Semaphore`,
/// optionally streaming each finished `(chapter_idx, result)` immediately over `progress_tx`.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub async fn extract_chapters_concurrent_with_progress(
    client: &AiClient,
    cfg: &AiConfig,
    chapters: &[Chapter],
    ctx: &ExtractionContext<'_>,
    preset: TextbookPreset,
    concurrency: usize,
    cancel: Option<&AtomicBool>,
    progress_tx: Option<
        std::sync::mpsc::Sender<(usize, Result<(Vec<KnowledgeItem>, bool), String>)>,
    >,
) -> Vec<(usize, Result<(Vec<KnowledgeItem>, bool), AiError>)> {
    let sem = Arc::new(Semaphore::new(concurrency.clamp(1, 8)));
    let futs = chapters.iter().map(|ch| {
        let sem = Arc::clone(&sem);
        let ch_idx = ch.idx;
        let ptx = progress_tx.clone();
        async move {
            let _permit = sem.acquire().await.ok();
            let res = if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                Err(AiError::Cancelled)
            } else {
                extract_chapter_knowledge_with_preset(client, cfg, ch, ctx, preset, cancel).await
            };
            if let Some(tx) = ptx {
                let msg = match &res {
                    Ok(v) => Ok(v.clone()),
                    Err(e) => Err(e.to_string()),
                };
                let _ = tx.send((ch_idx, msg));
            }
            (ch_idx, res)
        }
    });
    join_all(futs).await
}

/// Concurrent batch chapter extraction bounded by `concurrency` using `tokio::sync::Semaphore`.
/// Returns results in the same order as `chapters`, paired with each chapter's 1-based `chapter.idx`.
#[allow(clippy::too_many_arguments)]
pub async fn extract_chapters_concurrent(
    client: &AiClient,
    cfg: &AiConfig,
    chapters: &[Chapter],
    ctx: &ExtractionContext<'_>,
    preset: TextbookPreset,
    concurrency: usize,
    cancel: Option<&AtomicBool>,
) -> Vec<(usize, Result<(Vec<KnowledgeItem>, bool), AiError>)> {
    extract_chapters_concurrent_with_progress(
        client,
        cfg,
        chapters,
        ctx,
        preset,
        concurrency,
        cancel,
        None,
    )
    .await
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

/// Quality-driven targeted re-extraction for a specific selected chapter: feeds the chapter's
/// current extracted knowledge AND concrete quality issues back to AI, returning a complete
/// corrected item list for that chapter (mirrors `knowledge_extractor.py:reextract_knowledge_targeted`).
pub async fn reextract_chapter_by_quality(
    client: &AiClient,
    cfg: &AiConfig,
    chapter: &Chapter,
    current_items: &[KnowledgeItem],
    issues: &[String],
    ctx: &ExtractionContext<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<KnowledgeItem>, AiError> {
    let cur_vocab: Vec<Value> = current_items
        .iter()
        .filter(|k| k.kind == "vocab")
        .map(|k| json!({"term": k.term, "translation": k.translation, "notes": k.notes}))
        .collect();
    let cur_expr: Vec<Value> = current_items
        .iter()
        .filter(|k| k.kind == "expression")
        .map(|k| json!({"term": k.term, "translation": k.translation, "notes": k.notes}))
        .collect();
    let cur_gram: Vec<Value> = current_items
        .iter()
        .filter(|k| k.kind == "grammar")
        .map(|k| json!({"title": k.term, "explanation": k.translation}))
        .collect();
    let current_json = serde_json::to_string_pretty(&json!({
        "vocab": cur_vocab,
        "expressions": cur_expr,
        "grammar": cur_gram,
    }))
    .unwrap_or_default();

    let issues_block = if issues.is_empty() {
        "- （无具体问题列表，请整体复查并修正缺漏、重复与语言混入问题）".to_string()
    } else {
        issues
            .iter()
            .map(|i| format!("- {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let sys = match ctx.custom_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => KnowledgePromptTemplates::render_system_prompt(
            ctx.target_lang,
            ctx.source_lang,
            ctx.doc_kind,
            None,
        ),
    };
    let preset = TextbookPreset::from_document_kind(ctx.doc_kind);
    let user = format!(
        "本章（第 {} 章：{}）上一轮抽取结果存在以下质量问题，请基于原文输出一份**完整修正后的 JSON**\
         （保留全部有效词条并修正每一条质量缺陷）：\n\n\
         【需修复的质量问题】：\n{issues_block}\n\n\
         【当前抽取结果】：\n{current_json}\n\n\
         【章节原文】：\n{}",
        chapter.idx,
        chapter.title,
        chapter
            .markdown
            .chars()
            .take(preset.window_chars())
            .collect::<String>()
    );
    let val = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            cancel,
        )
        .await?;
    Ok(merge_extracted_knowledge(
        chapter,
        parse_knowledge_json(&val, chapter.idx),
    ))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChapterExtractionQuality {
    pub chapter_idx: usize,
    pub chapter_title: String,
    pub item_count: usize,
    pub coverage: f32,
    pub duplicate_rate: f32,
    pub consistency: f32,
    pub cjk_leakage: f32,
    pub cjk_leakage_count: usize,
    pub issues: Vec<String>,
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
    pub cjk_leakage_count: usize,
    pub chapter_scores: Vec<ChapterExtractionQuality>,
}

fn contains_cjk(text: &str) -> bool {
    text.chars()
        .any(|c| (0x4E00..=0x9FFF).contains(&(c as u32)))
}

fn is_cjk_language(lang: &str) -> bool {
    matches!(
        lang.trim().to_ascii_lowercase().as_str(),
        "zh" | "zh-cn"
            | "zh-tw"
            | "chinese"
            | "mandarin"
            | "cantonese"
            | "ja"
            | "japanese"
            | "ko"
            | "korean"
    )
}

/// Evaluate extracted knowledge quality (global counts + per-chapter `coverage`, `duplicate_rate`,
/// `consistency`, `cjk_leakage`) and cross-course vocabulary/expression collisions
/// (mirrors `extraction_quality.py` + `knowledge_merger.py`).
pub fn analyze_extraction_quality(
    project: &TextbookProject,
    bundle: Option<&turna_course_core::CourseBundle>,
) -> ExtractionQualitySummary {
    let mut vocab_count = 0usize;
    let mut expression_count = 0usize;
    let mut grammar_count = 0usize;
    let mut missing_translation = 0usize;
    let mut seen_terms = HashSet::new();
    let mut duplicate_terms = 0usize;
    let mut course_collisions = Vec::new();
    let mut cjk_leakage_count = 0usize;

    let target_is_cjk = is_cjk_language(&project.target_lang);

    let existing_terms: HashMap<String, String> = bundle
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

    // Count global occurrences per normalized term for intra-project duplicate tracking
    let mut global_term_counts: HashMap<String, usize> = HashMap::new();
    for it in &project.knowledge {
        let norm = fold_turkish(&it.term);
        if !norm.is_empty() {
            *global_term_counts.entry(norm).or_insert(0) += 1;
        }
    }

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
        if !target_is_cjk && it.kind != "grammar" && contains_cjk(&it.term) {
            cjk_leakage_count += 1;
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

    // Per-chapter quality scores
    let mut chapter_scores = Vec::new();
    let mut chapter_indices: Vec<(usize, String, usize)> = project
        .chapters
        .iter()
        .map(|c| (c.idx, c.title.clone(), c.markdown.trim().chars().count()))
        .collect();
    if chapter_indices.is_empty() && !project.knowledge.is_empty() {
        let mut uniq_idxs: BTreeSet<usize> =
            project.knowledge.iter().map(|k| k.chapter_idx).collect();
        if uniq_idxs.is_empty() {
            uniq_idxs.insert(1);
        }
        for idx in uniq_idxs {
            chapter_indices.push((idx, format!("Chapter {idx}"), 0));
        }
    }

    for (ch_idx, ch_title, md_len) in chapter_indices {
        let ch_items: Vec<&KnowledgeItem> = project
            .knowledge
            .iter()
            .filter(|k| k.chapter_idx == ch_idx)
            .collect();
        let count = ch_items.len();
        let mut issues = Vec::new();

        let expected = (md_len / 200).max(1);
        let coverage = if count == 0 {
            issues.push("本章未提取到任何知识点。".to_string());
            0.0
        } else if md_len > 0 {
            let s = (count as f32 / expected as f32).min(1.0);
            if s < 0.3 {
                issues.push(format!(
                    "覆盖率偏低（{count} 个知识点 / 约 {expected} 个预期）。"
                ));
            }
            s
        } else {
            1.0
        };

        let mut ch_dups = 0usize;
        let mut ch_inconsistent = 0usize;
        let mut ch_cjk_leaks = 0usize;
        let mut local_seen = HashSet::new();

        for it in &ch_items {
            let norm = fold_turkish(&it.term);
            if it.term.trim().is_empty() {
                ch_inconsistent += 1;
                issues.push("存在 term 为空的条目。".to_string());
            } else {
                let is_local_dup = !local_seen.insert(norm.clone());
                let is_cross_dup = global_term_counts.get(&norm).copied().unwrap_or(0) > 1;
                let is_course_dup = existing_terms.contains_key(&norm);
                if is_local_dup || is_cross_dup || is_course_dup {
                    ch_dups += 1;
                }
            }
            if it.translation.trim().is_empty() {
                ch_inconsistent += 1;
                issues.push(format!("条目「{}」缺少释义/说明。", it.term));
            }
            if !target_is_cjk && it.kind != "grammar" && contains_cjk(&it.term) {
                ch_cjk_leaks += 1;
                issues.push(format!(
                    "条目「{}」的 term 中混入了 {} 字符。",
                    it.term, project.source_lang
                ));
            }
        }

        let duplicate_rate = if count == 0 {
            1.0
        } else {
            (1.0 - ch_dups as f32 / count as f32).clamp(0.0, 1.0)
        };
        let consistency = if count == 0 {
            1.0
        } else {
            (1.0 - ch_inconsistent as f32 / count as f32).clamp(0.0, 1.0)
        };
        let cjk_leakage = if count == 0 {
            1.0
        } else {
            (1.0 - ch_cjk_leaks as f32 / count as f32).clamp(0.0, 1.0)
        };

        chapter_scores.push(ChapterExtractionQuality {
            chapter_idx: ch_idx,
            chapter_title: ch_title,
            item_count: count,
            coverage,
            duplicate_rate,
            consistency,
            cjk_leakage,
            cjk_leakage_count: ch_cjk_leaks,
            issues,
        });
    }

    ExtractionQualitySummary {
        total_items: project.knowledge.len(),
        vocab_count,
        expression_count,
        grammar_count,
        missing_translation,
        duplicate_terms,
        course_collisions,
        cjk_leakage_count,
        chapter_scores,
    }
}

/// Deterministically build a schema-valid, idempotent `Section` from one `Chapter` and its
/// extracted `KnowledgeItem` slice (mirrors `backend/textbook_to_course.py`).
pub fn build_section_from_chapter(
    chapter: &Chapter,
    items: &[KnowledgeItem],
    idx: usize,
    level: &str,
    lesson_template: &str,
) -> Section {
    let slug = if chapter.slug.trim().is_empty() {
        slugify(&chapter.title)
    } else {
        chapter.slug.clone()
    };
    let section_id = format!("ch-{slug}-{idx}");
    let unit_id = format!("{section_id}-u1");
    let lesson_id = format!("{unit_id}-l1");

    let selected: Vec<&KnowledgeItem> = items.iter().filter(|k| k.selected).collect();
    let vocab_items: Vec<&KnowledgeItem> = selected
        .iter()
        .copied()
        .filter(|k| k.kind == "vocab")
        .collect();
    let expr_items: Vec<&KnowledgeItem> = selected
        .iter()
        .copied()
        .filter(|k| k.kind == "expression")
        .collect();
    let gram_items: Vec<&KnowledgeItem> = selected
        .iter()
        .copied()
        .filter(|k| k.kind == "grammar")
        .collect();

    let mut words_json: Vec<Value> = vocab_items
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let wid = if k.id.trim().is_empty() {
                format!("ch-{slug}-w{:03}", i + 1)
            } else {
                k.id.clone()
            };
            json!({
                "id": wid,
                "term": k.term,
                "translation": if k.translation.trim().is_empty() { "[待补]" } else { k.translation.as_str() },
                "tags": [],
            })
        })
        .collect();

    let expressions_json: Vec<Value> = expr_items
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let eid = if k.id.trim().is_empty() {
                format!("ch-{slug}-e{:03}", i + 1)
            } else {
                k.id.clone()
            };
            json!({
                "id": eid,
                "term": k.term,
                "translation": if k.translation.trim().is_empty() { "[待补]" } else { k.translation.as_str() },
                "tags": [],
            })
        })
        .collect();

    let grammar_json: Vec<Value> = gram_items
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let gid = if k.id.trim().is_empty() {
                format!("ch-{slug}-g{:03}", i + 1)
            } else {
                k.id.clone()
            };
            json!({
                "id": gid,
                "title": k.term,
                "explanation": if k.translation.trim().is_empty() { k.notes.as_str() } else { k.translation.as_str() },
                "exampleExpressionIds": [],
                "exampleSentenceIds": [],
                "practiceItems": [],
            })
        })
        .collect();

    // Ensure at least one word exists if chapter has only expressions or is sparse
    if words_json.is_empty() {
        let fallback_term = expr_items
            .first()
            .map(|e| e.term.as_str())
            .unwrap_or(chapter.title.as_str());
        let fallback_tr = expr_items
            .first()
            .map(|e| e.translation.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("核心词条");
        words_json.push(json!({
            "id": format!("ch-{slug}-w001"),
            "term": fallback_term,
            "translation": fallback_tr,
            "tags": [],
        }));
    }

    let tpl = match lesson_template.trim() {
        "practice" => "practice",
        "review" => "review",
        _ => "intro",
    };

    // Build deterministic practice items grounded in `words_json`
    let mut stage_items: Vec<Value> = Vec::new();
    let mut seq = 0usize;
    let fallback_distractors = ["谢谢", "再见", "请问", "对不起"];

    for (wi, w) in words_json.iter().take(8).enumerate() {
        let wid = w["id"].as_str().unwrap_or("");
        let term = w["term"].as_str().unwrap_or("");
        let trans = w["translation"].as_str().unwrap_or("");

        if tpl == "intro" {
            seq += 1;
            stage_items.push(json!({
                "id": format!("{lesson_id}-st1-it{seq}"),
                "runtimeType": "showWord",
                "wordId": wid,
                "context": format!("{term} — {trans}"),
            }));
        }

        // Build 3-4 distinct options for MCQ
        let mut opts: Vec<String> = vec![trans.to_string()];
        for (oj, other) in words_json.iter().enumerate() {
            if oj == wi {
                continue;
            }
            if let Some(ot) = other["translation"].as_str().map(str::trim) {
                if !ot.is_empty() && !opts.iter().any(|x| x == ot) {
                    opts.push(ot.to_string());
                }
            }
            if opts.len() >= 4 {
                break;
            }
        }
        for fd in fallback_distractors {
            if opts.len() >= 4 {
                break;
            }
            if !opts.iter().any(|x| x == fd) {
                opts.push(fd.to_string());
            }
        }
        let target_idx = wi % opts.len();
        opts.swap(0, target_idx);

        seq += 1;
        stage_items.push(json!({
            "id": format!("{lesson_id}-st1-it{seq}"),
            "runtimeType": "multipleChoice",
            "prompt": format!("“{term}” 是什么意思？"),
            "options": opts,
            "correctIndex": target_idx,
            "wordId": wid,
        }));

        seq += 1;
        stage_items.push(json!({
            "id": format!("{lesson_id}-st1-it{seq}"),
            "runtimeType": "translateSentence",
            "source": trans,
            "expected": term,
        }));
    }

    let mut content = Map::new();
    if tpl == "review" {
        content.insert(
            "stages".to_string(),
            json!([{
                "id": format!("{lesson_id}-st1"),
                "name": format!("{} 复习", chapter.title),
                "items": stage_items,
            }]),
        );
    } else {
        content.insert(
            "subLessons".to_string(),
            json!([{
                "id": format!("{lesson_id}-sl1"),
                "name": chapter.title,
                "stages": [{
                    "id": format!("{lesson_id}-sl1-st1"),
                    "name": "核心练习",
                    "items": stage_items,
                }]
            }]),
        );
    }

    let lesson = Lesson {
        id: lesson_id,
        name: chapter.title.clone(),
        description: String::new(),
        lesson_type: None,
        template: Some(tpl.to_string()),
        prerequisite_lesson_ids: Vec::new(),
        content,
        extra: BTreeMap::new(),
    };

    let unit = Unit {
        id: unit_id,
        name: format!("Chapter {idx}"),
        description: String::new(),
        prerequisite_unit_ids: None,
        lessons: vec![lesson],
        extra: BTreeMap::new(),
    };

    let mut extra = BTreeMap::new();
    extra.insert("words".to_string(), Value::Array(words_json));
    extra.insert("expressions".to_string(), Value::Array(expressions_json));
    extra.insert("grammarPoints".to_string(), Value::Array(grammar_json));

    Section {
        id: section_id,
        name: chapter.title.clone(),
        description: chapter.title.clone(),
        level: Some(if level.trim().is_empty() {
            "A1".to_string()
        } else {
            level.trim().to_string()
        }),
        prerequisite_section_ids: Some(Vec::new()),
        units: vec![unit],
        extra,
    }
}

/// Convert all chapters in a `TextbookProject` into deterministic, import-ready `Section`s
/// for direct bulk chapter import (mirrors `backend/textbook_to_course.py`).
pub fn convert_chapters_to_sections(
    project: &TextbookProject,
    level: &str,
    lesson_template: &str,
) -> Vec<Section> {
    if project.chapters.is_empty() {
        if project.knowledge.is_empty() {
            return Vec::new();
        }
        let fallback_ch = Chapter {
            idx: 1,
            level: 2,
            title: project.name.clone(),
            slug: slugify(&project.name),
            markdown: String::new(),
        };
        return vec![build_section_from_chapter(
            &fallback_ch,
            &project.knowledge,
            1,
            level,
            lesson_template,
        )];
    }

    project
        .chapters
        .iter()
        .enumerate()
        .map(|(i, ch)| {
            let ch_items: Vec<KnowledgeItem> = project
                .knowledge
                .iter()
                .filter(|k| k.chapter_idx == ch.idx && k.selected)
                .cloned()
                .collect();
            build_section_from_chapter(ch, &ch_items, i + 1, level, lesson_template)
        })
        .collect()
}

fn parse_knowledge_json(val: &Value, chapter_idx: usize) -> Vec<KnowledgeItem> {
    let mut out = Vec::new();
    if let Some(arr) = val
        .get("vocab")
        .or_else(|| val.get("words"))
        .and_then(Value::as_array)
    {
        for v in arr {
            if let Some(term) = v.get("term").and_then(Value::as_str) {
                out.push(KnowledgeItem {
                    id: v
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    kind: "vocab".to_string(),
                    term: term.to_string(),
                    translation: v
                        .get("translation")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    notes: v
                        .get("notes")
                        .or_else(|| v.get("pronunciation"))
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
                    id: v
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    kind: "expression".to_string(),
                    term: term.to_string(),
                    translation: v
                        .get("translation")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    notes: v
                        .get("notes")
                        .or_else(|| v.get("pronunciation"))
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
                    id: v
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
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
    #[serde(default)]
    pub imported_section_ids: Vec<String>,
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

fn parse_chat_message_compat(v: &Value) -> Option<ChatMessage> {
    let obj = v.as_object()?;
    let role = obj
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("user")
        .to_string();
    if let Some(content_str) = obj.get("content").and_then(Value::as_str) {
        let parts = obj
            .get("parts")
            .and_then(|p| serde_json::from_value::<Vec<ContentPart>>(p.clone()).ok());
        return Some(ChatMessage {
            role,
            content: content_str.to_string(),
            parts,
        });
    }
    if let Some(arr) = obj.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for elem in arr {
            let typ = elem.get("type").and_then(Value::as_str).unwrap_or("");
            if typ == "text" {
                if let Some(t) = elem.get("text").and_then(Value::as_str) {
                    parts.push(ContentPart::Text {
                        text: t.to_string(),
                    });
                }
            } else if typ == "image_url" {
                if let Some(url) = elem
                    .pointer("/image_url/url")
                    .or_else(|| elem.get("url"))
                    .and_then(Value::as_str)
                {
                    parts.push(ContentPart::ImageUrl {
                        url: url.to_string(),
                    });
                }
            }
        }
        let mut msg = ChatMessage::user_multimodal(parts);
        msg.role = role;
        return Some(msg);
    }
    None
}

fn is_legacy_python_project(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    if obj.contains_key("project_id")
        || obj.contains_key("resource_pool")
        || obj.contains_key("design")
        || obj.contains_key("ui_stage")
        || (obj.contains_key("language") && !obj.contains_key("target_lang"))
    {
        return true;
    }
    if let Some(chs) = obj.get("chapters").and_then(Value::as_array) {
        if chs.iter().any(|c| c.get("chapter").is_some()) {
            return true;
        }
    }
    false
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
            imported_section_ids: Vec::new(),
        }
    }

    /// Parse BOTH native Rust `project.json` AND legacy Python `tool/var/textbooks/<id>/project.json`
    /// (`project_id`, `language`, nested `chapters: [{chapter, keep, knowledge, error}]`,
    /// `resource_pool`, `design`, `ui_stage`, `imported_section_ids`).
    pub fn from_json_value(val: &Value, fallback_id: Option<&str>) -> Result<Self, AiError> {
        if !is_legacy_python_project(val) {
            if let Ok(proj) = serde_json::from_value::<Self>(val.clone()) {
                return Ok(proj);
            }
        }

        let obj = val
            .as_object()
            .ok_or_else(|| AiError::Json("project.json 根元素不是对象".to_string()))?;

        let schema_version = obj
            .get("schema_version")
            .or_else(|| obj.get("version"))
            .and_then(Value::as_u64)
            .map(|n| n as u32)
            .unwrap_or(2);
        let id = obj
            .get("id")
            .or_else(|| obj.get("project_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(fallback_id)
            .unwrap_or("project-imported")
            .to_string();
        let name = obj
            .get("name")
            .or_else(|| obj.get("title"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&id)
            .to_string();
        let target_lang = obj
            .get("target_lang")
            .or_else(|| obj.get("language"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("tr")
            .to_string();
        let source_lang = obj
            .get("source_lang")
            .or_else(|| obj.get("source_language"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Chinese")
            .to_string();
        let source_file = obj
            .get("source_file")
            .or_else(|| obj.get("source_path"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let stage = obj
            .get("stage")
            .and_then(|v| serde_json::from_value::<WorkshopStage>(v.clone()).ok())
            .or_else(|| {
                obj.get("ui_stage")
                    .and_then(Value::as_u64)
                    .map(|idx| match idx {
                        0 => WorkshopStage::Materials,
                        1 => WorkshopStage::Knowledge,
                        2 => WorkshopStage::Draft,
                        _ => WorkshopStage::Import,
                    })
            })
            .or_else(|| {
                obj.get("current_step")
                    .and_then(Value::as_u64)
                    .map(|step| match step {
                        0..=1 => WorkshopStage::Materials,
                        2..=3 => WorkshopStage::Knowledge,
                        4 => WorkshopStage::Draft,
                        _ => WorkshopStage::Import,
                    })
            })
            .unwrap_or(WorkshopStage::Draft);

        let mut chapters = Vec::new();
        let mut knowledge = Vec::new();

        if let Some(raw_chapters) = obj.get("chapters").and_then(Value::as_array) {
            for (i, item) in raw_chapters.iter().enumerate() {
                if let Some(ch_obj) = item.get("chapter") {
                    let ch = Chapter {
                        idx: ch_obj
                            .get("idx")
                            .and_then(Value::as_u64)
                            .map(|n| n as usize)
                            .unwrap_or(i + 1),
                        level: ch_obj
                            .get("level")
                            .and_then(Value::as_u64)
                            .map(|n| n as usize)
                            .unwrap_or(2),
                        title: ch_obj
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("Chapter")
                            .to_string(),
                        slug: ch_obj
                            .get("slug")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(ToString::to_string)
                            .unwrap_or_else(|| {
                                slugify(ch_obj.get("title").and_then(Value::as_str).unwrap_or("ch"))
                            }),
                        markdown: ch_obj
                            .get("markdown")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    };
                    let keep = item.get("keep").and_then(Value::as_bool).unwrap_or(true);
                    if let Some(kp) = item.get("knowledge").filter(|v| v.is_object()) {
                        let mut parsed_kp = parse_knowledge_json(kp, ch.idx);
                        for k in &mut parsed_kp {
                            k.selected = keep;
                            if k.id.trim().is_empty() {
                                k.id = format!("ch-{}-{}", ch.slug, slugify(&k.term));
                            }
                        }
                        knowledge.extend(parsed_kp);
                    }
                    chapters.push(ch);
                } else if let Ok(ch) = serde_json::from_value::<Chapter>(item.clone()) {
                    chapters.push(ch);
                }
            }
        }

        // Load Rust `knowledge` array if present
        if knowledge.is_empty() {
            if let Some(arr) = obj.get("knowledge").and_then(Value::as_array) {
                for item in arr {
                    if let Ok(k) = serde_json::from_value::<KnowledgeItem>(item.clone()) {
                        knowledge.push(k);
                    }
                }
            }
        }

        // Fall back to Python `resource_pool` snapshot if chapter knowledge was empty
        if knowledge.is_empty() {
            if let Some(rp) = obj.get("resource_pool").filter(|v| v.is_object()) {
                knowledge = parse_knowledge_json(rp, 1);
            }
        }

        let chat_history: Vec<ChatMessage> = obj
            .get("chat_history")
            .or_else(|| val.pointer("/design/chat_history"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(parse_chat_message_compat).collect())
            .unwrap_or_default();

        let draft_section_json = obj
            .get("draft_section_json")
            .filter(|v| !v.is_null())
            .cloned()
            .or_else(|| {
                val.pointer("/design/draft_sections")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.last())
                    .cloned()
            });

        let previous_draft_json = obj
            .get("previous_draft_json")
            .filter(|v| !v.is_null())
            .cloned();

        let imported_section_ids: Vec<String> = obj
            .get("imported_section_ids")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let profile = obj
            .get("profile")
            .and_then(|v| serde_json::from_value::<DocumentProfile>(v.clone()).ok())
            .or_else(|| {
                obj.get("markdown")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(profile_document)
            });

        let is_blank = obj
            .get("is_blank")
            .and_then(Value::as_bool)
            .unwrap_or(source_file.is_none() && chapters.is_empty());

        Ok(Self {
            schema_version,
            id,
            name,
            target_lang,
            source_lang,
            is_blank,
            stage,
            source_file,
            profile,
            chapters,
            knowledge,
            chat_history,
            draft_section_json,
            previous_draft_json,
            imported_section_ids,
        })
    }

    /// Load a single project from its `project.json` path (supporting both Rust and Python formats).
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, AiError> {
        let p = path.as_ref();
        let raw = fs::read_to_string(p)?;
        let val: Value = serde_json::from_str(&raw).map_err(|e| AiError::Json(e.to_string()))?;
        let fallback_id = p
            .parent()
            .and_then(|d| d.file_name())
            .and_then(|s| s.to_str());
        Self::from_json_value(&val, fallback_id)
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
            if p.is_file() {
                if let Ok(proj) = Self::load_from_path(&p) {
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
        json!({
            "vocab": vocab,
            "expressions": expressions,
            "grammarPoints": grammar,
        })
    }
}
