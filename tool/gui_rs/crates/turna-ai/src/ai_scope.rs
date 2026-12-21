//! Natural-language edit scope resolution (rule-based, zero-LLM).
//!
//! Mirrors `retired-python-gui/src/backend/ai_scope.py`. Maps Chinese/English instructions
//! (`"第2课"`, `"第1单元"`, `"所有选择题"`, explicit node IDs) against a `CourseBundle`
//! or `Section` into structured `ResolvedScope` targets with confidence & confirmation flags.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use turna_course_core::{iter_lesson_interactions, CourseBundle, Lesson, Section};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeTarget {
    /// `"section"` | `"unit"` | `"lesson"` | `"item"`
    pub kind: String,
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lesson_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedScope {
    pub targets: Vec<ScopeTarget>,
    pub confidence: f32,
    pub needs_confirm: bool,
    pub note: String,
    pub raw_instruction: String,
}

fn parse_ordinal(token: &str) -> Option<usize> {
    let t = token.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(n) = t.parse::<usize>() {
        return (n >= 1).then_some(n);
    }
    match t {
        "一" => Some(1),
        "二" | "两" => Some(2),
        "三" => Some(3),
        "四" => Some(4),
        "五" => Some(5),
        "六" => Some(6),
        "七" => Some(7),
        "八" => Some(8),
        "九" => Some(9),
        "十" => Some(10),
        other => {
            if let Some(rest) = other.strip_prefix('十') {
                parse_ordinal(rest).map(|u| 10 + u)
            } else if let Some(prefix) = other.strip_suffix('十') {
                parse_ordinal(prefix).map(|d| d * 10)
            } else if let Some((tens, ones)) = other.split_once('十') {
                match (parse_ordinal(tens), parse_ordinal(ones)) {
                    (Some(d), Some(u)) => Some(d * 10 + u),
                    _ => None,
                }
            } else {
                None
            }
        }
    }
}

fn lesson_ord_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:第\s*([0-9一二两三四五六七八九十]+)\s*课)|(?:lesson\s*([0-9]+))")
            .expect("valid lesson_ord regex")
    })
}

fn unit_ord_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:第\s*([0-9一二两三四五六七八九十]+)\s*单元)|(?:unit\s*([0-9]+))")
            .expect("valid unit_ord regex")
    })
}

fn section_ord_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:第\s*([0-9一二两三四五六七八九十]+)\s*(?:章节|章|节))|(?:section\s*([0-9]+))",
        )
        .expect("valid section_ord regex")
    })
}

fn id_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b([a-zA-Z][\w-]{2,})\b").expect("valid id_token regex"))
}

fn detect_runtime_filter(text: &str) -> Option<&'static str> {
    static ALL_MCQ: OnceLock<Regex> = OnceLock::new();
    static ALL_FILL: OnceLock<Regex> = OnceLock::new();
    static ALL_LISTEN: OnceLock<Regex> = OnceLock::new();
    static ALL_TRANS: OnceLock<Regex> = OnceLock::new();
    static ALL_REORDER: OnceLock<Regex> = OnceLock::new();
    if ALL_MCQ
        .get_or_init(|| {
            Regex::new(r"(?i)(全部|所有|every|all).{0,8}(选择题|MCQ|multiple\s*choice|单选)")
                .expect("valid mcq regex")
        })
        .is_match(text)
    {
        return Some("multipleChoice");
    }
    if ALL_FILL
        .get_or_init(|| {
            Regex::new(r"(?i)(全部|所有|every|all).{0,8}(填空|fill\s*blank)")
                .expect("valid fill regex")
        })
        .is_match(text)
    {
        return Some("fillBlank");
    }
    if ALL_LISTEN
        .get_or_init(|| {
            Regex::new(r"(?i)(全部|所有|every|all).{0,8}(听力题|听音选词|listen\s*and\s*pick)")
                .expect("valid listen regex")
        })
        .is_match(text)
    {
        return Some("listenAndPick");
    }
    if ALL_TRANS
        .get_or_init(|| {
            Regex::new(r"(?i)(全部|所有|every|all).{0,8}(翻译题|translate\s*sentence)")
                .expect("valid trans regex")
        })
        .is_match(text)
    {
        return Some("translateSentence");
    }
    if ALL_REORDER
        .get_or_init(|| {
            Regex::new(r"(?i)(全部|所有|every|all).{0,8}(拼句|排序题|reorder\s*sentence)")
                .expect("valid reorder regex")
        })
        .is_match(text)
    {
        return Some("reorderSentence");
    }
    None
}

