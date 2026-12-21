//! Genre tag mapping and multi-template generation batch planner.
//!
//! Mirrors `retired-python-gui/src/backend/ai_genre.py`: maps `[intro]`, `[practice]`, `[review]`,
//! `[listening]`, `[dialogue]`, `[guide]`, `[reading]`, `[mastery]`, `[mixed]` directives
//! from prompts to Turna lesson templates and plans multi-template generation batches.

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

fn genre_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[([a-zA-Z]+)\]").expect("valid genre tag regex"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenreTemplateMeta {
    pub tag: &'static str,
    pub template: &'static str,
    pub label: &'static str,
    pub primary_key: &'static str,
    pub description: &'static str,
    pub suggested_types: &'static [&'static str],
}

pub const GENRE_TEMPLATES: &[GenreTemplateMeta] = &[
    GenreTemplateMeta {
        tag: "[intro]",
        template: "intro",
        label: "认识新词",
        primary_key: "subLessons",
        description: "通过展示新词、翻译句子和填空引导学生认识生词。",
        suggested_types: &["showWord", "translateSentence", "fillBlank"],
    },
    GenreTemplateMeta {
        tag: "[practice]",
        template: "practice",
        label: "巩固练习",
        primary_key: "subLessons",
        description: "通过多轮互动练习巩固词汇和句型。",
        suggested_types: &[
            "multipleChoice",
            "translateSentence",
            "fillBlank",
            "reorderSentence",
        ],
    },
    GenreTemplateMeta {
        tag: "[review]",
        template: "review",
        label: "复习",
        primary_key: "stages",
        description: "复习已学内容，使用平铺 stages 题池配合 reviewPolicy（或兼容旧 subLessons）。",
        suggested_types: &[
            "multipleChoice",
            "fillBlank",
            "translateSentence",
            "reorderSentence",
        ],
    },
    GenreTemplateMeta {
        tag: "[listening]",
        template: "listening",
        label: "听力训练",
        primary_key: "listeningPhases",
        description: "通过听力阶段训练学生的听力理解。",
        suggested_types: &["listenAndPick", "typeTheWord", "listenOnly"],
    },
    GenreTemplateMeta {
        tag: "[dialogue]",
        template: "dialogue",
        label: "情景对话",
        primary_key: "dialogueScene",
        description: "角色对话场景（dialogueScene）穿插学习者回应题目（stages）。",
        suggested_types: &[
            "multipleChoice",
            "fillBlank",
            "translateSentence",
            "reorderSentence",
        ],
    },
    GenreTemplateMeta {
        tag: "[guide]",
        template: "guide",
        label: "分页导览",
        primary_key: "pages",
        description: "无判分页式导览课（pages），由说明、词卡、分类、词缀拼接、语序探索块构成。",
        suggested_types: &[],
    },
    GenreTemplateMeta {
        tag: "[reading]",
        template: "reading",
        label: "阅读理解",
        primary_key: "readingPassage",
        description: "提供阅读材料并配合阅读理解题目。",
        suggested_types: &["readingMcq", "readingTrueFalse", "readingShortAnswer"],
    },
    GenreTemplateMeta {
        tag: "[mastery]",
        template: "mastery",
        label: "综合测验",
        primary_key: "stages",
        description: "单元末综合测验，覆盖多种题型。",
        suggested_types: &[
            "multipleChoice",
            "translateSentence",
            "fillBlank",
            "multiSelect",
        ],
    },
    GenreTemplateMeta {
        tag: "[mixed]",
        template: "mixed",
        label: "混合",
        primary_key: "",
        description: "在一个 section 中混合使用多种模板，适合综合课程。",
        suggested_types: &[],
    },
];

pub fn find_genre_meta(tag_or_name: &str) -> Option<&'static GenreTemplateMeta> {
    let lower = tag_or_name.trim().to_ascii_lowercase();
    let tag = if lower.starts_with('[') {
        lower
    } else {
        format!("[{lower}]")
    };
    GENRE_TEMPLATES.iter().find(|m| m.tag == tag)
}

/// Map a genre tag (with or without brackets) to a canonical lesson template name (`"mixed"` fallback).
pub fn genre_to_template(genre: &str) -> &'static str {
    find_genre_meta(genre)
        .map(|m| m.template)
        .unwrap_or("mixed")
}

/// Human-readable Chinese label for a lesson template.
pub fn template_label(template: &str) -> &'static str {
    let lower = template.trim().to_ascii_lowercase();
    GENRE_TEMPLATES
        .iter()
        .find(|m| m.template == lower)
        .map(|m| m.label)
        .unwrap_or("混合")
}

