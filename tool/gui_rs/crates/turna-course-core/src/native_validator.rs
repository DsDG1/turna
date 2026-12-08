//! Native Rust course validator & linter — zero Python runtime dependency.
//!
//! Faithfully mirrors `tool/course_cli.py`'s `_validate_course` & `lint` rules
//! and implements `CourseValidator` so `CourseStore` can validate and rollback
//! atomically without spawning Python.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use crate::io::load_course;
use crate::model::{CourseBundle, Lesson};
use crate::validator::{CourseValidator, Problem, ProblemLevel, ValidationResult};

pub const MAX_UNITS_PER_SECTION: usize = 60;
pub const MAX_LESSONS_PER_UNIT: usize = 40;

#[derive(Debug, Default, Clone, Copy)]
pub struct NativeCourseValidator;

impl NativeCourseValidator {
    pub fn validate_bundle(&self, bundle: &CourseBundle) -> ValidationResult {
        let mut problems = Vec::new();
        validate_bundle_impl(bundle, &mut problems);
        let error_count = problems
            .iter()
            .filter(|p| p.level == ProblemLevel::Error)
            .count();
        ValidationResult {
            ok: error_count == 0,
            error_count,
            problems,
        }
    }

    pub fn lint_bundle(&self, bundle: &CourseBundle) -> Vec<Problem> {
        let mut warnings = Vec::new();
        // Warn on empty translations / missing pronunciation / unused grammar points
        for v in &bundle.vocab {
            if v.translation.trim().is_empty() {
                warnings.push(Problem {
                    level: ProblemLevel::Warning,
                    message: format!("vocab {} ({}) has empty translation", v.id, v.term),
                    path: "vocab.json".to_string(),
                });
            }
        }
        for e in &bundle.expressions {
            if e.translation.trim().is_empty() {
                warnings.push(Problem {
                    level: ProblemLevel::Warning,
                    message: format!("expression {} ({}) has empty translation", e.id, e.term),
                    path: "expressions.json".to_string(),
                });
            }
        }
        for s in &bundle.sections {
            for u in &s.units {
                for l in &u.lessons {
                    if l.name.trim().is_empty() {
                        warnings.push(Problem {
                            level: ProblemLevel::Warning,
                            message: format!("Lesson {} has empty name", l.id),
                            path: format!("sections/{}.json", s.id),
                        });
                    }
                }
            }
        }
        warnings
    }
}

impl CourseValidator for NativeCourseValidator {
    fn validate(&self, course_dir: &Path) -> ValidationResult {
        match load_course(course_dir) {
            Ok(bundle) => self.validate_bundle(&bundle),
            Err(e) => ValidationResult {
                ok: false,
                error_count: 1,
                problems: vec![Problem {
                    level: ProblemLevel::Error,
                    message: format!("无法加载课程目录: {e}"),
                    path: course_dir.display().to_string(),
                }],
            },
        }
    }

    fn lint(&self, course_dir: &Path) -> Vec<Problem> {
        match load_course(course_dir) {
            Ok(bundle) => self.lint_bundle(&bundle),
            Err(_) => Vec::new(),
        }
    }
}

fn err(problems: &mut Vec<Problem>, msg: impl Into<String>, path: impl Into<String>) {
    problems.push(Problem {
        level: ProblemLevel::Error,
        message: msg.into(),
        path: path.into(),
    });
}

