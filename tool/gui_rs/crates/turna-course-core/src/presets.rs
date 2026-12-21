//! Lesson presets for functional and regular templates.
//!
//! Mirrors `retired-python-gui/src/backend/lesson_presets.py`.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::model::{CourseBundle, Lesson};
use crate::schema::{default_guide_block, TemplateType};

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
        description: "文化与语法导览分页骨架（规范 GuideBlock）",
    },
];

fn json_map(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Build a brand-new `Lesson` from a preset id (without course vocab context).
pub fn build_preset_lesson(preset_id: &str, name: Option<&str>) -> Option<Lesson> {
    build_preset_lesson_with_vocab(preset_id, name, None)
}

/// Build a brand-new `Lesson` from a preset id, optionally grounding `showWord` against an
/// existing `(word_id, term, translation)` from the current course so validation never fails
/// with dangling `w-merhaba` references.
pub fn build_preset_lesson_with_vocab(
    preset_id: &str,
    name: Option<&str>,
    first_word: Option<(&str, &str, &str)>,
) -> Option<Lesson> {
    let custom_name = name.map(str::trim).filter(|s| !s.is_empty());
    let lid = CourseBundle::next_short_id("l");
    let lesson = match preset_id {
        "listening-3phase" => Lesson {
            id: lid,
            name: custom_name.unwrap_or("听力训练").to_string(),
            description: "三阶段听力课：听音选词 -> 对话理解 -> 摘要回顾。".to_string(),
            lesson_type: Some("listening".to_string()),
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
            extra: BTreeMap::new(),
        },
        "reading-3q" => Lesson {
            id: lid,
            name: custom_name.unwrap_or("阅读理解").to_string(),
            description: "阅读篇章 + 选择/判断/简答三类理解题。".to_string(),
            lesson_type: Some("reading".to_string()),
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
                    "linkedExpressionIds": [],
                    "wordFormMap": {}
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
            extra: BTreeMap::new(),
        },
        "mastery-mix" => Lesson {
            id: lid,
            name: custom_name.unwrap_or("综合测验").to_string(),
            description: "选择 + 填空 + 翻译的综合测验。".to_string(),
            lesson_type: Some("challenge".to_string()),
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
                                "sentence": "接过饮品时说：___!",
                                "answer": "Teşekkürler",
                                "hint": "表示感谢",
                                "choices": ["Teşekkürler", "Merhaba", "Su"]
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
            extra: BTreeMap::new(),
        },
        "intro-3step" => {
            let (wid, term, translation) = first_word.unwrap_or(("", "Merhaba", "你好"));
            let mut intro_items = Vec::new();
            if !wid.is_empty() {
                intro_items.push(json!({
                    "id": CourseBundle::next_short_id("sw"),
                    "runtimeType": "showWord",
                    "wordId": wid,
                    "term": term,
                    "translation": translation
                }));
            }
            let raw_opts1 = vec![
                term.to_string(),
                "Teşekkürler".to_string(),
                "Hoşça kal".to_string(),
                "Evet".to_string(),
            ];
            let (opts1, cidx1) =
                crate::pedagogy::arrange_choice(&raw_opts1, 0, &format!("{lid}-mc1"), 1)
                    .unwrap_or((raw_opts1, 0));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("mc"),
                "runtimeType": "multipleChoice",
                "prompt": format!("在对话中表示“{translation}”应该说？"),
                "options": opts1,
                "correctIndex": cidx1
            }));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("fb"),
                "runtimeType": "fillBlank",
                "sentence": format!("___! Nasılsınız?（{translation}，您好吗？）"),
                "answer": term,
                "choices": [term, "Teşekkürler", "Hayır"]
            }));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("ts"),
                "runtimeType": "translateSentence",
                "source": format!("{translation}！"),
                "expected": term,
                "hints": []
            }));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("rs"),
                "runtimeType": "reorderSentence",
                "prompt": format!("排列句子：{translation}，谢谢"),
                "scrambled": ["teşekkürler", term],
                "correct": [term, "teşekkürler"]
            }));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("ra"),
                "runtimeType": "readAloud",
                "targetText": format!("{term}, nasılsınız?"),
                "prompt": "大声朗读这句问候"
            }));
            let raw_opts2 = vec![
                "İyiyim, teşekkürler.".to_string(),
                "Hoşça kal.".to_string(),
                "Bir kahve lütfen.".to_string(),
                "Adım Ali.".to_string(),
            ];
            let (opts2, cidx2) =
                crate::pedagogy::arrange_choice(&raw_opts2, 0, &format!("{lid}-mc2"), 2)
                    .unwrap_or((raw_opts2, 0));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("mc"),
                "runtimeType": "multipleChoice",
                "prompt": "对方问「Nasılsınız?」时，最自然的礼貌回答是哪句？",
                "options": opts2,
                "correctIndex": cidx2
            }));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("fb"),
                "runtimeType": "fillBlank",
                "sentence": "— Nasılsın?\n— İyiyim, ___!（谢谢）",
                "answer": "teşekkürler",
                "choices": ["teşekkürler", "merhaba", "evet"]
            }));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("ts"),
                "runtimeType": "translateSentence",
                "source": "我很好，谢谢。",
                "expected": "İyiyim, teşekkürler.",
                "hints": ["İyiyim", "teşekkürler"]
            }));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("rs"),
                "runtimeType": "reorderSentence",
                "prompt": "排列句子：我很好，谢谢你",
                "scrambled": ["teşekkürler", "İyiyim"],
                "correct": ["İyiyim", "teşekkürler"]
            }));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("fb"),
                "runtimeType": "fillBlank",
                "sentence": "离开咖啡馆时对店员说：___!（再见）",
                "answer": "Hoşça kal",
                "choices": ["Hoşça kal", "Merhaba", "Evet"]
            }));
            intro_items.push(json!({
                "id": CourseBundle::next_short_id("ra"),
                "runtimeType": "readAloud",
                "targetText": "İyiyim, teşekkürler!",
                "prompt": "大声朗读这句回应"
            }));
            if intro_items.len() < 12 {
                intro_items.push(json!({
                    "id": CourseBundle::next_short_id("ts"),
                    "runtimeType": "translateSentence",
                    "source": "再见！",
                    "expected": "Hoşça kal!",
                    "hints": ["Hoşça kal"]
                }));
            }

            Lesson {
                id: lid,
                name: custom_name.unwrap_or("认识新词").to_string(),
                description: "展示、识别和产出交错的 12 题 Phase Two 新词课。".to_string(),
                lesson_type: Some("normal".to_string()),
                template: Some("intro".to_string()),
                prerequisite_lesson_ids: Vec::new(),
                content: json_map(json!({
                    "subLessons": [
                        {
                            "id": CourseBundle::next_short_id("sl"),
                            "name": "新词展示与句中运用",
                            "stages": [
                                {
                                    "id": CourseBundle::next_short_id("st"),
                                    "name": "核心练习",
                                    "items": intro_items
                                }
                            ]
                        }
                    ],
                    "linkedGrammarPointIds": []
                })),
                extra: BTreeMap::new(),
            }
        }
        "practice-mix" => {
            let p_opts1 = vec![
                "İyiyim, teşekkürler.".to_string(),
                "Merhaba, hoş geldiniz.".to_string(),
                "Hoşça kal, görüşürüz.".to_string(),
                "Bir çay lütfen.".to_string(),
            ];
            let (po1, pi1) =
                crate::pedagogy::arrange_choice(&p_opts1, 0, &format!("{lid}-pm1"), 1)
                    .unwrap_or((p_opts1, 0));
            let p_opts2 = vec![
                "Bir kahve lütfen.".to_string(),
                "Hoşça kal.".to_string(),
                "İyiyim, sen nasılsın?".to_string(),
                "Günaydın.".to_string(),
            ];
            let (po2, pi2) =
                crate::pedagogy::arrange_choice(&p_opts2, 0, &format!("{lid}-pm2"), 2)
                    .unwrap_or((p_opts2, 0));
            let practice_items = vec![
                json!({
                    "id": CourseBundle::next_short_id("mc"),
                    "runtimeType": "multipleChoice",
                    "prompt": "朋友问「Nasılsın?」，哪一句回应最得体？",
                    "options": po1,
                    "correctIndex": pi1
                }),
                json!({
                    "id": CourseBundle::next_short_id("fb"),
                    "runtimeType": "fillBlank",
                    "sentence": "— ___! Nasılsınız?\n— İyiyim, teşekkürler.",
                    "answer": "Merhaba",
                    "choices": ["Merhaba", "Teşekkürler", "Hayır"]
                }),
                json!({
                    "id": CourseBundle::next_short_id("ts"),
                    "runtimeType": "translateSentence",
                    "source": "您好，您最近怎么样？",
                    "expected": "Merhaba, nasılsınız?",
                    "hints": ["Merhaba", "nasılsınız"]
                }),
                json!({
                    "id": CourseBundle::next_short_id("rs"),
                    "runtimeType": "reorderSentence",
                    "prompt": "排列句子：你好，谢谢",
                    "scrambled": ["teşekkürler", "Merhaba"],
                    "correct": ["Merhaba", "teşekkürler"]
                }),
                json!({
                    "id": CourseBundle::next_short_id("mc"),
                    "runtimeType": "multipleChoice",
                    "prompt": "在咖啡馆礼貌点一杯咖啡时应说哪一句？",
                    "options": po2,
                    "correctIndex": pi2
                }),
                json!({
                    "id": CourseBundle::next_short_id("fb"),
                    "runtimeType": "fillBlank",
                    "sentence": "接过服务员递来的咖啡时说：___!",
                    "answer": "Teşekkürler",
                    "choices": ["Teşekkürler", "Günaydın", "Hayır"]
                }),
                json!({
                    "id": CourseBundle::next_short_id("ts"),
                    "runtimeType": "translateSentence",
                    "source": "请给我一杯茶。",
                    "expected": "Bir çay lütfen.",
                    "hints": ["Bir", "çay", "lütfen"]
                }),
                json!({
                    "id": CourseBundle::next_short_id("rs"),
                    "runtimeType": "reorderSentence",
                    "prompt": "排列句子：请给我一杯水",
                    "scrambled": ["lütfen", "su", "Bir"],
                    "correct": ["Bir", "su", "lütfen"]
                }),
                json!({
                    "id": CourseBundle::next_short_id("fb"),
                    "runtimeType": "fillBlank",
                    "sentence": "早上见到邻居时礼貌问好：___!",
                    "answer": "Günaydın",
                    "choices": ["Günaydın", "Hoşça kal", "Teşekkürler"]
                }),
                json!({
                    "id": CourseBundle::next_short_id("ra"),
                    "runtimeType": "readAloud",
                    "targetText": "Bir kahve lütfen, teşekkürler.",
                    "prompt": "大声朗读点单与道谢句"
                }),
                json!({
                    "id": CourseBundle::next_short_id("ts"),
                    "runtimeType": "translateSentence",
                    "source": "早上好，我很好。",
                    "expected": "Günaydın, iyiyim.",
                    "hints": ["Günaydın", "iyiyim"]
                }),
                json!({
                    "id": CourseBundle::next_short_id("rs"),
                    "runtimeType": "reorderSentence",
                    "prompt": "排列句子：再见，谢谢",
                    "scrambled": ["teşekkürler", "kal", "Hoşça"],
                    "correct": ["Hoşça", "kal", "teşekkürler"]
                }),
            ];
            Lesson {
                id: lid,
                name: custom_name.unwrap_or("巩固练习").to_string(),
                description: "12 题 Phase Two 完整短句混合产出练习。".to_string(),
                lesson_type: Some("normal".to_string()),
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
                                    "items": practice_items
                                }
                            ]
                        }
                    ],
                    "linkedGrammarPointIds": []
                })),
                extra: BTreeMap::new(),
            }
        }
        "dialogue-scene" => {
            let i0 = CourseBundle::next_short_id("fb");
            let i1 = CourseBundle::next_short_id("ts");
            let i2 = CourseBundle::next_short_id("ra");
            Lesson {
                id: lid,
                name: custom_name.unwrap_or("情景对话").to_string(),
                description: "问候、回应并道谢。".to_string(),
                lesson_type: Some("dialogue".to_string()),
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
                                    "sentence": "— Merhaba!\n— ___",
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
                extra: BTreeMap::new(),
            }
        }
        "guide-pages" => {
            let mut b1 = default_guide_block("text");
            if let Some(o) = b1.as_object_mut() {
                o.insert("title".to_string(), json!("日常问候概览"));
                o.insert(
                    "body".to_string(),
                    json!("本课将介绍常见日常问候语及其使用场合。"),
                );
            }
            let b2 = default_guide_block("terms");
            Lesson {
                id: lid,
                name: custom_name.unwrap_or("文化与语法导览").to_string(),
                description: "双页导览骨架（符合 GuidePage / GuideBlock 规范）。".to_string(),
                // Canonical LessonType for guide lessons is `normal` (lib/domain/course/lesson.dart).
                lesson_type: Some("normal".to_string()),
                template: Some("guide".to_string()),
                prerequisite_lesson_ids: Vec::new(),
                content: json_map(json!({
                    "pages": [
                        {
                            "id": CourseBundle::next_short_id("gp"),
                            "title": "概览",
                            "kicker": "导览 1",
                            "intro": "先浏览本单元的核心背景知识。",
                            "blocks": [b1]
                        },
                        {
                            "id": CourseBundle::next_short_id("gp"),
                            "title": "要点术语",
                            "kicker": "导览 2",
                            "intro": "熟悉以下高频词句，随后进入正式练习。",
                            "blocks": [b2]
                        }
                    ]
                })),
                extra: BTreeMap::new(),
            }
        }
        _ => return None,
    };
    Some(lesson)
}

