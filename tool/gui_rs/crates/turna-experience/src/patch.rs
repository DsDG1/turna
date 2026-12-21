//! Reversible Patch Protocol, Transaction Snapshots & Node-Level ConflictGuard.
//!
//! Mirrors `retired-python-gui/src/backend/experience/{patch.py, transaction.py, conflict_guard.py}`.

use std::collections::{BTreeMap, HashMap};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use turna_course_core::{CourseBundle, CourseStore, Lesson, Section};

/// Zero-allocation `std::io::Write` adapter streaming serialized bytes directly into SHA-256.
struct Sha256Writer(Sha256);

impl std::io::Write for Sha256Writer {
    #[inline]
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }

    #[inline]
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Compute a deterministic SHA-256 fingerprint of a `CourseBundle` without allocating a JSON buffer.
pub fn compute_bundle_fingerprint(bundle: &CourseBundle) -> String {
    hash_serializable(&(
        &bundle.index,
        &bundle.sections,
        &bundle.vocab,
        &bundle.expressions,
        &bundle.grammar_points,
    ))
}

/// Compute a deterministic SHA-256 fingerprint of a specific Section, Unit, or Lesson node.
pub fn compute_node_fingerprint(bundle: &CourseBundle, node_id: &str) -> Option<String> {
    for sec in &bundle.sections {
        if sec.id == node_id {
            return Some(hash_serializable(sec));
        }
        for unit in &sec.units {
            if unit.id == node_id {
                return Some(hash_serializable(unit));
            }
            for lesson in &unit.lessons {
                if lesson.id == node_id {
                    return Some(hash_serializable(lesson));
                }
            }
        }
    }
    None
}

fn hash_serializable<T: Serialize>(v: &T) -> String {
    let mut writer = Sha256Writer(Sha256::new());
    if serde_json::to_writer(&mut writer, v).is_err() {
        return format!("{:x}", Sha256::digest([]));
    }
    format!("{:x}", writer.0.finalize())
}

/// Reversible patch units for Experience OS mutations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CoursePatch {
    /// Update a scalar string or typed JSON field (arrays/bools/numbers/objects)
    /// on a vocab/expression/grammar/section/unit/lesson node. Never mutates `id`.
    FieldPatch {
        target_kind: String,
        target_id: String,
        field: String,
        before: Value,
        after: Value,
    },
    /// Replace a single item inside a lesson's item containers (`stages`/`subLessons`/`listeningPhases`).
    /// Locates by immutable `item_id` first when provided, falling back to `item_index`,
    /// and strictly preserves the existing item `id`.
    ItemPatch {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        item_index: usize,
        #[serde(default)]
        item_id: Option<String>,
        before: Value,
        after: Value,
    },
    /// Replace a full `Lesson` in place while enforcing immutable `lesson_id`.
    LessonPatch {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        before: Lesson,
        after: Lesson,
    },
    /// Replace a full `Section` in place while enforcing immutable `section_id`.
    SectionPatch {
        section_id: String,
        before: Section,
        after: Section,
    },
    /// Atomic batch of patches applied in order (and reverted in reverse order).
    BatchPatch {
        label: String,
        patches: Vec<CoursePatch>,
    },
}

impl CoursePatch {
    pub fn apply(&self, bundle: &mut CourseBundle) -> Result<usize, String> {
        match self {
            CoursePatch::BatchPatch { patches, .. } => {
                if patches.is_empty() {
                    return Ok(0);
                }
                if patches.len() == 1 {
                    return patches[0]
                        .apply(bundle)
                        .map_err(|e| format!("批补丁应用失败并已整体回滚: {e}"));
                }
                let snapshot = bundle.clone();
                match self.apply_without_rollback_clone(bundle) {
                    Ok(total) => Ok(total),
                    Err(e) => {
                        *bundle = snapshot;
                        Err(e)
                    }
                }
            }
            _ => self.apply_without_rollback_clone(bundle),
        }
    }

