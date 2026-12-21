//! Domain schema constants, templates, guide blocks, and interaction field specs.
//!
//! Mirrors the retired Python editor, `lesson_content.py`,
//! `tool/course_cli.py`, and Flutter `lib/domain/course/*.dart`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::model::{CourseBundle, Lesson};

/// Canonical 16 vocabulary/expression tags from `tool/course_cli.py`.
pub const ALLOWED_TAGS: &[&str] = &[
    "pronoun",
    "greeting",
    "verb",
    "noun",
    "animal",
    "color",
    "number",
    "emotion",
    "nature",
    "travel",
    "food",
    "family",
    "question",
    "particle",
    "adjective",
    "adverb",
];

/// Canonical 10 closed-set POS tags from `tool/course_cli.py` & `lib/domain/course/pos_tag.dart`.
pub const POS_TAGS: &[&str] = &[
    "noun",
    "verb",
    "adjective",
    "adverb",
    "pronoun",
    "preposition",
    "conjunction",
    "interjection",
    "numeral",
    "determiner",
];

/// Canonical 5 guide block `runtimeType` values matching `lib/domain/course/guide_page.dart`.
pub const GUIDE_BLOCK_TYPES: &[&str] = &[
    "text",
    "terms",
    "classification",
    "suffixBuilder",
    "wordOrder",
];

