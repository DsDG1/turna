//! Structural three-color Diff engine for Sections and CourseBundles.
//!
//! Mirrors the retired Python editor & `backend/ai/section_ops.py:structural_diff`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{CourseBundle, Lesson, Section};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffKind {
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuralDiffEntry {
    pub kind: DiffKind,
    pub category: String, // "section" | "unit" | "lesson" | "vocab" | "expression" | "grammar"
    pub id: String,
    pub label: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StructuralDiffReport {
    pub entries: Vec<StructuralDiffEntry>,
}

impl StructuralDiffReport {
    pub fn added_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.kind == DiffKind::Added)
            .count()
    }
    pub fn removed_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.kind == DiffKind::Removed)
            .count()
    }
    pub fn modified_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.kind == DiffKind::Modified)
            .count()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn has_removals(&self) -> bool {
        self.removed_count() > 0
    }
}

fn extract_embedded_map<'a>(sec: &'a Section, key: &str) -> BTreeMap<&'a str, &'a Value> {
    sec.extra
        .get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    let id = v.get("id").and_then(Value::as_str)?.trim();
                    if id.is_empty() {
                        None
                    } else {
                        Some((id, v))
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn diff_embedded_resource_array(
    before: &Section,
    after: &Section,
    key: &str,
    category: &str,
    label_field: &str,
    entries: &mut Vec<StructuralDiffEntry>,
) {
    let b_map = extract_embedded_map(before, key);
    let a_map = extract_embedded_map(after, key);

    for (&id, av) in &a_map {
        match b_map.get(id) {
            None => {
                let label = av
                    .get(label_field)
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_string();
                entries.push(StructuralDiffEntry {
                    kind: DiffKind::Added,
                    category: category.to_string(),
                    id: id.to_string(),
                    label,
                    detail: format!("新增内嵌 {category}"),
                });
            }
            Some(bv) if *bv != *av => {
                let label = av
                    .get(label_field)
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_string();
                entries.push(StructuralDiffEntry {
                    kind: DiffKind::Modified,
                    category: category.to_string(),
                    id: id.to_string(),
                    label,
                    detail: format!("修改内嵌 {category}"),
                });
            }
            _ => {}
        }
    }
    for (&id, bv) in &b_map {
        if !a_map.contains_key(id) {
            let label = bv
                .get(label_field)
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_string();
            entries.push(StructuralDiffEntry {
                kind: DiffKind::Removed,
                category: category.to_string(),
                id: id.to_string(),
                label,
                detail: format!("删除内嵌 {category}"),
            });
        }
    }
}

/// Compare two Section snapshots (before -> after) at Section, Unit, Lesson, and embedded-resource granularity.
pub fn diff_sections(before: &Section, after: &Section) -> StructuralDiffReport {
    let mut entries = Vec::new();
    if before.name != after.name
        || before.description != after.description
        || before.level != after.level
        || before.prerequisite_section_ids != after.prerequisite_section_ids
    {
        entries.push(StructuralDiffEntry {
            kind: DiffKind::Modified,
            category: "section".to_string(),
            id: after.id.clone(),
            label: after.name.clone(),
            detail: format!("章节元信息变更（{} → {}）", before.name, after.name),
        });
    }

    let before_units: BTreeMap<&str, _> = before.units.iter().map(|u| (u.id.as_str(), u)).collect();
    let after_units: BTreeMap<&str, _> = after.units.iter().map(|u| (u.id.as_str(), u)).collect();

    for (uid, u) in &after_units {
        if !before_units.contains_key(uid) {
            entries.push(StructuralDiffEntry {
                kind: DiffKind::Added,
                category: "unit".to_string(),
                id: u.id.clone(),
                label: u.name.clone(),
                detail: format!("新增单元，含 {} 课时", u.lessons.len()),
            });
            for l in &u.lessons {
                entries.push(StructuralDiffEntry {
                    kind: DiffKind::Added,
                    category: "lesson".to_string(),
                    id: l.id.clone(),
                    label: l.name.clone(),
                    detail: format!(
                        "新增课时 [{}]（{} 题/页）",
                        l.template_type().label(),
                        l.item_count()
                    ),
                });
            }
        }
    }

    for (uid, u) in &before_units {
        if !after_units.contains_key(uid) {
            entries.push(StructuralDiffEntry {
                kind: DiffKind::Removed,
                category: "unit".to_string(),
                id: u.id.clone(),
                label: u.name.clone(),
                detail: format!("删除单元（原含 {} 课时）", u.lessons.len()),
            });
            for l in &u.lessons {
                entries.push(StructuralDiffEntry {
                    kind: DiffKind::Removed,
                    category: "lesson".to_string(),
                    id: l.id.clone(),
                    label: l.name.clone(),
                    detail: format!("随单元删除课时 [{}]", l.template_type().label()),
                });
            }
        }
    }

    for (uid, after_u) in &after_units {
        let Some(before_u) = before_units.get(uid) else {
            continue;
        };
        if before_u.name != after_u.name
            || before_u.description != after_u.description
            || before_u.prerequisite_unit_ids != after_u.prerequisite_unit_ids
            || before_u.extra != after_u.extra
        {
            entries.push(StructuralDiffEntry {
                kind: DiffKind::Modified,
                category: "unit".to_string(),
                id: after_u.id.clone(),
                label: after_u.name.clone(),
                detail: format!("单元信息变更（{} → {}）", before_u.name, after_u.name),
            });
        }

        let b_lessons: BTreeMap<&str, &Lesson> = before_u
            .lessons
            .iter()
            .map(|l| (l.id.as_str(), l))
            .collect();
        let a_lessons: BTreeMap<&str, &Lesson> =
            after_u.lessons.iter().map(|l| (l.id.as_str(), l)).collect();

        for (lid, al) in &a_lessons {
            match b_lessons.get(lid) {
                None => entries.push(StructuralDiffEntry {
                    kind: DiffKind::Added,
                    category: "lesson".to_string(),
                    id: al.id.clone(),
                    label: al.name.clone(),
                    detail: format!(
                        "新增课时 [{}]（{} 题/页）",
                        al.template_type().label(),
                        al.item_count()
                    ),
                }),
                Some(bl) if *bl != *al => {
                    let before_count = bl.item_count();
                    let after_count = al.item_count();
                    let delta = after_count as isize - before_count as isize;
                    let delta_str = if delta > 0 {
                        format!("+{delta} 题/页")
                    } else if delta < 0 {
                        format!("{delta} 题/页")
                    } else {
                        "内容/字段更新".to_string()
                    };
                    entries.push(StructuralDiffEntry {
                        kind: DiffKind::Modified,
                        category: "lesson".to_string(),
                        id: al.id.clone(),
                        label: al.name.clone(),
                        detail: format!(
                            "[{}] {}（{} → {}）",
                            al.template_type().label(),
                            delta_str,
                            before_count,
                            after_count
                        ),
                    });
                }
                _ => {}
            }
        }
        for (lid, bl) in &b_lessons {
            if !a_lessons.contains_key(lid) {
                entries.push(StructuralDiffEntry {
                    kind: DiffKind::Removed,
                    category: "lesson".to_string(),
                    id: bl.id.clone(),
                    label: bl.name.clone(),
                    detail: format!("删除课时 [{}]", bl.template_type().label()),
                });
            }
        }
    }

    // Compare section-embedded resources present on AI drafts (`words`/`expressions`/`grammarPoints`).
    diff_embedded_resource_array(before, after, "words", "vocab", "term", &mut entries);
    diff_embedded_resource_array(
        before,
        after,
        "expressions",
        "expression",
        "term",
        &mut entries,
    );
    diff_embedded_resource_array(
        before,
        after,
        "grammarPoints",
        "grammar",
        "title",
        &mut entries,
    );

    StructuralDiffReport { entries }
}

/// Compare two full CourseBundle snapshots across sections, units, lessons, vocab, expressions, grammar.
pub fn diff_bundles(before: &CourseBundle, after: &CourseBundle) -> StructuralDiffReport {
    let mut entries = Vec::new();

    let b_secs: BTreeMap<&str, &Section> =
        before.sections.iter().map(|s| (s.id.as_str(), s)).collect();
    let a_secs: BTreeMap<&str, &Section> =
        after.sections.iter().map(|s| (s.id.as_str(), s)).collect();

    for (sid, asec) in &a_secs {
        match b_secs.get(sid) {
            None => entries.push(StructuralDiffEntry {
                kind: DiffKind::Added,
                category: "section".to_string(),
                id: asec.id.clone(),
                label: asec.name.clone(),
                detail: format!("新增章节（{} Units）", asec.units.len()),
            }),
            Some(bsec) => {
                let sub = diff_sections(bsec, asec);
                entries.extend(sub.entries);
            }
        }
    }
    for (sid, bsec) in &b_secs {
        if !a_secs.contains_key(sid) {
            entries.push(StructuralDiffEntry {
                kind: DiffKind::Removed,
                category: "section".to_string(),
                id: bsec.id.clone(),
                label: bsec.name.clone(),
                detail: format!("删除章节（原含 {} Units）", bsec.units.len()),
            });
        }
    }

    // Vocab
    let b_vocab: BTreeMap<&str, _> = before.vocab.iter().map(|v| (v.id.as_str(), v)).collect();
    let a_vocab: BTreeMap<&str, _> = after.vocab.iter().map(|v| (v.id.as_str(), v)).collect();
    for (id, v) in &a_vocab {
        match b_vocab.get(id) {
            None => entries.push(StructuralDiffEntry {
                kind: DiffKind::Added,
                category: "vocab".to_string(),
                id: v.id.clone(),
                label: v.term.clone(),
                detail: format!("新增词汇：{}", v.translation),
            }),
            Some(bv) if *bv != *v => entries.push(StructuralDiffEntry {
                kind: DiffKind::Modified,
                category: "vocab".to_string(),
                id: v.id.clone(),
                label: v.term.clone(),
                detail: format!("词条变更：{} → {}", bv.translation, v.translation),
            }),
            _ => {}
        }
    }
    for (id, bv) in &b_vocab {
        if !a_vocab.contains_key(id) {
            entries.push(StructuralDiffEntry {
                kind: DiffKind::Removed,
                category: "vocab".to_string(),
                id: bv.id.clone(),
                label: bv.term.clone(),
                detail: "删除词汇".to_string(),
            });
        }
    }

    // Expressions
    let b_expr: BTreeMap<&str, _> = before
        .expressions
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect();
    let a_expr: BTreeMap<&str, _> = after
        .expressions
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect();
    for (id, e) in &a_expr {
        match b_expr.get(id) {
            None => entries.push(StructuralDiffEntry {
                kind: DiffKind::Added,
                category: "expression".to_string(),
                id: e.id.clone(),
                label: e.term.clone(),
                detail: format!("新增表达：{}", e.translation),
            }),
            Some(be) if *be != *e => entries.push(StructuralDiffEntry {
                kind: DiffKind::Modified,
                category: "expression".to_string(),
                id: e.id.clone(),
                label: e.term.clone(),
                detail: format!("表达变更：{} → {}", be.translation, e.translation),
            }),
            _ => {}
        }
    }
    for (id, be) in &b_expr {
        if !a_expr.contains_key(id) {
            entries.push(StructuralDiffEntry {
                kind: DiffKind::Removed,
                category: "expression".to_string(),
                id: be.id.clone(),
                label: be.term.clone(),
                detail: "删除表达".to_string(),
            });
        }
    }

    // Grammar
    let b_gram: BTreeMap<&str, _> = before
        .grammar_points
        .iter()
        .map(|g| (g.id.as_str(), g))
        .collect();
    let a_gram: BTreeMap<&str, _> = after
        .grammar_points
        .iter()
        .map(|g| (g.id.as_str(), g))
        .collect();
    for (id, g) in &a_gram {
        match b_gram.get(id) {
            None => entries.push(StructuralDiffEntry {
                kind: DiffKind::Added,
                category: "grammar".to_string(),
                id: g.id.clone(),
                label: g.title.clone(),
                detail: "新增语法点".to_string(),
            }),
            Some(bg) if *bg != *g => entries.push(StructuralDiffEntry {
                kind: DiffKind::Modified,
                category: "grammar".to_string(),
                id: g.id.clone(),
                label: g.title.clone(),
                detail: "语法点变更".to_string(),
            }),
            _ => {}
        }
    }
    for (id, bg) in &b_gram {
        if !a_gram.contains_key(id) {
            entries.push(StructuralDiffEntry {
                kind: DiffKind::Removed,
                category: "grammar".to_string(),
                id: bg.id.clone(),
                label: bg.title.clone(),
                detail: "删除语法点".to_string(),
            });
        }
    }

    StructuralDiffReport { entries }
}