    /// Apply patch directly onto a staging bundle without taking an internal rollback clone
    /// (used when the caller already operates on a disposable `candidate` clone).
    pub(crate) fn apply_without_rollback_clone(
        &self,
        bundle: &mut CourseBundle,
    ) -> Result<usize, String> {
        match self {
            CoursePatch::FieldPatch {
                target_kind,
                target_id,
                field,
                after,
                ..
            } => apply_field(bundle, target_kind, target_id, field, after),
            CoursePatch::ItemPatch {
                section_id,
                unit_id,
                lesson_id,
                item_index,
                item_id,
                after,
                ..
            } => apply_item(
                bundle,
                section_id,
                unit_id,
                lesson_id,
                item_id.as_deref(),
                *item_index,
                after,
            ),
            CoursePatch::LessonPatch {
                section_id,
                unit_id,
                lesson_id,
                after,
                ..
            } => {
                let lesson = find_lesson_mut(bundle, section_id, unit_id, lesson_id)
                    .ok_or_else(|| format!("未找到课时 {lesson_id}"))?;
                let mut replacement = after.clone();
                // Immutable ID invariant: never let a LessonPatch rename or clear lesson.id.
                replacement.id = lesson_id.clone();
                *lesson = replacement;
                Ok(1)
            }
            CoursePatch::SectionPatch {
                section_id, after, ..
            } => {
                let sec = bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == *section_id)
                    .ok_or_else(|| format!("未找到章节 {section_id}"))?;
                let mut replacement = after.clone();
                // Immutable ID invariant: never let a SectionPatch rename or clear section.id.
                replacement.id = section_id.clone();
                *sec = replacement;
                Ok(1)
            }
            CoursePatch::BatchPatch { patches, .. } => {
                let mut total = 0usize;
                for p in patches {
                    match p.apply_without_rollback_clone(bundle) {
                        Ok(n) => total += n,
                        Err(e) => return Err(format!("批补丁应用失败并已整体回滚: {e}")),
                    }
                }
                Ok(total)
            }
        }
    }

    pub fn revert(&self, bundle: &mut CourseBundle) -> Result<usize, String> {
        match self {
            CoursePatch::FieldPatch {
                target_kind,
                target_id,
                field,
                before,
                ..
            } => apply_field(bundle, target_kind, target_id, field, before),
            CoursePatch::ItemPatch {
                section_id,
                unit_id,
                lesson_id,
                item_index,
                item_id,
                before,
                ..
            } => apply_item(
                bundle,
                section_id,
                unit_id,
                lesson_id,
                item_id.as_deref(),
                *item_index,
                before,
            ),
            CoursePatch::LessonPatch {
                section_id,
                unit_id,
                lesson_id,
                before,
                ..
            } => {
                let lesson = find_lesson_mut(bundle, section_id, unit_id, lesson_id)
                    .ok_or_else(|| format!("未找到课时 {lesson_id}"))?;
                let mut restored = before.clone();
                restored.id = lesson_id.clone();
                *lesson = restored;
                Ok(1)
            }
            CoursePatch::SectionPatch {
                section_id, before, ..
            } => {
                let sec = bundle
                    .sections
                    .iter_mut()
                    .find(|s| s.id == *section_id)
                    .ok_or_else(|| format!("未找到章节 {section_id}"))?;
                let mut restored = before.clone();
                restored.id = section_id.clone();
                *sec = restored;
                Ok(1)
            }
            CoursePatch::BatchPatch { patches, .. } => {
                let mut total = 0usize;
                for p in patches.iter().rev() {
                    total += p.revert(bundle)?;
                }
                Ok(total)
            }
        }
    }

    /// Compact one-line summary for PreviewHost / Timeline display.
    pub fn summary(&self) -> String {
        match self {
            CoursePatch::FieldPatch {
                target_kind,
                target_id,
                field,
                before,
                after,
            } => format!(
                "{target_kind}:{target_id}.{field}: {} → {}",
                short_value(before, 60),
                short_value(after, 60)
            ),
            CoursePatch::ItemPatch {
                lesson_id,
                item_index,
                item_id,
                before,
                after,
                ..
            } => {
                let label = item_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("{lesson_id}#{}", item_index + 1));
                format!(
                    "题目 {label}: {} → {}",
                    item_preview_label(before),
                    item_preview_label(after)
                )
            }
            CoursePatch::LessonPatch {
                lesson_id,
                before,
                after,
                ..
            } => format!(
                "课时 {lesson_id}: {} → {}",
                short_str(&before.name, 40),
                short_str(&after.name, 40)
            ),
            CoursePatch::SectionPatch {
                section_id,
                before,
                after,
            } => format!(
                "节 {section_id}: {} → {}",
                short_str(&before.name, 40),
                short_str(&after.name, 40)
            ),
            CoursePatch::BatchPatch { label, patches } => {
                if patches.is_empty() {
                    format!("{label}（空）")
                } else if patches.len() == 1 {
                    format!("{label}: {}", patches[0].summary())
                } else {
                    format!("{label}（{} 项）: {} …", patches.len(), patches[0].summary())
                }
            }
        }
    }
}