/// Canonical 6 `LessonType` values matching `lib/domain/course/lesson.dart`.
pub const LESSON_TYPES: &[&str] = &[
    "normal",
    "listening",
    "dialogue",
    "reading",
    "review",
    "challenge",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ListeningPhaseType {
    WordPairing,
    Dialogue,
    Summary,
}

impl ListeningPhaseType {
    pub const ALL: &'static [ListeningPhaseType] = &[
        ListeningPhaseType::WordPairing,
        ListeningPhaseType::Dialogue,
        ListeningPhaseType::Summary,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ListeningPhaseType::WordPairing => "wordPairing",
            ListeningPhaseType::Dialogue => "dialogue",
            ListeningPhaseType::Summary => "summary",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s {
            "wordPairing" => Some(ListeningPhaseType::WordPairing),
            "dialogue" => Some(ListeningPhaseType::Dialogue),
            "summary" => Some(ListeningPhaseType::Summary),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ListeningPhaseType::WordPairing => "听音配对 (wordPairing)",
            ListeningPhaseType::Dialogue => "对话理解 (dialogue)",
            ListeningPhaseType::Summary => "摘要回顾 (summary)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TemplateType {
    Guide,
    Intro,
    Practice,
    Review,
    Listening,
    Dialogue,
    Reading,
    Mastery,
    Legacy,
}

impl TemplateType {
    pub const ALL: &'static [TemplateType] = &[
        TemplateType::Guide,
        TemplateType::Intro,
        TemplateType::Practice,
        TemplateType::Review,
        TemplateType::Listening,
        TemplateType::Dialogue,
        TemplateType::Reading,
        TemplateType::Mastery,
        TemplateType::Legacy,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TemplateType::Guide => "guide",
            TemplateType::Intro => "intro",
            TemplateType::Practice => "practice",
            TemplateType::Review => "review",
            TemplateType::Listening => "listening",
            TemplateType::Dialogue => "dialogue",
            TemplateType::Reading => "reading",
            TemplateType::Mastery => "mastery",
            TemplateType::Legacy => "legacy",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "guide" => TemplateType::Guide,
            "intro" => TemplateType::Intro,
            "practice" => TemplateType::Practice,
            "review" => TemplateType::Review,
            "listening" => TemplateType::Listening,
            "dialogue" => TemplateType::Dialogue,
            "reading" => TemplateType::Reading,
            "mastery" => TemplateType::Mastery,
            _ => TemplateType::Legacy,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TemplateType::Guide => "分页导览",
            TemplateType::Intro => "认识新词",
            TemplateType::Practice => "巩固练习",
            TemplateType::Review => "复习",
            TemplateType::Listening => "听力训练",
            TemplateType::Dialogue => "情景对话",
            TemplateType::Reading => "阅读理解",
            TemplateType::Mastery => "综合测验",
            TemplateType::Legacy => "基础题",
        }
    }

    /// Canonical `LessonType` (`lesson.type`) matching `lib/domain/course/lesson.dart`.
    pub fn default_lesson_type(self) -> &'static str {
        match self {
            TemplateType::Listening => "listening",
            TemplateType::Dialogue => "dialogue",
            TemplateType::Reading => "reading",
            TemplateType::Review => "review",
            TemplateType::Mastery => "challenge",
            TemplateType::Guide
            | TemplateType::Intro
            | TemplateType::Practice
            | TemplateType::Legacy => "normal",
        }
    }

    /// RGB color matching `TEMPLATE_COLORS` in `lesson_content.py` / `theme_tokens.py`.
    pub fn badge_rgb(self) -> [u8; 3] {
        match self {
            TemplateType::Guide => [0x4A, 0x95, 0xA8], // #4A95A8 brandSky
            TemplateType::Listening => [0x1F, 0x72, 0x7E], // #1F727E BRAND_TEAL
            TemplateType::Dialogue => [0xB8, 0x5C, 0x3F], // #B85C3F anatolianClay
            TemplateType::Reading => [0x10, 0xB9, 0x81], // #10B981 emerald
            TemplateType::Mastery => [0xF5, 0x9E, 0x0B], // #F59E0B amber
            TemplateType::Intro => [0x63, 0x66, 0xF1], // #6366F1 indigo
            TemplateType::Practice => [0x8B, 0x5C, 0xF6], // #8B5CF6 violet
            TemplateType::Review => [0xEC, 0x48, 0x99], // #EC4899 rose
            TemplateType::Legacy => [0x6B, 0x72, 0x80], // #6B7280 slate
        }
    }

    pub fn primary_content_key(self) -> &'static str {
        match self {
            TemplateType::Guide => "pages",
            TemplateType::Intro | TemplateType::Practice | TemplateType::Review => "subLessons",
            TemplateType::Listening => "listeningPhases",
            TemplateType::Dialogue | TemplateType::Mastery | TemplateType::Legacy => "stages",
            TemplateType::Reading => "readingPassage",
        }
    }

    /// Canonical allowed content keys for this template (mirrors `CONTENT_BY_TEMPLATE`).
    pub fn allowed_content_keys(self) -> &'static [&'static str] {
        match self {
            TemplateType::Guide => &["pages", "linkedGrammarPointIds"],
            TemplateType::Intro | TemplateType::Practice => {
                &["subLessons", "linkedGrammarPointIds"]
            }
            TemplateType::Review => &[
                "subLessons",
                "stages",
                "reviewPolicy",
                "linkedGrammarPointIds",
            ],
            TemplateType::Listening => &["listeningPhases", "linkedGrammarPointIds"],
            TemplateType::Dialogue => &["dialogueScene", "stages", "linkedGrammarPointIds"],
            TemplateType::Reading => &["readingPassage", "stages", "linkedGrammarPointIds"],
            TemplateType::Mastery => &["stages", "linkedGrammarPointIds"],
            TemplateType::Legacy => &[
                "stages",
                "subLessons",
                "listeningPhases",
                "linkedGrammarPointIds",
            ],
        }
    }

    /// Whether this template has a dedicated visual blueprint editor.
    pub fn prefers_blueprint(self) -> bool {
        matches!(
            self,
            TemplateType::Listening
                | TemplateType::Reading
                | TemplateType::Dialogue
                | TemplateType::Guide
                | TemplateType::Mastery
        )
    }

    /// Build canonical empty `Lesson.content` map matching `lesson_content.py`.
    pub fn default_content(self) -> Map<String, Value> {
        let mut map = Map::new();
        match self {
            TemplateType::Guide => {
                map.insert("pages".to_string(), json!([]));
                map.insert("linkedGrammarPointIds".to_string(), json!([]));
            }
            TemplateType::Intro | TemplateType::Practice | TemplateType::Review => {
                map.insert("subLessons".to_string(), json!([]));
                map.insert("linkedGrammarPointIds".to_string(), json!([]));
            }
            TemplateType::Listening => {
                map.insert("listeningPhases".to_string(), json!([]));
                map.insert("linkedGrammarPointIds".to_string(), json!([]));
            }
            TemplateType::Dialogue => {
                map.insert("dialogueScene".to_string(), empty_dialogue_scene());
                map.insert("stages".to_string(), json!([]));
                map.insert("linkedGrammarPointIds".to_string(), json!([]));
            }
            TemplateType::Reading => {
                map.insert("readingPassage".to_string(), empty_reading_passage());
                map.insert("stages".to_string(), json!([]));
                map.insert("linkedGrammarPointIds".to_string(), json!([]));
            }
            TemplateType::Mastery | TemplateType::Legacy => {
                map.insert("stages".to_string(), json!([]));
                map.insert("linkedGrammarPointIds".to_string(), json!([]));
            }
        }
        map
    }
}

/// Canonical empty `ReadingPassage` JSON matching `lib/domain/course/reading_passage.dart`.
pub fn empty_reading_passage() -> Value {
    json!({
        "title": "",
        "paragraphs": [],
        "difficulty": 1,
        "linkedWordIds": [],
        "linkedExpressionIds": [],
        "wordFormMap": {},
        "imageAsset": "",
        "imageAlt": ""
    })
}

