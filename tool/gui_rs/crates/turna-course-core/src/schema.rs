//! Domain schema constants, templates, and interaction field specs.
//!
//! Mirrors `tool/gui/src/backend/schema_constants.py` and `lesson_content.py`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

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

    /// RGB color matching `TEMPLATE_COLORS` in `lesson_content.py` / `theme_tokens.py`.
    pub fn badge_rgb(self) -> [u8; 3] {
        match self {
            TemplateType::Guide => [0x4A, 0x95, 0xA8],     // #4A95A8 brandSky
            TemplateType::Listening => [0x1F, 0x72, 0x7E], // #1F727E BRAND_TEAL
            TemplateType::Dialogue => [0xB8, 0x5C, 0x3F],  // #B85C3F anatolianClay
            TemplateType::Reading => [0x10, 0xB9, 0x81],   // #10B981 emerald
            TemplateType::Mastery => [0xF5, 0x9E, 0x0B],   // #F59E0B amber
            TemplateType::Intro => [0x63, 0x66, 0xF1],     // #6366F1 indigo
            TemplateType::Practice => [0x8B, 0x5C, 0xF6],  // #8B5CF6 violet
            TemplateType::Review => [0xEC, 0x48, 0x99],    // #EC4899 rose
            TemplateType::Legacy => [0x6B, 0x72, 0x80],    // #6B7280 slate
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

    pub fn default_content(self) -> Map<String, Value> {
        let mut map = Map::new();
        match self {
            TemplateType::Guide => {
                map.insert("pages".to_string(), json!([]));
            }
            TemplateType::Intro | TemplateType::Practice | TemplateType::Review => {
                map.insert("subLessons".to_string(), json!([]));
            }
            TemplateType::Listening => {
                map.insert("listeningPhases".to_string(), json!([]));
            }
            TemplateType::Dialogue => {
                map.insert("stages".to_string(), json!([]));
            }
            TemplateType::Reading => {
                map.insert("stages".to_string(), json!([]));
            }
            TemplateType::Mastery | TemplateType::Legacy => {
                map.insert("stages".to_string(), json!([]));
            }
        }
        map
    }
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
        Self::ALL.iter().copied().find(|t| t.as_str() == s)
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
            InteractionType::ShowWord => const {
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
            },
            InteractionType::MultipleChoice => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("prompt", FieldKind::String),
                    FieldSpec::req("options", FieldKind::StringList),
                    FieldSpec::req("correctIndex", FieldKind::Int),
                    FieldSpec::opt("imageAsset", FieldKind::String),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                    FieldSpec::opt("audioAssets", FieldKind::StringList),
                ]
            },
            InteractionType::MultiSelect => const {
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
            },
            InteractionType::FillBlank => const {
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
            },
            InteractionType::TranslateSentence => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("source", FieldKind::String),
                    FieldSpec::req("expected", FieldKind::String),
                    FieldSpec::opt("acceptedAnswers", FieldKind::StringList),
                    FieldSpec::opt("hints", FieldKind::StringList),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::ListenAndPick => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("audioAsset", FieldKind::String),
                    FieldSpec::req("prompt", FieldKind::String),
                    FieldSpec::req("options", FieldKind::StringList),
                    FieldSpec::req("correctIndex", FieldKind::Int),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::TypeTheWord => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("audioAsset", FieldKind::String),
                    FieldSpec::req("prompt", FieldKind::String),
                    FieldSpec::req("expected", FieldKind::String),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::ListenOnly => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::opt("audioAsset", FieldKind::String),
                    FieldSpec::opt("transcript", FieldKind::String),
                    FieldSpec::opt("prompt", FieldKind::String),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::ReorderSentence => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("scrambled", FieldKind::StringList),
                    FieldSpec::req("correct", FieldKind::StringList),
                    FieldSpec::opt("acceptedAnswers", FieldKind::StringList),
                    FieldSpec::opt("prompt", FieldKind::String),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::ReadingMcq => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("prompt", FieldKind::String),
                    FieldSpec::req("options", FieldKind::StringList),
                    FieldSpec::req("correctIndex", FieldKind::Int),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::ReadingTrueFalse => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("statement", FieldKind::String),
                    FieldSpec::req("answer", FieldKind::Bool),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::ReadingShortAnswer => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("prompt", FieldKind::String),
                    FieldSpec::req("expectedAnswer", FieldKind::String),
                    FieldSpec::opt("acceptedAnswers", FieldKind::StringList),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::AnkiCard => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("front", FieldKind::String),
                    FieldSpec::req("back", FieldKind::String),
                    FieldSpec::opt("hint", FieldKind::String),
                    FieldSpec::opt("sourceNoteId", FieldKind::String),
                    FieldSpec::opt("audioAssets", FieldKind::StringList),
                    FieldSpec::opt("imageAssets", FieldKind::StringList),
                ]
            },
            InteractionType::AnkiHtmlCard => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("frontHtml", FieldKind::String),
                    FieldSpec::req("backHtml", FieldKind::String),
                    FieldSpec::opt("css", FieldKind::String),
                    FieldSpec::opt("mediaBasePath", FieldKind::String),
                    FieldSpec::opt("allowJs", FieldKind::Bool),
                    FieldSpec::opt("sourceNoteId", FieldKind::String),
                    FieldSpec::opt("sourceCardId", FieldKind::String),
                ]
            },
            InteractionType::ReadAloud => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("targetText", FieldKind::String),
                    FieldSpec::opt("prompt", FieldKind::String),
                    FieldSpec::opt("audioAsset", FieldKind::String),
                    FieldSpec::opt("hint", FieldKind::String),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::ImageRecall => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("imageAsset", FieldKind::String),
                    FieldSpec::req("expected", FieldKind::String),
                    FieldSpec::opt("acceptedAnswers", FieldKind::StringList),
                    FieldSpec::opt("prompt", FieldKind::String),
                    FieldSpec::opt("imageAlt", FieldKind::String),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
            InteractionType::Dictation => const {
                &[
                    FieldSpec::opt("id", FieldKind::String),
                    FieldSpec::req("audioAsset", FieldKind::String),
                    FieldSpec::req("expected", FieldKind::String),
                    FieldSpec::opt("acceptedAnswers", FieldKind::StringList),
                    FieldSpec::opt("prompt", FieldKind::String),
                    FieldSpec::opt("grammarPointId", FieldKind::RefGrammar),
                ]
            },
        }
    }

    /// Build a valid default JSON object for a newly inserted interaction item.
    pub fn default_item_json(self) -> Value {
        let mut obj = Map::new();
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
        Value::Object(obj)
    }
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