/// Build per-field `field: old → new` diff lines for a `CoursePatch` (mirrors `patch.py:field_diff_lines`).
pub fn field_diff_lines(patch: &CoursePatch) -> Vec<String> {
    match patch {
        CoursePatch::FieldPatch {
            field,
            before,
            after,
            ..
        } => vec![format!(
            "{field}: {} → {}",
            short_value(before, 80),
            short_value(after, 80)
        )],
        CoursePatch::ItemPatch { before, after, .. } => {
            let mut lines = Vec::new();
            let old_map = before.as_object();
            let new_map = after.as_object();
            let mut keys: Vec<String> = Vec::new();
            if let Some(m) = old_map {
                for k in m.keys() {
                    if k != "id" && !keys.contains(k) {
                        keys.push(k.clone());
                    }
                }
            }
            if let Some(m) = new_map {
                for k in m.keys() {
                    if k != "id" && !keys.contains(k) {
                        keys.push(k.clone());
                    }
                }
            }
            for k in keys {
                let ov = old_map.and_then(|m| m.get(&k)).unwrap_or(&Value::Null);
                let nv = new_map.and_then(|m| m.get(&k)).unwrap_or(&Value::Null);
                if ov != nv {
                    lines.push(format!(
                        "{k}: {} → {}",
                        short_value(ov, 80),
                        short_value(nv, 80)
                    ));
                }
            }
            lines
        }
        CoursePatch::LessonPatch {
            lesson_id,
            before,
            after,
            ..
        } => {
            let mut lines = Vec::new();
            if before.name != after.name {
                lines.push(format!(
                    "lesson:{lesson_id}.name: {} → {}",
                    short_str(&before.name, 60),
                    short_str(&after.name, 60)
                ));
            }
            if before.description != after.description {
                lines.push(format!(
                    "lesson:{lesson_id}.description: {} → {}",
                    short_str(&before.description, 60),
                    short_str(&after.description, 60)
                ));
            }
            if before.template != after.template {
                lines.push(format!(
                    "lesson:{lesson_id}.template: {} → {}",
                    before.template.as_deref().unwrap_or("∅"),
                    after.template.as_deref().unwrap_or("∅")
                ));
            }
            if before.prerequisite_lesson_ids != after.prerequisite_lesson_ids {
                lines.push(format!(
                    "lesson:{lesson_id}.prerequisiteLessonIds: {:?} → {:?}",
                    before.prerequisite_lesson_ids, after.prerequisite_lesson_ids
                ));
            }
            if before.content != after.content {
                lines.push(format!(
                    "lesson:{lesson_id}.content: {} 题 → {} 题",
                    before.item_count(),
                    after.item_count()
                ));
            }
            lines
        }
        CoursePatch::SectionPatch {
            section_id,
            before,
            after,
        } => {
            let mut lines = Vec::new();
            if before.name != after.name {
                lines.push(format!(
                    "section:{section_id}.name: {} → {}",
                    short_str(&before.name, 60),
                    short_str(&after.name, 60)
                ));
            }
            if before.description != after.description {
                lines.push(format!(
                    "section:{section_id}.description: {} → {}",
                    short_str(&before.description, 60),
                    short_str(&after.description, 60)
                ));
            }
            if before.level != after.level {
                lines.push(format!(
                    "section:{section_id}.level: {} → {}",
                    before.level.as_deref().unwrap_or("∅"),
                    after.level.as_deref().unwrap_or("∅")
                ));
            }
            for lp in lesson_patches_from_section_diff(before, after) {
                lines.extend(field_diff_lines(&lp));
            }
            lines
        }
        CoursePatch::BatchPatch { patches, .. } => {
            patches.iter().flat_map(field_diff_lines).collect()
        }
    }
}