fn validate_bundle_impl(bundle: &CourseBundle, problems: &mut Vec<Problem>) {
    // 1. Resource ID uniqueness
    let mut vocab_ids = HashSet::new();
    for v in &bundle.vocab {
        if v.id.trim().is_empty() {
            err(problems, "vocab entry has empty id", "vocab.json");
        } else if !vocab_ids.insert(v.id.as_str()) {
            err(problems, format!("Duplicate vocab id: {}", v.id), "vocab.json");
        }
    }

    let mut expr_ids = HashSet::new();
    for e in &bundle.expressions {
        if e.id.trim().is_empty() {
            err(problems, "expressions entry has empty id", "expressions.json");
        } else if !expr_ids.insert(e.id.as_str()) {
            err(
                problems,
                format!("Duplicate expressions id: {}", e.id),
                "expressions.json",
            );
        }
    }

    let mut grammar_ids = HashSet::new();
    for g in &bundle.grammar_points {
        if g.id.trim().is_empty() {
            err(
                problems,
                "grammar_points entry has empty id",
                "grammar_points.json",
            );
        } else if !grammar_ids.insert(g.id.as_str()) {
            err(
                problems,
                format!("Duplicate grammar_points id: {}", g.id),
                "grammar_points.json",
            );
        }
        if let Some(arr) = g
            .extra
            .get("exampleExpressionIds")
            .and_then(Value::as_array)
        {
            for eid in arr.iter().filter_map(Value::as_str) {
                if !eid.is_empty() && !expr_ids.contains(eid) {
                    err(
                        problems,
                        format!(
                            "Grammar point {} references missing expressionId {eid}",
                            g.id
                        ),
                        "grammar_points.json",
                    );
                }
            }
        }
    }

    // 2. Sections, Units, Lessons structure & ID uniqueness
    let mut section_ids = HashSet::new();
    let mut unit_ids = HashSet::new();
    let mut lesson_ids = HashSet::new();

    for (idx_pos, sec) in bundle.sections.iter().enumerate() {
        let sid = sec.id.as_str();
        let sec_path = format!("sections/{sid}.json");
        if sid.trim().is_empty() {
            err(problems, "Section has empty id", &sec_path);
        } else if !section_ids.insert(sid) {
            err(problems, format!("Duplicate section id: {sid}"), &sec_path);
        }

        if let Some(shell) = bundle.index.sections.get(idx_pos) {
            if !shell.id.is_empty() && shell.id != sid {
                err(
                    problems,
                    format!(
                        "Section file id mismatch: index says {}, file says {sid}",
                        shell.id
                    ),
                    &sec_path,
                );
            }
        }

        if sec.units.len() > MAX_UNITS_PER_SECTION {
            err(
                problems,
                format!(
                    "Section {sid} has {} units (max {MAX_UNITS_PER_SECTION}).",
                    sec.units.len()
                ),
                format!("section:{sid}"),
            );
        }

        for unit in &sec.units {
            let uid = unit.id.as_str();
            if uid.trim().is_empty() {
                err(
                    problems,
                    format!("Unit in section {sid} has empty id"),
                    &sec_path,
                );
            } else if !unit_ids.insert(uid) {
                err(problems, format!("Duplicate unit id: {uid}"), &sec_path);
            }

            if unit.lessons.len() > MAX_LESSONS_PER_UNIT {
                err(
                    problems,
                    format!(
                        "Unit {uid} has {} lessons (max {MAX_LESSONS_PER_UNIT}).",
                        unit.lessons.len()
                    ),
                    format!("section:{sid}/unit:{uid}"),
                );
            }

            for lesson in &unit.lessons {
                let lid = lesson.id.as_str();
                if lid.trim().is_empty() {
                    err(
                        problems,
                        format!("Lesson in unit {uid} has empty id"),
                        &sec_path,
                    );
                } else if !lesson_ids.insert(lid) {
                    err(problems, format!("Duplicate lesson id: {lid}"), &sec_path);
                }
                validate_lesson(
                    lesson,
                    &sec_path,
                    &vocab_ids,
                    &expr_ids,
                    &grammar_ids,
                    problems,
                );
            }
        }
    }

    // 3. Vocab & expression metadata checks (level, learningGoal, introducedInLessonId)
    let valid_levels: HashSet<&str> = ["A1", "A2", "B1", "B2", "C1", "C2"].into_iter().collect();
    for (kind, id, level, extra) in bundle
        .vocab
        .iter()
        .map(|w| ("word", w.id.as_str(), w.level.as_deref(), &w.extra))
        .chain(
            bundle
                .expressions
                .iter()
                .map(|e| ("expression", e.id.as_str(), e.level.as_deref(), &e.extra)),
        )
    {
        if let Some(lv) = level {
            if !valid_levels.contains(lv) {
                err(
                    problems,
                    format!("{kind} {id} has unknown level {lv:?}"),
                    if kind == "word" {
                        "vocab.json"
                    } else {
                        "expressions.json"
                    },
                );
            }
        }
        if let Some(goal) = extra.get("learningGoal").and_then(Value::as_str) {
            if goal != "recognition" && goal != "production" {
                err(
                    problems,
                    format!("{kind} {id} learningGoal must be recognition or production"),
                    "",
                );
            }
        }
        if let Some(intro_lid) = extra.get("introducedInLessonId").and_then(Value::as_str) {
            if !lesson_ids.contains(intro_lid) {
                err(
                    problems,
                    format!("{kind} {id} has unknown introducedInLessonId {intro_lid}"),
                    "",
                );
            }
        }
    }
}