struct FlatLesson<'a> {
    section_id: &'a str,
    unit_id: &'a str,
    lesson: &'a Lesson,
}

fn resolve_against_sections(instruction: &str, sections: &[&Section]) -> ResolvedScope {
    let text = instruction.trim();
    if text.is_empty() {
        return ResolvedScope {
            targets: Vec::new(),
            confidence: 0.0,
            needs_confirm: true,
            note: "指令为空".to_string(),
            raw_instruction: String::new(),
        };
    }
    if sections.is_empty() {
        return ResolvedScope {
            targets: Vec::new(),
            confidence: 0.0,
            needs_confirm: true,
            note: "当前课程没有可用章节".to_string(),
            raw_instruction: text.to_string(),
        };
    }

    let mut all_lessons: Vec<FlatLesson<'_>> = Vec::new();
    for sec in sections {
        for u in &sec.units {
            for l in &u.lessons {
                all_lessons.push(FlatLesson {
                    section_id: &sec.id,
                    unit_id: &u.id,
                    lesson: l,
                });
            }
        }
    }

    let mut targets: Vec<ScopeTarget> = Vec::new();
    let mut seen_target_keys: HashSet<(String, String)> = HashSet::new();
    let mut confidence = 0.0f32;
    let mut note_parts: Vec<String> = Vec::new();

    // 1. Explicit node IDs (item > lesson > unit > section)
    {
        let id_re = id_token_re();
        let mut explicit_section_ids: Vec<String> = Vec::new();
        for cap in id_re.captures_iter(text) {
            let token = &cap[1];
            // Check lesson IDs
            if let Some(fl) = all_lessons.iter().find(|fl| fl.lesson.id == token) {
                if seen_target_keys.insert(("lesson".to_string(), token.to_string())) {
                    targets.push(ScopeTarget {
                        kind: "lesson".to_string(),
                        id: token.to_string(),
                        label: if fl.lesson.name.is_empty() {
                            token.to_string()
                        } else {
                            fl.lesson.name.clone()
                        },
                        section_id: Some(fl.section_id.to_string()),
                        unit_id: Some(fl.unit_id.to_string()),
                        lesson_id: Some(token.to_string()),
                    });
                    confidence = confidence.max(0.95);
                }
                continue;
            }
            // Check item IDs
            let mut matched_item = false;
            for fl in &all_lessons {
                for it in iter_lesson_interactions(fl.lesson) {
                    if it.get("id").and_then(Value::as_str) == Some(token) {
                        if seen_target_keys.insert(("item".to_string(), token.to_string())) {
                            let lname = if fl.lesson.name.is_empty() {
                                fl.lesson.id.as_str()
                            } else {
                                fl.lesson.name.as_str()
                            };
                            targets.push(ScopeTarget {
                                kind: "item".to_string(),
                                id: token.to_string(),
                                label: format!("{lname}/{token}"),
                                section_id: Some(fl.section_id.to_string()),
                                unit_id: Some(fl.unit_id.to_string()),
                                lesson_id: Some(fl.lesson.id.clone()),
                            });
                            confidence = confidence.max(0.95);
                        }
                        matched_item = true;
                        break;
                    }
                }
                if matched_item {
                    break;
                }
            }
            if matched_item {
                continue;
            }
            // Check unit IDs
            let mut matched_unit = false;
            for sec in sections {
                if let Some(u) = sec.units.iter().find(|u| u.id == token) {
                    if seen_target_keys.insert(("unit".to_string(), token.to_string())) {
                        targets.push(ScopeTarget {
                            kind: "unit".to_string(),
                            id: token.to_string(),
                            label: if u.name.is_empty() {
                                token.to_string()
                            } else {
                                u.name.clone()
                            },
                            section_id: Some(sec.id.clone()),
                            unit_id: Some(token.to_string()),
                            lesson_id: None,
                        });
                        confidence = confidence.max(0.92);
                    }
                    matched_unit = true;
                    break;
                }
            }
            if matched_unit {
                continue;
            }
            // Check section IDs
            if sections.iter().any(|s| s.id == token) {
                explicit_section_ids.push(token.to_string());
            }
        }

        // If user named explicit section(s) and no finer explicit node yet, record them
        // unless an ordinal inside that section resolves more specifically below.
        if targets.is_empty() && !explicit_section_ids.is_empty() {
            let narrowed_secs: Vec<&Section> = sections
                .iter()
                .copied()
                .filter(|s| explicit_section_ids.iter().any(|id| id == &s.id))
                .collect();
            let narrowed_lessons: Vec<FlatLesson<'_>> = all_lessons
                .iter()
                .filter(|fl| explicit_section_ids.iter().any(|id| id == fl.section_id))
                .map(|fl| FlatLesson {
                    section_id: fl.section_id,
                    unit_id: fl.unit_id,
                    lesson: fl.lesson,
                })
                .collect();
            if let Some(res) =
                try_resolve_ordinals_and_filters(text, &narrowed_secs, &narrowed_lessons)
            {
                return res;
            }
            for sec in narrowed_secs {
                if seen_target_keys.insert(("section".to_string(), sec.id.clone())) {
                    targets.push(ScopeTarget {
                        kind: "section".to_string(),
                        id: sec.id.clone(),
                        label: if sec.name.is_empty() {
                            sec.id.clone()
                        } else {
                            sec.name.clone()
                        },
                        section_id: Some(sec.id.clone()),
                        unit_id: None,
                        lesson_id: None,
                    });
                    confidence = confidence.max(0.90);
                    note_parts.push(format!("显式章节 {}", sec.id));
                }
            }
        }
    }

    // 2. Lesson ordinal (`第2课` / `lesson 2`) when no explicit target matched yet
    if targets.is_empty() {
        if let Some(cap) = lesson_ord_re().captures(text) {
                let raw_ord = cap
                    .get(1)
                    .or_else(|| cap.get(2))
                    .map(|m| m.as_str())
                    .unwrap_or("");
                if let Some(n) = parse_ordinal(raw_ord) {
                    if (1..=all_lessons.len()).contains(&n) {
                        let fl = &all_lessons[n - 1];
                        targets.push(ScopeTarget {
                            kind: "lesson".to_string(),
                            id: fl.lesson.id.clone(),
                            label: if fl.lesson.name.is_empty() {
                                fl.lesson.id.clone()
                            } else {
                                fl.lesson.name.clone()
                            },
                            section_id: Some(fl.section_id.to_string()),
                            unit_id: Some(fl.unit_id.to_string()),
                            lesson_id: Some(fl.lesson.id.clone()),
                        });
                        confidence = confidence.max(0.85);
                        note_parts.push(format!("按序第 {n} 课"));
                    }
                }
        }
    }

    // 3. Unit ordinal (`第1单元` / `unit 1`) before runtime filter so `"第1单元所有选择题"` narrows cleanly
    if targets.is_empty() {
        if let Some(cap) = unit_ord_re().captures(text) {
                let raw_ord = cap
                    .get(1)
                    .or_else(|| cap.get(2))
                    .map(|m| m.as_str())
                    .unwrap_or("");
                let flat_units: Vec<(&str, &turna_course_core::Unit)> = sections
                    .iter()
                    .copied()
                    .flat_map(|s| s.units.iter().map(move |u| (s.id.as_str(), u)))
                    .collect();
                if let Some(n) = parse_ordinal(raw_ord) {
                    if (1..=flat_units.len()).contains(&n) {
                        let (sid, unit) = flat_units[n - 1];
                        targets.push(ScopeTarget {
                            kind: "unit".to_string(),
                            id: unit.id.clone(),
                            label: if unit.name.is_empty() {
                                unit.id.clone()
                            } else {
                                unit.name.clone()
                            },
                            section_id: Some(sid.to_string()),
                            unit_id: Some(unit.id.clone()),
                            lesson_id: None,
                        });
                        confidence = confidence.max(0.75);
                        note_parts.push(format!("第 {n} 单元"));
                    }
                }
        }
    }

    // 4. Runtime type filter (`所有选择题` / `全部填空题` etc.)
    if let Some(rt_filter) = detect_runtime_filter(text) {
        let scope_lessons: Vec<&FlatLesson<'_>> = if targets.is_empty() {
            all_lessons.iter().collect()
        } else {
            let lesson_ids: HashSet<&str> = targets
                .iter()
                .filter(|t| t.kind == "lesson")
                .map(|t| t.id.as_str())
                .collect();
            let unit_ids: HashSet<&str> = targets
                .iter()
                .filter(|t| t.kind == "unit")
                .map(|t| t.id.as_str())
                .collect();
            let sec_ids: HashSet<&str> = targets
                .iter()
                .filter(|t| t.kind == "section")
                .map(|t| t.id.as_str())
                .collect();
            all_lessons
                .iter()
                .filter(|fl| {
                    lesson_ids.contains(fl.lesson.id.as_str())
                        || unit_ids.contains(fl.unit_id)
                        || sec_ids.contains(fl.section_id)
                })
                .collect()
        };

        let mut item_targets = Vec::new();
        for fl in scope_lessons {
            for it in iter_lesson_interactions(fl.lesson) {
                if it.get("runtimeType").and_then(Value::as_str) == Some(rt_filter) {
                    if let Some(iid) = it
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        let lname = if fl.lesson.name.is_empty() {
                            fl.lesson.id.as_str()
                        } else {
                            fl.lesson.name.as_str()
                        };
                        item_targets.push(ScopeTarget {
                            kind: "item".to_string(),
                            id: iid.to_string(),
                            label: format!("{lname}/{iid}"),
                            section_id: Some(fl.section_id.to_string()),
                            unit_id: Some(fl.unit_id.to_string()),
                            lesson_id: Some(fl.lesson.id.clone()),
                        });
                    }
                }
            }
        }
        if !item_targets.is_empty() {
            let count = item_targets.len();
            targets = item_targets;
            confidence = confidence.max(0.80);
            note_parts.push(format!("匹配 {rt_filter} ×{count}"));
        }
    }

    // 5. Section ordinal (`第1章` / `section 2`)
    if targets.is_empty() {
        if let Some(cap) = section_ord_re().captures(text) {
                let raw_ord = cap
                    .get(1)
                    .or_else(|| cap.get(2))
                    .map(|m| m.as_str())
                    .unwrap_or("");
                if let Some(n) = parse_ordinal(raw_ord) {
                    if (1..=sections.len()).contains(&n) {
                        let sec = sections[n - 1];
                        targets.push(ScopeTarget {
                            kind: "section".to_string(),
                            id: sec.id.clone(),
                            label: if sec.name.is_empty() {
                                sec.id.clone()
                            } else {
                                sec.name.clone()
                            },
                            section_id: Some(sec.id.clone()),
                            unit_id: None,
                            lesson_id: None,
                        });
                        confidence = confidence.max(0.70);
                        note_parts.push(format!("第 {n} 章"));
                    }
                }
        }
    }

    // 6. Fallback to whole first section with low confidence
    if targets.is_empty() {
        let sec = sections[0];
        targets.push(ScopeTarget {
            kind: "section".to_string(),
            id: sec.id.clone(),
            label: if sec.name.is_empty() {
                sec.id.clone()
            } else {
                sec.name.clone()
            },
            section_id: Some(sec.id.clone()),
            unit_id: None,
            lesson_id: None,
        });
        confidence = 0.35;
        note_parts.push("未解析到具体课/题，默认整节".to_string());
    }

    let needs_confirm = confidence < 0.80 || targets.iter().any(|t| t.kind == "section");
    ResolvedScope {
        targets,
        confidence,
        needs_confirm,
        note: note_parts.join("；"),
        raw_instruction: text.to_string(),
    }
}