/// Extract per-lesson `CoursePatch::LessonPatch` entries for all lessons that changed between
/// `before` and `after`, aligned by immutable `lesson.id` (mirrors `patch.py:lesson_patches_from_section_diff`).
pub fn lesson_patches_from_section_diff(before: &Section, after: &Section) -> Vec<CoursePatch> {
    let mut after_map: HashMap<&str, &Lesson> = HashMap::new();
    for u in &after.units {
        for l in &u.lessons {
            if !l.id.trim().is_empty() {
                after_map.insert(l.id.as_str(), l);
            }
        }
    }
    let mut out = Vec::new();
    for u in &before.units {
        for old_l in &u.lessons {
            if old_l.id.trim().is_empty() {
                continue;
            }
            if let Some(&new_l) = after_map.get(old_l.id.as_str()) {
                if old_l != new_l {
                    let mut clean_new = new_l.clone();
                    clean_new.id = old_l.id.clone();
                    out.push(CoursePatch::LessonPatch {
                        section_id: before.id.clone(),
                        unit_id: u.id.clone(),
                        lesson_id: old_l.id.clone(),
                        before: old_l.clone(),
                        after: clean_new,
                    });
                }
            }
        }
    }
    out
}

fn short_str(s: &str, limit: usize) -> String {
    let clean = s.replace('\n', " ");
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return "∅".to_string();
    }
    if trimmed.chars().count() > limit {
        let head: String = trimmed.chars().take(limit.saturating_sub(1)).collect();
        format!("{head}…")
    } else {
        trimmed.to_string()
    }
}

fn short_value(val: &Value, limit: usize) -> String {
    match val {
        Value::Null => "∅".to_string(),
        Value::String(s) => short_str(s, limit),
        other => short_str(&other.to_string(), limit),
    }
}

fn item_preview_label(item: &Value) -> String {
    for key in ["prompt", "sentence", "text", "question", "targetText"] {
        if let Some(s) = item.get(key).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return short_str(s, 50);
            }
        }
    }
    item.get("runtimeType")
        .or_else(|| item.get("id"))
        .and_then(Value::as_str)
        .map(|s| short_str(s, 40))
        .unwrap_or_else(|| "?".to_string())
}

fn find_lesson_mut<'a>(
    bundle: &'a mut CourseBundle,
    section_id: &str,
    unit_id: &str,
    lesson_id: &str,
) -> Option<&'a mut Lesson> {
    bundle
        .sections
        .iter_mut()
        .find(|s| s.id == section_id)
        .and_then(|s| s.units.iter_mut().find(|u| u.id == unit_id))
        .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lesson_id))
}

fn value_to_string(val: &Value) -> Result<String, String> {
    match val {
        Value::String(s) => Ok(s.clone()),
        Value::Null => Ok(String::new()),
        other => Err(format!("期望字符串字段值，收到 {other}")),
    }
}

fn value_to_opt_string(val: &Value) -> Result<Option<String>, String> {
    match val {
        Value::Null => Ok(None),
        Value::String(s) => {
            if s.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(s.clone()))
            }
        }
        other => Err(format!("期望可选字符串字段值，收到 {other}")),
    }
}

fn value_to_string_vec(val: &Value) -> Result<Vec<String>, String> {
    match val {
        Value::Null => Ok(Vec::new()),
        Value::Array(arr) => arr
            .iter()
            .map(|el| {
                el.as_str()
                    .map(ToString::to_string)
                    .ok_or_else(|| format!("期望字符串数组元素，收到 {el}"))
            })
            .collect(),
        other => Err(format!("期望字符串数组字段值，收到 {other}")),
    }
}

fn apply_extra_value(extra: &mut BTreeMap<String, Value>, field: &str, val: &Value) {
    if val.is_null() {
        extra.remove(field);
    } else {
        extra.insert(field.to_string(), val.clone());
    }
}