/// Canonical empty `DialogueScene` JSON matching `lib/domain/course/dialogue_scene.dart`.
pub fn empty_dialogue_scene() -> Value {
    json!({
        "id": CourseBundle::next_short_id("scene"),
        "title": "",
        "characters": [
            { "id": "speaker-1", "name": "Ayşe", "imageAsset": "" },
            { "id": "learner", "name": "你", "imageAsset": "" }
        ],
        "turns": []
    })
}

/// Canonical `GuideBlock` JSON matching `lib/domain/course/guide_page.dart` (`runtimeType` + `id`).
pub fn default_guide_block(kind: &str) -> Value {
    let bid = CourseBundle::next_short_id("gb");
    match kind {
        "terms" => json!({
            "runtimeType": "terms",
            "id": bid,
            "title": "关键术语",
            "compact": false,
            "items": [
                {
                    "text": "Merhaba",
                    "translation": "你好",
                    "note": ""
                }
            ]
        }),
        "classification" => {
            let c1 = CourseBundle::next_short_id("gc");
            let c2 = CourseBundle::next_short_id("gc");
            json!({
                "runtimeType": "classification",
                "id": bid,
                "title": "分类练习",
                "instruction": "将词语归入对应类别",
                "categories": [
                    { "id": c1, "label": "前元音", "description": "e, i, ö, ü" },
                    { "id": c2, "label": "后元音", "description": "a, ı, o, u" }
                ],
                "cards": [
                    {
                        "id": CourseBundle::next_short_id("gcard"),
                        "text": "ev",
                        "categoryId": c1,
                        "hint": "",
                        "highlight": "e"
                    }
                ],
                "completionNote": ""
            })
        }
        "suffixBuilder" => json!({
            "runtimeType": "suffixBuilder",
            "id": bid,
            "title": "词缀构造器",
            "instruction": "点击观察词根如何逐层加缀",
            "examples": [
                {
                    "id": CourseBundle::next_short_id("gex"),
                    "root": "ev",
                    "rootMeaning": "家",
                    "label": "复数变化",
                    "steps": [
                        {
                            "suffix": "-ler",
                            "result": "evler",
                            "meaning": "家（复数）"
                        }
                    ]
                }
            ]
        }),
        "wordOrder" => json!({
            "runtimeType": "wordOrder",
            "id": bid,
            "title": "语序演示",
            "translation": "我在学土耳其语",
            "tokens": [
                {
                    "id": CourseBundle::next_short_id("gtok"),
                    "text": "Ben",
                    "role": "主语",
                    "meaning": "我",
                    "optional": true
                },
                {
                    "id": CourseBundle::next_short_id("gtok"),
                    "text": "Türkçe",
                    "role": "宾语",
                    "meaning": "土耳其语",
                    "optional": false
                },
                {
                    "id": CourseBundle::next_short_id("gtok"),
                    "text": "öğreniyorum",
                    "role": "谓语",
                    "meaning": "正在学习",
                    "optional": false
                }
            ],
            "optionalToggleLabel": "省略主语",
            "note": ""
        }),
        _ => json!({
            "runtimeType": "text",
            "id": bid,
            "title": "要点说明",
            "body": "在此输入导览说明正文。"
        }),
    }
}

/// Canonical empty `GuidePage` JSON matching `lib/domain/course/guide_page.dart`.
pub fn default_guide_page(title: &str) -> Value {
    json!({
        "id": CourseBundle::next_short_id("gp"),
        "title": title,
        "kicker": "",
        "intro": "",
        "blocks": [default_guide_block("text")]
    })
}

fn take_stages_from_content(old_content: &mut Map<String, Value>) -> Vec<Value> {
    if let Some(Value::Array(arr)) = old_content.remove("stages") {
        return arr;
    }
    if let Some(Value::Array(subs)) = old_content.remove("subLessons") {
        let mut stages = Vec::new();
        for mut sl in subs {
            if let Some(Value::Array(sl_stages)) =
                sl.as_object_mut().and_then(|o| o.remove("stages"))
            {
                stages.extend(sl_stages);
            }
        }
        return stages;
    }
    Vec::new()
}

