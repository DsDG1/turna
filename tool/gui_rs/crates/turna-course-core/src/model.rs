//! Lossless domain models for Turna course JSON files.
//!
//! Every struct preserves unknown/extended JSON keys via `#[serde(flatten)]`
//! so loading and saving never strips fields authored by hand or by newer
//! schema extensions.

use std::collections::{BTreeMap, BTreeSet, HashMap};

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
    #[serde(
        rename = "prerequisiteUnitIds",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub prerequisite_unit_ids: Option<Vec<String>>,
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
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub lesson_type: Option<String>,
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
        if let Some(questions) = self.content.get("questions").and_then(Value::as_array) {
            count += questions.len();
        }
        count
    }

    /// Template-aware emptiness check matching `overview_stats.py:lesson_is_empty`.
    /// Reading lessons with a populated passage, dialogue lessons with turns, guide lessons
    /// with pages, and listening lessons with summary phases are NOT empty.
    pub fn is_empty(&self) -> bool {
        if self.item_count() > 0 {
            return false;
        }
        match self.template_type() {
            TemplateType::Reading => {
                if let Some(rp) = self.content.get("readingPassage").and_then(Value::as_object) {
                    let has_paras = rp
                        .get("paragraphs")
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.iter().any(|p| p.as_str().is_some_and(|s| !s.trim().is_empty())));
                    let has_links = rp
                        .get("linkedWordIds")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty())
                        || rp
                            .get("linkedExpressionIds")
                            .and_then(Value::as_array)
                            .is_some_and(|a| !a.is_empty());
                    if has_paras || has_links {
                        return false;
                    }
                }
                true
            }
            TemplateType::Listening => {
                if let Some(phases) = self.content.get("listeningPhases").and_then(Value::as_array) {
                    // Summary-only listening phases with audio or transcript count as non-empty.
                    if phases.iter().any(|ph| {
                        ph.get("type").and_then(Value::as_str) == Some("summary")
                            && (ph
                                .get("audioAsset")
                                .and_then(Value::as_str)
                                .is_some_and(|s| !s.trim().is_empty())
                                || ph
                                    .get("transcript")
                                    .and_then(Value::as_str)
                                    .is_some_and(|s| !s.trim().is_empty()))
                    }) {
                        return false;
                    }
                }
                true
            }
            TemplateType::Dialogue => {
                if let Some(turns) = self
                    .content
                    .get("dialogueScene")
                    .and_then(|s| s.get("turns"))
                    .and_then(Value::as_array)
                {
                    if !turns.is_empty() {
                        return false;
                    }
                }
                true
            }
            _ => true,
        }
    }

    /// Deep-clone this lesson with fresh structural IDs for lesson, subLessons, stages, items,
    /// listeningPhases, dialogueScene/turns (remapping `interactionId`), and guide pages/blocks
    /// (remapping classification `categoryId`). Mirrors `lesson_content.py:clone_lesson_with_fresh_ids`.
    pub fn clone_with_fresh_ids(&self, custom_name: Option<String>) -> Lesson {
        let mut cloned = self.clone();
        cloned.id = CourseBundle::next_short_id("l");
        if let Some(name) = custom_name {
            cloned.name = name;
        }
        let mut interaction_id_map: HashMap<String, String> = HashMap::new();

        fn renew_items(items: &mut [Value], id_map: &mut HashMap<String, String>) {
            for item in items {
                if let Some(obj) = item.as_object_mut() {
                    if let Some(rt) = obj.get("runtimeType").and_then(Value::as_str) {
                        let prefix: String = rt.chars().take(2).collect();
                        let old_id = obj
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let new_id = CourseBundle::next_short_id(if prefix.is_empty() { "it" } else { &prefix });
                        obj.insert("id".to_string(), Value::String(new_id.clone()));
                        if !old_id.is_empty() {
                            id_map.insert(old_id, new_id);
                        }
                    }
                }
            }
        }

        if let Some(subs) = cloned.content.get_mut("subLessons").and_then(Value::as_array_mut) {
            for sl in subs {
                if let Some(sl_obj) = sl.as_object_mut() {
                    sl_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("sl")));
                    if let Some(stages) = sl_obj.get_mut("stages").and_then(Value::as_array_mut) {
                        for st in stages {
                            if let Some(st_obj) = st.as_object_mut() {
                                st_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("st")));
                                if let Some(items) = st_obj.get_mut("items").and_then(Value::as_array_mut) {
                                    renew_items(items, &mut interaction_id_map);
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some(stages) = cloned.content.get_mut("stages").and_then(Value::as_array_mut) {
            for st in stages {
                if let Some(st_obj) = st.as_object_mut() {
                    st_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("st")));
                    if let Some(items) = st_obj.get_mut("items").and_then(Value::as_array_mut) {
                        renew_items(items, &mut interaction_id_map);
                    }
                }
            }
        }

        if let Some(phases) = cloned.content.get_mut("listeningPhases").and_then(Value::as_array_mut) {
            for ph in phases {
                if let Some(ph_obj) = ph.as_object_mut() {
                    ph_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("lp")));
                    if let Some(items) = ph_obj.get_mut("items").and_then(Value::as_array_mut) {
                        renew_items(items, &mut interaction_id_map);
                    }
                }
            }
        }

        if let Some(scene) = cloned.content.get_mut("dialogueScene").and_then(Value::as_object_mut) {
            scene.insert("id".to_string(), Value::String(CourseBundle::next_short_id("scene")));
            if let Some(turns) = scene.get_mut("turns").and_then(Value::as_array_mut) {
                for turn in turns {
                    if let Some(t_obj) = turn.as_object_mut() {
                        t_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("turn")));
                        if let Some(old_iid) = t_obj
                            .get("interactionId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                        {
                            if let Some(new_iid) = interaction_id_map.get(&old_iid) {
                                t_obj.insert("interactionId".to_string(), Value::String(new_iid.clone()));
                            }
                        }
                    }
                }
            }
        }

        if let Some(pages) = cloned.content.get_mut("pages").and_then(Value::as_array_mut) {
            for page in pages {
                if let Some(p_obj) = page.as_object_mut() {
                    p_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("gp")));
                    if let Some(blocks) = p_obj.get_mut("blocks").and_then(Value::as_array_mut) {
                        for block in blocks {
                            if let Some(b_obj) = block.as_object_mut() {
                                b_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("gb")));
                                let rt = b_obj
                                    .get("runtimeType")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                if rt == "classification" {
                                    let mut cat_map = HashMap::new();
                                    if let Some(cats) = b_obj.get_mut("categories").and_then(Value::as_array_mut) {
                                        for cat in cats {
                                            if let Some(c_obj) = cat.as_object_mut() {
                                                let old_c = c_obj
                                                    .get("id")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("")
                                                    .to_string();
                                                let new_c = CourseBundle::next_short_id("gc");
                                                c_obj.insert("id".to_string(), Value::String(new_c.clone()));
                                                if !old_c.is_empty() {
                                                    cat_map.insert(old_c, new_c);
                                                }
                                            }
                                        }
                                    }
                                    if let Some(cards) = b_obj.get_mut("cards").and_then(Value::as_array_mut) {
                                        for card in cards {
                                            if let Some(card_obj) = card.as_object_mut() {
                                                card_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("gcard")));
                                                if let Some(old_ref) = card_obj
                                                    .get("categoryId")
                                                    .and_then(Value::as_str)
                                                    .map(str::to_string)
                                                {
                                                    if let Some(new_ref) = cat_map.get(&old_ref) {
                                                        card_obj.insert("categoryId".to_string(), Value::String(new_ref.clone()));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else if rt == "suffixBuilder" {
                                    if let Some(examples) = b_obj.get_mut("examples").and_then(Value::as_array_mut) {
                                        for ex in examples {
                                            if let Some(e_obj) = ex.as_object_mut() {
                                                e_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("gex")));
                                            }
                                        }
                                    }
                                } else if rt == "wordOrder" {
                                    if let Some(tokens) = b_obj.get_mut("tokens").and_then(Value::as_array_mut) {
                                        for tok in tokens {
                                            if let Some(t_obj) = tok.as_object_mut() {
                                                t_obj.insert("id".to_string(), Value::String(CourseBundle::next_short_id("gtok")));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        cloned
    }

    /// Collect all interaction item runtimeTypes in this lesson.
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
        for top_key in ["items", "questions"] {
            if let Some(items) = self.content.get(top_key).and_then(Value::as_array) {
                for item in items {
                    if let Some(rt) = item.get("runtimeType").and_then(Value::as_str) {
                        out.push(rt.to_string());
                    }
                }
            }
        }
        out
    }

    /// Collect all referenced word, expression, and grammar point IDs inside this lesson.
    /// Includes `readingPassage.wordFormMap` values and excludes synthetic `ankiHtmlCard.wordId`.
    pub fn collect_resource_refs(&self) -> ResourceRefs {
        let mut refs = ResourceRefs::default();
        collect_refs_in_value(&Value::Object(self.content.clone()), &mut refs);
        for val in self.extra.values() {
            collect_refs_in_value(val, &mut refs);
        }
        refs
    }
}

impl Unit {
    /// Deep-clone a unit and all its lessons with fresh non-colliding IDs.
    /// Mirrors `lesson_content.py:clone_unit_with_fresh_ids`.
    pub fn clone_with_fresh_ids(&self, custom_name: Option<String>) -> Unit {
        let mut cloned = self.clone();
        cloned.id = CourseBundle::next_short_id("u");
        if let Some(name) = custom_name {
            cloned.name = name;
        }
        cloned.prerequisite_unit_ids = Some(Vec::new());
        cloned.lessons = self
            .lessons
            .iter()
            .map(|l| {
                let mut cl = l.clone_with_fresh_ids(None);
                cl.prerequisite_lesson_ids.clear();
                cl
            })
            .collect();
        cloned
    }
}

/// Structural location of an interaction item within a course bundle.
/// Mirrors `course_query.py:find_stage_and_item`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemLocation {
    pub section_id: String,
    pub unit_id: String,
    pub lesson_id: String,
    pub container_kind: String,
    pub container_index: usize,
    pub stage_index: usize,
    pub item_index: usize,
}

impl CourseBundle {
    /// Locate an interaction item by its `id` across all sections/units/lessons/containers.
    pub fn find_stage_and_item(&self, item_id: &str) -> Option<ItemLocation> {
        let needle = item_id.trim();
        if needle.is_empty() {
            return None;
        }
        for sec in &self.sections {
            for unit in &sec.units {
                for lesson in &unit.lessons {
                    if let Some(subs) = lesson.content.get("subLessons").and_then(Value::as_array) {
                        for (sli, sl) in subs.iter().enumerate() {
                            if let Some(stages) = sl.get("stages").and_then(Value::as_array) {
                                for (sti, st) in stages.iter().enumerate() {
                                    if let Some(items) = st.get("items").and_then(Value::as_array) {
                                        for (ii, it) in items.iter().enumerate() {
                                            if it.get("id").and_then(Value::as_str) == Some(needle) {
                                                return Some(ItemLocation {
                                                    section_id: sec.id.clone(),
                                                    unit_id: unit.id.clone(),
                                                    lesson_id: lesson.id.clone(),
                                                    container_kind: "subLessons".to_string(),
                                                    container_index: sli,
                                                    stage_index: sti,
                                                    item_index: ii,
                                                });
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(stages) = lesson.content.get("stages").and_then(Value::as_array) {
                        for (sti, st) in stages.iter().enumerate() {
                            if let Some(items) = st.get("items").and_then(Value::as_array) {
                                for (ii, it) in items.iter().enumerate() {
                                    if it.get("id").and_then(Value::as_str) == Some(needle) {
                                        return Some(ItemLocation {
                                            section_id: sec.id.clone(),
                                            unit_id: unit.id.clone(),
                                            lesson_id: lesson.id.clone(),
                                            container_kind: "stages".to_string(),
                                            container_index: 0,
                                            stage_index: sti,
                                            item_index: ii,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    if let Some(phases) =
                        lesson.content.get("listeningPhases").and_then(Value::as_array)
                    {
                        for (pi, ph) in phases.iter().enumerate() {
                            if let Some(items) = ph.get("items").and_then(Value::as_array) {
                                for (ii, it) in items.iter().enumerate() {
                                    if it.get("id").and_then(Value::as_str) == Some(needle) {
                                        return Some(ItemLocation {
                                            section_id: sec.id.clone(),
                                            unit_id: unit.id.clone(),
                                            lesson_id: lesson.id.clone(),
                                            container_kind: "listeningPhases".to_string(),
                                            container_index: pi,
                                            stage_index: 0,
                                            item_index: ii,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }
}

impl Lesson {
    // Keep file structure intact for subsequent methods if any.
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
            let is_anki_html = map.get("runtimeType").and_then(Value::as_str) == Some("ankiHtmlCard");
            if !is_anki_html {
                if let Some(id) = map.get("wordId").and_then(Value::as_str) {
                    if !id.is_empty() {
                        refs.words.insert(id.to_string());
                    }
                }
            }
            if let Some(wfm) = map.get("wordFormMap").and_then(Value::as_object) {
                for target in wfm.values() {
                    if let Some(id) = target.as_str() {
                        if !id.is_empty() {
                            refs.words.insert(id.to_string());
                        }
                    }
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

/// Canonical grammar point matching `lib/domain/course/grammar_point.dart`.
/// Uses `explanation` as the canonical key (with read-only alias `"summary"` for legacy drafts).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GrammarPoint {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, alias = "summary")]
    pub explanation: String,
    #[serde(
        rename = "exampleExpressionIds",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub example_expression_ids: Vec<String>,
    #[serde(
        rename = "exampleSentenceIds",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub example_sentence_ids: Vec<String>,
    #[serde(
        rename = "practiceItems",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub practice_items: Vec<Value>,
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
    pub vocab_version: u32,
    pub expressions_version: u32,
    pub grammar_version: Option<u32>,
    pub vocab_extra: BTreeMap<String, Value>,
    pub expressions_extra: BTreeMap<String, Value>,
    pub grammar_extra: BTreeMap<String, Value>,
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

    /// Find all lesson (or grammar point) IDs referencing the given resource ID.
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
        if kind == ResourceKind::Expression {
            for g in &self.grammar_points {
                if g.example_expression_ids.iter().any(|eid| eid == id)
                    || g.example_sentence_ids.iter().any(|eid| eid == id)
                {
                    hits.push(format!("grammar:{}", g.id));
                }
            }
        }
        hits
    }

    /// Check whether `section_id` is referenced by any other section's `prerequisiteSectionIds`.
    pub fn sections_referencing(&self, section_id: &str) -> Vec<String> {
        self.sections
            .iter()
            .filter(|s| {
                s.id != section_id
                    && s.prerequisite_section_ids
                        .as_ref()
                        .is_some_and(|ids| ids.iter().any(|p| p == section_id))
            })
            .map(|s| s.id.clone())
            .collect()
    }
}