fn apply_field(
    bundle: &mut CourseBundle,
    target_kind: &str,
    target_id: &str,
    field: &str,
    val: &Value,
) -> Result<usize, String> {
    if field == "id" {
        return Err("id 字段不可修改".to_string());
    }
    match target_kind {
        "vocab" => {
            let v = bundle
                .vocab
                .iter_mut()
                .find(|v| v.id == target_id)
                .ok_or_else(|| format!("未找到词条 {target_id}"))?;
            match field {
                "term" => v.term = value_to_string(val)?,
                "translation" => v.translation = value_to_string(val)?,
                "pronunciation" => v.pronunciation = value_to_opt_string(val)?,
                "level" => v.level = value_to_opt_string(val)?,
                "tags" => v.tags = value_to_string_vec(val)?,
                "pos" => {
                    if val.is_null()
                        || val.as_str().is_some_and(|s| s.trim().is_empty())
                    {
                        v.extra.remove("pos");
                    } else {
                        v.extra.insert("pos".to_string(), val.clone());
                    }
                }
                _ => apply_extra_value(&mut v.extra, field, val),
            }
            Ok(1)
        }
        "expression" | "expressions" => {
            let e = bundle
                .expressions
                .iter_mut()
                .find(|e| e.id == target_id)
                .ok_or_else(|| format!("未找到表达 {target_id}"))?;
            match field {
                "term" => e.term = value_to_string(val)?,
                "translation" => e.translation = value_to_string(val)?,
                "pronunciation" => e.pronunciation = value_to_opt_string(val)?,
                "level" => e.level = value_to_opt_string(val)?,
                "tags" => e.tags = value_to_string_vec(val)?,
                _ => apply_extra_value(&mut e.extra, field, val),
            }
            Ok(1)
        }
        "grammar" | "grammar_point" => {
            let g = bundle
                .grammar_points
                .iter_mut()
                .find(|g| g.id == target_id)
                .ok_or_else(|| format!("未找到语法点 {target_id}"))?;
            match field {
                "title" => g.title = value_to_string(val)?,
                "explanation" => g.explanation = value_to_string(val)?,
                "level" => g.level = value_to_opt_string(val)?,
                "exampleExpressionIds" => g.example_expression_ids = value_to_string_vec(val)?,
                "exampleSentenceIds" => g.example_sentence_ids = value_to_string_vec(val)?,
                "practiceItems" => match val {
                    Value::Null => g.practice_items.clear(),
                    Value::Array(arr) => g.practice_items = arr.clone(),
                    other => return Err(format!("期望 practiceItems 数组，收到 {other}")),
                },
                _ => apply_extra_value(&mut g.extra, field, val),
            }
            Ok(1)
        }
        "section" => {
            let sec = bundle
                .sections
                .iter_mut()
                .find(|s| s.id == target_id)
                .ok_or_else(|| format!("未找到章节 {target_id}"))?;
            match field {
                "name" => sec.name = value_to_string(val)?,
                "description" => sec.description = value_to_string(val)?,
                "level" => sec.level = value_to_opt_string(val)?,
                "prerequisiteSectionIds" => {
                    sec.prerequisite_section_ids = if val.is_null() {
                        None
                    } else {
                        Some(value_to_string_vec(val)?)
                    };
                }
                _ => apply_extra_value(&mut sec.extra, field, val),
            }
            Ok(1)
        }
        "unit" => {
            let unit = bundle
                .sections
                .iter_mut()
                .flat_map(|s| s.units.iter_mut())
                .find(|u| u.id == target_id)
                .ok_or_else(|| format!("未找到单元 {target_id}"))?;
            match field {
                "name" => unit.name = value_to_string(val)?,
                "description" => unit.description = value_to_string(val)?,
                "prerequisiteUnitIds" => {
                    unit.prerequisite_unit_ids = if val.is_null() {
                        None
                    } else {
                        Some(value_to_string_vec(val)?)
                    };
                }
                _ => apply_extra_value(&mut unit.extra, field, val),
            }
            Ok(1)
        }
        "lesson" => {
            let lesson = bundle
                .sections
                .iter_mut()
                .flat_map(|s| s.units.iter_mut())
                .flat_map(|u| u.lessons.iter_mut())
                .find(|l| l.id == target_id)
                .ok_or_else(|| format!("未找到课时 {target_id}"))?;
            match field {
                "name" => lesson.name = value_to_string(val)?,
                "description" => lesson.description = value_to_string(val)?,
                "type" | "lessonType" => lesson.lesson_type = value_to_opt_string(val)?,
                "template" => lesson.template = value_to_opt_string(val)?,
                "prerequisiteLessonIds" => {
                    lesson.prerequisite_lesson_ids = value_to_string_vec(val)?;
                }
                "content" => match val {
                    Value::Object(map) => lesson.content = map.clone(),
                    Value::Null => lesson.content.clear(),
                    other => return Err(format!("期望 lesson.content 对象，收到 {other}")),
                },
                "linkedGrammarPointIds" => {
                    if val.is_null() {
                        lesson.content.remove("linkedGrammarPointIds");
                    } else {
                        lesson
                            .content
                            .insert("linkedGrammarPointIds".to_string(), val.clone());
                    }
                }
                _ => {
                    if let Some(sub) = field.strip_prefix("content.") {
                        if val.is_null() {
                            lesson.content.remove(sub);
                        } else {
                            lesson.content.insert(sub.to_string(), val.clone());
                        }
                    } else if lesson.content.contains_key(field) {
                        if val.is_null() {
                            lesson.content.remove(field);
                        } else {
                            lesson.content.insert(field.to_string(), val.clone());
                        }
                    } else {
                        apply_extra_value(&mut lesson.extra, field, val);
                    }
                }
            }
            Ok(1)
        }
        _ => Err(format!("未知补丁目标类型: {target_kind}")),
    }
}