/// Switch a lesson's template, preserving `linkedGrammarPointIds` and migrating existing items
/// into the new template's primary container whenever structurally compatible.
pub fn switch_template(lesson: &mut Lesson, new_template: TemplateType) {
    let old_template = lesson.template_type();
    if old_template == new_template && lesson.template.as_deref() == Some(new_template.as_str()) {
        return;
    }

    let mut old_content = std::mem::take(&mut lesson.content);
    let linked_gp = old_content.remove("linkedGrammarPointIds");

    let mut content = new_template.default_content();
    match new_template {
        TemplateType::Guide => {
            if let Some(Value::Array(pages)) = old_content.remove("pages") {
                if !pages.is_empty() {
                    content.insert("pages".to_string(), Value::Array(pages));
                }
            }
        }
        TemplateType::Intro | TemplateType::Practice | TemplateType::Review => {
            if let Some(Value::Array(subs)) = old_content.remove("subLessons") {
                if !subs.is_empty() {
                    content.insert("subLessons".to_string(), Value::Array(subs));
                } else if let Some(Value::Array(stages)) = old_content.remove("stages") {
                    if !stages.is_empty() {
                        content.insert(
                            "subLessons".to_string(),
                            json!([{
                                "id": CourseBundle::next_short_id("sl"),
                                "name": "小课 1",
                                "stages": stages
                            }]),
                        );
                    }
                }
            } else if let Some(Value::Array(stages)) = old_content.remove("stages") {
                if !stages.is_empty() {
                    content.insert(
                        "subLessons".to_string(),
                        json!([{
                            "id": CourseBundle::next_short_id("sl"),
                            "name": "小课 1",
                            "stages": stages
                        }]),
                    );
                }
            }
        }
        TemplateType::Listening => {
            if let Some(Value::Array(phases)) = old_content.remove("listeningPhases") {
                if !phases.is_empty() {
                    content.insert("listeningPhases".to_string(), Value::Array(phases));
                }
            }
        }
        TemplateType::Dialogue => {
            if let Some(scene) = old_content.remove("dialogueScene").filter(Value::is_object) {
                content.insert("dialogueScene".to_string(), scene);
            }
            let existing_stages = take_stages_from_content(&mut old_content);
            if !existing_stages.is_empty() {
                content.insert("stages".to_string(), Value::Array(existing_stages));
            }
        }
        TemplateType::Reading => {
            if let Some(rp) = old_content
                .remove("readingPassage")
                .filter(Value::is_object)
            {
                content.insert("readingPassage".to_string(), rp);
            }
            let existing_stages = take_stages_from_content(&mut old_content);
            if !existing_stages.is_empty() {
                content.insert("stages".to_string(), Value::Array(existing_stages));
            }
        }
        TemplateType::Mastery => {
            let existing_stages = take_stages_from_content(&mut old_content);
            if !existing_stages.is_empty() {
                // Mastery requires a single stage: merge all items into stage 0.
                let mut merged_items = Vec::new();
                for mut st in existing_stages {
                    if let Some(Value::Array(items)) =
                        st.as_object_mut().and_then(|o| o.remove("items"))
                    {
                        merged_items.extend(items);
                    }
                }
                if !merged_items.is_empty() {
                    content.insert(
                        "stages".to_string(),
                        json!([{
                            "id": CourseBundle::next_short_id("st"),
                            "name": "综合测验",
                            "items": merged_items
                        }]),
                    );
                }
            }
        }
        TemplateType::Legacy => {
            let existing_stages = take_stages_from_content(&mut old_content);
            if !existing_stages.is_empty() {
                content.insert("stages".to_string(), Value::Array(existing_stages));
            }
        }
    }

    if let Some(gp) = linked_gp {
        content.insert("linkedGrammarPointIds".to_string(), gp);
    }
    // Preserve `reviewPolicy` (for review) and any unknown/custom keys
    // inside `lesson.content` rather than silently stripping user-authored metadata.
    const STRUCTURAL_KEYS: &[&str] = &[
        "pages",
        "subLessons",
        "stages",
        "listeningPhases",
        "readingPassage",
        "dialogueScene",
        "linkedGrammarPointIds",
    ];
    for (k, v) in old_content {
        if !STRUCTURAL_KEYS.contains(&k.as_str()) && !content.contains_key(&k) {
            if k == "reviewPolicy" && new_template != TemplateType::Review {
                continue;
            }
            content.insert(k, v);
        }
    }

    lesson.template = Some(new_template.as_str().to_string());
    lesson.lesson_type = Some(new_template.default_lesson_type().to_string());
    lesson.content = content;
}