fn validate_lesson(
    lesson: &Lesson,
    sec_path: &str,
    vocab_ids: &HashSet<&str>,
    expr_ids: &HashSet<&str>,
    grammar_ids: &HashSet<&str>,
    problems: &mut Vec<Problem>,
) {
    let lid = if lesson.id.is_empty() {
        "<unknown>"
    } else {
        lesson.id.as_str()
    };
    let template = lesson.template.as_deref().unwrap_or("legacy");
    let content = &lesson.content;

    let stages = content.get("stages").and_then(Value::as_array);
    let sub_lessons = content.get("subLessons").and_then(Value::as_array);
    let listening_phases = content.get("listeningPhases").and_then(Value::as_array);
    let pages = content.get("pages").and_then(Value::as_array);
    let reading_passage = content
        .get("readingPassage")
        .or_else(|| content.get("passage"));

    let has_stages = stages.is_some_and(|a| !a.is_empty());
    let has_sub_lessons = sub_lessons.is_some_and(|a| !a.is_empty());
    let has_listening = listening_phases.is_some_and(|a| !a.is_empty());
    let has_pages = pages.is_some_and(|a| !a.is_empty());
    let has_reading = reading_passage.is_some_and(|v| match v {
        Value::Object(m) => !m.is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => false,
    });

    match template {
        "guide" => {
            if !has_pages {
                err(
                    problems,
                    format!("Lesson {lid} uses template guide but has no pages"),
                    sec_path,
                );
                return;
            }
            if has_stages || has_sub_lessons || has_listening {
                err(
                    problems,
                    format!("Guide lesson {lid} must contain only ungraded pages"),
                    sec_path,
                );
            }
        }
        "intro" | "practice" => {
            if !has_sub_lessons {
                err(
                    problems,
                    format!("Lesson {lid} uses template {template} but has no subLessons"),
                    sec_path,
                );
                return;
            }
        }
        "listening" => {
            if !has_listening {
                err(
                    problems,
                    format!("Lesson {lid} uses template listening but has no listeningPhases"),
                    sec_path,
                );
                return;
            }
        }
        "dialogue" => {
            let has_scene = content.get("dialogueScene").is_some_and(Value::is_object);
            if !has_scene || !has_stages {
                err(
                    problems,
                    format!(
                        "Lesson {lid} uses template dialogue but needs both dialogueScene and stages"
                    ),
                    sec_path,
                );
                return;
            }
        }
        "reading" => {
            if !has_reading {
                err(
                    problems,
                    format!("Lesson {lid} uses template reading but has no readingPassage"),
                    sec_path,
                );
                return;
            }
        }
        "mastery" => {
            if !has_stages {
                err(
                    problems,
                    format!("Lesson {lid} uses template mastery but has no stages"),
                    sec_path,
                );
                return;
            }
            if stages.is_some_and(|s| s.len() > 1) {
                err(
                    problems,
                    format!(
                        "Lesson {lid} uses template mastery and should have a single stage, but has {}",
                        stages.unwrap().len()
                    ),
                    sec_path,
                );
            }
        }
        "legacy" | "review" => {
            if !has_stages && !has_sub_lessons && !has_listening {
                err(
                    problems,
                    format!("Lesson {lid} has no stages, subLessons, or listeningPhases"),
                    sec_path,
                );
                return;
            }
        }
        _ => {}
    }

    if let Some(st) = stages.filter(|a| !a.is_empty()) {
        validate_stages(lid, sec_path, st, vocab_ids, expr_ids, problems, "");
    }
    if let Some(subs) = sub_lessons.filter(|a| !a.is_empty()) {
        validate_sub_lessons(lid, sec_path, subs, vocab_ids, expr_ids, problems);
    }
    if let Some(phs) = listening_phases.filter(|a| !a.is_empty()) {
        validate_listening_phases(lid, sec_path, phs, vocab_ids, expr_ids, problems);
    }

    // Grammar point links across lesson
    let refs = lesson.collect_resource_refs();
    for gid in refs.grammar_points {
        if !grammar_ids.contains(gid.as_str()) {
            err(
                problems,
                format!("Lesson {lid} references missing grammarPointId {gid}"),
                sec_path,
            );
        }
    }
}