fn replace_item_preserving_id(slot: &mut Value, val: &Value, explicit_id: Option<&str>) {
    let existing_id = slot
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            explicit_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        });
    let mut replacement = val.clone();
    if let (Some(obj), Some(eid)) = (replacement.as_object_mut(), existing_id) {
        obj.insert("id".to_string(), Value::String(eid));
    }
    *slot = replacement;
}

fn visit_lesson_items_mut<F>(lesson: &mut Lesson, mut f: F) -> bool
where
    F: FnMut(usize, &mut Value) -> bool,
{
    let mut cur = 0usize;
    for key in ["stages", "subLessons", "listeningPhases"] {
        if let Some(arr) = lesson.content.get_mut(key).and_then(Value::as_array_mut) {
            for container in arr {
                if let Some(items) = container.get_mut("items").and_then(Value::as_array_mut) {
                    for slot in items.iter_mut() {
                        if f(cur, slot) {
                            return true;
                        }
                        cur += 1;
                    }
                }
                if let Some(stages) = container.get_mut("stages").and_then(Value::as_array_mut) {
                    for st in stages {
                        if let Some(items) = st.get_mut("items").and_then(Value::as_array_mut) {
                            for slot in items.iter_mut() {
                                if f(cur, slot) {
                                    return true;
                                }
                                cur += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    for key in ["items", "questions"] {
        if let Some(items) = lesson.content.get_mut(key).and_then(Value::as_array_mut) {
            for slot in items.iter_mut() {
                if f(cur, slot) {
                    return true;
                }
                cur += 1;
            }
        }
    }
    false
}

fn apply_item(
    bundle: &mut CourseBundle,
    section_id: &str,
    unit_id: &str,
    lesson_id: &str,
    item_id: Option<&str>,
    item_index: usize,
    val: &Value,
) -> Result<usize, String> {
    let lesson = find_lesson_mut(bundle, section_id, unit_id, lesson_id)
        .ok_or_else(|| format!("未找到课时 {lesson_id}"))?;

    // 1. Prefer immutable `item_id` match first
    if let Some(iid) = item_id.map(str::trim).filter(|s| !s.is_empty()) {
        let matched = visit_lesson_items_mut(lesson, |_, slot| {
            if slot.get("id").and_then(Value::as_str) == Some(iid) {
                replace_item_preserving_id(slot, val, Some(iid));
                true
            } else {
                false
            }
        });
        if matched {
            return Ok(1);
        }
    }

    // 2. Fallback to flattened `item_index`, still enforcing immutable ID preservation
    let matched = visit_lesson_items_mut(lesson, |idx, slot| {
        if idx == item_index {
            replace_item_preserving_id(slot, val, item_id);
            true
        } else {
            false
        }
    });
    if matched {
        Ok(1)
    } else {
        Err(format!("课时 {lesson_id} 中未找到第 {} 题", item_index + 1))
    }
}

/// Pre/post transaction snapshot guaranteeing rollback integrity.
#[derive(Debug, Clone)]
pub struct TransactionSnapshot {
    pub bundle_before: CourseBundle,
    pub fingerprint_before: String,
    pub label: String,
    pub created_at: String,
}

impl TransactionSnapshot {
    pub fn capture(bundle: &CourseBundle, label: impl Into<String>) -> Self {
        Self {
            bundle_before: bundle.clone(),
            fingerprint_before: compute_bundle_fingerprint(bundle),
            label: label.into(),
            created_at: Utc::now().to_rfc3339(),
        }
    }

    pub fn verify_precondition(&self, current: &CourseBundle) -> Result<(), String> {
        let now = compute_bundle_fingerprint(current);
        if now != self.fingerprint_before {
            return Err(format!(
                "事务「{}」检测到并发变更（内容指纹已变），已阻止覆盖以防丢失编辑",
                self.label
            ));
        }
        Ok(())
    }

    pub fn apply_patch_atomic(
        &self,
        store: &mut CourseStore,
        patch: &CoursePatch,
    ) -> Result<usize, String> {
        self.verify_precondition(&store.bundle)?;
        let mut candidate = store.bundle.clone();
        let changed = patch.apply_without_rollback_clone(&mut candidate)?;
        if changed > 0 {
            store.push_undo();
            store.bundle = candidate;
        }
        Ok(changed)
    }

    pub fn rollback(&self, store: &mut CourseStore) {
        store.bundle = self.bundle_before.clone();
    }
}

/// Node-level concurrent write lock & fingerprint conflict guard.
#[derive(Debug, Clone, Default)]
pub struct ConflictGuard {
    locks: HashMap<String, (String, String)>,
}

impl ConflictGuard {
    /// Acquire a write guard for `node_id` (or `"__bundle__"` for whole-course).
    pub fn acquire(
        &mut self,
        node_id: &str,
        owner: &str,
        bundle: &CourseBundle,
    ) -> Result<(), String> {
        if let Some((existing_owner, _)) = self.locks.get(node_id) {
            if existing_owner != owner {
                return Err(format!(
                    "节点 `{node_id}` 正被任务 `{existing_owner}` 占用，请等待完成或取消后再操作"
                ));
            }
        }
        let fp = if node_id == "__bundle__" {
            compute_bundle_fingerprint(bundle)
        } else {
            compute_node_fingerprint(bundle, node_id)
                .unwrap_or_else(|| compute_bundle_fingerprint(bundle))
        };
        self.locks
            .insert(node_id.to_string(), (owner.to_string(), fp));
        Ok(())
    }

    pub fn verify_unchanged(&self, node_id: &str, bundle: &CourseBundle) -> Result<(), String> {
        let Some((_, expected_fp)) = self.locks.get(node_id) else {
            return Ok(());
        };
        let actual_fp = if node_id == "__bundle__" {
            compute_bundle_fingerprint(bundle)
        } else {
            compute_node_fingerprint(bundle, node_id)
                .unwrap_or_else(|| compute_bundle_fingerprint(bundle))
        };
        if &actual_fp != expected_fp {
            return Err(format!(
                "并发冲突：节点 `{node_id}` 在后台预演期间已被手动修改，请重新预演后再合并"
            ));
        }
        Ok(())
    }

    pub fn release(&mut self, node_id: &str, owner: &str) {
        if self
            .locks
            .get(node_id)
            .is_some_and(|(o, _)| o == owner)
        {
            self.locks.remove(node_id);
        }
    }

    pub fn release_all_for(&mut self, owner: &str) {
        self.locks.retain(|_, (o, _)| o != owner);
    }

    pub fn locked_nodes(&self) -> Vec<(String, String)> {
        self.locks
            .iter()
            .map(|(n, (o, _))| (n.clone(), o.clone()))
            .collect()
    }
}