/// Normalize an interaction JSON object in place: ensure valid `id`, fill missing required
/// fields from `InteractionType::default_item_json()`, and strip legacy `correctAnswer` alias
/// when `answer` / `expected` is missing. Mirrors `lesson_content.py:normalize_item`.
pub fn normalize_item(item: &mut Value) {
    let Some(obj) = item.as_object_mut() else {
        return;
    };
    let Some(it) = obj
        .get("runtimeType")
        .and_then(Value::as_str)
        .and_then(InteractionType::from_str_opt)
    else {
        return;
    };
    // Migrate legacy `correctAnswer` into `answer` / `expected` if needed.
    if let Some(legacy_ans) = obj.remove("correctAnswer") {
        let target_key = match it {
            InteractionType::TranslateSentence
            | InteractionType::TypeTheWord
            | InteractionType::Dictation => "expected",
            InteractionType::ImageRecall => "answerText",
            InteractionType::ReadingShortAnswer => "expectedAnswer",
            _ => "answer",
        };
        if !obj.contains_key(target_key) {
            obj.insert(target_key.to_string(), legacy_ans);
        }
    }
    let needs_id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(|s| s.trim().is_empty())
        .unwrap_or(true);
    let needs_any_default = needs_id
        || it
            .field_specs()
            .iter()
            .any(|spec| spec.required && !obj.contains_key(spec.name))
        || match it {
            InteractionType::MultiSelect => {
                !obj.contains_key("minSelections") || !obj.contains_key("maxSelections")
            }
            InteractionType::ListenOnly | InteractionType::ReadAloud => !obj.contains_key("prompt"),
            _ => false,
        };
    if needs_any_default {
        if let Value::Object(def_map) = it.default_item_json() {
            for (k, v) in def_map {
                let missing_or_empty_id = k == "id" && needs_id;
                if missing_or_empty_id || !obj.contains_key(&k) {
                    obj.insert(k, v);
                }
            }
        }
    }
    // Keep MultiSelect min/max bounds coherent.
    if it == InteractionType::MultiSelect {
        let opt_len = obj
            .get("options")
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(0);
        if opt_len == 0 {
            obj.insert("minSelections".to_string(), json!(0));
            obj.insert("maxSelections".to_string(), json!(0));
        } else {
            let min_s = obj
                .get("minSelections")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, opt_len as u64);
            let max_s = obj
                .get("maxSelections")
                .and_then(Value::as_u64)
                .unwrap_or(opt_len as u64)
                .clamp(min_s, opt_len as u64);
            obj.insert("minSelections".to_string(), json!(min_s));
            obj.insert("maxSelections".to_string(), json!(max_s));
        }
    }
}

