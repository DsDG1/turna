//! Lesson presets for functional and regular templates.
//!
//! Mirrors `tool/gui/src/backend/lesson_presets.py`.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::model::{CourseBundle, Lesson};
use crate::schema::TemplateType;

#[derive(Debug, Clone, Copy)]
pub struct LessonPresetInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub template: TemplateType,
    pub description: &'static str,
}

pub const LESSON_PRESETS: &[LessonPresetInfo] = &[
    LessonPresetInfo {
        id: "listening-3phase",
        label: "听力三阶段",
        template: TemplateType::Listening,
        description: "听音选词、对话理解和摘要回顾",
    },
    LessonPresetInfo {
        id: "reading-3q",
        label: "阅读理解·三类题",
        template: TemplateType::Reading,
        description: "阅读篇章 + 选择、判断和简答",
    },
    LessonPresetInfo {
        id: "mastery-mix",
        label: "综合测验·混合",
        template: TemplateType::Mastery,
        description: "选择、填空和翻译的综合测验",
    },
    LessonPresetInfo {
        id: "intro-3step",
        label: "认识新词·混合",
        template: TemplateType::Intro,
        description: "展示、识别与产出交错的新词骨架",
    },
    LessonPresetInfo {
        id: "practice-mix",
        label: "巩固练习·混合",
        template: TemplateType::Practice,
        description: "选择、填空、翻译和拼句的混合练习",
    },
    LessonPresetInfo {
        id: "dialogue-scene",
        label: "情景对话·回应",
        template: TemplateType::Dialogue,
        description: "角色轮次与互动回应",
    },
    LessonPresetInfo {
        id: "guide-pages",
        label: "分页导览·双页",
        template: TemplateType::Guide,
        description: "文化与语法导览分页骨架",
    },
];

