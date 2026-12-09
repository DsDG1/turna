//! Saved prompt template library (with 20-entry prompt history + `[genre]` interpolation)
//! and 7-block customizable knowledge extraction prompts (with built-in Turkish <-> Chinese pack).
//!
//! Mirrors `tool/gui/src/backend/prompt_library.py` & `knowledge_prompt_templates.py`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use turna_course_core::write_json_atomic;

use crate::textbook::DocumentKind;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptTemplate {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub genre: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptLibrary {
    #[serde(default)]
    pub templates: Vec<PromptTemplate>,
    #[serde(default)]
    pub history: Vec<String>,
}

impl Default for PromptLibrary {
    fn default() -> Self {
        Self {
            templates: vec![
                PromptTemplate {
                    id: "tpl-cafe-a1".to_string(),
                    name: "A1 情景交际精讲".to_string(),
                    genre: "对话".to_string(),
                    text: "按 [genre] 体裁设计：每课含 1 组自然情景短对话 + 词块填空 + 听音选词，突出日常高频表达。".to_string(),
                },
                PromptTemplate {
                    id: "tpl-grammar-drill".to_string(),
                    name: "语法形态对比训练".to_string(),
                    genre: "语法".to_string(),
                    text: "按 [genre] 体裁设计：先用导览页讲清词缀/元音和谐规则，再配 4 道递进式填空与语序排列题。".to_string(),
                },
                PromptTemplate {
                    id: "tpl-reading-spiral".to_string(),
                    name: "分级阅读 + 螺旋复现".to_string(),
                    genre: "阅读".to_string(),
                    text: "按 [genre] 体裁设计：提供 80-120 词地道短文与完整 wordFormMap，配阅读选择、判断与简答。".to_string(),
                },
            ],
            history: Vec::new(),
        }
    }
}

impl PromptLibrary {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        write_json_atomic(path, self).map_err(|e| format!("保存 Prompt 库失败: {e}"))
    }

    pub fn push_history(&mut self, prompt: &str) {
        let p = prompt.trim();
        if p.is_empty() {
            return;
        }
        self.history.retain(|h| h != p);
        self.history.insert(0, p.to_string());
        self.history.truncate(20);
    }

    pub fn upsert_template(&mut self, name: &str, genre: &str, text: &str) {
        let n = name.trim();
        if n.is_empty() || text.trim().is_empty() {
            return;
        }
        if let Some(existing) = self.templates.iter_mut().find(|t| t.name == n) {
            existing.genre = genre.trim().to_string();
            existing.text = text.trim().to_string();
        } else {
            self.templates.push(PromptTemplate {
                id: format!("tpl-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
                name: n.to_string(),
                genre: genre.trim().to_string(),
                text: text.trim().to_string(),
            });
        }
    }

    pub fn delete_template(&mut self, id: &str) {
        self.templates.retain(|t| t.id != id);
    }

    /// Replace `[genre]` placeholder with active document kind label.
    pub fn interpolate(template: &str, genre_label: &str) -> String {
        template.replace("[genre]", genre_label)
    }
}

/// 7-block customizable knowledge extraction prompt template overrides (keyed by e.g. `"tr->zh"`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KnowledgePromptTemplates {
    #[serde(default)]
    pub system_role: String,
    #[serde(default)]
    pub vocab_rules: String,
    #[serde(default)]
    pub expression_rules: String,
    #[serde(default)]
    pub grammar_rules: String,
    #[serde(default)]
    pub dialogue_rules: String,
    #[serde(default)]
    pub reading_rules: String,
    #[serde(default)]
    pub syllabus_rules: String,
}

pub const EXTRACTION_PROMPT_BLOCKS: &[(&str, &str)] = &[
    ("system_role", "1. 系统角色与输出契约"),
    ("vocab_rules", "2. 词汇抽取规则"),
    ("expression_rules", "3. 常用表达抽取规则"),
    ("grammar_rules", "4. 语法点抽取规则"),
    ("dialogue_rules", "5. 对话书专项补充"),
    ("reading_rules", "6. 阅读材料专项补充"),
    ("syllabus_rules", "7. 教学大纲专项补充"),
];