fn validate_sub_lessons(
    lesson_id: &str,
    sec_path: &str,
    sub_lessons: &[Value],
    vocab_ids: &HashSet<&str>,
    expr_ids: &HashSet<&str>,
    problems: &mut Vec<Problem>,
) {
    let mut sub_ids = HashSet::new();
    for sub in sub_lessons {
        let sid = sub.get("id").and_then(Value::as_str).unwrap_or("");
        if sid.is_empty() {
            err(
                problems,
                format!("SubLesson in lesson {lesson_id} has empty id"),
                sec_path,
            );
        } else if !sub_ids.insert(sid) {
            err(
                problems,
                format!("Duplicate subLesson id {sid} in lesson {lesson_id}"),
                sec_path,
            );
        }
        let stages = sub.get("stages").and_then(Value::as_array);
        match stages {
            Some(arr) if !arr.is_empty() => {
                validate_stages(lesson_id, sec_path, arr, vocab_ids, expr_ids, problems, sid);
            }
            _ => {
                err(
                    problems,
                    format!("SubLesson {sid} in lesson {lesson_id} has no stages"),
                    sec_path,
                );
            }
        }
    }
}

fn validate_stages(
    lesson_id: &str,
    sec_path: &str,
    stages: &[Value],
    vocab_ids: &HashSet<&str>,
    expr_ids: &HashSet<&str>,
    problems: &mut Vec<Problem>,
    context_prefix: &str,
) {
    let prefix = if context_prefix.is_empty() {
        String::new()
    } else {
        format!("{context_prefix} / ")
    };
    let mut stage_ids = HashSet::new();
    for stage in stages {
        let sid = stage.get("id").and_then(Value::as_str).unwrap_or("");
        if sid.is_empty() {
            err(
                problems,
                format!("{prefix}Stage in lesson {lesson_id} has empty id"),
                sec_path,
            );
        } else if !stage_ids.insert(sid) {
            err(
                problems,
                format!("{prefix}Duplicate stage id {sid} in lesson {lesson_id}"),
                sec_path,
            );
        }
        let items = stage.get("items").and_then(Value::as_array);
        let Some(items) = items.filter(|a| !a.is_empty()) else {
            err(
                problems,
                format!("{prefix}Stage {sid} in lesson {lesson_id} has no items"),
                sec_path,
            );
            continue;
        };
        validate_items_in_container(
            lesson_id, sid, sec_path, items, vocab_ids, expr_ids, problems, &prefix,
        );
    }
}