/// Return the first recognized genre tag (e.g. `"[intro]"`) found in `text`.
pub fn parse_genre_tag(text: &str) -> Option<String> {
    let re = genre_tag_re();
    for cap in re.captures_iter(text) {
        let tag = format!("[{}]", cap[1].to_ascii_lowercase());
        if find_genre_meta(&tag).is_some() {
            return Some(tag);
        }
    }
    None
}

/// Return all unique recognized genre tags found in `text`, preserving first-seen order.
pub fn genre_tags_in_text(text: &str) -> Vec<String> {
    let re = genre_tag_re();
    let mut found = Vec::new();
    for cap in re.captures_iter(text) {
        let tag = format!("[{}]", cap[1].to_ascii_lowercase());
        if find_genre_meta(&tag).is_some() && !found.contains(&tag) {
            found.push(tag);
        }
    }
    found
}

/// Prompt block explaining available `[genre]` tags to the model.
pub fn genre_prompt_block() -> String {
    let mut lines = vec![
        "可用 genre 标签（用户可在主题或额外指令中插入这些标签来指定模板）：".to_string(),
    ];
    for meta in GENRE_TEMPLATES {
        let pk = if meta.primary_key.is_empty() {
            "混合"
        } else {
            meta.primary_key
        };
        lines.push(format!(
            "{} → {}（template={}，主键={}）：{}",
            meta.tag, meta.label, meta.template, pk, meta.description
        ));
    }
    lines.push(
        "规则：如果用户在主题或额外指令中插入了 genre 标签，请按标签为对应单元或课时生成相应模板结构；未标注的部分回退到默认模板。"
            .to_string(),
    );
    lines.join("\n")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenreBatchDirective {
    pub tag: String,
    pub template: String,
    pub label: String,
    pub topic_segment: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenreBatchPlan {
    pub directives: Vec<GenreBatchDirective>,
    pub fallback_template: String,
    pub is_multi_template: bool,
}

impl GenreBatchPlan {
    /// Expand the batch plan into `lesson_count` lesson templates in order.
    pub fn lesson_templates_for_count(&self, lesson_count: usize) -> Vec<String> {
        if lesson_count == 0 {
            return Vec::new();
        }
        if self.directives.is_empty() {
            return vec![self.fallback_template.clone(); lesson_count];
        }
        (0..lesson_count)
            .map(|i| self.directives[i % self.directives.len()].template.clone())
            .collect()
    }
}

/// Parse ordered `[genre]` directives and their associated topic segments from a prompt string.
pub fn parse_genre_directives(text: &str) -> Vec<GenreBatchDirective> {
    let re = genre_tag_re();
    let matches: Vec<(usize, usize, &'static GenreTemplateMeta)> = re
        .captures_iter(text)
        .filter_map(|cap| {
            let full = cap.get(0)?;
            let tag = format!("[{}]", cap[1].to_ascii_lowercase());
            let meta = find_genre_meta(&tag)?;
            Some((full.start(), full.end(), meta))
        })
        .collect();

    let mut out = Vec::new();
    for (idx, &(_, end, meta)) in matches.iter().enumerate() {
        let next_start = matches.get(idx + 1).map(|m| m.0).unwrap_or(text.len());
        let segment = text[end..next_start]
            .trim()
            .trim_matches(|c: char| matches!(c, '；' | ';' | '，' | ',' | '。' | '+' | '|' | '/'))
            .trim()
            .to_string();
        out.push(GenreBatchDirective {
            tag: meta.tag.to_string(),
            template: meta.template.to_string(),
            label: meta.label.to_string(),
            topic_segment: segment,
        });
    }
    out
}

/// Plan multi-template generation batches from `[genre]` directives in `text`.
pub fn plan_genre_batches(text: &str, default_template: &str) -> GenreBatchPlan {
    let fallback = if default_template.trim().is_empty() {
        "mixed".to_string()
    } else {
        default_template.trim().to_ascii_lowercase()
    };
    let directives = parse_genre_directives(text);
    let mut distinct: Vec<&str> = Vec::new();
    for d in &directives {
        if !distinct.contains(&d.template.as_str()) {
            distinct.push(d.template.as_str());
        }
    }
    let is_multi_template = distinct.len() >= 2;
    GenreBatchPlan {
        directives,
        fallback_template: fallback,
        is_multi_template,
    }
}
