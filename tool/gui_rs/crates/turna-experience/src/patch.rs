//! Reversible Patch Protocol, Transaction Snapshots & Node-Level ConflictGuard.
//!
//! Mirrors `tool/gui/src/backend/experience/{patch.py, transaction.py, conflict_guard.py}`.

use std::collections::HashMap;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use turna_course_core::{CourseBundle, CourseStore, Lesson, Section};

/// Compute a deterministic SHA-256 fingerprint of a `CourseBundle`.
pub fn compute_bundle_fingerprint(bundle: &CourseBundle) -> String {
    let raw = serde_json::to_vec(&(
        &bundle.index,
        &bundle.sections,
        &bundle.vocab,
        &bundle.expressions,
        &bundle.grammar_points,
    ))
    .unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(&raw);
    format!("{:x}", hasher.finalize())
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
    let raw = serde_json::to_vec(v).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(&raw);
    format!("{:x}", hasher.finalize())
}

/// Reversible patch units for Experience OS mutations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CoursePatch {
    /// Update a scalar string/JSON field on a vocab/expression/grammar/section/unit/lesson node.
    FieldPatch {
        target_kind: String,
        target_id: String,
        field: String,
        before: Value,
        after: Value,
    },
    /// Replace a single item inside a lesson's flattened item containers (`stages`/`subLessons`/`listeningPhases`).
    ItemPatch {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        item_index: usize,
        before: Value,
        after: Value,
    },
    /// Replace a full `Lesson` in place.
    LessonPatch {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        before: Lesson,
        after: Lesson,
    },
    /// Replace a full `Section` in place.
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
                after,
                ..
            } => apply_item(bundle, section_id, unit_id, lesson_id, *item_index, after),
            CoursePatch::LessonPatch {
                section_id,
                unit_id,
                lesson_id,
                after,
                ..
            } => {
                let lesson = find_lesson_mut(bundle, section_id, unit_id, lesson_id)
                    .ok_or_else(|| format!("未找到课时 {lesson_id}"))?;
                *lesson = after.clone();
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
                *sec = after.clone();
                Ok(1)
            }
            CoursePatch::BatchPatch { patches, .. } => {
                let snapshot = bundle.clone();
                let mut total = 0usize;
                for p in patches {
                    match p.apply(bundle) {
                        Ok(n) => total += n,
                        Err(e) => {
                            *bundle = snapshot;
                            return Err(format!("批补丁应用失败并已整体回滚: {e}"));
                        }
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
                before,
                ..
            } => apply_item(bundle, section_id, unit_id, lesson_id, *item_index, before),
            CoursePatch::LessonPatch {
                section_id,
                unit_id,
                lesson_id,
                before,
                ..
            } => {
                let lesson = find_lesson_mut(bundle, section_id, unit_id, lesson_id)
                    .ok_or_else(|| format!("未找到课时 {lesson_id}"))?;
                *lesson = before.clone();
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
                *sec = before.clone();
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

fn apply_field(
    bundle: &mut CourseBundle,
    target_kind: &str,
    target_id: &str,
    field: &str,
    val: &Value,
) -> Result<usize, String> {
    let s_val = val.as_str().unwrap_or_default().to_string();
    match target_kind {
        "vocab" => {
            let v = bundle
                .vocab
                .iter_mut()
                .find(|v| v.id == target_id)
                .ok_or_else(|| format!("未找到词条 {target_id}"))?;
            match field {
                "term" => v.term = s_val,
                "translation" => v.translation = s_val,
                "pronunciation" => {
                    v.pronunciation = if s_val.trim().is_empty() {
                        None
                    } else {
                        Some(s_val)
                    };
                }
                "pos" => {
                    if s_val.trim().is_empty() {
                        v.extra.remove("pos");
                    } else {
                        v.extra.insert("pos".to_string(), Value::String(s_val));
                    }
                }
                _ => return Err(format!("不支持的 vocab 字段: {field}")),
            }
            Ok(1)
        }
        "expression" => {
            let e = bundle
                .expressions
                .iter_mut()
                .find(|e| e.id == target_id)
                .ok_or_else(|| format!("未找到表达 {target_id}"))?;
            match field {
                "term" => e.term = s_val,
                "translation" => e.translation = s_val,
                "pronunciation" => {
                    e.pronunciation = if s_val.trim().is_empty() {
                        None
                    } else {
                        Some(s_val)
                    };
                }
                _ => return Err(format!("不支持的 expression 字段: {field}")),
            }
            Ok(1)
        }
        "grammar" => {
            let g = bundle
                .grammar_points
                .iter_mut()
                .find(|g| g.id == target_id)
                .ok_or_else(|| format!("未找到语法点 {target_id}"))?;
            match field {
                "title" => g.title = s_val,
                "explanation" => g.explanation = s_val,
                _ => return Err(format!("不支持的 grammar 字段: {field}")),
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
                "name" => sec.name = s_val,
                "description" => sec.description = s_val,
                _ => return Err(format!("不支持的 section 字段: {field}")),
            }
            Ok(1)
        }
        _ => Err(format!("未知补丁目标类型: {target_kind}")),
    }
}

fn apply_item(
    bundle: &mut CourseBundle,
    section_id: &str,
    unit_id: &str,
    lesson_id: &str,
    item_index: usize,
    val: &Value,
) -> Result<usize, String> {
    let lesson = find_lesson_mut(bundle, section_id, unit_id, lesson_id)
        .ok_or_else(|| format!("未找到课时 {lesson_id}"))?;
    let mut cur = 0usize;
    for key in ["stages", "subLessons", "listeningPhases"] {
        if let Some(arr) = lesson.content.get_mut(key).and_then(Value::as_array_mut) {
            for container in arr {
                if let Some(items) = container.get_mut("items").and_then(Value::as_array_mut) {
                    for slot in items.iter_mut() {
                        if cur == item_index {
                            *slot = val.clone();
                            return Ok(1);
                        }
                        cur += 1;
                    }
                }
                if let Some(stages) = container.get_mut("stages").and_then(Value::as_array_mut) {
                    for st in stages {
                        if let Some(items) = st.get_mut("items").and_then(Value::as_array_mut) {
                            for slot in items.iter_mut() {
                                if cur == item_index {
                                    *slot = val.clone();
                                    return Ok(1);
                                }
                                cur += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    Err(format!("课时 {lesson_id} 中未找到第 {} 题", item_index + 1))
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
        let changed = patch.apply(&mut candidate)?;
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