fn try_resolve_ordinals_and_filters(
    text: &str,
    sections: &[&Section],
    lessons: &[FlatLesson<'_>],
) -> Option<ResolvedScope> {
    let has_lesson_ord = lesson_ord_re().is_match(text);
    let has_unit_ord = unit_ord_re().is_match(text);
    let has_rt = detect_runtime_filter(text).is_some();
    if !has_lesson_ord && !has_unit_ord && !has_rt {
        return None;
    }

    let mut targets: Vec<ScopeTarget> = Vec::new();
    let mut confidence = 0.0f32;
    let mut note_parts = Vec::new();

    if has_lesson_ord {
        if let Some(cap) = lesson_ord_re().captures(text) {
            let raw = cap.get(1).or_else(|| cap.get(2)).map(|m| m.as_str()).unwrap_or("");
            if let Some(n) = parse_ordinal(raw) {
                if (1..=lessons.len()).contains(&n) {
                    let fl = &lessons[n - 1];
                    targets.push(ScopeTarget {
                        kind: "lesson".to_string(),
                        id: fl.lesson.id.clone(),
                        label: if fl.lesson.name.is_empty() {
                            fl.lesson.id.clone()
                        } else {
                            fl.lesson.name.clone()
                        },
                        section_id: Some(fl.section_id.to_string()),
                        unit_id: Some(fl.unit_id.to_string()),
                        lesson_id: Some(fl.lesson.id.clone()),
                    });
                    confidence = 0.85;
                    note_parts.push(format!("按序第 {n} 课"));
                }
            }
        }
    } else if has_unit_ord {
        if let Some(cap) = unit_ord_re().captures(text) {
            let raw = cap.get(1).or_else(|| cap.get(2)).map(|m| m.as_str()).unwrap_or("");
            let flat_units: Vec<(&str, &turna_course_core::Unit)> = sections
                .iter()
                .copied()
                .flat_map(|s| s.units.iter().map(move |u| (s.id.as_str(), u)))
                .collect();
            if let Some(n) = parse_ordinal(raw) {
                if (1..=flat_units.len()).contains(&n) {
                    let (sid, u) = flat_units[n - 1];
                    targets.push(ScopeTarget {
                        kind: "unit".to_string(),
                        id: u.id.clone(),
                        label: if u.name.is_empty() { u.id.clone() } else { u.name.clone() },
                        section_id: Some(sid.to_string()),
                        unit_id: Some(u.id.clone()),
                        lesson_id: None,
                    });
                    confidence = 0.80;
                    note_parts.push(format!("第 {n} 单元"));
                }
            }
        }
    }

    if let Some(rt_filter) = detect_runtime_filter(text) {
        let scope_lessons: Vec<&FlatLesson<'_>> = if targets.is_empty() {
            lessons.iter().collect()
        } else {
            let lids: HashSet<&str> = targets
                .iter()
                .filter(|t| t.kind == "lesson")
                .map(|t| t.id.as_str())
                .collect();
            let uids: HashSet<&str> = targets
                .iter()
                .filter(|t| t.kind == "unit")
                .map(|t| t.id.as_str())
                .collect();
            lessons
                .iter()
                .filter(|fl| lids.contains(fl.lesson.id.as_str()) || uids.contains(fl.unit_id))
                .collect()
        };
        let mut item_targets = Vec::new();
        for fl in scope_lessons {
            for it in iter_lesson_interactions(fl.lesson) {
                if it.get("runtimeType").and_then(Value::as_str) == Some(rt_filter) {
                    if let Some(iid) = it
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        let lname = if fl.lesson.name.is_empty() {
                            fl.lesson.id.as_str()
                        } else {
                            fl.lesson.name.as_str()
                        };
                        item_targets.push(ScopeTarget {
                            kind: "item".to_string(),
                            id: iid.to_string(),
                            label: format!("{lname}/{iid}"),
                            section_id: Some(fl.section_id.to_string()),
                            unit_id: Some(fl.unit_id.to_string()),
                            lesson_id: Some(fl.lesson.id.clone()),
                        });
                    }
                }
            }
        }
        if !item_targets.is_empty() {
            let cnt = item_targets.len();
            targets = item_targets;
            confidence = confidence.max(0.80);
            note_parts.push(format!("匹配 {rt_filter} ×{cnt}"));
        }
    }

    if targets.is_empty() {
        return None;
    }
    let needs_confirm = confidence < 0.80 || targets.iter().any(|t| t.kind == "section");
    Some(ResolvedScope {
        targets,
        confidence,
        needs_confirm,
        note: note_parts.join("；"),
        raw_instruction: text.to_string(),
    })
}