fn json_map(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn with_type(t: &str) -> BTreeMap<String, Value> {
    let mut m = BTreeMap::new();
    m.insert("type".to_string(), Value::String(t.to_string()));
    m
}

/// Build a brand-new `Lesson` from a preset id.
pub fn build_preset_lesson(preset_id: &str, name: Option<&str>) -> Option<Lesson> {
    let custom_name = name.map(str::trim).filter(|s| !s.is_empty());
    let lid = CourseBundle::next_short_id("l");
    let lesson = match preset_id {
        "listening-3phase" => Lesson {
            id: lid,
            name: custom_name.unwrap_or("听力训练").to_string(),
            description: "三阶段听力课：听音选词 -> 对话理解 -> 摘要回顾。".to_string(),
            template: Some("listening".to_string()),
            prerequisite_lesson_ids: Vec::new(),
            content: json_map(json!({
                "listeningPhases": [
                    {
                        "id": CourseBundle::next_short_id("lp"),
                        "name": "听音选词",
                        "type": "wordPairing",
                        "items": [
                            {
                                "id": CourseBundle::next_short_id("li"),
                                "runtimeType": "listenAndPick",
                                "prompt": "你听到的是哪个词？",
                                "options": ["Merhaba", "Teşekkürler", "Çay"],
                                "correctIndex": 0,
                                "audioAsset": "media/listening-greetings-word.mp3"
                            }
                        ]
                    },
                    {
                        "id": CourseBundle::next_short_id("lp"),
                        "name": "对话理解",
                        "type": "dialogue",
                        "audioAsset": "media/listening-greetings-dialogue.mp3",
                        "transcript": "Ayşe: Merhaba! Müşteri: Merhaba!",
                        "items": [
                            {
                                "id": CourseBundle::next_short_id("mc"),
                                "runtimeType": "multipleChoice",
                                "prompt": "这段对话在讲什么？",
                                "options": ["点单", "问候", "告别"],
                                "correctIndex": 1
                            }
                        ]
                    },
                    {
                        "id": CourseBundle::next_short_id("lp"),
                        "name": "摘要回顾",
                        "type": "summary",
                        "audioAsset": "media/listening-greetings-summary.mp3",
                        "transcript": "我们用 Merhaba 互相问候。"
                    }
                ]
            })),
            extra: with_type("listening"),
        },
        "reading-3q" => Lesson {
            id: lid,
            name: custom_name.unwrap_or("阅读理解").to_string(),
            description: "阅读篇章 + 选择/判断/简答三类理解题。".to_string(),
            template: Some("reading".to_string()),
            prerequisite_lesson_ids: Vec::new(),
            content: json_map(json!({
                "readingPassage": {
                    "title": "咖啡馆",
                    "paragraphs": [
                        "Ayşe: Merhaba!",
                        "Müşteri: Merhaba! Teşekkürler."
                    ],
                    "difficulty": 1,
                    "linkedWordIds": [],
                    "linkedExpressionIds": []
                },
                "stages": [
                    {
                        "id": CourseBundle::next_short_id("st"),
                        "name": "理解",
                        "items": [
                            {
                                "id": CourseBundle::next_short_id("rm"),
                                "runtimeType": "readingMcq",
                                "prompt": "这段对话发生在哪里？",
                                "options": ["家里", "咖啡馆", "学校"],
                                "correctIndex": 1
                            },
                            {
                                "id": CourseBundle::next_short_id("rt"),
                                "runtimeType": "readingTrueFalse",
                                "statement": "两个人互相问候。",
                                "answer": true
                            },
                            {
                                "id": CourseBundle::next_short_id("rs"),
                                "runtimeType": "readingShortAnswer",
                                "prompt": "顾客怎样道谢？",
                                "expectedAnswer": "Teşekkürler"
                            }
                        ]
                    }
                ]
            })),
            extra: with_type("reading"),
        },
        "mastery-mix" => Lesson {
            id: lid,
            name: custom_name.unwrap_or("综合测验").to_string(),
            description: "选择 + 填空 + 翻译的综合测验。".to_string(),
            template: Some("mastery".to_string()),
            prerequisite_lesson_ids: Vec::new(),
            content: json_map(json!({
                "stages": [
                    {
                        "id": CourseBundle::next_short_id("st"),
                        "name": "真实任务",
                        "items": [
                            {
                                "id": CourseBundle::next_short_id("mc"),
                                "runtimeType": "multipleChoice",
                                "prompt": "进店时说什么？",
                                "options": ["Teşekkürler", "Çay", "Merhaba"],
                                "correctIndex": 2
                            },
                            {
                                "id": CourseBundle::next_short_id("fb"),
                                "runtimeType": "fillBlank",
                                "sentence": "接过饮品时说：_____",
                                "answer": "Teşekkürler",
                                "hint": "表示感谢"
                            },
                            {
                                "id": CourseBundle::next_short_id("ts"),
                                "runtimeType": "translateSentence",
                                "source": "你好",
                                "expected": "Merhaba",
                                "hints": []
                            }
                        ]
                    }
                ]
            })),
            extra: with_type("challenge"),
        },
        "intro-3step" => Lesson {
            id: lid,
            name: custom_name.unwrap_or("认识新词").to_string(),
            description: "展示、识别和产出交错的新词课。".to_string(),
            template: Some("intro".to_string()),
            prerequisite_lesson_ids: Vec::new(),
            content: json_map(json!({
                "subLessons": [
                    {
                        "id": CourseBundle::next_short_id("sl"),
                        "name": "新词展示与识别",
                        "stages": [
                            {
                                "id": CourseBundle::next_short_id("st"),
                                "name": "核心练习",
                                "items": [
                                    {
                                        "id": CourseBundle::next_short_id("sw"),
                                        "runtimeType": "showWord",
                                        "wordId": "w-merhaba",
                                        "term": "Merhaba",
                                        "translation": "你好"
                                    },
                                    {
                                        "id": CourseBundle::next_short_id("mc"),
                                        "runtimeType": "multipleChoice",
                                        "prompt": "“你好”怎么说？",
                                        "options": ["Merhaba", "Teşekkürler"],
                                        "correctIndex": 0
                                    },
                                    {
                                        "id": CourseBundle::next_short_id("tw"),
                                        "runtimeType": "typeTheWord",
                                        "audioAsset": "media/merhaba.mp3",
                                        "prompt": "输入“你好”的土耳其语",
                                        "expected": "Merhaba"
                                    }
                                ]
                            }
                        ]
                    }
                ],
                "linkedGrammarPointIds": []
            })),
            extra: with_type("normal"),
        },
        "practice-mix" => Lesson {
            id: lid,
            name: custom_name.unwrap_or("巩固练习").to_string(),
            description: "选择、填空、翻译和拼句的混合练习。".to_string(),
            template: Some("practice".to_string()),
            prerequisite_lesson_ids: Vec::new(),
            content: json_map(json!({
                "subLessons": [
                    {
                        "id": CourseBundle::next_short_id("sl"),
                        "name": "混合产出",
                        "stages": [
                            {
                                "id": CourseBundle::next_short_id("st"),
                                "name": "综合练习",
                                "items": [
                                    {
                                        "id": CourseBundle::next_short_id("mc"),
                                        "runtimeType": "multipleChoice",
                                        "prompt": "“谢谢”怎么说？",
                                        "options": ["Merhaba", "Teşekkürler"],
                                        "correctIndex": 1
                                    },
                                    {
                                        "id": CourseBundle::next_short_id("fb"),
                                        "runtimeType": "fillBlank",
                                        "sentence": "_____! Nasılsınız?",
                                        "answer": "Merhaba"
                                    },
                                    {
                                        "id": CourseBundle::next_short_id("rs"),
                                        "runtimeType": "reorderSentence",
                                        "prompt": "排列句子：你好，谢谢",
                                        "scrambled": ["teşekkürler", "Merhaba"],
                                        "correct": ["Merhaba", "teşekkürler"]
                                    }
                                ]
                            }
                        ]
                    }
                ],
                "linkedGrammarPointIds": []
            })),
            extra: with_type("normal"),
        },
        "dialogue-scene" => {
            let i0 = CourseBundle::next_short_id("fb");
            let i1 = CourseBundle::next_short_id("ts");
            let i2 = CourseBundle::next_short_id("ra");
            Lesson {
                id: lid,
                name: custom_name.unwrap_or("情景对话").to_string(),
                description: "问候、回应并道谢。".to_string(),
                template: Some("dialogue".to_string()),
                prerequisite_lesson_ids: Vec::new(),
                content: json_map(json!({
                    "dialogueScene": {
                        "id": CourseBundle::next_short_id("scene"),
                        "title": custom_name.unwrap_or("情景对话"),
                        "characters": [
                            {"id": "ayse", "name": "Ayşe"},
                            {"id": "learner", "name": "你"}
                        ],
                        "turns": [
                            {"id": CourseBundle::next_short_id("turn"), "speakerId": "ayse", "text": "Merhaba!"},
                            {"id": CourseBundle::next_short_id("turn"), "speakerId": "learner", "interactionId": i0},
                            {"id": CourseBundle::next_short_id("turn"), "speakerId": "ayse", "text": "Buyurun!"},
                            {"id": CourseBundle::next_short_id("turn"), "speakerId": "learner", "interactionId": i1},
                            {"id": CourseBundle::next_short_id("turn"), "speakerId": "learner", "interactionId": i2}
                        ]
                    },
                    "stages": [
                        {
                            "id": CourseBundle::next_short_id("st"),
                            "name": "回应",
                            "items": [
                                {
                                    "id": i0,
                                    "runtimeType": "fillBlank",
                                    "sentence": "— Merhaba!\n— _____",
                                    "answer": "Merhaba",
                                    "choices": ["Merhaba", "Teşekkürler"]
                                },
                                {
                                    "id": i1,
                                    "runtimeType": "translateSentence",
                                    "source": "谢谢",
                                    "expected": "Teşekkürler",
                                    "hints": []
                                },
                                {
                                    "id": i2,
                                    "runtimeType": "readAloud",
                                    "targetText": "Teşekkürler!",
                                    "prompt": "读出这句道谢"
                                }
                            ]
                        }
                    ]
                })),
                extra: with_type("dialogue"),
            }
        }
        "guide-pages" => Lesson {
            id: lid,
            name: custom_name.unwrap_or("文化与语法导览").to_string(),
            description: "双页导览骨架。".to_string(),
            template: Some("guide".to_string()),
            prerequisite_lesson_ids: Vec::new(),
            content: json_map(json!({
                "pages": [
                    {
                        "id": CourseBundle::next_short_id("pg"),
                        "title": "概览",
                        "body": "本课将介绍常见日常问候语及其使用场合。"
                    },
                    {
                        "id": CourseBundle::next_short_id("pg"),
                        "title": "要点提示",
                        "body": "Merhaba 适用于大多数正式与非正式场合。"
                    }
                ]
            })),
            extra: with_type("guide"),
        },
        _ => return None,
    };
    Some(lesson)
}

/// Apply a preset's template & content onto an existing lesson while preserving its immutable ID.
pub fn apply_preset_to_lesson(lesson: &mut Lesson, preset_id: &str) -> bool {
    let Some(sample) = build_preset_lesson(preset_id, Some(&lesson.name)) else {
        return false;
    };
    lesson.template = sample.template;
    if let Some(t) = sample.extra.get("type") {
        lesson.extra.insert("type".to_string(), t.clone());
    }
    if lesson.description.trim().is_empty() {
        lesson.description = sample.description;
    }
    lesson.content = sample.content;
    true
}

/// Return a shallow copy of the lesson content's default skeleton when switching templates.
pub fn default_content_for_template(template: TemplateType) -> Map<String, Value> {
    let v = match template {
        TemplateType::Listening => json!({ "listeningPhases": [] }),
        TemplateType::Reading => json!({
            "readingPassage": { "title": "", "paragraphs": [] },
            "stages": []
        }),
        TemplateType::Dialogue => json!({
            "dialogueScene": { "id": CourseBundle::next_short_id("scene"), "title": "", "characters": [], "turns": [] },
            "stages": []
        }),
        TemplateType::Guide => json!({ "pages": [] }),
        TemplateType::Mastery => json!({ "stages": [] }),
        TemplateType::Intro | TemplateType::Practice | TemplateType::Review | TemplateType::Legacy => {
            json!({ "subLessons": [], "linkedGrammarPointIds": [] })
        }
    };
    json_map(v)
}