/// Convert arbitrary (including Turkish diacritics) text into a clean ASCII slug.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in text.chars() {
        let mapped = match ch {
            'ç' | 'Ç' => Some('c'),
            'ğ' | 'Ğ' => Some('g'),
            'ı' | 'İ' | 'i' | 'I' => Some('i'),
            'ö' | 'Ö' => Some('o'),
            'ş' | 'Ş' => Some('s'),
            'ü' | 'Ü' => Some('u'),
            c if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            _ => None,
        };
        if let Some(c) = mapped {
            out.push(c);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InteractionType {
    ShowWord,
    MultipleChoice,
    MultiSelect,
    FillBlank,
    TranslateSentence,
    ListenAndPick,
    TypeTheWord,
    ListenOnly,
    ReorderSentence,
    ReadingMcq,
    ReadingTrueFalse,
    ReadingShortAnswer,
    AnkiCard,
    AnkiHtmlCard,
    ReadAloud,
    ImageRecall,
    Dictation,
}

impl InteractionType {
    pub const ALL: &'static [InteractionType] = &[
        InteractionType::ShowWord,
        InteractionType::MultipleChoice,
        InteractionType::MultiSelect,
        InteractionType::FillBlank,
        InteractionType::TranslateSentence,
        InteractionType::ListenAndPick,
        InteractionType::TypeTheWord,
        InteractionType::ListenOnly,
        InteractionType::ReorderSentence,
        InteractionType::ReadingMcq,
        InteractionType::ReadingTrueFalse,
        InteractionType::ReadingShortAnswer,
        InteractionType::AnkiCard,
        InteractionType::AnkiHtmlCard,
        InteractionType::ReadAloud,
        InteractionType::ImageRecall,
        InteractionType::Dictation,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            InteractionType::ShowWord => "showWord",
            InteractionType::MultipleChoice => "multipleChoice",
            InteractionType::MultiSelect => "multiSelect",
            InteractionType::FillBlank => "fillBlank",
            InteractionType::TranslateSentence => "translateSentence",
            InteractionType::ListenAndPick => "listenAndPick",
            InteractionType::TypeTheWord => "typeTheWord",
            InteractionType::ListenOnly => "listenOnly",
            InteractionType::ReorderSentence => "reorderSentence",
            InteractionType::ReadingMcq => "readingMcq",
            InteractionType::ReadingTrueFalse => "readingTrueFalse",
            InteractionType::ReadingShortAnswer => "readingShortAnswer",
            InteractionType::AnkiCard => "ankiCard",
            InteractionType::AnkiHtmlCard => "ankiHtmlCard",
            InteractionType::ReadAloud => "readAloud",
            InteractionType::ImageRecall => "imageRecall",
            InteractionType::Dictation => "dictation",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s {
            "showWord" => Some(InteractionType::ShowWord),
            "multipleChoice" => Some(InteractionType::MultipleChoice),
            "multiSelect" => Some(InteractionType::MultiSelect),
            "fillBlank" => Some(InteractionType::FillBlank),
            "translateSentence" => Some(InteractionType::TranslateSentence),
            "listenAndPick" => Some(InteractionType::ListenAndPick),
            "typeTheWord" => Some(InteractionType::TypeTheWord),
            "listenOnly" => Some(InteractionType::ListenOnly),
            "reorderSentence" => Some(InteractionType::ReorderSentence),
            "readingMcq" => Some(InteractionType::ReadingMcq),
            "readingTrueFalse" => Some(InteractionType::ReadingTrueFalse),
            "readingShortAnswer" => Some(InteractionType::ReadingShortAnswer),
            "ankiCard" => Some(InteractionType::AnkiCard),
            "ankiHtmlCard" => Some(InteractionType::AnkiHtmlCard),
            "readAloud" => Some(InteractionType::ReadAloud),
            "imageRecall" => Some(InteractionType::ImageRecall),
            "dictation" => Some(InteractionType::Dictation),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            InteractionType::ShowWord => "展示生词",
            InteractionType::MultipleChoice => "选择题",
            InteractionType::MultiSelect => "多选题",
            InteractionType::FillBlank => "填空题",
            InteractionType::TranslateSentence => "翻译题",
            InteractionType::ListenAndPick => "听音选词",
            InteractionType::TypeTheWord => "听写题",
            InteractionType::ListenOnly => "只听不答",
            InteractionType::ReorderSentence => "排序句子",
            InteractionType::ReadingMcq => "阅读选择",
            InteractionType::ReadingTrueFalse => "阅读判断",
            InteractionType::ReadingShortAnswer => "阅读简答",
            InteractionType::AnkiCard => "记忆卡片",
            InteractionType::AnkiHtmlCard => "记忆卡片 (HTML)",
            InteractionType::ReadAloud => "跟读",
            InteractionType::ImageRecall => "看图回忆",
            InteractionType::Dictation => "纯音听写",
        }
    }

    pub fn field_specs(self) -> &'static [FieldSpec] {
        match self {
            InteractionType::ShowWord => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("wordId", FieldKind::RefWord),
                        FieldSpec::opt("context", FieldKind::String),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                        FieldSpec::opt("expressionId", FieldKind::RefExpression),
                        FieldSpec::opt("term", FieldKind::String),
                        FieldSpec::opt("translation", FieldKind::String),
                        FieldSpec::opt("pronunciation", FieldKind::String),
                        FieldSpec::opt("audioAsset", FieldKind::String),
                        FieldSpec::opt("imageAsset", FieldKind::String),
                        FieldSpec::opt("example", FieldKind::String),
                    ]
                }
            }
            InteractionType::MultipleChoice => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("prompt", FieldKind::String),
                        FieldSpec::req("options", FieldKind::StringList),
                        FieldSpec::req("correctIndex", FieldKind::Int),
                        FieldSpec::opt("imageAsset", FieldKind::String),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                        FieldSpec::opt("audioAssets", FieldKind::StringList),
                    ]
                }
            }
            InteractionType::MultiSelect => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("prompt", FieldKind::String),
                        FieldSpec::req("options", FieldKind::StringList),
                        FieldSpec::req("correctIndices", FieldKind::IntList),
                        FieldSpec::opt("minSelections", FieldKind::Int),
                        FieldSpec::opt("maxSelections", FieldKind::Int),
                        FieldSpec::opt("imageAsset", FieldKind::String),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::FillBlank => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("sentence", FieldKind::String),
                        FieldSpec::req("answer", FieldKind::String),
                        FieldSpec::opt("hint", FieldKind::String),
                        FieldSpec::opt("choices", FieldKind::StringList),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                        FieldSpec::opt("audioAssets", FieldKind::StringList),
                        FieldSpec::opt("imageAssets", FieldKind::StringList),
                    ]
                }
            }
            InteractionType::TranslateSentence => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("source", FieldKind::String),
                        FieldSpec::req("expected", FieldKind::String),
                        FieldSpec::opt("acceptedAnswers", FieldKind::StringList),
                        FieldSpec::opt("hints", FieldKind::StringList),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::ListenAndPick => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("audioAsset", FieldKind::String),
                        FieldSpec::req("prompt", FieldKind::String),
                        FieldSpec::req("options", FieldKind::StringList),
                        FieldSpec::req("correctIndex", FieldKind::Int),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::TypeTheWord => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("audioAsset", FieldKind::String),
                        FieldSpec::req("prompt", FieldKind::String),
                        FieldSpec::req("expected", FieldKind::String),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::ListenOnly => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::opt("audioAsset", FieldKind::String),
                        FieldSpec::opt("transcript", FieldKind::String),
                        FieldSpec::opt("prompt", FieldKind::String),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::ReorderSentence => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("scrambled", FieldKind::StringList),
                        FieldSpec::req("correct", FieldKind::StringList),
                        FieldSpec::opt("acceptedAnswers", FieldKind::StringList),
                        FieldSpec::opt("prompt", FieldKind::String),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::ReadingMcq => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("prompt", FieldKind::String),
                        FieldSpec::req("options", FieldKind::StringList),
                        FieldSpec::req("correctIndex", FieldKind::Int),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::ReadingTrueFalse => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("statement", FieldKind::String),
                        FieldSpec::req("answer", FieldKind::Bool),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::ReadingShortAnswer => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("prompt", FieldKind::String),
                        FieldSpec::req("expectedAnswer", FieldKind::String),
                        FieldSpec::opt("acceptedAnswers", FieldKind::StringList),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::AnkiCard => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("front", FieldKind::String),
                        FieldSpec::req("back", FieldKind::String),
                        FieldSpec::opt("hint", FieldKind::String),
                        FieldSpec::opt("sourceNoteId", FieldKind::String),
                        FieldSpec::opt("audioAssets", FieldKind::StringList),
                        FieldSpec::opt("imageAssets", FieldKind::StringList),
                        FieldSpec::opt("frontAudioAssets", FieldKind::StringList),
                        FieldSpec::opt("frontImageAssets", FieldKind::StringList),
                        FieldSpec::opt("backAudioAssets", FieldKind::StringList),
                        FieldSpec::opt("backImageAssets", FieldKind::StringList),
                    ]
                }
            }
            InteractionType::AnkiHtmlCard => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("frontHtml", FieldKind::String),
                        FieldSpec::req("backHtml", FieldKind::String),
                        FieldSpec::opt("css", FieldKind::String),
                        FieldSpec::opt("mediaBasePath", FieldKind::String),
                        FieldSpec::opt("allowJs", FieldKind::Bool),
                        FieldSpec::opt("sourceNoteId", FieldKind::String),
                        FieldSpec::opt("sourceCardId", FieldKind::String),
                        FieldSpec::opt("audioAssets", FieldKind::StringList),
                        FieldSpec::opt("wordId", FieldKind::String),
                    ]
                }
            }
            InteractionType::ReadAloud => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("targetText", FieldKind::String),
                        FieldSpec::opt("prompt", FieldKind::String),
                        FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    ]
                }
            }
            InteractionType::ImageRecall => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("imageAssets", FieldKind::StringList),
                        FieldSpec::req("answerText", FieldKind::String),
                        FieldSpec::opt("hint", FieldKind::String),
                        FieldSpec::opt("sourceNoteId", FieldKind::String),
                    ]
                }
            }
            InteractionType::Dictation => {
                const {
                    &[
                        FieldSpec::opt("id", FieldKind::String),
                        FieldSpec::req("audioAssets", FieldKind::StringList),
                        FieldSpec::req("expected", FieldKind::String),
                        FieldSpec::opt("hint", FieldKind::String),
                        FieldSpec::opt("sourceNoteId", FieldKind::String),
                    ]
                }
            }
        }
    }

    /// Build a valid default JSON object for a newly inserted interaction item.
    /// Aligns with `lesson_content.py:default_interaction`.
    pub fn default_item_json(self) -> Value {
        let prefix: String = self.as_str().chars().take(2).collect();
        let mut obj = Map::new();
        obj.insert(
            "id".to_string(),
            Value::String(CourseBundle::next_short_id(&prefix)),
        );
        obj.insert(
            "runtimeType".to_string(),
            Value::String(self.as_str().to_string()),
        );
        for spec in self.field_specs() {
            if !spec.required {
                continue;
            }
            let val = match spec.kind {
                FieldKind::String
                | FieldKind::RefWord
                | FieldKind::RefExpression
                | FieldKind::RefGrammar => Value::String(String::new()),
                FieldKind::Int => json!(0),
                FieldKind::Bool => json!(false),
                FieldKind::StringList => json!([]),
                FieldKind::IntList => json!([]),
            };
            obj.insert(spec.name.to_string(), val);
        }
        // Apply canonical non-zero optional defaults matching Flutter / lesson_content.py.
        match self {
            InteractionType::MultiSelect => {
                obj.insert("minSelections".to_string(), json!(1));
                obj.insert("maxSelections".to_string(), json!(2_147_483_647_i64));
            }
            InteractionType::ListenOnly => {
                obj.insert("prompt".to_string(), json!("Listen to the summary"));
            }
            InteractionType::ReadAloud => {
                obj.insert("prompt".to_string(), json!("Read the sentence aloud"));
            }
            _ => {}
        }
        Value::Object(obj)
    }
}

