//! Lossless domain models for Turna course JSON files.
//!
//! Every struct preserves unknown/extended JSON keys via `#[serde(flatten)]`
//! so loading and saving never strips fields authored by hand or by newer
//! schema extensions.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::schema::TemplateType;

/// Zero-copy JSON object key helper so known field names borrow directly from `&'de str`
/// when deserializing from a string slice, allocating only for unknown `extra` keys.
struct BorrowedKey<'de>(Cow<'de, str>);

impl<'de> Deserialize<'de> for BorrowedKey<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;
        impl<'de> Visitor<'de> for KeyVisitor {
            type Value = BorrowedKey<'de>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string key")
            }
            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(BorrowedKey(Cow::Borrowed(v)))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(BorrowedKey(Cow::Owned(v.to_owned())))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(BorrowedKey(Cow::Owned(v)))
            }
        }
        deserializer.deserialize_str(KeyVisitor)
    }
}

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

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct Lesson {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub lesson_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(
        rename = "prerequisiteLessonIds",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub prerequisite_lesson_ids: Vec<String>,
    pub content: Map<String, Value>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl<'de> Deserialize<'de> for Lesson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LessonVisitor;
        impl<'de> Visitor<'de> for LessonVisitor {
            type Value = Lesson;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("struct Lesson")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut id: Option<String> = None;
                let mut name: Option<String> = None;
                let mut description: Option<String> = None;
                let mut lesson_type: Option<Option<String>> = None;
                let mut template: Option<Option<String>> = None;
                let mut prerequisite_lesson_ids: Option<Vec<String>> = None;
                let mut content: Option<Map<String, Value>> = None;
                let mut extra = BTreeMap::new();

                while let Some(BorrowedKey(key)) = map.next_key::<BorrowedKey<'de>>()? {
                    match key.as_ref() {
                        "id" => {
                            if id.is_some() {
                                return Err(de::Error::duplicate_field("id"));
                            }
                            id = Some(map.next_value()?);
                        }
                        "name" => {
                            if name.is_some() {
                                return Err(de::Error::duplicate_field("name"));
                            }
                            name = Some(map.next_value()?);
                        }
                        "description" => {
                            if description.is_some() {
                                return Err(de::Error::duplicate_field("description"));
                            }
                            description = Some(map.next_value()?);
                        }
                        "type" => {
                            if lesson_type.is_some() {
                                return Err(de::Error::duplicate_field("type"));
                            }
                            lesson_type = Some(map.next_value()?);
                        }
                        "template" => {
                            if template.is_some() {
                                return Err(de::Error::duplicate_field("template"));
                            }
                            template = Some(map.next_value()?);
                        }
                        "prerequisiteLessonIds" => {
                            if prerequisite_lesson_ids.is_some() {
                                return Err(de::Error::duplicate_field("prerequisiteLessonIds"));
                            }
                            prerequisite_lesson_ids = Some(map.next_value()?);
                        }
                        "content" => {
                            if content.is_some() {
                                return Err(de::Error::duplicate_field("content"));
                            }
                            content = Some(map.next_value()?);
                        }
                        _ => {
                            extra.insert(key.into_owned(), map.next_value()?);
                        }
                    }
                }

                Ok(Lesson {
                    id: id.ok_or_else(|| de::Error::missing_field("id"))?,
                    name: name.unwrap_or_default(),
                    description: description.unwrap_or_default(),
                    lesson_type: lesson_type.flatten(),
                    template: template.flatten(),
                    prerequisite_lesson_ids: prerequisite_lesson_ids.unwrap_or_default(),
                    content: content.unwrap_or_default(),
                    extra,
                })
            }
        }
        deserializer.deserialize_map(LessonVisitor)
    }
}

impl Lesson {
    pub fn template_type(&self) -> TemplateType {
        TemplateType::from_str_lossy(self.template.as_deref().unwrap_or("legacy"))
    }