/// Apply a preset's template & content onto an existing lesson while preserving its immutable ID.
pub fn apply_preset_to_lesson(lesson: &mut Lesson, preset_id: &str) -> bool {
    apply_preset_to_lesson_with_vocab(lesson, preset_id, None)
}

pub fn apply_preset_to_lesson_with_vocab(
    lesson: &mut Lesson,
    preset_id: &str,
    first_word: Option<(&str, &str, &str)>,
) -> bool {
    let Some(sample) = build_preset_lesson_with_vocab(preset_id, Some(&lesson.name), first_word) else {
        return false;
    };
    lesson.template = sample.template;
    lesson.lesson_type = sample.lesson_type;
    if lesson.description.trim().is_empty() {
        lesson.description = sample.description;
    }
    lesson.content = sample.content;
    true
}

/// Return the canonical default content skeleton for a template.
pub fn default_content_for_template(template: TemplateType) -> Map<String, Value> {
    template.default_content()
}

/// Dynamically construct an `intro` lesson introducing up to `word_ids` across sub-lessons.
pub fn build_intro_lesson(word_ids: &[&str], custom_name: Option<&str>) -> Lesson {
    let lid = CourseBundle::next_short_id("l");
    let mut sub_lessons = Vec::new();
    let fallbacks = ["Merhaba", "Teşekkürler", "Kahve"];
    if word_ids.is_empty() {
        sub_lessons.push(json!({
            "id": CourseBundle::next_short_id("sl"),
            "name": "新词引入",
            "stages": [{
                "id": CourseBundle::next_short_id("st"),
                "name": "词义识别",
                "items": [{
                    "id": CourseBundle::next_short_id("mc"),
                    "runtimeType": "multipleChoice",
                    "prompt": "“Merhaba”的意思是？",
                    "options": ["你好", "谢谢", "再见"],
                    "correctIndex": 0
                }]
            }]
        }));
    } else {
        for (i, wid) in word_ids.iter().enumerate() {
            let term = fallbacks[i % fallbacks.len()];
            sub_lessons.push(json!({
                "id": CourseBundle::next_short_id("sl"),
                "name": format!("词汇引入 {}", i + 1),
                "stages": [{
                    "id": CourseBundle::next_short_id("st"),
                    "name": "词义展示与巩固",
                    "items": [
                        {
                            "id": CourseBundle::next_short_id("sw"),
                            "runtimeType": "showWord",
                            "wordId": *wid,
                            "term": term,
                            "translation": "词汇释义"
                        },
                        {
                            "id": CourseBundle::next_short_id("mc"),
                            "runtimeType": "multipleChoice",
                            "wordId": *wid,
                            "prompt": format!("选择 `{term}` 的正确含义："),
                            "options": ["正确释义", "干扰项 A", "干扰项 B"],
                            "correctIndex": (i % 3)
                        }
                    ]
                }]
            }));
        }
    }
    Lesson {
        id: lid,
        name: custom_name.unwrap_or("动态导入新词课").to_string(),
        description: "基于目标词表动态生成的新词引入课时。".to_string(),
        lesson_type: Some("normal".to_string()),
        template: Some("intro".to_string()),
        prerequisite_lesson_ids: Vec::new(),
        content: json_map(json!({
            "subLessons": sub_lessons,
            "linkedGrammarPointIds": []
        })),
        extra: BTreeMap::new(),
    }
}