const SEMANTIC_FIELD_GROUPS: &[&[&str]] = &[
    &[
        "prompt",
        "sentence",
        "source",
        "statement",
        "front",
        "frontHtml",
    ],
    &[
        "expected",
        "answer",
        "expectedAnswer",
        "answerText",
        "targetText",
        "back",
        "backHtml",
    ],
    &["correctIndex", "correctIndices"],
    &["options"],
    &["choices"],
    &["acceptedAnswers"],
    &["wordId"],
    &["audioAsset"],
    &["audioAssets"],
    &["imageAsset"],
    &["imageAssets"],
    &["context"],
    &["transcript"],
    &["hints"],
    &["hint"],
    &["grammarPointId"],
    &["id"],
];

fn field_semantic_group(field: &str) -> Option<&'static str> {
    for group in SEMANTIC_FIELD_GROUPS {
        if group.contains(&field) {
            return Some(group[0]);
        }
    }
    None
}

/// Switch an interaction item to `new_type`, preserving its `id` and semantically equivalent
/// fields across runtime types (mirrors `lesson_content.py:switch_runtime_type`).
pub fn switch_runtime_type(item: &Value, new_type: InteractionType) -> Value {
    let mut new_item = new_type.default_item_json();
    let Some(old_map) = item.as_object() else {
        return new_item;
    };
    let Some(new_map) = new_item.as_object_mut() else {
        return new_item;
    };

    let new_specs = new_type.field_specs();
    let new_names: std::collections::HashSet<&str> = new_specs.iter().map(|s| s.name).collect();
    let mut semantic_values: std::collections::HashMap<String, Value> =
        std::collections::HashMap::new();

    for (k, v) in old_map {
        if k == "runtimeType" || v.is_null() {
            continue;
        }
        if new_names.contains(k.as_str()) {
            semantic_values.insert(k.clone(), v.clone());
            continue;
        }
        if let Some(group) = field_semantic_group(k) {
            semantic_values
                .entry(group.to_string())
                .or_insert_with(|| v.clone());
        }
    }

    for spec in new_specs {
        if spec.name == "id" {
            if let Some(id) = old_map
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                new_map.insert("id".to_string(), Value::String(id.to_string()));
            }
            continue;
        }
        let candidate = semantic_values.get(spec.name).cloned().or_else(|| {
            field_semantic_group(spec.name).and_then(|g| semantic_values.get(g).cloned())
        });
        let Some(val) = candidate else {
            continue;
        };
        let coerced = match spec.kind {
            FieldKind::String
            | FieldKind::RefWord
            | FieldKind::RefExpression
            | FieldKind::RefGrammar => match val {
                Value::String(s) => Some(Value::String(s)),
                _ => None,
            },
            FieldKind::StringList => match val {
                Value::Array(arr) if arr.iter().all(Value::is_string) => Some(Value::Array(arr)),
                Value::String(s) if !s.trim().is_empty() => {
                    Some(Value::Array(vec![Value::String(s)]))
                }
                _ => None,
            },
            FieldKind::IntList => match val {
                Value::Array(arr) if arr.iter().all(|v| v.as_i64().is_some()) => {
                    Some(Value::Array(arr))
                }
                Value::Number(n) if n.as_i64().is_some() => {
                    Some(Value::Array(vec![Value::Number(n)]))
                }
                _ => None,
            },
            FieldKind::Int => match val {
                Value::Number(n) if n.as_i64().is_some() => Some(Value::Number(n)),
                Value::String(s) => s.trim().parse::<i64>().ok().map(|n| json!(n)),
                Value::Array(arr) => arr.first().and_then(Value::as_i64).map(|n| json!(n)),
                _ => None,
            },
            FieldKind::Bool => match val {
                Value::Bool(b) => Some(Value::Bool(b)),
                Value::String(s) => {
                    let low = s.trim().to_lowercase();
                    if matches!(low.as_str(), "true" | "1" | "yes") {
                        Some(Value::Bool(true))
                    } else if matches!(low.as_str(), "false" | "0" | "no") {
                        Some(Value::Bool(false))
                    } else {
                        None
                    }
                }
                _ => None,
            },
        };
        if let Some(v) = coerced {
            new_map.insert(spec.name.to_string(), v);
        }
    }

    new_item
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    String,
    Int,
    Bool,
    StringList,
    IntList,
    RefWord,
    RefExpression,
    RefGrammar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSpec {
    pub name: &'static str,
    pub required: bool,
    pub kind: FieldKind,
}

impl FieldSpec {
    pub const fn req(name: &'static str, kind: FieldKind) -> Self {
        Self {
            name,
            required: true,
            kind,
        }
    }

    pub const fn opt(name: &'static str, kind: FieldKind) -> Self {
        Self {
            name,
            required: false,
            kind,
        }
    }
}
