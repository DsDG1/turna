//! Course scaffolding and sample project generator.
//!
//! Mirrors the retired Python editor.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::io::{write_files_to_dir, CourseError};
use crate::model::{
    CourseBundle, CourseIndex, ExpressionEntry, GrammarPoint, Lesson, Section, SectionShell, Unit,
    VocabEntry,
};

#[derive(Debug, Clone)]
pub struct NewCourseConfig {
    pub display_name: String,
    pub language: String,
    pub source_language: String,
    pub section_count: usize,
    pub lessons_per_unit: usize,
}

impl Default for NewCourseConfig {
    fn default() -> Self {
        Self {
            display_name: "My New Course".to_string(),
            language: "tr".to_string(),
            source_language: "Chinese".to_string(),
            section_count: 2,
            lessons_per_unit: 2,
        }
    }
}

fn json_map(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Create a brand-new sample course directory on disk and return the generated bundle.
pub fn init_new_course(
    course_dir: impl AsRef<Path>,
    cfg: &NewCourseConfig,
) -> Result<CourseBundle, CourseError> {
    let dir = course_dir.as_ref();
    if dir.exists() {
        let mut entries = fs::read_dir(dir).map_err(|e| CourseError::Io {
            path: dir.to_path_buf(),
            source: e,
        })?;
        if entries.next().is_some() {
            return Err(CourseError::InvalidCourseDir(format!(
                "目标目录非空，无法初始化：{}",
                dir.display()
            )));
        }
    }
    fs::create_dir_all(dir.join("sections")).map_err(|e| CourseError::Io {
        path: dir.join("sections"),
        source: e,
    })?;

    let lang = if cfg.language.trim().is_empty() {
        "tr"
    } else {
        cfg.language.trim()
    };
    let display_name = if cfg.display_name.trim().is_empty() {
        format!("Turna Course ({lang})")
    } else {
        cfg.display_name.trim().to_string()
    };
    let section_count = cfg.section_count.clamp(1, 8);
    let lessons_per_unit = cfg.lessons_per_unit.clamp(1, 10);

    let is_zh = matches!(
        cfg.source_language.to_lowercase().as_str(),
        "chinese" | "zh" | "zh-cn" | "中文"
    );
    let sec_desc = if is_zh {
        "示例章节"
    } else {
        "Sample section"
    };

    let vocab = sample_vocab(lang);
    let expressions = sample_expressions(lang);
    let grammar_points = sample_grammar_points(lang, &expressions);

    let mut index_sections = Vec::new();
    let mut sections = Vec::new();

    for i in 1..=section_count {
        let sid = format!("section{i}");
        let level = match i {
            1..=3 => "A1",
            4..=5 => "A2",
            6..=7 => "B1",
            _ => "B2",
        };
        let prereqs = if i > 1 {
            Some(vec![format!("section{}", i - 1)])
        } else {
            Some(Vec::new())
        };

        let mut lessons = Vec::new();
        if i == 1 {
            lessons.push(build_sample_intro_lesson(&vocab));
        } else {
            let first_word = vocab.first();
            for li in 1..=lessons_per_unit {
                let placeholder_item = if let Some(w) = first_word {
                    json!({
                        "id": format!("{sid}-u1-l{li}-i1"),
                        "runtimeType": "showWord",
                        "wordId": w.id,
                        "term": w.term,
                        "translation": w.translation,
                    })
                } else {
                    json!({
                        "id": format!("{sid}-u1-l{li}-i1"),
                        "runtimeType": "showWord",
                        "term": "Merhaba",
                        "translation": "你好",
                    })
                };
                lessons.push(Lesson {
                    id: format!("{sid}-u1-l{li}"),
                    name: format!("Lesson {li}"),
                    description: String::new(),
                    lesson_type: Some("normal".to_string()),
                    template: None,
                    prerequisite_lesson_ids: Vec::new(),
                    content: json_map(json!({
                        "stages": [
                            {
                                "id": format!("{sid}-u1-l{li}-st1"),
                                "name": "练习",
                                "items": [placeholder_item]
                            }
                        ]
                    })),
                    extra: BTreeMap::new(),
                });
            }
        }

        let unit = Unit {
            id: format!("{sid}-u1"),
            name: "Unit 1".to_string(),
            description: String::new(),
            prerequisite_unit_ids: Some(Vec::new()),
            lessons,
            extra: BTreeMap::new(),
        };

        sections.push(Section {
            id: sid.clone(),
            name: format!("Section {i}"),
            description: sec_desc.to_string(),
            level: Some(level.to_string()),
            prerequisite_section_ids: prereqs.clone(),
            units: vec![unit],
            extra: BTreeMap::new(),
        });

        index_sections.push(SectionShell {
            id: sid.clone(),
            name: format!("Section {i}"),
            description: sec_desc.to_string(),
            level: Some(level.to_string()),
            prerequisite_section_ids: prereqs,
            file: format!("sections/{sid}.json"),
            extra: BTreeMap::new(),
        });
    }

    let mut index_extra = BTreeMap::new();
    index_extra.insert("displayName".to_string(), Value::String(display_name));

    let bundle = CourseBundle {
        index: CourseIndex {
            version: 1,
            language: lang.to_string(),
            sections: index_sections,
            extra: index_extra,
        },
        sections,
        vocab,
        expressions,
        grammar_points,
        vocab_version: 1,
        expressions_version: 1,
        grammar_version: Some(1),
        vocab_extra: BTreeMap::new(),
        expressions_extra: BTreeMap::new(),
        grammar_extra: BTreeMap::new(),
    };

    write_files_to_dir(&bundle, dir)?;
    Ok(bundle)
}

fn sample_vocab(lang: &str) -> Vec<VocabEntry> {
    let pairs: &[(&str, &str, &str, &str, &str)] = if lang.eq_ignore_ascii_case("tr") {
        &[
            ("w-merhaba", "Merhaba", "你好", "greeting", "interjection"),
            (
                "w-tesekkurler",
                "Teşekkürler",
                "谢谢",
                "greeting",
                "interjection",
            ),
            (
                "w-gule-gule",
                "Güle güle",
                "再见",
                "greeting",
                "interjection",
            ),
            ("w-su", "su", "水", "food", "noun"),
            ("w-cay", "çay", "茶", "food", "noun"),
        ]
    } else {
        &[
            ("w-hello", "Hello", "你好", "greeting", "interjection"),
            ("w-thanks", "Thank you", "谢谢", "greeting", "interjection"),
            ("w-goodbye", "Goodbye", "再见", "greeting", "interjection"),
            ("w-water", "Water", "水", "food", "noun"),
            ("w-tea", "Tea", "茶", "food", "noun"),
        ]
    };

    pairs
        .iter()
        .map(|(id, term, trans, tag, pos)| {
            let mut extra = BTreeMap::new();
            extra.insert("pos".to_string(), Value::String((*pos).to_string()));
            VocabEntry {
                id: (*id).to_string(),
                term: (*term).to_string(),
                translation: (*trans).to_string(),
                pronunciation: None,
                tags: vec![(*tag).to_string()],
                level: Some("A1".to_string()),
                extra,
            }
        })
        .collect()
}

fn sample_expressions(lang: &str) -> Vec<ExpressionEntry> {
    let (id, term, trans) = if lang.eq_ignore_ascii_case("tr") {
        ("e-nasilsiniz", "Nasılsınız?", "您好吗？")
    } else {
        ("e-how-are-you", "How are you?", "你好吗？")
    };
    vec![ExpressionEntry {
        id: id.to_string(),
        term: term.to_string(),
        translation: trans.to_string(),
        pronunciation: None,
        tags: vec!["greeting".to_string()],
        level: Some("A1".to_string()),
        extra: BTreeMap::new(),
    }]
}

fn sample_grammar_points(lang: &str, expressions: &[ExpressionEntry]) -> Vec<GrammarPoint> {
    let (id, title, explanation) = if lang.eq_ignore_ascii_case("tr") {
        (
            "g-greetings",
            "基础问候语",
            "用于日常见面与道别的常用礼貌表达。",
        )
    } else {
        (
            "g-greetings",
            "Basic Greetings",
            "Polite everyday greeting phrases.",
        )
    };
    let ex_ids: Vec<String> = expressions.iter().map(|e| e.id.clone()).collect();
    vec![GrammarPoint {
        id: id.to_string(),
        title: title.to_string(),
        explanation: explanation.to_string(),
        example_expression_ids: ex_ids,
        example_sentence_ids: Vec::new(),
        practice_items: Vec::new(),
        level: Some("A1".to_string()),
        extra: BTreeMap::new(),
    }]
}

fn build_sample_intro_lesson(vocab: &[VocabEntry]) -> Lesson {
    let w0 = vocab.first();
    let w1 = vocab.get(1);
    let mut items = Vec::new();
    if let Some(w) = w0 {
        items.push(json!({
            "id": "i-show-1",
            "runtimeType": "showWord",
            "wordId": w.id,
            "term": w.term,
            "translation": w.translation,
        }));
    }
    if let (Some(a), Some(b)) = (w0, w1) {
        items.push(json!({
            "id": "i-mc-1",
            "runtimeType": "multipleChoice",
            "prompt": format!("“{}” 对应的表达是？", a.translation),
            "options": [a.term, b.term],
            "correctIndex": 0,
        }));
    }

    Lesson {
        id: "section1-u1-l1".to_string(),
        name: "Lesson 1 · 问候".to_string(),
        description: "示例新词引入课".to_string(),
        lesson_type: Some("normal".to_string()),
        template: Some("intro".to_string()),
        prerequisite_lesson_ids: Vec::new(),
        content: json_map(json!({
            "subLessons": [
                {
                    "id": "sl-1",
                    "name": "认识新词",
                    "stages": [
                        {
                            "id": "st-1",
                            "name": "展示与识别",
                            "items": items
                        }
                    ]
                }
            ],
            "linkedGrammarPointIds": ["g-greetings"]
        })),
        extra: BTreeMap::new(),
    }
}