/// Dynamically construct a `practice` lesson reinforcing `word_ids`.
pub fn build_practice_lesson(word_ids: &[&str], custom_name: Option<&str>) -> Lesson {
    let lid = CourseBundle::next_short_id("l");
    let first_wid = word_ids.first().copied();
    let mut mcq = json!({
        "id": CourseBundle::next_short_id("mc"),
        "runtimeType": "multipleChoice",
        "prompt": "进店打招呼应说哪句？",
        "options": ["Merhaba", "Teşekkürler", "Hoşça kal"],
        "correctIndex": 0
    });
    let mut fb = json!({
        "id": CourseBundle::next_short_id("fb"),
        "runtimeType": "fillBlank",
        "sentence": "Merhaba, bir kahve ___.",
        "answer": "lütfen",
        "hint": "请",
        "choices": ["lütfen", "hayır", "evet"]
    });
    if let Some(wid) = first_wid {
        mcq.as_object_mut()
            .unwrap()
            .insert("wordId".to_string(), json!(wid));
        fb.as_object_mut()
            .unwrap()
            .insert("wordId".to_string(), json!(wid));
    }
    Lesson {
        id: lid,
        name: custom_name.unwrap_or("动态综合练习").to_string(),
        description: "基于目标词表动态生成的混合练习课时。".to_string(),
        lesson_type: Some("normal".to_string()),
        template: Some("practice".to_string()),
        prerequisite_lesson_ids: Vec::new(),
        content: json_map(json!({
            "subLessons": [{
                "id": CourseBundle::next_short_id("sl"),
                "name": "综合练习",
                "stages": [{
                    "id": CourseBundle::next_short_id("st"),
                    "name": "选择与填空",
                    "items": [
                        mcq,
                        fb,
                        {
                            "id": CourseBundle::next_short_id("ts"),
                            "runtimeType": "translateSentence",
                            "source": "谢谢",
                            "expected": "Teşekkürler",
                            "hints": []
                        }
                    ]
                }]
            }],
            "linkedGrammarPointIds": []
        })),
        extra: BTreeMap::new(),
    }
}