impl KnowledgePromptTemplates {
    /// Built-in default prompt pack (includes specialized Turkish <-> Chinese rules).
    pub fn default_for_pair(target_lang: &str, source_lang: &str) -> Self {
        let is_tr = target_lang.trim().eq_ignore_ascii_case("tr")
            || target_lang.trim().eq_ignore_ascii_case("turkish");
        if is_tr {
            Self {
                system_role: format!(
                    "你是专业土耳其语教材教研知识抽取专家（{target_lang} <-> {source_lang}）。\
                     严格仅输出合法 JSON 对象：{{\"vocab\":[{{\"term\",\"translation\",\"notes\"}}],\
                     \"expressions\":[{{\"term\",\"translation\",\"notes\"}}],\
                     \"grammar\":[{{\"title\",\"explanation\"}}]}}。严禁编造原文未出现的目标语形式。"
                ),
                vocab_rules: "词汇必须还原为土耳其语标准词典原形（动词以 -mak/-mek 不定式给出），保留所有特殊字母（ç, ğ, ı, İ, ö, ş, ü），附简明中文释义与词性备注。".to_string(),
                expression_rules: "抽取完整交际短语/高频寒暄/固定搭配（如 Hoş geldiniz、Bir çay lütfen），保留礼貌级别与使用场景备注。".to_string(),
                grammar_rules: "提炼清晰可教的土耳其语语法点（如元音和谐、格后缀 -de/-da/-e/-a、人称后缀、现在进行时 -iyor），用中文写清构成规则与 1-2 个原文例句。".to_string(),
                dialogue_rules: "对话书重点抽取角色高频轮次表达、礼貌请求/回应套语以及场景核心名词。".to_string(),
                reading_rules: "阅读材料重点抽取高频实词原形、变形词根映射线索及核心句式结构。".to_string(),
                syllabus_rules: "教学纲领重点抽取各单元 Can-Do 目标词汇、交际功能表达与规定语法条目。".to_string(),
            }
        } else {
            Self {
                system_role: format!(
                    "You are a language textbook knowledge extractor ({target_lang} <-> {source_lang}). \
                     Output ONLY valid JSON with keys `vocab` ([{{term, translation, notes}}]), \
                     `expressions` ([{{term, translation, notes}}]), and `grammar` ([{{title, explanation}}]). \
                     Never fabricate target-language forms not grounded in the source text."
                ),
                vocab_rules: "Extract lemma/citation forms for core vocabulary with accurate translations and concise usage notes.".to_string(),
                expression_rules: "Extract multi-word functional expressions, greetings, and idiomatic phrases grounded in the text.".to_string(),
                grammar_rules: "Extract teachable grammar points with concise explanations grounded in chapter examples.".to_string(),
                dialogue_rules: "For dialogue books, prioritize conversational turns, polite requests, and situational phrases.".to_string(),
                reading_rules: "For reading passages, prioritize key content words, collocations, and discourse structures.".to_string(),
                syllabus_rules: "For syllabi/curricula, extract canonical unit vocabulary, communicative functions, and grammar goals.".to_string(),
            }
        }
    }

    pub fn block_value(&self, key: &str) -> &str {
        match key {
            "system_role" => &self.system_role,
            "vocab_rules" => &self.vocab_rules,
            "expression_rules" => &self.expression_rules,
            "grammar_rules" => &self.grammar_rules,
            "dialogue_rules" => &self.dialogue_rules,
            "reading_rules" => &self.reading_rules,
            "syllabus_rules" => &self.syllabus_rules,
            _ => "",
        }
    }

    pub fn set_block(&mut self, key: &str, value: String) {
        match key {
            "system_role" => self.system_role = value,
            "vocab_rules" => self.vocab_rules = value,
            "expression_rules" => self.expression_rules = value,
            "grammar_rules" => self.grammar_rules = value,
            "dialogue_rules" => self.dialogue_rules = value,
            "reading_rules" => self.reading_rules = value,
            "syllabus_rules" => self.syllabus_rules = value,
            _ => {}
        }
    }

    /// Compose the final system prompt for `doc_kind`, overlaying any non-empty custom blocks
    /// on top of defaults.
    pub fn render_system_prompt(
        target_lang: &str,
        source_lang: &str,
        doc_kind: DocumentKind,
        overrides: Option<&KnowledgePromptTemplates>,
    ) -> String {
        let base = Self::default_for_pair(target_lang, source_lang);
        let pick = |key: &str| -> String {
            if let Some(ov) = overrides {
                let v = ov.block_value(key).trim();
                if !v.is_empty() {
                    return v.to_string();
                }
            }
            base.block_value(key).to_string()
        };

        let mut parts = vec![
            pick("system_role"),
            format!("【词汇】{}", pick("vocab_rules")),
            format!("【表达】{}", pick("expression_rules")),
            format!("【语法】{}", pick("grammar_rules")),
        ];
        match doc_kind {
            DocumentKind::Dialogue => parts.push(format!("【体裁补充】{}", pick("dialogue_rules"))),
            DocumentKind::Reading => parts.push(format!("【体裁补充】{}", pick("reading_rules"))),
            DocumentKind::Syllabus => parts.push(format!("【体裁补充】{}", pick("syllabus_rules"))),
            DocumentKind::Grammar | DocumentKind::Textbook => {}
        }
        parts.join("\n")
    }

    /// Resolve a custom prompt string or JSON-encoded `KnowledgePromptTemplates` from a
    /// `BTreeMap<String, String>` keyed by language pair (`"tr->zh"` / `"tr->Chinese"` / `"default"`).
    pub fn resolve_from_settings_map(
        map: &BTreeMap<String, String>,
        target_lang: &str,
        source_lang: &str,
        doc_kind: DocumentKind,
    ) -> String {
        let t = target_lang.trim().to_ascii_lowercase();
        let s = if source_lang.trim().eq_ignore_ascii_case("chinese") {
            "zh"
        } else {
            source_lang.trim()
        }
        .to_ascii_lowercase();
        let candidates = [
            format!("{t}->{s}"),
            format!("{t}->{}", source_lang.trim().to_ascii_lowercase()),
            t,
            "default".to_string(),
        ];
        for key in &candidates {
            if let Some(raw) = map.get(key) {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(tpl) = serde_json::from_str::<KnowledgePromptTemplates>(trimmed) {
                    return Self::render_system_prompt(target_lang, source_lang, doc_kind, Some(&tpl));
                }
                // Plain text override
                return trimmed.to_string();
            }
        }
        Self::render_system_prompt(target_lang, source_lang, doc_kind, None)
    }
}