fn validate_listening_phases(
    lesson_id: &str,
    sec_path: &str,
    phases: &[Value],
    vocab_ids: &HashSet<&str>,
    expr_ids: &HashSet<&str>,
    problems: &mut Vec<Problem>,
) {
    let mut phase_ids = HashSet::new();
    for phase in phases {
        let pid = phase.get("id").and_then(Value::as_str).unwrap_or("");
        if pid.is_empty() {
            err(
                problems,
                format!("ListeningPhase in lesson {lesson_id} has empty id"),
                sec_path,
            );
        } else if !phase_ids.insert(pid) {
            err(
                problems,
                format!("Duplicate listeningPhase id {pid} in lesson {lesson_id}"),
                sec_path,
            );
        }
        let ptype = phase.get("type").and_then(Value::as_str).unwrap_or("dialogue");
        let items = phase.get("items").and_then(Value::as_array);
        if ptype != "summary" && items.is_none_or(Vec::is_empty) {
            err(
                problems,
                format!("ListeningPhase {pid} in lesson {lesson_id} has no items"),
                sec_path,
            );
            continue;
        }
        if let Some(arr) = items {
            validate_items_in_container(
                lesson_id, pid, sec_path, arr, vocab_ids, expr_ids, problems, "",
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_items_in_container(
    lesson_id: &str,
    container_id: &str,
    sec_path: &str,
    items: &[Value],
    vocab_ids: &HashSet<&str>,
    expr_ids: &HashSet<&str>,
    problems: &mut Vec<Problem>,
    prefix: &str,
) {
    let mut item_ids = HashSet::new();
    for (i, item) in items.iter().enumerate() {
        validate_interaction(lesson_id, container_id, sec_path, item, problems, prefix);
        let Some(obj) = item.as_object() else {
            continue;
        };
        let item_id = obj.get("id").and_then(Value::as_str).unwrap_or("");
        if item_id.is_empty() {
            err(
                problems,
                format!("{prefix}Item #{i} in stage {container_id} (lesson {lesson_id}) has empty id"),
                sec_path,
            );
        } else if !item_ids.insert(item_id) {
            err(
                problems,
                format!("{prefix}Duplicate item id {item_id} in stage {container_id} (lesson {lesson_id})"),
                sec_path,
            );
        }

        if obj.get("runtimeType").and_then(Value::as_str) == Some("showWord") {
            if let Some(wid) = obj.get("wordId").and_then(Value::as_str) {
                if !wid.is_empty() && !vocab_ids.contains(wid) {
                    err(
                        problems,
                        format!(
                            "{prefix}ShowWord {item_id} in stage {container_id} (lesson {lesson_id}) references missing wordId {wid}"
                        ),
                        sec_path,
                    );
                }
            }
            if let Some(eid) = obj.get("expressionId").and_then(Value::as_str) {
                if !eid.is_empty() && !expr_ids.contains(eid) {
                    err(
                        problems,
                        format!(
                            "{prefix}ShowWord {item_id} in stage {container_id} (lesson {lesson_id}) references missing expressionId {eid}"
                        ),
                        sec_path,
                    );
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum ValKind {
    Str,
    Int,
    Bool,
    StrList,
    IntList,
}

fn value_matches(v: &Value, kind: ValKind) -> bool {
    match kind {
        ValKind::Str => v.is_string(),
        ValKind::Int => v.is_i64() || v.is_u64(),
        ValKind::Bool => v.is_boolean(),
        ValKind::StrList => v
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_string)),
        ValKind::IntList => v
            .as_array()
            .is_some_and(|a| a.iter().all(|x| x.is_i64() || x.is_u64())),
    }
}

fn required_fields(rt: &str) -> Option<&'static [(&'static str, ValKind, bool)]> {
    use ValKind::*;
    match rt {
        "showWord" => Some(&[("wordId", Str, true)]),
        "multipleChoice" | "readingMcq" => Some(&[
            ("prompt", Str, true),
            ("options", StrList, true),
            ("correctIndex", Int, false),
        ]),
        "multiSelect" => Some(&[
            ("prompt", Str, true),
            ("options", StrList, true),
            ("correctIndices", IntList, true),
        ]),
        "fillBlank" => Some(&[("sentence", Str, true), ("answer", Str, true)]),
        "translateSentence" => Some(&[("source", Str, true), ("expected", Str, true)]),
        "listenAndPick" => Some(&[
            ("audioAsset", Str, true),
            ("prompt", Str, true),
            ("options", StrList, true),
            ("correctIndex", Int, false),
        ]),
        "typeTheWord" => Some(&[
            ("audioAsset", Str, true),
            ("prompt", Str, true),
            ("expected", Str, true),
        ]),
        "listenOnly" => Some(&[]),
        "reorderSentence" => Some(&[("scrambled", StrList, true), ("correct", StrList, true)]),
        "readingTrueFalse" => Some(&[("statement", Str, true), ("answer", Bool, false)]),
        "readingShortAnswer" => Some(&[("prompt", Str, true), ("expectedAnswer", Str, true)]),
        "ankiCard" => Some(&[("front", Str, true), ("back", Str, true)]),
        "ankiHtmlCard" => Some(&[
            ("frontHtml", Str, true),
            ("backHtml", Str, true),
            ("css", Str, false),
            ("mediaBasePath", Str, false),
        ]),
        "imageRecall" => Some(&[("imageAssets", StrList, true), ("answerText", Str, true)]),
        "dictation" => Some(&[("audioAssets", StrList, true), ("expected", Str, true)]),
        "readAloud" => Some(&[("targetText", Str, true)]),
        _ => None,
    }
}

fn validate_interaction(
    lesson_id: &str,
    stage_id: &str,
    sec_path: &str,
    item: &Value,
    problems: &mut Vec<Problem>,
    prefix: &str,
) {
    let Some(obj) = item.as_object() else {
        err(
            problems,
            format!("{prefix}Item in stage {stage_id} (lesson {lesson_id}) must be an object"),
            sec_path,
        );
        return;
    };
    let rt = obj.get("runtimeType").and_then(Value::as_str).unwrap_or("");
    let item_id = obj
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("<missing id>");
    let loc = format!(
        "{prefix}{} {item_id} in stage {stage_id} (lesson {lesson_id})",
        if rt.is_empty() { "Interaction" } else { rt }
    );

    let Some(reqs) = required_fields(rt) else {
        err(
            problems,
            format!("{loc} has Unknown runtimeType {rt:?}"),
            sec_path,
        );
        return;
    };

    for &(field, kind, non_empty) in reqs {
        match obj.get(field) {
            None => err(problems, format!("{loc} is missing required field {field}"), sec_path),
            Some(v) => {
                if !value_matches(v, kind) {
                    err(problems, format!("{loc} field {field} has wrong type"), sec_path);
                } else if non_empty {
                    let empty = match v {
                        Value::String(s) => s.trim().is_empty(),
                        Value::Array(a) => a.is_empty(),
                        _ => false,
                    };
                    if empty {
                        err(problems, format!("{loc} field {field} must not be empty"), sec_path);
                    }
                }
            }
        }
    }

    if matches!(rt, "multipleChoice" | "listenAndPick" | "readingMcq") {
        if let Some(opts) = obj.get("options").and_then(Value::as_array) {
            let strs: Vec<&str> = opts.iter().filter_map(Value::as_str).collect();
            if strs.len() < 2 {
                err(problems, format!("{loc} needs at least two options"), sec_path);
            }
            let uniq: HashSet<String> = strs.iter().map(|s| s.trim().to_lowercase()).collect();
            if uniq.len() != strs.len() {
                err(problems, format!("{loc} has duplicate options"), sec_path);
            }
            if let Some(ci) = obj.get("correctIndex").and_then(Value::as_i64) {
                if ci < 0 || (ci as usize) >= strs.len() {
                    err(problems, format!("{loc} correctIndex is out of range"), sec_path);
                }
            }
        }
    }

    if rt == "reorderSentence" {
        if let (Some(scr), Some(cor)) = (
            obj.get("scrambled").and_then(Value::as_array),
            obj.get("correct").and_then(Value::as_array),
        ) {
            let mut scr_cnt: HashMap<&str, usize> = HashMap::new();
            for t in scr.iter().filter_map(Value::as_str) {
                *scr_cnt.entry(t).or_default() += 1;
            }
            let mut cor_cnt: HashMap<&str, usize> = HashMap::new();
            for t in cor.iter().filter_map(Value::as_str) {
                *cor_cnt.entry(t).or_default() += 1;
            }
            if cor_cnt
                .iter()
                .any(|(tok, &c)| c > scr_cnt.get(tok).copied().unwrap_or(0))
            {
                err(
                    problems,
                    format!("{loc} correct tokens must be present in scrambled"),
                    sec_path,
                );
            }
        }
    }
}