/// Dynamically construct a `review` lesson with `reviewPolicy` and flat `stages`.
pub fn build_review_lesson(
    word_ids: &[&str],
    min_items: usize,
    max_items: usize,
    custom_name: Option<&str>,
) -> Lesson {
    let lid = CourseBundle::next_short_id("l");
    let mut items = vec![
        json!({
            "id": CourseBundle::next_short_id("mc"),
            "runtimeType": "multipleChoice",
            "prompt": "向对方道谢时常用哪句表达？",
            "options": ["Merhaba", "Teşekkürler", "Lütfen"],
            "correctIndex": 1
        }),
        json!({
            "id": CourseBundle::next_short_id("ts"),
            "runtimeType": "translateSentence",
            "source": "你好",
            "expected": "Merhaba",
            "hints": []
        }),
    ];
    if let Some(&wid) = word_ids.first() {
        items[0]
            .as_object_mut()
            .unwrap()
            .insert("wordId".to_string(), json!(wid));
    }
    let max_v = max_items.min(items.len()).max(1);
    let min_v = min_items.clamp(1, max_v);
    Lesson {
        id: lid,
        name: custom_name.unwrap_or("动态单元复习").to_string(),
        description: "包含 reviewPolicy 的动态复习课时。".to_string(),
        lesson_type: Some("review".to_string()),
        template: Some("review".to_string()),
        prerequisite_lesson_ids: Vec::new(),
        content: json_map(json!({
            "stages": [{
                "id": CourseBundle::next_short_id("st"),
                "name": "回忆抽测",
                "items": items
            }],
            "reviewPolicy": {
                "minItems": min_v,
                "maxItems": max_v
            },
            "linkedGrammarPointIds": []
        })),
        extra: BTreeMap::new(),
    }
}