    /// Visit every interaction item in this lesson in canonical container order without allocating a `Vec`.
    pub fn for_each_interaction<'a>(&'a self, mut f: impl FnMut(&'a Value)) {
        for container_key in ["subLessons", "stages", "listeningPhases"] {
            if let Some(containers) = self.content.get(container_key).and_then(Value::as_array) {
                for container in containers {
                    if let Some(items) = container.get("items").and_then(Value::as_array) {
                        for item in items {
                            f(item);
                        }
                    }
                    if let Some(stages) = container.get("stages").and_then(Value::as_array) {
                        for st in stages {
                            if let Some(items) = st.get("items").and_then(Value::as_array) {
                                for item in items {
                                    f(item);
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
                    f(item);
                }
            }
        }
    }

    /// Short-circuiting check for whether this lesson has at least one interaction item or guide page.
    pub fn has_any_item(&self) -> bool {
        if self
            .content
            .get("pages")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            return true;
        }
        for container_key in ["subLessons", "stages", "listeningPhases"] {
            if let Some(containers) = self.content.get(container_key).and_then(Value::as_array) {
                for container in containers {
                    if container
                        .get("items")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty())
                    {
                        return true;
                    }
                    if let Some(stages) = container.get("stages").and_then(Value::as_array) {
                        for st in stages {
                            if st
                                .get("items")
                                .and_then(Value::as_array)
                                .is_some_and(|a| !a.is_empty())
                            {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        self.content
            .get("questions")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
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

    /// Template-aware emptiness check reusing an already computed `item_count`.
    pub fn is_empty_with_item_count(&self, item_count: usize) -> bool {
        if item_count > 0 {
            return false;
        }
        self.is_empty_without_items()
    }

    /// Template-aware emptiness check matching `overview_stats.py:lesson_is_empty`.
    /// Reading lessons with a populated passage, dialogue lessons with turns, guide lessons
    /// with pages, and listening lessons with summary phases are NOT empty.
    pub fn is_empty(&self) -> bool {
        if self.has_any_item() {
            return false;
        }
        self.is_empty_without_items()
    }

    fn is_empty_without_items(&self) -> bool {
        match self.template_type() {
            TemplateType::Reading => {
                if let Some(rp) = self
                    .content
                    .get("readingPassage")
                    .and_then(Value::as_object)
                {
                    let has_paras =
                        rp.get("paragraphs")
                            .and_then(Value::as_array)
                            .is_some_and(|a| {
                                a.iter()
                                    .any(|p| p.as_str().is_some_and(|s| !s.trim().is_empty()))
                            });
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
                if let Some(phases) = self
                    .content
                    .get("listeningPhases")
                    .and_then(Value::as_array)
                {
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
                        let new_id = CourseBundle::next_short_id(if prefix.is_empty() {
                            "it"
                        } else {
                            &prefix
                        });
                        obj.insert("id".to_string(), Value::String(new_id.clone()));
                        if !old_id.is_empty() {
                            id_map.insert(old_id, new_id);
                        }
                    }
                }
            }
        }

        if let Some(subs) = cloned
            .content
            .get_mut("subLessons")
            .and_then(Value::as_array_mut)
        {
            for sl in subs {
                if let Some(sl_obj) = sl.as_object_mut() {
                    sl_obj.insert(
                        "id".to_string(),
                        Value::String(CourseBundle::next_short_id("sl")),
                    );
                    if let Some(stages) = sl_obj.get_mut("stages").and_then(Value::as_array_mut) {
                        for st in stages {
                            if let Some(st_obj) = st.as_object_mut() {
                                st_obj.insert(
                                    "id".to_string(),
                                    Value::String(CourseBundle::next_short_id("st")),
                                );
                                if let Some(items) =
                                    st_obj.get_mut("items").and_then(Value::as_array_mut)
                                {
                                    renew_items(items, &mut interaction_id_map);
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some(stages) = cloned
            .content
            .get_mut("stages")
            .and_then(Value::as_array_mut)
        {
            for st in stages {
                if let Some(st_obj) = st.as_object_mut() {
                    st_obj.insert(
                        "id".to_string(),
                        Value::String(CourseBundle::next_short_id("st")),
                    );
                    if let Some(items) = st_obj.get_mut("items").and_then(Value::as_array_mut) {
                        renew_items(items, &mut interaction_id_map);
                    }
                }
            }
        }

        if let Some(phases) = cloned
            .content
            .get_mut("listeningPhases")
            .and_then(Value::as_array_mut)
        {
            for ph in phases {
                if let Some(ph_obj) = ph.as_object_mut() {
                    ph_obj.insert(
                        "id".to_string(),
                        Value::String(CourseBundle::next_short_id("lp")),
                    );
                    if let Some(items) = ph_obj.get_mut("items").and_then(Value::as_array_mut) {
                        renew_items(items, &mut interaction_id_map);
                    }
                }
            }
        }

        if let Some(scene) = cloned
            .content
            .get_mut("dialogueScene")
            .and_then(Value::as_object_mut)
        {
            scene.insert(
                "id".to_string(),
                Value::String(CourseBundle::next_short_id("scene")),
            );
            if let Some(turns) = scene.get_mut("turns").and_then(Value::as_array_mut) {
                for turn in turns {
                    if let Some(t_obj) = turn.as_object_mut() {
                        t_obj.insert(
                            "id".to_string(),
                            Value::String(CourseBundle::next_short_id("turn")),
                        );
                        if let Some(old_iid) = t_obj
                            .get("interactionId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                        {
                            if let Some(new_iid) = interaction_id_map.get(&old_iid) {
                                t_obj.insert(
                                    "interactionId".to_string(),
                                    Value::String(new_iid.clone()),
                                );
                            }
                        }
                    }
                }
            }
        }

        if let Some(pages) = cloned
            .content
            .get_mut("pages")
            .and_then(Value::as_array_mut)
        {
            for page in pages {
                if let Some(p_obj) = page.as_object_mut() {
                    p_obj.insert(
                        "id".to_string(),
                        Value::String(CourseBundle::next_short_id("gp")),
                    );
                    if let Some(blocks) = p_obj.get_mut("blocks").and_then(Value::as_array_mut) {
                        for block in blocks {
                            if let Some(b_obj) = block.as_object_mut() {
                                b_obj.insert(
                                    "id".to_string(),
                                    Value::String(CourseBundle::next_short_id("gb")),
                                );
                                let rt = b_obj
                                    .get("runtimeType")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                if rt == "classification" {
                                    let mut cat_map = HashMap::new();
                                    if let Some(cats) =
                                        b_obj.get_mut("categories").and_then(Value::as_array_mut)
                                    {
                                        for cat in cats {
                                            if let Some(c_obj) = cat.as_object_mut() {
                                                let old_c = c_obj
                                                    .get("id")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("")
                                                    .to_string();
                                                let new_c = CourseBundle::next_short_id("gc");
                                                c_obj.insert(
                                                    "id".to_string(),
                                                    Value::String(new_c.clone()),
                                                );
                                                if !old_c.is_empty() {
                                                    cat_map.insert(old_c, new_c);
                                                }
                                            }
                                        }
                                    }
                                    if let Some(cards) =
                                        b_obj.get_mut("cards").and_then(Value::as_array_mut)
                                    {
                                        for card in cards {
                                            if let Some(card_obj) = card.as_object_mut() {
                                                card_obj.insert(
                                                    "id".to_string(),
                                                    Value::String(CourseBundle::next_short_id(
                                                        "gcard",
                                                    )),
                                                );
                                                if let Some(old_ref) = card_obj
                                                    .get("categoryId")
                                                    .and_then(Value::as_str)
                                                    .map(str::to_string)
                                                {
                                                    if let Some(new_ref) = cat_map.get(&old_ref) {
                                                        card_obj.insert(
                                                            "categoryId".to_string(),
                                                            Value::String(new_ref.clone()),
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else if rt == "suffixBuilder" {
                                    if let Some(examples) =
                                        b_obj.get_mut("examples").and_then(Value::as_array_mut)
                                    {
                                        for ex in examples {
                                            if let Some(e_obj) = ex.as_object_mut() {
                                                e_obj.insert(
                                                    "id".to_string(),
                                                    Value::String(CourseBundle::next_short_id(
                                                        "gex",
                                                    )),
                                                );
                                            }
                                        }
                                    }
                                } else if rt == "wordOrder" {
                                    if let Some(tokens) =
                                        b_obj.get_mut("tokens").and_then(Value::as_array_mut)
                                    {
                                        for tok in tokens {
                                            if let Some(t_obj) = tok.as_object_mut() {
                                                t_obj.insert(
                                                    "id".to_string(),
                                                    Value::String(CourseBundle::next_short_id(
                                                        "gtok",
                                                    )),
                                                );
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
        self.for_each_interaction(|item| {
            if let Some(rt) = item.get("runtimeType").and_then(Value::as_str) {
                out.push(rt.to_string());
            }
        });
        out
    }

    /// Collect all referenced word, expression, and grammar point IDs inside this lesson.
    /// Includes `readingPassage.wordFormMap` values and excludes synthetic `ankiHtmlCard.wordId`.
    pub fn collect_resource_refs(&self) -> ResourceRefs {
        let mut refs = ResourceRefs::default();
        collect_refs_in_map(&self.content, &mut refs);
        for val in self.extra.values() {
            collect_refs_in_value(val, &mut refs);
        }
        refs
    }

    /// Borrowed zero-clone check for whether any string leaf in `self.content` contains `needle`.
    pub fn content_contains_str(&self, needle: &str) -> bool {
        self.content.values().any(|v| value_contains_str(v, needle))
    }
}

/// Zero-allocation recursive search for a substring across JSON string leaves.
pub fn value_contains_str(val: &Value, needle: &str) -> bool {
    match val {
        Value::String(s) => s.contains(needle),
        Value::Array(arr) => arr.iter().any(|v| value_contains_str(v, needle)),
        Value::Object(map) => map.values().any(|v| value_contains_str(v, needle)),
        _ => false,
    }
}

impl Unit {
    /// Deep-clone a unit and all its lessons with fresh non-colliding IDs.
    /// Mirrors `lesson_content.py:clone_unit_with_fresh_ids`.
    pub fn clone_with_fresh_ids(&self, custom_name: Option<String>) -> Unit {
        Unit {
            id: CourseBundle::next_short_id("u"),
            name: custom_name.unwrap_or_else(|| self.name.clone()),
            description: self.description.clone(),
            prerequisite_unit_ids: Some(Vec::new()),
            lessons: self
                .lessons
                .iter()
                .map(|l| {
                    let mut cl = l.clone_with_fresh_ids(None);
                    cl.prerequisite_lesson_ids.clear();
                    cl
                })
                .collect(),
            extra: self.extra.clone(),
        }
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
                                            if it.get("id").and_then(Value::as_str) == Some(needle)
                                            {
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
                    if let Some(phases) = lesson
                        .content
                        .get("listeningPhases")
                        .and_then(Value::as_array)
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

fn collect_refs_in_map(map: &Map<String, Value>, refs: &mut ResourceRefs) {
    let mut is_anki_html = false;
    let mut pending_word_id: Option<&str> = None;

    for (key, val) in map {
        match key.as_str() {
            "runtimeType" => {
                if val.as_str() == Some("ankiHtmlCard") {
                    is_anki_html = true;
                }
            }
            "wordId" => {
                if let Some(id) = val.as_str() {
                    if !id.is_empty() {
                        pending_word_id = Some(id);
                    }
                }
            }
            "wordFormMap" => {
                if let Some(wfm) = val.as_object() {
                    for target in wfm.values() {
                        if let Some(id) = target.as_str() {
                            if !id.is_empty() {
                                refs.words.insert(id.to_string());
                            }
                        }
                    }
                }
            }
            "expressionId" => {
                if let Some(id) = val.as_str() {
                    if !id.is_empty() {
                        refs.expressions.insert(id.to_string());
                    }
                }
            }
            "grammarPointId" => {
                if let Some(id) = val.as_str() {
                    if !id.is_empty() {
                        refs.grammar_points.insert(id.to_string());
                    }
                }
            }
            "linkedWordIds" | "targetWordIds" => {
                if let Some(arr) = val.as_array() {
                    for v in arr {
                        if let Some(id) = v.as_str() {
                            if !id.is_empty() {
                                refs.words.insert(id.to_string());
                            }
                        }
                    }
                }
            }
            "linkedExpressionIds" | "targetExpressionIds" => {
                if let Some(arr) = val.as_array() {
                    for v in arr {
                        if let Some(id) = v.as_str() {
                            if !id.is_empty() {
                                refs.expressions.insert(id.to_string());
                            }
                        }
                    }
                }
            }
            "linkedGrammarPointIds" | "targetGrammarPointIds" => {
                if let Some(arr) = val.as_array() {
                    for v in arr {
                        if let Some(id) = v.as_str() {
                            if !id.is_empty() {
                                refs.grammar_points.insert(id.to_string());
                            }
                        }
                    }
                }
            }
            _ => {}
        }

        match val {
            Value::Object(child_map) => collect_refs_in_map(child_map, refs),
            Value::Array(arr) => {
                for child in arr {
                    collect_refs_in_value(child, refs);
                }
            }
            _ => {}
        }
    }

    if !is_anki_html {
        if let Some(id) = pending_word_id {
            refs.words.insert(id.to_string());
        }
    }
}

fn collect_refs_in_value(val: &Value, refs: &mut ResourceRefs) {
    match val {
        Value::Object(map) => collect_refs_in_map(map, refs),
        Value::Array(arr) => {
            for child in arr {
                collect_refs_in_value(child, refs);
            }
        }
        _ => {}
    }
}

fn map_references_resource(map: &Map<String, Value>, kind: ResourceKind, target_id: &str) -> bool {
    let mut is_anki_html = false;
    let mut matched_word_id = false;

    for (key, val) in map {
        match (kind, key.as_str()) {
            (ResourceKind::Vocab, "runtimeType") => {
                if val.as_str() == Some("ankiHtmlCard") {
                    is_anki_html = true;
                }
            }
            (ResourceKind::Vocab, "wordId") => {
                if val.as_str() == Some(target_id) {
                    matched_word_id = true;
                }
            }
            (ResourceKind::Vocab, "wordFormMap") => {
                if let Some(wfm) = val.as_object() {
                    if wfm.values().any(|t| t.as_str() == Some(target_id)) {
                        return true;
                    }
                }
            }
            (ResourceKind::Vocab, "linkedWordIds" | "targetWordIds") => {
                if let Some(arr) = val.as_array() {
                    if arr.iter().any(|v| v.as_str() == Some(target_id)) {
                        return true;
                    }
                }
            }
            (ResourceKind::Expression, "expressionId") => {
                if val.as_str() == Some(target_id) {
                    return true;
                }
            }
            (ResourceKind::Expression, "linkedExpressionIds" | "targetExpressionIds") => {
                if let Some(arr) = val.as_array() {
                    if arr.iter().any(|v| v.as_str() == Some(target_id)) {
                        return true;
                    }
                }
            }
            (ResourceKind::GrammarPoint, "grammarPointId") => {
                if val.as_str() == Some(target_id) {
                    return true;
                }
            }
            (ResourceKind::GrammarPoint, "linkedGrammarPointIds" | "targetGrammarPointIds") => {
                if let Some(arr) = val.as_array() {
                    if arr.iter().any(|v| v.as_str() == Some(target_id)) {
                        return true;
                    }
                }
            }
            _ => {}
        }

        match val {
            Value::Object(child_map) if map_references_resource(child_map, kind, target_id) => {
                return true;
            }
            Value::Array(arr)
                if arr
                    .iter()
                    .any(|child| value_references_resource(child, kind, target_id)) =>
            {
                return true;
            }
            _ => {}
        }
    }

    kind == ResourceKind::Vocab && !is_anki_html && matched_word_id
}

fn value_references_resource(val: &Value, kind: ResourceKind, target_id: &str) -> bool {
    match val {
        Value::Object(map) => map_references_resource(map, kind, target_id),
        Value::Array(arr) => arr
            .iter()
            .any(|child| value_references_resource(child, kind, target_id)),
        _ => false,
    }
}

fn lesson_references_resource(lesson: &Lesson, kind: ResourceKind, target_id: &str) -> bool {
    if target_id.is_empty() {
        return false;
    }
    map_references_resource(&lesson.content, kind, target_id)
        || lesson
            .extra
            .values()
            .any(|v| value_references_resource(v, kind, target_id))
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct VocabEntry {
    pub id: String,
    pub term: String,
    pub translation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pronunciation: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl<'de> Deserialize<'de> for VocabEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct VocabEntryVisitor;
        impl<'de> Visitor<'de> for VocabEntryVisitor {
            type Value = VocabEntry;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("struct VocabEntry")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut id: Option<String> = None;
                let mut term: Option<String> = None;
                let mut translation: Option<String> = None;
                let mut pronunciation: Option<Option<String>> = None;
                let mut tags: Option<Vec<String>> = None;
                let mut level: Option<Option<String>> = None;
                let mut extra = BTreeMap::new();

                while let Some(BorrowedKey(key)) = map.next_key::<BorrowedKey<'de>>()? {
                    match key.as_ref() {
                        "id" => {
                            if id.is_some() {
                                return Err(de::Error::duplicate_field("id"));
                            }
                            id = Some(map.next_value()?);
                        }
                        "term" => {
                            if term.is_some() {
                                return Err(de::Error::duplicate_field("term"));
                            }
                            term = Some(map.next_value()?);
                        }
                        "translation" => {
                            if translation.is_some() {
                                return Err(de::Error::duplicate_field("translation"));
                            }
                            translation = Some(map.next_value()?);
                        }
                        "pronunciation" => {
                            if pronunciation.is_some() {
                                return Err(de::Error::duplicate_field("pronunciation"));
                            }
                            pronunciation = Some(map.next_value()?);
                        }
                        "tags" => {
                            if tags.is_some() {
                                return Err(de::Error::duplicate_field("tags"));
                            }
                            tags = Some(map.next_value()?);
                        }
                        "level" => {
                            if level.is_some() {
                                return Err(de::Error::duplicate_field("level"));
                            }
                            level = Some(map.next_value()?);
                        }
                        _ => {
                            extra.insert(key.into_owned(), map.next_value()?);
                        }
                    }
                }

                Ok(VocabEntry {
                    id: id.ok_or_else(|| de::Error::missing_field("id"))?,
                    term: term.unwrap_or_default(),
                    translation: translation.unwrap_or_default(),
                    pronunciation: pronunciation.flatten(),
                    tags: tags.unwrap_or_default(),
                    level: level.flatten(),
                    extra,
                })
            }
        }
        deserializer.deserialize_map(VocabEntryVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct ExpressionEntry {
    pub id: String,
    pub term: String,
    pub translation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pronunciation: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl<'de> Deserialize<'de> for ExpressionEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ExpressionEntryVisitor;
        impl<'de> Visitor<'de> for ExpressionEntryVisitor {
            type Value = ExpressionEntry;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("struct ExpressionEntry")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut id: Option<String> = None;
                let mut term: Option<String> = None;
                let mut translation: Option<String> = None;
                let mut pronunciation: Option<Option<String>> = None;
                let mut tags: Option<Vec<String>> = None;
                let mut level: Option<Option<String>> = None;
                let mut extra = BTreeMap::new();

                while let Some(BorrowedKey(key)) = map.next_key::<BorrowedKey<'de>>()? {
                    match key.as_ref() {
                        "id" => {
                            if id.is_some() {
                                return Err(de::Error::duplicate_field("id"));
                            }
                            id = Some(map.next_value()?);
                        }
                        "term" => {
                            if term.is_some() {
                                return Err(de::Error::duplicate_field("term"));
                            }
                            term = Some(map.next_value()?);
                        }
                        "translation" => {
                            if translation.is_some() {
                                return Err(de::Error::duplicate_field("translation"));
                            }
                            translation = Some(map.next_value()?);
                        }
                        "pronunciation" => {
                            if pronunciation.is_some() {
                                return Err(de::Error::duplicate_field("pronunciation"));
                            }
                            pronunciation = Some(map.next_value()?);
                        }
                        "tags" => {
                            if tags.is_some() {
                                return Err(de::Error::duplicate_field("tags"));
                            }
                            tags = Some(map.next_value()?);
                        }
                        "level" => {
                            if level.is_some() {
                                return Err(de::Error::duplicate_field("level"));
                            }
                            level = Some(map.next_value()?);
                        }
                        _ => {
                            extra.insert(key.into_owned(), map.next_value()?);
                        }
                    }
                }

                Ok(ExpressionEntry {
                    id: id.ok_or_else(|| de::Error::missing_field("id"))?,
                    term: term.unwrap_or_default(),
                    translation: translation.unwrap_or_default(),
                    pronunciation: pronunciation.flatten(),
                    tags: tags.unwrap_or_default(),
                    level: level.flatten(),
                    extra,
                })
            }
        }
        deserializer.deserialize_map(ExpressionEntryVisitor)
    }
}

/// Canonical grammar point matching `lib/domain/course/grammar_point.dart`.
/// Uses `explanation` as the canonical key (with read-only alias `"summary"` for legacy drafts).
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct GrammarPoint {
    pub id: String,
    pub title: String,
    pub explanation: String,
    #[serde(rename = "exampleExpressionIds", skip_serializing_if = "Vec::is_empty")]
    pub example_expression_ids: Vec<String>,
    #[serde(rename = "exampleSentenceIds", skip_serializing_if = "Vec::is_empty")]
    pub example_sentence_ids: Vec<String>,
    #[serde(rename = "practiceItems", skip_serializing_if = "Vec::is_empty")]
    pub practice_items: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl<'de> Deserialize<'de> for GrammarPoint {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct GrammarPointVisitor;
        impl<'de> Visitor<'de> for GrammarPointVisitor {
            type Value = GrammarPoint;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("struct GrammarPoint")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut id: Option<String> = None;
                let mut title: Option<String> = None;
                let mut explanation: Option<String> = None;
                let mut example_expression_ids: Option<Vec<String>> = None;
                let mut example_sentence_ids: Option<Vec<String>> = None;
                let mut practice_items: Option<Vec<Value>> = None;
                let mut level: Option<Option<String>> = None;
                let mut extra = BTreeMap::new();

                while let Some(BorrowedKey(key)) = map.next_key::<BorrowedKey<'de>>()? {
                    match key.as_ref() {
                        "id" => {
                            if id.is_some() {
                                return Err(de::Error::duplicate_field("id"));
                            }
                            id = Some(map.next_value()?);
                        }
                        "title" => {
                            if title.is_some() {
                                return Err(de::Error::duplicate_field("title"));
                            }
                            title = Some(map.next_value()?);
                        }
                        "explanation" | "summary" => {
                            if explanation.is_some() {
                                return Err(de::Error::duplicate_field("explanation"));
                            }
                            explanation = Some(map.next_value()?);
                        }
                        "exampleExpressionIds" => {
                            if example_expression_ids.is_some() {
                                return Err(de::Error::duplicate_field("exampleExpressionIds"));
                            }
                            example_expression_ids = Some(map.next_value()?);
                        }
                        "exampleSentenceIds" => {
                            if example_sentence_ids.is_some() {
                                return Err(de::Error::duplicate_field("exampleSentenceIds"));
                            }
                            example_sentence_ids = Some(map.next_value()?);
                        }
                        "practiceItems" => {
                            if practice_items.is_some() {
                                return Err(de::Error::duplicate_field("practiceItems"));
                            }
                            practice_items = Some(map.next_value()?);
                        }
                        "level" => {
                            if level.is_some() {
                                return Err(de::Error::duplicate_field("level"));
                            }
                            level = Some(map.next_value()?);
                        }
                        _ => {
                            extra.insert(key.into_owned(), map.next_value()?);
                        }
                    }
                }

                Ok(GrammarPoint {
                    id: id.ok_or_else(|| de::Error::missing_field("id"))?,
                    title: title.unwrap_or_default(),
                    explanation: explanation.unwrap_or_default(),
                    example_expression_ids: example_expression_ids.unwrap_or_default(),
                    example_sentence_ids: example_sentence_ids.unwrap_or_default(),
                    practice_items: practice_items.unwrap_or_default(),
                    level: level.flatten(),
                    extra,
                })
            }
        }
        deserializer.deserialize_map(GrammarPointVisitor)
    }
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
        let mut buf = [0u8; 32];
        let hex = Uuid::new_v4().simple().encode_lower(&mut buf);
        let mut out = String::with_capacity(prefix.len() + 1 + 8);
        out.push_str(prefix);
        out.push('-');
        out.push_str(&hex[..8]);
        out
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
                    if lesson_references_resource(lesson, kind, id) {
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