/// Resolve a natural-language edit instruction against a `CourseBundle`.
pub fn resolve_edit_scope(instruction: &str, bundle: &CourseBundle) -> ResolvedScope {
    let refs: Vec<&Section> = bundle.sections.iter().collect();
    resolve_against_sections(instruction, &refs)
}

/// Resolve a natural-language edit instruction against a single draft `Section`.
pub fn resolve_edit_scope_in_section(instruction: &str, section: &Section) -> ResolvedScope {
    resolve_against_sections(instruction, &[section])
}

/// One-line human summary for UI confirmation bars.
pub fn format_scope_resolution(res: &ResolvedScope) -> String {
    if res.targets.is_empty() {
        return "未解析到作用域".to_string();
    }
    let parts: Vec<String> = res
        .targets
        .iter()
        .take(6)
        .map(|t| {
            let name = if t.label.is_empty() { &t.id } else { &t.label };
            format!("{}:{name}", t.kind)
        })
        .collect();
    let more = if res.targets.len() > 6 {
        format!(" 等 {} 处", res.targets.len())
    } else {
        String::new()
    };
    let conf = format!("置信 {:.0}%", res.confidence * 100.0);
    let note = if res.note.is_empty() {
        String::new()
    } else {
        format!(" · {}", res.note)
    };
    format!("将修改：{}{more}（{conf}）{note}", parts.join(", "))
}
