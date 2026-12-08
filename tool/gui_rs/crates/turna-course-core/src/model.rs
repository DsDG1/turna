//! Lossless domain models for Turna course JSON files.
//!
//! Every struct preserves unknown/extended JSON keys via `#[serde(flatten)]`
//! so loading and saving never strips fields authored by hand or by newer
//! schema extensions.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::schema::TemplateType;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CourseIndex {
    #[serde(default = "default_index_version")]
    pub version: u32,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub sections: Vec<SectionShell>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

fn default_index_version() -> u32 {
    3
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SectionShell {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(
        rename = "prerequisiteSectionIds",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub prerequisite_section_ids: Option<Vec<String>>,
    pub file: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Section {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(
        rename = "prerequisiteSectionIds",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub prerequisite_section_ids: Option<Vec<String>>,
    #[serde(default)]
    pub units: Vec<Unit>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Unit {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub lessons: Vec<Lesson>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Lesson {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(
        rename = "prerequisiteLessonIds",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub prerequisite_lesson_ids: Vec<String>,
    #[serde(default)]
    pub content: Map<String, Value>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Lesson {
    pub fn template_type(&self) -> TemplateType {
        TemplateType::from_str_lossy(self.template.as_deref().unwrap_or("legacy"))
    }

    /// Count all interaction items (or guide pages) inside this lesson.
    pub fn item_count(&self) -> usize {
        let mut count = 0usize;
        if let Some(pages) = self.content.get("pages").and_then(Value::as_array) {
            count += pages.len();
        }
        for container_key in ["subLessons", "stages", "listeningPhases"] {
            if let Some(containers) = self.content.get(container_key).and_then(Value::as_array) {
                for container in containers {
                    if let Some(items) = container.get("items").and_then(Value::as_array) {
                        count += items.len();
                    }
                    if let Some(stages) = container.get("stages").and_then(Value::as_array) {
                        for st in stages {
                            if let Some(items) = st.get("items").and_then(Value::as_array) {
                                count += items.len();
                            }
                        }
                    }
                }
            }
        }
        count
    }

    pub fn is_empty(&self) -> bool {
        self.item_count() == 0
    }

    /// Collect all interaction item objects in this lesson along with their container path.
    pub fn collect_interaction_types(&self) -> Vec<String> {
        let mut out = Vec::new();
        for container_key in ["subLessons", "stages", "listeningPhases"] {
            if let Some(containers) = self.content.get(container_key).and_then(Value::as_array) {
                for container in containers {
                    if let Some(items) = container.get("items").and_then(Value::as_array) {
                        for item in items {
                            if let Some(rt) = item.get("runtimeType").and_then(Value::as_str) {
                                out.push(rt.to_string());
                            }
                        }
                    }
                    if let Some(stages) = container.get("stages").and_then(Value::as_array) {
                        for st in stages {
                            if let Some(items) = st.get("items").and_then(Value::as_array) {
                                for item in items {
                                    if let Some(rt) = item.get("runtimeType").and_then(Value::as_str) {
                                        out.push(rt.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Collect all referenced word, expression, and grammar point IDs inside this lesson.
    pub fn collect_resource_refs(&self) -> ResourceRefs {
        let mut refs = ResourceRefs::default();
        collect_refs_in_value(&Value::Object(self.content.clone()), &mut refs);
        for val in self.extra.values() {
            collect_refs_in_value(val, &mut refs);
        }
        refs
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ResourceRefs {
    pub words: BTreeSet<String>,
    pub expressions: BTreeSet<String>,
    pub grammar_points: BTreeSet<String>,
}

fn collect_refs_in_value(val: &Value, refs: &mut ResourceRefs) {
    match val {
        Value::Object(map) => {
            if let Some(id) = map.get("wordId").and_then(Value::as_str) {
                if !id.is_empty() {
                    refs.words.insert(id.to_string());
                }
            }
            if let Some(id) = map.get("expressionId").and_then(Value::as_str) {
                if !id.is_empty() {
                    refs.expressions.insert(id.to_string());
                }
            }
            if let Some(id) = map.get("grammarPointId").and_then(Value::as_str) {
                if !id.is_empty() {
                    refs.grammar_points.insert(id.to_string());
                }
            }
            for key in ["linkedWordIds", "targetWordIds"] {
                if let Some(arr) = map.get(key).and_then(Value::as_array) {
                    for v in arr {
                        if let Some(id) = v.as_str() {
                            if !id.is_empty() {
                                refs.words.insert(id.to_string());
                            }
                        }
                    }
                }
            }
            for key in ["linkedExpressionIds", "targetExpressionIds"] {
                if let Some(arr) = map.get(key).and_then(Value::as_array) {
                    for v in arr {
                        if let Some(id) = v.as_str() {
                            if !id.is_empty() {
                                refs.expressions.insert(id.to_string());
                            }
                        }
                    }
                }
            }
            for key in ["linkedGrammarPointIds", "targetGrammarPointIds"] {
                if let Some(arr) = map.get(key).and_then(Value::as_array) {
                    for v in arr {
                        if let Some(id) = v.as_str() {
                            if !id.is_empty() {
                                refs.grammar_points.insert(id.to_string());
                            }
                        }
                    }
                }
            }
            for child in map.values() {
                collect_refs_in_value(child, refs);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_refs_in_value(child, refs);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct VocabEntry {
    pub id: String,
    #[serde(default)]
    pub term: String,
    #[serde(default)]
    pub translation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pronunciation: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ExpressionEntry {
    pub id: String,
    #[serde(default)]
    pub term: String,
    #[serde(default)]
    pub translation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pronunciation: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GrammarPoint {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Vocab,
    Expression,
    GrammarPoint,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CourseBundle {
    pub index: CourseIndex,
    pub sections: Vec<Section>,
    pub vocab: Vec<VocabEntry>,
    pub expressions: Vec<ExpressionEntry>,
    pub grammar_points: Vec<GrammarPoint>,
    pub expressions_version: u32,
}

impl CourseBundle {
    /// Generate a short immutable ID with the given prefix (e.g. `sec`, `u`, `l`, `w`, `e`, `g`).
    pub fn next_short_id(prefix: &str) -> String {
        let raw = Uuid::new_v4().simple().to_string();
        format!("{prefix}-{}", &raw[..8])
    }

    pub fn section_file_rel(&self, section_id: &str) -> Option<&str> {
        self.index
            .sections
            .iter()
            .find(|s| s.id == section_id)
            .map(|s| s.file.as_str())
    }

    /// Find all lesson IDs referencing the given resource ID.
    pub fn find_resource_references(&self, kind: ResourceKind, id: &str) -> Vec<String> {
        let mut hits = Vec::new();
        for section in &self.sections {
            for unit in &section.units {
                for lesson in &unit.lessons {
                    let refs = lesson.collect_resource_refs();
                    let matched = match kind {
                        ResourceKind::Vocab => refs.words.contains(id),
                        ResourceKind::Expression => refs.expressions.contains(id),
                        ResourceKind::GrammarPoint => refs.grammar_points.contains(id),
                    };
                    if matched {
                        hits.push(lesson.id.clone());
                    }
                }
            }
        }
        hits
    }
}
